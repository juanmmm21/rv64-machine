//! Memoria física: la RAM y los dispositivos, en las direcciones de la placa `virt` de QEMU para
//! que el mismo núcleo arranque en los dos sitios.

use crate::clint::{CLINT_BASE, CLINT_SIZE, Clint};
use crate::uart::{UART_BASE, UART_SIZE, Uart};

pub const RAM_BASE: u64 = 0x8000_0000;
/// Dispositivo de apagado (`sifive_test` en QEMU).
pub const FINISHER_BASE: u64 = 0x0010_0000;
const FINISHER_SIZE: u64 = 0x1000;

/// No hay nada en esa dirección física, o no admite ese tamaño de acceso.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessFault;

#[derive(Clone, Debug)]
pub struct Bus {
    ram: Vec<u8>,
    pub uart: Uart,
    pub clint: Clint,
    /// Última palabra escrita en el dispositivo de apagado.
    pub finisher: Option<u32>,
}

impl Bus {
    pub fn new(ram_size: usize) -> Bus {
        Bus {
            ram: vec![0; ram_size],
            uart: Uart::default(),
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
        self.ram[range].copy_from_slice(bytes);
        Ok(())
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
        // Los registros de los dispositivos no se pueden leer a medias.
        if !address.is_multiple_of(size) {
            return Err(AccessFault);
        }
        if let Some(offset) = offset_in(address, UART_BASE, UART_SIZE) {
            return if size == 1 {
                Ok(u64::from(self.uart.read(offset)))
            } else {
                Err(AccessFault)
            };
        }
        if let Some(offset) = offset_in(address, CLINT_BASE, CLINT_SIZE) {
            return Ok(self.clint.read(offset, size));
        }
        if offset_in(address, FINISHER_BASE, FINISHER_SIZE).is_some() {
            return Ok(0);
        }
        Err(AccessFault)
    }

    pub fn store(&mut self, address: u64, size: u64, value: u64) -> Result<(), AccessFault> {
        if let Some(range) = self.ram_range(address, size as usize) {
            self.ram[range].copy_from_slice(&value.to_le_bytes()[..size as usize]);
            return Ok(());
        }
        if !address.is_multiple_of(size) {
            return Err(AccessFault);
        }
        if let Some(offset) = offset_in(address, UART_BASE, UART_SIZE) {
            if size != 1 {
                return Err(AccessFault);
            }
            self.uart.write(offset, value as u8);
            return Ok(());
        }
        if let Some(offset) = offset_in(address, CLINT_BASE, CLINT_SIZE) {
            self.clint.write(offset, size, value);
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
}
