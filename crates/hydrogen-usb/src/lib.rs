//! USB logic that needs no hardware: xHCI rings and their bookkeeping, USB descriptors, keyboard
//! reports. The kernel's xHCI driver moves the bytes; everything here is tested on the host.
//!
//! Descriptors and reports come from devices, which can be broken or hostile: no `unsafe`, no
//! panics, every length checked.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod desc;
pub mod gamepad;
pub mod keyboard;
pub mod mouse;
pub mod port;
pub mod ring;

/// Speed codes as the xHCI controller reports them in a port's status.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speed {
    Full,
    Low,
    High,
    Super,
}

impl Speed {
    pub fn from_port(code: u32) -> Option<Self> {
        match code {
            1 => Some(Speed::Full),
            2 => Some(Speed::Low),
            3 => Some(Speed::High),
            4 | 5 => Some(Speed::Super),
            _ => None,
        }
    }

    /// The code that goes into a slot context.
    pub fn code(self) -> u32 {
        match self {
            Speed::Full => 1,
            Speed::Low => 2,
            Speed::High => 3,
            Speed::Super => 4,
        }
    }

    /// Packet size of the control endpoint to start with, before the device has said.
    pub fn first_packet_size(self) -> u16 {
        match self {
            Speed::Low | Speed::Full => 8,
            Speed::High => 64,
            Speed::Super => 512,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Speed::Full => "full speed",
            Speed::Low => "low speed",
            Speed::High => "high speed",
            Speed::Super => "SuperSpeed",
        }
    }

    /// Polling interval of an interrupt endpoint in xHCI's terms (2^n units of 125 us), from the
    /// `bInterval` the device gave. Odd values are clamped instead of trusted.
    pub fn xhci_interval(self, b_interval: u8) -> u8 {
        match self {
            // milliseconds (frames): the largest n with 2^n * 125 us <= the interval
            Speed::Low | Speed::Full => {
                let frames = b_interval.max(1) as u32 * 8;
                (31 - frames.leading_zeros()).clamp(3, 10) as u8
            }
            // already a power of two exponent (1..16)
            Speed::High | Speed::Super => b_interval.clamp(1, 16) - 1,
        }
    }
}

#[cfg(test)]
mod tests;
