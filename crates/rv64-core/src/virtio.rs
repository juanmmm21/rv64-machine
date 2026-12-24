//! Lo que comparten los dispositivos virtio por MMIO de la placa `virt` de QEMU (virtio 1.2, sin el
//! modo heredado): los registros con los que se ponen de acuerdo con el driver y las colas por las
//! que se pasan trozos de memoria.
//!
//! El driver no es de fiar: una cola imposible para el dispositivo hasta que lo reinicien.

use crate::memory::Memory;

/// Lo que ocupa cada ranura.
pub(crate) const SLOT_SIZE: u64 = 0x1000;

const MAGIC_VALUE: u64 = 0x000;
const VERSION: u64 = 0x004;
const DEVICE_ID: u64 = 0x008;
const VENDOR_ID: u64 = 0x00c;
const DEVICE_FEATURES: u64 = 0x010;
const DEVICE_FEATURES_SELECT: u64 = 0x014;
pub(crate) const DRIVER_FEATURES: u64 = 0x020;
pub(crate) const DRIVER_FEATURES_SELECT: u64 = 0x024;
pub(crate) const QUEUE_SELECT: u64 = 0x030;
const QUEUE_SIZE_MAX: u64 = 0x034;
pub(crate) const QUEUE_SIZE: u64 = 0x038;
pub(crate) const QUEUE_READY: u64 = 0x044;
pub(crate) const QUEUE_NOTIFY: u64 = 0x050;
pub(crate) const INTERRUPT_STATUS: u64 = 0x060;
pub(crate) const INTERRUPT_ACKNOWLEDGE: u64 = 0x064;
pub(crate) const STATUS: u64 = 0x070;
/// Tres direcciones de 64 bits, en dos mitades: descriptores, pendientes y atendidos.
pub(crate) const QUEUE_ADDRESSES: [u64; 3] = [0x080, 0x090, 0x0a0];
/// Desde aquí, cada dispositivo cuenta lo suyo.
pub(crate) const CONFIGURATION: u64 = 0x100;

const MAGIC: u32 = u32::from_le_bytes(*b"virt");
const VENDOR: u32 = u32::from_le_bytes(*b"vitr");
const MAX_QUEUE: u32 = 128;

pub(crate) const FEATURE_VERSION_1: u64 = 1 << 32;

pub(crate) const STATUS_DRIVER_OK: u32 = 4;
pub(crate) const STATUS_FEATURES_OK: u32 = 8;
pub(crate) const STATUS_NEEDS_RESET: u32 = 64;

pub(crate) const INTERRUPT_USED: u32 = 1;
pub(crate) const INTERRUPT_CONFIGURATION: u32 = 2;

const DESCRIPTOR_SIZE: u64 = 16;
pub(crate) const DESCRIPTOR_NEXT: u16 = 1;
pub(crate) const DESCRIPTOR_WRITE: u16 = 2;
const NO_INTERRUPT: u16 = 1;

/// La cola de peticiones está mal: el dispositivo se para hasta que lo reinicien.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BrokenQueue;

/// Qué dispositivo es y qué sabe hacer.
pub(crate) struct Identity {
    pub device: u32,
    pub features: u64,
}

/// Lo que tiene que hacer el dispositivo después de que el driver escriba en un registro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Nothing,
    /// Hay algo nuevo en esa cola.
    Serve(usize),
    Reset,
}

#[derive(Clone, Copy, Debug, Default)]
struct Queue {
    size: u32,
    ready: bool,
    addresses: [u64; 3],
    /// Peticiones que ya se han sacado, contando desde el arranque del driver.
    seen: u16,
    /// Peticiones que ya se han devuelto.
    returned: u16,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Transport<const QUEUES: usize> {
    status: u32,
    features: u64,
    device_features_select: u32,
    driver_features_select: u32,
    queue_select: u32,
    queues: [Queue; QUEUES],
    interrupt: u32,
}

impl<const QUEUES: usize> Default for Transport<QUEUES> {
    fn default() -> Transport<QUEUES> {
        Transport {
            status: 0,
            features: 0,
            device_features_select: 0,
            driver_features_select: 0,
            queue_select: 0,
            queues: [Queue::default(); QUEUES],
            interrupt: 0,
        }
    }
}

/// Un trozo de memoria de una petición.
pub(crate) struct Buffer {
    pub address: u64,
    pub length: usize,
    pub writable: bool,
}

/// Una petición sacada de una cola.
pub(crate) struct Chain {
    head: u16,
    pub buffers: Vec<Buffer>,
}

impl Chain {
    /// Todo lo que el driver manda, seguido.
    pub fn read(&self, ram: &Memory) -> Result<Vec<u8>, BrokenQueue> {
        let mut input = Vec::new();
        for buffer in self.buffers.iter().filter(|buffer| !buffer.writable) {
            input.extend_from_slice(ram.get(buffer.address, buffer.length).ok_or(BrokenQueue)?);
        }
        Ok(input)
    }

    /// Cuánto se puede contestar. Se comprueba entero antes de escribir nada.
    pub fn room(&self, ram: &Memory) -> Result<usize, BrokenQueue> {
        let mut room = 0usize;
        for buffer in self.buffers.iter().filter(|buffer| buffer.writable) {
            ram.get(buffer.address, buffer.length).ok_or(BrokenQueue)?;
            room = room.checked_add(buffer.length).ok_or(BrokenQueue)?;
        }
        Ok(room)
    }

    /// Contesta. Quien llama ya sabe que cabe.
    pub fn write(&self, ram: &mut Memory, answer: &[u8]) -> Result<(), BrokenQueue> {
        let mut left = answer;
        for buffer in self.buffers.iter().filter(|buffer| buffer.writable) {
            let (chunk, after) = left.split_at(buffer.length.min(left.len()));
            put(ram, buffer.address, chunk)?;
            left = after;
        }
        Ok(())
    }
}

impl<const QUEUES: usize> Transport<QUEUES> {
    pub fn interrupting(&self) -> bool {
        self.interrupt != 0
    }

    /// Lo que se ha acordado con el driver.
    pub fn has_feature(&self, feature: u64) -> bool {
        self.features & feature != 0
    }

    /// Los registros comunes; los de `CONFIGURATION` en adelante son de cada dispositivo.
    pub fn read(&self, offset: u64, identity: &Identity) -> u32 {
        let queue = self.queues.get(self.queue_select as usize);
        match offset {
            MAGIC_VALUE => MAGIC,
            VERSION => 2,
            DEVICE_ID => identity.device,
            VENDOR_ID => VENDOR,
            DEVICE_FEATURES => half(identity.features, self.device_features_select),
            QUEUE_SIZE_MAX if queue.is_some() => MAX_QUEUE,
            QUEUE_READY => queue.map_or(0, |queue| u32::from(queue.ready)),
            INTERRUPT_STATUS => self.interrupt,
            STATUS => self.status,
            _ => 0,
        }
    }

    pub fn write(&mut self, offset: u64, value: u32, identity: &Identity) -> Request {
        match offset {
            DEVICE_FEATURES_SELECT => self.device_features_select = value,
            DRIVER_FEATURES_SELECT => self.driver_features_select = value,
            // Una vez acordadas, no se cambian.
            DRIVER_FEATURES if self.status & STATUS_FEATURES_OK == 0 => {
                set_half(&mut self.features, self.driver_features_select, value);
            }
            QUEUE_SELECT => self.queue_select = value,
            QUEUE_NOTIFY => {
                let queue = value as usize;
                if queue < QUEUES && self.is_working(queue) {
                    return Request::Serve(queue);
                }
            }
            INTERRUPT_ACKNOWLEDGE => self.interrupt &= !value,
            STATUS if value == 0 => return Request::Reset,
            STATUS => {
                self.status = value;
                // Sin la versión 1 no hay acuerdo, y pedir algo que no se ofrece tampoco vale.
                if !self.has_feature(FEATURE_VERSION_1) || self.has_feature(!identity.features) {
                    self.status &= !STATUS_FEATURES_OK;
                }
            }
            _ => self.write_queue(offset, value),
        }
        Request::Nothing
    }

    fn write_queue(&mut self, offset: u64, value: u32) {
        let Some(queue) = self.queues.get_mut(self.queue_select as usize) else {
            return;
        };
        match offset {
            QUEUE_READY => queue.ready = value & 1 != 0,
            // Con la cola en marcha, lo que la describe no se toca.
            _ if queue.ready => {}
            QUEUE_SIZE => queue.size = value,
            _ => {
                for (index, register) in QUEUE_ADDRESSES.into_iter().enumerate() {
                    if offset == register || offset == register + 4 {
                        let upper = u32::from(offset != register);
                        set_half(&mut queue.addresses[index], upper, value);
                    }
                }
            }
        }
    }

    pub fn is_working(&self, queue: usize) -> bool {
        self.status & STATUS_DRIVER_OK != 0
            && self.status & STATUS_NEEDS_RESET == 0
            && self.queues[queue].ready
    }

    /// Se para y avisa al driver.
    pub fn give_up(&mut self) {
        self.status |= STATUS_NEEDS_RESET;
        self.interrupt |= INTERRUPT_CONFIGURATION;
    }

    /// Saca la siguiente petición, si la hay.
    pub fn take(&mut self, index: usize, ram: &Memory) -> Result<Option<Chain>, BrokenQueue> {
        let queue = &mut self.queues[index];
        if !queue.size.is_power_of_two() || queue.size > MAX_QUEUE {
            return Err(BrokenQueue);
        }
        let size = queue.size as u16;
        let available = queue.addresses[1];
        let pending = read_u16(ram, at(available, 2)?)?.wrapping_sub(queue.seen);
        if pending > size {
            return Err(BrokenQueue);
        }
        if pending == 0 {
            return Ok(None);
        }
        let slot = u64::from(queue.seen % size);
        let head = read_u16(ram, at(available, 4 + 2 * slot)?)?;
        let buffers = chain(ram, queue.addresses[0], head, size)?;
        queue.seen = queue.seen.wrapping_add(1);
        Ok(Some(Chain { head, buffers }))
    }

    /// Devuelve una petición atendida, con cuántos bytes se han escrito en su memoria.
    pub fn give_back(
        &mut self,
        index: usize,
        ram: &mut Memory,
        chain: &Chain,
        written: usize,
    ) -> Result<(), BrokenQueue> {
        let queue = &mut self.queues[index];
        let written = u32::try_from(written).map_err(|_| BrokenQueue)?;
        let [_, available, used] = queue.addresses;
        let slot = u64::from(queue.returned % queue.size as u16);
        let mut entry = [0; 8];
        entry[..4].copy_from_slice(&u32::from(chain.head).to_le_bytes());
        entry[4..].copy_from_slice(&written.to_le_bytes());
        put(ram, at(used, 4 + 8 * slot)?, &entry)?;
        queue.returned = queue.returned.wrapping_add(1);
        put(ram, at(used, 2)?, &queue.returned.to_le_bytes())?;
        if read_u16(ram, available)? & NO_INTERRUPT == 0 {
            self.interrupt |= INTERRUPT_USED;
        }
        Ok(())
    }
}

/// Los trozos de memoria de una petición.
fn chain(ram: &Memory, table: u64, head: u16, size: u16) -> Result<Vec<Buffer>, BrokenQueue> {
    let mut buffers = Vec::new();
    let mut index = head;
    loop {
        // Más trozos que descriptores solo puede ser un círculo.
        if index >= size || buffers.len() == usize::from(size) {
            return Err(BrokenQueue);
        }
        let address = at(table, u64::from(index) * DESCRIPTOR_SIZE)?;
        let descriptor = ram
            .get(address, DESCRIPTOR_SIZE as usize)
            .ok_or(BrokenQueue)?;
        let flags = u16::from_le_bytes([descriptor[12], descriptor[13]]);
        buffers.push(Buffer {
            address: u64::from_le_bytes(first(descriptor)),
            length: u32::from_le_bytes(first(&descriptor[8..])) as usize,
            writable: flags & DESCRIPTOR_WRITE != 0,
        });
        if flags & DESCRIPTOR_NEXT == 0 {
            return Ok(buffers);
        }
        index = u16::from_le_bytes([descriptor[14], descriptor[15]]);
    }
}

pub(crate) fn half(value: u64, select: u32) -> u32 {
    match select {
        0 => value as u32,
        1 => (value >> 32) as u32,
        _ => 0,
    }
}

fn set_half(value: &mut u64, select: u32, half: u32) {
    match select {
        0 => *value = *value >> 32 << 32 | u64::from(half),
        1 => *value = *value << 32 >> 32 | u64::from(half) << 32,
        _ => {}
    }
}

fn at(base: u64, offset: u64) -> Result<u64, BrokenQueue> {
    base.checked_add(offset).ok_or(BrokenQueue)
}

pub(crate) fn put(memory: &mut Memory, address: u64, bytes: &[u8]) -> Result<(), BrokenQueue> {
    memory.write(address, bytes).map_err(|_| BrokenQueue)
}

fn read_u16(ram: &Memory, address: u64) -> Result<u16, BrokenQueue> {
    ram.get(address, 2)
        .map(|bytes| u16::from_le_bytes(first(bytes)))
        .ok_or(BrokenQueue)
}

/// Los primeros `N` bytes; quien llama ya sabe que los hay.
pub(crate) fn first<const N: usize>(bytes: &[u8]) -> [u8; N] {
    let mut copy = [0; N];
    copy.copy_from_slice(&bytes[..N]);
    copy
}

/// Un driver de mentira, para probar los dispositivos sin una máquina alrededor.
#[cfg(test)]
pub(crate) mod rig {
    use super::*;

    pub const SIZE: u16 = 8;

    /// Donde un driver deja la cola `index`: descriptores, pendientes y atendidos.
    pub fn addresses(index: usize) -> [u64; 3] {
        let base = 0x1000 * index as u64;
        [base, base + 0x400, base + 0x800]
    }

    /// Escribe en los registros lo que hace falta para arrancar un dispositivo.
    pub fn start(queues: usize, features: u64, mut write: impl FnMut(u64, u32)) {
        for (select, value) in [(0, features as u32), (1, (features >> 32) as u32)] {
            write(DRIVER_FEATURES_SELECT, select);
            write(DRIVER_FEATURES, value);
        }
        write(STATUS, STATUS_FEATURES_OK | 3);
        for queue in 0..queues {
            write(QUEUE_SELECT, queue as u32);
            write(QUEUE_SIZE, u32::from(SIZE));
            for (register, address) in QUEUE_ADDRESSES.into_iter().zip(addresses(queue)) {
                write(register, address as u32);
                write(register + 4, 0);
            }
            write(QUEUE_READY, 1);
        }
        write(STATUS, STATUS_FEATURES_OK | STATUS_DRIVER_OK | 3);
    }

    pub fn describe(
        ram: &mut Memory,
        queue: usize,
        index: u16,
        buffer: &Buffer,
        next: Option<u16>,
    ) {
        let [descriptors, ..] = addresses(queue);
        let mut flags = if buffer.writable { DESCRIPTOR_WRITE } else { 0 };
        if next.is_some() {
            flags |= DESCRIPTOR_NEXT;
        }
        let mut bytes = Vec::from(buffer.address.to_le_bytes());
        bytes.extend((buffer.length as u32).to_le_bytes());
        bytes.extend(flags.to_le_bytes());
        bytes.extend(next.unwrap_or(0).to_le_bytes());
        ram.write(descriptors + 16 * u64::from(index), &bytes)
            .unwrap();
    }

    /// Deja pendiente la petición que empieza en ese descriptor; `sent` es cuántas iban ya.
    pub fn offer(ram: &mut Memory, queue: usize, sent: u16, head: u16) {
        let [_, available, _] = addresses(queue);
        let slot = u64::from(sent % SIZE);
        ram.write(available + 4 + 2 * slot, &head.to_le_bytes())
            .unwrap();
        ram.write(available + 2, &(sent + 1).to_le_bytes()).unwrap();
    }

    /// Cuántas peticiones se han devuelto.
    pub fn returned(ram: &Memory, queue: usize) -> u16 {
        read_u16(ram, addresses(queue)[2] + 2).unwrap()
    }

    /// El descriptor y los bytes escritos de la petición devuelta en esa posición.
    pub fn returned_entry(ram: &Memory, queue: usize, slot: u64) -> (u32, u32) {
        let entry = ram.get(addresses(queue)[2] + 4 + 8 * slot, 8).unwrap();
        (
            u32::from_le_bytes(first(entry)),
            u32::from_le_bytes(first(&entry[4..])),
        )
    }
}
