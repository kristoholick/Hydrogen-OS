//! xHCI port status register: some bits clear themselves when written as 1, writing 0 to
//! "port power" switches the port off, and writing 1 to "enabled" disables it. So every write
//! starts from the current value with only the harmless bits kept.

pub const CONNECTED: u32 = 1;
pub const ENABLED: u32 = 1 << 1;
pub const RESET: u32 = 1 << 4;
pub const POWER: u32 = 1 << 9;
pub const RESET_DONE: u32 = 1 << 21;
/// All "something changed" bits; each is cleared by writing 1.
pub const CHANGES: u32 = 0x7f << 17;

/// Bits that keep their meaning when written back unchanged (read-only, or read/write state).
const KEEP: u32 = CONNECTED | 1 << 3 | 0xf << 10 | 1 << 30 | 0xf << 5 | POWER | 3 << 14 | 7 << 25;

/// The value to write to set `bits` (and nothing else) in a port whose status reads `current`.
pub fn write_value(current: u32, bits: u32) -> u32 {
    (current & KEEP) | bits
}

/// Speed code (bits 10-13).
pub fn speed(status: u32) -> u32 {
    (status >> 10) & 0xf
}
