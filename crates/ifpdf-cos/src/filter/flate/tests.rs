//! adler32 of `zlib-rs` = the byte-by-byte count of RFC 1950 (brief S1-37, R12, B3).

use super::Adler;

/// The adler32 module (RFC 1950, §9).
const ADLER_MOD: u32 = 65_521;
/// The largest portion after which the adler32 sums still do not overflow `u32`.
const ADLER_RUN: usize = 5_552;

/// The count before S1-37: byte by byte, the remainder once per [`ADLER_RUN`] bytes.
fn reference(start: u32, bytes: &[u8]) -> u32 {
    let (mut low, mut high) = (start & 0xFFFF, start >> 16);
    for run in bytes.chunks(ADLER_RUN) {
        for byte in run {
            low += u32::from(*byte);
            high += low;
        }
        low %= ADLER_MOD;
        high %= ADLER_MOD;
    }
    high << 16 | low
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[test]
fn adler_equals_bytewise_on_every_length_and_split() {
    let mut rng = Rng(0x5137_0012);
    let most = 3 * ADLER_RUN;
    // random bytes and all 0xFF (the largest sums before the remainder)
    let noise: Vec<u8> = (0..most).map(|_| rng.next() as u8).collect();
    let full = vec![0xFFu8; most];
    for data in [&noise, &full] {
        for len in 0..=most {
            let bytes = &data[..len];
            let mut adler = Adler::default();
            // in pieces of random length, like the blocks of a decompressor
            let mut rest = bytes;
            while !rest.is_empty() {
                let n = (rng.next() as usize % 9000).min(rest.len());
                let (head, tail) = rest.split_at(n);
                adler.update(head);
                rest = tail;
            }
            assert_eq!(adler.value(), reference(1, bytes), "length {len}");
        }
    }
}
