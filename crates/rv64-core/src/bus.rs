//! Memoria física: la RAM y los dispositivos, en las direcciones de la placa `virt` de QEMU para
//! que el mismo núcleo arranque en los dos sitios.

use crate::clint::{CLINT_BASE, CLINT_SIZE, Clint};
use crate::plic::{PLIC_BASE, PLIC_SIZE, Plic};
use crate::uart::{UART_BASE, UART_SIZE, UART_SOURCE, Uart};

pub const RAM_BASE: u64 = 0x8000_0000;
/// Dispositivo de apagado (`sifive_test` en QEMU).
pub const FINISHER_BASE: u64 = 0x0010_0000;
const FINISHER_SIZE: u64 = 0x1000;

/// En qué trozos se apunta lo escrito.
pub(crate) const RAM_PAGE: usize = 4096;

/// No hay nada en esa dirección física, o no admite ese tamaño de acceso.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessFault;

#[derive(Clone, Debug)]
pub struct Bus {
    ram: Vec<u8>,
    /// Un bit por página de RAM en la que se ha escrito desde la última vez que se preguntó.
    written: Vec<u64>,
    uart: Uart,
    plic: Plic,
    pub clint: Clint,
    /// Última palabra escrita en el dispositivo de apagado.
    pub finisher: Option<u32>,
}

#[derive(Clone, Debug)]
pub(crate) struct Devices {
    uart: Uart,
    plic: Plic,
    clint: Clint,
    finisher: Option<u32>,
}

impl Bus {
    pub fn new(ram_size: usize) -> Bus {
        Bus {
            ram: vec![0; ram_size],
            written: vec![0; ram_size.div_ceil(RAM_PAGE).div_ceil(64)],
            uart: Uart::default(),
            plic: Plic::default(),
            clint: Clint::default(),
            finisher: None,
        }
    }

    pub fn ram_size(&self) -> usize {
        self.ram.len()
    }

    /// El rango de RAM que ocupa un acceso, si cabe entero.
    fn ram_range(&self, address: u64, length: usize) -> Option<std::ops::Range<usize>> {
        let start = usize::try_from(address.checked_sub(RAM_BASE)?).ok()?;
        let end = start.checked_add(length)?;
        (end <= self.ram.len()).then_some(start..end)
    }

    /// Bytes de la RAM, sin efectos: para inspeccionar la máquina desde fuera.
    pub fn ram(&self, address: u64, length: usize) -> Option<&[u8]> {
        self.ram_range(address, length)
            .map(|range| &self.ram[range])
    }

    pub fn write_ram(&mut self, address: u64, bytes: &[u8]) -> Result<(), AccessFault> {
        let range = self.ram_range(address, bytes.len()).ok_or(AccessFault)?;
        for page in range.start / RAM_PAGE..range.end.div_ceil(RAM_PAGE) {
            self.mark_written(page);
        }
        self.ram[range].copy_from_slice(bytes);
        Ok(())
    }

    #[inline]
    fn mark_written(&mut self, page: usize) {
        self.written[page / 64] |= 1 << (page % 64);
    }

    /// Las páginas de RAM en las que se ha escrito desde la última llamada.
    pub(crate) fn take_written_pages(&mut self) -> Vec<usize> {
        let mut pages = Vec::new();
        for (index, word) in self.written.iter_mut().enumerate() {
            let mut bits = std::mem::take(word);
            while bits != 0 {
                pages.push(index * 64 + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
        pages
    }

    pub(crate) fn page(&self, page: usize) -> &[u8] {
        let start = page * RAM_PAGE;
        &self.ram[start..self.ram.len().min(start + RAM_PAGE)]
    }

    /// Cambia una página sin apuntarla como escrita. Sin contenido, se queda a cero.
    pub(crate) fn restore_page(&mut self, page: usize, contents: Option<&[u8]>) {
        let start = page * RAM_PAGE;
        let end = self.ram.len().min(start + RAM_PAGE);
        match contents {
            Some(contents) => self.ram[start..end].copy_from_slice(contents),
            None => self.ram[start..end].fill(0),
        }
    }

    /// El estado de los dispositivos: todo menos la RAM.
    pub(crate) fn devices(&self) -> Devices {
        Devices {
            uart: self.uart.clone(),
            plic: self.plic.clone(),
            clint: self.clint.clone(),
            finisher: self.finisher,
        }
    }

    pub(crate) fn restore_devices(&mut self, devices: Devices) {
        self.uart = devices.uart;
        self.plic = devices.plic;
        self.clint = devices.clint;
        self.finisher = devices.finisher;
    }

    /// Encola bytes en el puerto serie, como si se hubieran tecleado.
    pub fn push_input(&mut self, bytes: &[u8]) {
        self.uart.push_input(bytes);
        self.plic.set_level(UART_SOURCE, self.uart.interrupting());
    }

    /// Se lleva lo que el programa ha escrito por el puerto serie desde la última llamada.
    pub fn take_output(&mut self) -> Vec<u8> {
        self.uart.take_output()
    }

    /// Bits de `mip` que ponen los dispositivos.
    pub fn pending(&self) -> u64 {
        self.clint.pending() | self.plic.pending()
    }

    pub fn is_ram(&self, address: u64, size: u64) -> bool {
        self.ram_range(address, size as usize).is_some()
    }

    pub fn load(&mut self, address: u64, size: u64) -> Result<u64, AccessFault> {
        if let Some(range) = self.ram_range(address, size as usize) {
            let mut bytes = [0; 8];
            bytes[..size as usize].copy_from_slice(&self.ram[range]);
            return Ok(u64::from_le_bytes(bytes));
        }
        self.load_device(address, size)
    }

    /// Aparte y sin integrar: casi todos los accesos son a la RAM, y con los dispositivos dentro el
    /// compilador deja de integrar `load` en la ejecución y la máquina va a la mitad de velocidad.
    #[inline(never)]
    fn load_device(&mut self, address: u64, size: u64) -> Result<u64, AccessFault> {
        // Los registros de los dispositivos no se pueden leer a medias.
        if !address.is_multiple_of(size) {
            return Err(AccessFault);
        }
        if let Some(offset) = offset_in(address, UART_BASE, UART_SIZE) {
            if size != 1 {
                return Err(AccessFault);
            }
            let value = self.uart.read(offset);
            self.plic.set_level(UART_SOURCE, self.uart.interrupting());
            return Ok(u64::from(value));
        }
        if let Some(offset) = offset_in(address, CLINT_BASE, CLINT_SIZE) {
            return Ok(self.clint.read(offset, size));
        }
        if let Some(offset) = offset_in(address, PLIC_BASE, PLIC_SIZE) {
            if size != 4 {
                return Err(AccessFault);
            }
            return Ok(u64::from(self.plic.read(offset)));
        }
        if offset_in(address, FINISHER_BASE, FINISHER_SIZE).is_some() {
            return Ok(0);
        }
        Err(AccessFault)
    }

    pub fn store(&mut self, address: u64, size: u64, value: u64) -> Result<(), AccessFault> {
        if let Some(range) = self.ram_range(address, size as usize) {
            self.mark_written(range.start / RAM_PAGE);
            self.mark_written((range.end - 1) / RAM_PAGE);
            self.ram[range].copy_from_slice(&value.to_le_bytes()[..size as usize]);
            return Ok(());
        }
        self.store_device(address, size, value)
    }

    #[inline(never)]
    fn store_device(&mut self, address: u64, size: u64, value: u64) -> Result<(), AccessFault> {
        if !address.is_multiple_of(size) {
            return Err(AccessFault);
        }
        if let Some(offset) = offset_in(address, UART_BASE, UART_SIZE) {
            if size != 1 {
                return Err(AccessFault);
            }
            self.uart.write(offset, value as u8);
            self.plic.set_level(UART_SOURCE, self.uart.interrupting());
            return Ok(());
        }
        if let Some(offset) = offset_in(address, CLINT_BASE, CLINT_SIZE) {
            self.clint.write(offset, size, value);
            return Ok(());
        }
        if let Some(offset) = offset_in(address, PLIC_BASE, PLIC_SIZE) {
            if size != 4 {
                return Err(AccessFault);
            }
            self.plic.write(offset, value as u32);
            return Ok(());
        }
        if address == FINISHER_BASE && size == 4 {
            self.finisher = Some(value as u32);
            return Ok(());
        }
        Err(AccessFault)
    }
}

fn offset_in(address: u64, base: u64, size: u64) -> Option<u64> {
    address.checked_sub(base).filter(|offset| *offset < size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accesses_that_leave_the_ram_fail() {
        let mut bus = Bus::new(16);
        assert_eq!(bus.store(RAM_BASE + 8, 8, 0x1122_3344_5566_7788), Ok(()));
        assert_eq!(bus.load(RAM_BASE + 8, 2), Ok(0x7788));
        assert_eq!(bus.load(RAM_BASE + 12, 8), Err(AccessFault));
        assert_eq!(bus.load(RAM_BASE - 1, 1), Err(AccessFault));
        assert_eq!(bus.load(u64::MAX, 8), Err(AccessFault));
        assert_eq!(bus.load(0, 4), Err(AccessFault));
    }

    #[test]
    fn written_pages_are_noted_once_even_when_a_store_crosses_two() {
        let mut bus = Bus::new(3 * RAM_PAGE);
        bus.store(RAM_BASE + RAM_PAGE as u64 - 4, 8, 1).unwrap();
        assert_eq!(bus.take_written_pages(), [0, 1]);
        assert_eq!(bus.take_written_pages(), []);
        bus.write_ram(RAM_BASE + 2 * RAM_PAGE as u64, &[1]).unwrap();
        assert_eq!(bus.take_written_pages(), [2]);
    }
}
