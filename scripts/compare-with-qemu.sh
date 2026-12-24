#!/usr/bin/env bash
#
# Ejecuta los programas de prueba en esta máquina y en QEMU, y comprueba que escriben lo mismo,
# terminan con el mismo resultado y dejan el disco igual. Y que las dos se entienden por la red. Si difieren, uno de los dos se equivoca.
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
  # El de la red necesita a otro con quien hablar: va aparte.
  [[ "${name}" == network ]] && continue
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

# Una máquina de cada, unidas por un cable: cada trama viaja en un datagrama UDP.
program="${ROOT}/crates/rv64-core/tests/programs/network.elf"
timeout 10 "${ROOT}/target/release/rv64" --network 127.0.0.1:47101,127.0.0.1:47102 "${program}" \
  </dev/null >"${WORK}/our-side" 2>&1 &
ours_pid=$!
timeout 10 qemu-system-riscv64 -machine virt -bios none -display none -monitor none -serial stdio \
  -global virtio-mmio.force-legacy=false \
  -netdev dgram,id=cable,local.type=inet,local.host=127.0.0.1,local.port=47102,remote.type=inet,remote.host=127.0.0.1,remote.port=47101 \
  -device virtio-net-device,netdev=cable,bus=virtio-mmio-bus.1 -kernel "${program}" \
  </dev/null >"${WORK}/their-side" 2>&1 &
theirs_pid=$!
if wait "${ours_pid}" && wait "${theirs_pid}" &&
  [[ "$(<"${WORK}/our-side")" == "hola por el cable" ]] && cmp "${WORK}/our-side" "${WORK}/their-side"; then
  echo "✓ network: se oyen la una a la otra"
else
  echo "✗ network: aquí «$(<"${WORK}/our-side")», en QEMU «$(<"${WORK}/their-side")»"
  failed=1
fi
exit "${failed}"
