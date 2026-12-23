#!/usr/bin/env bash
#
# Ensambla los programas de crates/rv64-core/tests/programs/ con el ensamblador de rustc. Los ELF
# van en git, así que solo hace falta al cambiar un .s.
#
# Requiere: rustup target add riscv64imac-unknown-none-elf

set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/crates/rv64-core/tests/programs"
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

cat > "${WORK}/link.ld" <<'LD'
ENTRY(_start)
SECTIONS
{
  . = 0x80000000;
  .text : { *(.text.init) *(.text .text.*) }
  .rodata : { *(.rodata .rodata.*) }
  .data : { *(.data .data.*) }
  .bss : { *(.bss .bss.*) }
}
LD

for source in "${DIR}"/*.s; do
  name="$(basename "${source}" .s)"
  cat > "${WORK}/${name}.rs" <<RUST
#![no_std]
#![no_main]
core::arch::global_asm!(".option norvc", ".option norelax", include_str!("${DIR}/common.inc"), include_str!("${source}"), options(raw));
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
RUST
  rustc --edition 2024 --crate-name program --target riscv64imac-unknown-none-elf \
    -C panic=abort -C strip=debuginfo -C relocation-model=static \
    -C link-arg="-T${WORK}/link.ld" -C link-arg=--no-relax -C link-arg=--build-id=none \
    -o "${DIR}/${name}.elf" "${WORK}/${name}.rs"
  chmod 644 "${DIR}/${name}.elf"
done
