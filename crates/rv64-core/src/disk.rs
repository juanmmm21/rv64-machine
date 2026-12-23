//! Un disco virtio por MMIO, como los de la placa `virt` de QEMU (virtio 1.2, sin el modo
//! heredado), en la primera de sus ranuras.
//!
//! Las peticiones se atienden en el momento del aviso: el tiempo sigue saliendo solo de lo
//! ejecutado. Lo que sí se modela es lo que importa a un sistema de ficheros: una escritura está en
//! la caché del disco, y se pierde en un corte de corriente, hasta que se pide vaciarla.

use std::collections::{BTreeMap, VecDeque};

use crate::memory::Memory;

pub const DISK_BASE: u64 = 0x1000_1000;
pub const DISK_SIZE: u64 = 0x1000;
/// Número de fuente del disco en el PLIC.
pub const DISK_SOURCE: usize = 1;
pub const SECTOR_SIZE: usize = 512;

const MAGIC_VALUE: u64 = 0x000;
const VERSION: u64 = 0x004;
const DEVICE_ID: u64 = 0x008;
const VENDOR_ID: u64 = 0x00c;
const DEVICE_FEATURES: u64 = 0x010;
const DEVICE_FEATURES_SELECT: u64 = 0x014;
const DRIVER_FEATURES: u64 = 0x020;
const DRIVER_FEATURES_SELECT: u64 = 0x024;
const QUEUE_SELECT: u64 = 0x030;
const QUEUE_SIZE_MAX: u64 = 0x034;
const QUEUE_SIZE: u64 = 0x038;
const QUEUE_READY: u64 = 0x044;
const QUEUE_NOTIFY: u64 = 0x050;
const INTERRUPT_STATUS: u64 = 0x060;
const INTERRUPT_ACKNOWLEDGE: u64 = 0x064;
const STATUS: u64 = 0x070;
/// Tres direcciones de 64 bits, en dos mitades: descriptores, pendientes y atendidos.
const QUEUE_ADDRESSES: [u64; 3] = [0x080, 0x090, 0x0a0];
const CAPACITY: u64 = 0x100;

const MAGIC: u32 = u32::from_le_bytes(*b"virt");
const BLOCK_DEVICE: u32 = 2;
const VENDOR: u32 = u32::from_le_bytes(*b"vitr");
const MAX_QUEUE: u32 = 128;

const FEATURE_FLUSH: u64 = 1 << 9;
const FEATURE_VERSION_1: u64 = 1 << 32;
const FEATURES: u64 = FEATURE_FLUSH | FEATURE_VERSION_1;

const STATUS_DRIVER_OK: u32 = 4;
const STATUS_FEATURES_OK: u32 = 8;
const STATUS_NEEDS_RESET: u32 = 64;

const INTERRUPT_USED: u32 = 1;
const INTERRUPT_CONFIGURATION: u32 = 2;

const DESCRIPTOR_SIZE: u64 = 16;
const DESCRIPTOR_NEXT: u16 = 1;
const DESCRIPTOR_WRITE: u16 = 2;
const NO_INTERRUPT: u16 = 1;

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

/// La cola de peticiones está mal: el disco se para hasta que lo reinicien.
#[derive(Clone, Copy, Debug)]
struct BrokenQueue;

/// Todo lo del disco menos su contenido.
#[derive(Clone, Debug, Default)]
pub(crate) struct DiskState {
    status: u32,
    features: u64,
    device_features_select: u32,
    driver_features_select: u32,
    queue_select: u32,
    queue_size: u32,
    queue_ready: bool,
    queue: [u64; 3],
    /// Peticiones de la cola que ya se han atendido, contando desde el arranque del driver.
    seen: u16,
    interrupt: u32,
    /// Lo que había en cada sector escrito desde el último vaciado: si se va la luz, sigue ahí.
    unflushed: BTreeMap<u64, [u8; SECTOR_SIZE]>,
    accesses: VecDeque<Access>,
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub(crate) contents: Memory,
    pub(crate) state: DiskState,
}

struct Buffer {
    address: u64,
    length: usize,
    writable: bool,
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
        self.state.interrupt != 0
    }

    fn capacity(&self) -> u64 {
        (self.contents.len() / SECTOR_SIZE) as u64
    }

    pub(crate) fn read(&self, offset: u64) -> u32 {
        let state = &self.state;
        match offset {
            MAGIC_VALUE => MAGIC,
            VERSION => 2,
            DEVICE_ID => BLOCK_DEVICE,
            VENDOR_ID => VENDOR,
            DEVICE_FEATURES => half(FEATURES, state.device_features_select),
            QUEUE_SIZE_MAX if state.queue_select == 0 => MAX_QUEUE,
            QUEUE_READY if state.queue_select == 0 => u32::from(state.queue_ready),
            INTERRUPT_STATUS => state.interrupt,
            STATUS => state.status,
            CAPACITY => half(self.capacity(), 0),
            _ if offset == CAPACITY + 4 => half(self.capacity(), 1),
            _ => 0,
        }
    }

    pub(crate) fn write(&mut self, offset: u64, value: u32, ram: &mut Memory, now: u64) {
        let state = &mut self.state;
        match offset {
            DEVICE_FEATURES_SELECT => state.device_features_select = value,
            DRIVER_FEATURES_SELECT => state.driver_features_select = value,
            // Una vez acordadas, no se cambian.
            DRIVER_FEATURES if state.status & STATUS_FEATURES_OK == 0 => {
                set_half(&mut state.features, state.driver_features_select, value);
            }
            QUEUE_SELECT => state.queue_select = value,
            QUEUE_NOTIFY if value == 0 => self.serve(ram, now),
            INTERRUPT_ACKNOWLEDGE => state.interrupt &= !value,
            STATUS if value == 0 => self.reset(),
            STATUS => {
                state.status = value;
                // Sin la versión 1 no hay acuerdo, y pedir algo que no se ofrece tampoco vale.
                if state.features & FEATURE_VERSION_1 == 0 || state.features & !FEATURES != 0 {
                    state.status &= !STATUS_FEATURES_OK;
                }
            }
            _ if state.queue_select != 0 => {}
            QUEUE_READY => state.queue_ready = value & 1 != 0,
            // Con la cola en marcha, lo que la describe no se toca.
            _ if state.queue_ready => {}
            QUEUE_SIZE => state.queue_size = value,
            _ => {
                for (index, register) in QUEUE_ADDRESSES.into_iter().enumerate() {
                    if offset == register || offset == register + 4 {
                        let upper = u32::from(offset != register);
                        set_half(&mut state.queue[index], upper, value);
                    }
                }
            }
        }
    }

    fn reset(&mut self) {
        // La caché del disco no es cosa del driver: sobrevive a un reinicio.
        self.state = DiskState {
            unflushed: std::mem::take(&mut self.state.unflushed),
            accesses: std::mem::take(&mut self.state.accesses),
            ..DiskState::default()
        };
    }

    fn serve(&mut self, ram: &mut Memory, now: u64) {
        let state = &self.state;
        let working = state.status & STATUS_DRIVER_OK != 0
            && state.status & STATUS_NEEDS_RESET == 0
            && state.queue_ready;
        if working && self.serve_queue(ram, now).is_err() {
            self.state.status |= STATUS_NEEDS_RESET;
            self.state.interrupt |= INTERRUPT_CONFIGURATION;
        }
    }

    fn serve_queue(&mut self, ram: &mut Memory, now: u64) -> Result<(), BrokenQueue> {
        let size = self.state.queue_size;
        if !size.is_power_of_two() || size > MAX_QUEUE {
            return Err(BrokenQueue);
        }
        let size = size as u16;
        let [_, available, used] = self.state.queue;
        let pending = read_u16(ram, at(available, 2)?)?.wrapping_sub(self.state.seen);
        if pending > size {
            return Err(BrokenQueue);
        }
        for _ in 0..pending {
            let slot = u64::from(self.state.seen % size);
            let head = read_u16(ram, at(available, 4 + 2 * slot)?)?;
            let buffers = self.chain(ram, head, size)?;
            let written = self.request(ram, &buffers, now)?;
            let mut entry = [0; 8];
            entry[..4].copy_from_slice(&u32::from(head).to_le_bytes());
            entry[4..].copy_from_slice(&written.to_le_bytes());
            put(ram, at(used, 4 + 8 * slot)?, &entry)?;
            self.state.seen = self.state.seen.wrapping_add(1);
            put(ram, at(used, 2)?, &self.state.seen.to_le_bytes())?;
        }
        if pending > 0 && read_u16(ram, available)? & NO_INTERRUPT == 0 {
            self.state.interrupt |= INTERRUPT_USED;
        }
        Ok(())
    }

    /// Los trozos de memoria de una petición.
    fn chain(&self, ram: &Memory, head: u16, size: u16) -> Result<Vec<Buffer>, BrokenQueue> {
        let mut buffers = Vec::new();
        let mut index = head;
        loop {
            // Más trozos que descriptores solo puede ser un círculo.
            if index >= size || buffers.len() == usize::from(size) {
                return Err(BrokenQueue);
            }
            let address = at(self.state.queue[0], u64::from(index) * DESCRIPTOR_SIZE)?;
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

    /// Atiende una petición: una cabecera, los datos y un byte para contar cómo ha ido. Devuelve
    /// cuántos bytes ha escrito en la memoria.
    fn request(
        &mut self,
        ram: &mut Memory,
        buffers: &[Buffer],
        now: u64,
    ) -> Result<u32, BrokenQueue> {
        let mut input = Vec::new();
        for buffer in buffers.iter().filter(|buffer| !buffer.writable) {
            input.extend_from_slice(ram.get(buffer.address, buffer.length).ok_or(BrokenQueue)?);
        }
        let (header, data) = input
            .split_first_chunk::<REQUEST_HEADER>()
            .ok_or(BrokenQueue)?;
        let kind = u32::from_le_bytes(first(header));
        let sector = u64::from_le_bytes(first(&header[8..]));
        let mut room = 0usize;
        for buffer in buffers.iter().filter(|buffer| buffer.writable) {
            // Se comprueba antes de empezar: o cabe la respuesta entera, o no se da.
            ram.get(buffer.address, buffer.length).ok_or(BrokenQueue)?;
            room += buffer.length;
        }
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
        let mut left = answer.as_slice();
        for buffer in buffers.iter().filter(|buffer| buffer.writable) {
            let (chunk, after) = left.split_at(buffer.length);
            put(ram, buffer.address, chunk)?;
            left = after;
        }
        u32::try_from(answer.len()).map_err(|_| BrokenQueue)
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
            if self.state.features & FEATURE_FLUSH != 0 {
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

fn half(value: u64, select: u32) -> u32 {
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

fn put(memory: &mut Memory, address: u64, bytes: &[u8]) -> Result<(), BrokenQueue> {
    memory.write(address, bytes).map_err(|_| BrokenQueue)
}

fn read_u16(ram: &Memory, address: u64) -> Result<u16, BrokenQueue> {
    ram.get(address, 2)
        .map(|bytes| u16::from_le_bytes(first(bytes)))
        .ok_or(BrokenQueue)
}

/// Los primeros `N` bytes; quien llama ya sabe que los hay.
fn first<const N: usize>(bytes: &[u8]) -> [u8; N] {
    let mut copy = [0; N];
    copy.copy_from_slice(&bytes[..N]);
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUEUE: u32 = 8;
    const DESCRIPTORS: u64 = 0x1000;
    const AVAILABLE: u64 = 0x2000;
    const USED: u64 = 0x3000;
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
            let mut rig = Rig {
                disk: Disk::new(image.collect()),
                ram: Memory::new(0, vec![0; 0x8000]),
                sent: 0,
            };
            for (select, value) in [(0, features as u32), (1, (features >> 32) as u32)] {
                rig.write(DRIVER_FEATURES_SELECT, select);
                rig.write(DRIVER_FEATURES, value);
            }
            rig.write(STATUS, STATUS_FEATURES_OK | 3);
            rig.write(QUEUE_SIZE, QUEUE);
            for (register, address) in
                QUEUE_ADDRESSES
                    .into_iter()
                    .zip([DESCRIPTORS, AVAILABLE, USED])
            {
                rig.write(register, address as u32);
                rig.write(register + 4, 0);
            }
            rig.write(QUEUE_READY, 1);
            let status = rig.disk.read(STATUS);
            rig.write(STATUS, status | STATUS_DRIVER_OK);
            rig
        }

        fn write(&mut self, offset: u64, value: u32) {
            self.disk.write(offset, value, &mut self.ram, 77);
        }

        fn describe(&mut self, index: u64, address: u64, length: u32, flags: u16, next: u16) {
            let mut bytes = Vec::new();
            bytes.extend(address.to_le_bytes());
            bytes.extend(length.to_le_bytes());
            bytes.extend(flags.to_le_bytes());
            bytes.extend(next.to_le_bytes());
            self.ram.write(DESCRIPTORS + 16 * index, &bytes).unwrap();
        }

        fn send(&mut self) {
            let slot = u64::from(self.sent % QUEUE as u16);
            self.ram.write(AVAILABLE + 4 + 2 * slot, &[0, 0]).unwrap();
            self.sent += 1;
            let sent = self.sent.to_le_bytes();
            self.ram.write(AVAILABLE + 2, &sent).unwrap();
            self.write(QUEUE_NOTIFY, 0);
        }

        fn request(&mut self, kind: u32, sector: u64, length: u32) -> u8 {
            let mut header = Vec::from(u64::from(kind).to_le_bytes());
            header.extend(sector.to_le_bytes());
            self.ram.write(HEADER, &header).unwrap();
            self.ram.write(RESULT, &[0xff]).unwrap();
            let incoming = if kind == REQUEST_READ {
                DESCRIPTOR_WRITE
            } else {
                0
            };
            self.describe(0, HEADER, 16, DESCRIPTOR_NEXT, 1);
            self.describe(1, DATA, length, DESCRIPTOR_NEXT | incoming, 2);
            self.describe(2, RESULT, 1, DESCRIPTOR_WRITE, 0);
            self.send();
            self.ram.get(RESULT, 1).unwrap()[0]
        }

        fn write_sector(&mut self, sector: u64, byte: u8) {
            self.ram.write(DATA, &[byte; SECTOR_SIZE]).unwrap();
            let result = self.request(REQUEST_WRITE, sector, SECTOR_SIZE as u32);
            assert_eq!(result, RESULT_OK);
        }
    }

    #[test]
    fn what_is_written_can_be_read_back() {
        let mut rig = Rig::new(FEATURES);
        rig.write_sector(3, 0xaa);
        assert_eq!(rig.request(REQUEST_READ, 2, 1536), RESULT_OK);
        let data = rig.ram.get(DATA, 1536).unwrap();
        let sectors: Vec<u8> = data.chunks(SECTOR_SIZE).map(|chunk| chunk[511]).collect();
        assert_eq!(sectors, [2, 0xaa, 4]);
        // Dos atendidas, y la segunda ha escrito los datos y el resultado.
        assert_eq!(read_u16(&rig.ram, USED + 2).unwrap(), 2);
        assert_eq!(rig.ram.get(USED + 12 + 4, 4).unwrap(), [1, 6, 0, 0]);
        let accesses: Vec<_> = rig.disk.accesses().map(|access| access.sectors).collect();
        assert_eq!(accesses, [1, 3]);
    }

    #[test]
    fn it_interrupts_until_it_is_acknowledged() {
        let mut rig = Rig::new(FEATURES);
        assert!(!rig.disk.interrupting());
        rig.write_sector(0, 1);
        assert_eq!(rig.disk.read(INTERRUPT_STATUS), INTERRUPT_USED);
        rig.write(INTERRUPT_ACKNOWLEDGE, INTERRUPT_USED);
        assert!(!rig.disk.interrupting());
        rig.ram.write(AVAILABLE, &[1, 0]).unwrap();
        rig.write_sector(0, 1);
        assert!(!rig.disk.interrupting());
    }

    #[test]
    fn a_power_cut_loses_what_was_not_flushed() {
        let mut rig = Rig::new(FEATURES);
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
        let mut rig = Rig::new(FEATURES);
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
            |rig| rig.describe(0, HEADER, 16, DESCRIPTOR_NEXT, 0),
            |rig| rig.describe(0, HEADER, 16, DESCRIPTOR_NEXT, 200),
            |rig| rig.describe(0, u64::MAX, 16, 0, 0),
            // Sin sitio para contestar.
            |rig| rig.describe(0, HEADER, 16, 0, 0),
            |rig| rig.sent = 100,
        ];
        for breakage in breakages {
            let mut rig = Rig::new(FEATURES);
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
        for features in [0, FEATURE_FLUSH, FEATURES | 1] {
            let rig = Rig::new(features);
            assert_eq!(rig.disk.read(STATUS) & STATUS_FEATURES_OK, 0);
        }
        let rig = Rig::new(FEATURES);
        assert_ne!(rig.disk.read(STATUS) & STATUS_FEATURES_OK, 0);
    }
}
