//! `rv64`: ejecuta un ELF de RV64 en la máquina, con el puerto serie en la terminal.

use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;
use std::{env, fs, thread};

use rv64_core::{ElfImage, Event, Machine, PowerOff, Stop};

const USAGE: &str = "Usage: rv64 [options] <program.elf>

Options:
  --ram <MiB>        RAM size (default: 128)
  --max-steps <n>    Stop after n steps
  --traps            Print every trap to stderr
  --stats            Print steps and speed to stderr at the end
  -h, --help         Show this help";

const CHUNK: u64 = 100_000;

struct Options {
    program: String,
    ram_mib: usize,
    max_steps: u64,
    traps: bool,
    stats: bool,
}

/// `None` si lo que se ha pedido es la ayuda.
fn parse_options(mut arguments: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut program = None;
    let mut options = Options {
        program: String::new(),
        ram_mib: 128,
        max_steps: u64::MAX,
        traps: false,
        stats: false,
    };
    while let Some(argument) = arguments.next() {
        let mut number = || -> Result<u64, String> {
            let value = arguments
                .next()
                .ok_or(format!("{argument} needs a value"))?;
            value
                .parse()
                .map_err(|_| format!("{argument}: '{value}' is not a number"))
        };
        match argument.as_str() {
            "-h" | "--help" => return Ok(None),
            "--ram" => {
                options.ram_mib = usize::try_from(number()?)
                    .ok()
                    .filter(|mib| (1..=4096).contains(mib))
                    .ok_or("--ram must be between 1 and 4096 MiB")?;
            }
            "--max-steps" => options.max_steps = number()?,
            "--traps" => options.traps = true,
            "--stats" => options.stats = true,
            _ if argument.starts_with('-') => return Err(format!("unknown option {argument}")),
            _ if program.is_none() => program = Some(argument),
            _ => return Err("only one program can be run".into()),
        }
    }
    options.program = program.ok_or("no program given")?;
    Ok(Some(options))
}

/// Lee la entrada en otro hilo, para que un programa que no la usa no se quede bloqueado.
fn read_stdin() -> Receiver<Vec<u8>> {
    let (sender, receiver) = channel();
    thread::spawn(move || {
        let mut buffer = [0; 1024];
        // Un error de lectura se trata como el final de la entrada: no hay más que mandar.
        while let Ok(length @ 1..) = io::stdin().read(&mut buffer) {
            if sender.send(buffer[..length].to_vec()).is_err() {
                break;
            }
        }
    });
    receiver
}

fn run_chunk(machine: &mut Machine, budget: u64, show_traps: bool) -> Stop {
    if !show_traps {
        return machine.run(budget);
    }
    for _ in 0..budget {
        let event = machine.step();
        if let Event::Trapped { pc, trap } = event {
            eprintln!(
                "[{}] {trap:x?} at {pc:#x} -> {:?}",
                machine.steps(),
                machine.hart.privilege
            );
        }
        if let Some(power_off) = machine.power_off() {
            return Stop::PoweredOff(power_off);
        }
        if event == Event::Waiting {
            return Stop::Waiting;
        }
    }
    Stop::Budget
}

fn run(options: &Options) -> Result<ExitCode, String> {
    let file =
        fs::read(&options.program).map_err(|error| format!("{}: {error}", options.program))?;
    let image = ElfImage::parse(&file).map_err(|error| format!("{}: {error}", options.program))?;
    let mut machine = Machine::new(options.ram_mib << 20);
    machine.load(&image).map_err(|error| error.to_string())?;

    let input = read_stdin();
    let mut stdout = io::stdout();
    let started = Instant::now();
    let code = loop {
        while let Ok(bytes) = input.try_recv() {
            machine.bus.uart.push_input(&bytes);
        }
        let budget = CHUNK.min(options.max_steps - machine.steps());
        let stop = run_chunk(&mut machine, budget, options.traps);
        let output = machine.bus.uart.take_output();
        if !output.is_empty() {
            stdout
                .write_all(&output)
                .and_then(|()| stdout.flush())
                .map_err(|error| error.to_string())?;
        }
        match stop {
            Stop::PoweredOff(PowerOff::Success | PowerOff::Reset) => break ExitCode::SUCCESS,
            Stop::PoweredOff(PowerOff::Failure(code)) => {
                eprintln!("rv64: the program failed with code {code}");
                break ExitCode::FAILURE;
            }
            Stop::Waiting if !machine.skip_to_timer() => {
                return Err("the machine is asleep and nothing can wake it".into());
            }
            Stop::Budget if machine.steps() >= options.max_steps => {
                return Err(format!(
                    "stopped after {} steps at pc {:#x}",
                    machine.steps(),
                    machine.hart.pc
                ));
            }
            Stop::Waiting | Stop::Budget => {}
        }
    };
    if options.stats {
        let seconds = started.elapsed().as_secs_f64();
        let speed = machine.steps() as f64 / seconds / 1e6;
        eprintln!(
            "{} steps in {seconds:.2} s ({speed:.0} million per second)",
            machine.steps()
        );
    }
    Ok(code)
}

fn main() -> ExitCode {
    let result = match parse_options(env::args().skip(1)) {
        Ok(Some(options)) => run(&options),
        Ok(None) => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => Err(format!("{error}\n\n{USAGE}")),
    };
    result.unwrap_or_else(|error| {
        let mark = if io::stderr().is_terminal() {
            "\x1b[31mrv64:\x1b[0m"
        } else {
            "rv64:"
        };
        eprintln!("{mark} {error}");
        ExitCode::from(2)
    })
}
