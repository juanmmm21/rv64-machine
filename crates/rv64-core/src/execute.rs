//! Ejecución de las instrucciones de 32 bits: RV64I, M, A, Zicsr, Zifencei y las privilegiadas.

use crate::bus::Bus;
use crate::csr::status;
use crate::hart::{Hart, lines};
use crate::mmu::Access;
use crate::trap::{Exception, Privilege};

/// Campos de una instrucción, tal como vienen en la palabra.
#[derive(Clone, Copy)]
struct Word(u32);

impl Word {
    fn opcode(self) -> u32 {
        self.0 & 0x7f
    }
    fn rd(self) -> usize {
        (self.0 >> 7 & 0x1f) as usize
    }
    fn funct3(self) -> u32 {
        self.0 >> 12 & 7
    }
    fn rs1(self) -> usize {
        (self.0 >> 15 & 0x1f) as usize
    }
    fn rs2(self) -> usize {
        (self.0 >> 20 & 0x1f) as usize
    }
    fn funct7(self) -> u32 {
        self.0 >> 25
    }
    fn i_immediate(self) -> u64 {
        ((self.0 as i32) >> 20) as u64
    }
    fn s_immediate(self) -> u64 {
        let high = ((self.0 as i32) >> 25 << 5) as u64;
        high | u64::from(self.0 >> 7 & 0x1f)
    }
    fn b_immediate(self) -> u64 {
        let sign = ((self.0 as i32) >> 31 << 12) as u64;
        sign | u64::from(
            (self.0 >> 7 & 1) << 11 | (self.0 >> 25 & 0x3f) << 5 | (self.0 >> 8 & 0xf) << 1,
        )
    }
    fn u_immediate(self) -> u64 {
        (self.0 & 0xffff_f000) as i32 as u64
    }
    fn j_immediate(self) -> u64 {
        let sign = ((self.0 as i32) >> 31 << 20) as u64;
        sign | u64::from(self.0 & 0xf_f000 | (self.0 >> 20 & 1) << 11 | (self.0 >> 21 & 0x3ff) << 1)
    }
}

fn sign_extend_word(value: u64) -> u64 {
    value as i32 as u64
}

impl Hart {
    /// Ejecuta una instrucción ya expandida; `length` es lo que ocupaba en memoria. Si falla, el
    /// estado visible queda como antes de empezarla.
    pub(crate) fn execute(
        &mut self,
        bus: &mut Bus,
        raw: u32,
        length: u64,
    ) -> Result<(), Exception> {
        let word = Word(raw);
        let illegal = Exception::IllegalInstruction(raw);
        let pc = self.pc;
        let mut next_pc = pc.wrapping_add(length);
        let a = self.register(word.rs1());
        let b = self.register(word.rs2());

        match word.opcode() {
            0x37 => self.set_register(word.rd(), word.u_immediate()),
            0x17 => self.set_register(word.rd(), pc.wrapping_add(word.u_immediate())),
            0x6f => {
                self.set_register(word.rd(), next_pc);
                next_pc = pc.wrapping_add(word.j_immediate());
            }
            0x67 if word.funct3() == 0 => {
                self.set_register(word.rd(), next_pc);
                next_pc = a.wrapping_add(word.i_immediate()) & !1;
            }
            0x63 => {
                let taken = match word.funct3() {
                    0 => a == b,
                    1 => a != b,
                    4 => (a as i64) < (b as i64),
                    5 => (a as i64) >= (b as i64),
                    6 => a < b,
                    7 => a >= b,
                    _ => return Err(illegal),
                };
                if taken {
                    next_pc = pc.wrapping_add(word.b_immediate());
                }
            }
            0x03 => {
                let address = a.wrapping_add(word.i_immediate());
                let value = match word.funct3() {
                    0 => self.load(bus, address, 1)? as i8 as u64,
                    1 => self.load(bus, address, 2)? as i16 as u64,
                    2 => sign_extend_word(self.load(bus, address, 4)?),
                    3 => self.load(bus, address, 8)?,
                    4 => self.load(bus, address, 1)?,
                    5 => self.load(bus, address, 2)?,
                    6 => self.load(bus, address, 4)?,
                    _ => return Err(illegal),
                };
                self.set_register(word.rd(), value);
            }
            0x23 => {
                if word.funct3() > 3 {
                    return Err(illegal);
                }
                self.store(
                    bus,
                    a.wrapping_add(word.s_immediate()),
                    1 << word.funct3(),
                    b,
                )?;
            }
            0x13 => {
                let immediate = word.i_immediate();
                let shift = immediate as u32 & 0x3f;
                let value = match (word.funct3(), raw >> 26) {
                    (0, _) => a.wrapping_add(immediate),
                    (1, 0) => a << shift,
                    (2, _) => u64::from((a as i64) < (immediate as i64)),
                    (3, _) => u64::from(a < immediate),
                    (4, _) => a ^ immediate,
                    (5, 0) => a >> shift,
                    (5, 0x10) => ((a as i64) >> shift) as u64,
                    (6, _) => a | immediate,
                    (7, _) => a & immediate,
                    _ => return Err(illegal),
                };
                self.set_register(word.rd(), value);
            }
            0x1b => {
                let shift = word.rs2() as u32;
                let value = match (word.funct3(), word.funct7()) {
                    (0, _) => a.wrapping_add(word.i_immediate()) as i32,
                    (1, 0) => (a as i32) << shift,
                    (5, 0) => ((a as u32) >> shift) as i32,
                    (5, 0x20) => (a as i32) >> shift,
                    _ => return Err(illegal),
                };
                self.set_register(word.rd(), value as u64);
            }
            0x33 => {
                let value = match word.funct7() {
                    1 => multiply_divide(word.funct3(), a, b),
                    _ => integer(word.funct3(), word.funct7(), a, b).ok_or(illegal)?,
                };
                self.set_register(word.rd(), value);
            }
            0x3b => {
                let value = word_operation(word.funct3(), word.funct7(), a as u32, b as u32);
                self.set_register(word.rd(), value.ok_or(illegal)? as u64);
            }
            0x2f => {
                let size = match word.funct3() {
                    2 => 4,
                    3 => 8,
                    _ => return Err(illegal),
                };
                self.atomic(bus, word, size, a, b)?;
            }
            // `fence` y `fence.i`: hay un solo hart, los accesos van en orden y no se guardan
            // instrucciones decodificadas.
            0x0f if word.funct3() <= 1 => {}
            0x73 if word.funct3() == 0 => return self.system(raw, next_pc),
            0x73 => {
                self.csr_instruction(bus, word, a)?;
            }
            _ => return Err(illegal),
        }
        self.pc = next_pc;
        Ok(())
    }

    fn system(&mut self, raw: u32, next_pc: u64) -> Result<(), Exception> {
        const ECALL: u32 = 0x0000_0073;
        const EBREAK: u32 = 0x0010_0073;
        const SRET: u32 = 0x1020_0073;
        const WFI: u32 = 0x1050_0073;
        const MRET: u32 = 0x3020_0073;
        const SFENCE_VMA: u32 = 0x09;

        let illegal = Err(Exception::IllegalInstruction(raw));
        let in_supervisor = self.privilege == Privilege::Supervisor;
        match raw {
            ECALL => return Err(Exception::EnvironmentCall(self.privilege)),
            EBREAK => return Err(Exception::Breakpoint(self.pc)),
            MRET if self.privilege == Privilege::Machine => {
                self.return_from_machine();
                return Ok(());
            }
            SRET if self.privilege >= Privilege::Supervisor => {
                if in_supervisor && self.csrs.status(status::TSR) {
                    return illegal;
                }
                self.return_from_supervisor();
                return Ok(());
            }
            WFI if self.privilege >= Privilege::Supervisor => {
                if in_supervisor && self.csrs.status(status::TW) {
                    return illegal;
                }
                self.waiting = true;
            }
            _ if raw >> 25 == SFENCE_VMA && raw >> 7 & 0x1f == 0 => {
                let blocked = in_supervisor && self.csrs.status(status::TVM);
                if self.privilege < Privilege::Supervisor || blocked {
                    return illegal;
                }
            }
            _ => return illegal,
        }
        self.pc = next_pc;
        Ok(())
    }

    fn csr_instruction(&mut self, bus: &Bus, word: Word, a: u64) -> Result<(), Exception> {
        let illegal = Exception::IllegalInstruction(word.0);
        let csr = (word.0 >> 20) as u16;
        // En las variantes con inmediato, el campo rs1 es el valor.
        let operand = if word.funct3() & 4 != 0 {
            word.rs1() as u64
        } else {
            a
        };
        let devices = lines(bus);

        let old = self
            .csrs
            .read(csr, self.privilege, devices)
            .map_err(|_| illegal)?;
        // El valor para leer `mip` incluye las líneas de los dispositivos; al reescribirlo con
        // `csrs` o `csrc` no se pueden quedar pegadas en la parte de software.
        let base = if csr == crate::csr::address::MIP {
            self.csrs.mip
        } else {
            old
        };
        let new = match word.funct3() & 3 {
            1 => Some(operand),
            2 => (word.rs1() != 0).then_some(base | operand),
            3 => (word.rs1() != 0).then_some(base & !operand),
            _ => return Err(illegal),
        };
        if let Some(new) = new {
            self.csrs
                .write(csr, new, self.privilege)
                .map_err(|_| illegal)?;
        }
        self.set_register(word.rd(), old);
        Ok(())
    }

    fn atomic(
        &mut self,
        bus: &mut Bus,
        word: Word,
        size: u64,
        address: u64,
        b: u64,
    ) -> Result<(), Exception> {
        const LR: u32 = 0x02;
        const SC: u32 = 0x03;
        let illegal = Exception::IllegalInstruction(word.0);
        let operation = word.funct7() >> 2;
        let is_load = operation == LR;

        if !address.is_multiple_of(size) {
            return Err(if is_load {
                Exception::LoadMisaligned(address)
            } else {
                Exception::StoreMisaligned(address)
            });
        }
        let extend = |value: u64| {
            if size == 4 {
                sign_extend_word(value)
            } else {
                value
            }
        };

        if is_load {
            if word.rs2() != 0 {
                return Err(illegal);
            }
            let physical = self.translate_data(bus, address, Access::Load)?;
            let value = bus
                .load(physical, size)
                .map_err(|_| Exception::LoadAccessFault(address))?;
            self.reservation = Some((physical, size));
            self.set_register(word.rd(), extend(value));
            return Ok(());
        }

        let fault = Exception::StoreAccessFault(address);
        if operation == SC {
            let physical = self.translate_data(bus, address, Access::Store)?;
            // La reserva se gasta siempre, acierte o no.
            let reserved = self.reservation.take() == Some((physical, size));
            if reserved {
                bus.store(physical, size, b).map_err(|_| fault)?;
            }
            self.set_register(word.rd(), u64::from(!reserved));
            return Ok(());
        }

        let combine: fn(u64, u64, u64) -> u64 = match operation {
            0x00 => |old, new, _| old.wrapping_add(new),
            0x01 => |_, new, _| new,
            0x04 => |old, new, _| old ^ new,
            0x08 => |old, new, _| old | new,
            0x0c => |old, new, _| old & new,
            0x10 => |old, new, _| (old as i64).min(new as i64) as u64,
            0x14 => |old, new, _| (old as i64).max(new as i64) as u64,
            // Sin signo hay que comparar solo los bits que cuentan.
            0x18 => |old, new, mask| if old & mask <= new & mask { old } else { new },
            0x1c => |old, new, mask| if old & mask >= new & mask { old } else { new },
            _ => return Err(illegal),
        };
        let physical = self.translate_data(bus, address, Access::Store)?;
        let old = extend(bus.load(physical, size).map_err(|_| fault)?);
        let mask = u64::MAX >> (64 - 8 * size);
        bus.store(physical, size, combine(old, extend(b), mask))
            .map_err(|_| fault)?;
        self.set_register(word.rd(), old);
        Ok(())
    }
}

fn integer(funct3: u32, funct7: u32, a: u64, b: u64) -> Option<u64> {
    let shift = b as u32 & 0x3f;
    Some(match (funct3, funct7) {
        (0, 0) => a.wrapping_add(b),
        (0, 0x20) => a.wrapping_sub(b),
        (1, 0) => a << shift,
        (2, 0) => u64::from((a as i64) < (b as i64)),
        (3, 0) => u64::from(a < b),
        (4, 0) => a ^ b,
        (5, 0) => a >> shift,
        (5, 0x20) => ((a as i64) >> shift) as u64,
        (6, 0) => a | b,
        (7, 0) => a & b,
        _ => return None,
    })
}

/// Dividir entre cero no es un error en RISC-V: tiene un resultado fijado.
fn multiply_divide(funct3: u32, a: u64, b: u64) -> u64 {
    let (signed_a, signed_b) = (a as i64, b as i64);
    match funct3 {
        0 => a.wrapping_mul(b),
        1 => ((i128::from(signed_a) * i128::from(signed_b)) >> 64) as u64,
        2 => ((i128::from(signed_a) * i128::from(b)) >> 64) as u64,
        3 => ((u128::from(a) * u128::from(b)) >> 64) as u64,
        4 if b == 0 => u64::MAX,
        4 => signed_a.wrapping_div(signed_b) as u64,
        5 => a.checked_div(b).unwrap_or(u64::MAX),
        6 if b == 0 => a,
        6 => signed_a.wrapping_rem(signed_b) as u64,
        _ => a.checked_rem(b).unwrap_or(a),
    }
}

/// Las variantes `w`: operan con 32 bits y extienden el signo del resultado.
fn word_operation(funct3: u32, funct7: u32, a: u32, b: u32) -> Option<i32> {
    let (signed_a, signed_b) = (a as i32, b as i32);
    let shift = b & 0x1f;
    Some(match (funct3, funct7) {
        (0, 0) => signed_a.wrapping_add(signed_b),
        (0, 0x20) => signed_a.wrapping_sub(signed_b),
        (1, 0) => signed_a << shift,
        (5, 0) => (a >> shift) as i32,
        (5, 0x20) => signed_a >> shift,
        (0, 1) => signed_a.wrapping_mul(signed_b),
        (4, 1) if b == 0 => -1,
        (4, 1) => signed_a.wrapping_div(signed_b),
        (5, 1) => a.checked_div(b).unwrap_or(u32::MAX) as i32,
        (6, 1) if b == 0 => signed_a,
        (6, 1) => signed_a.wrapping_rem(signed_b),
        (7, 1) => a.checked_rem(b).unwrap_or(a) as i32,
        _ => return None,
    })
}
