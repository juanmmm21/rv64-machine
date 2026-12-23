//! Los riscv-tests oficiales, compilados con `scripts/build-riscv-tests.sh`. Cada uno escribe en
//! `tohost` un 1 si pasa, o el número del caso que falla.

// La excepción de clippy.toml para los tests no llega a las funciones auxiliares de este fichero.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;

use rv64_core::{ElfImage, Machine};

const RAM_SIZE: usize = 1 << 20;
const MAX_STEPS: u64 = 200_000;

fn run(path: &PathBuf) -> Result<(), String> {
    let file = fs::read(path).map_err(|error| error.to_string())?;
    let image = ElfImage::parse(&file).map_err(|error| error.to_string())?;
    let tohost = image
        .symbol("tohost")
        .map_err(|error| error.to_string())?
        .ok_or("no tiene el símbolo tohost")?;
    let mut machine = Machine::new(RAM_SIZE);
    machine.load(&image).map_err(|error| error.to_string())?;
    for _ in 0..MAX_STEPS {
        machine.step();
        match machine.bus.load(tohost, 4) {
            Ok(0) => {}
            Ok(1) => return Ok(()),
            Ok(code) => return Err(format!("falla el caso {} (código {code})", code >> 1)),
            Err(_) => return Err("tohost está fuera de la RAM".into()),
        }
    }
    Err(format!(
        "no termina en {MAX_STEPS} pasos; pc = {:#x}",
        machine.hart.pc
    ))
}

fn run_suite(suite: &str, expected: usize) {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/riscv-tests");
    let mut paths: Vec<PathBuf> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(&format!("{suite}-"))
        })
        .collect();
    paths.sort();
    assert_eq!(paths.len(), expected, "faltan o sobran tests de {suite}");
    let failures: Vec<String> = paths
        .iter()
        .filter_map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            run(path).err().map(|error| format!("{name}: {error}"))
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn base_integer() {
    run_suite("rv64ui", 55);
}

#[test]
fn multiply_and_divide() {
    run_suite("rv64um", 13);
}

#[test]
fn atomics() {
    run_suite("rv64ua", 19);
}

#[test]
fn compressed() {
    run_suite("rv64uc", 1);
}

#[test]
fn machine_mode() {
    run_suite("rv64mi", 16);
}

#[test]
fn supervisor_mode() {
    run_suite("rv64si", 7);
}
