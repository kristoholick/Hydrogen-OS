//! Reaches PCI configuration space and keeps the list of devices. The walk itself is in
//! `hydrogen_pci`.
//!
//! Normally through PCI Express (memory-mapped, one MiB per bus, mapped when first used); if the
//! firmware does not say where that is, through the old port mechanism of the CPU.

use super::acpi::Facts;
use crate::arch::x86_64::pci_ports;
use crate::kprintln;
use crate::mm::vmm;
use crate::sync::IrqMutex;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use hydrogen_acpi::Ecam;
use hydrogen_pci::{self as pci, Address, Config, Device};

const BUS_SIZE: u64 = 1 << 20;

enum Space {
    /// With the virtual address of each bus, 0 = not mapped yet.
    Express(Ecam, [AtomicU64; 256]),
    Ports,
}

impl Space {
    fn bus(&self, bus: u8) -> Option<u64> {
        let Space::Express(e, mapped) = self else { return None };
        if !(e.first_bus..=e.last_bus).contains(&bus) {
            return None;
        }
        let slot = &mapped[bus as usize];
        match slot.load(Ordering::Relaxed) {
            0 => {
                let v = vmm::map_mmio(e.base + bus as u64 * BUS_SIZE, BUS_SIZE)?;
                slot.store(v, Ordering::Relaxed);
                Some(v)
            }
            v => Some(v),
        }
    }
}

impl Config for Space {
    fn read(&self, at: Address, offset: u16) -> u32 {
        debug_assert!(at.device < 32 && at.function < 8 && offset < 4096 && offset % 4 == 0);
        match self {
            Space::Express(..) => {
                let Some(bus) = self.bus(at.bus) else { return u32::MAX };
                let register = bus + ((at.device as u64) << 15 | (at.function as u64) << 12 | offset as u64);
                // SAFETY: inside the configuration space of `at.bus`, which is mapped uncached.
                // Reading configuration registers has no side effects that matter here; devices
                // that do not exist read as all ones.
                unsafe { (register as *const u32).read_volatile() }
            }
            Space::Ports if offset < 256 => pci_ports::read(at.bus, at.device, at.function, offset as u8),
            Space::Ports => u32::MAX,
        }
    }

    fn write(&self, at: Address, offset: u16, value: u32) {
        match self {
            Space::Express(..) => {
                let Some(bus) = self.bus(at.bus) else { return };
                let register = bus + ((at.device as u64) << 15 | (at.function as u64) << 12 | offset as u64);
                // SAFETY: as in `read`; the caller owns the device it configures.
                unsafe { (register as *mut u32).write_volatile(value) }
            }
            Space::Ports if offset < 256 => pci_ports::write(at.bus, at.device, at.function, offset as u8, value),
            Space::Ports => {}
        }
    }
}

static DEVICES: IrqMutex<Vec<Device>> = IrqMutex::new(Vec::new());
static SPACE: spin::Once<Space> = spin::Once::new();

fn space() -> &'static Space {
    SPACE.get().expect("PCI not initialised")
}

pub fn read(at: Address, offset: u16) -> u32 {
    space().read(at, offset)
}

pub fn write(at: Address, offset: u16, value: u32) {
    space().write(at, offset, value)
}

/// Let the device answer memory accesses and read/write memory itself (bus mastering).
pub fn enable_memory_and_dma(at: Address) {
    let command = read(at, 4) & 0xffff;
    write(at, 4, command | 0b110);
}

/// Physical address and size of a memory BAR (`index` 0-5), sized by writing all ones to it
/// (with the device's memory access switched off meanwhile). `None` for I/O or empty BARs.
pub fn memory_bar(at: Address, index: u16) -> Option<(u64, u64)> {
    let offset = 0x10 + 4 * index;
    let low = read(at, offset);
    if low & 1 != 0 {
        return None; // I/O ports
    }
    let wide = (low >> 1) & 3 == 2;
    let command = read(at, 4) & 0xffff;
    write(at, 4, command & !0b10);
    write(at, offset, u32::MAX);
    let mut mask = (read(at, offset) & !0xf) as u64;
    write(at, offset, low);
    let mut base = (low & !0xf) as u64;
    if wide {
        let high = read(at, offset + 4);
        write(at, offset + 4, u32::MAX);
        mask |= (read(at, offset + 4) as u64) << 32;
        write(at, offset + 4, high);
        base |= (high as u64) << 32;
    } else {
        mask |= 0xffff_ffff_0000_0000;
    }
    write(at, 4, command);
    let size = (!mask).wrapping_add(1);
    (base != 0 && mask != 0 && size >= 16).then_some((base, size))
}

/// Let the device interrupt the CPU with `vector`, by message. Returns what kind it uses, `None`
/// if it can't. The device must be idle: finding its table briefly switches its registers off.
pub fn message_interrupts(at: Address, vector: u8) -> Option<&'static str> {
    let how = pci::messages(space(), at)?;
    let address = crate::arch::x86_64::apic::message_address()?;
    let table = match how {
        pci::Messages::Table { bar, offset, .. } => {
            let (base, size) = memory_bar(at, bar)?;
            if offset as u64 + 16 > size {
                return None;
            }
            vmm::map_mmio(base + offset as u64, 16)?
        }
        pci::Messages::Inline { .. } => 0,
    };
    pci::enable_messages(space(), at, how, address, vector as u32, |entry| {
        for (i, word) in entry.into_iter().enumerate() {
            // SAFETY: only called for a table; its first entry (16 bytes) was just mapped
            // uncached, lies inside the device's register window and belongs to our driver.
            unsafe { ((table + 4 * i as u64) as *mut u32).write_volatile(word) };
        }
    });
    Some(match how {
        pci::Messages::Table { .. } => "MSI-X",
        pci::Messages::Inline { .. } => "MSI",
    })
}

/// Find all devices and log them.
pub fn init(facts: &Facts) {
    let space = match facts.ecam.iter().find(|e| e.segment == 0) {
        Some(e) => Space::Express(*e, [const { AtomicU64::new(0) }; 256]),
        None => Space::Ports,
    };
    let (first, last) = match &space {
        Space::Express(e, _) => {
            kprintln!("[hydrogen] pci: express configuration space at phys {:#x}, buses {}-{}", e.base, e.first_bus, e.last_bus);
            (e.first_bus, e.last_bus)
        }
        Space::Ports => {
            kprintln!("[hydrogen] pci: no express configuration space, using ports");
            (0, 255)
        }
    };
    let mut list = Vec::new();
    pci::scan(&space, first, last, |d| list.push(d));
    list.sort_by_key(|d| d.at);
    for d in &list {
        let msix = pci::capabilities(&space, d.at).any(|(id, _)| id == pci::MSI_X);
        kprintln!("[hydrogen] pci {} {:04x}:{:04x} {}{}", d.at, d.vendor, d.id, d.kind(), if msix { ", MSI-X" } else { "" });
    }
    kprintln!("[hydrogen] pci: {} devices", list.len());
    *DEVICES.lock() = list;
    SPACE.call_once(|| space);
}

pub fn devices() -> Vec<Device> {
    DEVICES.lock().clone()
}

/// Which driver owns which device. A device has one owner at most, so two drivers can never
/// program the same hardware.
static OWNERS: IrqMutex<Vec<(Address, &'static str)>> = IrqMutex::new(Vec::new());

/// Give device `d` to `driver` and start it with `start`. Refused, without calling `start`, if the
/// device is unknown or already owned; if `start` fails, the device is free again.
pub fn take<T>(d: &Device, driver: &'static str, start: impl FnOnce(&Device) -> Result<T, &'static str>) -> Result<T, &'static str> {
    claim(d.at, driver)?;
    let result = start(d);
    if result.is_err() {
        OWNERS.lock().retain(|(at, _)| *at != d.at);
    }
    result
}

pub fn claim(at: Address, driver: &'static str) -> Result<(), &'static str> {
    if !DEVICES.lock().iter().any(|d| d.at == at) {
        return Err("no such device");
    }
    let mut owners = OWNERS.lock();
    if owners.iter().any(|(a, _)| *a == at) {
        return Err("device already has a driver");
    }
    owners.push((at, driver));
    Ok(())
}

pub fn owner(at: Address) -> Option<&'static str> {
    OWNERS.lock().iter().find(|(a, _)| *a == at).map(|(_, driver)| *driver)
}
