//! Bytes con dirección que recuerdan en qué páginas se ha escrito: la RAM y el disco. Con eso las
//! fotos del pasado solo guardan lo que cambia.

use std::ops::Range;

/// En qué trozos se apunta lo escrito.
pub(crate) const PAGE: usize = 4096;

/// No hay nada en esa dirección física, o no admite ese tamaño de acceso.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessFault;

#[derive(Clone, Debug)]
pub(crate) struct Memory {
    base: u64,
    bytes: Vec<u8>,
    /// Un bit por página en la que se ha escrito desde la última vez que se preguntó.
    written: Vec<u64>,
}

impl Memory {
    /// Su contenido inicial cuenta como escrito: no está en ninguna foto.
    pub fn new(base: u64, bytes: Vec<u8>) -> Memory {
        let pages = bytes.len().div_ceil(PAGE);
        let mut memory = Memory {
            base,
            written: vec![0; pages.div_ceil(64)],
            bytes,
        };
        for page in 0..pages {
            if memory.page(page).iter().any(|byte| *byte != 0) {
                memory.mark_written(page);
            }
        }
        memory
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// El rango que ocupa un acceso, si cabe entero.
    #[inline]
    fn range(&self, address: u64, length: usize) -> Option<Range<usize>> {
        let start = usize::try_from(address.checked_sub(self.base)?).ok()?;
        let end = start.checked_add(length)?;
        (end <= self.bytes.len()).then_some(start..end)
    }

    #[inline]
    pub fn get(&self, address: u64, length: usize) -> Option<&[u8]> {
        self.range(address, length).map(|range| &self.bytes[range])
    }

    pub fn write(&mut self, address: u64, bytes: &[u8]) -> Result<(), AccessFault> {
        let range = self.range(address, bytes.len()).ok_or(AccessFault)?;
        for page in range.start / PAGE..range.end.div_ceil(PAGE) {
            self.mark_written(page);
        }
        self.bytes[range].copy_from_slice(bytes);
        Ok(())
    }

    /// Como `write`, para accesos de como mucho 8 bytes. Devuelve si había sitio.
    #[inline]
    pub fn store(&mut self, address: u64, size: usize, value: u64) -> bool {
        let Some(range) = self.range(address, size) else {
            return false;
        };
        self.mark_written(range.start / PAGE);
        self.mark_written((range.end - 1) / PAGE);
        self.bytes[range].copy_from_slice(&value.to_le_bytes()[..size]);
        true
    }

    #[inline]
    fn mark_written(&mut self, page: usize) {
        self.written[page / 64] |= 1 << (page % 64);
    }

    /// Las páginas en las que se ha escrito desde la última llamada.
    pub fn take_written_pages(&mut self) -> Vec<usize> {
        let mut pages = Vec::new();
        for (index, word) in self.written.iter_mut().enumerate() {
            let mut bits = std::mem::take(word);
            while bits != 0 {
                pages.push(index * 64 + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
        pages
    }

    pub fn page(&self, page: usize) -> &[u8] {
        let start = page * PAGE;
        &self.bytes[start..self.bytes.len().min(start + PAGE)]
    }

    /// Cambia una página sin apuntarla como escrita. Sin contenido, se queda a cero.
    pub fn restore_page(&mut self, page: usize, contents: Option<&[u8]>) {
        let start = page * PAGE;
        let end = self.bytes.len().min(start + PAGE);
        match contents {
            Some(contents) => self.bytes[start..end].copy_from_slice(contents),
            None => self.bytes[start..end].fill(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_pages_are_noted_once_even_when_a_store_crosses_two() {
        let mut memory = Memory::new(0x100, vec![0; 3 * PAGE]);
        assert!(memory.store(0x100 + PAGE as u64 - 4, 8, 1));
        assert_eq!(memory.take_written_pages(), [0, 1]);
        assert_eq!(memory.take_written_pages(), []);
        memory.write(0x100 + 2 * PAGE as u64, &[1]).unwrap();
        assert_eq!(memory.take_written_pages(), [2]);
    }

    #[test]
    fn what_it_starts_with_counts_as_written() {
        let mut bytes = vec![0; 2 * PAGE + 10];
        bytes[2 * PAGE + 9] = 1;
        assert_eq!(Memory::new(0, bytes).take_written_pages(), [2]);
    }
}
