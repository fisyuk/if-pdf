//! A colour key — `/Mask` as an array (`research/24` §5.3).

use crate::numbers::sample;
use crate::{Error, not_ready, repair};

/// A prepared key: the sample ranges before `/Decode` by component.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColorKey {
    ranges: Vec<(u32, u32)>,
    bits: u8,
    /// 16 bits: comparison with the `frac` of the sample (a gs bug, §5.3); the rollback compares
    /// with the sample.
    frac16: bool,
}

/// The key pair (min, max) in units of `bits` bits (the pdfi preparation, §5.3): fractional →
/// (int64)(v + 0.5) (M16); for 1-bit Indexed — the first number out of range cancels the key, the
/// second — 1 (M24); for 1 bit — a pair with a number out of range: different ones cancel the key,
/// equal ones are taken & 1 (M19, M20); otherwise — v & (2^bits − 1) (M15). `None` — the key is
/// cancelled. Shared by the native path and JPX precision p (`jpx::key_numbers`; short review of
/// the JPX precision fixes, item 2). The numbers are non-negative and not NaN (checked by
/// [`ColorKey::new`]).
pub(crate) fn pair_of(lo: f64, hi: f64, bits: u8, indexed: bool) -> Option<(u64, u64)> {
    let max = (1u64 << bits.clamp(1, 16)) - 1;
    let whole = |v: f64| -> u64 {
        if v.fract() != 0.0 {
            (v + 0.5) as i64 as u64
        } else {
            v as u64
        }
    };
    let (mut lo, mut hi) = (whole(lo), whole(hi));
    if bits == 1 && indexed {
        if lo > max {
            return None;
        }
        if hi > max {
            hi = 1;
        }
    } else if bits == 1 {
        if lo > max || hi > max {
            if lo != hi {
                return None;
            }
            lo &= 1;
            hi &= 1;
        }
    } else {
        lo &= max;
        hi &= max;
    }
    Some((lo, hi))
}

impl ColorKey {
    /// The key from the numbers of `/Mask` (the pdfi preparation, §5.3). `Ok(None)` means the key
    /// has no effect (shorter than 2·n, min > max, cancelled by the 1-bit rule). `frac16` is the gs
    /// 16-bit rule.
    pub fn new(
        numbers: &[f64],
        bits: u8,
        components: usize,
        indexed: bool,
        frac16: bool,
    ) -> Result<Option<ColorKey>, Error> {
        if numbers.len() < 2 * components {
            return Ok(None);
        }
        if numbers.len() > 2 * components {
            return Err(not_ready("/Mask is longer than 2·n"));
        }
        if numbers.iter().any(|v| v.is_nan() || *v < 0.0) {
            return Err(repair("/Mask with a negative number: not drawn (M8)"));
        }
        let mut ranges = Vec::with_capacity(components);
        for pair in numbers.chunks(2) {
            let (Some(&lo), Some(&hi)) = (pair.first(), pair.get(1)) else {
                return Ok(None);
            };
            let Some(range) = pair_of(lo, hi, bits, indexed) else {
                return Ok(None);
            };
            ranges.push(range);
        }
        // M14: min > max for some component — no key.
        if ranges.iter().any(|(lo, hi)| lo > hi) {
            return Ok(None);
        }
        if bits == 16 && frac16 {
            // §5.3: the number k → (int16)(8·k), extended to an unsigned 32-bit.
            let wide = |k: u64| u64::from((k as u32).wrapping_mul(8) as u16 as i16 as i32 as u32);
            for range in &mut ranges {
                *range = (wide(range.0), wide(range.1));
            }
        }
        Ok(Some(ColorKey {
            ranges: ranges
                .into_iter()
                .map(|(lo, hi)| (lo as u32, hi as u32))
                .collect(),
            bits,
            frac16,
        }))
    }

    /// Pixel `x` of the row is not painted: each component is in its range (M13, M23).
    pub fn hides(&self, row: &[u8], x: u32) -> bool {
        let comps = self.ranges.len();
        self.ranges.iter().enumerate().all(|(c, &(lo, hi))| {
            let v = sample(row, x as usize * comps + c, self.bits);
            let v = if self.bits == 16 && self.frac16 {
                (32760 * (v + 1)) >> 16
            } else {
                v
            };
            (lo..=hi).contains(&v)
        })
    }
}
