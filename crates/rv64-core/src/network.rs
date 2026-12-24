//! Una tarjeta de red virtio, en la segunda ranura de la placa.
//!
//! No sabe a qué está conectada: lo que manda el sistema se recoge con `Bus::take_frames`, y lo que
//! llega del cable se mete con `Bus::receive_frame`. Así la máquina sigue siendo determinista, porque
//! lo que llega es entrada de fuera, como las teclas.

use std::collections::VecDeque;

use crate::memory::Memory;
use crate::virtio::{BrokenQueue, CONFIGURATION, FEATURE_VERSION_1, Identity, Request, Transport};

pub const NETWORK_BASE: u64 = 0x1000_2000;
/// Número de fuente de la tarjeta en el PLIC.
pub const NETWORK_SOURCE: usize = 2;

/// Una trama Ethernet sin nada dentro, y la más larga. Sin la suma de comprobación del final, que es
/// cosa del cable.
pub const MIN_FRAME: usize = 14;
pub const MAX_FRAME: usize = 1514;

const RECEIVE_QUEUE: usize = 0;
const SEND_QUEUE: usize = 1;
const FEATURE_MAC: u64 = 1 << 5;
const IDENTITY: Identity = Identity {
    device: 1,
    features: FEATURE_MAC | FEATURE_VERSION_1,
};
/// Va delante de cada trama. Solo dice algo cuando la tarjeta hace trabajo del sistema, y esta no.
const HEADER: usize = 12;
/// Cuántos trozos ocupa la trama: siempre uno.
const HEADER_BUFFERS: usize = 10;

/// Las tramas que esperan a que el sistema tenga dónde ponerlas. Las demás se pierden.
const MAX_WAITING: usize = 64;
const REMEMBERED_PASSAGES: usize = 128;
const REMEMBERED_BYTES: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
}

/// Una trama que ha pasado por la tarjeta, para quien mire desde fuera.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passage {
    pub direction: Direction,
    /// El principio de la trama.
    pub start: Vec<u8>,
    /// Lo que medía entera.
    pub length: usize,
    /// `mtime` cuando pasó.
    pub time: u64,
}

/// Lo que cambia con la máquina. Lo que está por recoger no vuelve atrás: ya ha salido al cable.
#[derive(Clone, Debug, Default)]
pub(crate) struct NetworkState {
    transport: Transport<2>,
    waiting: VecDeque<Vec<u8>>,
    passages: VecDeque<Passage>,
}

#[derive(Clone, Debug)]
pub struct Network {
    address: [u8; 6],
    pub(crate) state: NetworkState,
    pub(crate) sent: Vec<Vec<u8>>,
}

impl Network {
    /// Con esa dirección MAC.
    pub fn new(address: [u8; 6]) -> Network {
        Network {
            address,
            state: NetworkState::default(),
            sent: Vec::new(),
        }
    }

    pub fn address(&self) -> [u8; 6] {
        self.address
    }

    /// Las últimas tramas, por orden.
    pub fn passages(&self) -> impl DoubleEndedIterator<Item = &Passage> {
        self.state.passages.iter()
    }

    pub(crate) fn interrupting(&self) -> bool {
        self.state.transport.interrupting()
    }

    pub(crate) fn read(&self, offset: u64) -> u32 {
        match offset.checked_sub(CONFIGURATION) {
            Some(offset) => {
                let byte = |index: u64| self.address.get((offset + index) as usize).copied();
                let bytes = [0, 1, 2, 3].map(|index| byte(index).unwrap_or(0));
                u32::from_le_bytes(bytes)
            }
            None => self.state.transport.read(offset, &IDENTITY),
        }
    }

    pub(crate) fn write(&mut self, offset: u64, value: u32, ram: &mut Memory, now: u64) {
        let result = match self.state.transport.write(offset, value, &IDENTITY) {
            Request::Serve(SEND_QUEUE) => self.send(ram, now),
            Request::Serve(_) => self.deliver(ram, now),
            Request::Reset => {
                self.state.transport = Transport::default();
                self.state.waiting.clear();
                Ok(())
            }
            Request::Nothing => Ok(()),
        };
        if result.is_err() {
            self.state.transport.give_up();
        }
    }

    /// Llega una trama por el cable. Si nadie escucha, se pierde.
    pub(crate) fn receive(&mut self, frame: &[u8], ram: &mut Memory, now: u64) {
        let fits = (MIN_FRAME..=MAX_FRAME).contains(&frame.len());
        if !fits
            || !self.state.transport.is_working(RECEIVE_QUEUE)
            || self.state.waiting.len() == MAX_WAITING
        {
            return;
        }
        self.state.waiting.push_back(frame.to_vec());
        if self.deliver(ram, now).is_err() {
            self.state.transport.give_up();
        }
    }

    fn deliver(&mut self, ram: &mut Memory, now: u64) -> Result<(), BrokenQueue> {
        while !self.state.waiting.is_empty() {
            let Some(chain) = self.state.transport.take(RECEIVE_QUEUE, ram)? else {
                break;
            };
            let Some(frame) = self.state.waiting.pop_front() else {
                break;
            };
            let mut answer = vec![0; HEADER];
            answer[HEADER_BUFFERS] = 1;
            answer.extend_from_slice(&frame);
            // El driver tiene que dejar siempre sitio para la trama más larga.
            if chain.room(ram)? < answer.len() {
                return Err(BrokenQueue);
            }
            chain.write(ram, &answer)?;
            let transport = &mut self.state.transport;
            transport.give_back(RECEIVE_QUEUE, ram, &chain, answer.len())?;
            self.remember(Direction::Received, &frame, now);
        }
        Ok(())
    }

    fn send(&mut self, ram: &mut Memory, now: u64) -> Result<(), BrokenQueue> {
        while let Some(chain) = self.state.transport.take(SEND_QUEUE, ram)? {
            let request = chain.read(ram)?;
            let frame = request.get(HEADER..).ok_or(BrokenQueue)?;
            if (MIN_FRAME..=MAX_FRAME).contains(&frame.len()) {
                self.remember(Direction::Sent, frame, now);
                self.sent.push(frame.to_vec());
            }
            let transport = &mut self.state.transport;
            transport.give_back(SEND_QUEUE, ram, &chain, 0)?;
        }
        Ok(())
    }

    fn remember(&mut self, direction: Direction, frame: &[u8], time: u64) {
        if self.state.passages.len() == REMEMBERED_PASSAGES {
            self.state.passages.pop_front();
        }
        self.state.passages.push_back(Passage {
            direction,
            start: frame[..frame.len().min(REMEMBERED_BYTES)].to_vec(),
            length: frame.len(),
            time,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virtio::{Buffer, QUEUE_NOTIFY, STATUS, STATUS_NEEDS_RESET, rig};

    const SPACE: u64 = 0x4000;
    const ROOM: usize = HEADER + MAX_FRAME;

    struct Rig {
        network: Network,
        ram: Memory,
        offered: [u16; 2],
    }

    impl Rig {
        fn new() -> Rig {
            let mut network = Network::new([2, 0, 0, 0, 0, 9]);
            let mut ram = Memory::new(0, vec![0; 0x10000]);
            rig::start(2, IDENTITY.features, |offset, value| {
                network.write(offset, value, &mut ram, 5);
            });
            Rig {
                network,
                ram,
                offered: [0; 2],
            }
        }

        fn space(index: u16) -> u64 {
            SPACE + 0x800 * u64::from(index)
        }

        fn offer(&mut self, queue: usize, index: u16, length: usize) {
            let buffer = Buffer {
                address: Rig::space(index),
                length,
                writable: queue == RECEIVE_QUEUE,
            };
            rig::describe(&mut self.ram, queue, index, &buffer, None);
            rig::offer(&mut self.ram, queue, self.offered[queue], index);
            self.offered[queue] += 1;
            let value = queue as u32;
            self.network.write(QUEUE_NOTIFY, value, &mut self.ram, 5);
        }

        fn receive(&mut self, frame: &[u8]) {
            self.network.receive(frame, &mut self.ram, 7);
        }

        fn is_broken(&self) -> bool {
            self.network.read(STATUS) & STATUS_NEEDS_RESET != 0
        }
    }

    #[test]
    fn the_driver_can_read_the_address() {
        let rig = Rig::new();
        assert_eq!(rig.network.read(CONFIGURATION), 2);
        assert_eq!(rig.network.read(CONFIGURATION + 4), 9 << 8);
        assert_eq!(rig.network.read(CONFIGURATION + 0xefc), 0);
    }

    #[test]
    fn what_is_sent_leaves_without_the_header() {
        let mut rig = Rig::new();
        let frame: Vec<u8> = (0..60).collect();
        rig.ram.write(Rig::space(0) + 12, &frame).unwrap();
        rig.offer(SEND_QUEUE, 0, HEADER + frame.len());
        assert_eq!(rig.network.sent.concat(), frame);
        assert_eq!(rig::returned_entry(&rig.ram, SEND_QUEUE, 0), (0, 0));
        assert!(rig.network.interrupting());
        let passage = rig.network.passages().next().unwrap();
        assert_eq!(passage.direction, Direction::Sent);
        assert_eq!((passage.length, passage.time), (60, 5));
        assert_eq!(passage.start, frame);
    }

    #[test]
    fn frames_no_cable_would_carry_are_not_sent() {
        let mut rig = Rig::new();
        rig.offer(SEND_QUEUE, 0, HEADER + MIN_FRAME - 1);
        rig.offer(SEND_QUEUE, 1, HEADER + MAX_FRAME + 1);
        assert!(rig.network.sent.is_empty() && !rig.is_broken());
        assert_eq!(rig::returned(&rig.ram, SEND_QUEUE), 2);
        rig.offer(SEND_QUEUE, 2, HEADER - 1);
        assert!(rig.is_broken());
    }

    #[test]
    fn what_arrives_waits_until_there_is_room_for_it() {
        let mut rig = Rig::new();
        rig.receive(&[1; 20]);
        rig.receive(&[2; 1514]);
        rig.receive(&[3; 1515]);
        assert!(!rig.network.interrupting());
        rig.offer(RECEIVE_QUEUE, 4, ROOM);
        rig.offer(RECEIVE_QUEUE, 5, ROOM);
        rig.offer(RECEIVE_QUEUE, 6, ROOM);
        assert_eq!(rig::returned(&rig.ram, RECEIVE_QUEUE), 2);
        assert_eq!(rig::returned_entry(&rig.ram, RECEIVE_QUEUE, 0), (4, 32));
        assert_eq!(rig::returned_entry(&rig.ram, RECEIVE_QUEUE, 1), (5, 1526));
        let header = rig.ram.get(Rig::space(4), 14).unwrap();
        assert_eq!(header, [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1]);
        assert!(rig.network.interrupting());
    }

    #[test]
    fn a_flood_nobody_reads_is_dropped() {
        let mut rig = Rig::new();
        for _ in 0..1000 {
            rig.receive(&[1; 60]);
        }
        assert_eq!(rig.network.state.waiting.len(), MAX_WAITING);
        rig.network.write(STATUS, 0, &mut rig.ram, 5);
        rig.receive(&[1; 60]);
        assert!(rig.network.state.waiting.is_empty());
    }

    #[test]
    fn a_driver_that_leaves_too_little_room_is_stopped() {
        let mut rig = Rig::new();
        rig.offer(RECEIVE_QUEUE, 0, 40);
        rig.receive(&[1; 60]);
        assert!(rig.is_broken());
    }
}
