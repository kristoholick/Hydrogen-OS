#![no_std]

// Verify that the planned graphics dependencies build for Hydrogen without std.
pub use {fontdue, qoi, taffy, tiny_skia};

#[cfg(test)]
mod tests {
    extern crate std;
    use std::{fs, path::Path};

    #[test]
    fn prepared_fonts_render() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/visual/fonts");
        let mut count = 0;
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "ttf") {
                continue;
            }
            let bytes = fs::read(&path).unwrap();
            let font = fontdue::Font::from_bytes(bytes, Default::default()).unwrap();
            for ch in "Hydrogen012".chars() {
                assert_ne!(font.lookup_glyph_index(ch), 0, "{}", path.display());
                let (_, bitmap) = font.rasterize(ch, 24.0);
                assert!(bitmap.iter().any(|&v| v > 0), "{}", path.display());
            }
            count += 1;
        }
        assert_eq!(count, 11);
    }

    #[test]
    fn layout_and_lossless_bitmap_round_trip() {
        use taffy::prelude::*;
        let mut tree = TaffyTree::<()>::new();
        let node = tree
            .new_leaf(Style {
                size: Size {
                    width: length(32.),
                    height: length(12.),
                },
                ..Default::default()
            })
            .unwrap();
        tree.compute_layout(node, Size::MAX_CONTENT).unwrap();
        let size = tree.layout(node).unwrap().size;
        assert_eq!((size.width, size.height), (32., 12.));
        let mut pixmap = tiny_skia::Pixmap::new(32, 12).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(200, 169, 110, 255));
        let encoded = qoi::encode_to_vec(pixmap.data(), 32, 12).unwrap();
        let (header, decoded) = qoi::decode_to_vec(&encoded).unwrap();
        assert_eq!((header.width, header.height), (32, 12));
        assert_eq!(decoded, pixmap.data());
    }
}
