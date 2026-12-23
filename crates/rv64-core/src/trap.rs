//! Modos de privilegio y causas de trap, con los códigos de la especificación privilegiada.

/// Modo de privilegio en el que se ejecuta el hart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Privilege {
    User = 0,
    Supervisor = 1,
    Machine = 3,
}

impl Privilege {
    /// El modo de un campo de dos bits (`MPP`); `None` para el 2, que está reservado.
    pub fn from_bits(bits: u64) -> Option<Privilege> {
        match bits & 3 {
            0 => Some(Privilege::User),
            1 => Some(Privilege::Supervisor),
            3 => Some(Privilege::Machine),
            _ => None,
        }
    }
}

/// Excepción síncrona, con el valor que acaba en `mtval` o `stval`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exception {
    InstructionMisaligned(u64),
    InstructionAccessFault(u64),
    IllegalInstruction(u32),
    Breakpoint(u64),
    LoadMisaligned(u64),
    LoadAccessFault(u64),
    StoreMisaligned(u64),
    StoreAccessFault(u64),
    EnvironmentCall(Privilege),
    InstructionPageFault(u64),
    LoadPageFault(u64),
    StorePageFault(u64),
}

impl Exception {
    pub fn code(self) -> u64 {
        match self {
            Exception::InstructionMisaligned(_) => 0,
            Exception::InstructionAccessFault(_) => 1,
            Exception::IllegalInstruction(_) => 2,
            Exception::Breakpoint(_) => 3,
            Exception::LoadMisaligned(_) => 4,
            Exception::LoadAccessFault(_) => 5,
            Exception::StoreMisaligned(_) => 6,
            Exception::StoreAccessFault(_) => 7,
            Exception::EnvironmentCall(from) => 8 + from as u64,
            Exception::InstructionPageFault(_) => 12,
            Exception::LoadPageFault(_) => 13,
            Exception::StorePageFault(_) => 15,
        }
    }

    pub fn value(self) -> u64 {
        match self {
            Exception::InstructionMisaligned(address)
            | Exception::InstructionAccessFault(address)
            | Exception::Breakpoint(address)
            | Exception::LoadMisaligned(address)
            | Exception::LoadAccessFault(address)
            | Exception::StoreMisaligned(address)
            | Exception::StoreAccessFault(address)
            | Exception::InstructionPageFault(address)
            | Exception::LoadPageFault(address)
            | Exception::StorePageFault(address) => address,
            Exception::IllegalInstruction(word) => u64::from(word),
            Exception::EnvironmentCall(_) => 0,
        }
    }
}

/// Interrupción; el número es su bit en `mip` y `mie`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    SupervisorSoftware = 1,
    MachineSoftware = 3,
    SupervisorTimer = 5,
    MachineTimer = 7,
    SupervisorExternal = 9,
    MachineExternal = 11,
}

impl Interrupt {
    /// De mayor a menor prioridad, como fija la especificación.
    pub const BY_PRIORITY: [Interrupt; 6] = [
        Interrupt::MachineExternal,
        Interrupt::MachineSoftware,
        Interrupt::MachineTimer,
        Interrupt::SupervisorExternal,
        Interrupt::SupervisorSoftware,
        Interrupt::SupervisorTimer,
    ];

    pub fn mask(self) -> u64 {
        1 << self as u64
    }
}

/// Lo que desvía al hart a un manejador.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trap {
    Exception(Exception),
    Interrupt(Interrupt),
}
