//! A bounded subset of USB HID gamepads. Decode the descriptor at attachment,
//! then translate transitions into the desktop's existing navigation keys.
use crate::keyboard::Key;
#[derive(Clone, Copy)]
struct Field {
    bit: usize,
    bits: usize,
    min: i32,
    max: i32,
    usage: u32,
}
pub struct Pad {
    fields: [Option<Field>; 11],
    id: u8,
    bytes: usize,
    held: u16,
}
fn signed(v: u32, width: usize) -> i32 {
    ((v << (32 - width)) as i32) >> (32 - width)
}
impl Pad {
    pub fn parse(mut desc: &[u8]) -> Option<Self> {
        let mut pad = Self {
            fields: [None; 11],
            id: 0,
            bytes: 0,
            held: 0,
        };
        let (mut page, mut min, mut max, mut size, mut count, mut id) =
            (0u32, 0i32, 0i32, 0usize, 0usize, 0u8);
        let (mut depth, mut active, mut seen, mut bits) = (0usize, false, false, 0usize);
        let mut uses = [0; 32];
        let mut n = 0;
        let mut first = None;
        while let Some((&tag, rest)) = desc.split_first() {
            let len = [0, 1, 2, 4][(tag & 3) as usize];
            let (data, tail) = rest.split_at_checked(len)?;
            desc = tail;
            let mut word = [0; 4];
            word[..len].copy_from_slice(data);
            let u = u32::from_le_bytes(word);
            let width = (8 * len).max(1);
            if tag == 0xfe {
                return None;
            }
            match tag & 0xfc {
                0x04 => page = u,
                0x14 => min = signed(u, width),
                0x24 => {
                    max = if min < 0 {
                        signed(u, width)
                    } else {
                        i32::try_from(u).ok()?
                    }
                }
                0x74 => size = u as usize,
                0x94 => count = u as usize,
                0x84 => {
                    id = u8::try_from(u).ok()?;
                    if id == 0 {
                        return None;
                    }
                }
                0xa4 | 0xb4 => return None, // global push/pop not supported
                0x08 => {
                    *uses.get_mut(n)? = u;
                    n += 1;
                }
                0x18 => first = Some(u),
                0xa0 => {
                    if depth == 0 {
                        active = u == 1 && page == 1 && n == 1 && matches!(uses[0], 4 | 5);
                    }
                    depth += 1;
                }
                0xc0 => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        active = false
                    }
                }
                0x80 => {
                    if !active || size == 0 || size > 32 || count > 512 {
                        return None;
                    }
                    if seen && id != pad.id {
                        return None;
                    }
                    seen = true;
                    pad.id = id;
                    if bits + size * count > 512 {
                        return None;
                    }
                    if u & 7 == 2 && (1..=16).contains(&size) && max > min {
                        for i in 0..count {
                            let usage = if let Some(&explicit) = uses[..n].get(i) {
                                explicit
                            } else if let Some(f) = first {
                                f.checked_add(i as u32)?
                            } else {
                                continue;
                            };
                            let slot = match (page, usage) {
                                (1, 0x30) => 0,
                                (1, 0x31) => 1,
                                (1, 0x39) => 2,
                                (9, 1..=8) => 2 + usage as usize,
                                _ => continue,
                            };
                            if !(-65536..=65535).contains(&min) || !(-65536..=65535).contains(&max)
                            {
                                return None;
                            }
                            pad.fields[slot] = Some(Field {
                                bit: bits + i * size,
                                bits: size,
                                min,
                                max,
                                usage,
                            });
                        }
                    }
                    bits += size * count;
                }
                _ => {}
            }
            if tag & 12 == 0 {
                n = 0;
                first = None;
            }
        }
        pad.bytes = bits.div_ceil(8) + usize::from(pad.id != 0);
        (depth == 0 && pad.bytes <= 64 && pad.fields.iter().any(Option::is_some)).then_some(pad)
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn report(&mut self, data: &[u8], mut press: impl FnMut(Key)) {
        if data.len() < self.bytes {
            return;
        }
        let data = if self.id != 0 {
            if data[0] != self.id {
                return;
            }
            &data[1..]
        } else {
            data
        };
        let mut state = 0u16;
        for (i, field) in self.fields.iter().enumerate() {
            let Some(f) = field else { continue };
            let mut raw = 0u32;
            for j in 0..f.bits {
                let bit = f.bit + j;
                raw |= (((data[bit / 8] >> (bit % 8)) & 1) as u32) << j;
            }
            let v = if f.min < 0 {
                signed(raw, f.bits)
            } else {
                raw as i32
            };
            if !(f.min..=f.max).contains(&v) {
                continue;
            }
            match i {
                0 | 1 => {
                    let scaled = 4 * (v - f.min);
                    let span = f.max - f.min;
                    if scaled < span {
                        state |= 1 << (2 * i)
                    }
                    if scaled > 3 * span {
                        state |= 2 << (2 * i)
                    }
                }
                2 => {
                    let hat = (v - f.min) as usize;
                    state |= [4, 6, 2, 10, 8, 9, 1, 5].get(hat).copied().unwrap_or(0);
                }
                _ => {
                    if v != 0 {
                        state |= 1 << (3 + f.usage)
                    }
                }
            }
        }
        let new = state & !self.held;
        self.held = state;
        for (i, k) in [
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Enter,
            Key::Escape,
            Key::Backspace,
            Key::Char(' '),
            Key::Other(0x4b),
            Key::Other(0x4e),
        ]
        .into_iter()
        .enumerate()
        {
            if new & (1 << i) != 0 {
                press(k)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    // ID, two signed axes, a four-bit hat, padding and eight buttons.
    const DESC: &[u8] = &[
        5, 1, 9, 5, 0xa1, 1, 0x85, 7, 0x15, 0x81, 0x25, 127, 0x75, 8, 0x95, 2, 9, 48, 9, 49, 0x81,
        2, 0x15, 0, 0x25, 7, 0x75, 4, 0x95, 1, 9, 57, 0x81, 0x42, 0x81, 3, 5, 9, 0x19, 1, 0x29, 8,
        0x25, 1, 0x75, 1, 0x95, 8, 0x81, 2, 0xc0,
    ];
    #[test]
    fn edges() {
        let mut p = Pad::parse(DESC).unwrap();
        assert_eq!(p.bytes(), 5);
        let mut keys = Vec::new();
        for r in [
            [7, 10, 0, 8, 0],
            [7, 0, 0, 1, 1],
            [7, 0, 0, 1, 1],
            [7, 0, 0, 8, 0],
            [7, 129, 127, 8, 0x32],
        ] {
            p.report(&r, |k| keys.push(k));
        }
        assert_eq!(
            keys,
            [
                Key::Right,
                Key::Up,
                Key::Enter,
                Key::Left,
                Key::Down,
                Key::Escape,
                Key::Other(0x4b),
                Key::Other(0x4e)
            ]
        );
    }
    #[test]
    fn reject_bad_reports() {
        for i in 0..DESC.len() {
            assert!(Pad::parse(&DESC[..i]).is_none());
        }
        let mut p = Pad::parse(DESC).unwrap();
        for r in [&[7, 127][..], &[8, 127, 127, 7, 1]] {
            p.report(r, |_| panic!());
        }
        for (i, v) in [(3, 2), (13, 255), (15, 255), (7, 0)] {
            let mut bad = DESC.to_vec();
            bad[i] = v;
            assert!(Pad::parse(&bad).is_none());
        }
    }
    #[test]
    fn malformed_inputs() {
        let mut data = DESC.to_vec();
        for i in 0..DESC.len() {
            for v in 0..=255 {
                data[i] = v;
                if let Some(mut p) = Pad::parse(&data) {
                    p.report(&[v; 64], |_| {});
                }
                data[i] = DESC[i];
            }
        }
    }
}
