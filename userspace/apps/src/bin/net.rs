//! Hydrogen's basic network client. HTTP is plaintext and intended for tests.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{format, string::String, vec::Vec};
use core::net::Ipv4Addr;
use libhydrogen::{
    net::{self, TcpStream},
    screenln, sys, uptime_ms,
};
libhydrogen::entry!(main);

fn get(host: &str, path: &str) -> Result<(), i64> {
    if !path.starts_with('/') || !path.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(sys::BAD_ARGS);
    }
    let ip = match host.parse::<Ipv4Addr>() {
        Ok(ip) => ip,
        Err(_) => net::lookup(host)?,
    };
    screenln!("Host {} -> {}", host, ip);
    let mut tcp = TcpStream::connect(ip, 80)?;
    tcp.write_all(
        format!("GET {path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
    )?;
    let start = uptime_ms();
    let mut bytes = Vec::new();
    let mut buf = [0; 2048];
    loop {
        if uptime_ms() - start > 15000 {
            return Err(-21);
        }
        let n = tcp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > 65536 {
            return Err(sys::TOO_LONG);
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    tcp.close()?;
    if !bytes.starts_with(b"HTTP/1.") || !bytes.windows(4).any(|s| s == b"\r\n\r\n") {
        return Err(-22);
    }
    // Limit terminal output and never pass through remote control characters.
    for line in String::from_utf8_lossy(&bytes[..bytes.len().min(2048)])
        .lines()
        .take(20)
    {
        let safe: String = line.chars().filter(|c| !c.is_control()).collect();
        screenln!("{}", safe);
    }
    screenln!("Received {} bytes", bytes.len());
    Ok(())
}
fn run() -> Result<(), i64> {
    let args: Vec<_> = libhydrogen::args().skip(1).collect();
    match args.as_slice() {
        [] | ["status"] => screenln!("DHCP address {}", net::address()?),
        ["dns", host] => screenln!("DNS {} -> {}", host, net::lookup(host)?),
        ["get", host] => get(host, "/")?,
        ["get", host, path] => get(host, path)?,
        _ => return Err(sys::BAD_ARGS),
    }
    Ok(())
}
fn main() -> i32 {
    if let Err(code) = run() {
        let reason = match code {
            sys::BAD_ARGS => "usage: net | net dns HOST | net get HOST [/path]",
            sys::NO_SUCH_CALL => "networking unavailable in this build",
            sys::NOT_FOUND => "no adapter or DNS answer",
            sys::TOO_LONG => "response or name too large",
            -21 => "timed out",
            -22 => "connection or HTTP error",
            _ => "request failed",
        };
        screenln!("net: {}", reason);
        return 1;
    }
    0
}
