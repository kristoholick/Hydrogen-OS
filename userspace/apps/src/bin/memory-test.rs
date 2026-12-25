//! Checks extra memory for programs (Phase 5.1): the raw system calls, the heap behind `Vec` and
//! friends, the limit, and that pages given back are really gone.
//!
//! Argument 0: everything that must work; exit code 0 = all fine, otherwise the failed check.
//! 1: use a page after giving it back (must be killed). 2: run code from the heap (must be killed).
//! 3: take memory until refused and hold it a while; exit 0 = refused because the machine ran
//! low, 1 = refused at the per-program limit.
//! 4: take memory until refused and hold it until `/tmp/release` exists.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::format;
use libhydrogen::memory::{self, PAGE};
use libhydrogen::{arg, getpid, println, sleep_ms, sys, tell};

libhydrogen::entry!(main);

/// Raw tests use the upper half of the region, far away from the heap at its start.
const TOP: u64 = memory::START + (512 << 20);
const MIB: u64 = 1 << 20;

fn main() -> i32 {
    let result = match arg() {
        0 => raw().and_then(|_| heap()).and_then(|_| limit()).and_then(|_| private()),
        1 => use_after_unmap(),
        2 => run_from_heap(),
        3 => return hold_until_refused(),
        4 => return hold_until_released(),
        _ => Err(98),
    };
    match result {
        Ok(()) => {
            tell!("program memory is fine");
            0
        }
        Err(check) => {
            tell!("FAILED check {}", check);
            check
        }
    }
}

fn check(ok: bool, number: i32) -> Result<(), i32> {
    if ok { Ok(()) } else { Err(number) }
}

fn read(addr: u64) -> u64 {
    // SAFETY: only called on pages this program mapped (or, in the kill tests, on purpose not).
    unsafe { (addr as *const u64).read_volatile() }
}

fn write(addr: u64, value: u64) {
    // SAFETY: as in `read`.
    unsafe { (addr as *mut u64).write_volatile(value) }
}

/// The system calls themselves, including every kind of bad argument.
fn raw() -> Result<(), i32> {
    check(memory::in_use() == 0, 1)?;
    check(memory::map(TOP, 4).is_ok(), 2)?;
    check((TOP..TOP + 4 * PAGE).step_by(8).all(|a| read(a) == 0), 3)?; // fresh pages are zeroed
    (TOP..TOP + 4 * PAGE).step_by(8).for_each(|a| write(a, a ^ 0x5a5a));
    check((TOP..TOP + 4 * PAGE).step_by(8).all(|a| read(a) == a ^ 0x5a5a), 4)?;
    check(memory::in_use() == 4 * PAGE, 5)?;

    // All or nothing: overlapping an existing page maps nothing at all.
    check(memory::map(TOP, 4) == Err(sys::BAD_ADDRESS), 6)?;
    check(memory::map(TOP + 3 * PAGE, 2) == Err(sys::BAD_ADDRESS), 7)?;
    check(memory::unmap(TOP + 4 * PAGE, 1) == Err(sys::BAD_ADDRESS), 8)?;
    check(memory::map(TOP - PAGE, 2) == Err(sys::BAD_ADDRESS), 9)?; // overlaps at its end
    check(memory::unmap(TOP - PAGE, 1) == Err(sys::BAD_ADDRESS) && memory::in_use() == 4 * PAGE, 49)?;

    let local = 0u64;
    let stack = &raw const local as u64 & !(PAGE - 1);
    let bad = [
        (TOP + 1, 1),                                  // not page-aligned
        (0x40_0000, 1),                                // the program's own code
        (memory::START - PAGE, 1),                     // just below the region
        (memory::END - PAGE, 2),                       // runs off its end
        (memory::END, 1),                              // just above
        (stack, 1),                                    // the stack
        (0xffff_ffff_8000_0000, 1),                    // the kernel
        (u64::MAX & !(PAGE - 1), 1),                   // wraps around
        (TOP + 8 * PAGE, u64::MAX),                    // size overflows
        (TOP + 8 * PAGE, 1 << 52),                     // address overflows
        (TOP + 8 * PAGE, (memory::END - TOP) / PAGE),  // beyond the region
    ];
    for (i, &(addr, pages)) in bad.iter().enumerate() {
        check(memory::map(addr, pages) == Err(sys::BAD_ADDRESS), 10 + i as i32)?;
        check(memory::unmap(addr, pages) == Err(sys::BAD_ADDRESS), 30 + i as i32)?;
    }
    check(memory::map(TOP + 8 * PAGE, 0).is_ok() && memory::in_use() == 4 * PAGE, 41)?;

    // Giving back: a range with a hole is refused as a whole.
    check(memory::unmap(TOP, 5) == Err(sys::BAD_ADDRESS), 42)?;
    check((TOP..TOP + 4 * PAGE).step_by(8).all(|a| read(a) == a ^ 0x5a5a), 43)?;
    check(memory::unmap(TOP + PAGE, 1).is_ok() && memory::in_use() == 3 * PAGE, 44)?;
    check(memory::unmap(TOP, 4) == Err(sys::BAD_ADDRESS), 45)?;
    check(memory::unmap(TOP, 1).is_ok() && memory::unmap(TOP + 2 * PAGE, 2).is_ok(), 46)?;
    check(memory::in_use() == 0, 47)?;
    // The page can be had again, and it is fresh.
    check(memory::map(TOP, 1).is_ok() && read(TOP + 8) == 0 && memory::unmap(TOP, 1).is_ok(), 48)?;
    println!("raw memory calls answer correctly");
    Ok(())
}

/// `Vec`, `String`, `BTreeMap`; big blocks go back to the kernel when dropped.
fn heap() -> Result<(), i32> {
    let mut big: Vec<u64> = (0..MIB).map(|i| i * 3).collect(); // 8 MiB
    check(big.iter().sum::<u64>() == 3 * MIB * (MIB - 1) / 2, 50)?;
    check(memory::in_use() >= 8 * MIB, 51)?;
    big.reverse();
    check(big[0] == 3 * (MIB - 1), 52)?;
    let before = memory::in_use();
    drop(big);
    check(before - memory::in_use() >= 8 * MIB, 53)?;

    let mut map = BTreeMap::new();
    for i in 0..10_000u32 {
        map.insert(i, format!("entry number {i}"));
    }
    check(map.len() == 10_000 && map[&4321] == "entry number 4321", 54)?;
    let mut text = String::new();
    for (_, v) in map.iter().take(1000) {
        text.push_str(v); // grows step by step: many moves to bigger blocks
    }
    check(text.starts_with("entry number 0entry number 1") && text.len() > 15_000, 55)?;
    drop(map);
    drop(text);

    let mut grow = Vec::new();
    for i in 0..300_000u64 {
        grow.push(i);
    }
    check(grow[299_999] == 299_999, 56)?;
    drop(grow);
    check(memory::in_use() < 2 * MIB, 57)?; // only the pages for small blocks are kept
    println!("heap works: Vec, String, BTreeMap; big blocks went back ({} KiB kept)", memory::in_use() / 1024);
    Ok(())
}

/// Take 1 MiB after the other until the kernel refuses; then give it all back.
fn limit() -> Result<(), i32> {
    let start = memory::in_use();
    let (got, err) = take_until_refused(0);
    check(err == sys::OVER_LIMIT || err == sys::NO_MEMORY, 60)?;
    check(memory::in_use() == start + got * MIB && start + got * MIB <= memory::LIMIT, 61)?;
    check((0..got).all(|i| read(TOP + i * MIB) == i + 1), 62)?;
    check(memory::unmap(TOP, got * MIB / PAGE).is_ok() && memory::in_use() == start, 63)?;
    let why = if err == sys::OVER_LIMIT { "limit for one program" } else { "machine low on memory" };
    println!("got {} MiB, then the kernel said no ({})", got, why);
    Ok(())
}

/// Starting with `got` MiB already taken at `TOP`.
fn take_until_refused(mut got: u64) -> (u64, i64) {
    loop {
        match memory::map(TOP + got * MIB, MIB / PAGE) {
            Ok(()) => {
                write(TOP + got * MIB, got + 1);
                got += 1;
            }
            Err(e) => return (got, e),
        }
    }
}

/// Two copies run at once; their heaps sit at the same addresses but must stay apart.
fn private() -> Result<(), i32> {
    let me = getpid();
    let mine: Vec<u64> = (0..256 * 1024).map(|_| me).collect();
    sleep_ms(50);
    check(mine.iter().all(|&v| v == me), 70)?;
    Ok(())
}

fn use_after_unmap() -> Result<(), i32> {
    check(memory::map(TOP, 1).is_ok(), 80)?;
    write(TOP, 1);
    check(memory::unmap(TOP, 1).is_ok(), 81)?;
    read(TOP); // must end the program
    Err(82)
}

fn run_from_heap() -> Result<(), i32> {
    check(memory::map(TOP, 1).is_ok(), 90)?;
    write(TOP, 0xc3); // `ret`
    // SAFETY: deliberately wrong: the page is not executable and running it must end the program.
    let f: extern "C" fn() = unsafe { core::mem::transmute(TOP as *const u8) };
    f();
    Err(91)
}

fn hold_until_released() -> i32 {
    take_until_refused(0);
    while libhydrogen::fs::info("/tmp/release").is_err() {
        sleep_ms(10);
    }
    0
}

fn hold_until_refused() -> i32 {
    // One big request first: it takes several timer ticks, so the copies ask at the same time.
    let big = memory::map(TOP, memory::LIMIT / PAGE).is_ok();
    let (mut got, mut err) = take_until_refused(if big { memory::LIMIT / MIB } else { 0 });
    // Memory promised to the others may have been only promised: try again a few times, so
    // that together the copies fill the machine up to the kernel's reserve.
    let mut idle = 0;
    while err == sys::NO_MEMORY && idle < 25 {
        sleep_ms(20);
        let before = got;
        (got, err) = take_until_refused(got);
        idle = if got == before { idle + 1 } else { 0 };
    }
    sleep_ms(300); // all copies hold their memory at the same time
    let back = memory::unmap(TOP, got * MIB / PAGE).is_ok() || got == 0;
    match (err, back) {
        (sys::NO_MEMORY, true) => 0,
        (sys::OVER_LIMIT, true) => 1,
        _ => 2,
    }
}
