//! USB descriptors: what a device says it is.

pub const DEVICE: u8 = 1;
pub const CONFIGURATION: u8 = 2;
const INTERFACE: u8 = 4;
const ENDPOINT: u8 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Device {
    pub usb: u16,
    pub class: u8,
    pub packet_size: u8,
    pub vendor: u16,
    pub product: u16,
    pub configurations: u8,
}

/// The first 8 bytes are enough for the packet size; the rest needs all 18.
pub fn device(b: &[u8]) -> Option<Device> {
    if b.len() < 18 || b[0] < 18 || b[1] != DEVICE {
        return None;
    }
    let packet_size = b[7];
    if ![8, 16, 32, 64, 9].contains(&packet_size) {
        return None; // 9 = 512 bytes (SuperSpeed, as a power of two)
    }
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    Some(Device { usb: u16_at(2), class: b[4], packet_size, vendor: u16_at(8), product: u16_at(10), configurations: b[17] })
}

/// Control endpoint packet size from the first 8 bytes of a device descriptor.
pub fn packet_size(b: &[u8], super_speed: bool) -> Option<u16> {
    if b.len() < 8 || b[1] != DEVICE {
        return None;
    }
    match (super_speed, b[7]) {
        (true, 9) => Some(512),
        (false, n @ (8 | 16 | 32 | 64)) => Some(n as u16),
        _ => None,
    }
}

/// Total length announced by a configuration descriptor's first 9 bytes.
pub fn configuration_length(b: &[u8]) -> Option<u16> {
    if b.len() < 9 || b[0] < 9 || b[1] != CONFIGURATION {
        return None;
    }
    let total = u16::from_le_bytes([b[2], b[3]]);
    (total >= 9).then_some(total)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Keyboard,
    Mouse,
    /// Non-boot HID candidate. The HID report descriptor decides the device type.
    Report(u16),
}

/// An interface that speaks the simple "boot" protocol of keyboards and mice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BootInterface {
    pub kind: Kind,
    pub configuration: u8,
    pub interface: u8,
    /// Endpoint number (1-15), always an interrupt IN endpoint.
    pub endpoint: u8,
    pub packet_size: u16,
    pub interval: u8,
}

/// Find the first boot keyboard or mouse in a complete configuration descriptor.
pub fn find_boot_interface(b: &[u8]) -> Option<BootInterface> {
    find_input(b, false)
}

pub fn find_report_interface(b: &[u8]) -> Option<BootInterface> {
    find_input(b, true)
}

fn find_input(b: &[u8], report: bool) -> Option<BootInterface> {
    let total = configuration_length(b)? as usize;
    let b = b.get(..total)?;
    let configuration = b[5];
    let mut current: Option<(Kind, u8)> = None;
    let mut at = 0;
    while at + 2 <= b.len() {
        let len = b[at] as usize;
        let d = b.get(at..at + len).filter(|_| len >= 2)?;
        match d[1] {
            INTERFACE => {
                if len<9{return None}
                current = match (d[5], d[6], d[7], d[3], report) {
                    (3, 1, 1, 0, false) => Some((Kind::Keyboard, d[2])),
                    (3, 1, 2, 0, false) => Some((Kind::Mouse, d[2])),
                    (3, 0, _, 0, true) => Some((Kind::Report(0), d[2])),
                    _ => None,
                };
            }
            0x21 if len>=9 && d[5]>0 && d[6]==0x22 => {
                if let Some((Kind::Report(_),iface))=current{
                    let n=u16::from_le_bytes([d[7],d[8]]);
                    current=(1..=4096).contains(&n).then_some((Kind::Report(n),iface));
                }
            }
            ENDPOINT if len >= 7 => {
                let (address, attributes) = (d[2], d[3]);
                let packet_size = u16::from_le_bytes([d[4], d[5]]) & 0x7ff;
                if let Some((kind, interface)) = current
                    && address & 0x80 != 0
                    && attributes & 3 == 3
                    && address & 0xf != 0
                    && kind!=Kind::Report(0)
                    && if report {(1..=64).contains(&packet_size)} else {(3..=1024).contains(&packet_size)}
                {
                    return Some(BootInterface {
                        kind,
                        configuration,
                        interface,
                        endpoint: address & 0xf,
                        packet_size,
                        interval: d[6],
                    });
                }
            }
            _ => {}
        }
        at += len;
    }
    None
}
