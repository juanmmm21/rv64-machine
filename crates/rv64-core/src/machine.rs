//! La máquina entera: un hart, su memoria y sus dispositivos, y el reloj que los hace avanzar.

use thiserror::Error;

use crate::bus::{Bus, RAM_BASE};
use crate::elf::ElfImage;
use crate::hart::{Hart, Outcome};
use crate::trap::{Interrupt, Trap};

/// Pasos del hart por cada tic de `mtime`. El tiempo sale de lo ejecutado y no del reloj del
/// anfitrión, para que dos ejecuciones iguales pasen por los mismos estados (ADR 0003).
const STEPS_PER_TICK: u64 = 10;

/// Frecuencia de `mtime` que esperan los programas: la de la placa `virt` de QEMU.
pub const TICKS_PER_SECOND: u64 = 10_000_000;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum MachineError {
    #[error("el segmento en 0x{address:x} ({size} bytes) no cabe en la RAM")]
    SegmentOutsideRam { address: u64, size: u64 },
}

/// Lo que ha pasado en un paso.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Se ha completado la instrucción que había en `pc`.
    Retired { pc: u64 },
    /// El hart se ha desviado a un manejador desde `pc`.
    Trapped { pc: u64, trap: Trap },
    /// El hart sigue parado en un `wfi`.
    Waiting,
}

/// Cómo ha pedido el programa que se apague la máquina.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerOff {
    Success,
    Failure(u16),
    Reset,
}

/// Por qué ha vuelto `Machine::run`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Se ha agotado el número de pasos pedido.
    Budget,
    PoweredOff(PowerOff),
    /// Nada que hacer hasta una interrupción. Quien use la máquina decide si espera de verdad,
    /// mete entrada o adelanta el reloj con `skip_to_timer`.
    Waiting,
}

#[derive(Clone, Debug)]
pub struct Machine {
    pub hart: Hart,
    pub bus: Bus,
    pub(crate) steps: u64,
}

impl Machine {
    pub fn new(ram_size: usize) -> Machine {
        Machine {
            hart: Hart::new(RAM_BASE),
            bus: Bus::new(ram_size),
            steps: 0,
        }
    }

    /// Copia un ejecutable a la RAM y deja el hart en su punto de entrada.
    pub fn load(&mut self, image: &ElfImage<'_>) -> Result<(), MachineError> {
        for segment in &image.segments {
            let outside = MachineError::SegmentOutsideRam {
                address: segment.address,
                size: segment.memory_size,
            };
            let size = usize::try_from(segment.memory_size).map_err(|_| outside.clone())?;
            if self.bus.ram(segment.address, size).is_none() {
                return Err(outside);
            }
            self.bus
                .write_ram(segment.address, segment.data)
                .map_err(|_| outside.clone())?;
            let zeroed = vec![0; size - segment.data.len()];
            let end = segment.address + segment.data.len() as u64;
            self.bus.write_ram(end, &zeroed).map_err(|_| outside)?;
        }
        self.hart = Hart::new(image.entry);
        Ok(())
    }

    /// Pasos dados desde que se encendió.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    pub fn step(&mut self) -> Event {
        let pc = self.hart.pc;
        let outcome = self.hart.step(&mut self.bus);
        self.steps += 1;
        if self.steps.is_multiple_of(STEPS_PER_TICK) {
            self.bus.clint.mtime = self.bus.clint.mtime.wrapping_add(1);
        }
        match outcome {
            Outcome::Retired => Event::Retired { pc },
            Outcome::Trapped(trap) => Event::Trapped { pc, trap },
            Outcome::Waiting => Event::Waiting,
        }
    }

    /// Avanza hasta `budget` pasos, o hasta que la máquina se apague o se quede esperando.
    pub fn run(&mut self, budget: u64) -> Stop {
        for _ in 0..budget {
            let event = self.step();
            if let Some(power_off) = self.power_off() {
                return Stop::PoweredOff(power_off);
            }
            if event == Event::Waiting {
                return Stop::Waiting;
            }
        }
        Stop::Budget
    }

    /// Lo que se ha escrito en el dispositivo de apagado, si es una orden que conoce.
    pub fn power_off(&self) -> Option<PowerOff> {
        let word = self.bus.finisher?;
        match word & 0xffff {
            0x5555 => Some(PowerOff::Success),
            0x3333 => Some(PowerOff::Failure((word >> 16) as u16)),
            0x7777 => Some(PowerOff::Reset),
            _ => None,
        }
    }

    /// Tics que faltan para la próxima interrupción de reloj que puede despertar al hart.
    pub fn ticks_until_timer(&self) -> Option<u64> {
        let clint = &self.bus.clint;
        let machine_listening = self.hart.csrs.mie & Interrupt::MachineTimer.mask() != 0;
        let machine = machine_listening.then_some(clint.mtimecmp);
        [machine, self.hart.csrs.supervisor_deadline()]
            .into_iter()
            .flatten()
            // El valor máximo es la forma habitual de no pedir ninguna.
            .filter(|deadline| *deadline != u64::MAX)
            .min()
            .map(|deadline| deadline.saturating_sub(clint.mtime))
    }

    /// Adelanta el reloj hasta la próxima interrupción programada, para no gastar pasos en
    /// esperar. Devuelve `false` si no hay ninguna que pueda despertar al hart.
    pub fn skip_to_timer(&mut self) -> bool {
        let Some(ticks) = self.ticks_until_timer() else {
            return false;
        };
        self.bus.clint.mtime += ticks;
        true
    }

    /// Si algo que llegue de un dispositivo, como una tecla, puede despertar al hart.
    pub fn listens_to_devices(&self) -> bool {
        let external = Interrupt::MachineExternal.mask() | Interrupt::SupervisorExternal.mask();
        self.hart.csrs.mie & external != 0
    }
}
