#!/usr/bin/env bash
#
# Compila los riscv-tests oficiales que aplican a la máquina y los deja como ELF en
# crates/rv64-core/tests/riscv-tests/. Solo hace falta al cambiar de versión: los ELF van en git
# para que ni la CI ni quien clone el repo necesiten un toolchain de RISC-V.
#
# Usa el ensamblador de rustc (global_asm!) y el preprocesador del gcc del sistema.
#
# Uso: scripts/build-riscv-tests.sh <carpeta de riscv-tests, con su submódulo env>

set -euo pipefail

if [[ $# -ne 1 || ! -f "$1/env/p/riscv_test.h" ]]; then
  echo "Uso: $0 <carpeta de riscv-tests, clonada con --recurse-submodules>" >&2
  exit 1
fi

SRC="$(cd "$1" && pwd)"
OUT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/crates/rv64-core/tests/riscv-tests"
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

for suite in rv64ui rv64um rv64ua rv64uc rv64mi rv64si; do
  for source in "${SRC}/isa/${suite}"/*.S; do
    name="${suite}-$(basename "${source}" .S)"
    # Da por hecho que hay protección física de memoria, que es opcional y esta máquina no tiene.
    [[ "${name}" == rv64mi-pmpaddr ]] && continue
    gcc -E -P -x assembler-with-cpp -D__riscv -D__riscv_xlen=64 -D__riscv_compressed \
      -I"${SRC}/env/p" -I"${SRC}/env" -I"${SRC}/isa/macros/scalar" "${source}" > "${WORK}/${name}.s"
    cat > "${WORK}/${name}.rs" <<RUST
#![no_std]
#![no_main]
core::arch::global_asm!(".option norvc", ".option norelax", include_str!("${WORK}/${name}.s"), options(raw));
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
RUST
    rustc --edition 2024 --crate-name riscv_test --target riscv64imac-unknown-none-elf \
      -C panic=abort -C strip=debuginfo -C relocation-model=static \
      -C link-arg="-T${SRC}/env/p/link.ld" -C link-arg=--no-relax -C link-arg=--build-id=none \
      -o "${OUT}/${name}" "${WORK}/${name}.rs"
  done
done

chmod 644 "${OUT}"/rv64*
cp "${SRC}/LICENSE" "${OUT}/LICENSE"
git -C "${SRC}" rev-parse HEAD > "${OUT}/REVISION"
echo "$(find "${OUT}" -name 'rv64*' | wc -l) tests en ${OUT}"
