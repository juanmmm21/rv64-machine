//! Un disco virtio, en la primera ranura de la placa.
//!
//! Las peticiones se atienden en el momento del aviso: el tiempo sigue saliendo solo de lo
//! ejecutado. Lo que sí se modela es lo que importa a un sistema de ficheros: una escritura está en
//! la caché del disco, y se pierde en un corte de corriente, hasta que se pide vaciarla.

use std::collections::{BTreeMap, VecDeque};

use crate::memory::Memory;
use crate::virtio::{
    BrokenQueue, CONFIGURATION, Chain, FEATURE_VERSION_1, Identity, Request, Transport, first,
    half, put,
};

pub const DISK_BASE: u64 = 0x1000_1000;
/// Número de fuente del disco en el PLIC.
pub const DISK_SOURCE: usize = 1;
pub const SECTOR_SIZE: usize = 512;

/// La capacidad, en sectores de 512 bytes.
const CAPACITY: u64 = CONFIGURATION;

const FEATURE_FLUSH: u64 = 1 << 9;
const IDENTITY: Identity = Identity {
    device: 2,
    features: FEATURE_FLUSH | FEATURE_VERSION_1,
};

const REQUEST_HEADER: usize = 16;
const REQUEST_READ: u32 = 0;
const REQUEST_WRITE: u32 = 1;
const REQUEST_FLUSH: u32 = 4;
const RESULT_OK: u8 = 0;
const RESULT_ERROR: u8 = 1;
const RESULT_UNSUPPORTED: u8 = 2;

const REMEMBERED_ACCESSES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessKind {
    Read,
    Write,
    Flush,
}

/// Algo que se le ha pedido al disco, para quien mire desde fuera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub kind: AccessKind,
    pub sector: u64,
    pub sectors: u64,
    /// `mtime` cuando se atendió.
    pub time: u64,
}

/// Todo lo del disco menos su contenido.
#[derive(Clone, Debug, Default)]
pub(crate) struct DiskState {
    transport: Transport<1>,
    /// Lo que había en cada sector escrito desde el último vaciado: si se va la luz, sigue ahí.
    unflushed: BTreeMap<u64, [u8; SECTOR_SIZE]>,
    accesses: VecDeque<Access>,
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub(crate) contents: Memory,
    pub(crate) state: DiskState,
}

impl Disk {
    /// Lo que no llena un sector se queda fuera.
    pub fn new(mut image: Vec<u8>) -> Disk {
        image.truncate(image.len() / SECTOR_SIZE * SECTOR_SIZE);
        Disk {
            contents: Memory::new(0, image),
            state: DiskState::default(),
        }
    }

    /// Lo que se lee ahora mismo del disco.
    pub fn contents(&self) -> &[u8] {
        self.contents
            .get(0, self.contents.len())
            .unwrap_or_default()
    }

    /// Lo que quedaría en el disco si se fuera la luz ahora: sin nada de lo que no se ha vaciado.
    pub fn after_power_cut(&self) -> Vec<u8> {
        let mut image = self.contents().to_vec();
        for (sector, before) in &self.state.unflushed {
            let start = *sector as usize * SECTOR_SIZE;
            image[start..start + SECTOR_SIZE].copy_from_slice(before);
        }
        image
    }

    /// Lo último que se le ha pedido, por orden.
    pub fn accesses(&self) -> impl DoubleEndedIterator<Item = &Access> {
        self.state.accesses.iter()
    }

    pub(crate) fn interrupting(&self) -> bool {
        self.state.transport.interrupting()
    }

    fn capacity(&self) -> u64 {
        (self.contents.len() / SECTOR_SIZE) as u64
    }

    pub(crate) fn read(&self, offset: u64) -> u32 {
        match offset {
            CAPACITY => half(self.capacity(), 0),
            _ if offset == CAPACITY + 4 => half(self.capacity(), 1),
            _ => self.state.transport.read(offset, &IDENTITY),
        }
    }

    pub(crate) fn write(&mut self, offset: u64, value: u32, ram: &mut Memory, now: u64) {
        match self.state.transport.write(offset, value, &IDENTITY) {
            Request::Nothing => {}
            Request::Serve(_) => {
                if self.serve(ram, now).is_err() {
                    self.state.transport.give_up();
                }
            }
            // La caché del disco no es cosa del driver: sobrevive a un reinicio.
            Request::Reset => self.state.transport = Transport::default(),
        }
    }

    fn serve(&mut self, ram: &mut Memory, now: u64) -> Result<(), BrokenQueue> {
        while let Some(chain) = self.state.transport.take(0, ram)? {
            let written = self.request(ram, &chain, now)?;
            self.state.transport.give_back(0, ram, &chain, written)?;
        }
        Ok(())
    }

    /// Atiende una petición: una cabecera, los datos y un byte para contar cómo ha ido. Devuelve
    /// cuántos bytes ha escrito en la memoria.
    fn request(&mut self, ram: &mut Memory, chain: &Chain, now: u64) -> Result<usize, BrokenQueue> {
        let input = chain.read(ram)?;
        let (header, data) = input
            .split_first_chunk::<REQUEST_HEADER>()
            .ok_or(BrokenQueue)?;
        let kind = u32::from_le_bytes(first(header));
        let sector = u64::from_le_bytes(first(&header[8..]));
        // Se comprueba antes de empezar: o cabe la respuesta entera, o no se da.
        let room = chain.room(ram)?;
        let room = room.checked_sub(1).ok_or(BrokenQueue)?;

        let (mut answer, result) = match kind {
            REQUEST_READ => match self.sectors(sector, room) {
                Some(contents) => (contents.to_vec(), RESULT_OK),
                None => (vec![0; room], RESULT_ERROR),
            },
            REQUEST_WRITE if self.sectors(sector, data.len()).is_some() => {
                self.write_sectors(sector, data)?;
                (vec![0; room], RESULT_OK)
            }
            REQUEST_WRITE => (vec![0; room], RESULT_ERROR),
            REQUEST_FLUSH => {
                self.state.unflushed.clear();
                (vec![0; room], RESULT_OK)
            }
            _ => (vec![0; room], RESULT_UNSUPPORTED),
        };
        if result == RESULT_OK {
            let (kind, length) = match kind {
                REQUEST_READ => (AccessKind::Read, room),
                REQUEST_WRITE => (AccessKind::Write, data.len()),
                _ => (AccessKind::Flush, 0),
            };
            self.remember(Access {
                kind,
                sector,
                sectors: (length / SECTOR_SIZE) as u64,
                time: now,
            });
        }
        answer.push(result);
        chain.write(ram, &answer)?;
        Ok(answer.len())
    }

    /// Sectores enteros, si existen todos.
    fn sectors(&self, sector: u64, length: usize) -> Option<&[u8]> {
        let start = sector.checked_mul(SECTOR_SIZE as u64)?;
        length
            .is_multiple_of(SECTOR_SIZE)
            .then(|| self.contents.get(start, length))?
    }

    fn write_sectors(&mut self, sector: u64, data: &[u8]) -> Result<(), BrokenQueue> {
        let (chunks, _) = data.as_chunks::<SECTOR_SIZE>();
        for (sector, chunk) in (sector..).zip(chunks) {
            let start = sector * SECTOR_SIZE as u64;
            // A quien no sabe pedir que se vacíe la caché, el disco le escribe sin ella.
            if self.state.transport.has_feature(FEATURE_FLUSH) {
                let before = self.contents.get(start, SECTOR_SIZE).ok_or(BrokenQueue)?;
                let before = first(before);
                self.state.unflushed.entry(sector).or_insert(before);
            }
            put(&mut self.contents, start, chunk)?;
        }
        Ok(())
    }

    fn remember(&mut self, access: Access) {
        if self.state.accesses.len() == REMEMBERED_ACCESSES {
            self.state.accesses.pop_front();
        }
        self.state.accesses.push_back(access);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::virtio::{
        Buffer, INTERRUPT_ACKNOWLEDGE, INTERRUPT_CONFIGURATION, INTERRUPT_STATUS, INTERRUPT_USED,
        QUEUE_NOTIFY, STATUS, STATUS_FEATURES_OK, STATUS_NEEDS_RESET, rig,
    };

    const HEADER: u64 = 0x4000;
    const RESULT: u64 = 0x4010;
    const DATA: u64 = 0x5000;

    struct Rig {
        disk: Disk,
        ram: Memory,
        sent: u16,
    }

    impl Rig {
        fn new(features: u64) -> Rig {
            let image = (0..8 * SECTOR_SIZE).map(|at| (at / SECTOR_SIZE) as u8);
            let mut disk = Disk::new(image.collect());
            let mut ram = Memory::new(0, vec![0; 0x8000]);
            rig::start(1, features, |offset, value| {
                disk.write(offset, value, &mut ram, 77);
            });
            Rig { disk, ram, sent: 0 }
        }

        fn write(&mut self, offset: u64, value: u32) {
            self.disk.write(offset, value, &mut self.ram, 77);
        }

        fn describe(
            &mut self,
            index: u16,
            address: u64,
            length: usize,
            writable: bool,
            next: Option<u16>,
        ) {
            let buffer = Buffer {
                address,
                length,
                writable,
            };
            rig::describe(&mut self.ram, 0, index, &buffer, next);
        }

        fn send(&mut self) {
            rig::offer(&mut self.ram, 0, self.sent, 0);
            self.sent += 1;
            self.write(QUEUE_NOTIFY, 0);
        }

        fn request(&mut self, kind: u32, sector: u64, length: usize) -> u8 {
            let mut header = Vec::from(u64::from(kind).to_le_bytes());
            header.extend(sector.to_le_bytes());
            self.ram.write(HEADER, &header).unwrap();
            self.ram.write(RESULT, &[0xff]).unwrap();
            self.describe(0, HEADER, 16, false, Some(1));
            self.describe(1, DATA, length, kind == REQUEST_READ, Some(2));
            self.describe(2, RESULT, 1, true, None);
            self.send();
            self.ram.get(RESULT, 1).unwrap()[0]
        }

        fn write_sector(&mut self, sector: u64, byte: u8) {
            self.ram.write(DATA, &[byte; SECTOR_SIZE]).unwrap();
            let result = self.request(REQUEST_WRITE, sector, SECTOR_SIZE);
            assert_eq!(result, RESULT_OK);
        }
    }

    #[test]
    fn what_is_written_can_be_read_back() {
        let mut rig = Rig::new(IDENTITY.features);
        rig.write_sector(3, 0xaa);
        assert_eq!(rig.request(REQUEST_READ, 2, 1536), RESULT_OK);
        let data = rig.ram.get(DATA, 1536).unwrap();
        let sectors: Vec<u8> = data.chunks(SECTOR_SIZE).map(|chunk| chunk[511]).collect();
        assert_eq!(sectors, [2, 0xaa, 4]);
        // Dos atendidas, y la segunda ha escrito los datos y el resultado.
        assert_eq!(rig::returned(&rig.ram, 0), 2);
        assert_eq!(rig::returned_entry(&rig.ram, 0, 1), (0, 1537));
        let accesses: Vec<_> = rig.disk.accesses().map(|access| access.sectors).collect();
        assert_eq!(accesses, [1, 3]);
    }

    #[test]
    fn it_interrupts_until_it_is_acknowledged() {
        let mut rig = Rig::new(IDENTITY.features);
        assert!(!rig.disk.interrupting());
        rig.write_sector(0, 1);
        assert_eq!(rig.disk.read(INTERRUPT_STATUS), INTERRUPT_USED);
        rig.write(INTERRUPT_ACKNOWLEDGE, INTERRUPT_USED);
        assert!(!rig.disk.interrupting());
        rig.ram.write(rig::addresses(0)[1], &[1, 0]).unwrap();
        rig.write_sector(0, 1);
        assert!(!rig.disk.interrupting());
    }

    #[test]
    fn a_power_cut_loses_what_was_not_flushed() {
        let mut rig = Rig::new(IDENTITY.features);
        rig.write_sector(1, 0xaa);
        assert_eq!(rig.request(REQUEST_FLUSH, 0, 0), RESULT_OK);
        rig.write_sector(1, 0xbb);
        rig.write_sector(1, 0xcc);
        rig.write_sector(2, 0xdd);
        // Reiniciar el driver no vacía la caché.
        rig.write(STATUS, 0);
        let survivors = rig.disk.after_power_cut();
        assert_eq!(survivors[SECTOR_SIZE], 0xaa);
        assert_eq!(survivors[2 * SECTOR_SIZE], 2);
        assert_eq!(rig.disk.contents()[SECTOR_SIZE], 0xcc);
    }

    #[test]
    fn without_flush_every_write_is_final() {
        let mut rig = Rig::new(FEATURE_VERSION_1);
        rig.write_sector(1, 0xaa);
        assert_eq!(rig.disk.after_power_cut()[SECTOR_SIZE], 0xaa);
    }

    #[test]
    fn impossible_requests_are_refused_and_change_nothing() {
        let mut rig = Rig::new(IDENTITY.features);
        let before = rig.disk.contents().to_vec();
        assert_eq!(rig.request(REQUEST_WRITE, 8, 512), RESULT_ERROR);
        assert_eq!(rig.request(REQUEST_WRITE, 7, 1024), RESULT_ERROR);
        assert_eq!(rig.request(REQUEST_WRITE, u64::MAX / 8, 512), RESULT_ERROR);
        assert_eq!(rig.request(REQUEST_READ, 0, 100), RESULT_ERROR);
        assert_eq!(rig.request(99, 0, 512), RESULT_UNSUPPORTED);
        assert!(rig.disk.contents() == before);
        assert_eq!(rig.disk.accesses().count(), 0);
        assert_eq!(rig.disk.read(STATUS) & STATUS_NEEDS_RESET, 0);
    }

    #[test]
    fn a_broken_queue_stops_the_disk_until_it_is_reset() {
        type Breakage = fn(&mut Rig);
        let breakages: [Breakage; 5] = [
            // Un círculo.
            |rig| rig.describe(0, HEADER, 16, false, Some(0)),
            |rig| rig.describe(0, HEADER, 16, false, Some(200)),
            |rig| rig.describe(0, u64::MAX, 16, false, None),
            // Sin sitio para contestar.
            |rig| rig.describe(0, HEADER, 16, false, None),
            |rig| rig.sent = 100,
        ];
        for breakage in breakages {
            let mut rig = Rig::new(IDENTITY.features);
            breakage(&mut rig);
            rig.send();
            assert_ne!(rig.disk.read(STATUS) & STATUS_NEEDS_RESET, 0);
            assert_eq!(rig.disk.read(INTERRUPT_STATUS), INTERRUPT_CONFIGURATION);
            rig.write(STATUS, 0);
            assert_eq!(rig.disk.read(STATUS), 0);
            assert!(!rig.disk.interrupting());
        }
    }

    #[test]
    fn a_driver_that_does_not_speak_version_1_gets_no_agreement() {
        for features in [0, FEATURE_FLUSH, IDENTITY.features | 1] {
            let rig = Rig::new(features);
            assert_eq!(rig.disk.read(STATUS) & STATUS_FEATURES_OK, 0);
        }
        let rig = Rig::new(IDENTITY.features);
        assert_ne!(rig.disk.read(STATUS) & STATUS_FEATURES_OK, 0);
    }
}
