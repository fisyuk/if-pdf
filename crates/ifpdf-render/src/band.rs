//! Полоса строк вывода (бриф S1-36, Р1): буферы плоскостей пластин и маски «плавного
//! цвета» на строках [y0, y1) страницы. Буферы приватны: запись — только методами
//! полосы, строка вне [y0, y1) не пишется (фильтр строк). Новое место записи пикселей
//! мимо полосы — ошибка сборки, а не тихое расхождение (Р7).

use std::ops::Range;

use ifpdf_color::quant;
use ifpdf_model::Name;
use ifpdf_raster::Runs;

use crate::{Bits, Error, Plane, Samples, Smooth};

/// Буфер плоскости полосы: выделяется при первой покраске не 0 (`research/21` §7, Р16).
enum Buffer {
    None,
    U8(Vec<u8>),
    U16(Vec<u16>),
}

/// Строка плоскости полосы для записи: `width` отсчётов.
pub(crate) enum Row<'a> {
    U8(&'a mut [u8]),
    U16(&'a mut [u16]),
}

/// Плоскости пластин по именам, в порядке хеша: процессные, затем плашки (Р16), затем
/// общий буфер свободных мест (имя пустое), — на строках полосы. Значения — cv (16
/// бит); 8 бит — по правилу места записи (`research/23` §5.5).
pub(crate) struct Band {
    width: usize,
    /// Высота страницы: текст отказа выделения — в числах страницы, как без полос.
    height: usize,
    y0: usize,
    y1: usize,
    bits: Bits,
    /// Предел `memory` страницы — в отказ ОС при выделении плоскости (Р11 S1-15).
    limit: u64,
    list: Vec<(Name, Buffer)>,
    /// Маска «плавного цвета» строк полосы (бриф S1-19, Р12; S1-17, Р14); `None` — не
    /// ведётся.
    smooth: Option<Vec<Option<Smooth>>>,
}

impl Band {
    /// Полоса [y0, y1) страницы `width × height`; `smooth` — вести маску «плавного
    /// цвета».
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        width: u32,
        height: u32,
        rows: Range<u32>,
        bits: Bits,
        limit: u64,
        names: impl IntoIterator<Item = Name>,
        smooth: bool,
    ) -> Band {
        let (width, height) = (width as usize, height as usize);
        let y1 = (rows.end as usize).min(height);
        let y0 = (rows.start as usize).min(y1);
        Band {
            width,
            height,
            y0,
            y1,
            bits,
            limit,
            list: names.into_iter().map(|name| (name, Buffer::None)).collect(),
            smooth: smooth.then(|| vec![None; width * (y1 - y0)]),
        }
    }

    /// Разрядность плоскостей.
    pub(crate) fn bits(&self) -> Bits {
        self.bits
    }

    /// Число плоскостей.
    pub(crate) fn planes(&self) -> usize {
        self.list.len()
    }

    /// Строки полосы [y0, y1) страницы.
    pub(crate) fn rows(&self) -> Range<usize> {
        self.y0..self.y1
    }

    /// Номер строки в полосе; `None` — строка вне полосы.
    fn local(&self, y: i32) -> Option<usize> {
        let y = usize::try_from(y).ok()?;
        (y >= self.y0 && y < self.y1).then(|| y - self.y0)
    }

    /// Отказ ОС при выделении плоскости: предел `memory` страницы и байты плоскости
    /// страницы (ревью диффа шагов 4–5 S1-15, п. 7).
    fn fail(&self) -> Error {
        Error::Limit {
            what: "memory",
            need: ((self.width * self.height) as u64).saturating_mul(sample_bytes(self.bits)),
            limit: self.limit,
        }
    }

    /// Выделить буфер полосы.
    fn allocate(&self) -> Result<Buffer, Error> {
        allocate(self.bits, self.width * (self.y1 - self.y0), &self.fail())
    }

    /// Покраска множества (`research/21` §7, Р16) в строках полосы: значения и маска —
    /// по плоскостям в порядке хеша. Плоскость с маской получает своё значение в каждом
    /// пикселе `runs` полосы, в том числе 0; плоскость без маски не меняется и не
    /// выделяется; 8 бит — [`quant::eight`].
    pub(crate) fn put_runs(
        &mut self,
        runs: &Runs,
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        let Some(rows) = self.rows_of(runs) else {
            return Ok(());
        };
        for k in 0..self.list.len() {
            let (Some(&value), Some(&paint)) = (values.get(k), mask.get(k)) else {
                break;
            };
            if !paint {
                continue;
            }
            let (width, y0) = (self.width, self.y0);
            match self.buffer(k, value != 0)? {
                Some(Buffer::U8(samples)) => {
                    write_rows(samples, width, y0, runs, rows.clone(), quant::eight(value));
                }
                Some(Buffer::U16(samples)) => {
                    write_rows(samples, width, y0, runs, rows.clone(), value);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Пролёт изображения [x0, x1) строки `y` (`image::write`): значения и маска — по
    /// плоскостям; плоскость выделяется при первом значении не 0 (Р16); маска «плавного
    /// цвета» пролёта — `source`.
    pub(crate) fn span(
        &mut self,
        y: i32,
        x0: usize,
        x1: usize,
        values: &[u16],
        mask: &[bool],
        source: Option<Smooth>,
    ) -> Result<(), Error> {
        let span = x0.min(self.width)..x1.min(self.width);
        for (k, (&value, &paint)) in values.iter().zip(mask).enumerate().take(self.planes()) {
            if !paint {
                continue;
            }
            match self.row(k, y, value != 0)? {
                Some(Row::U8(row)) => {
                    if let Some(slice) = row.get_mut(span.clone()) {
                        slice.fill(quant::eight(value));
                    }
                }
                Some(Row::U16(row)) => {
                    if let Some(slice) = row.get_mut(span.clone()) {
                        slice.fill(value);
                    }
                }
                None => {}
            }
        }
        if let Some(slice) = self.smooth_row(y).and_then(|row| row.get_mut(span)) {
            slice.fill(source);
        }
        Ok(())
    }

    /// Смешение покрытия `ImageMask` в пикселе (x, y) (`image::coverage`, §4.4 п. 7): по
    /// каждой рисуемой плоскости новое = `blend`(старое, C, a) в 16-битных значениях;
    /// 8-битное старое — v·257 (замер М7).
    pub(crate) fn cover(
        &mut self,
        y: i32,
        x: usize,
        a: u8,
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        if x >= self.width {
            return Ok(());
        }
        for (k, (&color, &paint)) in values.iter().zip(mask).enumerate().take(self.planes()) {
            if !paint {
                continue;
            }
            let old = match self.row(k, y, false)? {
                None => 0,
                Some(Row::U8(row)) => u16::from(row.get(x).copied().unwrap_or(0)) * 257,
                Some(Row::U16(row)) => row.get(x).copied().unwrap_or(0),
            };
            let new = ifpdf_raster::image::blend(old, color, a);
            match self.row(k, y, new != 0)? {
                Some(Row::U8(row)) => {
                    if let Some(slot) = row.get_mut(x) {
                        *slot = quant::eight(new);
                    }
                }
                Some(Row::U16(row)) => {
                    if let Some(slot) = row.get_mut(x) {
                        *slot = new;
                    }
                }
                None => {}
            }
        }
        Ok(())
    }

    /// Отрезок [x0, x1) строки `y` сплошным цветом шейдинга `cv` (16 бит; 8 бит — `≫ 8`)
    /// в рисуемых плоскостях `drawn`; `smooth` — запись маски «плавного цвета» (источник
    /// или снятие), `None` — маска не трогается.
    pub(crate) fn solid(
        &mut self,
        y: i32,
        (x0, x1): (i32, i32),
        cv: &[u16],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        let range = x0.max(0) as usize..x1.max(0) as usize;
        for k in 0..cv.len().min(drawn.len()) {
            if !drawn.get(k).copied().unwrap_or(false) {
                continue;
            }
            let value = cv.get(k).copied().unwrap_or(0);
            match self.row(k, y, value != 0)? {
                Some(Row::U8(s)) => {
                    if let Some(slice) = s.get_mut(range.clone()) {
                        slice.fill((value >> 8) as u8);
                    }
                }
                Some(Row::U16(s)) => {
                    if let Some(slice) = s.get_mut(range.clone()) {
                        slice.fill(value);
                    }
                }
                None => {}
            }
        }
        self.smooth_span(y, x0, x1, smooth);
        Ok(())
    }

    /// Отрезок [x0, x1) строки `y` линейным цветом шейдинга (`research/26` §5 п. 6):
    /// c = c0 + ⌊(i − il)·(c1 − c0)/den⌋, отсчёт — c ≫ 15 (16 бит), c ≫ 23 (8 бит).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linear(
        &mut self,
        y: i32,
        (x0, x1): (i32, i32),
        (il, den): (i32, i64),
        c0: &[i64],
        c1: &[i64],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        for k in 0..c0.len().min(drawn.len()) {
            if !drawn.get(k).copied().unwrap_or(false) {
                continue;
            }
            let ca = c0.get(k).copied().unwrap_or(0);
            let cb = c1.get(k).copied().unwrap_or(ca);
            let nonzero = ca != 0 || cb != 0;
            let step = i128::from(cb - ca);
            let value = |i: i32| -> i64 {
                let d = (i128::from(i - il) * step).div_euclid(i128::from(den));
                ca + d as i64
            };
            match self.row(k, y, nonzero)? {
                Some(Row::U8(s)) => {
                    for i in x0..x1 {
                        if let Some(slot) = s.get_mut(i as usize) {
                            *slot = (value(i) >> 23).clamp(0, 255) as u8;
                        }
                    }
                }
                Some(Row::U16(s)) => {
                    for i in x0..x1 {
                        if let Some(slot) = s.get_mut(i as usize) {
                            *slot = (value(i) >> 15).clamp(0, 65535) as u16;
                        }
                    }
                }
                None => {}
            }
        }
        self.smooth_span(y, x0, x1, smooth);
        Ok(())
    }

    /// Маска «плавного цвета» отрезка [a, b) строки `y`: `Some(source)` — запись.
    fn smooth_span(&mut self, y: i32, a: i32, b: i32, smooth: Option<Option<Smooth>>) {
        let Some(source) = smooth else {
            return;
        };
        if let (Ok(a), Ok(b)) = (usize::try_from(a), usize::try_from(b))
            && let Some(slice) = self.smooth_row(y).and_then(|r| r.get_mut(a..b))
        {
            slice.fill(source);
        }
    }

    /// Покраска множества заливки, обводки или текста ([`crate::device::Painter`]):
    /// значения и маска, снятие «плавного цвета».
    pub(crate) fn put(&mut self, runs: &Runs, values: &[u16], mask: &[bool]) -> Result<(), Error> {
        self.put_runs(runs, values, mask)?;
        self.smooth_runs(runs, None);
        Ok(())
    }

    /// Периодическая заливка (бриф S1-49, посадка 3, правило 7): растр образца — множества
    /// подсписка в рамке плитки по порядку (значение и «записано» по плоскостям, покрытие);
    /// пиксель области в строках полосы берёт образец плитки, нарисованной последней из
    /// тех, чья обтравка его задевает и чей образец пишет эту плоскость (порядок правила 4:
    /// позже — правее и ниже), со сдвигом на целое число пикселей. Так же, как плитки по
    /// одной: каждая плитка — тот же растр со своим целым сдвигом (правило 3).
    pub(crate) fn periodic(&mut self, p: &crate::list::Periodic) -> Result<(), Error> {
        let outer = p.region.outer();
        let (Ok(top), Ok(bottom)) = (i32::try_from(self.y0), i32::try_from(self.y1)) else {
            return Ok(());
        };
        let (y0, y1) = (outer.y0.max(top), outer.y1.min(bottom));
        if y0 >= y1 || outer.x0 >= outer.x1 {
            return Ok(());
        }
        let (Ok(w), Ok(h)) = (usize::try_from(p.x.clip), usize::try_from(p.y.clip)) else {
            return Ok(());
        };
        let planes = self.planes();
        let size = w.saturating_mul(h);
        let mut value = vec![0u16; planes.saturating_mul(size)];
        let mut written = vec![false; planes.saturating_mul(size)];
        let mut covered = vec![false; size];
        for (runs, ink) in &p.cells {
            let (values, mask) = crate::list::Periodic::ink(ink);
            let Some(b) = runs.bounds() else {
                continue;
            };
            for v in b.y0.max(0)..b.y1.min(i32::try_from(h).unwrap_or(i32::MAX)) {
                let row = v as usize * w;
                for &[a, b] in runs.row(v) {
                    let a = usize::try_from(a.max(0)).unwrap_or(0).min(w);
                    let b = usize::try_from(b.max(0)).unwrap_or(0).min(w);
                    for at in row + a..row + b {
                        if let Some(c) = covered.get_mut(at) {
                            *c = true;
                        }
                        for (k, (&val, &paint)) in values.iter().zip(mask).enumerate().take(planes)
                        {
                            if paint && let Some(i) = at.checked_add(k * size) {
                                if let Some(slot) = value.get_mut(i) {
                                    *slot = val;
                                }
                                if let Some(slot) = written.get_mut(i) {
                                    *slot = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        // Смещения образца по осям (решение координатора по проверке безопасности, п. 2):
        // окна различных начал плиток — у строки полосы и у пикселей строки, по убыванию
        // начала (позже нарисованная — первой).
        let (xs, ys) = (&p.starts.0, &p.starts.1);
        let mut vs: Vec<usize> = Vec::new();
        let mut cols: Vec<(i64, &[i64])> = Vec::new();
        let mut row_px: Vec<(i32, i32)> = Vec::new();
        let mut found: Vec<u16> = Vec::new();
        let mut hit: Vec<bool> = Vec::new();
        for y in y0..y1 {
            let at_y = i64::from(y) - p.frame.1;
            vs.clear();
            vs.extend(
                ys.window(at_y, p.y.clip)
                    .iter()
                    .rev()
                    .filter_map(|&t| usize::try_from(at_y - t).ok()),
            );
            if vs.is_empty() {
                continue;
            }
            row_px.clear();
            match &*p.region {
                ifpdf_raster::Area::Rect(r) => row_px.push((r.x0, r.x1)),
                ifpdf_raster::Area::Runs(runs) => {
                    row_px.extend(runs.row(y).iter().map(|&[a, b]| (a, b)));
                }
            }
            cols.clear();
            for &(a, b) in &row_px {
                for x in a.max(outer.x0)..b.min(outer.x1) {
                    let at = i64::from(x) - p.frame.0;
                    cols.push((at, xs.window(at, p.x.clip)));
                }
            }
            for k in 0..planes {
                found.clear();
                hit.clear();
                let base = k * size;
                for &(at, col) in &cols {
                    let winner =
                        candidates(at, col, &vs, w).find(|&i| written.get(base + i) == Some(&true));
                    hit.push(winner.is_some());
                    found.push(
                        winner
                            .and_then(|i| value.get(base + i).copied())
                            .unwrap_or(0),
                    );
                }
                let nonzero = found.iter().zip(&hit).any(|(&v, &h)| h && v != 0);
                if !hit.iter().any(|&h| h) {
                    continue;
                }
                let mut n = 0;
                match self.row(k, y, nonzero)? {
                    Some(Row::U8(samples)) => {
                        for &(a, b) in &row_px {
                            for x in a.max(outer.x0)..b.min(outer.x1) {
                                if hit.get(n) == Some(&true)
                                    && let (Ok(x), Some(&v)) = (usize::try_from(x), found.get(n))
                                    && let Some(slot) = samples.get_mut(x)
                                {
                                    *slot = quant::eight(v);
                                }
                                n += 1;
                            }
                        }
                    }
                    Some(Row::U16(samples)) => {
                        for &(a, b) in &row_px {
                            for x in a.max(outer.x0)..b.min(outer.x1) {
                                if hit.get(n) == Some(&true)
                                    && let (Ok(x), Some(&v)) = (usize::try_from(x), found.get(n))
                                    && let Some(slot) = samples.get_mut(x)
                                {
                                    *slot = v;
                                }
                                n += 1;
                            }
                        }
                    }
                    None => {}
                }
            }
            // Снятие «плавного цвета» с покрытых пикселей (как [`Band::put`]).
            if self.smooth.is_some() {
                let cover: Vec<usize> = cols
                    .iter()
                    .filter(|&&(at, col)| {
                        candidates(at, col, &vs, w).any(|i| covered.get(i) == Some(&true))
                    })
                    .filter_map(|&(at, _)| usize::try_from(at + p.frame.0).ok())
                    .collect();
                if let Some(row) = self.smooth_row(y) {
                    for x in cover {
                        if let Some(slot) = row.get_mut(x) {
                            *slot = None;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Маска «плавного цвета» пикселей `runs` полосы — `source` (снятие — `None`).
    pub(crate) fn smooth_runs(&mut self, runs: &Runs, source: Option<Smooth>) {
        let Some(rows) = self.rows_of(runs) else {
            return;
        };
        let (width, y0) = (self.width, self.y0);
        if let Some(smooth) = self.smooth.as_mut() {
            write_rows(smooth, width, y0, runs, rows, source);
        }
    }

    /// Строки `runs` в полосе; `None` — пусто.
    fn rows_of(&self, runs: &Runs) -> Option<Range<i32>> {
        let b = runs.bounds()?;
        let y0 = b.y0.max(i32::try_from(self.y0).ok()?);
        let y1 = b.y1.min(i32::try_from(self.y1).ok()?);
        (y0 < y1).then_some(y0..y1)
    }

    /// Строка `y` плоскости `k` для записи. Невыделенная плоскость выделяется, если
    /// `nonzero`; иначе — `None` (непокрашенная плоскость — нули). `None` и для строки
    /// вне полосы.
    pub(crate) fn row(
        &mut self,
        k: usize,
        y: i32,
        nonzero: bool,
    ) -> Result<Option<Row<'_>>, Error> {
        let Some(local) = self.local(y) else {
            return Ok(None);
        };
        let range = local * self.width..(local + 1) * self.width;
        Ok(match self.buffer(k, nonzero)? {
            Some(Buffer::U8(samples)) => samples.get_mut(range).map(Row::U8),
            Some(Buffer::U16(samples)) => samples.get_mut(range).map(Row::U16),
            _ => None,
        })
    }

    /// Буфер плоскости `k`; невыделенная выделяется, если пишется не 0, иначе — `None`.
    fn buffer(&mut self, k: usize, nonzero: bool) -> Result<Option<&mut Buffer>, Error> {
        let fresh = match self.list.get(k) {
            None => return Ok(None),
            Some((_, Buffer::None)) if !nonzero => return Ok(None),
            Some((_, Buffer::None)) => Some(self.allocate()?),
            Some(_) => None,
        };
        let Some((_, buffer)) = self.list.get_mut(k) else {
            return Ok(None);
        };
        if let Some(fresh) = fresh {
            *buffer = fresh;
        }
        Ok(Some(buffer))
    }

    /// Строка `y` маски «плавного цвета»; `None` — маска не ведётся или строка вне
    /// полосы.
    pub(crate) fn smooth_row(&mut self, y: i32) -> Option<&mut [Option<Smooth>]> {
        let local = self.local(y)?;
        let width = self.width;
        self.smooth
            .as_mut()?
            .get_mut(local * width..(local + 1) * width)
    }

    /// Плоскости буфера компоновщика (вывод на месте, бриф S1-20, Р4) — буферы полосы
    /// по порядку; лишние остаются у вызывающего.
    pub(crate) fn adopt_u8(&mut self, planes: &mut std::vec::IntoIter<Vec<u8>>) {
        for (_, buffer) in &mut self.list {
            match planes.next() {
                Some(plane) => *buffer = Buffer::U8(plane),
                None => break,
            }
        }
    }

    /// Как [`Band::adopt_u8`], 16 бит.
    pub(crate) fn adopt_u16(&mut self, planes: &mut std::vec::IntoIter<Vec<u16>>) {
        for (_, buffer) in &mut self.list {
            match planes.next() {
                Some(plane) => *buffer = Buffer::U16(plane),
                None => break,
            }
        }
    }

    /// Маска «плавного цвета» полосы к выдаче.
    pub(crate) fn take_smooth(&mut self) -> Option<Vec<Option<Smooth>>> {
        self.smooth.take()
    }

    /// Плоскости к выдаче: непокрашенная — нули; при `shared` последняя — общий буфер
    /// свободных мест. `equivalents` — CMYK-эквиваленты именованных плоскостей по
    /// порядку.
    pub(crate) fn finish(
        self,
        shared: bool,
        equivalents: &[Option<[u16; 4]>],
    ) -> Result<(Vec<Plane>, Option<Samples>), Error> {
        let (bits, area, fail) = (self.bits, self.width * (self.y1 - self.y0), self.fail());
        let mut planes = Vec::with_capacity(self.list.len());
        for (index, (name, buffer)) in self.list.into_iter().enumerate() {
            let buffer = match buffer {
                Buffer::None => allocate(bits, area, &fail)?,
                painted => painted,
            };
            let samples = match buffer {
                Buffer::U8(samples) => Samples::U8(samples),
                Buffer::U16(samples) => Samples::U16(samples),
                Buffer::None => Samples::U8(Vec::new()),
            };
            planes.push(Plane {
                name,
                samples,
                equivalent: equivalents.get(index).copied().flatten(),
            });
        }
        let free = if shared {
            planes.pop().map(|plane| plane.samples)
        } else {
            None
        };
        Ok((planes, free))
    }

    /// Плоскости полосы к сборке страницы ([`join`]), как [`Band::finish`], но
    /// непокрашенная плоскость — `None`: нули пишет сборка, буфер полосы не выделяется и
    /// не копируется (решение координатора, посадка 3: пустые полосы).
    pub(crate) fn part(self, shared: bool, equivalents: &[Option<[u16; 4]>]) -> Part {
        let area = self.width * (self.y1 - self.y0);
        let (bits, fail) = (self.bits, self.fail());
        let mut planes: Vec<Piece> = Vec::with_capacity(self.list.len());
        for (index, (name, buffer)) in self.list.into_iter().enumerate() {
            let samples = match buffer {
                Buffer::None => None,
                Buffer::U8(samples) => Some(Samples::U8(samples)),
                Buffer::U16(samples) => Some(Samples::U16(samples)),
            };
            planes.push((name, samples, equivalents.get(index).copied().flatten()));
        }
        let free = if shared {
            planes.pop().map(|(_, samples, _)| samples)
        } else {
            None
        };
        Part {
            area,
            bits,
            fail,
            planes,
            free,
        }
    }
}

/// Плоскость полосы к сборке: имя, отсчёты (`None` — не покрашена, нули), эквивалент.
type Piece = (Name, Option<Samples>, Option<[u16; 4]>);

/// Плоскости полосы к сборке страницы ([`Band::part`]).
pub(crate) struct Part {
    /// Отсчётов в плоскости полосы.
    area: usize,
    bits: Bits,
    /// Отказ выделения — в числах страницы ([`Band::fail`]).
    fail: Error,
    planes: Vec<Piece>,
    /// Общий буфер свободных мест: `None` — его нет, `Some(None)` — не покрашен.
    free: Option<Option<Samples>>,
}

impl Part {
    /// Общий буфер свободных мест полосы, если у неё его нет (буфер компоновщика).
    pub(crate) fn or_free(&mut self, free: Option<Samples>) {
        if self.free.is_none() {
            self.free = free.map(Some);
        }
    }
}

/// Плоскости полос по порядку строк — плоскости страницы, каждая выделяется один раз;
/// плоскость, не покрашенная ни в одной полосе, — нули, как у одной полосы
/// ([`Band::finish`]). Общий буфер свободных мест — так же (у всех полос он есть или у
/// всех нет). Копия покрашенных плоскостей полос — на `threads` потоках.
pub(crate) fn join(
    mut parts: Vec<Part>,
    threads: usize,
) -> Result<(Vec<Plane>, Option<Samples>), Error> {
    let Some(first) = parts.first() else {
        return Ok((Vec::new(), None));
    };
    let (bits, fail, count) = (first.bits, first.fail.clone(), first.planes.len());
    let total: usize = parts.iter().map(|part| part.area).sum();
    let mut planes = Vec::with_capacity(count);
    for k in 0..count {
        let mut name = None;
        let mut equivalent = None;
        let mut pieces = Vec::with_capacity(parts.len());
        for part in &mut parts {
            let Some(piece) = part.planes.get_mut(k) else {
                continue;
            };
            if name.is_none() {
                name = Some(piece.0.clone());
                equivalent = piece.2;
            }
            pieces.push((part.area, piece.1.take()));
        }
        let Some(name) = name else {
            continue;
        };
        planes.push(Plane {
            name,
            samples: assemble(pieces, bits, total, &fail, threads)?,
            equivalent,
        });
    }
    let free = match parts.iter().all(|part| part.free.is_some()) {
        true => {
            let pieces = parts
                .iter_mut()
                .map(|part| (part.area, part.free.take().flatten()))
                .collect();
            Some(assemble(pieces, bits, total, &fail, threads)?)
        }
        false => None,
    };
    Ok((planes, free))
}

/// Плоскость страницы из плоскостей полос по порядку строк: `None` — нули полосы; все
/// `None` — нули страницы одним выделением. Покрашенные плоскости полос копируются на
/// `threads` потоках.
fn assemble(
    pieces: Vec<(usize, Option<Samples>)>,
    bits: Bits,
    total: usize,
    fail: &Error,
    threads: usize,
) -> Result<Samples, Error> {
    if pieces.iter().all(|(_, piece)| piece.is_none()) {
        return Ok(match allocate(bits, total, fail)? {
            Buffer::U16(samples) => Samples::U16(samples),
            Buffer::U8(samples) => Samples::U8(samples),
            Buffer::None => Samples::U8(Vec::new()),
        });
    }
    // Одна полоса на всю плоскость (проход одной полосой) — её плоскость без копии.
    if let [(area, Some(piece))] = pieces.as_slice()
        && *area == total
        && piece.len() == total
    {
        if let Some((_, Some(piece))) = pieces.into_iter().next() {
            return Ok(piece);
        }
        return Err(fail.clone());
    }
    Ok(match bits {
        Bits::Eight => {
            let pieces = pieces.into_iter().map(|(area, piece)| match piece {
                Some(Samples::U8(part)) => (area, Some(part)),
                _ => (area, None),
            });
            Samples::U8(gather(pieces, total, fail, threads)?)
        }
        Bits::Sixteen => {
            let pieces = pieces.into_iter().map(|(area, piece)| match piece {
                Some(Samples::U16(part)) => (area, Some(part)),
                _ => (area, None),
            });
            Samples::U16(gather(pieces, total, fail, threads)?)
        }
    })
}

/// Плоскость страницы: нули, затем отсчёты полос — каждая в свои строки, полосы
/// делятся между `threads` потоками поровну по отсчётам.
fn gather<T: Copy + Default + Send + Sync>(
    pieces: impl Iterator<Item = (usize, Option<Vec<T>>)>,
    total: usize,
    fail: &Error,
    threads: usize,
) -> Result<Vec<T>, Error> {
    let mut all: Vec<T> = Vec::new();
    all.try_reserve_exact(total).map_err(|_| fail.clone())?;
    all.resize(total, T::default());
    let mut rest = all.as_mut_slice();
    let mut jobs: Vec<(&mut [T], Vec<T>)> = Vec::new();
    for (area, piece) in pieces {
        let at = area.min(rest.len());
        let (head, tail) = std::mem::take(&mut rest).split_at_mut(at);
        rest = tail;
        if let Some(part) = piece {
            jobs.push((head, part));
        }
    }
    let copy = |jobs: Vec<(&mut [T], Vec<T>)>| {
        for (to, part) in jobs {
            let n = to.len().min(part.len());
            if let (Some(to), Some(from)) = (to.get_mut(..n), part.get(..n)) {
                to.copy_from_slice(from);
            }
        }
    };
    let bytes: usize = jobs.iter().map(|(to, _)| to.len()).sum();
    let threads = threads.clamp(1, jobs.len().max(1));
    if threads == 1 {
        copy(jobs);
        return Ok(all);
    }
    let share = bytes.div_ceil(threads).max(1);
    let mut groups: Vec<Vec<(&mut [T], Vec<T>)>> = Vec::with_capacity(threads);
    let mut group = Vec::new();
    let mut size = 0;
    for job in jobs {
        size += job.0.len();
        group.push(job);
        if size >= share {
            groups.push(std::mem::take(&mut group));
            size = 0;
        }
    }
    if !group.is_empty() {
        groups.push(group);
    }
    std::thread::scope(|scope| {
        for group in groups {
            scope.spawn(move || copy(group));
        }
    });
    Ok(all)
}

fn sample_bytes(bits: Bits) -> u64 {
    match bits {
        Bits::Eight => 1,
        Bits::Sixteen => 2,
    }
}

/// Буфер `area` отсчётов нулями; отказ ОС — `fail`.
fn allocate(bits: Bits, area: usize, fail: &Error) -> Result<Buffer, Error> {
    Ok(match bits {
        Bits::Eight => {
            let mut v: Vec<u8> = Vec::new();
            v.try_reserve_exact(area).map_err(|_| fail.clone())?;
            v.resize(area, 0);
            Buffer::U8(v)
        }
        Bits::Sixteen => {
            let mut v: Vec<u16> = Vec::new();
            v.try_reserve_exact(area).map_err(|_| fail.clone())?;
            v.resize(area, 0);
            Buffer::U16(v)
        }
    })
}

/// Пиксели образца, задевающие пиксель `at` по x (начала `col` по возрастанию) и строку
/// полосы (смещения `vs`), — в порядке «позже нарисованная — первой» (правило 4).
fn candidates<'a>(
    at: i64,
    col: &'a [i64],
    vs: &'a [usize],
    w: usize,
) -> impl Iterator<Item = usize> + 'a {
    col.iter()
        .rev()
        .filter_map(move |&t| usize::try_from(at - t).ok())
        .flat_map(move |u| vs.iter().map(move |&v| v * w + u))
}

/// Запись `value` в пиксели `runs` строк `rows` буфера полосы с первой строкой `y0`.
fn write_rows<T: Copy>(
    samples: &mut [T],
    width: usize,
    y0: usize,
    runs: &Runs,
    rows: Range<i32>,
    value: T,
) {
    for y in rows {
        let Some(start) = usize::try_from(y)
            .ok()
            .and_then(|y| y.checked_sub(y0))
            .map(|row| row * width)
        else {
            continue;
        };
        for &[a, b] in runs.row(y) {
            let (Ok(a), Ok(b)) = (usize::try_from(a), usize::try_from(b)) else {
                continue;
            };
            if let Some(slice) = samples.get_mut(start + a.min(width)..start + b.min(width)) {
                slice.fill(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_raster::PixelRect;

    use super::*;

    const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

    fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Runs {
        Runs::from_rect(&PixelRect { x0, y0, x1, y1 })
    }

    fn samples(planes: Vec<Plane>) -> Vec<(Vec<u8>, Samples)> {
        planes
            .into_iter()
            .map(|p| (p.name.as_bytes().to_vec(), p.samples))
            .collect()
    }

    fn band(width: u32, height: u32, rows: Range<u32>, bits: Bits) -> Band {
        let names = PROCESS.iter().map(|name| Name::new(*name));
        Band::new(width, height, rows, bits, 1 << 30, names, true)
    }

    /// Плоскость без маски не меняется: ни покрашенная раньше, ни ещё не выделенная
    /// (Р16; ревью диффа шагов 4–5 S1-15, п. 1).
    #[test]
    fn mask_leaves_plane_untouched() {
        let mut planes = band(4, 3, 0..3, Bits::Sixteen);
        planes
            .put_runs(&rect(0, 0, 4, 3), &[100, 200, 300, 400], &[true; 4])
            .unwrap();
        planes
            .put_runs(
                &rect(1, 1, 3, 2),
                &[1, 2, 3, 4],
                &[true, false, true, false],
            )
            .unwrap();
        let painted = |v: u16, inner: u16| {
            let mut s = vec![v; 12];
            s[5] = inner;
            s[6] = inner;
            Samples::U16(s)
        };
        assert_eq!(
            samples(planes.finish(false, &[]).unwrap().0),
            vec![
                (b"Cyan".to_vec(), painted(100, 1)),
                (b"Magenta".to_vec(), painted(200, 200)),
                (b"Yellow".to_vec(), painted(300, 3)),
                (b"Black".to_vec(), painted(400, 400)),
            ]
        );

        // Невыделенная плоскость без маски остаётся нулями и при значении не 0.
        let mut planes = band(2, 1, 0..1, Bits::Eight);
        planes
            .put_runs(&rect(0, 0, 2, 1), &[65535; 4], &[false, true, false, true])
            .unwrap();
        assert_eq!(
            samples(planes.finish(false, &[]).unwrap().0),
            vec![
                (b"Cyan".to_vec(), Samples::U8(vec![0, 0])),
                (b"Magenta".to_vec(), Samples::U8(vec![255, 255])),
                (b"Yellow".to_vec(), Samples::U8(vec![0, 0])),
                (b"Black".to_vec(), Samples::U8(vec![255, 255])),
            ]
        );
    }

    /// Отказ ОС при выделении плоскости называет предел `memory` страницы, а не 0
    /// (ревью диффа шагов 4–5 S1-15, п. 7).
    #[test]
    fn refused_allocation_names_memory_limit() {
        // Байтов больше isize::MAX — `try_reserve_exact` отказывает без обращения к ОС.
        let names = PROCESS.iter().map(|name| Name::new(*name));
        let mut huge = Band::new(
            u32::MAX,
            u32::MAX,
            0..u32::MAX,
            Bits::Sixteen,
            4 << 30,
            names,
            false,
        );
        let error = huge.row(0, 0, true).err();
        assert!(
            matches!(
                error,
                Some(Error::Limit {
                    what: "memory",
                    limit: 4294967296,
                    ..
                })
            ),
            "{error:?}"
        );
    }

    /// Полосы любой высоты, склеенные по порядку, — та же страница, что одна полоса:
    /// заливки через границы полос, строки вне страницы, пустые множества, маска
    /// «плавного цвета» (A2 на уровне записи полосы).
    #[test]
    fn bands_join_to_page() {
        let (width, height) = (9u32, 11u32);
        let paint = |band: &mut Band| {
            let jobs: [(Runs, [u16; 4], [bool; 4]); 5] = [
                (rect(1, 0, 8, 11), [100, 0, 300, 0], [true; 4]),
                (
                    rect(-3, 2, 4, 7),
                    [0, 65535, 0, 0],
                    [true, true, false, false],
                ),
                (rect(2, 5, 12, 6), [1, 2, 3, 4], [true, false, true, true]),
                (rect(0, 9, 9, 40), [7, 7, 7, 0], [true; 4]),
                (Runs::default(), [9; 4], [true; 4]),
            ];
            for (runs, values, mask) in &jobs {
                band.put_runs(runs, values, mask).unwrap();
                band.smooth_runs(runs, Some(Smooth::Shade));
            }
            band.smooth_runs(&rect(3, 3, 5, 10), None);
            for y in -1..12 {
                if let Some(Row::U8(row)) = band.row(2, y, true).unwrap() {
                    row[4] = 200;
                }
                if let Some(row) = band.smooth_row(y) {
                    row[0] = Some(Smooth::Patch);
                }
            }
        };
        let whole = {
            let mut page = band(width, height, 0..height, Bits::Eight);
            paint(&mut page);
            let smooth = page.take_smooth();
            (samples(page.finish(false, &[]).unwrap().0), smooth)
        };
        for step in [1u32, 2, 3, 7, 64] {
            let mut planes: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            let mut smooth = Vec::new();
            let mut y0 = 0;
            while y0 < height {
                let y1 = (y0 + step).min(height);
                let mut part = band(width, height, y0..y1, Bits::Eight);
                paint(&mut part);
                smooth.extend(part.take_smooth().unwrap());
                let got = samples(part.finish(false, &[]).unwrap().0);
                if planes.is_empty() {
                    planes = got
                        .iter()
                        .map(|(name, _)| (name.clone(), Vec::new()))
                        .collect();
                }
                for ((_, all), (_, s)) in planes.iter_mut().zip(got) {
                    let Samples::U8(s) = s else {
                        panic!("8 бит")
                    };
                    all.extend(s);
                }
                y0 = y1;
            }
            let joined: Vec<(Vec<u8>, Samples)> = planes
                .into_iter()
                .map(|(name, s)| (name, Samples::U8(s)))
                .collect();
            assert_eq!(joined, whole.0, "высота полосы {step}");
            assert_eq!(Some(smooth), whole.1, "высота полосы {step}");
        }
    }
}
