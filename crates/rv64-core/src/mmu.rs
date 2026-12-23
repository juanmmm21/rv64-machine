//! Traducción de direcciones Sv39: tres niveles de tabla, páginas de 4 KiB, 2 MiB y 1 GiB.
//!
//! Los bits de «accedida» y «modificada» los actualiza la propia máquina, como hace QEMU por
//! defecto, y no hay TLB: cada acceso recorre la tabla, así que `sfence.vma` no tiene nada que
//! vaciar.

use crate::bus::Bus;
use crate::csr::{Csrs, status};
use crate::trap::{Exception, Privilege};

pub const PAGE_SIZE: u64 = 4096;

const LEVELS: u32 = 3;
const VPN_BITS: u32 = 9;
const PAGE_BITS: u32 = 12;
const PTE_SIZE: u64 = 8;

/// Bits de una entrada de la tabla de páginas.
pub mod pte {
    pub const VALID: u64 = 1 << 0;
    pub const READ: u64 = 1 << 1;
    pub const WRITE: u64 = 1 << 2;
    pub const EXECUTE: u64 = 1 << 3;
    pub const USER: u64 = 1 << 4;
    pub const ACCESSED: u64 = 1 << 6;
    pub const DIRTY: u64 = 1 << 7;
    pub const PPN_SHIFT: u32 = 10;
    pub(super) const PPN_MASK: u64 = (1 << 44) - 1;
    /// Bits de extensiones que esta máquina no tiene: si vienen puestos, la entrada no vale.
    pub(super) const RESERVED: u64 = 0x3ff << 54;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Fetch,
    Load,
    Store,
}

impl Access {
    pub fn page_fault(self, address: u64) -> Exception {
        match self {
            Access::Fetch => Exception::InstructionPageFault(address),
            Access::Load => Exception::LoadPageFault(address),
            Access::Store => Exception::StorePageFault(address),
        }
    }

    pub fn access_fault(self, address: u64) -> Exception {
        match self {
            Access::Fetch => Exception::InstructionAccessFault(address),
            Access::Load => Exception::LoadAccessFault(address),
            Access::Store => Exception::StoreAccessFault(address),
        }
    }
}

/// Traduce una dirección virtual con los permisos de `privilege`.
pub fn translate(
    bus: &mut Bus,
    csrs: &Csrs,
    privilege: Privilege,
    address: u64,
    access: Access,
) -> Result<u64, Exception> {
    let root = match csrs.page_table_root() {
        Some(root) if privilege != Privilege::Machine => root,
        _ => return Ok(address),
    };
    let page_fault = Err(access.page_fault(address));

    // Los bits 63 a 39 tienen que repetir el 38; si no, la dirección no es canónica.
    let sign_bits = (address as i64) >> 38;
    if sign_bits != 0 && sign_bits != -1 {
        return page_fault;
    }

    let mut table = root << PAGE_BITS;
    for level in (0..LEVELS).rev() {
        let shift = PAGE_BITS + level * VPN_BITS;
        let index = (address >> shift) & ((1 << VPN_BITS) - 1);
        let entry_address = table + index * PTE_SIZE;
        let entry = bus
            .load(entry_address, PTE_SIZE)
            .map_err(|_| access.access_fault(address))?;

        let writable_not_readable = entry & (pte::READ | pte::WRITE) == pte::WRITE;
        if entry & pte::VALID == 0 || entry & pte::RESERVED != 0 || writable_not_readable {
            return page_fault;
        }
        let page_number = (entry >> pte::PPN_SHIFT) & pte::PPN_MASK;

        if entry & (pte::READ | pte::EXECUTE) == 0 {
            // Apunta a la tabla siguiente; estos bits solo tienen sentido en una página.
            if entry & (pte::USER | pte::ACCESSED | pte::DIRTY) != 0 {
                return page_fault;
            }
            table = page_number << PAGE_BITS;
            continue;
        }

        let offset_mask = (1u64 << shift) - 1;
        let base = page_number << PAGE_BITS;
        if base & offset_mask != 0 || !allowed(entry, csrs, privilege, access) {
            return page_fault;
        }
        let mut updated = entry | pte::ACCESSED;
        if access == Access::Store {
            updated |= pte::DIRTY;
        }
        if updated != entry {
            bus.store(entry_address, PTE_SIZE, updated)
                .map_err(|_| access.access_fault(address))?;
        }
        return Ok(base | (address & offset_mask));
    }
    page_fault
}

/// Una página, normal o grande, tal como está en las tablas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MappedPage {
    pub address: u64,
    pub physical: u64,
    pub size: u64,
    /// Los bits de `pte`.
    pub flags: u64,
}

/// Todo lo que mapea una tabla raíz, por orden y sin efectos: para mirar desde fuera. Lo que no se
/// entiende se salta, porque puede pillar al sistema a medio escribir la tabla.
pub fn mapped_pages(bus: &Bus, root: u64) -> Vec<MappedPage> {
    let mut pages = Vec::new();
    collect_pages(bus, root, 0, LEVELS - 1, &mut pages);
    pages
}

fn collect_pages(bus: &Bus, table: u64, base: u64, level: u32, pages: &mut Vec<MappedPage>) {
    let Some(bytes) = bus.ram(table, PAGE_SIZE as usize) else {
        return;
    };
    let shift = PAGE_BITS + level * VPN_BITS;
    let (entries, _) = bytes.as_chunks::<8>();
    for (index, entry) in (0u64..).zip(entries) {
        let entry = u64::from_le_bytes(*entry);
        if entry & pte::VALID == 0 {
            continue;
        }
        // La mitad alta de las direcciones repite el bit 38 hasta el final.
        let address = (((base | index << shift) << 25) as i64 >> 25) as u64;
        let physical = ((entry >> pte::PPN_SHIFT) & pte::PPN_MASK) << PAGE_BITS;
        if entry & (pte::READ | pte::EXECUTE) != 0 {
            pages.push(MappedPage {
                address,
                physical,
                size: 1 << shift,
                flags: entry & 0xff,
            });
        } else if level > 0 {
            collect_pages(bus, physical, address, level - 1, pages);
        }
    }
}

fn allowed(entry: u64, csrs: &Csrs, privilege: Privilege, access: Access) -> bool {
    let user_page = entry & pte::USER != 0;
    let reachable = match privilege {
        Privilege::User => user_page,
        // El supervisor nunca ejecuta páginas de usuario, y para leerlas necesita SUM.
        _ => !user_page || (access != Access::Fetch && csrs.status(status::SUM)),
    };
    let permitted = match access {
        Access::Fetch => entry & pte::EXECUTE != 0,
        Access::Store => entry & pte::WRITE != 0,
        Access::Load => {
            entry & pte::READ != 0 || (csrs.status(status::MXR) && entry & pte::EXECUTE != 0)
        }
    };
    reachable && permitted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::RAM_BASE;
    use crate::csr::address as csr;

    const ROOT: u64 = RAM_BASE;
    const MIDDLE: u64 = RAM_BASE + PAGE_SIZE;
    const LEAF: u64 = RAM_BASE + 2 * PAGE_SIZE;
    const FRAME: u64 = RAM_BASE + 3 * PAGE_SIZE;
    const VIRTUAL: u64 = 0x40_0000_1000;

    fn entry(address: u64, flags: u64) -> u64 {
        ((address >> PAGE_BITS) << pte::PPN_SHIFT) | flags
    }

    /// Una sola página virtual mapeada, con los permisos que se pidan.
    fn mapped(flags: u64) -> (Bus, Csrs) {
        // El bit 38 a uno obliga a que la dirección lleve unos por delante.
        let virtual_address = VIRTUAL | !((1 << 39) - 1);
        let index = |level: u32| ((virtual_address >> (12 + 9 * level)) & 0x1ff) * 8;
        let mut bus = Bus::new(4 * PAGE_SIZE as usize);
        bus.store(ROOT + index(2), 8, entry(MIDDLE, pte::VALID))
            .unwrap();
        bus.store(MIDDLE + index(1), 8, entry(LEAF, pte::VALID))
            .unwrap();
        bus.store(LEAF + index(0), 8, entry(FRAME, pte::VALID | flags))
            .unwrap();
        let mut csrs = Csrs::default();
        csrs.write(csr::SATP, (8 << 60) | (ROOT >> 12), Privilege::Machine)
            .unwrap();
        (bus, csrs)
    }

    fn canonical(offset: u64) -> u64 {
        (VIRTUAL | !((1 << 39) - 1)) + offset
    }

    #[test]
    fn walks_three_levels_and_marks_the_page() {
        let (mut bus, csrs) = mapped(pte::READ | pte::WRITE);
        let load = translate(
            &mut bus,
            &csrs,
            Privilege::Supervisor,
            canonical(0x123),
            Access::Load,
        );
        assert_eq!(load, Ok(FRAME + 0x123));
        let leaf = LEAF + ((VIRTUAL >> 12) & 0x1ff) * 8;
        assert_eq!(
            bus.load(leaf, 8).unwrap() & (pte::ACCESSED | pte::DIRTY),
            pte::ACCESSED
        );
        translate(
            &mut bus,
            &csrs,
            Privilege::Supervisor,
            canonical(0),
            Access::Store,
        )
        .unwrap();
        assert_ne!(bus.load(leaf, 8).unwrap() & pte::DIRTY, 0);
    }

    #[test]
    fn lists_what_the_table_maps() {
        let (bus, _) = mapped(pte::READ | pte::USER);
        let expected = MappedPage {
            address: canonical(0),
            physical: FRAME,
            size: PAGE_SIZE,
            flags: pte::VALID | pte::READ | pte::USER,
        };
        assert_eq!(mapped_pages(&bus, ROOT), [expected]);
        assert_eq!(mapped_pages(&bus, 0), []);
    }

    #[test]
    fn rejects_addresses_that_are_not_canonical() {
        let (mut bus, csrs) = mapped(pte::READ);
        let result = translate(
            &mut bus,
            &csrs,
            Privilege::Supervisor,
            VIRTUAL,
            Access::Load,
        );
        assert_eq!(result, Err(Exception::LoadPageFault(VIRTUAL)));
    }

    #[test]
    fn user_and_supervisor_pages_stay_apart() {
        let (mut bus, csrs) = mapped(pte::READ | pte::EXECUTE);
        let address = canonical(0);
        let user = translate(&mut bus, &csrs, Privilege::User, address, Access::Load);
        assert_eq!(user, Err(Exception::LoadPageFault(address)));

        let (mut bus, mut csrs) = mapped(pte::READ | pte::EXECUTE | pte::USER);
        assert!(translate(&mut bus, &csrs, Privilege::User, address, Access::Fetch).is_ok());
        assert!(
            translate(
                &mut bus,
                &csrs,
                Privilege::Supervisor,
                address,
                Access::Load
            )
            .is_err()
        );
        csrs.write(csr::SSTATUS, status::SUM, Privilege::Supervisor)
            .unwrap();
        assert!(
            translate(
                &mut bus,
                &csrs,
                Privilege::Supervisor,
                address,
                Access::Load
            )
            .is_ok()
        );
        assert!(
            translate(
                &mut bus,
                &csrs,
                Privilege::Supervisor,
                address,
                Access::Fetch
            )
            .is_err()
        );
    }
}
