//! The mouse pointer: where it is on the screen, and what the buttons do. Logged for the tests (to the
//! serial port only: on the screen it would bury what is being typed);
//! the compositor (Phase 6) will draw it and send the clicks to apps.

use super::framebuffer::FB;
use crate::klogln;
use crate::sync::IrqMutex;
use hydrogen_usb::mouse::Event;

/// x, y, and the screen size (0 = not known yet).
static POINTER: IrqMutex<(i64, i64, i64, i64)> = IrqMutex::new((0, 0, 0, 0));

pub fn event(e: Event) {
    let mut p = POINTER.lock();
    if p.2 == 0 {
        let size = FB.lock().as_ref().map_or((1024, 768), |f| (f.width as i64, f.height as i64));
        *p = (size.0 / 2, size.1 / 2, size.0, size.1); // start in the middle
    }
    match e {
        Event::Move { dx, dy } => {
            p.0 = (p.0 + dx as i64).clamp(0, p.2 - 1);
            p.1 = (p.1 + dy as i64).clamp(0, p.3 - 1);
            let (x, y) = (p.0, p.1);
            drop(p);
            if crate::display::active() { return crate::display::pointer(x, y, 1); }
            klogln!("[hydrogen] mouse: at ({}, {})", x, y);
        }
        Event::Button { button, down } => {
            if crate::display::active() {
                return crate::display::pointer(p.0, p.1, 2 * button + u8::from(!down));
            }
            drop(p);
            klogln!("[hydrogen] mouse: button {} {}", button, if down { "down" } else { "up" });
        }
        Event::Wheel(w) => {
            if crate::display::active() {
                return crate::display::pointer(p.0, p.1, if w > 0 { 8 } else { 9 });
            }
            drop(p);
            klogln!("[hydrogen] mouse: wheel {}", w);
        }
    }
}
