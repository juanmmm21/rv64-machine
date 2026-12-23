//! Extensión C: cada instrucción de 16 bits se convierte en la de 32 que abrevia, y el resto de
//! la máquina solo conoce esa.
//!
//! Los HINT se expanden con normalidad: escriben en `x0`, así que no hacen nada, que es lo que
//! pide la especificación. Las reservadas y las de coma flotante devuelven `None`.

const LOAD: u32 = 0x03;
const OP_IMM: u32 = 0x13;
const OP_IMM_32: u32 = 0x1b;
const STORE: u32 = 0x23;
const OP: u32 = 0x33;
const LUI: u32 = 0x37;
const OP_32: u32 = 0x3b;
const BRANCH: u32 = 0x63;
const JALR: u32 = 0x67;
const JAL: u32 = 0x6f;
const EBREAK: u32 = 0x0010_0073;

const RA: u32 = 1;
const SP: u32 = 2;

/// Expande una instrucción comprimida de RV64.
pub fn expand(half: u16) -> Option<u32> {
    let word = u32::from(half);
    // Campos de registro completos y los de tres bits, que nombran de x8 a x15.
    let rd = field(word, 7, 5);
    let rs2 = field(word, 2, 5);
    let rd_prime = 8 + field(word, 2, 3);
    let rs1_prime = 8 + field(word, 7, 3);

    match (word & 3, field(word, 13, 3)) {
        (0, 0) => {
            let imm = place(word, 11, 2, 4)
                | place(word, 7, 4, 6)
                | place(word, 6, 1, 2)
                | place(word, 5, 1, 3);
            (imm != 0).then(|| i_type(OP_IMM, 0, rd_prime, SP, imm))
        }
        (0, 2) => Some(i_type(LOAD, 2, rd_prime, rs1_prime, word_offset(word))),
        (0, 3) => Some(i_type(LOAD, 3, rd_prime, rs1_prime, double_offset(word))),
        (0, 6) => Some(s_type(2, rs1_prime, rd_prime, word_offset(word))),
        (0, 7) => Some(s_type(3, rs1_prime, rd_prime, double_offset(word))),

        (1, 0) => Some(i_type(OP_IMM, 0, rd, rd, imm6(word))),
        (1, 1) => (rd != 0).then(|| i_type(OP_IMM_32, 0, rd, rd, imm6(word))),
        (1, 2) => Some(i_type(OP_IMM, 0, rd, 0, imm6(word))),
        (1, 3) if rd == SP => {
            let imm = place(word, 12, 1, 9)
                | place(word, 6, 1, 4)
                | place(word, 5, 1, 6)
                | place(word, 3, 2, 7)
                | place(word, 2, 1, 5);
            (imm != 0).then(|| i_type(OP_IMM, 0, SP, SP, sign_extend(imm, 10)))
        }
        (1, 3) => (imm6(word) != 0).then(|| (imm6(word) << 12) | (rd << 7) | LUI),
        (1, 4) => arithmetic(word, rs1_prime, rd_prime),
        (1, 5) => {
            let imm = place(word, 12, 1, 11)
                | place(word, 11, 1, 4)
                | place(word, 9, 2, 8)
                | place(word, 8, 1, 10)
                | place(word, 7, 1, 6)
                | place(word, 6, 1, 7)
                | place(word, 3, 3, 1)
                | place(word, 2, 1, 5);
            Some(j_type(0, sign_extend(imm, 12)))
        }
        (1, 6) => Some(b_type(0, rs1_prime, branch_offset(word))),
        (1, 7) => Some(b_type(1, rs1_prime, branch_offset(word))),

        (2, 0) => Some(i_type(OP_IMM, 1, rd, rd, shamt(word))),
        (2, 2) => {
            let imm = place(word, 12, 1, 5) | place(word, 4, 3, 2) | place(word, 2, 2, 6);
            (rd != 0).then(|| i_type(LOAD, 2, rd, SP, imm))
        }
        (2, 3) => {
            let imm = place(word, 12, 1, 5) | place(word, 5, 2, 3) | place(word, 2, 3, 6);
            (rd != 0).then(|| i_type(LOAD, 3, rd, SP, imm))
        }
        (2, 4) => match (field(word, 12, 1), rd, rs2) {
            (0, 0, 0) => None,
            (0, _, 0) => Some(i_type(JALR, 0, 0, rd, 0)),
            (0, _, _) => Some(r_type(OP, 0, 0, rd, 0, rs2)),
            (_, 0, 0) => Some(EBREAK),
            (_, _, 0) => Some(i_type(JALR, 0, RA, rd, 0)),
            (_, _, _) => Some(r_type(OP, 0, 0, rd, rd, rs2)),
        },
        (2, 6) => Some(s_type(
            2,
            SP,
            rs2,
            place(word, 9, 4, 2) | place(word, 7, 2, 6),
        )),
        (2, 7) => Some(s_type(
            3,
            SP,
            rs2,
            place(word, 10, 3, 3) | place(word, 7, 3, 6),
        )),
        _ => None,
    }
}

fn arithmetic(word: u32, rd: u32, rs2: u32) -> Option<u32> {
    const SRAI: u32 = 0x400;
    match field(word, 10, 2) {
        0 => Some(i_type(OP_IMM, 5, rd, rd, shamt(word))),
        1 => Some(i_type(OP_IMM, 5, rd, rd, shamt(word) | SRAI)),
        2 => Some(i_type(OP_IMM, 7, rd, rd, imm6(word))),
        _ => match (field(word, 12, 1), field(word, 5, 2)) {
            (0, 0) => Some(r_type(OP, 0, 0x20, rd, rd, rs2)),
            (0, 1) => Some(r_type(OP, 4, 0, rd, rd, rs2)),
            (0, 2) => Some(r_type(OP, 6, 0, rd, rd, rs2)),
            (0, _) => Some(r_type(OP, 7, 0, rd, rd, rs2)),
            (_, 0) => Some(r_type(OP_32, 0, 0x20, rd, rd, rs2)),
            (_, 1) => Some(r_type(OP_32, 0, 0, rd, rd, rs2)),
            _ => None,
        },
    }
}

fn field(word: u32, low: u32, width: u32) -> u32 {
    (word >> low) & ((1 << width) - 1)
}

/// Lleva un trozo del inmediato desde su sitio en la instrucción hasta el bit que representa.
fn place(word: u32, low: u32, width: u32, target: u32) -> u32 {
    field(word, low, width) << target
}

fn sign_extend(value: u32, bits: u32) -> u32 {
    let shift = 32 - bits;
    (((value << shift) as i32) >> shift) as u32
}

fn shamt(word: u32) -> u32 {
    place(word, 12, 1, 5) | field(word, 2, 5)
}

fn imm6(word: u32) -> u32 {
    sign_extend(shamt(word), 6)
}

fn word_offset(word: u32) -> u32 {
    place(word, 10, 3, 3) | place(word, 6, 1, 2) | place(word, 5, 1, 6)
}

fn double_offset(word: u32) -> u32 {
    place(word, 10, 3, 3) | place(word, 5, 2, 6)
}

fn branch_offset(word: u32) -> u32 {
    let imm = place(word, 12, 1, 8)
        | place(word, 10, 2, 3)
        | place(word, 5, 2, 6)
        | place(word, 3, 2, 1)
        | place(word, 2, 1, 5);
    sign_extend(imm, 9)
}

fn i_type(opcode: u32, funct3: u32, rd: u32, rs1: u32, imm: u32) -> u32 {
    (imm << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

fn r_type(opcode: u32, funct3: u32, funct7: u32, rd: u32, rs1: u32, rs2: u32) -> u32 {
    (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

fn s_type(funct3: u32, rs1: u32, rs2: u32, imm: u32) -> u32 {
    (field(imm, 5, 7) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (field(imm, 0, 5) << 7)
        | STORE
}

fn b_type(funct3: u32, rs1: u32, imm: u32) -> u32 {
    (field(imm, 12, 1) << 31)
        | (field(imm, 5, 6) << 25)
        | (rs1 << 15)
        | (funct3 << 12)
        | (field(imm, 1, 4) << 8)
        | (field(imm, 11, 1) << 7)
        | BRANCH
}

fn j_type(rd: u32, imm: u32) -> u32 {
    (field(imm, 20, 1) << 31)
        | (field(imm, 1, 10) << 21)
        | (field(imm, 11, 1) << 20)
        | (field(imm, 12, 8) << 12)
        | (rd << 7)
        | JAL
}
