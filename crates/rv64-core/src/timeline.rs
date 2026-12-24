//! La máquina con memoria de lo que ha hecho, para volver a cualquier momento reciente.
//!
//! No guarda cada paso: cada cierto tiempo hace una foto de lo que ha cambiado, y apunta lo que
//! viene de fuera, que son las teclas, lo que llega por la red y los saltos del reloj. Como la máquina es determinista (ADR
//! 0003), volver a un paso es recuperar la foto anterior y repetir lo que falta (ADR 0004).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::bus::Devices;
use crate::hart::Hart;
use crate::machine::{Event, Machine, Stop};
use crate::memory::Memory;

/// Lo más que hay que repetir para volver a un paso.
const STEPS_PER_CHECKPOINT: u64 = 1_000_000;
/// Una máquina dormida apenas da pasos, pero apunta un salto del reloj cada vez que se la mira.
const EVENTS_PER_CHECKPOINT: usize = 4096;
const CHECKPOINTS: usize = 256;

/// Lo que le llega a la máquina de fuera.
#[derive(Clone, Debug)]
enum External {
    Input(Vec<u8>),
    Frame(Vec<u8>),
    Clock(u64),
}

/// Las páginas que han cambiado desde la foto anterior. La primera foto tiene todas las que no están
/// a cero.
type Pages = BTreeMap<usize, Box<[u8]>>;

#[derive(Clone, Debug)]
struct Checkpoint {
    step: u64,
    hart: Hart,
    devices: Devices,
    /// Cuánto se había escrito en la terminal.
    printed: usize,
    ram: Pages,
    disk: Pages,
}

#[derive(Clone, Debug)]
pub struct Timeline {
    machine: Machine,
    checkpoints: VecDeque<Checkpoint>,
    /// La foto de la que parte el estado actual: lo escrito desde ella está apuntado en el bus.
    base: usize,
    /// Por orden. Lo de un paso le llega a la máquina justo antes de dar el siguiente.
    externals: VecDeque<(u64, External)>,
    /// Último paso que se conoce. Si la máquina está antes, es que se ha vuelto atrás.
    end: u64,
    /// Lo escrito en la terminal hasta el último paso conocido.
    output: Vec<u8>,
    /// Cuánto de eso se había escrito ya en el paso actual.
    printed: usize,
}

impl Timeline {
    /// Lo que la máquina haya hecho antes no se podrá recuperar.
    pub fn new(mut machine: Machine) -> Timeline {
        let output = machine.bus.take_output();
        let mut timeline = Timeline {
            end: machine.steps,
            machine,
            checkpoints: VecDeque::new(),
            base: 0,
            externals: VecDeque::new(),
            printed: output.len(),
            output,
        };
        timeline.take_checkpoint();
        timeline
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Todo lo que se ha escrito en la terminal hasta el paso actual.
    pub fn printed(&self) -> &[u8] {
        &self.output[..self.printed]
    }

    /// El paso más antiguo al que se puede volver.
    pub fn start(&self) -> u64 {
        self.checkpoints
            .front()
            .map_or(self.end, |first| first.step)
    }

    /// El último paso conocido.
    pub fn end(&self) -> u64 {
        self.end
    }

    /// Teclea. Si se había vuelto atrás, lo que pasó después se olvida.
    pub fn type_in(&mut self, bytes: &[u8]) {
        self.add_external(External::Input(bytes.to_vec()));
    }

    /// Llega una trama por la red.
    pub fn receive_frame(&mut self, frame: &[u8]) {
        self.add_external(External::Frame(frame.to_vec()));
    }

    /// Lo que la máquina ha mandado por la red. Lo que se repite al ir de un momento a otro no
    /// vuelve a salir.
    pub fn take_frames(&mut self) -> Vec<Vec<u8>> {
        self.machine.bus.take_frames()
    }

    /// Adelanta el reloj, como si la máquina hubiera dormido ese tiempo.
    pub fn advance_clock(&mut self, ticks: u64) {
        self.add_external(External::Clock(ticks));
    }

    /// Avanza hasta `budget` pasos, o hasta que la máquina se apague o se quede esperando, y
    /// enseña cada uno a `observe`. Si se había vuelto atrás, lo que pasó después se olvida.
    pub fn run(&mut self, budget: u64, mut observe: impl FnMut(&Machine, Event)) -> Stop {
        self.forget_future();
        let limit = self.machine.steps + budget;
        let stop = loop {
            if let Some(power_off) = self.machine.power_off() {
                break Stop::PoweredOff(power_off);
            }
            if self.machine.steps >= limit {
                break Stop::Budget;
            }
            let last = &self.checkpoints[self.base];
            if self.machine.steps - last.step >= STEPS_PER_CHECKPOINT && self.is_untouched() {
                self.collect_output();
                self.take_checkpoint();
            }
            let event = self.machine.step();
            observe(&self.machine, event);
            if event == Event::Waiting {
                break Stop::Waiting;
            }
        };
        self.collect_output();
        self.end = self.machine.steps;
        stop
    }

    /// Lleva la máquina a un paso conocido, hacia atrás o hacia delante. Lo que se conoce de
    /// después se conserva. Fuera de lo que se recuerda, va al extremo más cercano.
    pub fn go_to(&mut self, step: u64) {
        self.replay_to(step, |_, _| {});
    }

    /// Lo mismo, y enseña a `observe` los pasos que se repiten para llegar: de la foto anterior a
    /// ese momento.
    pub fn replay_to(&mut self, step: u64, mut observe: impl FnMut(&Machine, Event)) {
        let step = step.clamp(self.start(), self.end);
        let next = self
            .checkpoints
            .partition_point(|checkpoint| checkpoint.step <= step);
        self.restore(next.saturating_sub(1));
        let first = self
            .externals
            .partition_point(|(at, _)| *at < self.machine.steps);
        for index in first..self.externals.len() {
            // Lo que llega en el propio paso de destino es ya parte de lo siguiente, salvo que
            // no haya siguiente.
            let (at, external) = &self.externals[index];
            if *at >= step && step != self.end {
                break;
            }
            while self.machine.steps < *at {
                let event = self.machine.step();
                observe(&self.machine, event);
            }
            apply(&mut self.machine, external);
        }
        while self.machine.steps < step {
            let event = self.machine.step();
            observe(&self.machine, event);
        }
        self.machine.bus.take_frames();
        self.collect_output();
    }

    fn add_external(&mut self, external: External) {
        self.forget_future();
        let last = &self.checkpoints[self.base];
        let since = self.externals.partition_point(|(at, _)| *at < last.step);
        if self.externals.len() - since >= EVENTS_PER_CHECKPOINT && self.is_untouched() {
            self.take_checkpoint();
        }
        apply(&mut self.machine, &external);
        self.externals.push_back((self.machine.steps, external));
    }

    /// Si en este paso aún no ha llegado nada de fuera. Las fotos son siempre de antes: lo que
    /// llega en su mismo paso se repite al volver a ella.
    fn is_untouched(&self) -> bool {
        let last = self.externals.back().map(|(at, _)| *at);
        last.is_none_or(|at| at < self.machine.steps)
    }

    fn collect_output(&mut self) {
        let new = self.machine.bus.take_output();
        // Lo que se repite ya está apuntado.
        let known = new.len().min(self.output.len() - self.printed);
        self.output.extend(&new[known..]);
        self.printed += new.len();
    }

    /// Tira lo que se sabía de más allá del paso actual.
    fn forget_future(&mut self) {
        let now = self.machine.steps;
        if now == self.end {
            return;
        }
        self.end = now;
        self.output.truncate(self.printed);
        self.checkpoints.truncate(self.base + 1);
        let known = self.externals.partition_point(|(at, _)| *at < now);
        self.externals.truncate(known);
    }

    /// Solo desde el último paso conocido.
    fn take_checkpoint(&mut self) {
        let bus = &mut self.machine.bus;
        let ram = changed_pages(&mut bus.ram);
        let disk = bus.disk.as_mut();
        let disk = disk.map_or_else(Pages::new, |disk| changed_pages(&mut disk.contents));
        self.checkpoints.push_back(Checkpoint {
            step: self.machine.steps,
            hart: self.machine.hart.clone(),
            devices: self.machine.bus.devices(),
            printed: self.printed,
            ram,
            disk,
        });
        if self.checkpoints.len() > CHECKPOINTS {
            self.forget_oldest();
        }
        self.base = self.checkpoints.len() - 1;
    }

    fn forget_oldest(&mut self) {
        let Some(oldest) = self.checkpoints.pop_front() else {
            return;
        };
        if let Some(first) = self.checkpoints.front_mut() {
            for (older, newer) in [(oldest.ram, &mut first.ram), (oldest.disk, &mut first.disk)] {
                for (page, contents) in older {
                    newer.entry(page).or_insert(contents);
                }
            }
            let start = first.step;
            self.externals.retain(|(at, _)| *at >= start);
        }
    }

    fn restore(&mut self, target: usize) {
        let bus = &mut self.machine.bus;
        restore_pages(&mut bus.ram, &self.checkpoints, self.base, target, |at| {
            &at.ram
        });
        if let Some(disk) = &mut bus.disk {
            let disk = &mut disk.contents;
            restore_pages(disk, &self.checkpoints, self.base, target, |at| &at.disk);
        }
        let checkpoint = &self.checkpoints[target];
        self.machine.hart = checkpoint.hart.clone();
        self.machine.bus.restore_devices(checkpoint.devices.clone());
        self.machine.steps = checkpoint.step;
        self.printed = checkpoint.printed;
        self.base = target;
    }
}

fn changed_pages(memory: &mut Memory) -> Pages {
    let written = memory.take_written_pages();
    written
        .into_iter()
        .map(|page| (page, memory.page(page).into()))
        .collect()
}

/// Deja la memoria como en la foto `target`, viniendo de la foto `base` y lo escrito desde ella.
fn restore_pages(
    memory: &mut Memory,
    checkpoints: &VecDeque<Checkpoint>,
    base: usize,
    target: usize,
    pages: impl Fn(&Checkpoint) -> &Pages,
) {
    // Solo puede ser distinto lo que se ha escrito entre una foto y otra, y desde la última.
    let mut changed: BTreeSet<usize> = memory.take_written_pages().into_iter().collect();
    for checkpoint in checkpoints.range(base.min(target) + 1..=base.max(target)) {
        changed.extend(pages(checkpoint).keys());
    }
    for page in changed {
        let mut earlier = checkpoints.range(..=target).rev();
        let contents = earlier.find_map(|checkpoint| pages(checkpoint).get(&page));
        memory.restore_page(page, contents.map(|contents| &**contents));
    }
}

fn apply(machine: &mut Machine, external: &External) {
    match external {
        External::Input(bytes) => machine.bus.push_input(bytes),
        External::Frame(frame) => machine.bus.receive_frame(frame),
        External::Clock(ticks) => {
            let mtime = &mut machine.bus.clint.mtime;
            *mtime = mtime.saturating_add(*ticks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::Disk;
    use crate::elf::ElfImage;
    use crate::machine::PowerOff;
    use crate::network::Network;

    const RAM: usize = 1 << 20;

    fn start(program: &[u8]) -> Timeline {
        let mut machine = Machine::new(RAM);
        machine.load(&ElfImage::parse(program).unwrap()).unwrap();
        Timeline::new(machine)
    }

    fn assert_same(timeline: &Timeline, expected: &Timeline) {
        let state = |timeline: &Timeline| {
            let machine = &timeline.machine;
            let devices = machine.bus.devices();
            let disk = machine.bus.disk().map(|disk| disk.contents());
            format!("{} {:?} {devices:?} {disk:?}", machine.steps, machine.hart)
        };
        assert_eq!(state(timeline), state(expected));
        assert!(
            timeline.machine.bus.ram(crate::RAM_BASE, RAM)
                == expected.machine.bus.ram(crate::RAM_BASE, RAM)
        );
        assert_eq!(timeline.printed(), expected.printed());
    }

    /// Corre anotando copias, y luego visita esos momentos en desorden.
    #[test]
    fn any_known_step_can_be_visited_again_in_any_order() {
        let mut timeline = start(include_bytes!("../tests/programs/primes.elf"));
        let mut moments = vec![timeline.clone()];
        for steps in [10, 999_990, 1, 1_500_000, 700_000, 2_000_001] {
            timeline.run(steps, |_, _| {});
            moments.push(timeline.clone());
        }
        assert!(timeline.checkpoints.len() > 3);
        for index in [6, 0, 5, 2, 3, 1, 4, 6, 3] {
            timeline.go_to(moments[index].machine.steps);
            assert_same(&timeline, &moments[index]);
        }
    }

    /// Lo que se ve al repetir es lo que se vio la primera vez.
    #[test]
    fn a_replay_shows_the_same_steps() {
        let mut timeline = start(include_bytes!("../tests/programs/keyboard.elf"));
        let mut seen = Vec::new();
        for key in *b"hola" {
            timeline.advance_clock(1234);
            timeline.type_in(&[key]);
            timeline.run(100_000, |machine, event| seen.push((machine.steps, event)));
        }
        let mut again = Vec::new();
        let middle = seen.len() / 2;
        timeline.replay_to(seen[middle].0, |machine, event| {
            again.push((machine.steps, event));
        });
        assert_eq!(again, seen[..=middle]);
    }

    #[test]
    fn what_came_from_outside_happens_again_at_the_same_time() {
        let mut timeline = start(include_bytes!("../tests/programs/keyboard.elf"));
        let mut moments = Vec::new();
        let mut stop = timeline.run(100_000, |_, _| {});
        for key in *b"hola.nada" {
            if stop != Stop::Waiting {
                break;
            }
            timeline.advance_clock(1234);
            timeline.type_in(&[key]);
            moments.push(timeline.clone());
            stop = timeline.run(100_000, |_, _| {});
        }
        assert!(moments.len() > 2);
        let finished = timeline.clone();
        // En el paso de cada tecla se ve la máquina justo antes de que llegue.
        for moment in moments.iter().rev() {
            timeline.go_to(moment.machine.steps);
            timeline.go_to(moment.machine.steps + 1);
            let mut expected = moment.clone();
            expected.run(1, |_, _| {});
            assert_same(&timeline, &expected);
        }
        timeline.go_to(u64::MAX);
        assert_same(&timeline, &finished);
    }

    #[test]
    fn the_disk_goes_back_too() {
        let mut machine = Machine::new(RAM);
        let program = include_bytes!("../tests/programs/disk.elf");
        machine.load(&ElfImage::parse(program).unwrap()).unwrap();
        machine.bus.insert_disk(Disk::new(vec![b'>'; 9000]));
        let mut timeline = Timeline::new(machine);
        let mut moments = vec![timeline.clone()];
        while timeline.run(150, |_, _| {}) == Stop::Budget {
            // Con fotos cada poco, para pasar por muchas.
            timeline.take_checkpoint();
            moments.push(timeline.clone());
        }
        assert_eq!(timeline.printed(), b">abc");
        assert!(moments.len() > 5);
        let count = moments.len();
        for index in (0..count).rev().chain(0..count).step_by(3) {
            timeline.go_to(moments[index].machine.steps);
            assert_same(&timeline, &moments[index]);
        }
        // Al olvidar lo más antiguo, el disco del principio pasa a la foto siguiente.
        timeline.go_to(u64::MAX);
        timeline.forget_oldest();
        timeline.base -= 1;
        timeline.go_to(moments[1].machine.steps);
        assert_same(&timeline, &moments[1]);
    }

    #[test]
    fn the_network_goes_back_but_nothing_is_sent_twice() {
        let mut machine = Machine::new(RAM);
        let program = include_bytes!("../tests/programs/network.elf");
        machine.load(&ElfImage::parse(program).unwrap()).unwrap();
        machine.bus.insert_network(Network::new([2, 0, 0, 0, 0, 1]));
        let mut timeline = Timeline::new(machine);
        assert_eq!(timeline.run(100_000, |_, _| {}), Stop::Waiting);
        assert_eq!(timeline.take_frames().len(), 1);
        let before = timeline.clone();
        timeline.advance_clock(100);
        timeline.receive_frame(&[&[0; 14][..], b"eco", &[0; 43]].concat());
        assert_eq!(
            timeline.run(100_000, |_, _| {}),
            Stop::PoweredOff(PowerOff::Success)
        );
        assert_eq!(timeline.printed(), b"eco");
        assert_eq!(timeline.take_frames().len(), 1);
        let after = timeline.clone();
        timeline.go_to(before.machine.steps);
        assert_same(&timeline, &before);
        timeline.go_to(u64::MAX);
        assert_same(&timeline, &after);
        assert!(timeline.take_frames().is_empty());
        // En otro futuro sí sale, porque no es el mismo.
        timeline.go_to(0);
        timeline.run(100_000, |_, _| {});
        assert_eq!(timeline.take_frames().len(), 1);
    }

    #[test]
    fn a_key_that_comes_with_a_checkpoint_is_not_typed_twice() {
        let mut timeline = start(include_bytes!("../tests/programs/keyboard.elf"));
        timeline.run(100_000, |_, _| {});
        // Obliga a que toque foto en el mismo paso en el que se teclea.
        timeline.machine.steps += STEPS_PER_CHECKPOINT;
        timeline.end = timeline.machine.steps;
        timeline.take_checkpoint();
        timeline.machine.steps += STEPS_PER_CHECKPOINT;
        timeline.end = timeline.machine.steps;
        timeline.type_in(b"a");
        timeline.run(3, |_, _| {});
        let step = timeline.checkpoints[timeline.base].step;
        assert!(timeline.externals.iter().all(|(at, _)| *at != step));
    }

    #[test]
    fn doing_something_else_in_the_past_forgets_what_came_after() {
        let mut timeline = start(include_bytes!("../tests/programs/echo.elf"));
        timeline.run(100, |_, _| {});
        let before = timeline.clone();
        timeline.type_in(b"uno.");
        assert_eq!(
            timeline.run(100_000, |_, _| {}),
            Stop::PoweredOff(PowerOff::Success)
        );
        assert_eq!(timeline.printed(), b"uno");
        timeline.go_to(before.machine.steps);
        assert_same(&timeline, &before);
        assert!(timeline.end() > before.end());
        timeline.type_in(b"dos.");
        assert_eq!(timeline.end(), before.end());
        timeline.run(100_000, |_, _| {});
        assert_eq!(timeline.printed(), b"dos");
        // Al repetirlo, solo existe lo segundo.
        let after = timeline.clone();
        timeline.go_to(0);
        timeline.go_to(u64::MAX);
        assert_same(&timeline, &after);
    }

    #[test]
    fn a_new_future_does_not_use_the_checkpoints_of_the_old_one() {
        let mut timeline = start(include_bytes!("../tests/programs/primes.elf"));
        timeline.run(3_500_000, |_, _| {});
        timeline.go_to(1_200_000);
        timeline.advance_clock(5);
        timeline.run(1_300_000, |_, _| {});
        let middle = timeline.clone();
        timeline.run(700_000, |_, _| {});
        let after = timeline.clone();
        timeline.go_to(1_100_000);
        timeline.go_to(2_500_000);
        assert_same(&timeline, &middle);
        timeline.go_to(u64::MAX);
        assert_same(&timeline, &after);
    }

    #[test]
    fn the_oldest_is_forgotten_and_the_rest_still_works() {
        let mut timeline = start(include_bytes!("../tests/programs/primes.elf"));
        timeline.run(3_500_000, |_, _| {});
        let start = timeline.checkpoints[2].step;
        timeline.forget_oldest();
        timeline.forget_oldest();
        timeline.base -= 2;
        assert_eq!(timeline.start(), start);
        let now = timeline.clone();
        timeline.go_to(0);
        assert_eq!(timeline.machine.steps, start);
        timeline.go_to(u64::MAX);
        assert_same(&timeline, &now);
    }
}
