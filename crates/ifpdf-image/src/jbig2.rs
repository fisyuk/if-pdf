//! JBIG2 (`research/24` §6.3; brief S1-17, R12): an own scan of the segment headers (T.88 §7.2)
//! before decompression, then `hayro-jbig2` with `strict: false` (as gs: a truncation — a
//! default-colour page, garbage in `/JBIG2Globals` skipped) and a second parse with `strict: true`
//! for a class 2 warning.

use hayro_jbig2::{DecodeSettings, Decoder, Globals, Page};

use crate::{Error, Notes, not_ready};

/// The largest side that `hayro-jbig2` takes without a memory budget (R12).
const MAX_SIDE: u32 = 65_535;

/// The memory of `hayro-jbig2` per segment header, bytes: the parse's `Vec<Segment>` — 64 bytes per
/// segment, the capacity grows by doubling, at a move the old and new buffers live together (3 ×
/// 64); the stable-sort buffer by number is smaller. Measurement: 192.0 bytes per segment at 2^21 +
/// 1 segments (`measurements.md`, M5; re-review of the part 1 fixes, finding 3).
const SEGMENT_BYTES: u64 = 192;

/// The sum of generic region areas — no more than so many page areas (re-review of the part 1
/// fixes, finding 1; coordinator decision — k = 4): `hayro-jbig2` decompresses each region whole
/// and is not interrupted, the time grows with the number of regions. The M5 fixtures reach 2.000
/// (overlapping regions), the JBIG2 corpus has none — a margin of two times (`measurements.md`,
/// M5).
const REGION_AREA_PAGES: u64 = 4;

/// A `hayro-jbig2` raster w × h, bytes: a row is u32 words, 4·⌈w/32⌉ (`bitmap.rs`, `Word`;
/// re-review of the part 1 fixes, finding 2).
fn raster(w: u32, h: u32) -> u64 {
    4 * u64::from(w).div_ceil(32) * u64::from(h)
}

/// The result of the segment scan.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Scan {
    /// The width, height and default pixel from the page information.
    pub page: Option<(u32, u32, bool)>,
    /// Page information segments (48).
    pub pages: u32,
    /// The largest raster of an immediate generic region (38, 39), bytes 4·⌈w/32⌉·h.
    pub region: u64,
    /// The sum of the rasters of intermediate generic regions (36), bytes 4·⌈w/32⌉·h: `hayro-jbig2`
    /// keeps them to the end of the page.
    pub kept_regions: u64,
    /// The largest region area, in pixels.
    pub region_area: u64,
    /// The sum of region areas, in pixels.
    pub regions_area: u64,
    /// The stream is cut off at a segment header or data.
    pub truncated: bool,
    /// Segments.
    pub segments: u32,
    /// References to other segments (T.88 §7.2.5): `hayro-jbig2` holds them as u32 words.
    pub refs: u64,
}

impl Scan {
    /// The decompression output: the page row bytes ⌈W/8⌉·H.
    pub fn page_bytes(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| u64::from(w).div_ceil(8) * u64::from(h))
    }

    /// The decompression work, in pixels: the page and the regions, two parses (soft and strict):
    /// the `image_work` unit (diff review of S1-17 part 3, item 3; calibration: `measurements.md`).
    pub fn work(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| u64::from(w) * u64::from(h))
            .saturating_add(self.regions_area)
            .saturating_mul(2)
    }

    /// The memory of the `hayro-jbig2` segment headers, bytes: 192 per segment and 4 per reference.
    pub fn headers(&self) -> u64 {
        u64::from(self.segments)
            .saturating_mul(SEGMENT_BYTES)
            .saturating_add(self.refs.saturating_mul(4))
    }

    /// The decompression memory, bytes: the `hayro-jbig2` page raster and the page row bytes of the
    /// soft and strict parses (3 page rasters 4·⌈W/32⌉·H), the region rasters, the segment headers.
    pub fn memory(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| raster(w, h))
            .saturating_mul(3)
            .saturating_add(self.region)
            .saturating_add(self.kept_regions)
            .saturating_add(self.headers())
    }
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_be_bytes)
}

/// A scan of the segments of the embedded organization (T.88 §7.2, ISO 32000-1 §7.4.7): the kinds
/// other than generic region (36, 38, 39), page information (48), end of page, stripe and file
/// (49–51), profiles (52) and extensions (62) are R7+, while `hayro-jbig2` has no memory budget; a
/// page or region side above 65 535 is R7+; an immediate generic region of length 0xFFFFFFFF is
/// R7+. More than one page information and a region larger than the page by area are R7+:
/// `hayro-jbig2` takes the page with the lowest segment number and allocates the region raster by
/// its sides, bypassing the memory estimate by page (diff review part 1, item 3). A sum of region
/// areas above 4 page areas is R7+: the decompression time (re-review of the fixes, finding 1).
pub fn scan(data: &[u8]) -> Result<Scan, Error> {
    let mut scan = Scan::default();
    let mut pos = 0usize;
    while pos < data.len() {
        let Some(number) = be32(data, pos) else {
            scan.truncated = true;
            break;
        };
        let (Some(&flags), Some(&refer)) = (data.get(pos + 4), data.get(pos + 5)) else {
            scan.truncated = true;
            break;
        };
        let kind = flags & 0x3f;
        let mut at = pos + 5;
        let count = match refer >> 5 {
            7 => {
                let Some(long) = be32(data, at) else {
                    scan.truncated = true;
                    break;
                };
                let count = (long & 0x1fff_ffff) as usize;
                at += 4 + (count + 1).div_ceil(8);
                count
            }
            5 | 6 => {
                // A wrong number of references: not a segment — garbage, like a truncation (K26).
                scan.truncated = true;
                break;
            }
            short => {
                at += 1;
                usize::from(short)
            }
        };
        let size = if number <= 256 {
            1
        } else if number <= 65_536 {
            2
        } else {
            4
        };
        at = at.saturating_add(count.saturating_mul(size));
        at = at.saturating_add(if flags & 0x40 != 0 { 4 } else { 1 });
        let Some(length) = be32(data, at) else {
            scan.truncated = true;
            break;
        };
        at += 4;
        match kind {
            36 | 38 | 39 | 48..=52 | 62 => {}
            other => return Err(not_ready(format!("JBIG2: segment of kind {other}"))),
        }
        if length == u32::MAX {
            return Err(not_ready(
                "JBIG2: immediate generic region of unknown length (0xFFFFFFFF)",
            ));
        }
        let body = data.get(at..).unwrap_or_default();
        if matches!(kind, 36 | 38 | 39 | 48) {
            let (Some(w), Some(h)) = (be32(body, 0), be32(body, 4)) else {
                scan.truncated = true;
                break;
            };
            if w > MAX_SIDE || h > MAX_SIDE {
                return Err(not_ready(format!(
                    "JBIG2: side of {} is greater than 65 535",
                    if kind == 48 { "the page" } else { "the region" }
                )));
            }
            // Generic region flags (T.88 §7.4.6.2) after the 17 bytes of region information:
            // EXTTEMPLATE (bit 4) — hayro-jbig2 diverges from gs on all three streams of
            // `hayro-jbig2/tests` (M5, test codecs.rs).
            if kind != 48 && body.get(17).is_some_and(|f| f & 0x10 != 0) {
                return Err(not_ready(
                    "JBIG2: generic region with an extended template (EXTTEMPLATE)",
                ));
            }
            if kind == 48 {
                scan.pages += 1;
                if scan.page.is_none() {
                    let default_one = body.get(16).is_some_and(|f| f & 0x04 != 0);
                    scan.page = Some((w, h, default_one));
                }
            } else {
                let bytes = raster(w, h);
                let area = u64::from(w) * u64::from(h);
                scan.region_area = scan.region_area.max(area);
                scan.regions_area = scan.regions_area.saturating_add(area);
                if kind == 36 {
                    scan.kept_regions = scan.kept_regions.saturating_add(bytes);
                } else {
                    scan.region = scan.region.max(bytes);
                }
            }
        }
        scan.segments = scan.segments.saturating_add(1);
        scan.refs = scan.refs.saturating_add(count as u64);
        let end = at as u64 + u64::from(length);
        if end > data.len() as u64 {
            scan.truncated = true;
            break;
        }
        pos = end as usize;
    }
    if scan.pages > 1 {
        return Err(not_ready(format!(
            "JBIG2: {} page information segments, more than one",
            scan.pages
        )));
    }
    if let Some((w, h, _)) = scan.page {
        let page = u64::from(w) * u64::from(h);
        if scan.region_area > page {
            return Err(not_ready("JBIG2: region is larger than the page by area"));
        }
        if scan.regions_area > REGION_AREA_PAGES * page {
            return Err(not_ready(format!(
                "JBIG2: sum of region areas is greater than {REGION_AREA_PAGES} page areas"
            )));
        }
    }
    Ok(scan)
}

/// The page's row bytes: bit 1 is white (the raster is inverted, K22).
struct Sink {
    out: Vec<u8>,
    stride: usize,
    row: usize,
    x: usize,
    cap: usize,
}

impl Sink {
    fn put(&mut self, black: bool, count: usize) {
        if !black {
            for i in self.x..self.x + count {
                let at = self.row * self.stride + i / 8;
                if at < self.cap
                    && let Some(byte) = self.out.get_mut(at)
                {
                    *byte |= 0x80 >> (i % 8);
                }
            }
        }
        self.x += count;
    }
}

impl Decoder for Sink {
    fn push_pixel(&mut self, black: bool) {
        self.put(black, 1);
    }
    fn push_pixel_chunk(&mut self, black: bool, chunk_count: u32) {
        self.put(black, 8 * chunk_count as usize);
    }
    fn next_line(&mut self) {
        self.row += 1;
        self.x = 0;
    }
}

/// A page of the parsed stream in row bytes ⌈W/8⌉ and its width.
fn run(data: &[u8], globals: Option<&[u8]>, strict: bool) -> Option<(Vec<u8>, u32)> {
    let settings = DecodeSettings { strict };
    let globals = match globals {
        Some(bytes) => Some(Globals::new(bytes, &settings).ok()?),
        None => None,
    };
    let page = Page::new_embedded(data, globals.as_ref(), &settings).ok()?;
    let (w, h) = (page.width(), page.height());
    let stride = (w as usize).div_ceil(8);
    let cap = stride * h as usize;
    let mut sink = Sink {
        out: vec![0; cap],
        stride,
        row: 0,
        x: 0,
        cap,
    };
    page.decode(&mut sink).ok()?;
    Some((sink.out, w))
}

/// Page decompression: row bytes ⌈W/8⌉ (bit 1 is white). `page` — the data scan, `globals_scan` —
/// the `/JBIG2Globals` scan.
pub(crate) fn decode(
    data: &[u8],
    globals: Option<&[u8]>,
    page: &Scan,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    let Some((w, h, default_one)) = page.page else {
        return Err(not_ready("JBIG2 without page information"));
    };
    // Garbage in `/JBIG2Globals` that the parse rejects is skipped in gs (K26).
    let mut globals = globals;
    if let Some(bytes) = globals
        && Globals::new(bytes, &DecodeSettings { strict: false }).is_err()
    {
        notes.warn("JBIG2: /JBIG2Globals not parsed: skipped (K26)");
        globals = None;
    }
    let lax = run(data, globals, false);
    let strict = run(data, globals, true);
    match (lax, strict) {
        (Some((bytes, width)), strict) => {
            if width != w {
                return Err(not_ready(
                    "JBIG2: decompressed page width is not equal to the declared one",
                ));
            }
            if strict.as_ref().map(|(s, _)| s) != Some(&bytes) {
                notes.warn("JBIG2: stream with violations, drawn as gs does (M5)");
            }
            Ok(bytes)
        }
        (None, _) => {
            // K25: a truncated stream — a default-colour page, without a gs message.
            notes.warn("JBIG2: stream truncated: a page of the default colour (K25)");
            let stride = (w as usize).div_ceil(8);
            Ok(vec![
                if default_one { 0x00 } else { 0xFF };
                stride * h as usize
            ])
        }
    }
}
