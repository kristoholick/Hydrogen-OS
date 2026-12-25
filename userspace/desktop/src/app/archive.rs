//! Three presentations of one VFS selection. The same geometry drives pointer hits.
use super::{App, Fonts, Surface, text};
use crate::Hit;
use alloc::format;

const IVORY: u32 = 0xe6dec8;
const GOLD: u32 = 0xc8a96e;

fn geometry(hits: &[Hit], group: &str, index: usize) -> (usize, usize, usize, usize) {
    let r = hits
        .iter()
        .find(|r| r.group == group && r.index == index)
        .unwrap();
    (r.x as usize, r.y as usize, r.w as usize, r.h as usize)
}

fn row(realm: usize, i: usize, w: usize, h: usize, hits: &[Hit]) -> (usize, usize, usize, usize) {
    match realm {
        0 => {
            let step = (w - 112) / 7;
            (64 + step * i, h - 230, step - 14, 150)
        }
        1 => {
            let (x, y, _, _) = geometry(hits, "glass", 0);
            (x + 224, y + 95 + 48 * i, 610, 44)
        }
        _ => {
            let (x, y, width, _) = geometry(hits, "ledger", 0);
            (x, y + 48 * i, width, 44)
        }
    }
}

impl App {
    pub fn pick_file(
        &mut self,
        realm: usize,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        hits: &[Hit],
    ) {
        let inside =
            |(a, b, c, d): (usize, usize, usize, usize)| x >= a && x < a + c && y >= b && y < b + d;
        if realm == 1 {
            let (a, b, _, _) = geometry(hits, "glass", 0);
            if inside((a, b + 65, 195, 52)) {
                self.input(8);
                return;
            }
            if inside((a, b + 117, 195, 52)) {
                self.path = "/".into();
                self.preview = false;
                self.selected = 0;
                self.refresh();
                return;
            }
        }
        for i in 0..7 {
            if inside(row(realm, i, w, h, hits))
                || (realm == 2 && inside(geometry(hits, "marker", i)))
            {
                self.click(i);
                return;
            }
        }
    }

    pub fn archive(&self, s: &mut Surface, fonts: &Fonts, realm: usize, hits: &[Hit]) {
        let first = self.selected / 7 * 7;
        let page = format!(
            "{} / {}",
            self.selected / 7 + 1,
            self.rows.len().div_ceil(7).max(1)
        );
        match realm {
            0 => {
                let label = self
                    .rows
                    .get(self.selected)
                    .map_or("Empty folder", |r| r.0.as_str());
                text(s, &fonts.sans, "THE ARCHIVE", 15., 64, s.h / 4, 300, IVORY);
                text(
                    s,
                    &fonts.sans,
                    label,
                    62.,
                    64,
                    s.h / 4 + 80,
                    s.w - 128,
                    0xfff8ed,
                );
                text(
                    s,
                    &fonts.sans,
                    &self.path,
                    21.,
                    64,
                    s.h / 4 + 126,
                    s.w - 128,
                    IVORY,
                );
                text(s, &fonts.sans, &page, 15., 64, s.h - 250, 140, IVORY);
            }
            1 => {
                let (a, b, _, height) = geometry(hits, "glass", 0);
                text(
                    s,
                    &fonts.sans,
                    "The Archive",
                    22.,
                    a + 24,
                    b + 46,
                    170,
                    IVORY,
                );
                text(
                    s,
                    &fonts.sans,
                    "Parent folder",
                    16.,
                    a + 24,
                    b + 97,
                    160,
                    IVORY,
                );
                text(s, &fonts.sans, "Root", 16., a + 24, b + 147, 160, IVORY);
                text(
                    s,
                    &fonts.sans,
                    &self.path,
                    22.,
                    a + 224,
                    b + 46,
                    570,
                    0xf6ede0,
                );
                text(
                    s,
                    &fonts.sans,
                    &page,
                    14.,
                    a + 24,
                    b + height - 26,
                    150,
                    IVORY,
                );
                if self.rows.is_empty() {
                    text(
                        s,
                        &fonts.sans,
                        "Empty folder",
                        18.,
                        a + 224,
                        b + 125,
                        240,
                        IVORY,
                    );
                }
            }
            _ => {
                let (a, b, ww, hh) = geometry(hits, "ledger", 0);
                text(s, &fonts.serif, &self.path, 19., a, b + hh - 54, ww, IVORY);
                text(s, &fonts.serif, &page, 16., a, b + hh - 22, ww, GOLD);
                if self.rows.is_empty() {
                    text(s, &fonts.serif, "Empty folder", 18., a, b + 28, ww, IVORY);
                }
            }
        }
        for (i, (label, detail)) in self.rows.iter().skip(first).take(7).enumerate() {
            let selected = first + i == self.selected;
            let (x, y, w, h) = row(realm, i, s.w, s.h, hits);
            match realm {
                0 => {
                    let bg = if selected { 0xf6eedc } else { 0x271e1a };
                    let ink = if selected { 0x24170e } else { IVORY };
                    s.rect(x, y, w, h, bg);
                    if detail == "Folder" {
                        s.rect(x + 18, y + 26, 38, 25, ink);
                        s.rect(x + 18, y + 21, 16, 5, ink);
                        s.rect(x + 21, y + 29, 32, 19, bg);
                    } else {
                        // a written page
                        s.rect(x + 18, y + 17, 28, 36, ink);
                        s.rect(x + 21, y + 20, 22, 30, bg);
                        for line in 0..3 {
                            s.rect(x + 25, y + 27 + line * 7, 14, 2, ink);
                        }
                    }
                    text(s, &fonts.sans, label, 17., x + 15, y + 103, w - 30, ink);
                    text(s, &fonts.sans, detail, 13., x + 15, y + 128, w - 30, ink);
                }
                1 => {
                    if selected {
                        s.rect(x, y, w, h, 0x786675);
                    }
                    text(
                        s,
                        &fonts.sans,
                        label,
                        17.,
                        x + 14,
                        y + 28,
                        w - 174,
                        0xf8f1e3,
                    );
                    text(s, &fonts.sans, detail, 14., x + w - 141, y + 28, 135, IVORY);
                }
                _ => {
                    if selected {
                        s.rect(x, y, w, h, 0x40191c);
                    }
                    text(s, &fonts.serif, label, 18., x + 9, y + 27, w - 48, IVORY);
                    text(
                        s,
                        &fonts.serif,
                        &format!("{}", i + 1),
                        17.,
                        x + w - 22,
                        y + 27,
                        20,
                        GOLD,
                    );
                    let (a, b, width, height) = geometry(hits, "marker", i);
                    let (cx, cy) = (a + width / 2, b + height / 2);
                    for t in 0..=16 {
                        let c = if selected { 0x852726 } else { 0x503a23 };
                        s.rect(cx - t, cy - 16 + t, t * 2 + 1, 1, c);
                        s.rect(cx - t, cy + 16 - t, t * 2 + 1, 1, c);
                    }
                    text(
                        s,
                        &fonts.serif,
                        &format!("{}", i + 1),
                        18.,
                        cx - 4,
                        cy + 6,
                        17,
                        IVORY,
                    );
                    if selected {
                        // Reserve one fixed line below all seven rows, above
                        // the path even at the shortest supported resolution.
                        text(
                            s,
                            &fonts.serif,
                            detail,
                            16.,
                            x,
                            y - i * 48 + 7 * 48 + 36,
                            w,
                            GOLD,
                        );
                    }
                }
            }
        }
        text(
            s,
            &fonts.sans,
            "Backspace   Parent       Esc   Close",
            14.,
            52,
            s.h - 28,
            350,
            IVORY,
        );
    }
}
