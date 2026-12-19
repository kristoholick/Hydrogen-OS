//! Host-only encoder for the layers emitted by bake.mjs.
use std::{env, fs, path::PathBuf};

fn main() {
    let base = PathBuf::from("build/visual").join(env::args().nth(1).unwrap());
    let out = base.join("ui");
    fs::create_dir_all(&out).unwrap();
    for name in fs::read_to_string(base.join("layers.txt")).unwrap().lines() {
        assert!(name.chars().all(|c| c.is_ascii_alphanumeric()));
        let raw = fs::read(base.join(format!("{name}.raw"))).unwrap();
        let dim = |i| u16::from_le_bytes([raw[i], raw[i + 1]]) as u32;
        let mut file = raw[..4].to_vec();
        file.extend(qoi::encode_to_vec(&raw[8..], dim(4), dim(6)).unwrap());
        fs::write(out.join(name), file).unwrap();
    }
    fs::copy(base.join("hits.txt"), out.join("hits")).unwrap();
    for (name, font) in [
        ("sans", "Inter-normal-500"),
        ("serif", "EBGaramond-normal-400"),
        ("title", "Cinzel-normal-600"),
    ] {
        fs::copy(format!("build/visual/fonts/{font}.ttf"), out.join(name)).unwrap();
    }
}
