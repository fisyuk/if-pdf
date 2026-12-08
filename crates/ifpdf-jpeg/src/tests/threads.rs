//! A8 `ifpdf-jpeg`: determinism and threads.

use super::images;
use crate::{EncodeOptions, Limits, Pixels, decode, encode};

#[test]
fn twice_is_identical() {
    for img in images(Pixels::Rgb) {
        let a = encode(&img.image(), &EncodeOptions::default()).unwrap();
        let b = encode(&img.image(), &EncodeOptions::default()).unwrap();
        assert_eq!(a, b, "{}: compression", img.name);
        let da = decode(&a, &Limits::default(), None).unwrap();
        let db = decode(&a, &Limits::default(), None).unwrap();
        assert_eq!(da, db, "{}: decompression", img.name);
    }
}

#[test]
fn eight_threads_on_one_input_agree() {
    let img = images(Pixels::Rgb)
        .into_iter()
        .find(|i| i.name == "mix-333x217")
        .unwrap();
    let jpeg = encode(&img.image(), &EncodeOptions::default()).unwrap();
    let decoded = decode(&jpeg, &Limits::default(), None).unwrap();
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    let j = encode(&img.image(), &EncodeOptions::default()).unwrap();
                    let d = decode(&jpeg, &Limits::default(), None).unwrap();
                    (j, d)
                })
            })
            .collect();
        for h in handles {
            let (j, d) = h.join().unwrap();
            assert_eq!(j, jpeg);
            assert_eq!(d, decoded);
        }
    });
}
