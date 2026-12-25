//! On-demand IPv4. No packet polling before the first request. Each process
//! owns at most one outgoing TCP stream. No user pointers reach the device.
use crate::{
    arch::x86_64::space,
    drivers::net::{self, Link},
    sched,
    sync::IrqMutex,
    syscall::Error,
    time,
};
use alloc::{boxed::Box, vec, vec::Vec};
use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet},
    socket::{dhcpv4, dns, tcp},
    time::{Duration, Instant},
    wire::{DnsQueryType, EthernetAddress, IpAddress, IpCidr, Ipv4Address},
};
const LIMIT: usize = 8;
const CHUNK: usize = 4096;
const TIMEOUT: u64 = 6000;
static STACK: IrqMutex<Option<Box<Stack>>> = IrqMutex::new(None);
struct Stack {
    link: Link,
    iface: Interface,
    sockets: SocketSet<'static>,
    dhcp: SocketHandle,
    dns: SocketHandle,
    streams: Vec<(u64, SocketHandle)>,
    port: u16,
    enabled: bool,
    resolver: bool,
}
fn now() -> Instant {
    Instant::from_millis(time::uptime_ms() as i64)
}
pub fn init() {
    let Some(mut link) = net::start() else { return };
    let mut config = Config::new(EthernetAddress(link.mac).into());
    config.random_seed = time::tsc();
    let iface = Interface::new(config, &mut link, now());
    let mut sockets = SocketSet::new(vec![]);
    let dhcp = sockets.add(dhcpv4::Socket::new());
    let dns = sockets.add(dns::Socket::new(&[], vec![]));
    *STACK.lock() = Some(Box::new(Stack {
        link,
        iface,
        sockets,
        dhcp,
        dns,
        streams: Vec::new(),
        port: 49152 + (time::tsc() as u16 & 0x3fff),
        enabled: false,
        resolver: false,
    }));
}
impl Stack {
    fn poll(&mut self) {
        self.link.begin_poll();
        self.iface.poll(now(), &mut self.link, &mut self.sockets);
        let event = self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp).poll();
        let Some(event) = event else { return };
        self.iface.routes_mut().remove_default_ipv4_route();
        let servers = match event {
            dhcpv4::Event::Configured(c) => {
                self.iface.update_ip_addrs(|a| {
                    a.clear();
                    let _ = a.push(IpCidr::Ipv4(c.address));
                });
                if let Some(ip) = c.router {
                    let _ = self.iface.routes_mut().add_default_ipv4_route(ip);
                }
                c.dns_servers
                    .iter()
                    .copied()
                    .map(IpAddress::Ipv4)
                    .collect::<Vec<_>>()
            }
            dhcpv4::Event::Deconfigured => {
                self.iface.update_ip_addrs(|a| a.clear());
                for &(_, handle) in &self.streams {
                    self.sockets.get_mut::<tcp::Socket>(handle).abort()
                }
                Vec::new()
            }
        };
        self.resolver = !servers.is_empty();
        self.sockets
            .get_mut::<dns::Socket>(self.dns)
            .update_servers(&servers);
    }
    fn handle(&self, pid: u64) -> Result<SocketHandle, Error> {
        self.streams
            .iter()
            .find(|v| v.0 == pid)
            .map(|v| v.1)
            .ok_or(Error::BadHandle)
    }
    fn stream(&mut self, pid: u64) -> Result<&mut tcp::Socket<'static>, Error> {
        let h = self.handle(pid)?;
        Ok(self.sockets.get_mut(h))
    }
}
// Never hold the device lock while waiting for a peer or a retransmission timer.
fn with<T>(f: impl FnOnce(&mut Stack) -> Result<T, Error>) -> Result<T, Error> {
    let mut guard = STACK.lock();
    f(guard.as_deref_mut().ok_or(Error::NotFound)?)
}
fn maintenance() {
    loop {
        let delay = with(|s| {
            s.poll();
            // Keep DHCP renewals working without a busy loop on an idle desktop.
            Ok(if s.streams.is_empty() { 1000 } else { 10 })
        })
        .unwrap_or(1000);
        sched::sleep_ms(delay);
    }
}
fn until<T>(mut check: impl FnMut(&mut Stack) -> Result<Option<T>, Error>) -> Result<T, Error> {
    let start = time::uptime_ms();
    loop {
        if let Some(value) = with(|s| {
            s.poll();
            check(s)
        })? {
            return Ok(value);
        }
        if time::uptime_ms() - start >= TIMEOUT {
            return Err(Error::TimedOut);
        }
        sched::sleep_ms(1);
    }
}
fn configure() -> Result<Ipv4Address, Error> {
    let first = with(|s| Ok(!core::mem::replace(&mut s.enabled, true)))?;
    if first {
        sched::spawn("network", maintenance);
    }
    until(|s| Ok(s.iface.ipv4_addr()))
}
fn resolve(name: &str) -> Result<Ipv4Address, Error> {
    if name.is_empty()
        || name.len() > 253
        || !name.split('.').all(|p| {
            !p.is_empty()
                && p.len() <= 63
                && !p.starts_with('-')
                && !p.ends_with('-')
                && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(Error::BadArgs);
    }
    configure()?;
    let query = with(|s| {
        if !s.resolver {
            return Err(Error::NotFound);
        }
        s.sockets
            .get_mut::<dns::Socket>(s.dns)
            .start_query(s.iface.context(), name, DnsQueryType::A)
            .map_err(|_| Error::Busy)
    })?;
    let result = until(|s| {
        match s
            .sockets
            .get_mut::<dns::Socket>(s.dns)
            .get_query_result(query)
        {
            Ok(addrs) => addrs
                .first()
                .map(|&IpAddress::Ipv4(ip)| Some(ip))
                .ok_or(Error::NotFound),
            Err(dns::GetQueryResultError::Pending) => Ok(None),
            Err(dns::GetQueryResultError::Failed) => Err(Error::NotFound),
        }
    });
    if matches!(result, Err(Error::TimedOut)) {
        with(|s| {
            s.sockets.get_mut::<dns::Socket>(s.dns).cancel_query(query);
            Ok(())
        })?;
    }
    result
}
fn connect(pid: u64, ip: Ipv4Address, port: u16) -> Result<i64, Error> {
    if port == 0 || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return Err(Error::BadArgs);
    }
    configure()?;
    with(|s| {
        if s.streams.len() >= LIMIT || s.handle(pid).is_ok() {
            return Err(Error::Busy);
        }
        let buf = || tcp::SocketBuffer::new(vec![0; 8192]);
        let mut sock = tcp::Socket::new(buf(), buf());
        sock.set_timeout(Some(Duration::from_secs(12)));
        s.port = s.port.wrapping_add(1).max(49152);
        sock.connect(s.iface.context(), (ip, port), s.port)
            .map_err(|_| Error::Connection)?;
        let h = s.sockets.add(sock);
        s.streams.push((pid, h));
        Ok(())
    })?;
    let result = until(|s| {
        let sock = s.stream(pid)?;
        if !sock.is_open() {
            return Err(Error::Connection);
        }
        Ok(sock.may_send().then_some(0))
    });
    if result.is_err() {
        release(pid)
    }
    result
}
pub fn release(pid: u64) {
    let _ = with(|s| {
        if let Some(i) = s.streams.iter().position(|v| v.0 == pid) {
            let (_, h) = s.streams.swap_remove(i);
            s.sockets.get_mut::<tcp::Socket>(h).abort();
            s.poll();
            s.sockets.remove(h);
        }
        Ok(())
    });
}
pub fn call(n: u64, a: [u64; 6]) -> Result<i64, Error> {
    let pid = sched::current_id();
    let (addr, len) = (a[0], a[1] as usize);
    match n {
        26 => Ok(u32::from(configure()?) as i64),
        27 => {
            if len > 253 {
                return Err(Error::TooLong);
            }
            let mut name = [0; 253];
            space::copy_from_user(addr, &mut name[..len]).ok_or(Error::BadAddress)?;
            let host = core::str::from_utf8(&name[..len]).map_err(|_| Error::BadArgs)?;
            Ok(u32::from(resolve(host)?) as i64)
        }
        28 => connect(
            pid,
            Ipv4Address::from(u32::try_from(addr).map_err(|_| Error::BadArgs)?),
            u16::try_from(len).map_err(|_| Error::BadArgs)?,
        ),
        29 | 30 => {
            if len > CHUNK {
                return Err(Error::TooLong);
            }
            with(|s| s.handle(pid))?;
            if len == 0 {
                return Ok(0);
            }
            let mut bytes = Vec::new();
            if n == 29 {
                bytes = vec![0; len];
                space::copy_from_user(addr, &mut bytes).ok_or(Error::BadAddress)?;
            }
            until(|s| {
                let sock = s.stream(pid)?;
                if n == 29 {
                    if !sock.may_send() {
                        return Err(Error::Connection);
                    }
                    if !sock.can_send() {
                        return Ok(None);
                    }
                    let sent = sock.send_slice(&bytes).map_err(|_| Error::Connection)?;
                    s.poll();
                    Ok(Some(sent as i64))
                } else {
                    if !sock.can_recv() {
                        if sock.may_recv() {
                            return Ok(None);
                        }
                        return if sock.state() == tcp::State::CloseWait {
                            Ok(Some(0))
                        } else {
                            Err(Error::Connection)
                        };
                    }
                    // The receive buffer is a ring: only the part up to its end is handed out,
                    // the rest comes with the next call. Taking more than that panics.
                    let got = sock.recv(|data| {
                        let part = &data[..data.len().min(len)];
                        match space::copy_to_user(addr, part) {
                            Some(()) => (part.len(), Ok(part.len())),
                            None => (0, Err(Error::BadAddress)), // nothing is lost
                        }
                    }).map_err(|_| Error::Connection)??;
                    Ok(Some(got as i64))
                }
            })
        }
        31 => {
            with(|s| {
                s.stream(pid)?.close();
                Ok(())
            })?;
            let r = until(|s| {
                Ok(matches!(
                    s.stream(pid)?.state(),
                    tcp::State::Closed | tcp::State::TimeWait
                )
                .then_some(0))
            });
            release(pid);
            r
        }
        _ => Err(Error::NoSuchCall),
    }
}
