//! Una máquina RV64IMAC completa: un hart con modos M, S y U, memoria virtual Sv39 y los
//! dispositivos que un sistema operativo necesita para arrancar, con el mapa de memoria de la
//! placa `virt` de QEMU.
//!
//! La máquina es determinista y se puede clonar: el mismo programa con la misma entrada pasa por
//! los mismos estados, sin reloj del anfitrión ni hilos.

pub mod bus;
pub mod clint;
pub mod compressed;
pub mod csr;
pub mod disk;
pub mod elf;
mod execute;
pub mod hart;
pub mod machine;
mod memory;
pub mod mmu;
pub mod network;
pub mod plic;
pub mod timeline;
pub mod trap;
pub mod uart;
mod virtio;

pub use bus::{Bus, RAM_BASE};
pub use disk::Disk;
pub use elf::{ElfError, ElfImage};
pub use hart::Hart;
pub use machine::{Event, Machine, MachineError, PowerOff, Stop, TICKS_PER_SECOND};
pub use mmu::{MappedPage, mapped_pages};
pub use network::Network;
pub use timeline::Timeline;
pub use trap::{Exception, Interrupt, Privilege, Trap};
