//! Hydrogen's native, unprivileged desktop. The shell resumes on F12 or failure.
#![no_std]
#![no_main]
extern crate alloc;
mod app;
mod surface;
use alloc::{format, string::String, vec::Vec};
use app::{App, Fonts};
use libhydrogen::{println, sys, uptime_ms};
use surface::{Surface, load};
libhydrogen::entry!(main);

struct Hit {
    group: String,
    index: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
fn hits() -> Vec<Hit> {
    let bytes = load("hits");
    core::str::from_utf8(&bytes)
        .unwrap()
        .lines()
        .map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let group = String::from(fields.next().unwrap());
            let mut n = || fields.next().unwrap().parse::<i32>().unwrap();
            Hit {
                group,
                index: n() as usize,
                x: n(),
                y: n(),
                w: n(),
                h: n(),
            }
        })
        .collect()
}

#[derive(Default)]
struct Desk {
    realm: usize,
    card: usize,
    album: usize,
    item: usize,
    tab: usize,
    wheel: Option<usize>,
    app: Option<App>,
    pointer: Option<(usize, usize)>,
    letter: bool,
    playing: bool,
    focus: bool,
    exit: bool,
}

impl Desk {
    fn keep_tab(&mut self, tab: usize) {
        self.tab = tab;
        self.letter = false;
        self.app = if tab == 1 { Some(App::open(0)) } else { None };
    }

    fn open(&mut self, id: usize) {
        match id {
            9 => self.exit = true,
            2 => {
                self.realm = 1;
                self.focus = true;
            }
            11 => {
                self.realm = 2;
                self.tab = 2;
                self.letter = false;
            }
            _ => self.app = Some(App::open(id)),
        }
    }
    fn invoke(&mut self) {
        if let Some(i) = self.wheel.take() {
            println!("rite invoked={i}");
            match i {
                0 => self.open(0),
                1 => self.open(9),
                2 => self.open(4),
                3 => self.open(7),
                // Never simulate a successful lock or power operation.
                4 => self.open(13),
                5 => self.open(14),
                6 => self.open(10),
                _ => self.open(11),
            }
        }
    }
    fn key(&mut self, key: u64) {
        let k = if key < 128 {
            (key as u8).to_ascii_lowercase() as u64
        } else {
            key
        };
        if k == 512 + 0x45 {
            self.exit = true;
            return;
        }
        if k == 27 {
            if self.wheel.take().is_none() {
                self.app = None;
                self.tab = 0;
                self.focus = false;
                self.letter = false;
            }
            return;
        }
        // Page Up/Down also work while a note is taking text input.
        if self.wheel.is_none() && (k == 512 + 0x4b || k == 512 + 0x4e) {
            self.realm = if k == 512 + 0x4b {
                self.realm.saturating_sub(1)
            } else {
                (self.realm + 1).min(2)
            };
            return;
        }
        if let Some(app) = &mut self.app {
            if app.id == 1 {
                app.input(key);
                return;
            }
            if self.realm == 2 && app.id == 0 && (k == 99 || k == 122) {
                self.keep_tab(if k == 99 { 2 } else { 0 });
                return;
            }
        }
        if let Some(i) = self.wheel {
            match k {
                256 | 258 => self.wheel = Some((i + 7) % 8),
                257 | 259 => self.wheel = Some((i + 1) % 8),
                13 | 260 => self.invoke(),
                _ => {}
            }
            return;
        }
        match k {
            113 => {
                self.realm = self.realm.saturating_sub(1);
                return;
            }
            101 => {
                self.realm = (self.realm + 1).min(2);
                return;
            }
            102 => {
                self.open(0);
                return;
            }
            116 => {
                self.open(12);
                return;
            }
            _ => {}
        }
        if let Some(app) = &mut self.app {
            app.input(k);
            return;
        }
        match self.realm {
            0 => match k {
                256 => self.card = (self.card + 9) % 10,
                257 => self.card = (self.card + 1) % 10,
                13 => self.open(self.card),
                _ => {}
            },
            1 => match k {
                256..=259 => {
                    let by = [7, 1, 4, 4][k as usize - 256];
                    self.album = (self.album + by) % 8;
                    self.focus = true;
                }
                13 | 32 => self.playing = !self.playing,
                _ => {}
            },
            _ => match k {
                9 => {
                    self.wheel = Some(0);
                    self.letter = false;
                }
                122 => self.keep_tab((self.tab + 2) % 3),
                99 => self.keep_tab((self.tab + 1) % 3),
                256..=259 if self.tab == 0 => {
                    let i = self.item as i32 + [-1, 1, -4, 4][k as usize - 256];
                    if (0..12).contains(&i) {
                        self.item = i as usize;
                        self.letter = false;
                    }
                }
                13 if self.tab == 0 => self.open(self.item),
                13 if self.tab == 1 => self.open(0),
                13 => self.open(12),
                _ => {}
            },
        }
    }
    fn mouse(&mut self, raw: u64, hits: &[Hit], w: usize, h: usize) {
        let (x, y, action) = (raw as u16 as i32, (raw >> 16) as u16 as i32, raw >> 32);
        self.pointer = Some((x as usize, y as usize));
        if action == 4 && self.realm == 2 && self.app.is_none() {
            self.key(9);
            return;
        }
        if self.wheel.is_some() {
            let (dx, dy) = (x - w as i32 / 2, y - h as i32 / 2);
            // Releasing the button confirms the highlighted rite. Recomputing
            // from an unmoved pointer here can invoke a different action.
            if (action == 1 || action == 2) && dx * dx + dy * dy > 1600 {
                let i = if dx.abs() * 1000 < dy.abs() * 414 {
                    if dy < 0 { 0 } else { 4 }
                } else if dy.abs() * 1000 < dx.abs() * 414 {
                    if dx > 0 { 2 } else { 6 }
                } else {
                    match (dx > 0, dy > 0) {
                        (true, false) => 1,
                        (true, true) => 3,
                        (false, true) => 5,
                        _ => 7,
                    }
                };
                self.wheel = Some(i);
            }
            if action == 5 || action == 2 {
                self.invoke()
            }
            return;
        }
        if action == 8 || action == 9 {
            self.key(if action == 8 { 258 } else { 259 });
            return;
        }
        let hit = |group: &str| {
            hits.iter()
                .find(|r| {
                    r.group == group && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
                })
                .map(|r| r.index)
        };
        if action == 2 {
            if let Some(i) = hit(&format!("nav{}", self.realm)) {
                self.realm = i;
                return;
            }
            if self.realm == 2
                && self
                    .app
                    .as_ref()
                    .is_none_or(|app| app.id == 0 && !app.preview)
                && let Some(i) = hit("tabs")
            {
                self.keep_tab(i);
                return;
            }
        }
        if let Some(app) = &mut self.app {
            if action == 2 {
                if app.id == 0 && !app.preview {
                    if self.realm == 1 && hit("rail") == Some(0) {
                        self.app = None;
                        self.tab = 0; // the Keep's Archive page showed the same files
                    } else {
                        app.pick_file(self.realm, x as usize, y as usize, w, h, hits);
                    }
                    return;
                }
                let top = h as i32 / 2 - 230 + 108;
                if (x - w as i32 / 2).abs() > 380 || (y - h as i32 / 2).abs() > 230 {
                    self.key(27);
                } else if (top..top + 280).contains(&y) {
                    app.click((y - top) as usize / 40);
                }
            }
            return;
        }
        if self.realm == 2
            && self.tab == 0
            && let Some(i) = hit("slot")
        {
            self.item = i;
            self.letter = false;
            if action == 2 {
                self.open(i)
            }
            return;
        }
        if action != 2 {
            return;
        }
        match self.realm {
            0 => {
                if let Some(i) = hit(&format!("card{}", self.card)) {
                    if i == self.card {
                        self.open(i)
                    } else {
                        self.card = i;
                    }
                } else if let Some(i) = hit("open") {
                    self.open(if i == 0 { self.card } else { 12 });
                }
            }
            1 => {
                if let Some(i) = hit("album") {
                    self.album = i;
                    self.focus = true;
                } else if let Some(i) = hit("play") {
                    self.key([256, 32, 257][i]);
                } else if let Some(i) = hit("rail") {
                    match i {
                        0 => self.focus = false,
                        1 => self.focus = true,
                        2 => self.open(4),
                        _ => self.open(0),
                    }
                } else if let Some(i) = hit("side") {
                    self.album = i;
                    self.focus = true;
                } else if hit("search").is_some() {
                    self.open(0)
                }
            }
            _ => {
                if hit("letter").is_some() {
                    self.letter = false;
                } else if self.tab == 1 {
                    self.open(0)
                }
            }
        }
    }
}

fn theatre(frame: &mut Surface, index: usize) {
    for name in ["sky", "hero", "cards", "bar"] {
        frame.layer(&format!("{name}{index}"));
    }
}

fn main() -> i32 {
    let (w, h) = surface::dimensions();
    surface::select_pack(w, h);
    println!("desktop loading {w}x{h}");
    let art = load("vale");
    let size = qoi::decode_header(&art[4..]).unwrap();
    if (w, h) != (size.width as usize, size.height as usize) {
        println!(
            "desktop needs {}x{}, returning to shell",
            size.width, size.height
        );
        return 1;
    }
    drop(art);
    // Exercise both coordinate checks and page validation before the first visible frame.
    // SAFETY: present only reads user memory, invalid addresses must be rejected.
    unsafe {
        assert_eq!(sys::call4(25, 0, 0, (1 << 32) | 1, 1), sys::BAD_ADDRESS);
        assert_eq!(sys::call4(25, 0, w as u64, (1 << 32) | 1, 1), sys::BAD_ARGS);
        assert_eq!(sys::call4(25, 0, 0, (1 << 32) | 2, 1), sys::BAD_ARGS);
    }
    let hits = hits();
    let mut scenes = [Surface::new(w, h), Surface::new(w, h), Surface::new(w, h)];
    theatre(&mut scenes[0], 0);
    scenes[1].layers(&[
        "vale", "weather", "library", "albums", "label", "rail", "player", "airbar",
    ]);
    scenes[2].layers(&["night", "satchel", "slots", "inspect", "keepbar"]);
    let mut files = [Surface::new(w, h), scenes[1].clone(), scenes[2].clone()];
    files[0].layers(&["sky0", "bar0"]);
    files[1].layer("folders");
    files[2].layer("archive");
    let fonts = Fonts::new();
    let mut desk = Desk {
        realm: 1,
        letter: true,
        ..Desk::default()
    };
    let mut front = scenes[1].clone();
    let mut back = front.clone();
    front.full();
    println!("desktop ready realm=1");
    let mut previous = 1;
    let mut cached_card = 0;
    let mut second = uptime_ms() / 1000;
    loop {
        // Sleep until something happens; only the Hourglass changes by itself.
        let clock = desk.app.as_ref().is_some_and(|a| a.id == 10);
        let ev = surface::event(if clock { 1000 - uptime_ms() % 1000 } else { 60_000 });
        if ev == 0 {
            if clock && uptime_ms() / 1000 != second {
                second = uptime_ms() / 1000;
                desk.open(10);
            } else {
                continue;
            }
        } else if ev >> 32 == 0 {
            desk.pointer = None;
            desk.key(ev);
        } else {
            let before = (desk.item, desk.wheel, desk.letter);
            let old = desk.pointer;
            desk.mouse(ev, &hits, w, h);
            if ev >> 32 == 1 && before == (desk.item, desk.wheel, desk.letter) {
                if let Some((x, y)) = old {
                    front.restore_cursor(&back, x, y);
                }
                if let Some((x, y)) = desk.pointer {
                    front.cursor(x, y);
                }
                continue;
            }
        }
        if desk.exit {
            return 0;
        }
        if cached_card != desk.card {
            theatre(&mut scenes[0], desk.card);
            cached_card = desk.card;
        }
        let directory = desk.app.as_ref().is_some_and(|a| a.id == 0 && !a.preview);
        if directory {
            back.px.copy_from_slice(&files[desk.realm].px);
        } else {
            back.px.copy_from_slice(&scenes[desk.realm].px);
        }
        if desk.realm == 2 && !directory {
            if let Some(i) = desk.wheel {
                back.layer("pause");
                if i > 0 {
                    back.layer(&format!("rite{i}"));
                }
            } else if desk.tab != 0 {
                back.layer(["", "archive", "codex"][desk.tab]);
            } else {
                if desk.item > 0 {
                    back.layer(&format!("item{}", desk.item));
                }
                if desk.letter {
                    back.layer("letter");
                }
            }
        } else if desk.realm == 1 && !directory {
            if desk.album != 0 {
                back.layer(&format!("song{}", desk.album));
            }
            if desk.focus
                && let Some(r) = hits
                    .iter()
                    .find(|r| r.group == "album" && r.index == desk.album)
            {
                back.rect(
                    r.x as usize,
                    (r.y + r.h + 2) as usize,
                    r.w as usize,
                    2,
                    0xffeed9,
                );
            }
            if desk.playing
                && let Some(play) = hits.iter().find(|r| r.group == "play" && r.index == 1)
            {
                let x = (play.x + play.w / 2) as usize;
                let y = (play.y + play.h / 2) as usize;
                back.rect(x - 8, y - 8, 16, 16, 0xece9ec);
                for dx in [x - 6, x + 2] {
                    back.rect(dx, y - 7, 4, 14, 0x221f24);
                }
            }
        }
        if let Some(app) = &desk.app {
            if directory {
                app.archive(&mut back, &fonts, desk.realm, &hits);
            } else {
                app.draw(&mut back, &fonts, desk.realm);
            }
        }
        if desk.realm != previous {
            front.slide(&back, desk.realm > previous);
            previous = desk.realm;
        } else {
            back.damage(&mut front);
        }
        if let Some((x, y)) = desk.pointer {
            front.cursor(x, y);
        }
        if let Some(app) = &desk.app {
            app.report(desk.realm);
        }
        println!(
            "shown realm={} card={} album={} item={} tab={} wheel={:?}",
            desk.realm, desk.card, desk.album, desk.item, desk.tab, desk.wheel
        );
    }
}
