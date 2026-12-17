//! The CMYK composite and alpha from plates (brief S1-21, R5 items 2 and 6) and simple antialiasing
//! by averaging k × k blocks (R6).
//!
//! The module is self-contained — only `ifpdf_render`, `ifpdf_plates` and `ifpdf_model`: the tests
//! of `ifpdf-render` include it as is (`#[path]`) and compare the preview composite with the
//! `tiffsep` composite on inputs A2 and A3 (brief, A4).

use ifpdf_model::Warning;
use ifpdf_plates::{Equivalent, composite_row8};
use ifpdf_render::{Plates, Samples};

/// A plane without a CMYK equivalent ('draft'): it is not part of the composite (R5 item 2).
pub const NO_EQUIVALENT: &str = "preview.equivalent";

/// The composite and the alpha on the output grid.
#[derive(Clone, Debug)]
pub struct Composed {
    pub width: u32,
    pub height: u32,
    /// C, M, Y, K per pixel, rows top to bottom: the composite on paper.
    pub cmyk: Vec<u8>,
    /// The composite over the painted subpixels is the colour of the transparent background (R5
    /// item 6; diff review of part 3, C2): each plane is ⌊(Σ + n/2) / n⌋ over the n subpixels of
    /// the block where at least one plane is > 0, and 0 when n = 0. PNG stores the alpha
    /// unassociated (W3C PNG, 3rd ed., §6.2): the pixel colour is the colour of the ink, not of the
    /// ink on paper. `None` means a white background.
    pub ink: Option<Vec<u8>>,
    /// The share of subpixels where at least one plane is > 0 (R5 item 6); `None` means a white
    /// background.
    pub alpha: Option<Vec<u8>>,
    /// [`NO_EQUIVALENT`] is by plate.
    pub warnings: Vec<Warning>,
}

/// The vertical shift of the grids (R6): d = H_k − k·H subpixels. Output row i takes rows k·i + d …
/// k·i + d + k − 1 of the k × ppi raster; there is no horizontal shift.
pub fn shift(h: u32, k: u8, out_h: u32) -> i64 {
    i64::from(h) - i64::from(k.max(1)) * i64::from(out_h)
}

/// Block sums of row `i` of the output of the plane [`Samples`]: at 16 bit a sample is cv ≫ 8, as
/// with 8-bit plates (`research/23` §5.5).
#[allow(clippy::too_many_arguments)]
fn sample_sums(
    samples: &Samples,
    w: u32,
    h: u32,
    k: usize,
    d: i64,
    i: usize,
    origin: usize,
    sums: &mut [u32],
) {
    match samples {
        Samples::U8(v) => block_sums(
            |at| v.get(at).map_or(0, |&s| u32::from(s)),
            w,
            h,
            k,
            d,
            i,
            origin,
            sums,
        ),
        Samples::U16(v) => block_sums(
            |at| v.get(at).map_or(0, |&s| u32::from(s >> 8)),
            w,
            h,
            k,
            d,
            i,
            origin,
            sums,
        ),
    }
}

/// The row of the k × ppi raster that falls into row `i` of the output with the shift `j` (0…k −
/// 1); outside the raster — `None` (paper).
fn source_row(h: u32, k: usize, d: i64, i: usize, j: usize) -> Option<usize> {
    let r = i64::try_from(k * i + j).ok()? + d;
    (0..i64::from(h))
        .contains(&r)
        .then(|| usize::try_from(r).ok())
        .flatten()
}

/// The k × k block sums of row `i` of the output (R6); rows and columns outside the raster are
/// paper (0), the excess on the right is dropped.
#[allow(clippy::too_many_arguments)]
fn block_sums(
    get: impl Fn(usize) -> u32,
    w: u32,
    h: u32,
    k: usize,
    d: i64,
    i: usize,
    origin: usize,
    sums: &mut [u32],
) {
    let width = w as usize;
    sums.fill(0);
    for j in 0..k {
        let Some(r) = source_row(h, k, d, i, j).and_then(|r| r.checked_sub(origin)) else {
            continue;
        };
        let base = r * width;
        for (x, sum) in sums.iter_mut().enumerate() {
            for c in 0..k {
                let col = k * x + c;
                if col < width {
                    *sum += get(base + col);
                }
            }
        }
    }
}

/// The mean rounded to nearest: ⌊(Σ + n/2) / n⌋, at n = 0 — 0.
fn mean(sum: u32, n: u32) -> u8 {
    if n == 0 {
        return 0;
    }
    ((sum + n / 2) / n).min(255) as u8
}

/// An output row on paper (R6): v = ⌊(Σ + k²/2) / k²⌋.
fn on_paper(sums: &[u32], k: usize, out: &mut [u8]) {
    let area = (k * k) as u32;
    for (dst, &sum) in out.iter_mut().zip(sums) {
        *dst = mean(sum, area);
    }
}

/// A `w × h` plane of the k × ppi raster, averaged onto the `out_w × out_h` grid (R6): k × k blocks
/// on the aligned grid, v = ⌊(Σ + k²/2) / k²⌋. The shift is d = h − k·out_h ([`shift`]); rows and
/// columns outside the raster are paper (0). With fewer than `w × h` samples the missing ones are
/// 0. k = 0 counts as 1.
pub fn block_average(plane: &[u8], w: u32, h: u32, k: u8, out_w: u32, out_h: u32) -> Vec<u8> {
    let k8 = k.max(1);
    let k = usize::from(k8);
    let d = shift(h, k8, out_h);
    let row = out_w as usize;
    let mut out = vec![0u8; row * out_h as usize];
    let mut sums = vec![0u32; row];
    if row == 0 {
        return out;
    }
    for (i, line) in out.chunks_exact_mut(row).enumerate() {
        block_sums(
            |at| plane.get(at).map_or(0, |&v| u32::from(v)),
            w,
            h,
            k,
            d,
            i,
            0,
            &mut sums,
        );
        on_paper(&sums, k, line);
    }
    out
}

/// The composite of the plates `plates` (a k × ppi raster) on the `out_w × out_h` grid (a ppi
/// raster).
///
/// - Planes with an equivalent are averaged (R6) and merged by `composite_row8` (R5 item 2); for k
///   = 1 the averaging is the identity.
/// - A plane without an equivalent (only 'draft') is not part of the composite: [`NO_EQUIVALENT`].
///   The shared buffer of free places is not part of the composite: it has no name and no
///   equivalent.
/// - `alpha`: the share of subpixels of the block where at least one plane (named or the shared
///   buffer) is > 0, ⌊(n·255 + k²/2) / k²⌋; for k = 1 it is 0 or 255 (R5 item 6). With it comes
///   [`Composed::ink`]: the same planes, averaged over those n subpixels.
pub fn compose(plates: &Plates, k: u8, out_w: u32, out_h: u32, alpha: bool) -> Composed {
    compose_polled(plates, k, out_w, out_h, alpha, &ifpdf_host::Cancel::new())
}

/// [`compose`] polling the cancel flag of the run once per preview row (brief S1-174, D4 item 4):
/// once it is set, no more rows are combined, and the caller's result is `render.cancelled`.
pub(crate) fn compose_polled(
    plates: &Plates,
    k: u8,
    out_w: u32,
    out_h: u32,
    alpha: bool,
    cancel: &ifpdf_host::Cancel,
) -> Composed {
    let mut composer =
        Composer::new(plates, plates.height, k, out_w, out_h, alpha).with_cancel(cancel.clone());
    composer.rows(plates, 0);
    composer.finish()
}

/// Where [`Composer`] puts the preview rows (brief S1-181 P1, step 4): whole-page buffers
/// ([`Whole`], for [`compose`] and the preview) or a consumer that takes each finished row and
/// keeps no whole composite.
pub trait Out {
    /// The buffers of preview row `i`: C, M, Y, K (4·w bytes) and, with alpha, the composite over
    /// the painted subpixels (4·w) and the alpha (w). The composer overwrites every byte of them.
    fn row(&mut self, i: usize) -> RowBuffers<'_>;

    /// Row `i` is complete in the buffers of [`Out::row`]; rows come in order, each once.
    fn done(&mut self, i: usize);

    /// The consumer takes the averaged plane rows ([`Out::plane`]) instead of the composite rows
    /// (brief S1-190, step 2): then [`Out::row`] is never called, and no composite, ink composite
    /// or alpha is built.
    const PLANES: bool = false;

    /// With [`Out::PLANES`], the buffer of output row `i` (w bytes) of plane `p`: the named planes
    /// in order, then the shared buffer; `None` past the last plane. The composer overwrites
    /// every byte of it.
    fn plane(&mut self, _p: usize, _i: usize) -> Option<&mut [u8]> {
        None
    }
}

/// The buffers of one preview row ([`Out::row`]): C, M, Y, K; the ink composite; the alpha.
pub type RowBuffers<'a> = (
    Option<&'a mut [u8]>,
    Option<&'a mut [u8]>,
    Option<&'a mut [u8]>,
);

/// The whole-page composite, ink composite and alpha: rows to which no raster rows arrived stay
/// paper.
pub struct Whole {
    row: usize,
    cmyk: Vec<u8>,
    ink: Option<Vec<u8>>,
    opacity: Option<Vec<u8>>,
}

impl Out for Whole {
    fn row(&mut self, i: usize) -> RowBuffers<'_> {
        let row = self.row;
        (
            self.cmyk.get_mut(4 * i * row..4 * (i + 1) * row),
            self.ink
                .as_mut()
                .and_then(|c| c.get_mut(4 * i * row..4 * (i + 1) * row)),
            self.opacity
                .as_mut()
                .and_then(|a| a.get_mut(i * row..(i + 1) * row)),
        )
    }

    fn done(&mut self, _i: usize) {}
}

/// Rows `from..to` of a raster `width` samples wide, copied from `parts` (each with its first
/// row), which hold them in row order (brief S1-234 P1, D1 (c)): the planes, names and shared
/// buffer of the first part.
fn copy_rows(parts: &[(usize, &Plates)], from: usize, to: usize, width: u32) -> Plates {
    let Some((_, head)) = parts.first() else {
        return Plates {
            width,
            height: 0,
            bits: ifpdf_render::Bits::Eight,
            planes: Vec::new(),
            capacity: 0,
            free: 0,
            shared: None,
        };
    };
    let w = width as usize;
    let n = to.saturating_sub(from);
    let copy = |pick: &dyn Fn(&Plates) -> Option<&Samples>, like: &Samples| -> Samples {
        fn take<T: Copy>(
            parts: &[(usize, &Plates)],
            pick: &dyn Fn(&Plates) -> Option<&[T]>,
            (from, to, w, n): (usize, usize, usize, usize),
        ) -> Vec<T> {
            let mut all = Vec::with_capacity(n * w);
            for (origin, plates) in parts {
                let r0 = from.max(*origin);
                let r1 = to.min(origin + plates.height as usize);
                if r0 >= r1 {
                    continue;
                }
                if let Some(rows) =
                    pick(plates).and_then(|s| s.get((r0 - origin) * w..(r1 - origin) * w))
                {
                    all.extend_from_slice(rows);
                }
            }
            all
        }
        let span = (from, to, w, n);
        match like {
            Samples::U8(_) => Samples::U8(take(
                parts,
                &|p| match pick(p) {
                    Some(Samples::U8(v)) => Some(v.as_slice()),
                    _ => None,
                },
                span,
            )),
            Samples::U16(_) => Samples::U16(take(
                parts,
                &|p| match pick(p) {
                    Some(Samples::U16(v)) => Some(v.as_slice()),
                    _ => None,
                },
                span,
            )),
        }
    };
    Plates {
        width,
        height: n as u32,
        bits: head.bits,
        planes: head
            .planes
            .iter()
            .enumerate()
            .map(|(k, plane)| ifpdf_render::Plane {
                name: plane.name.clone(),
                samples: copy(
                    &|p| p.planes.get(k).map(|plane| &plane.samples),
                    &plane.samples,
                ),
                equivalent: plane.equivalent,
            })
            .collect(),
        capacity: head.capacity,
        free: head.free,
        shared: head
            .shared
            .as_ref()
            .map(|like| copy(&|p| p.shared.as_ref(), like)),
    }
}

/// Streaming composite (brief S1-36, step 12): the rows of the k × ppi raster arrive by render
/// passes ([`Composer::feed`]), a preview row is combined as soon as all its raster rows have
/// arrived — the same bytes as [`compose`] over the whole page. Only the tail of a pass is kept —
/// the rows the next preview row needs. The rows go to `O` ([`Out`]).
pub struct Composer<O: Out = Whole> {
    k: usize,
    w: u32,
    /// The height of the k × ppi raster of the whole page.
    h: u32,
    d: i64,
    out_h: u32,
    row: usize,
    /// The alpha and the composite over the painted subpixels are computed.
    alpha: bool,
    out: O,
    warnings: Vec<Warning>,
    /// The next preview row.
    next: usize,
    /// The arrived raster rows that are still needed: the first row and the rows.
    held: Option<(usize, Plates)>,
    /// The cancel flag of the run (brief S1-174, D4 item 4): polled once per preview row; once it
    /// is set, no more rows are combined, and the caller's result is `render.cancelled`.
    cancel: ifpdf_host::Cancel,
}

impl Composer {
    /// The page composer: `head` — the plates (names, equivalents; the samples are not needed), `h`
    /// — the height of the k × ppi raster of the whole page.
    pub fn new(head: &Plates, h: u32, k: u8, out_w: u32, out_h: u32, alpha: bool) -> Composer {
        let row = out_w as usize;
        let whole = Whole {
            row,
            cmyk: vec![0u8; 4 * row * out_h as usize],
            ink: alpha.then(|| vec![0u8; 4 * row * out_h as usize]),
            opacity: alpha.then(|| vec![0u8; row * out_h as usize]),
        };
        Composer::with_out(head, h, k, out_w, out_h, alpha, whole)
    }

    /// The result: preview rows to which no raster rows arrived are paper.
    pub fn finish(self) -> Composed {
        Composed {
            width: self.row as u32,
            height: self.out_h,
            cmyk: self.out.cmyk,
            ink: self.out.ink,
            alpha: self.out.opacity,
            warnings: self.warnings,
        }
    }
}

impl<O: Out> Composer<O> {
    /// The page composer handing its rows to `out` (brief S1-181 P1, step 4); the arguments are
    /// those of [`Composer::new`].
    pub fn with_out(
        head: &Plates,
        h: u32,
        k: u8,
        out_w: u32,
        out_h: u32,
        alpha: bool,
        out: O,
    ) -> Composer<O> {
        let k8 = k.max(1);
        let row = out_w as usize;
        let warnings = head
            .planes
            .iter()
            .filter(|plane| plane.equivalent.is_none())
            .map(|plane| Warning {
                code: NO_EQUIVALENT,
                text: format!(
                    "plate {} has no CMYK equivalent ('draft'): it is not included in the composite and the preview",
                    String::from_utf8_lossy(plane.name.as_bytes())
                ),
                object: None,
                offset: None,
            })
            .collect();
        Composer {
            k: usize::from(k8),
            w: head.width,
            h,
            d: shift(h, k8, out_h),
            out_h,
            row,
            alpha,
            out,
            warnings,
            next: if row == 0 { out_h as usize } else { 0 },
            held: None,
            cancel: ifpdf_host::Cancel::new(),
        }
    }

    /// The composer polling `cancel` (brief S1-174, D4 item 4).
    pub(crate) fn with_cancel(mut self, cancel: ifpdf_host::Cancel) -> Composer<O> {
        self.cancel = cancel;
        self
    }

    /// Raster rows from `y0` (in row order): all preview rows whose raster rows have arrived are
    /// combined; the tail the next preview row needs is kept until the next call. A chunk is
    /// never appended to the tail (brief S1-234 P1, D1 (c)): a preview row whose raster rows
    /// straddle the tail and the chunk is combined from a copy of only those rows, the others from
    /// the chunk itself, and the new tail is a copy of the rows the next preview row needs.
    pub fn feed(&mut self, y0: u32, rows: Plates) {
        let at = y0 as usize;
        let end = at + rows.height as usize;
        let tail = self.held.take();
        if let Some((origin, tail)) = &tail {
            // The straddling preview rows read fewer than k rows of the chunk.
            let reach = end.min(at + self.k.saturating_sub(1));
            let joined = copy_rows(&[(*origin, tail), (at, &rows)], *origin, reach, self.w);
            self.rows(&joined, *origin);
        }
        if self.next >= self.out_h as usize {
            return;
        }
        if tail.is_none() || self.first() >= at {
            self.rows(&rows, at);
            if self.next >= self.out_h as usize {
                return;
            }
        }
        // The rows the next preview row needs, up to the chunk's end.
        let first = self.first().min(end);
        let parts: Vec<(usize, &Plates)> = match &tail {
            Some((origin, tail)) => vec![(*origin, tail), (at, &rows)],
            None => vec![(at, &rows)],
        };
        let from = first.max(parts.first().map_or(at, |(origin, _)| *origin));
        self.held = Some((from, copy_rows(&parts, from, end, self.w)));
    }

    /// The first raster row the next preview row needs (0 above the raster).
    fn first(&self) -> usize {
        usize::try_from((self.k * self.next) as i64 + self.d).unwrap_or(0)
    }

    /// Preview rows from `self.next` whose raster rows are in `plates` with the first row `origin`
    /// (or outside the raster).
    pub(crate) fn rows(&mut self, plates: &Plates, origin: usize) {
        if O::PLANES {
            self.plane_rows(plates, origin);
            return;
        }
        let (k, w, h, d, row) = (self.k, self.w, self.h, self.d, self.row);
        let end = origin + plates.height as usize;
        let inked: Vec<(&Samples, Equivalent)> = plates
            .planes
            .iter()
            .filter_map(|p| p.equivalent.map(|e| (&p.samples, Equivalent(e))))
            .collect();
        let all: Vec<&Samples> = plates
            .planes
            .iter()
            .map(|p| &p.samples)
            .chain(plates.shared.as_ref())
            .collect();
        let alpha = self.alpha;
        let mut sums = vec![0u32; row];
        let mut counts = vec![0u32; row];
        let mut lines: Vec<Vec<u8>> = vec![vec![0u8; row]; inked.len()];
        let mut ink_lines: Vec<Vec<u8>> = vec![vec![0u8; row]; if alpha { inked.len() } else { 0 }];
        let mut any = vec![false; w as usize];
        while self.next < self.out_h as usize {
            if self.cancel.is_cancelled() {
                break;
            }
            let i = self.next;
            // The last raster row of this preview row has arrived (or is outside the raster).
            let last = (k * i + k - 1) as i64 + d;
            if last >= 0 && last < i64::from(h) && last >= end as i64 {
                break;
            }
            let (cmyk_row, ink_row, alpha_row) = self.out.row(i);
            if let Some(alpha_row) = alpha_row {
                coverage_row(
                    &all,
                    w,
                    h,
                    k,
                    d,
                    i,
                    origin,
                    &mut any,
                    &mut counts,
                    alpha_row,
                );
            }
            for (p, ((samples, _), line)) in inked.iter().zip(lines.iter_mut()).enumerate() {
                sample_sums(samples, w, h, k, d, i, origin, &mut sums);
                on_paper(&sums, k, line);
                if let Some(line) = ink_lines.get_mut(p) {
                    for ((dst, &sum), &n) in line.iter_mut().zip(&sums).zip(&counts) {
                        *dst = mean(sum, n);
                    }
                }
            }
            if let Some(out) = cmyk_row {
                composite_row8(&with_equivalents(&lines, &inked), out);
            }
            if let Some(ink_row) = ink_row {
                composite_row8(&with_equivalents(&ink_lines, &inked), ink_row);
            }
            self.out.done(i);
            self.next += 1;
        }
    }

    /// The rows of [`Composer::rows`] for a consumer of plane rows ([`Out::PLANES`]): every plane,
    /// the shared buffer last, averaged into its row by the calls the composite uses.
    fn plane_rows(&mut self, plates: &Plates, origin: usize) {
        let (k, w, h, d, row) = (self.k, self.w, self.h, self.d, self.row);
        let end = origin + plates.height as usize;
        let all: Vec<&Samples> = plates
            .planes
            .iter()
            .map(|p| &p.samples)
            .chain(plates.shared.as_ref())
            .collect();
        let mut sums = vec![0u32; row];
        while self.next < self.out_h as usize {
            if self.cancel.is_cancelled() {
                break;
            }
            let i = self.next;
            // The last raster row of this preview row has arrived (or is outside the raster).
            let last = (k * i + k - 1) as i64 + d;
            if last >= 0 && last < i64::from(h) && last >= end as i64 {
                break;
            }
            for (p, samples) in all.iter().enumerate() {
                if let Some(line) = self.out.plane(p, i) {
                    sample_sums(samples, w, h, k, d, i, origin, &mut sums);
                    on_paper(&sums, k, line);
                }
            }
            self.out.done(i);
            self.next += 1;
        }
    }

    /// The rows to which no raster rows arrived go to the consumer as paper (polling the cancel
    /// flag per row, as [`Composer::feed`] does); the consumer and the [`NO_EQUIVALENT`] warnings.
    pub fn into_out(mut self) -> (O, Vec<Warning>) {
        while self.next < self.out_h as usize && !self.cancel.is_cancelled() {
            if O::PLANES {
                let mut p = 0;
                while let Some(buffer) = self.out.plane(p, self.next) {
                    buffer.fill(0);
                    p += 1;
                }
            } else {
                let (cmyk, ink, alpha) = self.out.row(self.next);
                for buffer in [cmyk, ink, alpha].into_iter().flatten() {
                    buffer.fill(0);
                }
            }
            self.out.done(self.next);
            self.next += 1;
        }
        (self.out, self.warnings)
    }
}

/// Plane rows with their equivalents — the input of `composite_row8`.
fn with_equivalents<'a>(
    lines: &'a [Vec<u8>],
    inked: &[(&Samples, Equivalent)],
) -> Vec<(&'a [u8], Equivalent)> {
    lines
        .iter()
        .zip(inked)
        .map(|(line, (_, e))| (line.as_slice(), *e))
        .collect()
}

/// The alpha row: the subpixels of a block where at least one plane is > 0; their count is in
/// `sums`.
#[allow(clippy::too_many_arguments)]
fn coverage_row(
    planes: &[&Samples],
    w: u32,
    h: u32,
    k: usize,
    d: i64,
    i: usize,
    origin: usize,
    any: &mut [bool],
    sums: &mut [u32],
    out: &mut [u8],
) {
    let width = w as usize;
    let area = (k * k) as u32;
    sums.fill(0);
    for j in 0..k {
        let Some(r) = source_row(h, k, d, i, j).and_then(|r| r.checked_sub(origin)) else {
            continue;
        };
        let base = r * width;
        any.fill(false);
        for plane in planes {
            match plane {
                Samples::U8(v) => {
                    let src = v.get(base..base + width).unwrap_or_default();
                    for (hit, &s) in any.iter_mut().zip(src) {
                        *hit |= s > 0;
                    }
                }
                Samples::U16(v) => {
                    let src = v.get(base..base + width).unwrap_or_default();
                    for (hit, &s) in any.iter_mut().zip(src) {
                        *hit |= s >> 8 > 0;
                    }
                }
            }
        }
        for (x, sum) in sums.iter_mut().enumerate() {
            for c in 0..k {
                if any.get(k * x + c).copied().unwrap_or(false) {
                    *sum += 1;
                }
            }
        }
    }
    for (dst, &n) in out.iter_mut().zip(sums.iter()) {
        *dst = ((n * 255 + area / 2) / area).min(255) as u8;
    }
}
