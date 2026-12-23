//! Lector de ejecutables ELF de RV64: los segmentos que hay que cargar, el punto de entrada y los
//! símbolos. No se fía de ningún desplazamiento del fichero.

use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ElfError {
    #[error("el fichero no es un ELF")]
    NotElf,
    #[error("el ELF no es un ejecutable RISC-V de 64 bits little-endian")]
    WrongTarget,
    #[error("el ELF está cortado o tiene desplazamientos fuera del fichero")]
    Truncated,
}

const PROGRAM_HEADER_SIZE: u64 = 56;
const SECTION_HEADER_SIZE: u64 = 64;
const SYMBOL_SIZE: usize = 24;
const SEGMENT_LOAD: u32 = 1;
const SECTION_SYMBOL_TABLE: u32 = 2;

/// Un trozo del fichero que va a la memoria física.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment<'a> {
    pub address: u64,
    pub data: &'a [u8],
    /// Lo que ocupa en memoria; lo que pasa de `data` va a cero (`.bss`).
    pub memory_size: u64,
}

#[derive(Clone, Debug)]
pub struct ElfImage<'a> {
    pub entry: u64,
    pub segments: Vec<Segment<'a>>,
    file: &'a [u8],
}

impl<'a> ElfImage<'a> {
    pub fn parse(file: &'a [u8]) -> Result<ElfImage<'a>, ElfError> {
        const CLASS_64_LITTLE_ENDIAN: [u8; 2] = [2, 1];
        const MACHINE_RISCV: u16 = 243;
        if !file.starts_with(b"\x7fELF") {
            return Err(ElfError::NotElf);
        }
        if slice(file, 4, 2)? != CLASS_64_LITTLE_ENDIAN || read_u16(file, 18)? != MACHINE_RISCV {
            return Err(ElfError::WrongTarget);
        }

        let table = read_u64(file, 32)?;
        let mut segments = Vec::new();
        for index in 0..u64::from(read_u16(file, 56)?) {
            let header = entry_offset(table, index, PROGRAM_HEADER_SIZE)?;
            if read_u32(file, header)? != SEGMENT_LOAD {
                continue;
            }
            let data = slice(
                file,
                read_u64(file, header + 8)?,
                read_u64(file, header + 32)?,
            )?;
            let memory_size = read_u64(file, header + 40)?;
            if memory_size < data.len() as u64 {
                return Err(ElfError::Truncated);
            }
            segments.push(Segment {
                address: read_u64(file, header + 24)?,
                data,
                memory_size,
            });
        }
        Ok(ElfImage {
            entry: read_u64(file, 24)?,
            segments,
            file,
        })
    }

    /// Dirección de un símbolo, si el ejecutable conserva su tabla.
    pub fn symbol(&self, name: &str) -> Result<Option<u64>, ElfError> {
        let file = self.file;
        let table = read_u64(file, 40)?;
        let count = u64::from(read_u16(file, 60)?);
        for index in 0..count {
            let header = entry_offset(table, index, SECTION_HEADER_SIZE)?;
            if read_u32(file, header + 4)? != SECTION_SYMBOL_TABLE {
                continue;
            }
            let symbols = section_data(file, header)?;
            let names_index = u64::from(read_u32(file, header + 40)?);
            let names = section_data(file, entry_offset(table, names_index, SECTION_HEADER_SIZE)?)?;
            for symbol in symbols.as_chunks::<SYMBOL_SIZE>().0 {
                let start = read_u32(symbol, 0)? as usize;
                let found = names
                    .get(start..)
                    .and_then(|rest| rest.split(|byte| *byte == 0).next());
                if found == Some(name.as_bytes()) {
                    return read_u64(symbol, 8).map(Some);
                }
            }
        }
        Ok(None)
    }
}

fn entry_offset(table: u64, index: u64, size: u64) -> Result<u64, ElfError> {
    // El margen de una entrada evita que sumar un campo se desborde después.
    index
        .checked_mul(size)
        .and_then(|offset| table.checked_add(offset))
        .filter(|offset| offset.checked_add(size).is_some())
        .ok_or(ElfError::Truncated)
}

fn section_data(file: &[u8], header: u64) -> Result<&[u8], ElfError> {
    slice(
        file,
        read_u64(file, header + 24)?,
        read_u64(file, header + 32)?,
    )
}

fn slice(file: &[u8], offset: u64, length: u64) -> Result<&[u8], ElfError> {
    let start = usize::try_from(offset).map_err(|_| ElfError::Truncated)?;
    let length = usize::try_from(length).map_err(|_| ElfError::Truncated)?;
    let end = start.checked_add(length).ok_or(ElfError::Truncated)?;
    file.get(start..end).ok_or(ElfError::Truncated)
}

fn read<const N: usize>(file: &[u8], offset: u64) -> Result<[u8; N], ElfError> {
    slice(file, offset, N as u64)?
        .try_into()
        .map_err(|_| ElfError::Truncated)
}

fn read_u16(file: &[u8], offset: u64) -> Result<u16, ElfError> {
    read(file, offset).map(u16::from_le_bytes)
}

fn read_u32(file: &[u8], offset: u64) -> Result<u32, ElfError> {
    read(file, offset).map(u32::from_le_bytes)
}

fn read_u64(file: &[u8], offset: u64) -> Result<u64, ElfError> {
    read(file, offset).map(u64::from_le_bytes)
}
