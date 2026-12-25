//! Says hello five times, taking turns with hello-b.
#![no_std]
#![no_main]

use libhydrogen::{sleep_ms, tell};

libhydrogen::entry!(main);

fn main() -> i32 {
    for i in 1..=5 {
        tell!("A{i}");
        sleep_ms(20);
    }
    0
}
