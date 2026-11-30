use super::nvme::*;
use super::*;

#[test]
fn ranges() {
    assert!(in_range(0, 1, 1));
    assert!(in_range(5, 5, 10));
    assert!(!in_range(5, 6, 10));
    assert!(!in_range(10, 1, 10));
    assert!(!in_range(0, 0, 10)); // nothing to read is a mistake too
    assert!(!in_range(u64::MAX, 2, u64::MAX)); // wraps around
    assert!(!in_range(1, u64::MAX, u64::MAX));
}

#[test]
fn fingerprints() {
    assert_eq!(fingerprint(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fingerprint(b"a"), 0xaf63_dc4c_8601_ec8c); // published FNV-1a test vector
    assert_ne!(fingerprint(&[0; 512]), fingerprint(&[0; 511]));
}

#[test]
fn commands() {
    let c = read(7, 1, 0x1_2345_6789, 8, 0xabc_d000);
    assert_eq!(c[0], 0x02 | 7 << 16);
    assert_eq!((c[1], c[6], c[7], c[10], c[11], c[12]), (1, 0xabc_d000, 0, 0x2345_6789, 1, 7));
    let i = identify(3, 1, 0, 0x5000);
    assert_eq!((i[0] & 0xff, i[10], i[6]), (IDENTIFY as u32, 1, 0x5000));
    let cq = create_completion_queue(1, 1, 64, 0x9000);
    assert_eq!((cq[0] & 0xff, cq[10], cq[11]), (CREATE_IO_CQ as u32, 63 << 16 | 1, 1));
    let sq = create_submission_queue(2, 1, 64, 0xa000, 1);
    assert_eq!((sq[0] & 0xff, sq[10], sq[11]), (CREATE_IO_SQ as u32, 63 << 16 | 1, 1 << 16 | 1));
}

#[test]
fn completions() {
    let c = completion([0, 0, 5, 9 | 1 << 16 | 0x2 << 17]);
    assert_eq!(c, Completion { id: 9, phase: true, status: 2, sq_head: 5 });
    assert_eq!(completion([0, 0, 0, 0]).phase, false);
}

fn ns(sectors: u64, formats: u8, chosen: u8, format: u32) -> Vec<u8> {
    let mut b = vec![0u8; 4096];
    b[0..8].copy_from_slice(&sectors.to_le_bytes());
    b[25] = formats - 1;
    b[26] = chosen;
    b[128 + 4 * chosen as usize..132 + 4 * chosen as usize].copy_from_slice(&format.to_le_bytes());
    b
}

#[test]
fn namespaces() {
    assert_eq!(namespace(&ns(2048, 1, 0, 9 << 16)), Some(Namespace { sectors: 2048, sector_size: 512 }));
    assert_eq!(namespace(&ns(256, 4, 3, 12 << 16)), Some(Namespace { sectors: 256, sector_size: 4096 }));
    assert_eq!(namespace(&ns(0, 1, 0, 9 << 16)), None); // empty
    assert_eq!(namespace(&ns(10, 1, 1, 9 << 16)), None); // format that does not exist
    assert_eq!(namespace(&ns(10, 1, 0, 8 << 16)), None); // 256-byte sectors
    assert_eq!(namespace(&ns(10, 1, 0, 13 << 16)), None); // 8 KiB sectors
    assert_eq!(namespace(&ns(10, 1, 0, 9 << 16 | 8)), None); // metadata mixed in
    assert_eq!(namespace(&ns(10, 1, 0, 9 << 16)[..4095]), None);
}

#[test]
fn model_names() {
    let mut b = vec![0u8; 4096];
    b[24..24 + 15].copy_from_slice(b"QEMU NVMe Ctrl\x01");
    b[39..64].fill(b' ');
    assert_eq!(model(&b).collect::<String>(), "QEMU NVMe Ctrl?");
    assert_eq!(model(&[0; 10]).count(), 0);
}

#[test]
fn random_identify_data_never_panics() {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut rnd = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..20_000 {
        let mut b: Vec<u8> = (0..4096).map(|_| rnd() as u8).collect();
        b.truncate(4000 + (rnd() % 200) as usize);
        if let Some(n) = namespace(&b) {
            assert!(n.sectors > 0 && (512..=4096).contains(&n.sector_size) && n.sector_size.is_power_of_two());
        }
        let _ = model(&b).count();
    }
}
