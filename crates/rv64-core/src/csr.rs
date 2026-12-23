//! Registros de control y estado: qué bits existen, quién puede tocarlos y cuáles son vistas de
//! otros (`sstatus` lo es de `mstatus`; `sie` y `sip`, de `mie` y `mip`).

use crate::trap::{Interrupt, Privilege};

pub mod status {
    pub const SIE: u64 = 1 << 1;
    pub const MIE: u64 = 1 << 3;
    pub const SPIE: u64 = 1 << 5;
    pub const MPIE: u64 = 1 << 7;
    pub const SPP: u64 = 1 << 8;
    pub const MPP: u64 = 3 << 11;
    pub const MPP_SHIFT: u32 = 11;
    pub const MPRV: u64 = 1 << 17;
    pub const SUM: u64 = 1 << 18;
    pub const MXR: u64 = 1 << 19;
    pub const TVM: u64 = 1 << 20;
    pub const TW: u64 = 1 << 21;
    pub const TSR: u64 = 1 << 22;
    /// `UXL` y `SXL`: 64 bits en todos los modos, y no se pueden cambiar.
    pub(super) const UXL_64: u64 = 2 << 32;
    pub(super) const SXL_64: u64 = 2 << 34;

    pub(super) const MACHINE_WRITABLE: u64 =
        SIE | MIE | SPIE | MPIE | SPP | MPP | MPRV | SUM | MXR | TVM | TW | TSR;
    pub(super) const SUPERVISOR_WRITABLE: u64 = SIE | SPIE | SPP | SUM | MXR;
}

/// Números de los CSR.
pub mod address {
    pub const SSTATUS: u16 = 0x100;
    pub const SIE: u16 = 0x104;
    pub const STVEC: u16 = 0x105;
    pub const SCOUNTEREN: u16 = 0x106;
    pub const SENVCFG: u16 = 0x10a;
    pub const SSCRATCH: u16 = 0x140;
    pub const SEPC: u16 = 0x141;
    pub const SCAUSE: u16 = 0x142;
    pub const STVAL: u16 = 0x143;
    pub const SIP: u16 = 0x144;
    pub const STIMECMP: u16 = 0x14d;
    pub const SATP: u16 = 0x180;
    pub const MSTATUS: u16 = 0x300;
    pub const MISA: u16 = 0x301;
    pub const MEDELEG: u16 = 0x302;
    pub const MIDELEG: u16 = 0x303;
    pub const MIE: u16 = 0x304;
    pub const MTVEC: u16 = 0x305;
    pub const MCOUNTEREN: u16 = 0x306;
    pub const MENVCFG: u16 = 0x30a;
    pub const MCOUNTINHIBIT: u16 = 0x320;
    pub const MSCRATCH: u16 = 0x340;
    pub const MEPC: u16 = 0x341;
    pub const MCAUSE: u16 = 0x342;
    pub const MTVAL: u16 = 0x343;
    pub const MIP: u16 = 0x344;
    pub const MCYCLE: u16 = 0xb00;
    pub const MINSTRET: u16 = 0xb02;
    pub const CYCLE: u16 = 0xc00;
    pub const TIME: u16 = 0xc01;
    pub const INSTRET: u16 = 0xc02;
    pub const MVENDORID: u16 = 0xf11;
    pub const MARCHID: u16 = 0xf12;
    pub const MIMPID: u16 = 0xf13;
    pub const MHARTID: u16 = 0xf14;
    pub const MCONFIGPTR: u16 = 0xf15;
}

const fn extension(letter: u8) -> u64 {
    1 << (letter - b'A')
}

const MISA: u64 = (2 << 62)
    | extension(b'A')
    | extension(b'C')
    | extension(b'I')
    | extension(b'M')
    | extension(b'S')
    | extension(b'U');

const SUPERVISOR_INTERRUPTS: u64 = (1 << Interrupt::SupervisorSoftware as u64)
    | (1 << Interrupt::SupervisorTimer as u64)
    | (1 << Interrupt::SupervisorExternal as u64);
const ALL_INTERRUPTS: u64 = SUPERVISOR_INTERRUPTS
    | (1 << Interrupt::MachineSoftware as u64)
    | (1 << Interrupt::MachineTimer as u64)
    | (1 << Interrupt::MachineExternal as u64);

/// Las excepciones que M puede ceder a S: todas menos la llamada desde el propio modo M.
const DELEGABLE_EXCEPTIONS: u64 = 0xb3ff;

/// Deja que S tenga su propio comparador de reloj.
const MENVCFG_STCE: u64 = 1 << 63;

/// `cycle`, `time` e `instret`.
const COUNTERS: u64 = 0b111;

const SATP_MODE_SHIFT: u32 = 60;
const SATP_MODE_SV39: u64 = 8;
/// Sin identificadores de espacio de direcciones: `ASID` se queda a cero.
const SATP_PPN: u64 = (1 << 44) - 1;

/// El CSR no existe, es de solo lectura o el modo actual no llega.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IllegalCsr;

#[derive(Clone, Debug)]
pub struct Csrs {
    pub(crate) mstatus: u64,
    pub(crate) medeleg: u64,
    pub(crate) mideleg: u64,
    pub(crate) mie: u64,
    /// Interrupciones pendientes puestas por software; las de los dispositivos se suman al leer.
    pub(crate) mip: u64,
    pub(crate) mtvec: u64,
    pub(crate) mepc: u64,
    pub(crate) mcause: u64,
    pub(crate) mtval: u64,
    pub(crate) stvec: u64,
    pub(crate) sepc: u64,
    pub(crate) scause: u64,
    pub(crate) stval: u64,
    pub(crate) satp: u64,
    /// Comparador del reloj propio de S (extensión Sstc).
    stimecmp: u64,
    pub(crate) mcycle: u64,
    pub(crate) minstret: u64,
    /// La instrucción en curso ha escrito `minstret`, y entonces no se cuenta a sí misma.
    pub(crate) minstret_written: bool,
    mscratch: u64,
    sscratch: u64,
    mcounteren: u64,
    scounteren: u64,
    mcountinhibit: u64,
    menvcfg: u64,
    senvcfg: u64,
}

impl Default for Csrs {
    fn default() -> Self {
        Csrs {
            mstatus: status::UXL_64 | status::SXL_64,
            medeleg: 0,
            mideleg: 0,
            mie: 0,
            mip: 0,
            mtvec: 0,
            mepc: 0,
            mcause: 0,
            mtval: 0,
            stvec: 0,
            sepc: 0,
            scause: 0,
            stval: 0,
            satp: 0,
            stimecmp: u64::MAX,
            mcycle: 0,
            minstret: 0,
            minstret_written: false,
            mscratch: 0,
            sscratch: 0,
            mcounteren: 0,
            scounteren: 0,
            mcountinhibit: 0,
            menvcfg: 0,
            senvcfg: 0,
        }
    }
}

/// Lo que los CSR necesitan saber de los dispositivos.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeviceLines {
    pub time: u64,
    pub pending: u64,
}

impl Csrs {
    pub fn status(&self, bit: u64) -> bool {
        self.mstatus & bit != 0
    }

    pub fn pending(&self, devices: DeviceLines) -> u64 {
        let mut pending = self.mip | devices.pending;
        // Con Sstc, la interrupción de reloj de S la decide el comparador y no el software.
        if self.supervisor_timer_enabled() {
            pending &= !Interrupt::SupervisorTimer.mask();
            if devices.time >= self.stimecmp {
                pending |= Interrupt::SupervisorTimer.mask();
            }
        }
        pending
    }

    fn supervisor_timer_enabled(&self) -> bool {
        self.menvcfg & MENVCFG_STCE != 0
    }

    /// Cuándo salta el reloj de S, si está en uso y puede despertar al hart.
    pub(crate) fn supervisor_deadline(&self) -> Option<u64> {
        let listening = self.mie & Interrupt::SupervisorTimer.mask() != 0;
        (self.supervisor_timer_enabled() && listening).then_some(self.stimecmp)
    }

    /// Número de página de la tabla raíz, si la traducción está activa.
    pub fn page_table_root(&self) -> Option<u64> {
        (self.satp >> SATP_MODE_SHIFT == SATP_MODE_SV39).then_some(self.satp & SATP_PPN)
    }

    /// Avanza los contadores tras un paso. Una instrucción que acaba en trap no se retira.
    pub(crate) fn count(&mut self, retired: bool) {
        if self.mcountinhibit & 1 == 0 {
            self.mcycle = self.mcycle.wrapping_add(1);
        }
        let written = std::mem::take(&mut self.minstret_written);
        if retired && !written && self.mcountinhibit & 4 == 0 {
            self.minstret = self.minstret.wrapping_add(1);
        }
    }

    fn check_access(&self, csr: u16, privilege: Privilege) -> Result<(), IllegalCsr> {
        if (privilege as u16) < (csr >> 8) & 3 {
            return Err(IllegalCsr);
        }
        if csr == address::SATP && privilege == Privilege::Supervisor && self.status(status::TVM) {
            return Err(IllegalCsr);
        }
        if csr == address::STIMECMP && privilege != Privilege::Machine {
            let time_allowed = self.mcounteren & 1 << (address::TIME - address::CYCLE) != 0;
            if !(self.supervisor_timer_enabled() && time_allowed) {
                return Err(IllegalCsr);
            }
        }
        if (address::CYCLE..=address::INSTRET).contains(&csr) {
            let bit = 1 << (csr - address::CYCLE);
            let allowed = match privilege {
                Privilege::Machine => true,
                Privilege::Supervisor => self.mcounteren & bit != 0,
                Privilege::User => self.mcounteren & self.scounteren & bit != 0,
            };
            if !allowed {
                return Err(IllegalCsr);
            }
        }
        Ok(())
    }

    pub fn read(
        &self,
        csr: u16,
        privilege: Privilege,
        devices: DeviceLines,
    ) -> Result<u64, IllegalCsr> {
        self.check_access(csr, privilege)?;
        let value = match csr {
            address::SSTATUS => self.mstatus & (status::SUPERVISOR_WRITABLE | status::UXL_64),
            address::SIE => self.mie & self.mideleg,
            address::STVEC => self.stvec,
            address::SCOUNTEREN => self.scounteren,
            address::SENVCFG => self.senvcfg,
            address::SSCRATCH => self.sscratch,
            address::SEPC => self.sepc,
            address::SCAUSE => self.scause,
            address::STVAL => self.stval,
            address::SIP => self.pending(devices) & self.mideleg,
            address::STIMECMP => self.stimecmp,
            address::SATP => self.satp,
            address::MSTATUS => self.mstatus,
            address::MISA => MISA,
            address::MEDELEG => self.medeleg,
            address::MIDELEG => self.mideleg,
            address::MIE => self.mie,
            address::MTVEC => self.mtvec,
            address::MCOUNTEREN => self.mcounteren,
            address::MENVCFG => self.menvcfg,
            address::MCOUNTINHIBIT => self.mcountinhibit,
            address::MSCRATCH => self.mscratch,
            address::MEPC => self.mepc,
            address::MCAUSE => self.mcause,
            address::MTVAL => self.mtval,
            address::MIP => self.pending(devices),
            address::MCYCLE | address::CYCLE => self.mcycle,
            address::MINSTRET | address::INSTRET => self.minstret,
            address::TIME => devices.time,
            address::MVENDORID
            | address::MARCHID
            | address::MIMPID
            | address::MHARTID
            | address::MCONFIGPTR => 0,
            _ if hardwired_to_zero(csr) => 0,
            _ => return Err(IllegalCsr),
        };
        Ok(value)
    }

    pub fn write(&mut self, csr: u16, value: u64, privilege: Privilege) -> Result<(), IllegalCsr> {
        self.check_access(csr, privilege)?;
        // Los dos bits altos a uno marcan los de solo lectura.
        if csr >> 10 == 3 {
            return Err(IllegalCsr);
        }
        match csr {
            address::SSTATUS => merge(&mut self.mstatus, value, status::SUPERVISOR_WRITABLE),
            address::SIE => merge(&mut self.mie, value, self.mideleg),
            address::STVEC => write_vector(&mut self.stvec, value),
            address::SCOUNTEREN => self.scounteren = value & COUNTERS,
            address::SENVCFG => self.senvcfg = value & 1,
            address::SSCRATCH => self.sscratch = value,
            address::SEPC => self.sepc = value & !1,
            address::SCAUSE => self.scause = value,
            address::STVAL => self.stval = value,
            // Desde S solo se puede levantar o bajar la interrupción por software propia.
            address::SIP => {
                merge(
                    &mut self.mip,
                    value,
                    self.mideleg & Interrupt::SupervisorSoftware.mask(),
                );
            }
            address::STIMECMP => self.stimecmp = value,
            address::SATP => {
                let mode = value >> SATP_MODE_SHIFT;
                // Un modo que no existe deja el registro entero como estaba.
                if mode == 0 || mode == SATP_MODE_SV39 {
                    self.satp = (mode << SATP_MODE_SHIFT) | (value & SATP_PPN);
                }
            }
            address::MSTATUS => {
                let mut writable = status::MACHINE_WRITABLE;
                if Privilege::from_bits(value >> status::MPP_SHIFT).is_none() {
                    writable &= !status::MPP;
                }
                merge(&mut self.mstatus, value, writable);
            }
            address::MEDELEG => self.medeleg = value & DELEGABLE_EXCEPTIONS,
            address::MIDELEG => self.mideleg = value & SUPERVISOR_INTERRUPTS,
            address::MIE => self.mie = value & ALL_INTERRUPTS,
            address::MTVEC => write_vector(&mut self.mtvec, value),
            address::MCOUNTEREN => self.mcounteren = value & COUNTERS,
            address::MENVCFG => self.menvcfg = value & (MENVCFG_STCE | 1),
            address::MCOUNTINHIBIT => self.mcountinhibit = value & 0b101,
            address::MSCRATCH => self.mscratch = value,
            address::MEPC => self.mepc = value & !1,
            address::MCAUSE => self.mcause = value,
            address::MTVAL => self.mtval = value,
            address::MIP => merge(&mut self.mip, value, SUPERVISOR_INTERRUPTS),
            address::MCYCLE => self.mcycle = value,
            address::MINSTRET => {
                self.minstret = value;
                self.minstret_written = true;
            }
            address::MISA => {}
            _ if hardwired_to_zero(csr) => {}
            _ => return Err(IllegalCsr),
        }
        Ok(())
    }
}

/// CSR que la especificación deja fijar a cero: protección física (sin entradas), contadores de
/// eventos y puntos de ruptura por hardware. Existen para que el software que los sondea vea que
/// no hay nada, en vez de una instrucción ilegal.
fn hardwired_to_zero(csr: u16) -> bool {
    matches!(csr,
        0x3a0 | 0x3a2 | 0x3a4 | 0x3a6 | 0x3a8 | 0x3aa | 0x3ac | 0x3ae // pmpcfg pares: los de RV64
        | 0x3b0..=0x3ef // pmpaddr
        | 0x323..=0x33f // mhpmevent
        | 0xb03..=0xb1f // mhpmcounter
        | 0x7a0..=0x7a3 // tselect, tdata1-3
    )
}

fn merge(register: &mut u64, value: u64, mask: u64) {
    *register = (*register & !mask) | (value & mask);
}

/// Los modos de vector 2 y 3 están reservados: se conserva el que hubiera.
fn write_vector(register: &mut u64, value: u64) {
    let mode = if value & 2 == 0 {
        value & 1
    } else {
        *register & 1
    };
    *register = (value & !3) | mode;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervisor_only_sees_its_part_of_mstatus() {
        let mut csrs = Csrs::default();
        csrs.write(address::SSTATUS, u64::MAX, Privilege::Supervisor)
            .unwrap();
        assert!(!csrs.status(status::MIE) && !csrs.status(status::MPRV));
        assert!(csrs.status(status::SIE) && csrs.status(status::SUM));
    }

    #[test]
    fn counters_need_permission_from_every_mode_above() {
        let mut csrs = Csrs::default();
        let read = |csrs: &Csrs, mode| csrs.read(address::CYCLE, mode, DeviceLines::default());
        assert_eq!(read(&csrs, Privilege::Supervisor), Err(IllegalCsr));
        csrs.write(address::MCOUNTEREN, 1, Privilege::Machine)
            .unwrap();
        assert!(read(&csrs, Privilege::Supervisor).is_ok());
        assert_eq!(read(&csrs, Privilege::User), Err(IllegalCsr));
        csrs.write(address::SCOUNTEREN, 1, Privilege::Supervisor)
            .unwrap();
        assert!(read(&csrs, Privilege::User).is_ok());
    }

    #[test]
    fn an_unsupported_translation_mode_leaves_satp_alone() {
        let mut csrs = Csrs::default();
        csrs.write(address::SATP, (8 << 60) | 0x80000, Privilege::Supervisor)
            .unwrap();
        csrs.write(address::SATP, (9 << 60) | 0x1234, Privilege::Supervisor)
            .unwrap();
        assert_eq!(csrs.page_table_root(), Some(0x80000));
    }

    #[test]
    fn the_supervisor_timer_needs_both_permissions_from_machine_mode() {
        for (menvcfg, mcounteren, allowed) in [
            (0, 0, false),
            (MENVCFG_STCE, 0, false),
            (0, 0b10, false),
            (MENVCFG_STCE, 0b10, true),
        ] {
            let mut csrs = Csrs::default();
            csrs.write(address::MENVCFG, menvcfg, Privilege::Machine)
                .unwrap();
            csrs.write(address::MCOUNTEREN, mcounteren, Privilege::Machine)
                .unwrap();
            let written = csrs.write(address::STIMECMP, 5, Privilege::Supervisor);
            assert_eq!(written.is_ok(), allowed, "{menvcfg:#x} {mcounteren:#x}");
        }
    }

    #[test]
    fn the_comparator_replaces_the_software_timer_bit() {
        let timer = Interrupt::SupervisorTimer.mask();
        let mut csrs = Csrs::default();
        csrs.write(address::MIP, timer, Privilege::Machine).unwrap();
        assert_eq!(csrs.pending(DeviceLines::default()), timer);
        csrs.write(address::MENVCFG, MENVCFG_STCE, Privilege::Machine)
            .unwrap();
        assert_eq!(csrs.pending(DeviceLines::default()), 0);
    }
}
