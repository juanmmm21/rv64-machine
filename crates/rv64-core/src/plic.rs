//! PLIC: recoge las interrupciones de los dispositivos y las reparte entre los modos M y S, que
//! las reclaman, las atienden y avisan al terminar.

use crate::trap::Interrupt;

pub const PLIC_BASE: u64 = 0x0c00_0000;
pub const PLIC_SIZE: u64 = 0x60_0000;

const SOURCES: usize = 32;
const PENDING: u64 = 0x1000;
const ENABLE: u64 = 0x2000;
const ENABLE_STRIDE: u64 = 0x80;
const CONTEXT: u64 = 0x20_0000;
const CONTEXT_STRIDE: u64 = 0x1000;
const PRIORITY_MASK: u32 = 7;

/// Quién atiende: en la placa `virt`, el contexto 0 es el modo M del hart 0 y el 1 su modo S.
const CONTEXTS: [Interrupt; 2] = [Interrupt::MachineExternal, Interrupt::SupervisorExternal];

#[derive(Clone, Debug, Default)]
struct Context {
    enabled: u32,
    threshold: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Plic {
    priority: [u32; SOURCES],
    /// Un bit por fuente: la línea del dispositivo, si espera a que la reclamen y si la están
    /// atendiendo.
    level: u32,
    pending: u32,
    in_service: u32,
    contexts: [Context; 2],
    /// Bits de `mip` que resultan de todo lo anterior; se recalculan al cambiar algo.
    lines: u64,
}

impl Plic {
    /// Bits de `mip` que gobierna este dispositivo.
    pub fn pending(&self) -> u64 {
        self.lines
    }

    /// Cambia la línea de un dispositivo.
    pub fn set_level(&mut self, source: usize, high: bool) {
        let bit = 1 << source;
        let level = if high {
            self.level | bit
        } else {
            self.level & !bit
        };
        if level != self.level {
            self.level = level;
            self.update();
        }
    }

    pub fn read(&mut self, offset: u64) -> u32 {
        match offset {
            _ if offset < 4 * SOURCES as u64 => self.priority[(offset / 4) as usize],
            PENDING => self.pending,
            _ => match context_register(offset) {
                Some((context, Register::Enable)) => self.contexts[context].enabled,
                Some((context, Register::Threshold)) => self.contexts[context].threshold,
                Some((context, Register::Claim)) => self.claim(context),
                None => 0,
            },
        }
    }

    pub fn write(&mut self, offset: u64, value: u32) {
        match offset {
            // La fuente 0 no existe.
            0 => {}
            _ if offset < 4 * SOURCES as u64 => {
                self.priority[(offset / 4) as usize] = value & PRIORITY_MASK;
            }
            _ => match context_register(offset) {
                Some((context, Register::Enable)) => self.contexts[context].enabled = value & !1,
                Some((context, Register::Threshold)) => {
                    self.contexts[context].threshold = value & PRIORITY_MASK;
                }
                Some((context, Register::Claim)) => self.complete(context, value),
                None => {}
            },
        }
        self.update();
    }

    /// La fuente más prioritaria que puede atender ese contexto; a igualdad, la de menor número.
    fn candidate(&self, context: usize) -> Option<usize> {
        let ready = self.pending & self.contexts[context].enabled;
        (1..SOURCES)
            .filter(|source| ready & 1 << source != 0 && self.priority[*source] != 0)
            .min_by_key(|source| std::cmp::Reverse(self.priority[*source]))
    }

    /// Reclamar no mira el umbral: ese solo decide si se interrumpe.
    fn claim(&mut self, context: usize) -> u32 {
        let Some(source) = self.candidate(context) else {
            return 0;
        };
        self.pending &= !(1 << source);
        self.in_service |= 1 << source;
        self.update();
        source as u32
    }

    fn complete(&mut self, context: usize, source: u32) {
        let bit = 1u32.checked_shl(source).unwrap_or(0);
        // Se ignora el aviso de una fuente que ese contexto no tiene habilitada.
        self.in_service &= !(bit & self.contexts[context].enabled);
    }

    fn update(&mut self) {
        // Una fuente no vuelve a avisar hasta que se termina de atender.
        self.pending |= self.level & !self.in_service;
        self.lines = 0;
        for (context, interrupt) in CONTEXTS.into_iter().enumerate() {
            let above = |source| self.priority[source] > self.contexts[context].threshold;
            if self.candidate(context).is_some_and(above) {
                self.lines |= interrupt.mask();
            }
        }
    }
}

enum Register {
    Enable,
    Threshold,
    Claim,
}

fn context_register(offset: u64) -> Option<(usize, Register)> {
    let (base, stride) = if offset >= CONTEXT {
        (CONTEXT, CONTEXT_STRIDE)
    } else {
        (ENABLE, ENABLE_STRIDE)
    };
    let relative = offset.checked_sub(base)?;
    let context = usize::try_from(relative / stride)
        .ok()
        .filter(|index| *index < CONTEXTS.len())?;
    let register = match (base, relative % stride) {
        (ENABLE, 0) => Register::Enable,
        (CONTEXT, 0) => Register::Threshold,
        (CONTEXT, 4) => Register::Claim,
        _ => return None,
    };
    Some((context, register))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUPERVISOR_ENABLE: u64 = ENABLE + ENABLE_STRIDE;
    const SUPERVISOR_THRESHOLD: u64 = CONTEXT + CONTEXT_STRIDE;
    const SUPERVISOR_CLAIM: u64 = SUPERVISOR_THRESHOLD + 4;

    fn listening(sources: &[(u64, u32)]) -> Plic {
        let mut plic = Plic::default();
        for (source, priority) in sources {
            plic.write(4 * source, *priority);
        }
        plic.write(SUPERVISOR_ENABLE, u32::MAX);
        plic
    }

    #[test]
    fn a_source_waits_until_it_is_completed_to_fire_again() {
        let mut plic = listening(&[(10, 1)]);
        plic.set_level(10, true);
        assert_eq!(plic.pending(), Interrupt::SupervisorExternal.mask());
        assert_eq!(plic.read(SUPERVISOR_CLAIM), 10);
        assert_eq!(plic.pending(), 0);
        assert_eq!(plic.read(SUPERVISOR_CLAIM), 0);
        // La línea sigue alta, así que al terminar vuelve a avisar.
        plic.write(SUPERVISOR_CLAIM, 10);
        assert_ne!(plic.pending(), 0);
        plic.read(SUPERVISOR_CLAIM);
        plic.set_level(10, false);
        plic.write(SUPERVISOR_CLAIM, 10);
        assert_eq!(plic.pending(), 0);
    }

    #[test]
    fn claims_go_by_priority_and_then_by_number() {
        let mut plic = listening(&[(3, 1), (5, 2), (7, 2)]);
        for source in [3, 5, 7] {
            plic.set_level(source, true);
        }
        let order = [(); 4].map(|()| plic.read(SUPERVISOR_CLAIM));
        assert_eq!(order, [5, 7, 3, 0]);
    }

    #[test]
    fn the_threshold_silences_low_priorities() {
        let mut plic = listening(&[(10, 2)]);
        plic.write(SUPERVISOR_THRESHOLD, 2);
        plic.set_level(10, true);
        assert_eq!(plic.pending(), 0);
        plic.write(SUPERVISOR_THRESHOLD, 1);
        assert_ne!(plic.pending(), 0);
    }

    #[test]
    fn only_a_context_that_listens_to_a_source_can_complete_it() {
        let mut plic = listening(&[(10, 1)]);
        plic.set_level(10, true);
        assert_eq!(plic.read(SUPERVISOR_CLAIM), 10);
        // El contexto de M no la tiene habilitada: su aviso no cuenta.
        plic.write(CONTEXT + 4, 10);
        assert_eq!(plic.pending(), 0);
        plic.write(SUPERVISOR_CLAIM, 10);
        assert_ne!(plic.pending(), 0);
    }
}
