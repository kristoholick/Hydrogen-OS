//! One live model for all three shells. File navigation and selection survive a switch.
use crate::surface::{Surface, load};
use alloc::{format, string::String, vec::Vec};
use fontdue::{Font, FontSettings};
use libhydrogen::{fs, println, process, uptime_ms};
use taffy::prelude::*;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
mod archive;

const NAMES: [&str; 15] = [
    "The Archive",
    "Chronicle",
    "The Bard",
    "Moving Pictures",
    "Lanternlight",
    "Scriptorium",
    "Astrolabe",
    "Ravenpost",
    "The Market",
    "The Forge",
    "Hourglass",
    "Codex",
    "Controls",
    "Hearth",
    "Ward",
];

pub struct Fonts {
    sans: Font,
    serif: Font,
    title: Font,
}
impl Fonts {
    pub fn new() -> Self {
        let font = |name: &str| Font::from_bytes(load(name), FontSettings::default()).unwrap();
        Self {
            sans: font("sans"),
            serif: font("serif"),
            title: font("title"),
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "single drawing primitive with explicit font, baseline, clipping and ink"
)]
fn text(
    s: &mut Surface,
    font: &Font,
    label: &str,
    px: f32,
    x: usize,
    base: usize,
    max: usize,
    color: u32,
) {
    let mut pen = x as f32;
    for c in label.chars() {
        let (m, bitmap) = font.rasterize(c, px);
        if pen as usize + m.width > x + max {
            break;
        }
        for (i, a) in bitmap.into_iter().enumerate() {
            if a == 0 {
                continue;
            }
            let dx = pen as i32 + m.xmin + (i % m.width) as i32;
            let dy = base as i32 - m.ymin - m.height as i32 + (i / m.width) as i32;
            if dx < 0 || dy < 0 || dx as usize >= s.w || dy as usize >= s.h {
                continue;
            }
            let p = &mut s.px[dy as usize * s.w + dx as usize];
            let mix = |shift: u32| {
                ((((*p >> shift) & 255) * (255 - a as u32) + ((color >> shift) & 255) * a as u32)
                    / 255)
                    << shift
            };
            *p = 0xff000000 | mix(16) | mix(8) | mix(0);
        }
        pen += m.advance_width;
    }
}

#[derive(Default)]
pub struct App {
    pub id: usize,
    path: String,
    rows: Vec<(String, String)>,
    pub selected: usize,
    pub preview: bool,
    note: String,
}
impl App {
    pub fn click(&mut self, row: usize) {
        let index = self.selected / 7 * 7 + row;
        if index < self.rows.len() {
            self.selected = index;
            if self.id == 0 {
                self.input(13);
            }
        }
    }
    pub fn open(id: usize) -> Self {
        let mut app = Self {
            id,
            path: String::from("/"),
            ..Default::default()
        };
        app.refresh();
        app
    }
    fn refresh(&mut self) {
        self.rows.clear();
        match self.id {
            0 => {
                let Ok(entries) = fs::list(&self.path) else {
                    self.path = String::from("/");
                    return;
                };
                for entry in entries {
                    let detail = if entry.kind == fs::Kind::Dir {
                        String::from("Folder")
                    } else {
                        format!("{} bytes", entry.size)
                    };
                    self.rows.push((entry.name, detail));
                }
            }
            1 => {
                self.note = fs::read("/tmp/note.txt")
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
                    .unwrap_or_default();
                self.rows.push((self.note.clone(), String::from("Edit")));
            }
            6 => {
                for p in process::list().unwrap_or_default() {
                    self.rows.push((p.name, format!("PID {}", p.pid)));
                }
            }
            10 => self
                .rows
                .push((String::from("Uptime"), format!("{} s", uptime_ms() / 1000))),
            12 => {
                for (key, action) in [
                    ("Q / E", "Realms"),
                    ("Arrows", "Browse"),
                    ("Enter", "Open"),
                    ("Esc", "Back"),
                    ("F", "Files"),
                    ("Hold Tab", "Quick Rites"),
                    ("F12", "Shell"),
                ] {
                    self.rows.push((key.into(), action.into()));
                }
            }
            13 => self
                .rows
                .push(("Power controls unavailable".into(), "Preview".into())),
            14 => self
                .rows
                .push(("Session remains unlocked".into(), "Preview".into())),
            _ => self
                .rows
                .push((String::from("Application preview"), String::from("Planned"))),
        }
    }
    pub fn input(&mut self, key: u64) {
        match key {
            256 | 258 => self.selected = self.selected.saturating_sub(1),
            257 | 259 => self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1)),
            8 if self.id == 0 => {
                self.preview = false;
                self.path.truncate(self.path.rfind('/').unwrap_or(0).max(1));
                self.selected = 0;
                self.refresh();
            }
            13 if self.id == 0 && !self.preview && !self.rows.is_empty() => {
                let (name, detail) = &self.rows[self.selected];
                let next = format!("{}/{}", self.path.trim_end_matches('/'), name);
                if detail == "Folder" {
                    self.path = next;
                    self.refresh();
                } else if let Ok(mut file) = fs::File::open(&next, fs::READ) {
                    let mut buf = [0; 1024];
                    if let Ok(n) = file.read(&mut buf) {
                        let data = core::str::from_utf8(&buf[..n])
                            .ok()
                            .filter(|s| !s.contains('\0'))
                            .unwrap_or("Binary file");
                        self.rows = data
                            .lines()
                            .take(64)
                            .map(|line| (String::from(line), String::new()))
                            .collect();
                        self.path = next;
                        self.preview = true;
                    }
                }
                self.selected = 0;
            }
            8 | 13 | 32..=126 if self.id == 1 => {
                match key {
                    8 => {
                        self.note.pop();
                    }
                    13 => {
                        self.rows[0].1 =
                            if fs::write("/tmp/note.txt", self.note.as_bytes()).is_ok() {
                                "Saved"
                            } else {
                                "Save failed"
                            }
                            .into();
                        return;
                    }
                    _ if self.note.len() < 200 => self.note.push(key as u8 as char),
                    _ => {}
                }
                self.rows[0] = (self.note.clone(), String::from("Edit"));
            }
            _ => {}
        }
    }

    pub fn draw(&self, s: &mut Surface, fonts: &Fonts, realm: usize) {
        let (w, h) = (760, 460);
        let (x, y) = ((s.w - w) / 2, (s.h - h) / 2);
        let (accent, title, body, radius) = match realm {
            0 => (0xf7ebcf, &fonts.sans, &fonts.sans, 14.),
            1 => (0xe8e4ff, &fonts.sans, &fonts.sans, 30.),
            _ => (0xc8a96e, &fonts.title, &fonts.serif, 1.),
        };
        for p in &mut s.px {
            *p = 0xff000000 | ((*p >> 1) & 0x7f7f7f);
        }
        // A separate, antialiased panel over the existing art.
        let mut pix = Pixmap::new(w as u32, h as u32).unwrap();
        let (a, b, r) = (w as f32, h as f32, radius);
        let mut path = PathBuilder::new();
        path.move_to(r, 0.);
        path.line_to(a - r, 0.);
        path.quad_to(a, 0., a, r);
        path.line_to(a, b - r);
        path.quad_to(a, b, a - r, b);
        path.line_to(r, b);
        path.quad_to(0., b, 0., b - r);
        path.line_to(0., r);
        path.quad_to(0., 0., r, 0.);
        path.close();
        let mut paint = Paint::default();
        if realm == 1 {
            paint.set_color_rgba8(57, 46, 67, 228)
        } else {
            paint.set_color_rgba8(14, 12, 13, 246)
        }
        pix.fill_path(
            &path.finish().unwrap(),
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        for (i, c) in pix.pixels().iter().enumerate() {
            let dst = &mut s.px[(y + i / w) * s.w + x + i % w];
            let mix = |v: u8, shift: u32| {
                (v as u32 + ((*dst >> shift) & 255) * (255 - c.alpha() as u32) / 255) << shift
            };
            *dst = 0xff000000 | mix(c.red(), 16) | mix(c.green(), 8) | mix(c.blue(), 0);
        }
        let name = NAMES[self.id];
        text(s, title, name, 29., x + 32, y + 49, 430, accent);
        let sub = if self.id == 0 {
            self.path.as_str()
        } else if self.id == 1 {
            "/tmp/note.txt"
        } else {
            "Hydrogen"
        };
        text(s, body, sub, 18., x + 32, y + 78, 690, 0xddd1bf);
        s.rect(x + 32, y + 93, 696, 1, accent);
        let mut layout = TaffyTree::<()>::new();
        let mut nodes = Vec::new();
        let first = self.selected / 7 * 7;
        for _ in self.rows.iter().skip(first).take(7) {
            nodes.push(
                layout
                    .new_leaf(Style {
                        size: Size {
                            width: percent(1.),
                            height: length(40.),
                        },
                        ..Default::default()
                    })
                    .unwrap(),
            );
        }
        let root = layout
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Column,
                    size: Size {
                        width: length(696.),
                        height: length(300.),
                    },
                    ..Default::default()
                },
                &nodes,
            )
            .unwrap();
        layout.compute_layout(root, Size::MAX_CONTENT).unwrap();
        for (i, node) in nodes.iter().enumerate() {
            let row = layout.layout(*node).unwrap();
            let top = y + 108 + row.location.y as usize;
            let (label, meta) = &self.rows[first + i];
            if self.selected == first + i {
                s.rect(
                    x + 32,
                    top,
                    row.size.width as usize,
                    38,
                    [0x63442f, 0x635570, 0x4a1c20][realm],
                );
                s.rect(x + 32, top, 3, 38, accent);
            }
            text(s, body, label, 19., x + 47, top + 25, 520, 0xf6efe0);
            text(s, body, meta, 17., x + 577, top + 25, 150, accent);
        }
        let hint = match self.id {
            0 => "Arrows   Scroll       Backspace   Parent       Q / E   Realms       Esc   Close",
            1 => "Enter   Save until shutdown       PgUp / PgDn   Realms       Esc   Close",
            _ => "Q / E   Realms       Esc   Close",
        };
        text(s, body, hint, 16., x + 32, y + h - 29, w - 60, accent);
    }
    pub fn report(&self, realm: usize) {
        println!(
            "app={} realm={} path={} rows={} selected={}",
            self.id,
            realm,
            self.path,
            self.rows.len(),
            self.selected
        );
    }
}
