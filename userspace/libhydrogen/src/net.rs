//! IPv4 client calls. Each process may hold one TCP stream. The kernel
//! reclaims it on exit, including when an application panics.
use crate::sys;
use core::net::Ipv4Addr;
fn result(n: i64) -> Result<usize, i64> {
    if n < 0 { Err(n) } else { Ok(n as usize) }
}
pub fn address() -> Result<Ipv4Addr, i64> {
    result(sys::plain(26, 0, 0)).map(|ip| Ipv4Addr::from(ip as u32))
}
pub fn lookup(host: &str) -> Result<Ipv4Addr, i64> {
    result(sys::plain(27, host.as_ptr() as u64, host.len() as u64))
        .map(|ip| Ipv4Addr::from(ip as u32))
}
pub struct TcpStream {
    open: bool,
}
impl TcpStream {
    pub fn connect(ip: Ipv4Addr, port: u16) -> Result<Self, i64> {
        result(sys::plain(28, u32::from(ip) as u64, port as u64))?;
        Ok(Self { open: true })
    }
    pub fn write_all(&mut self, mut data: &[u8]) -> Result<(), i64> {
        while !data.is_empty() {
            let n = result(sys::plain(
                29,
                data.as_ptr() as u64,
                data.len().min(4096) as u64,
            ))?;
            if n == 0 {
                return Err(-22);
            }
            data = &data[n..];
        }
        Ok(())
    }
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, i64> {
        // SAFETY: the writable buffer remains exclusively borrowed until return.
        result(unsafe { sys::call(30, buf.as_mut_ptr() as u64, buf.len().min(4096) as u64) })
    }
    pub fn close(mut self) -> Result<(), i64> {
        self.open = false;
        result(sys::plain(31, 0, 0)).map(|_| ())
    }
}
impl Drop for TcpStream {
    fn drop(&mut self) {
        if self.open {
            sys::plain(31, 0, 0);
        }
    }
}
