use super::desc::*;
use super::keyboard::*;
use super::ring::*;
use super::*;

#[test]
fn speeds_and_intervals() {
    assert_eq!(Speed::from_port(3), Some(Speed::High));
    assert_eq!(Speed::from_port(0), None);
    assert_eq!(Speed::from_port(15), None);
    assert_eq!(Speed::Full.xhci_interval(10), 6); // 80 x 125 us -> 2^6
    assert_eq!(Speed::Full.xhci_interval(1), 3);
    assert_eq!(Speed::Low.xhci_interval(0), 3); // 0 is invalid: treated as 1
    assert_eq!(Speed::Full.xhci_interval(255), 10);
    assert_eq!(Speed::High.xhci_interval(4), 3);
    assert_eq!(Speed::High.xhci_interval(0), 0);
    assert_eq!(Speed::Super.xhci_interval(200), 15);
}

#[test]
fn producer_wraps_with_a_link_and_flips_the_cycle() {
    let mut p = Producer::new(0x1000);
    assert_eq!(p.start(), 0x1001);
    let mut seen_link = 0;
    for i in 0..(SIZE - 1) * 2 + 3 {
        let (address, writes, n) = p.push(Trb::normal(7, 8));
        let lap = i / (SIZE - 1);
        let (at, trb) = writes[0];
        assert_eq!(at, i % (SIZE - 1));
        assert_eq!(address, 0x1000 + 16 * at as u64);
        assert_eq!(trb.cycle(), lap % 2 == 0, "entry {i}");
        assert_eq!(trb.kind(), NORMAL);
        if n == 2 {
            let (at, link) = writes[1];
            assert_eq!((at, link.kind(), link.parameter), (SIZE - 1, LINK, 0x1000));
            assert_eq!(link.cycle(), lap % 2 == 0);
            assert!(link.control & 2 != 0, "link must toggle the cycle");
            seen_link += 1;
        } else {
            assert_ne!(at, SIZE - 2);
        }
    }
    assert_eq!(seen_link, 2);
}

#[test]
fn consumer_follows_the_cycle() {
    let mut c = Consumer::new(0x8000);
    let new = Trb { control: 1, ..Default::default() };
    let old = Trb::default();
    assert!(c.is_new(&new) && !c.is_new(&old));
    for i in 1..=SIZE {
        let dequeue = c.advance();
        assert_eq!(dequeue, (0x8000 + 16 * (i % SIZE) as u64) | 8);
    }
    assert!(c.is_new(&old) && !c.is_new(&new));
    assert_eq!(c.position(), 0);
}

#[test]
fn control_requests() {
    let [setup, data, status] = Trb::control(Request::get_descriptor(DEVICE, 0, 18), 0xabc000);
    assert_eq!((setup.kind(), setup.status, setup.parameter), (SETUP, 8, 0x0012_0000_0100_0680));
    assert_eq!(setup.control >> 16 & 3, 3); // IN data stage
    assert!(setup.control & (1 << 6) != 0); // immediate data
    assert_eq!((data.kind(), data.parameter, data.status, data.control >> 16 & 1), (DATA, 0xabc000, 18, 1));
    assert_eq!((status.kind(), status.control >> 16 & 1), (STATUS, 0)); // OUT after IN data
    assert!(status.control & (1 << 5) != 0); // event when done
    let [setup, _, status] = Trb::control(Request::set_configuration(1), 0);
    assert_eq!((setup.control >> 16 & 3, setup.parameter), (0, 0x0001_0900));
    assert_eq!(status.control >> 16 & 1, 1); // IN when there is no data stage
    let r = Request::set_protocol(2, 0);
    assert_eq!((r.kind, r.request, r.index), (0x21, 0x0b, 2));
}

#[test]
fn events() {
    let e = Trb { parameter: 5 << 24, status: 13 << 24 | 5, control: 3 << 24 | 4 << 16 | TRANSFER_EVENT << 10 | 1 };
    assert_eq!((e.kind(), e.code(), e.slot(), e.endpoint(), e.residue(), e.port()), (TRANSFER_EVENT, SHORT_PACKET, 3, 4, 5, 5));
}

fn device_descriptor(packet: u8) -> Vec<u8> {
    vec![18, 1, 0x00, 0x02, 0, 0, 0, packet, 0x27, 0x06, 0x01, 0x00, 0, 0, 1, 2, 3, 1]
}

#[test]
fn device_descriptors() {
    let d = device(&device_descriptor(8)).unwrap();
    assert_eq!((d.usb, d.packet_size, d.vendor, d.product, d.configurations), (0x200, 8, 0x627, 1, 1));
    assert_eq!(device(&device_descriptor(7)), None);
    assert_eq!(device(&device_descriptor(8)[..17]), None);
    let mut b = device_descriptor(8);
    b[1] = 2;
    assert_eq!(device(&b), None);
    assert_eq!(packet_size(&device_descriptor(64)[..8], false), Some(64));
    assert_eq!(packet_size(&device_descriptor(9)[..8], true), Some(512));
    assert_eq!(packet_size(&device_descriptor(9)[..8], false), None);
    assert_eq!(packet_size(&device_descriptor(64)[..8], true), None);
    assert_eq!(packet_size(&device_descriptor(64)[..7], false), None);
}

/// configuration with: an audio interface + endpoint, then a keyboard interface + an OUT and an IN endpoint
fn config(protocol: u8) -> Vec<u8> {
    let mut b = vec![9, 2, 0, 0, 2, 3, 0, 0xa0, 50];
    b.extend([9, 4, 0, 0, 1, 1, 1, 0, 0]); // audio
    b.extend([7, 5, 0x81, 3, 8, 0, 10]); // interrupt IN, but not a HID interface
    b.extend([9, 4, 1, 0, 2, 3, 1, protocol, 0]); // HID boot
    b.extend([9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0]); // HID descriptor
    b.extend([7, 5, 0x02, 3, 8, 0, 10]); // interrupt OUT
    b.extend([7, 5, 0x83, 3, 8, 0, 10]); // interrupt IN
    let n = b.len() as u16;
    b[2..4].copy_from_slice(&n.to_le_bytes());
    b
}

#[test]
fn finds_keyboards_and_mice() {
    let k = find_boot_interface(&config(1)).unwrap();
    assert_eq!(k, BootInterface { kind: Kind::Keyboard, configuration: 3, interface: 1, endpoint: 3, packet_size: 8, interval: 10 });
    assert_eq!(find_boot_interface(&config(2)).unwrap().kind, Kind::Mouse);
    assert_eq!(find_boot_interface(&config(0)), None); // HID, but not boot protocol
    assert_eq!(configuration_length(&config(1)), Some(config(1).len() as u16));
}

#[test]
fn broken_configurations() {
    let good = config(1);
    for n in 0..good.len() {
        assert_eq!(find_boot_interface(&good[..n]), None, "accepted {n} bytes");
    }
    let mut zero_length = good.clone();
    zero_length[9] = 0; // a descriptor of length 0 must not loop forever
    assert_eq!(find_boot_interface(&zero_length), None);
    let mut short_total = good.clone();
    short_total[2..4].copy_from_slice(&40u16.to_le_bytes()); // the keyboard lies beyond the total
    assert_eq!(find_boot_interface(&short_total), None);
    let mut endpoint_zero = good.clone();
    endpoint_zero[52] = 0x80; // the IN endpoint (bytes 50-56)
    assert_eq!(find_boot_interface(&endpoint_zero), None);
    let mut tiny_packets = good.clone();
    tiny_packets[54] = 2;
    assert_eq!(find_boot_interface(&tiny_packets), None);
    assert_eq!(configuration_length(&[9, 2, 8, 0, 0, 0, 0, 0, 0]), None);
}

#[test]
fn random_descriptors_never_panic() {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let good = config(1);
    let mut found = 0;
    for _ in 0..200_000 {
        let mut b = good.clone();
        for _ in 0..1 + rnd() % 4 {
            let i = (rnd() % b.len() as u64) as usize;
            b[i] = if rnd() % 2 == 0 { (rnd() % 12) as u8 } else { rnd() as u8 };
        }
        b.truncate((rnd() % (b.len() as u64 + 1)) as usize);
        if let Some(i) = find_boot_interface(&b) {
            found += 1;
            assert!(i.endpoint >= 1 && i.endpoint <= 15 && i.packet_size >= 3 && i.packet_size <= 0x7ff);
        }
        let _ = (device(&b), packet_size(&b, rnd() % 2 == 0), configuration_length(&b));
    }
    assert!(found > 1000);
}

fn typed(reports: &[[u8; 8]]) -> Vec<Key> {
    let mut k = Keyboard::default();
    let mut v = Vec::new();
    for r in reports {
        k.report(r, |c| if c.down && c.usage < MODIFIERS { v.push(c.key) });
    }
    v
}

/// (key, went down?) for every change.
fn changes(k: &mut Keyboard, r: &[u8; 8]) -> Vec<(u8, bool)> {
    let mut v = Vec::new();
    k.report(r, |c| v.push((c.usage, c.down)));
    v
}

#[test]
fn keys_go_down_once_and_up_once() {
    const W: u8 = 0x1a;
    const CTRL: u8 = 0xe0;
    let mut k = Keyboard::default();
    assert_eq!(changes(&mut k, &[0, 0, W, 0, 0, 0, 0, 0]), [(W, true)]);
    assert_eq!(changes(&mut k, &[0, 0, W, 0, 0, 0, 0, 0]), []); // still held
    // others come and go, the place in the report changes: W stays down
    assert_eq!(changes(&mut k, &[1, 0, TAB, W, 0, 0, 0, 0]), [(CTRL, true), (TAB, true)]);
    assert_eq!(changes(&mut k, &[1, 0, 1, 1, 1, 1, 1, 1]), []); // too many keys: nothing known
    assert_eq!(changes(&mut k, &[0, 0, W, 0, 0, 0, 0, 0]), [(TAB, false), (CTRL, false)]);
    assert_eq!(changes(&mut k, &[0; 8]), [(W, false)]);
    assert_eq!(changes(&mut k, &[0; 8]), []);
    // the same key twice in one report
    assert_eq!(changes(&mut k, &[0, 0, W, W, 0, 0, 0, 0]), [(W, true)]);
    assert_eq!(changes(&mut k, &[0; 8]), [(W, false)]);
    // Shift let go first: the key let go is still the one that was pressed
    let mut seen = Vec::new();
    for r in [[2, 0, W, 0, 0, 0, 0, 0], [0, 0, W, 0, 0, 0, 0, 0], [0; 8]] {
        k.report(&r, |c| seen.push((c.usage, c.down, c.key)));
    }
    assert_eq!(seen.first().map(|s| s.0), Some(0xe1));
    assert_eq!(seen[1], (W, true, Key::Char('W')));
    assert_eq!(seen.last(), Some(&(W, false, Key::Char('w'))));
    // unplugged with keys held
    changes(&mut k, &[1, 0, W, 0, 0, 0, 0, 0]);
    let mut gone = Vec::new();
    k.release_all(|c| gone.push((c.usage, c.down)));
    assert_eq!(gone, [(W, false), (CTRL, false)]);
    k.release_all(|_| panic!("nothing is held any more"));
}

#[test]
fn random_reports_never_leave_a_key_stuck() {
    let mut x = 0x1234_5678_9abc_def1u64;
    let mut k = Keyboard::default();
    let mut down = std::collections::HashSet::new();
    for i in 0..20_000 {
        let mut r = [0u8; 8];
        for b in &mut r {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 32) as u8 % 12; // few different keys: many repeats and changes
        }
        if i % 5 == 0 {
            r = [0; 8];
        }
        k.report(&r, |c| assert!(if c.down { down.insert(c.usage) } else { down.remove(&c.usage) }, "{c:?} twice"));
        assert!(r != [0; 8] || down.is_empty(), "still held: {down:?}");
    }
}

#[test]
fn keyboard_reports() {
    let none = [0; 8];
    let h_shift = [2, 0, 0x0b, 0, 0, 0, 0, 0];
    let i = [0, 0, 0x0c, 0, 0, 0, 0, 0];
    let i_and_1 = [0, 0, 0x0c, 0x1e, 0, 0, 0, 0];
    assert_eq!(
        typed(&[h_shift, none, i, i, i_and_1, i, none]),
        [Key::Char('H'), Key::Char('i'), Key::Char('1')] // held keys repeat nothing
    );
    let enter = [0, 0, 0x28, 0, 0, 0, 0, 0];
    let bang = [0x20, 0, 0x1e, 0, 0, 0, 0, 0]; // right shift + 1
    assert_eq!(typed(&[enter, none, bang]), [Key::Enter, Key::Char('!')]);
    let rollover = [0, 0, 1, 1, 1, 1, 1, 1];
    assert_eq!(typed(&[i, rollover, i]), [Key::Char('i')]); // "too many keys" changes nothing
    assert_eq!(typed(&[[0, 0, 0x2c, 0x36, 0x37, 0x38, 0x4f, 0x65]]),
        [Key::Char(' '), Key::Char(','), Key::Char('.'), Key::Char('/'), Key::Right, Key::Other(0x65)]);
    let mut k = Keyboard::default();
    k.report(&[0, 0, 4], |_| panic!("a short report must be ignored"));
}

#[test]
fn port_writes_are_harmless() {
    use super::port::*;
    // connected, enabled, powered, high speed, and every change bit set
    let status = CONNECTED | ENABLED | POWER | 3 << 10 | CHANGES;
    let v = write_value(status, 0);
    assert!(v & POWER != 0, "would switch the port off");
    assert_eq!(v & ENABLED, 0, "writing 1 would disable the port");
    assert_eq!(v & CHANGES, 0, "would clear changes nobody asked to clear");
    assert_eq!(v & RESET, 0, "would reset the port");
    assert_eq!(speed(v), 3);
    assert_eq!(write_value(status, RESET) & RESET, RESET);
    assert_eq!(write_value(status, RESET_DONE) & CHANGES, RESET_DONE); // clear exactly one change
}

fn mouse_events(reports: &[&[u8]]) -> Vec<super::mouse::Event> {
    let mut m = super::mouse::Mouse::default();
    let mut v = Vec::new();
    for r in reports {
        m.report(r, |e| v.push(e));
    }
    v
}

#[test]
fn mouse_reports() {
    use super::mouse::Event::*;
    assert_eq!(
        mouse_events(&[&[0, 10, 0xfb], &[1, 0, 0], &[1, 0, 0], &[3, 0x80, 0x7f, 0xff], &[0, 0, 0, 0]]),
        [
            Move { dx: 10, dy: -5 },
            Button { button: 1, down: true },
            Button { button: 2, down: true },
            Move { dx: -128, dy: 127 },
            Wheel(-1),
            Button { button: 1, down: false },
            Button { button: 2, down: false },
        ]
    );
    assert_eq!(mouse_events(&[&[4, 0, 0], &[0xf8, 0, 0]]), [Button { button: 3, down: true }, Button { button: 3, down: false }]);
    assert_eq!(mouse_events(&[&[1, 5], &[]]), []); // too short: ignored
}
