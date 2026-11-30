//! Disk logic that needs no hardware: request bounds, NVMe commands and identify data, the
//! fingerprint used by the tests. The kernel's drivers move the bytes.
//!
//! Nothing here can build a write command: Phase 4.5 disks are read-only by construction.
//! Identify data comes from the device and is checked before use.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

/// Is reading `count` sectors from `lba` inside a disk of `sectors` sectors? (No overflow.)
pub fn in_range(lba: u64, count: u64, sectors: u64) -> bool {
    count > 0 && lba.checked_add(count).is_some_and(|end| end <= sectors)
}

/// FNV-1a, 64 bit: a fingerprint of sector contents for the tests (not for security).
pub fn fingerprint(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

pub mod nvme {
    //! NVMe commands (64 bytes) and completions (16 bytes), and what identify data says.

    pub const IDENTIFY: u8 = 0x06;
    pub const CREATE_IO_SQ: u8 = 0x01;
    pub const CREATE_IO_CQ: u8 = 0x05;
    pub const READ: u8 = 0x02;

    /// A submission queue entry as 16 little-endian words.
    pub type Command = [u32; 16];

    fn command(opcode: u8, id: u16, nsid: u32, prp1: u64) -> Command {
        let mut c = [0u32; 16];
        c[0] = opcode as u32 | (id as u32) << 16;
        c[1] = nsid;
        c[6] = prp1 as u32;
        c[7] = (prp1 >> 32) as u32;
        c
    }

    /// `cns` 1 = the controller, 0 = namespace `nsid`. The 4 KiB answer goes to `buffer`.
    pub fn identify(id: u16, cns: u32, nsid: u32, buffer: u64) -> Command {
        let mut c = command(IDENTIFY, id, nsid, buffer);
        c[10] = cns;
        c
    }

    pub fn create_completion_queue(id: u16, queue: u16, entries: u16, memory: u64) -> Command {
        let mut c = command(CREATE_IO_CQ, id, 0, memory);
        c[10] = ((entries as u32 - 1) << 16) | queue as u32;
        c[11] = 1; // physically contiguous, no interrupts
        c
    }

    pub fn create_submission_queue(id: u16, queue: u16, entries: u16, memory: u64, completions: u16) -> Command {
        let mut c = command(CREATE_IO_SQ, id, 0, memory);
        c[10] = ((entries as u32 - 1) << 16) | queue as u32;
        c[11] = (completions as u32) << 16 | 1;
        c
    }

    /// Read `count` (1..) sectors from `lba` into one 4 KiB-aligned buffer of at most 4 KiB.
    pub fn read(id: u16, nsid: u32, lba: u64, count: u16, buffer: u64) -> Command {
        let mut c = command(READ, id, nsid, buffer);
        c[10] = lba as u32;
        c[11] = (lba >> 32) as u32;
        c[12] = count.saturating_sub(1) as u32;
        c
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Completion {
        pub id: u16,
        pub phase: bool,
        /// 0 = success.
        pub status: u16,
        pub sq_head: u16,
    }

    pub fn completion(words: [u32; 4]) -> Completion {
        Completion {
            id: words[3] as u16,
            phase: words[3] & (1 << 16) != 0,
            status: (words[3] >> 17) as u16 & 0x7fff,
            sq_head: words[2] as u16,
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Namespace {
        pub sectors: u64,
        pub sector_size: u32,
    }

    /// Size and sector size from identify-namespace data. `None` for formats this driver does
    /// not handle (sectors outside 512-4096 bytes, metadata in the data) or an empty namespace.
    pub fn namespace(b: &[u8]) -> Option<Namespace> {
        let b = b.get(..4096)?;
        let sectors = u64::from_le_bytes(b[0..8].try_into().ok()?);
        let formats = b[25] as usize + 1;
        let chosen = (b[26] & 0xf) as usize;
        if chosen >= formats || sectors == 0 {
            return None;
        }
        let f = u32::from_le_bytes(b[128 + 4 * chosen..132 + 4 * chosen].try_into().ok()?);
        let (metadata, shift) = (f & 0xffff, (f >> 16) & 0xff);
        if metadata != 0 || !(9..=12).contains(&shift) {
            return None;
        }
        Some(Namespace { sectors, sector_size: 1 << shift })
    }

    /// Model name from identify-controller data, trimmed, printable characters only.
    pub fn model(b: &[u8]) -> impl Iterator<Item = char> + '_ {
        let m = b.get(24..64).unwrap_or(&[]);
        let end = m.iter().rposition(|&c| c != b' ' && c != 0).map_or(0, |i| i + 1);
        m[..end].iter().map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '?' })
    }
}

#[cfg(test)]
mod tests;
