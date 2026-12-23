//! Las 65.536 instrucciones de 16 bits posibles, contra el decodificador de rvscope, que se
//! escribió aparte y desde una tabla.

use rv_isa::{Base, CompressedInstruction};
use rv64_core::compressed::expand;

/// rvscope rechaza los HINT a propósito, por ser una herramienta para aprender; en una máquina
/// real se ejecutan sin efecto, así que su expansión tiene que escribir en `x0` o no cambiar nada.
fn has_no_effect(word: u32) -> bool {
    let rd = word >> 7 & 0x1f;
    let rs1 = word >> 15 & 0x1f;
    let adds_zero = word & 0x707f == 0x13 && word >> 20 == 0 && rd == rs1;
    let shifts_by_zero =
        matches!(word & 0x707f, 0x1013 | 0x5013) && word >> 20 & 0x3f == 0 && rd == rs1;
    rd == 0 || adds_zero || shifts_by_zero
}

#[test]
fn every_encoding_agrees_with_rvscope() {
    let mut agreed = 0;
    for half in (0..=u16::MAX).filter(|half| half & 3 != 3) {
        let ours = expand(half);
        match CompressedInstruction::decode_for(half, Base::Rv64) {
            Ok(instruction) => {
                let theirs = instruction.expand().encode_for(Base::Rv64).unwrap();
                assert_eq!(
                    ours,
                    Some(theirs),
                    "0x{half:04x}: {ours:08x?} frente a {theirs:08x}"
                );
                agreed += 1;
            }
            Err(_) => assert!(ours.is_none_or(has_no_effect), "0x{half:04x}: {ours:08x?}"),
        }
    }
    assert!(agreed > 30_000, "solo {agreed} codificaciones comparadas");
}
