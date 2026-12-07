//! Композит CMYK и альфа из пластин (бриф S1-21, Р5 п. 2 и п. 6) и простое сглаживание
//! усреднением блоков k × k (Р6).
//!
//! Модуль самодостаточен — только `ifpdf_render`, `ifpdf_plates` и `ifpdf_model`: тесты
//! `ifpdf-render` подключают его как есть (`#[path]`) и сверяют композит превью с
//! композитом `tiffsep` на входах A2 и A3 (бриф, A4).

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
/// k·i + d + k − 1 of the k × dpi raster; there is no horizontal shift.
pub fn shift(h: u32, k: u8, out_h: u32) -> i64 {
    i64::from(h) - i64::from(k.max(1)) * i64::from(out_h)
}

/// Суммы блоков строки `i` выхода плоскости [`Samples`]: у 16 бит отсчёт — cv ≫ 8, как у
/// пластин 8 бит (`research/23` §5.5).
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

/// Строка растра k × dpi, попадающая в строку `i` выхода со сдвигом `j` (0…k − 1); вне
/// растра — `None` (бумага).
fn source_row(h: u32, k: usize, d: i64, i: usize, j: usize) -> Option<usize> {
    let r = i64::try_from(k * i + j).ok()? + d;
    (0..i64::from(h))
        .contains(&r)
        .then(|| usize::try_from(r).ok())
        .flatten()
}

/// Суммы блоков k × k строки `i` выхода (Р6); строки и столбцы вне растра — бумага (0),
/// лишние справа отбрасываются.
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

/// Среднее с округлением к ближайшему: ⌊(Σ + n/2) / n⌋, при n = 0 — 0.
fn mean(sum: u32, n: u32) -> u8 {
    if n == 0 {
        return 0;
    }
    ((sum + n / 2) / n).min(255) as u8
}

/// Строка выхода на бумаге (Р6): v = ⌊(Σ + k²/2) / k²⌋.
fn on_paper(sums: &[u32], k: usize, out: &mut [u8]) {
    let area = (k * k) as u32;
    for (dst, &sum) in out.iter_mut().zip(sums) {
        *dst = mean(sum, area);
    }
}

/// A `w × h` plane of the k × dpi raster, averaged onto the `out_w × out_h` grid (R6): k × k blocks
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

/// The composite of the plates `plates` (a k × dpi raster) on the `out_w × out_h` grid (a dpi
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
    let mut composer = Composer::new(plates, plates.height, k, out_w, out_h, alpha);
    composer.rows(plates, 0);
    composer.finish()
}

/// Композит потоком (бриф S1-36, шаг 12): строки растра k × dpi приходят проходами рендера
/// ([`Composer::feed`]), строка превью сводится, как только пришли все её строки растра,
/// — те же байты, что [`compose`] по всей странице. Держится только хвост прохода — строки,
/// нужные следующей строке превью.
pub struct Composer {
    k: usize,
    w: u32,
    /// Высота растра k × dpi всей страницы.
    h: u32,
    d: i64,
    out_h: u32,
    row: usize,
    cmyk: Vec<u8>,
    ink: Option<Vec<u8>>,
    opacity: Option<Vec<u8>>,
    warnings: Vec<Warning>,
    /// Следующая строка превью.
    next: usize,
    /// Пришедшие строки растра, ещё нужные: первая строка и строки.
    held: Option<(usize, Plates)>,
}

impl Composer {
    /// Композитор страницы: `head` — пластины (имена, эквиваленты; отсчёты не нужны),
    /// `h` — высота растра k × dpi всей страницы.
    pub fn new(head: &Plates, h: u32, k: u8, out_w: u32, out_h: u32, alpha: bool) -> Composer {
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
            cmyk: vec![0u8; 4 * row * out_h as usize],
            ink: alpha.then(|| vec![0u8; 4 * row * out_h as usize]),
            opacity: alpha.then(|| vec![0u8; row * out_h as usize]),
            warnings,
            next: if row == 0 { out_h as usize } else { 0 },
            held: None,
        }
    }

    /// Строки растра с `y0` (по порядку строк): сводятся все строки превью, чьи строки
    /// растра пришли; хвост, нужный следующей строке превью, держится до следующего вызова.
    pub fn feed(&mut self, y0: u32, rows: Plates) {
        let (origin, plates) = match self.held.take() {
            None => (y0 as usize, rows),
            Some((origin, mut held)) => {
                let append = |all: &mut Samples, part: &Samples| match (all, part) {
                    (Samples::U8(all), Samples::U8(part)) => all.extend_from_slice(part),
                    (Samples::U16(all), Samples::U16(part)) => all.extend_from_slice(part),
                    _ => {}
                };
                for (plane, part) in held.planes.iter_mut().zip(&rows.planes) {
                    append(&mut plane.samples, &part.samples);
                }
                if let (Some(all), Some(part)) = (&mut held.shared, &rows.shared) {
                    append(all, part);
                }
                held.height += rows.height;
                (origin, held)
            }
        };
        self.rows(&plates, origin);
        if self.next >= self.out_h as usize {
            return;
        }
        // Первая строка растра, нужная следующей строке превью.
        let first = usize::try_from((self.k * self.next) as i64 + self.d).unwrap_or(0);
        let drop = first.saturating_sub(origin).min(plates.height as usize);
        let mut plates = plates;
        let width = self.w as usize;
        let cut = |samples: &mut Samples| match samples {
            Samples::U8(v) => {
                v.drain(..(drop * width).min(v.len()));
                v.shrink_to_fit();
            }
            Samples::U16(v) => {
                v.drain(..(drop * width).min(v.len()));
                v.shrink_to_fit();
            }
        };
        for plane in &mut plates.planes {
            cut(&mut plane.samples);
        }
        if let Some(shared) = &mut plates.shared {
            cut(shared);
        }
        plates.height -= drop as u32;
        self.held = Some((origin + drop, plates));
    }

    /// Строки превью с `self.next`, чьи строки растра — в `plates` с первой строкой
    /// `origin` (или вне растра).
    fn rows(&mut self, plates: &Plates, origin: usize) {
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
        let alpha = self.opacity.is_some();
        let mut sums = vec![0u32; row];
        let mut counts = vec![0u32; row];
        let mut lines: Vec<Vec<u8>> = vec![vec![0u8; row]; inked.len()];
        let mut ink_lines: Vec<Vec<u8>> = vec![vec![0u8; row]; if alpha { inked.len() } else { 0 }];
        let mut any = vec![false; w as usize];
        while self.next < self.out_h as usize {
            let i = self.next;
            // Последняя строка растра этой строки превью — пришла (или вне растра).
            let last = (k * i + k - 1) as i64 + d;
            if last >= 0 && last < i64::from(h) && last >= end as i64 {
                break;
            }
            if let Some(alpha_row) = self
                .opacity
                .as_mut()
                .and_then(|a| a.get_mut(i * row..(i + 1) * row))
            {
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
            if let Some(out) = self.cmyk.get_mut(4 * i * row..4 * (i + 1) * row) {
                composite_row8(&with_equivalents(&lines, &inked), out);
            }
            if let Some(ink_row) = self
                .ink
                .as_mut()
                .and_then(|c| c.get_mut(4 * i * row..4 * (i + 1) * row))
            {
                composite_row8(&with_equivalents(&ink_lines, &inked), ink_row);
            }
            self.next += 1;
        }
    }

    /// Итог: строки превью, которым строк растра не пришло, — бумага.
    pub fn finish(self) -> Composed {
        Composed {
            width: self.row as u32,
            height: self.out_h,
            cmyk: self.cmyk,
            ink: self.ink,
            alpha: self.opacity,
            warnings: self.warnings,
        }
    }
}

/// Строки плоскостей с их эквивалентами — вход `composite_row8`.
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

/// Строка альфы: подпиксели блока, где хоть одна плоскость > 0; их число — в `sums`.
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
