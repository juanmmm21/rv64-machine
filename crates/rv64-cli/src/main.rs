//! `rv64`: ejecuta un ELF de RV64 en la máquina, con el puerto serie en la terminal.

use std::io::{self, IsTerminal, Read, Write};
use std::net::{SocketAddr, UdpSocket};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use rv64_core::{Disk, ElfImage, Event, Machine, Network, PowerOff, Stop, TICKS_PER_SECOND};

const USAGE: &str = "Usage: rv64 [options] <program.elf>

Options:
  --ram <MiB>        RAM size (default: 128)
  --disk <file>      Disk image; what the machine writes is saved to it at the end
  --network <local>,<remote>
                     Network card. Each frame travels in a UDP datagram, from the local
                     address:port to the remote one, as in QEMU's dgram network
  --max-steps <n>    Stop after n steps
  --traps            Print every trap to stderr
  --stats            Print steps and speed to stderr at the end
  -h, --help         Show this help";

const CHUNK: u64 = 100_000;

/// Lo que le llega a la máquina de fuera.
enum External {
    Keys(Vec<u8>),
    Frame(Vec<u8>),
}

#[derive(Clone, Copy)]
struct Cable {
    local: SocketAddr,
    remote: SocketAddr,
}

struct Options {
    program: String,
    disk: Option<String>,
    cable: Option<Cable>,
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
        disk: None,
        cable: None,
        ram_mib: 128,
        max_steps: u64::MAX,
        traps: false,
        stats: false,
    };
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        let mut number = || -> Result<u64, String> {
            let value = value()?;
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
            "--disk" => options.disk = Some(value()?),
            "--network" => options.cable = Some(parse_cable(&value()?)?),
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

fn parse_cable(value: &str) -> Result<Cable, String> {
    let (local, remote) = value
        .split_once(',')
        .ok_or("--network needs two addresses: local,remote")?;
    let address = |text: &str| {
        text.parse()
            .map_err(|_| format!("--network: '{text}' is not an address:port"))
    };
    Ok(Cable {
        local: address(local)?,
        remote: address(remote)?,
    })
}

/// Lee la entrada en otro hilo, para que un programa que no la usa no se quede bloqueado.
fn read_stdin(sender: Sender<External>) {
    thread::spawn(move || {
        let mut buffer = [0; 1024];
        // Un error de lectura se trata como el final de la entrada: no hay más que mandar.
        while let Ok(length @ 1..) = io::stdin().read(&mut buffer) {
            if sender
                .send(External::Keys(buffer[..length].to_vec()))
                .is_err()
            {
                break;
            }
        }
    });
}

/// Enchufa la tarjeta. La dirección sale del puerto, así dos máquinas en el mismo ordenador tienen
/// direcciones distintas.
fn plug_in(
    machine: &mut Machine,
    cable: Cable,
    sender: Sender<External>,
) -> Result<UdpSocket, String> {
    let failed = |error: io::Error| format!("{}: {error}", cable.local);
    let socket = UdpSocket::bind(cable.local).map_err(failed)?;
    let [high, low] = cable.local.port().to_be_bytes();
    machine
        .bus
        .insert_network(Network::new([2, 0, 0, 0, high, low]));
    let incoming = socket.try_clone().map_err(failed)?;
    thread::spawn(move || {
        let mut buffer = [0; 2048];
        loop {
            // Un fallo aquí suele ser que al otro lado aún no hay nadie. Un cable tampoco avisa.
            let Ok((length, from)) = incoming.recv_from(&mut buffer) else {
                continue;
            };
            if from == cable.remote
                && sender
                    .send(External::Frame(buffer[..length].to_vec()))
                    .is_err()
            {
                break;
            }
        }
    });
    Ok(socket)
}

fn receive(machine: &mut Machine, external: &External) {
    match external {
        External::Keys(bytes) => machine.bus.push_input(bytes),
        External::Frame(frame) => machine.bus.receive_frame(frame),
    }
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

/// Espera con la máquina dormida: hasta que haya entrada o toque el reloj, lo que llegue antes. Si
/// ya no puede llegar entrada, no hay por qué esperar de verdad y se adelanta el reloj.
fn sleep(machine: &mut Machine, input: &Receiver<External>) -> Result<(), String> {
    let ticks = machine.ticks_until_timer();
    let received = match ticks {
        _ if !machine.listens_to_devices() => Err(RecvTimeoutError::Disconnected),
        Some(ticks) => {
            let whole = Duration::from_secs(ticks / TICKS_PER_SECOND);
            let rest = ticks % TICKS_PER_SECOND * 1_000_000_000 / TICKS_PER_SECOND;
            input.recv_timeout(whole + Duration::from_nanos(rest))
        }
        None => input.recv().map_err(|_| RecvTimeoutError::Disconnected),
    };
    match received {
        Ok(external) => receive(machine, &external),
        Err(_) if machine.skip_to_timer() => {}
        Err(_) => return Err("the machine is asleep and nothing can wake it".into()),
    }
    Ok(())
}

fn run(options: &Options) -> Result<ExitCode, String> {
    let file =
        fs::read(&options.program).map_err(|error| format!("{}: {error}", options.program))?;
    let image = ElfImage::parse(&file).map_err(|error| format!("{}: {error}", options.program))?;
    let mut machine = Machine::new(options.ram_mib << 20);
    machine.load(&image).map_err(|error| error.to_string())?;
    if let Some(path) = &options.disk {
        let image = fs::read(path).map_err(|error| format!("{path}: {error}"))?;
        machine.bus.insert_disk(Disk::new(image));
    }
    let result = run_to_the_end(&mut machine, options);
    if let (Some(path), Some(disk)) = (&options.disk, machine.bus.disk()) {
        // Se acabe como se acabe, a la máquina se le va la luz aquí.
        fs::write(path, disk.after_power_cut()).map_err(|error| format!("{path}: {error}"))?;
    }
    result
}

fn run_to_the_end(machine: &mut Machine, options: &Options) -> Result<ExitCode, String> {
    let (sender, input) = channel();
    let cable = match options.cable {
        Some(cable) => {
            let socket = plug_in(machine, cable, sender.clone())?;
            Some((socket, cable.remote))
        }
        None => None,
    };
    read_stdin(sender);
    let mut stdout = io::stdout();
    let started = Instant::now();
    let code = loop {
        while let Ok(external) = input.try_recv() {
            receive(machine, &external);
        }
        let budget = CHUNK.min(options.max_steps - machine.steps());
        let stop = run_chunk(machine, budget, options.traps);
        let output = machine.bus.take_output();
        if !output.is_empty() {
            stdout
                .write_all(&output)
                .and_then(|()| stdout.flush())
                .map_err(|error| error.to_string())?;
        }
        if let Some((socket, remote)) = &cable {
            for frame in machine.bus.take_frames() {
                // Lo que no llega se pierde, como en cualquier red: ya lo repetirá quien lo mandó.
                let _ = socket.send_to(&frame, remote);
            }
        }
        match stop {
            Stop::PoweredOff(PowerOff::Success | PowerOff::Reset) => break ExitCode::SUCCESS,
            Stop::PoweredOff(PowerOff::Failure(code)) => {
                eprintln!("rv64: the program failed with code {code}");
                break ExitCode::FAILURE;
            }
            Stop::Waiting => sleep(machine, &input)?,
            Stop::Budget if machine.steps() >= options.max_steps => {
                return Err(format!(
                    "stopped after {} steps at pc {:#x}",
                    machine.steps(),
                    machine.hart.pc
                ));
            }
            Stop::Budget => {}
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
