//! Measurement of the worst JPEG size of a grey plate (brief S1-16, R12): `ifpdf_jpeg::encode`
//! (libjpeg-turbo 3.2.1, baseline, standard Huffman tables) on noise and sharp patterns.
//!
//! Run: `cargo run --release -p ifpdf-plates --example jpeg_worst`. Prints per pattern, size and
//! quality: the file bytes, the 8 × 8 blocks and (bytes − H) / blocks, where H is a white 1 × 1
//! file at the same quality. The largest (bytes − H) / blocks at q 100 is the basis of the estimate
//! `worst_size(Format::Jpeg, …)` with a 2× margin.

use ifpdf_jpeg::{EncodeOptions, Image, Pixels, Subsampling, encode};

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u8 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 56) as u8
    }
}

/// 255 at `on`, otherwise 0.
fn bw(on: bool) -> u8 {
    if on { 255 } else { 0 }
}

fn pattern(kind: &str, w: u32, h: u32) -> Vec<u8> {
    let mut rng = Lcg(u64::from(w) * 131 + u64::from(h));
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            out.push(match kind {
                "шум" => rng.next(),
                "шум 0/255" => bw(rng.next() & 1 == 1),
                "шахматы 1 px" => bw((x + y) % 2 == 1),
                "полосы 1 px" => bw(x % 2 == 1),
                _ => 255,
            });
        }
    }
    out
}

fn jpeg(w: u32, h: u32, data: &[u8], quality: u8, dpi: u16) -> usize {
    let image = Image {
        width: w,
        height: h,
        pixels: Pixels::Gray,
        data,
    };
    let options = EncodeOptions {
        quality,
        subsampling: Subsampling::S420,
        ycc: None,
        dpi: Some(dpi),
    };
    encode(&image, &options).expect("encode").len()
}

fn main() {
    let sizes = [
        (1, 1),
        (7, 9),
        (8, 8),
        (9, 17),
        (64, 64),
        (257, 129),
        (1024, 1024),
        (4096, 512),
        (1, 4096),
        (4096, 1),
    ];
    let mut worst = 0.0f64;
    println!("pattern\tsize\tq\tbytes\tblocks\t(bytes − H) / block");
    for quality in [100u8, 90, 75] {
        let header = jpeg(1, 1, &[255], quality, 300);
        println!("white\t1 × 1\t{quality}\t{header}\t1\tH = {header}");
        for kind in ["шум", "шум 0/255", "шахматы 1 px", "полосы 1 px"] {
            for (w, h) in sizes {
                let data = pattern(kind, w, h);
                let bytes = jpeg(w, h, &data, quality, 300);
                let blocks = u64::from(w.div_ceil(8)) * u64::from(h.div_ceil(8));
                let per = (bytes as f64 - header as f64) / blocks as f64;
                if quality == 100 {
                    worst = worst.max(per);
                }
                println!("{kind}\t{w} × {h}\t{quality}\t{bytes}\t{blocks}\t{per:.2}");
            }
        }
    }
    println!("largest (bytes − H) / block at q 100: {worst:.2}");
}
