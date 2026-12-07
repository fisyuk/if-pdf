//! Усреднение растра k × dpi устройства RGB или серого (бриф S1-71 П2б, п. 2; Р7
//! `design.md`): в пространстве устройства, по сетке и сдвигу превью ([`crate::shift`]:
//! строка i выхода берёт строки k·i + d … k·i + d + k − 1 растра, d = H_k − k·H; по
//! горизонтали сдвига нет, лишние столбцы справа отбрасываются).
//!
//! - Подпиксель вне растра — белое (255) с альфой 0: пространство аддитивное, бумага — не
//!   0, как у пластин.
//! - Без альфы — по каналу: v = ⌊(Σ + k²/2) / k²⌋.
//! - С альфой: A = ⌊(ΣA + k²/2) / k²⌋; цвет C = ⌊(Σ(c·a) + ΣA/2) / ΣA⌋ при ΣA > 0, иначе 255:
//!   цвет неумноженный, пустой пиксель — (255, 255, 255, 0).
//!
//! Строки растра приходят проходами рендера по порядку ([`Averager::feed`]): в памяти —
//! изображение и суммы одной строки выхода.

use ifpdf_render::{Error, Plates, Samples as Plane};

use crate::composite::shift;
use crate::image::{Image, Samples};

/// Усреднение строк растра k × dpi в изображение `w × h`.
pub(crate) struct Averager {
    k: usize,
    d: i64,
    w: usize,
    h: usize,
    samples: Samples,
    /// Каналы цвета: 3 или 1 (без альфы).
    colors: usize,
    alpha: bool,
    /// Суммы строки выхода: на пиксель каналы цвета (с альфой — Σ(c·a)), затем ΣA.
    sums: Vec<u32>,
    /// Строк растра в суммах.
    rows_in: usize,
    /// Ширина растра k × dpi (из первых строк).
    raster_w: usize,
    /// Строка выхода, которая копится.
    next: usize,
    data: Vec<u8>,
}

impl Averager {
    /// `kh` — высота растра k × dpi всей страницы, `w × h` — выход, `samples` — его
    /// отсчёты.
    pub(crate) fn new(k: u8, kh: u32, w: u32, h: u32, samples: Samples) -> Averager {
        let k8 = k.max(1);
        let alpha = samples == Samples::Rgba;
        let colors = samples.channels() - usize::from(alpha);
        let (w, h) = (w as usize, h as usize);
        Averager {
            k: usize::from(k8),
            d: shift(kh, k8, h as u32),
            w,
            h,
            samples,
            colors,
            alpha,
            sums: vec![0; w * (colors + usize::from(alpha))],
            rows_in: 0,
            raster_w: 0,
            next: 0,
            data: Vec::with_capacity(w * h * samples.channels()),
        }
    }

    /// Строки растра с `y0`; плоскости — каналы устройства по порядку (`Red`, `Green`,
    /// `Blue` или `Gray`), с альфой — затем `Alpha`.
    pub(crate) fn feed(&mut self, y0: u32, rows: &Plates) -> Result<(), Error> {
        let need = self.colors + usize::from(self.alpha);
        let Some(planes) = rows.planes.get(..need) else {
            return Err(Error::Options(format!(
                "device page: {} planes, need {need}",
                rows.planes.len()
            )));
        };
        self.raster_w = rows.width as usize;
        let width = self.raster_w;
        let mut line = vec![0u8; width * need];
        for j in 0..rows.height as usize {
            let r = i64::from(y0) + j as i64 - self.d;
            if r < 0 {
                continue;
            }
            let i = usize::try_from(r).unwrap_or(usize::MAX) / self.k;
            if i >= self.h {
                break;
            }
            while self.next < i {
                self.close();
            }
            for (p, plane) in planes.iter().enumerate() {
                let dst = line.get_mut(p * width..(p + 1) * width).unwrap_or_default();
                match &plane.samples {
                    Plane::U8(v) => {
                        let src = v.get(j * width..(j + 1) * width).unwrap_or_default();
                        dst.fill(0);
                        dst.get_mut(..src.len())
                            .unwrap_or_default()
                            .copy_from_slice(src);
                    }
                    Plane::U16(v) => {
                        let src = v.get(j * width..(j + 1) * width).unwrap_or_default();
                        dst.fill(0);
                        for (d, &s) in dst.iter_mut().zip(src) {
                            *d = (s >> 8) as u8;
                        }
                    }
                }
            }
            self.add(&line);
        }
        Ok(())
    }

    /// Строка растра (плоскости подряд по `raster_w`) — в суммы строки выхода.
    fn add(&mut self, line: &[u8]) {
        let (k, width, colors) = (self.k, self.raster_w, self.colors);
        let slots = colors + usize::from(self.alpha);
        for (x, sum) in self.sums.chunks_exact_mut(slots).enumerate() {
            for c in 0..k {
                let col = k * x + c;
                if col >= width {
                    break;
                }
                let at = |p: usize| u32::from(line.get(p * width + col).copied().unwrap_or(0));
                if self.alpha {
                    let a = at(colors);
                    for (p, s) in sum.iter_mut().take(colors).enumerate() {
                        *s += at(p) * a;
                    }
                    if let Some(s) = sum.get_mut(colors) {
                        *s += a;
                    }
                } else {
                    for (p, s) in sum.iter_mut().enumerate() {
                        *s += at(p);
                    }
                }
            }
        }
        self.rows_in += 1;
    }

    /// Строка выхода `next` из сумм; подпиксели вне растра — белое с альфой 0.
    fn close(&mut self) {
        let (k, width, colors) = (self.k, self.raster_w, self.colors);
        let slots = colors + usize::from(self.alpha);
        let area = (k * k) as u32;
        for (x, sum) in self.sums.chunks_exact_mut(slots).enumerate() {
            let cols = width.saturating_sub(k * x).min(k);
            let outside = area.saturating_sub((self.rows_in * cols) as u32);
            if self.alpha {
                let total = sum.get(colors).copied().unwrap_or(0);
                for &s in sum.iter().take(colors) {
                    // ΣA = 0 — пустой пиксель: белое.
                    let c = (s + total / 2)
                        .checked_div(total)
                        .map_or(255, |c| c.min(255));
                    self.data.push(c as u8);
                }
                self.data.push(((total + area / 2) / area).min(255) as u8);
            } else {
                for &s in sum.iter() {
                    self.data
                        .push(((s + 255 * outside + area / 2) / area).min(255) as u8);
                }
            }
            sum.fill(0);
        }
        self.rows_in = 0;
        self.next += 1;
    }

    /// Изображение: строки выхода, которым строк растра не пришло, — вне растра.
    pub(crate) fn finish(mut self) -> Image {
        while self.next < self.h {
            self.close();
        }
        Image {
            width: self.w as u32,
            height: self.h as u32,
            samples: self.samples,
            data: self.data,
        }
    }
}
