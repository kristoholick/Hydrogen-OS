//! A quiet 500 Hz triangle with short fades to test both channels.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::vec;
use libhydrogen::{play_pcm, screenln};
libhydrogen::entry!(main);
fn main() -> i32 {
    let mut samples = vec![[0i16; 2]; 9600];
    for (i, frame) in samples.iter_mut().enumerate() {
        let x = (i % 96) as i32;
        let level = ((x - 48).abs() - 24) * 128;
        let envelope = i.min(9599 - i).min(480) as i32;
        *frame = [(level * envelope / 480) as i16; 2];
    }
    match play_pcm(&samples) {
        Ok(()) => {
            screenln!("tone: played 500 Hz stereo");
            0
        }
        Err(e) => {
            screenln!("tone: audio unavailable ({})", e);
            1
        }
    }
}
