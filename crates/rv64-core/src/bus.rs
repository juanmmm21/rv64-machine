//! Memoria física: la RAM y los dispositivos, en las direcciones de la placa `virt` de QEMU para
//! que el mismo núcleo arranque en los dos sitios.

use crate::clint::{CLINT_BASE, CLINT_SIZE, Clint};
use crate::disk::{DISK_BASE, DISK_SOURCE, Disk, DiskState};
use crate::memory::Memory;
use crate::network::{NETWORK_BASE, NETWORK_SOURCE, Network, NetworkState};
use crate::plic::{PLIC_BASE, PLIC_SIZE, Plic};
use crate::uart::{UART_BASE, UART_SIZE, UART_SOURCE, Uart};
use crate::virtio::{CONFIGURATION, SLOT_SIZE};

pub const RAM_BASE: u64 = 0x8000_0000;
/// Dispositivo de apagado (`sifive_test` en QEMU).
pub const FINISHER_BASE: u64 = 0x0010_0000;
const FINISHER_SIZE: u64 = 0x1000;

pub use crate::memory::AccessFault;

#[derive(Clone, Debug)]
pub struct Bus {
    pub(crate) ram: Memory,
    uart: Uart,
    plic: Plic,
    pub clint: Clint,
    pub(crate) disk: Option<Disk>,
    pub(crate) network: Option<Network>,
    /// Última palabra escrita en el dispositivo de apagado.
    pub finisher: Option<u32>,
}

#[derive(Clone, Debug)]
pub(crate) struct Devices {
    uart: Uart,
    plic: Plic,
    clint: Clint,
    disk: Option<DiskState>,
    network: Option<NetworkState>,
    finisher: Option<u32>,
}

impl Bus {
    pub fn new(ram_size: usize) -> Bus {
        Bus {
            ram: Memory::new(RAM_BASE, vec![0; ram_size]),
            uart: Uart::default(),
            plic: Plic::default(),
            clint: Clint::default(),
            disk: None,
            network: None,
            finisher: None,
        }
    }

    pub fn ram_size(&self) -> usize {
        self.ram.len()
    }

    /// Bytes de la RAM, sin efectos: para inspeccionar la máquina desde fuera.
    pub fn ram(&self, address: u64, length: usize) -> Option<&[u8]> {
        self.ram.get(address, length)
    }

    pub fn write_ram(&mut self, address: u64, bytes: &[u8]) -> Result<(), AccessFault> {
        self.ram.write(address, bytes)
    }

    pub fn insert_disk(&mut self, disk: Disk) {
        self.disk = Some(disk);
    }

    pub fn disk(&self) -> Option<&Disk> {
        self.disk.as_ref()
    }

    pub fn insert_network(&mut self, network: Network) {
        self.network = Some(network);
    }

    pub fn network(&self) -> Option<&Network> {
        self.network.as_ref()
    }

    /// Mete una trama por el cable de red.
    pub fn receive_frame(&mut self, frame: &[u8]) {
        if let Some(network) = &mut self.network {
            network.receive(frame, &mut self.ram, self.clint.mtime);
            self.plic.set_level(NETWORK_SOURCE, network.interrupting());
        }
    }

    /// Se lleva las tramas que ha mandado el programa desde la última llamada.
    pub fn take_frames(&mut self) -> Vec<Vec<u8>> {
        let network = self.network.as_mut();
        network.map_or_else(Vec::new, |network| std::mem::take(&mut network.sent))
    }

    /// El estado de los dispositivos: todo menos la RAM y lo que hay en el disco.
    pub(crate) fn devices(&self) -> Devices {
        Devices {
            uart: self.uart.clone(),
            plic: self.plic.clone(),
            clint: self.clint.clone(),
            disk: self.disk.as_ref().map(|disk| disk.state.clone()),
            network: self.network.as_ref().map(|network| network.state.clone()),
            finisher: self.finisher,
        }
    }

    pub(crate) fn restore_devices(&mut self, devices: Devices) {
        self.uart = devices.uart;
        self.plic = devices.plic;
        self.clint = devices.clint;
        if let (Some(disk), Some(state)) = (&mut self.disk, devices.disk) {
            disk.state = state;
        }
        if let (Some(network), Some(state)) = (&mut self.network, devices.network) {
            network.state = state;
        }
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
        self.ram.get(address, size as usize).is_some()
    }

    pub fn load(&mut self, address: u64, size: u64) -> Result<u64, AccessFault> {
        if let Some(contents) = self.ram.get(address, size as usize) {
            let mut bytes = [0; 8];
            bytes[..size as usize].copy_from_slice(contents);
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
        if let Some(offset) = offset_in(address, DISK_BASE, SLOT_SIZE) {
            if size != 4 {
                return Err(AccessFault);
            }
            // Una ranura vacía se lee como un dispositivo de número cero.
            return Ok(self
                .disk
                .as_ref()
                .map_or(0, |disk| u64::from(disk.read(offset))));
        }
        if let Some(offset) = offset_in(address, NETWORK_BASE, SLOT_SIZE) {
            // Los registros van enteros, pero la dirección se lee byte a byte.
            if size != 4 && (size > 4 || offset < CONFIGURATION) {
                return Err(AccessFault);
            }
            let network = self.network.as_ref();
            let word = network.map_or(0, |network| u64::from(network.read(offset & !3)));
            return Ok(word >> (8 * (offset % 4)) & u64::MAX >> (64 - 8 * size));
        }
        if offset_in(address, FINISHER_BASE, FINISHER_SIZE).is_some() {
            return Ok(0);
        }
        Err(AccessFault)
    }

    pub fn store(&mut self, address: u64, size: u64, value: u64) -> Result<(), AccessFault> {
        if self.ram.store(address, size as usize, value) {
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
        if let Some(offset) = offset_in(address, DISK_BASE, SLOT_SIZE) {
            if size != 4 {
                return Err(AccessFault);
            }
            if let Some(disk) = &mut self.disk {
                disk.write(offset, value as u32, &mut self.ram, self.clint.mtime);
                self.plic.set_level(DISK_SOURCE, disk.interrupting());
            }
            return Ok(());
        }
        if let Some(offset) = offset_in(address, NETWORK_BASE, SLOT_SIZE) {
            if size != 4 {
                return Err(AccessFault);
            }
            if let Some(network) = &mut self.network {
                network.write(offset, value as u32, &mut self.ram, self.clint.mtime);
                self.plic.set_level(NETWORK_SOURCE, network.interrupting());
            }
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
