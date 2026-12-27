//! USB 3 host controllers (xHCI): enough to find the devices on the root ports and run boot-protocol
//! keyboards and mice. Rings, descriptors and key decoding live in `hydrogen_usb`; this file moves bytes
//! between them and the controller.
//!
//! One kernel thread looks after all controllers. An interrupt wakes it as soon as there is
//! something to do. It also looks every 10 ms by itself, for controllers whose interrupts do not
//! arrive.
//! Also handles single-report HID gamepads. Hubs and slot reclamation remain future work.

use super::pci;
use crate::arch::x86_64::idt::USB_VECTOR;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use crate::mm::{pmm, vmm};
use crate::sync::IrqMutex;
use crate::{klogln, kprintln, sched, time};
use alloc::collections::VecDeque;
use alloc::boxed::Box;
use hydrogen_usb::gamepad::Pad;
use alloc::vec::Vec;
use hydrogen_pci::{Address, Device};
use hydrogen_usb::desc::{self, BootInterface, Kind};
use hydrogen_usb::keyboard::Keyboard;
use hydrogen_usb::mouse::Mouse;
use hydrogen_usb::port::{self, CHANGES, CONNECTED, ENABLED, RESET as PORT_RESET, RESET_DONE};
use hydrogen_usb::ring::{self, Consumer, Producer, Request, Trb};
use hydrogen_usb::Speed;

const PAGE: usize = 4096;

/// One zeroed 4 KiB page the controller may read and write.
struct Dma {
    phys: u64,
    virt: *mut u8,
}

impl Dma {
    fn new(below_4g: bool) -> Option<Self> {
        let phys = pmm::alloc_frame()?.as_u64();
        if below_4g && phys >= 1 << 32 {
            pmm::free_frame(x86_64::PhysAddr::new(phys));
            return None; // a 32-bit-only controller cannot reach it
        }
        let virt = (vmm::hhdm() + phys) as *mut u8;
        // SAFETY: a fresh frame, exclusively ours, reachable through the direct map.
        unsafe { core::ptr::write_bytes(virt, 0, PAGE) };
        Some(Dma { phys, virt })
    }

    fn write32(&self, offset: usize, v: u32) {
        assert!(offset + 4 <= PAGE);
        // SAFETY: inside our page; the controller only reads it when told to.
        unsafe { (self.virt.add(offset) as *mut u32).write_volatile(v) }
    }

    fn read32(&self, offset: usize) -> u32 {
        assert!(offset + 4 <= PAGE);
        // SAFETY: inside our page (the controller may write it: volatile).
        unsafe { (self.virt.add(offset) as *const u32).read_volatile() }
    }

    fn write64(&self, offset: usize, v: u64) {
        self.write32(offset, v as u32);
        self.write32(offset + 4, (v >> 32) as u32);
    }

    fn put_trb(&self, index: usize, t: Trb) {
        let o = index * 16;
        self.write64(o, t.parameter);
        self.write32(o + 8, t.status);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
        self.write32(o + 12, t.control); // holds the cycle bit: written last
    }

    fn get_trb(&self, index: usize) -> Trb {
        let o = index * 16;
        let control = self.read32(o + 12);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Acquire);
        Trb { parameter: self.read32(o) as u64 | (self.read32(o + 4) as u64) << 32, status: self.read32(o + 8), control }
    }

    fn bytes(&self, len: usize) -> Vec<u8> {
        (0..len.min(PAGE)).map(|i| (self.read32(i & !3) >> ((i & 3) * 8)) as u8).collect()
    }
}

struct Ring {
    page: Dma,
    producer: Producer,
}

impl Ring {
    fn new(below_4g: bool) -> Option<Self> {
        let page = Dma::new(below_4g)?;
        Some(Ring { producer: Producer::new(page.phys), page })
    }
    /// Place a TRB; returns its bus address.
    fn push(&mut self, t: Trb) -> u64 {
        let (address, writes, n) = self.producer.push(t);
        // the link (if any) first, so the controller never follows a half-written ring
        for &(at, trb) in writes[..n].iter().rev() {
            self.page.put_trb(at, trb);
        }
        address
    }
}

/// Registers of one controller.
struct Regs {
    cap: u64,
    op: u64,
    runtime: u64,
    doorbells: u64,
}

impl Regs {
    fn r32(&self, a: u64) -> u32 {
        // SAFETY: `a` lies in the controller's register window, mapped uncached by `start`.
        unsafe { (a as *const u32).read_volatile() }
    }
    fn w32(&self, a: u64, v: u32) {
        // SAFETY: as in `r32`.
        unsafe { (a as *mut u32).write_volatile(v) }
    }
    fn w64(&self, a: u64, v: u64) {
        self.w32(a, v as u32);
        self.w32(a + 4, (v >> 32) as u32);
    }
    fn port(&self, n: u8) -> u64 {
        self.op + 0x400 + 0x10 * (n as u64 - 1)
    }
}

// operational registers
const USBCMD: u64 = 0;
const USBSTS: u64 = 4;
const CRCR: u64 = 0x18;
const DCBAAP: u64 = 0x30;
const CONFIG: u64 = 0x38;
const RUN: u32 = 1;
const RESET: u32 = 2;
const HALTED: u32 = 1;
const NOT_READY: u32 = 1 << 11;
const INTERRUPTS: u32 = 1 << 2; // USBCMD
const EVENT_INTERRUPT: u32 = 1 << 3; // USBSTS, cleared by writing 1
/// Interrupter 0: enable (bit 1), and clear "pending" (bit 0, by writing 1).
const INTERRUPTER_ON: u32 = 0b11;
/// Shortest time between two interrupts, in units of 250 ns: 40 us.
const INTERRUPT_GAP: u32 = 160;

static WAKE: sched::Signal = sched::Signal::new();
/// Interrupts received, and when the first one came that was not handled yet (0 = none).
static RECEIVED: AtomicU64 = AtomicU64::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);

/// Called by the interrupt handler. Returns whether it woke the driver's thread.
pub fn interrupt() -> bool {
    RECEIVED.fetch_add(1, Ordering::Relaxed);
    let _ = SINCE.compare_exchange(0, time::tsc(), Ordering::Relaxed, Ordering::Relaxed);
    WAKE.notify()
}


struct Endpoint {
    port: u8,
    slot: u8,
    dci: u8,
    ring: Ring,
    buffer: Dma,
    length: u32,
    input: Input,
}

enum Input {
    Keyboard(Keyboard),
    Mouse(Mouse),
    Pad(Box<Pad>),
}

/// USB devices in service, for the overview: controller, port, what it is, vendor, product.
static IN_USE: IrqMutex<Vec<(Address, u8, &'static str, u16, u16)>> = IrqMutex::new(Vec::new());

pub fn devices() -> Vec<(Address, u8, &'static str, u16, u16)> {
    IN_USE.lock().clone()
}

struct Controller {
    at: Address,
    regs: Regs,
    below_4g: bool,
    context: usize,
    ports: u8,
    slots: u8,
    dcbaa: Dma,
    commands: Ring,
    events: Dma,
    consumer: Consumer,
    /// Events that arrived while waiting for a different one.
    later: VecDeque<Trb>,
    endpoints: Vec<Endpoint>,
    attached: [bool; 256],
    /// How it interrupts us; `None` if it cannot or they do not arrive.
    interrupts: Option<&'static str>,
    _keep: Vec<Dma>,
}

fn wait(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = time::uptime_ms() + ms;
    while time::uptime_ms() < end {
        if done() {
            return true;
        }
        sched::yield_now();
    }
    done()
}

impl Controller {
    fn start(d: &Device) -> Result<Self, &'static str> {
        let (phys, size) = pci::memory_bar(d.at, 0).ok_or("no register window")?;
        pci::enable_memory_and_dma(d.at);
        let cap = vmm::map_mmio(phys, size.min(1 << 20)).ok_or("cannot map registers")?;
        let r = |o: u64| -> u32 {
            // SAFETY: inside the register window just mapped.
            unsafe { ((cap + o) as *const u32).read_volatile() }
        };
        let (length, structure1, structure2, capabilities) = (r(0) & 0xff, r(4), r(8), r(0x10));
        let regs = Regs { cap, op: cap + length as u64, runtime: cap + (r(0x18) & !0x1f) as u64, doorbells: cap + (r(0x14) & !3) as u64 };
        let ports = (structure1 >> 24) as u8;
        let slots = (structure1 as u8).min(64);
        let below_4g = capabilities & 1 == 0;
        let context = if capabilities & (1 << 2) != 0 { 64 } else { 32 };

        take_over_from_firmware(&regs, capabilities);
        // stop, then reset
        regs.w32(regs.op + USBCMD, regs.r32(regs.op + USBCMD) & !RUN);
        if !wait(100, || regs.r32(regs.op + USBSTS) & HALTED != 0) {
            return Err("does not stop");
        }
        regs.w32(regs.op + USBCMD, RESET);
        if !wait(1000, || regs.r32(regs.op + USBCMD) & RESET == 0 && regs.r32(regs.op + USBSTS) & NOT_READY == 0) {
            return Err("does not finish its reset");
        }
        if regs.r32(regs.op + 8) & 1 == 0 {
            return Err("does not support 4 KiB pages");
        }
        regs.w32(regs.op + CONFIG, slots as u32);
        let interrupts = pci::message_interrupts(d.at, USB_VECTOR);

        let dcbaa = Dma::new(below_4g).ok_or("out of memory")?;
        let mut keep = Vec::new();
        let scratch = ((structure2 >> 21) & 0x1f) << 5 | (structure2 >> 27);
        if scratch > 0 {
            let list = Dma::new(below_4g).ok_or("out of memory")?;
            for i in 0..(scratch as usize).min(PAGE / 8) {
                let page = Dma::new(below_4g).ok_or("out of memory")?;
                list.write64(i * 8, page.phys);
                keep.push(page);
            }
            dcbaa.write64(0, list.phys);
            keep.push(list);
        }
        regs.w64(regs.op + DCBAAP, dcbaa.phys);
        let commands = Ring::new(below_4g).ok_or("out of memory")?;
        regs.w64(regs.op + CRCR, commands.producer.start());

        let events = Dma::new(below_4g).ok_or("out of memory")?;
        let table = Dma::new(below_4g).ok_or("out of memory")?;
        table.write64(0, events.phys);
        table.write32(8, ring::SIZE as u32);
        let interrupter = regs.runtime + 0x20;
        regs.w32(interrupter + 8, 1); // one segment
        regs.w64(interrupter + 0x18, events.phys);
        regs.w64(interrupter + 0x10, table.phys); // last: makes the controller read the table
        keep.push(table);

        if interrupts.is_some() {
            regs.w32(interrupter + 4, INTERRUPT_GAP);
            regs.w32(interrupter, INTERRUPTER_ON);
        }
        regs.w32(regs.op + USBCMD, RUN | if interrupts.is_some() { INTERRUPTS } else { 0 });
        if !wait(100, || regs.r32(regs.op + USBSTS) & HALTED == 0) {
            return Err("does not start");
        }
        let mut c = Controller {
            at: d.at, regs, below_4g, context, ports, slots, dcbaa, commands, consumer: Consumer::new(events.phys), events,
            later: VecDeque::new(), endpoints: Vec::new(), attached: [false; 256], interrupts, _keep: keep,
        };
        // The answer to this first command must also come with an interrupt.
        let before = RECEIVED.load(Ordering::Relaxed);
        c.command(Trb::no_op_command()).ok_or("does not answer commands")?;
        if !wait(50, || RECEIVED.load(Ordering::Relaxed) != before) {
            c.interrupts = None;
        }
        Ok(c)
    }

    /// Next event, if the controller has written one.
    fn next_event(&mut self) -> Option<Trb> {
        if let Some(e) = self.later.pop_front() {
            return Some(e);
        }
        let e = self.events.get_trb(self.consumer.position());
        if !self.consumer.is_new(&e) {
            return None;
        }
        let dequeue = self.consumer.advance();
        self.regs.w64(self.regs.runtime + 0x20 + 0x18, dequeue);
        Some(e)
    }

    /// Wait for the event `matches` picks; others are kept for later.
    fn wait_event(&mut self, ms: u64, matches: impl Fn(&Trb) -> bool) -> Option<Trb> {
        let end = time::uptime_ms() + ms;
        let mut skipped = VecDeque::new();
        let found = loop {
            match self.events_now() {
                Some(e) if matches(&e) => break Some(e),
                Some(e) => skipped.push_back(e),
                None if time::uptime_ms() >= end => break None,
                None => sched::yield_now(),
            }
        };
        skipped.extend(self.later.drain(..));
        self.later = skipped;
        found
    }

    fn events_now(&mut self) -> Option<Trb> {
        let e = self.events.get_trb(self.consumer.position());
        if !self.consumer.is_new(&e) {
            return None;
        }
        let dequeue = self.consumer.advance();
        self.regs.w64(self.regs.runtime + 0x20 + 0x18, dequeue);
        Some(e)
    }

    /// Run a command; returns its completion event if it succeeded.
    fn command(&mut self, t: Trb) -> Option<Trb> {
        let address = self.commands.push(t);
        self.regs.w32(self.regs.doorbells, 0);
        let e = self.wait_event(1000, |e| e.kind() == ring::COMMAND_COMPLETION && e.parameter == address)?;
        (e.code() == ring::SUCCESS).then_some(e)
    }

    fn port_status(&self, port: u8) -> u32 {
        self.regs.r32(self.regs.port(port))
    }

    /// Write port status bits without disturbing the rest (some bits clear when written as 1).
    fn port_set(&self, port: u8, bits: u32) {
        let v = self.port_status(port);
        self.regs.w32(self.regs.port(port), port::write_value(v, bits));
    }

    /// Bring a connected device into service: reset its port if needed, give it an address,
    /// find out what it is, and start it if it is a keyboard.
    fn attach(&mut self, port: u8) {
        self.attached[port as usize] = true;
        if self.port_status(port) & ENABLED == 0 {
            // USB 2 ports need a reset before the device can be talked to
            self.port_set(port, PORT_RESET);
            wait(500, || self.port_status(port) & RESET_DONE != 0);
            self.port_set(port, CHANGES & self.port_status(port));
            if self.port_status(port) & ENABLED == 0 {
                kprintln!("[hydrogen] usb: port {}: device did not come up after reset", port);
                return;
            }
        }
        let Some(speed) = Speed::from_port(port::speed(self.port_status(port))) else {
            kprintln!("[hydrogen] usb: port {}: unknown speed", port);
            return;
        };
        match self.set_up(port, speed) {
            Ok(()) => {}
            Err(why) => kprintln!("[hydrogen] usb: port {}: {}", port, why),
        }
    }

    fn set_up(&mut self, port: u8, speed: Speed) -> Result<(), &'static str> {
        let slot = self.command(Trb::enable_slot()).ok_or("no free device slot")?.slot();
        if slot == 0 || slot > self.slots {
            return Err("controller gave an impossible slot number");
        }
        let output = Dma::new(self.below_4g).ok_or("out of memory")?;
        self.dcbaa.write64(slot as usize * 8, output.phys);
        let input = Dma::new(self.below_4g).ok_or("out of memory")?;
        let ep0 = Ring::new(self.below_4g).ok_or("out of memory")?;
        let buffer = Dma::new(self.below_4g).ok_or("out of memory")?;
        let c = self.context;
        // input control context: add the slot and endpoint 0
        input.write32(4, 0b11);
        input.write32(c, speed.code() << 20 | 1 << 27);
        input.write32(c + 4, (port as u32) << 16);
        let ep = 2 * c;
        let packet = speed.first_packet_size();
        input.write32(ep + 4, 3 << 1 | 4 << 3 | (packet as u32) << 16);
        input.write64(ep + 8, ep0.producer.start());
        input.write32(ep + 16, 8);
        self.command(Trb::address_device(input.phys, slot)).ok_or("device did not accept an address")?;
        let mut dev = SlotState { slot, ep0, buffer };

        let first = self.control(&mut dev, Request::get_descriptor(desc::DEVICE, 0, 8)).ok_or("no device descriptor")?;
        let real = desc::packet_size(&first, speed == Speed::Super).ok_or("broken device descriptor")?;
        if real != packet {
            input.write32(4, 0b10);
            input.write32(ep + 4, 3 << 1 | 4 << 3 | (real as u32) << 16);
            self.command(Trb::evaluate_context(input.phys, slot)).ok_or("cannot change packet size")?;
        }
        let d = self.control(&mut dev, Request::get_descriptor(desc::DEVICE, 0, 18)).and_then(|b| desc::device(&b)).ok_or("broken device descriptor")?;
        let head = self.control(&mut dev, Request::get_descriptor(desc::CONFIGURATION, 0, 9)).ok_or("no configuration")?;
        let total = desc::configuration_length(&head).ok_or("broken configuration")?.min(PAGE as u16);
        let whole = self.control(&mut dev, Request::get_descriptor(desc::CONFIGURATION, 0, total)).ok_or("no configuration")?;
        let candidate = desc::find_boot_interface(&whole)
            .or_else(|| desc::find_report_interface(&whole));
        let in_use = match candidate {
            Some(i) => self.start_input(&mut dev, &input, &output, speed, i, port)?,
            None => None,
        };
        match in_use {
            Some(what) => {
                kprintln!("[hydrogen] usb: port {}: {} {:04x}:{:04x} ({}), ready", port, what, d.vendor, d.product, speed.name());
                IN_USE.lock().push((self.at, port, what, d.vendor, d.product));
            }
            None => {
                kprintln!("[hydrogen] usb: port {}: device {:04x}:{:04x} class {:#04x} ({}), not used yet", port, d.vendor, d.product, d.class, speed.name());
                IN_USE.lock().push((self.at, port, "other device", d.vendor, d.product));
            }
        }
        self._keep.extend([output, input]);
        Ok(())
    }

    /// A control request on endpoint 0; returns the data received (or nothing for requests
    /// without data).
    fn control(&mut self, dev: &mut SlotState, r: Request) -> Option<Vec<u8>> {
        let [setup, data, status] = Trb::control(r, dev.buffer.phys);
        dev.ep0.push(setup);
        if r.length > 0 {
            dev.ep0.push(data);
        }
        let address = dev.ep0.push(status);
        self.regs.w32(self.regs.doorbells + 4 * dev.slot as u64, 1);
        let slot = dev.slot;
        let e = self.wait_event(1000, |e| e.kind() == ring::TRANSFER_EVENT && e.slot() == slot && e.parameter == address)?;
        (e.code() == ring::SUCCESS).then(|| dev.buffer.bytes(r.length as usize))
    }

    fn start_input(&mut self, dev: &mut SlotState, input: &Dma, output: &Dma, speed: Speed, i: BootInterface, port: u8) -> Result<Option<&'static str>, &'static str> {
        self.control(dev, Request::set_configuration(i.configuration)).ok_or("set configuration failed")?;
        let (source, name) = if let Kind::Report(length) = i.kind {
            let request = Request { kind: 0x81, request: 6, value: 0x2200, index: i.interface as u16, length };
            let descriptor = self.control(dev, request).ok_or("missing HID report descriptor")?;
            // Tablets and other non-boot HID interfaces are still valid USB devices.
            let Some(pad) = Pad::parse(&descriptor).filter(|p| p.bytes() <= i.packet_size as usize) else {
                return Ok(None);
            };
            (Input::Pad(Box::new(pad)), "gamepad")
        } else {
            self.control(dev, Request::set_protocol(i.interface, 0)).ok_or("set boot protocol failed")?;
            let _ = self.control(dev, Request::set_idle(i.interface));
            if i.kind == Kind::Keyboard {
                (Input::Keyboard(Keyboard::default()), "keyboard")
            } else {
                (Input::Mouse(Mouse::default()), "mouse")
            }
        };
        let dci = 2 * i.endpoint + 1;
        let c = self.context;
        for o in (0..2 * c).step_by(4) {
            input.write32(o, 0);
        }
        input.write32(4, 1 | 1 << dci);
        for o in (0..c).step_by(4) {
            input.write32(c + o, output.read32(o)); // the slot as the controller has it
        }
        let slot0 = input.read32(c) & !(0x1f << 27);
        input.write32(c, slot0 | (dci as u32) << 27);
        let ring = Ring::new(self.below_4g).ok_or("out of memory")?;
        let ep = (dci as usize + 1) * c;
        input.write32(ep, (speed.xhci_interval(i.interval) as u32) << 16);
        input.write32(ep + 4, 3 << 1 | 7 << 3 | (i.packet_size as u32) << 16);
        input.write64(ep + 8, ring.producer.start());
        input.write32(ep + 16, i.packet_size as u32 | (i.packet_size as u32) << 16);
        self.command(Trb::configure_endpoint(input.phys, dev.slot)).ok_or("endpoint not accepted")?;
        let buffer = Dma::new(self.below_4g).ok_or("out of memory")?;
        let mut e = Endpoint { port, slot: dev.slot, dci, ring, buffer, length: (i.packet_size as u32).min(64),
            input: source,
        };
        self.queue(&mut e);
        self.endpoints.push(e);
        Ok(Some(name))
    }

    fn queue(&self, e: &mut Endpoint) {
        e.ring.push(Trb::normal(e.buffer.phys, e.length));
        self.regs.w32(self.regs.doorbells + 4 * e.slot as u64, e.dci as u32);
    }

    /// Handle whatever happened since last time; how many events that was.
    fn poll(&mut self) -> usize {
        let mut found = 0;
        if self.interrupts.is_some() {
            // Before looking, so that whatever comes later interrupts again.
            self.regs.w32(self.regs.op + USBSTS, EVENT_INTERRUPT);
            self.regs.w32(self.regs.runtime + 0x20, INTERRUPTER_ON);
        }
        while let Some(e) = self.next_event() {
            found += 1;
            match e.kind() {
                ring::TRANSFER_EVENT => {
                    let Some(i) = self.endpoints.iter().position(|x| x.slot == e.slot() && x.dci == e.endpoint()) else { continue };
                    let mut ep = self.endpoints.swap_remove(i);
                    if matches!(e.code(), ring::SUCCESS | ring::SHORT_PACKET) {
                        let got = ep.length.saturating_sub(e.residue()) as usize;
                        // Polling is frequent. Keep the interrupt report on the stack.
                        let mut bytes=[0u8;64];
                        for (word,chunk) in bytes[..got].chunks_mut(4).enumerate(){
                            chunk.copy_from_slice(&ep.buffer.read32(word*4).to_le_bytes()[..chunk.len()]);
                        }
                        let report=&bytes[..got];
                        match &mut ep.input {
                            Input::Keyboard(k) => k.report(report, crate::input::keyboard),
                            Input::Mouse(m) => m.report(report, super::mouse::event),
                            Input::Pad(p) => p.report(report, |key| {
                                if crate::display::active(){crate::display::key(key)}
                            }),
                        }
                    }
                    self.queue(&mut ep);
                    self.endpoints.push(ep);
                }
                ring::PORT_STATUS_CHANGE => {
                    let port = e.port();
                    if port == 0 || port > self.ports {
                        continue;
                    }
                    let status = self.port_status(port);
                    self.port_set(port, status & CHANGES);
                    if status & CONNECTED != 0 && !self.attached[port as usize] {
                        self.attach(port);
                    } else if status & CONNECTED == 0 && self.attached[port as usize] {
                        // free the port for the next device (its old slot stays taken: freeing
                        // slots comes later)
                        self.attached[port as usize] = false;
                        for e in self.endpoints.iter_mut().filter(|e| e.port == port) {
                            // or whatever was held would stay held for ever
                            if let Input::Keyboard(k) = &mut e.input {
                                k.release_all(crate::input::keyboard);
                            }
                        }
                        // Its memory is not reused: the controller still knows the slot.
                        self.endpoints.retain(|e| e.port != port);
                        IN_USE.lock().retain(|u| (u.0, u.1) != (self.at, port));
                        let left = IN_USE.lock().len();
                        kprintln!("[hydrogen] usb: port {}: device removed ({} USB devices left in service)", port, left);
                    }
                }
                _ => {}
            }
        }
        found
    }
}

struct SlotState {
    slot: u8,
    ep0: Ring,
    buffer: Dma,
}

/// On a real PC the firmware drives USB itself (so the keyboard works in its menus) until the
/// operating system asks for the controller. Ask, wait up to a second, and stop its interrupts.
fn take_over_from_firmware(regs: &Regs, capabilities: u32) {
    let mut offset = ((capabilities >> 16) as u64) << 2;
    let mut steps = 0;
    while offset != 0 && steps < 64 {
        steps += 1;
        let at = regs.cap + offset;
        let v = regs.r32(at);
        if v & 0xff == 1 {
            regs.w32(at, v | 1 << 24); // "the OS owns it"
            if !wait(1000, || regs.r32(at) & 1 << 16 == 0) {
                kprintln!("[hydrogen] WARNING: usb: firmware did not let go of the controller; taking it anyway");
                regs.w32(at, (regs.r32(at) & !(1 << 16)) | 1 << 24);
            }
            let control = regs.r32(at + 4);
            regs.w32(at + 4, (control & !(1 | 1 << 4 | 7 << 13)) | 7 << 29);
            return;
        }
        let next = ((v >> 8) & 0xff) as u64;
        offset = if next == 0 { 0 } else { offset + (next << 2) };
    }
}

/// Start every xHCI controller and look after them from now on (a kernel thread). Returns once all
/// devices present at start-up have been set up.
pub fn start() {
    static READY: AtomicBool = AtomicBool::new(false);
    sched::spawn("usb", || {
        let mut controllers = Vec::new();
        for d in pci::devices().iter().filter(|d| (d.class, d.subclass, d.interface) == (0xc, 3, 0x30)) {
            match pci::take(d, "xhci", Controller::start) {
                Ok(mut c) => {
                    kprintln!("[hydrogen] usb: xHCI {} running: {} ports, {} slots, {}-byte contexts{}, {}",
                        c.at, c.ports, c.slots, c.context, if c.below_4g { ", 32-bit" } else { "" },
                        match c.interrupts {
                            Some("MSI-X") => "interrupts by MSI-X",
                            Some(_) => "interrupts by MSI",
                            None => "no interrupts (looking every 10 ms)",
                        });
                    for port in 1..=c.ports {
                        if c.port_status(port) & CONNECTED != 0 {
                            c.attach(port);
                        }
                    }
                    controllers.push(c);
                }
                Err(why) => kprintln!("[hydrogen] usb: xHCI {} not used: {}", d.at, why),
            }
        }
        READY.store(true, Ordering::Release);
        let all_interrupt = controllers.iter().all(|c| c.interrupts.is_some());
        let mut looked = time::tsc();
        let mut early = false;
        loop {
            // At the latest until the next timer tick (10 ms); anything above 0 rounds up to two.
            let woken = WAKE.wait(0);
            if early && !woken {
                klogln!("[hydrogen] usb: an interrupt did not arrive");
            }
            // How long the reports have been waiting: since the interrupt. If something is found
            // without one, it has only just come (its interrupt follows within `INTERRUPT_GAP`);
            // a controller that never interrupts may have had it since the last look.
            let now = time::tsc();
            let since = SINCE.swap(0, Ordering::Relaxed);
            crate::input::reported_at(match since {
                0 if all_interrupt => now,
                0 => looked,
                at => at,
            });
            looked = now;
            let found: usize = controllers.iter_mut().map(Controller::poll).sum();
            early = all_interrupt && found > 0 && since == 0 && SINCE.load(Ordering::Relaxed) == 0;
        }
    });
    let end = time::uptime_ms() + 10_000;
    while !READY.load(Ordering::Acquire) && time::uptime_ms() < end {
        sched::sleep_ms(10);
    }
}
