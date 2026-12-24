//! Programas propios, para lo que los riscv-tests no miran: qué se apunta al entrar en un trap,
//! las interrupciones, los dispositivos y que la máquina sea determinista. Si algo no cuadra, el
//! programa se apaga con el código de la comprobación que ha fallado.

// La excepción de clippy.toml para los tests no llega a las funciones auxiliares de este fichero.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;

use rv64_core::{
    Disk, ElfImage, Event, Interrupt, Machine, MachineError, Network, PowerOff, Privilege, Stop,
    Trap,
};

const RAM_SIZE: usize = 1 << 20;
const BUDGET: u64 = 100_000;

fn machine(name: &str) -> Machine {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/programs/{name}.elf"));
    let file = fs::read(path).unwrap();
    let mut machine = Machine::new(RAM_SIZE);
    machine.load(&ElfImage::parse(&file).unwrap()).unwrap();
    machine
}

#[test]
fn prints_through_the_serial_port_and_powers_off() {
    let mut machine = machine("hello");
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Success));
    assert_eq!(machine.bus.take_output(), b"hello from rv64-machine\n");
}

#[test]
fn reads_what_is_typed() {
    let mut machine = machine("echo");
    assert_eq!(machine.run(100), Stop::Budget);
    machine.bus.push_input(b"hola.nada");
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Success));
    assert_eq!(machine.bus.take_output(), b"hola");
}

#[test]
fn traps_cross_the_three_modes() {
    let mut machine = machine("traps");
    let mut modes = Vec::new();
    while machine.power_off().is_none() && machine.steps() < BUDGET {
        if modes.last() != Some(&machine.hart.privilege) {
            modes.push(machine.hart.privilege);
        }
        machine.step();
    }
    assert_eq!(machine.power_off(), Some(PowerOff::Success));
    use Privilege::{Machine as M, Supervisor as S, User as U};
    assert_eq!(modes, [M, S, U, S, U, S, M]);
}

#[test]
fn sleeps_until_the_timer_and_delegates_interrupts() {
    let mut machine = machine("interrupts");
    assert_eq!(machine.run(BUDGET), Stop::Waiting);
    let mut waited = 0;
    while machine.step() == Event::Waiting {
        waited += 1;
    }
    assert!(waited > 100, "solo ha esperado {waited} pasos");
    // Despierta con las interrupciones apagadas: el trap llega al volver a encenderlas.
    let trap = (0..10).find_map(|_| match machine.step() {
        Event::Trapped { trap, .. } => Some(trap),
        _ => None,
    });
    assert_eq!(trap, Some(Trap::Interrupt(Interrupt::MachineTimer)));
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Success));
}

#[test]
fn a_key_wakes_the_machine_through_the_plic() {
    let mut machine = machine("keyboard");
    assert_eq!(machine.run(BUDGET), Stop::Waiting);
    assert!(machine.listens_to_devices());
    assert!(!machine.skip_to_timer(), "no hay ningún reloj programado");
    machine.bus.push_input(b"ho");
    assert_eq!(machine.run(BUDGET), Stop::Waiting);
    assert_eq!(machine.bus.take_output(), b"ho");
    machine.bus.push_input(b"la.");
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Success));
    assert_eq!(machine.bus.take_output(), b"la");
}

#[test]
fn the_supervisor_has_its_own_timer() {
    let mut machine = machine("supervisor-timer");
    let mut ticks = 0;
    loop {
        match machine.run(BUDGET) {
            Stop::Waiting => {
                assert!(machine.skip_to_timer());
                ticks += 1;
            }
            stop => break assert_eq!(stop, Stop::PoweredOff(PowerOff::Success)),
        }
    }
    assert_eq!(ticks, 3);
}

#[test]
fn skipping_to_the_timer_ends_the_wait() {
    let mut machine = machine("interrupts");
    assert_eq!(machine.run(BUDGET), Stop::Waiting);
    assert!(machine.skip_to_timer());
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Success));
}

fn with_disk() -> Machine {
    let mut machine = machine("disk");
    let mut image = vec![0; 1024];
    image[0] = b'>';
    machine.bus.insert_disk(Disk::new(image));
    machine
}

#[test]
fn saves_to_the_disk_and_reads_it_back() {
    let mut machine = with_disk();
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Success));
    assert_eq!(machine.bus.take_output(), b">abc");
    let disk = machine.bus.disk().unwrap();
    assert_eq!(disk.after_power_cut()[512], b'c');
    assert!(disk.after_power_cut() == disk.contents());
}

#[test]
fn an_empty_slot_is_not_a_disk() {
    let mut machine = machine("disk");
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Failure(1)));
}

fn on_the_network(number: u8) -> Machine {
    let mut machine = machine("network");
    let address = [2, 0, 0, 0, 0, number];
    machine.bus.insert_network(Network::new(address));
    machine
}

#[test]
fn two_machines_talk_through_a_cable() {
    let mut machines = [on_the_network(1), on_the_network(2)];
    // Nadie escucha todavía: lo que manda la primera se pierde, y lo repite.
    assert_eq!(machines[0].run(BUDGET), Stop::Waiting);
    let first = machines[0].bus.take_frames();
    assert_eq!(first.len(), 1);
    assert_eq!(
        first[0][..14],
        [255, 255, 255, 255, 255, 255, 2, 0, 0, 0, 0, 1, 0x88, 0xb5]
    );
    while machines.iter().any(|machine| machine.power_off().is_none()) {
        for index in 0..2 {
            let machine = &mut machines[index];
            assert!(machine.steps() < BUDGET);
            if machine.run(1000) == Stop::Waiting {
                machine.skip_to_timer();
            }
            for frame in machine.bus.take_frames() {
                machines[1 - index].bus.receive_frame(&frame);
            }
        }
    }
    for mut machine in machines {
        assert_eq!(machine.power_off(), Some(PowerOff::Success));
        assert_eq!(machine.bus.take_output(), b"hola por el cable");
    }
}

#[test]
fn an_empty_slot_is_not_a_network_card() {
    let mut machine = machine("network");
    assert_eq!(machine.run(BUDGET), Stop::PoweredOff(PowerOff::Failure(1)));
}

#[test]
fn a_copy_of_the_machine_follows_the_same_path() {
    let mut original = machine("traps");
    original.run(40);
    let mut copy = original.clone();
    while original.power_off().is_none() && original.steps() < BUDGET {
        assert_eq!(original.step(), copy.step());
    }
    assert_eq!(copy.power_off(), Some(PowerOff::Success));
}

#[test]
fn a_program_that_does_not_fit_is_rejected() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/programs/traps.elf");
    let file = fs::read(path).unwrap();
    let error = Machine::new(4096)
        .load(&ElfImage::parse(&file).unwrap())
        .unwrap_err();
    assert!(matches!(error, MachineError::SegmentOutsideRam { .. }));
}

#[test]
fn a_damaged_elf_is_an_error_and_never_a_panic() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/programs/hello.elf");
    let file = fs::read(path).unwrap();
    for length in 0..file.len() {
        if let Ok(image) = ElfImage::parse(&file[..length]) {
            let _ = image.symbol("_start");
        }
    }
    // Cada byte de la cabecera, puesto al máximo: desplazamientos y tamaños absurdos.
    for index in 0..64 {
        let mut damaged = file.clone();
        damaged[index] = 0xff;
        if let Ok(image) = ElfImage::parse(&damaged) {
            let _ = image.symbol("_start");
            let _ = Machine::new(RAM_SIZE).load(&image);
        }
    }
}
