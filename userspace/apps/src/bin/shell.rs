//! The shell (Phase 5.6): reads commands typed on the keyboard and answers on the screen.
//!
//! Built in: help, ls, cat, echo, cd, pwd, ps, uptime, clear, exit. Any other word runs the
//! program of that name in /boot/apps (or at a path, if it contains `/`) with the other words
//! as its arguments. "Double quotes" keep spaces inside one word.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use libhydrogen::console::{self, LINE_MAX};
use libhydrogen::fs::{self, Kind};
use libhydrogen::process::{self, Status};
use libhydrogen::{println, screen, screenln, sleep_ms, sys, uptime_ms};

libhydrogen::entry!(main);

const APPS: &str = "/boot/apps";

const HELP: &[(&str, &str)] = &[
    ("help", "this list"),
    ("ls [folder ...]", "what is in a folder"),
    ("cat file ...", "show files"),
    ("echo words ...", "show the words"),
    ("cd [folder]", "go to a folder (/ if none given)"),
    ("pwd", "the folder you are in"),
    ("ps", "the programs running now"),
    ("uptime", "time since start"),
    ("clear", "empty the screen"),
    ("exit", "leave the shell (back to the desktop, or a new shell)"),
    ("name args ...", "run the program /boot/apps/name"),
];

fn main() -> i32 {
    screenln!("Hydrogen shell. Type help to see the commands.");
    let mut cwd = String::from("/");
    let mut buf = [0u8; LINE_MAX];
    loop {
        screen!("{}> ", cwd);
        // Busy while a program left running in the background reads: wait, without a new prompt.
        let line = loop {
            match console::read_line(&mut buf) {
                Ok(l) => break String::from(l),
                Err(e) => println!("shell: cannot read a line ({})", e),
            }
            sleep_ms(500);
        };
        println!("shell: command {:?}", line);
        let words = match split(&line) {
            Ok(w) => w,
            Err(why) => {
                screenln!("{}", why);
                continue;
            }
        };
        let Some((cmd, args)) = words.split_first() else { continue };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match cmd.as_str() {
            "help" => help(),
            "pwd" => screenln!("{}", cwd),
            "cd" => cd(&mut cwd, &args),
            "ls" => ls(&cwd, &args),
            "cat" => cat(&cwd, &args),
            "echo" => screenln!("{}", args.join(" ")),
            "ps" => ps(),
            "uptime" => uptime(),
            "clear" => console::clear(),
            "exit" => {
                screenln!("bye");
                return 0;
            }
            _ => run(&cwd, cmd, &args),
        }
    }
}

/// Words separated by spaces; "double quotes" keep spaces (and allow empty words).
fn split(line: &str) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_with(String::new);
            }
            ' ' if !quoted => words.extend(word.take()),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    if quoted {
        return Err("missing closing \"");
    }
    words.extend(word);
    Ok(words)
}

/// An absolute path from `arg`, relative to `cwd` unless it starts with `/`; `.` and `..` are
/// worked out here (the kernel takes only plain absolute paths).
fn resolve(cwd: &str, arg: &str) -> String {
    let mut parts: Vec<&str> = if arg.starts_with('/') { Vec::new() } else { cwd.split('/').filter(|p| !p.is_empty()).collect() };
    for p in arg.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Words for the kernel's error numbers.
fn why(e: i64) -> &'static str {
    match e {
        sys::NOT_FOUND => "not found",
        sys::NOT_A_DIR => "not a folder",
        sys::IS_A_DIR => "is a folder",
        sys::BAD_PATH => "not a valid path",
        sys::BAD_FILE => "not a program",
        sys::TOO_MANY => "too many programs running",
        sys::NO_MEMORY => "not enough memory",
        sys::TOO_LONG => "too long",
        sys::BAD_ARGS => "bad arguments",
        sys::NOT_ALLOWED => "not allowed",
        sys::IO => "disk read error",
        _ => "failed",
    }
}

fn help() {
    screenln!("Commands:");
    for (cmd, what) in HELP {
        screenln!("  {:<16} {}", cmd, what);
    }
    if let Ok(apps) = fs::list(APPS) {
        let names: Vec<&str> = apps.iter().map(|e| e.name.as_str()).collect();
        screenln!("Programs: {}", names.join(" "));
    }
}

fn cd(cwd: &mut String, args: &[&str]) {
    let target = resolve(cwd, args.first().copied().unwrap_or("/"));
    match fs::info(&target) {
        Ok(i) if i.kind == Kind::Dir => *cwd = target,
        Ok(_) => screenln!("cd: {}: not a folder", target),
        Err(e) => screenln!("cd: {}: {}", target, why(e)),
    }
}

fn ls(cwd: &str, args: &[&str]) {
    if args.is_empty() {
        return show_folder(&resolve(cwd, "."));
    }
    for a in args {
        let target = resolve(cwd, a);
        if args.len() > 1 {
            screenln!("{}:", target);
        }
        show_folder(&target);
    }
}

fn show_folder(target: &str) {
    match fs::info(target) {
        Ok(i) if i.kind == Kind::File => screenln!("{}  {} bytes", target, i.size),
        Ok(_) => match fs::list(target) {
            Ok(entries) if entries.is_empty() => screenln!("(empty)"),
            Ok(entries) => {
                for e in entries {
                    match e.kind {
                        Kind::Dir => screenln!("  {}/", e.name),
                        Kind::File => screenln!("  {:<24} {:>8} bytes", e.name, e.size),
                    }
                }
            }
            Err(e) => screenln!("ls: {}: {}", target, why(e)),
        },
        Err(e) => screenln!("ls: {}: {}", target, why(e)),
    }
}

fn cat(cwd: &str, args: &[&str]) {
    if args.is_empty() {
        screenln!("cat: which file?");
    }
    for a in args {
        let path = resolve(cwd, a);
        if let Err(e) = show_file(&path) {
            screenln!("cat: {}: {}", path, why(e));
        }
    }
}

/// A disk file can be larger than the program's heap. Keep at most three trailing bytes
/// between reads so a UTF-8 character split across two reads is still printed once.
fn show_file(path: &str) -> Result<(), i64> {
    let mut file = fs::File::open(path, fs::READ)?;
    let mut buf = [0; 4096];
    let mut pending = 0;
    let mut newline = true;
    loop {
        let n = file.read(&mut buf[pending..])?;
        let end = pending + n;
        let mut cut = end;
        if n != 0 {
            newline = buf[end - 1] == b'\n';
            let mut at = 0;
            while let Err(error) = core::str::from_utf8(&buf[at..end]) {
                at += error.valid_up_to();
                match error.error_len() {
                    Some(len) => at += len,
                    None => {
                        cut = at;
                        break;
                    }
                }
            }
        }
        show(&String::from_utf8_lossy(&buf[..cut]));
        if n == 0 {
            break;
        }
        buf.copy_within(cut..end, 0);
        pending = end - cut;
    }
    if !newline {
        screenln!();
    }
    Ok(())
}

/// Long text in pieces the screen call takes (at most 4096 bytes, cut between characters).
fn show(mut text: &str) {
    while !text.is_empty() {
        let mut end = text.len().min(4096);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let _ = console::write(&text[..end]);
        text = &text[end..];
    }
}

fn ps() {
    match process::list() {
        Ok(list) => {
            screenln!("  {:>5} {:>6}  {}", "PID", "PARENT", "NAME");
            for p in list {
                let parent = p.parent.map_or(String::from("-"), |n| format!("{}", n));
                screenln!("  {:>5} {:>6}  {}", p.pid, parent, p.name);
            }
        }
        Err(e) => screenln!("ps: {}", why(e)),
    }
}

fn uptime() {
    let ms = uptime_ms();
    let s = ms / 1000;
    screenln!("up {} min {}.{:02} s", s / 60, s % 60, (ms % 1000) / 10);
}

fn run(cwd: &str, cmd: &str, args: &[&str]) {
    if cmd.is_empty() {
        return screenln!("no such command or program: \"\"");
    }
    let path = if cmd.contains('/') { resolve(cwd, cmd) } else { format!("{}/{}", APPS, cmd) };
    match process::spawn(&path, args).and_then(process::wait) {
        Ok(Status::Exited(0)) => {}
        Ok(Status::Exited(code)) => screenln!("{}: ended with code {}", cmd, code),
        Ok(Status::Killed) => screenln!("{}: stopped by the kernel (it did something not allowed)", cmd),
        Ok(Status::Closed) => screenln!("{}: closed with Ctrl+Alt+Esc", cmd),
        Err(sys::NOT_FOUND) if !cmd.contains('/') => screenln!("no such command or program: {}", cmd),
        Err(e) => screenln!("{}: {}", cmd, why(e)),
    }
}
