# rv64-machine

An RV64 computer in Rust, complete enough to boot an operating system: privilege modes, virtual memory, traps, timers, a serial port, a disk and a network card, with no dependencies beyond an error-derive macro.

It is the hardware of **Vitrine**, a computer built from scratch to be looked into.

## What it is

rv64-machine runs RISC-V ELF programs built for bare metal. It emulates one RV64IMAC hart and the devices around it, at the same addresses as QEMU's `virt` board, so a kernel written for one can be tried on the other.

```console
$ rv64 crates/rv64-core/tests/programs/hello.elf
hello from rv64-machine
```

It is a library first. The machine is a plain value: it can be stepped one instruction at a time, inspected, cloned and resumed.

## What makes it interesting

- **The privileged half of RISC-V, not just the instructions.** Machine, supervisor and user modes, trap delegation, direct and vectored handlers, interrupt priorities, and the rules on who may touch each control register.
- **Sv39 virtual memory.** Three-level page tables with 4 KiB, 2 MiB and 1 GiB pages, user and supervisor isolation, `SUM`, `MXR` and `MPRV`, and accessed and dirty bits updated by the machine. An access that crosses two pages checks both before writing anything.
- **Deterministic by design.** Time comes from executed steps, never from the host's clock, and there are no threads. A copy of the machine follows exactly the same path as the original, which is what makes stepping back possible.
- **It goes backwards.** `Timeline` takes the machine to any recent step, exactly: it saves the pages of memory and disk that change every million steps, notes what came from outside, and replays the rest. Running forwards costs the same with it.
- **A disk that can lose what it was told.** Writes stay in the disk's cache until they are flushed, as in a real one. `Disk::after_power_cut` gives what would be left if the power went now, so a file system can be put to the test.
- **Two machines can be wired together.** The network card hands over the frames it sends and takes the ones that arrive, and what carries them is up to you: another machine in the same process, a UDP socket, or QEMU at the other end. What arrives is replayed when going back; what was sent is not sent again.
- **Two decoders that must agree.** Every possible 16-bit encoding is compared with the decoder of [rvscope](https://github.com/juanmmm21/rvscope), written separately from an instruction table.
- **It never trusts its input.** The ELF loader checks every offset; truncated and corrupted files are errors, never panics. Unsafe code is forbidden across the workspace.

## How it is tested

- **The official [riscv-tests](https://github.com/riscv-software-src/riscv-tests)**: 111 programs covering the base integer set, multiply and divide, atomics, compressed instructions, and machine and supervisor modes. One upstream test, `rv64mi-pmpaddr`, is left out because it assumes physical memory protection, which is optional and not implemented.
- **Programs of its own** for what those do not check: which mode a trap came from and what is restored on return, a user program denied access to kernel memory, sleeping until a timer or a key press, the supervisor timer, and delegated software interrupts.

Those programs also run on QEMU: `scripts/compare-with-qemu.sh` checks that both machines print the same, end the same way and leave the same bytes on the disk. It also wires one to the other and checks that they hear each other.

The test programs are committed as ELF files, so running the tests needs no RISC-V toolchain.

## The machine

- **Hart:** RV64IMAC with Zicsr, Zifencei and Sstc (a timer of its own for supervisor mode); M, S and U modes.
- **RAM:** from `0x8000_0000`, 128 MiB by default.
- **UART:** 16550-compatible serial port at `0x1000_0000`, polled or interrupt-driven.
- **PLIC:** external interrupts for machine and supervisor mode at `0x0c00_0000`.
- **Disk:** a virtio block device over MMIO at `0x1000_1000`, with a write cache that is lost in a power cut unless it is flushed.
- **Network:** a virtio network card over MMIO at `0x1000_2000`.
- **CLINT:** timer, comparator and software interrupt at `0x0200_0000`.
- **Finisher:** power-off device at `0x0010_0000`, with an exit code.

There is no floating point and no physical memory protection; the PMP registers read as zero.

## Usage

```bash
cargo build --release
./target/release/rv64 --stats crates/rv64-core/tests/programs/primes.elf
```

Standard input and output are the serial port, `--disk <file>` plugs in a disk image, and `--network <local>,<remote>` a network cable made of UDP datagrams, compatible with QEMU's `dgram`. `--traps` prints every trap with its cause, address and the mode that handles it:

```console
$ rv64 --traps crates/rv64-core/tests/programs/traps.elf
[64] Exception(Breakpoint(800000fc)) at 0x800000fc -> Supervisor
[101] Exception(EnvironmentCall(User)) at 0x1002 -> Supervisor
[125] Exception(LoadPageFault(80000000)) at 0x100e -> Supervisor
[143] Exception(EnvironmentCall(Supervisor)) at 0x800002d8 -> Machine
```

As a library:

```rust
use rv64_core::{ElfImage, Machine, PowerOff, Stop};

let file = std::fs::read("kernel.elf")?;
let mut machine = Machine::new(128 << 20);
machine.load(&ElfImage::parse(&file)?)?;

if machine.run(1_000_000) == Stop::PoweredOff(PowerOff::Success) {
    print!("{}", String::from_utf8_lossy(&machine.bus.take_output()));
}
```

## Architecture

```text
rv64-machine/
├── crates/
│   ├── rv64-core/        the machine
│   │   ├── src/
│   │   │   ├── machine.rs     hart, memory and clock together; step and run
│   │   │   ├── timeline.rs    going back to any recent step
│   │   │   ├── hart.rs        registers, fetch, memory accesses, trap entry and return
│   │   │   ├── execute.rs     instruction semantics
│   │   │   ├── compressed.rs  16-bit instructions expanded to 32
│   │   │   ├── csr.rs         control registers and their access rules
│   │   │   ├── mmu.rs         Sv39 translation
│   │   │   ├── bus.rs         physical memory map
│   │   │   ├── virtio.rs      what virtio devices share: registers and queues
│   │   │   ├── disk.rs        virtio block device and its cache
│   │   │   ├── network.rs     virtio network card
│   │   │   ├── memory.rs      bytes that remember which pages were written
│   │   │   ├── uart.rs, plic.rs, clint.rs
│   │   │   └── elf.rs         executable loader
│   │   └── tests/        riscv-tests, own programs, decoder comparison
│   └── rv64-cli/         the `rv64` command
├── docs/decisions/       architecture decision records (in Spanish)
└── scripts/              rebuild the test programs
```

## Development

Rust 1.88 or newer is enough to build and test:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Rebuilding the test programs uses rustc's own assembler:

```bash
rustup target add riscv64imac-unknown-none-elf
scripts/build-programs.sh
scripts/build-riscv-tests.sh <path to a riscv-tests checkout>   # also needs gcc as preprocessor
```

## License

MIT. The compiled riscv-tests keep their own license, next to them.
