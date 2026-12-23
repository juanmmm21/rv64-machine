//! CLINT: el reloj de la máquina, su comparador y la interrupción por software.

use crate::trap::Interrupt;

pub const CLINT_BASE: u64 = 0x0200_0000;
pub const CLINT_SIZE: u64 = 0x1_0000;

const MSIP: u64 = 0x0000;
const MTIMECMP: u64 = 0x4000;
const MTIME: u64 = 0xbff8;

#[derive(Clone, Debug)]
pub struct Clint {
    pub mtime: u64,
    pub mtimecmp: u64,
    software_interrupt: bool,
}

impl Default for Clint {
    fn default() -> Self {
        // Con el comparador al máximo no hay interrupción hasta que alguien programe una.
        Clint {
            mtime: 0,
            mtimecmp: u64::MAX,
            software_interrupt: false,
        }
    }
}

impl Clint {
    /// Bits de `mip` que gobierna este dispositivo.
    pub fn pending(&self) -> u64 {
        let mut pending = 0;
        if self.software_interrupt {
            pending |= Interrupt::MachineSoftware.mask();
        }
        if self.mtime >= self.mtimecmp {
            pending |= Interrupt::MachineTimer.mask();
        }
        pending
    }

    /// El registro de 64 bits que contiene ese desplazamiento.
    fn register(&self, aligned: u64) -> u64 {
        match aligned {
            MSIP => u64::from(self.software_interrupt),
            MTIMECMP => self.mtimecmp,
            MTIME => self.mtime,
            _ => 0,
        }
    }

    pub fn read(&self, offset: u64, size: u64) -> u64 {
        let shift = (offset & 7) * 8;
        (self.register(offset & !7) >> shift) & mask(size)
    }

    pub fn write(&mut self, offset: u64, size: u64, value: u64) {
        let aligned = offset & !7;
        let shift = (offset & 7) * 8;
        let field = mask(size) << shift;
        let merged = (self.register(aligned) & !field) | ((value << shift) & field);
        match aligned {
            MSIP => self.software_interrupt = merged & 1 != 0,
            MTIMECMP => self.mtimecmp = merged,
            MTIME => self.mtime = merged,
            _ => {}
        }
    }
}

fn mask(size: u64) -> u64 {
    u64::MAX >> (64 - size * 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_comparator_can_be_written_in_halves() {
        let mut clint = Clint::default();
        clint.write(MTIMECMP + 4, 4, 0);
        clint.write(MTIMECMP, 4, 100);
        assert_eq!(clint.mtimecmp, 100);
        clint.mtime = 99;
        assert_eq!(clint.pending(), 0);
        clint.mtime = 100;
        assert_eq!(clint.pending(), Interrupt::MachineTimer.mask());
    }
}
