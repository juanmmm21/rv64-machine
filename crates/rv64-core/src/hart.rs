//! El hart: registros, modo de privilegio, búsqueda de instrucciones, accesos a memoria y entrada
//! y salida de los manejadores de trap.

use crate::bus::Bus;
use crate::compressed;
use crate::csr::{Csrs, DeviceLines, status};
use crate::mmu::{self, Access, PAGE_SIZE};
use crate::trap::{Exception, Interrupt, Privilege, Trap};

/// Qué ha pasado en un paso del hart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Retired,
    Trapped(Trap),
    /// Parado en un `wfi`, a la espera de una interrupción.
    Waiting,
}

#[derive(Clone, Debug)]
pub struct Hart {
    registers: [u64; 32],
    pub pc: u64,
    pub privilege: Privilege,
    pub csrs: Csrs,
    /// Dirección física y tamaño de la última `lr`, mientras siga valiendo.
    pub(crate) reservation: Option<(u64, u64)>,
    pub(crate) waiting: bool,
}

impl Hart {
    pub fn new(pc: u64) -> Hart {
        Hart {
            registers: [0; 32],
            pc,
            privilege: Privilege::Machine,
            csrs: Csrs::default(),
            reservation: None,
            waiting: false,
        }
    }

    pub fn register(&self, index: usize) -> u64 {
        self.registers[index & 31]
    }

    pub fn set_register(&mut self, index: usize, value: u64) {
        if index & 31 != 0 {
            self.registers[index & 31] = value;
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    pub(crate) fn step(&mut self, bus: &mut Bus) -> Outcome {
        let devices = lines(bus);
        // `wfi` despierta con cualquier interrupción habilitada en `mie`, aunque el modo actual
        // las tenga desactivadas y no llegue a saltar al manejador.
        if self.waiting {
            if self.csrs.pending(devices) & self.csrs.mie == 0 {
                self.csrs.count(false);
                return Outcome::Waiting;
            }
            self.waiting = false;
        }

        let outcome = match self.pending_interrupt(devices) {
            Some(interrupt) => {
                let trap = Trap::Interrupt(interrupt);
                self.enter_trap(trap);
                Outcome::Trapped(trap)
            }
            None => match self
                .fetch(bus)
                .and_then(|(word, length)| self.execute(bus, word, length))
            {
                Ok(()) => Outcome::Retired,
                Err(exception) => {
                    let trap = Trap::Exception(exception);
                    self.enter_trap(trap);
                    Outcome::Trapped(trap)
                }
            },
        };
        self.csrs.count(outcome == Outcome::Retired);
        outcome
    }

    fn pending_interrupt(&self, devices: DeviceLines) -> Option<Interrupt> {
        let pending = self.csrs.pending(devices) & self.csrs.mie;
        if pending == 0 {
            return None;
        }
        let machine_enabled = self.privilege < Privilege::Machine || self.csrs.status(status::MIE);
        let supervisor_enabled = self.privilege < Privilege::Supervisor
            || (self.privilege == Privilege::Supervisor && self.csrs.status(status::SIE));

        let for_machine = if machine_enabled {
            pending & !self.csrs.mideleg
        } else {
            0
        };
        let for_supervisor = if supervisor_enabled {
            pending & self.csrs.mideleg
        } else {
            0
        };
        // Las que van a M pasan por delante de todas las cedidas a S.
        let candidates = if for_machine != 0 {
            for_machine
        } else {
            for_supervisor
        };
        Interrupt::BY_PRIORITY
            .into_iter()
            .find(|interrupt| candidates & interrupt.mask() != 0)
    }

    /// Guarda el estado y salta al manejador del modo que atiende el trap.
    fn enter_trap(&mut self, trap: Trap) {
        const INTERRUPT_BIT: u64 = 1 << 63;
        let (cause, value, delegated) = match trap {
            Trap::Exception(exception) => (
                exception.code(),
                exception.value(),
                self.csrs.medeleg >> exception.code() & 1 != 0,
            ),
            Trap::Interrupt(interrupt) => {
                let delegated = self.csrs.mideleg & interrupt.mask() != 0;
                (INTERRUPT_BIT | interrupt as u64, 0, delegated)
            }
        };
        let from = self.privilege;
        self.reservation = None;

        let csrs = &mut self.csrs;
        let vector = if delegated && from != Privilege::Machine {
            csrs.sepc = self.pc;
            csrs.scause = cause;
            csrs.stval = value;
            let enabled = csrs.status(status::SIE);
            csrs.mstatus &= !(status::SIE | status::SPIE | status::SPP);
            if enabled {
                csrs.mstatus |= status::SPIE;
            }
            if from == Privilege::Supervisor {
                csrs.mstatus |= status::SPP;
            }
            self.privilege = Privilege::Supervisor;
            csrs.stvec
        } else {
            csrs.mepc = self.pc;
            csrs.mcause = cause;
            csrs.mtval = value;
            let enabled = csrs.status(status::MIE);
            csrs.mstatus &= !(status::MIE | status::MPIE | status::MPP);
            if enabled {
                csrs.mstatus |= status::MPIE;
            }
            csrs.mstatus |= (from as u64) << status::MPP_SHIFT;
            self.privilege = Privilege::Machine;
            csrs.mtvec
        };

        let base = vector & !3;
        let vectored = vector & 1 != 0 && matches!(trap, Trap::Interrupt(_));
        self.pc = if vectored {
            base + 4 * (cause & !INTERRUPT_BIT)
        } else {
            base
        };
    }

    pub(crate) fn return_from_machine(&mut self) {
        let csrs = &mut self.csrs;
        let previous =
            Privilege::from_bits(csrs.mstatus >> status::MPP_SHIFT).unwrap_or(Privilege::User);
        let enabled = csrs.status(status::MPIE);
        csrs.mstatus &= !(status::MIE | status::MPP);
        csrs.mstatus |= status::MPIE;
        if enabled {
            csrs.mstatus |= status::MIE;
        }
        if previous != Privilege::Machine {
            csrs.mstatus &= !status::MPRV;
        }
        self.privilege = previous;
        self.pc = csrs.mepc;
    }

    pub(crate) fn return_from_supervisor(&mut self) {
        let csrs = &mut self.csrs;
        let previous = if csrs.status(status::SPP) {
            Privilege::Supervisor
        } else {
            Privilege::User
        };
        let enabled = csrs.status(status::SPIE);
        csrs.mstatus &= !(status::SIE | status::SPP | status::MPRV);
        csrs.mstatus |= status::SPIE;
        if enabled {
            csrs.mstatus |= status::SIE;
        }
        self.privilege = previous;
        self.pc = csrs.sepc;
    }

    /// Lee la instrucción en `pc`, ya expandida si era comprimida, y su longitud en bytes.
    fn fetch(&self, bus: &mut Bus) -> Result<(u32, u64), Exception> {
        let low = self.fetch_half(bus, self.pc)?;
        if low & 3 != 3 {
            let word =
                compressed::expand(low).ok_or(Exception::IllegalInstruction(u32::from(low)))?;
            return Ok((word, 2));
        }
        // La segunda mitad puede caer en otra página, con su propio fallo y su propia dirección.
        let high = self.fetch_half(bus, self.pc.wrapping_add(2))?;
        Ok((u32::from(low) | u32::from(high) << 16, 4))
    }

    fn fetch_half(&self, bus: &mut Bus, address: u64) -> Result<u16, Exception> {
        let physical = mmu::translate(bus, &self.csrs, self.privilege, address, Access::Fetch)?;
        // Solo se ejecuta desde la RAM: buscar en un dispositivo podría cambiar su estado.
        if !bus.is_ram(physical, 2) {
            return Err(Exception::InstructionAccessFault(address));
        }
        bus.load(physical, 2)
            .map(|half| half as u16)
            .map_err(|_| Exception::InstructionAccessFault(address))
    }

    /// Modo con el que se comprueban los datos: con `MPRV`, el que había antes del trap.
    fn data_privilege(&self) -> Privilege {
        if self.csrs.status(status::MPRV) && self.privilege == Privilege::Machine {
            Privilege::from_bits(self.csrs.mstatus >> status::MPP_SHIFT).unwrap_or(Privilege::User)
        } else {
            self.privilege
        }
    }

    pub(crate) fn translate_data(
        &self,
        bus: &mut Bus,
        address: u64,
        access: Access,
    ) -> Result<u64, Exception> {
        mmu::translate(bus, &self.csrs, self.data_privilege(), address, access)
    }

    /// Lee sin exigir alineación, que es lo que hacen QEMU y casi todo el hardware con Linux.
    pub(crate) fn load(&self, bus: &mut Bus, address: u64, size: u64) -> Result<u64, Exception> {
        let physical = self.translate_data(bus, address, Access::Load)?;
        let first = PAGE_SIZE - address % PAGE_SIZE;
        if size <= first {
            return bus
                .load(physical, size)
                .map_err(|_| Exception::LoadAccessFault(address));
        }
        let next_page = address.wrapping_add(first);
        let next_physical = self.translate_data(bus, next_page, Access::Load)?;
        let mut value = 0;
        for index in 0..size {
            let (byte, at) = split(physical, next_physical, first, index);
            let loaded = bus
                .load(byte, 1)
                .map_err(|_| Exception::LoadAccessFault(if at { next_page } else { address }))?;
            value |= loaded << (8 * index);
        }
        Ok(value)
    }

    pub(crate) fn store(
        &mut self,
        bus: &mut Bus,
        address: u64,
        size: u64,
        value: u64,
    ) -> Result<(), Exception> {
        let physical = self.translate_data(bus, address, Access::Store)?;
        let first = PAGE_SIZE - address % PAGE_SIZE;
        if size <= first {
            return bus
                .store(physical, size, value)
                .map_err(|_| Exception::StoreAccessFault(address));
        }
        // Las dos páginas se comprueban antes de escribir nada, para no dejar media escritura.
        let next_page = address.wrapping_add(first);
        let next_physical = self.translate_data(bus, next_page, Access::Store)?;
        if !bus.is_ram(physical, first) {
            return Err(Exception::StoreAccessFault(address));
        }
        if !bus.is_ram(next_physical, size - first) {
            return Err(Exception::StoreAccessFault(next_page));
        }
        for index in 0..size {
            let (byte, _) = split(physical, next_physical, first, index);
            bus.store(byte, 1, value >> (8 * index) & 0xff)
                .map_err(|_| Exception::StoreAccessFault(address))?;
        }
        Ok(())
    }
}

/// Dirección física del byte `index` de un acceso partido en dos páginas, y si es de la segunda.
fn split(physical: u64, next_physical: u64, first: u64, index: u64) -> (u64, bool) {
    if index < first {
        (physical + index, false)
    } else {
        (next_physical + index - first, true)
    }
}

pub(crate) fn lines(bus: &Bus) -> DeviceLines {
    DeviceLines {
        time: bus.clint.mtime,
        pending: bus.clint.pending(),
    }
}
