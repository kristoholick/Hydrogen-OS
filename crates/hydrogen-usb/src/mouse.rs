//! Boot mouse reports: a byte of buttons, then x and y movement (signed), often a wheel byte.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// Right and down are positive.
    Move { dx: i8, dy: i8 },
    /// 1 = left, 2 = right, 3 = middle.
    Button { button: u8, down: bool },
    /// Positive = away from the user.
    Wheel(i8),
}

/// Remembers which buttons are down, to report only changes.
#[derive(Default)]
pub struct Mouse {
    buttons: u8,
}

impl Mouse {
    /// Call `event` for everything this report says happened. Reports under 3 bytes are ignored.
    pub fn report(&mut self, r: &[u8], mut event: impl FnMut(Event)) {
        let [buttons, dx, dy, rest @ ..] = r else { return };
        let buttons = buttons & 7;
        for b in 0..3 {
            let bit = 1 << b;
            if (buttons ^ self.buttons) & bit != 0 {
                event(Event::Button { button: b + 1, down: buttons & bit != 0 });
            }
        }
        self.buttons = buttons;
        if *dx != 0 || *dy != 0 {
            event(Event::Move { dx: *dx as i8, dy: *dy as i8 });
        }
        if let Some(&w) = rest.first()
            && w != 0
        {
            event(Event::Wheel(w as i8));
        }
    }
}
