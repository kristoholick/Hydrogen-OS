//! One Ethernet link. RX copies once into a reusable buffer so the DMA
//! descriptor is returned immediately. TX builds the frame directly in DMA.
mod e1000;
mod realtek;
mod virtio;
use super::{dma::Page, pci};
use alloc::{vec, vec::Vec};
use smoltcp::{phy, time::Instant};

type Error = &'static str;
const N: usize = 16;
const MTU: usize = 1514;
fn buffers() -> Result<Vec<Page>, Error> {
    (0..N)
        .map(|_| Page::new(false).ok_or("no packet pages"))
        .collect()
}
fn check_mac(mac: [u8; 6]) -> Result<(), Error> {
    if mac[0] & 1 != 0 || mac == [0; 6] {
        Err("invalid MAC")
    } else {
        Ok(())
    }
}

enum Card {
    Virtio(virtio::Virtio),
    Intel(e1000::Intel),
    Realtek(realtek::Realtek),
}
pub struct Link {
    pub mac: [u8; 6],
    card: Card,
    rx: Vec<u8>,
    budget: u8,
    pub received: u64,
    pub sent: u64,
}

pub fn start() -> Option<Link> {
    let devices = pci::devices();
    for name in ["virtio-net", "e1000", "rtl8168", "rtl8139"] {
        for d in &devices {
            let result = match (name, d.vendor, d.id) {
                ("virtio-net", 0x1af4, 0x1041 | 0x1000) => {
                    pci::take(d, name, virtio::Virtio::start).map(|(c, m)| (Card::Virtio(c), m))
                }
                ("e1000", 0x8086, 0x100e) => {
                    pci::take(d, name, e1000::Intel::start).map(|(c, m)| (Card::Intel(c), m))
                }
                ("rtl8168", 0x10ec, 0x8168) | ("rtl8139", 0x10ec, 0x8139) => {
                    pci::take(d, name, realtek::Realtek::start).map(|(c, m)| (Card::Realtek(c), m))
                }
                _ => continue,
            };
            match result {
                Ok((card, mac)) => {
                    crate::kprintln!("[hydrogen] net: {} at {} MAC {:02x?}", name, d.at, mac);
                    return Some(Link {
                        mac,
                        card,
                        rx: vec![0; MTU],
                        budget: 0,
                        received: 0,
                        sent: 0,
                    });
                }
                Err(e) => {
                    crate::kprintln!("[hydrogen] net: {} at {} unavailable: {}", name, d.at, e)
                }
            }
        }
    }
    None
}
impl Link {
    pub fn begin_poll(&mut self) {
        self.budget = N as u8
    }
    fn ready(&mut self) -> bool {
        match &mut self.card {
            Card::Virtio(c) => c.ready(),
            Card::Intel(c) => c.ready(),
            Card::Realtek(c) => c.ready(),
        }
    }
}
pub struct Rx<'a>(&'a [u8]);
pub struct Tx<'a>(&'a mut Card, &'a mut u64);
impl phy::RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(self.0)
    }
}
impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        assert!(len <= MTU);
        *self.1 += 1;
        match self.0 {
            Card::Virtio(c) => c.send(len, f),
            Card::Intel(c) => c.send(len, f),
            Card::Realtek(c) => c.send(len, f),
        }
    }
}
impl phy::Device for Link {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;
    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        if self.budget == 0 || !self.ready() {
            return None;
        }
        self.budget -= 1;
        let n = match &mut self.card {
            Card::Virtio(c) => c.receive(&mut self.rx),
            Card::Intel(c) => c.receive(&mut self.rx),
            Card::Realtek(c) => c.receive(&mut self.rx),
        }?;
        self.received += 1;
        Some((Rx(&self.rx[..n]), Tx(&mut self.card, &mut self.sent)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        if !self.ready() {
            return None;
        }
        Some(Tx(&mut self.card, &mut self.sent))
    }
    fn capabilities(&self) -> phy::DeviceCapabilities {
        let mut caps = phy::DeviceCapabilities::default();
        caps.medium = phy::Medium::Ethernet;
        caps.max_transmission_unit = MTU;
        caps.max_burst_size = Some(N);
        caps
    }
}
