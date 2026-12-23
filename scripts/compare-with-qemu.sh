#!/usr/bin/env bash
#
# Ejecuta los programas de prueba en esta máquina y en QEMU, y comprueba que escriben lo mismo,
# terminan con el mismo resultado y dejan el disco igual. Si difieren, uno de los dos se equivoca.
#
# Requiere qemu-system-riscv64.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cargo build --release --quiet --manifest-path "${ROOT}/Cargo.toml"
failed=0
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT
for disk in ours theirs; do
  printf '%-1024s' '>' > "${WORK}/${disk}"
done

for program in "${ROOT}"/crates/rv64-core/tests/programs/*.elf; do
  name="$(basename "${program}" .elf)"
  ours_status=0
  theirs_status=0
  ours="$(printf 'hola.' | timeout 10 "${ROOT}/target/release/rv64" --disk "${WORK}/ours" "${program}" 2>/dev/null)" || ours_status=$?
  theirs="$(printf 'hola.' | timeout 10 qemu-system-riscv64 -machine virt -bios none -display none \
    -monitor none -serial stdio -global virtio-mmio.force-legacy=false \
    -drive "file=${WORK}/theirs,if=none,format=raw,id=disk" \
    -device virtio-blk-device,drive=disk,bus=virtio-mmio-bus.0 -kernel "${program}" 2>/dev/null)" || theirs_status=$?
  if [[ "${ours}" == "${theirs}" && ${ours_status} -eq 0 && ${theirs_status} -eq 0 ]]; then
    echo "✓ ${name}"
  else
    echo "✗ ${name}: aquí salida ${ours_status} «${ours}», en QEMU ${theirs_status} «${theirs}»"
    failed=1
  fi
done
if cmp "${WORK}/ours" "${WORK}/theirs"; then
  echo "✓ los dos discos quedan iguales"
else
  failed=1
fi
exit "${failed}"
