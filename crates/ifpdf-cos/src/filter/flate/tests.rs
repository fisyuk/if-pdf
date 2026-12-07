//! adler32 `zlib-rs` = побайтный счёт RFC 1950 (бриф S1-37, Р12, B3).

use super::Adler;

/// Модуль adler32 (RFC 1950, §9).
const ADLER_MOD: u32 = 65_521;
/// Наибольшая порция, после которой суммы adler32 ещё не переполняют `u32`.
const ADLER_RUN: usize = 5_552;

/// Счёт до S1-37: побайтно, остаток — раз в [`ADLER_RUN`] байт.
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
    // случайные байты и одни 0xFF (наибольшие суммы перед остатком)
    let noise: Vec<u8> = (0..most).map(|_| rng.next() as u8).collect();
    let full = vec![0xFFu8; most];
    for data in [&noise, &full] {
        for len in 0..=most {
            let bytes = &data[..len];
            let mut adler = Adler::default();
            // кусками случайной длины, как блоки распаковщика
            let mut rest = bytes;
            while !rest.is_empty() {
                let n = (rng.next() as usize % 9000).min(rest.len());
                let (head, tail) = rest.split_at(n);
                adler.update(head);
                rest = tail;
            }
            assert_eq!(adler.value(), reference(1, bytes), "длина {len}");
        }
    }
}
