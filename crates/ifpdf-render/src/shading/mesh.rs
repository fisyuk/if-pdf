//! Чтение потока сеточных шейдингов 4–7 (`research/26` §11.1–11.2, §11.4, §12.1): числа
//! старшим битом вперёд, флаг — с нового байта, после вершины — выравнивание на байт;
//! координаты и компоненты — по `Decode` в `f64`, затем `f32`. Здесь только разбор:
//! перевод в `fixed`, цвет вершин и рисование — [`draw`].

use super::color::{Col, Funcs};
use super::num::{self, P};
use super::patch::{Filler, Patch, coons};

/// Раскладка вершины: разрядности и пары `Decode` (x, y, затем компоненты).
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub(crate) coord: u8,
    pub(crate) comp: u8,
    /// `BitsPerFlag`; у типа 5 не читается.
    pub(crate) flag: u8,
    /// `4 + 2·n` чисел.
    pub(crate) decode: Vec<f64>,
    /// Компонент у вершины: 1 при `Function`, иначе — у пространства.
    pub(crate) n: usize,
}

/// Вершина в пространстве шейдинга: координаты и компоненты после `Decode`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Vertex {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) c: Vec<f32>,
}

/// Итог очередного шага разбора.
#[derive(Debug, PartialEq)]
pub(crate) enum Next<T> {
    Item(T),
    /// Данные кончились между элементами — нормальный конец (§11.1).
    End,
    /// Поток нарушен: вид для отказа (Р8).
    Broken(&'static str),
}

/// Чтение битов старшим вперёд.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// Позиция в битах.
    pos: u64,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, pos: 0 }
    }

    /// Осталось битов.
    pub(crate) fn left(&self) -> u64 {
        (self.data.len() as u64 * 8).saturating_sub(self.pos)
    }

    /// `n` бит (1…32) старшим вперёд; не хватает — `None`, позиция не меняется.
    pub(crate) fn read(&mut self, n: u8) -> Option<u32> {
        if n == 0 || n > 32 || self.left() < u64::from(n) {
            return None;
        }
        let mut v: u64 = 0;
        for _ in 0..n {
            let byte = *self.data.get((self.pos / 8) as usize)?;
            let bit = (byte >> (7 - (self.pos % 8))) & 1;
            v = (v << 1) | u64::from(bit);
            self.pos += 1;
        }
        Some(v as u32)
    }

    /// Выравнивание на байт.
    pub(crate) fn align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
}

/// Число из `bits` бит по паре `Decode` (§11.2): `D0 + v·(D1 − D0)/(2^bits − 1)` в
/// `f64`, затем `f32`.
pub(crate) fn decode(v: u32, bits: u8, d0: f64, d1: f64) -> f32 {
    let max = ((1u64 << bits) - 1) as f64;
    (d0 + f64::from(v) * (d1 - d0) / max) as f32
}

impl Layout {
    /// Пара `Decode` числа `k`; нет пары — (0, 0): компонента 0, как у gs (замер М35).
    fn pair(&self, k: usize) -> (f64, f64) {
        (
            self.decode.get(2 * k).copied().unwrap_or(0.0),
            self.decode.get(2 * k + 1).copied().unwrap_or(0.0),
        )
    }

    /// Битов на точку (x, y).
    pub(crate) fn point_bits(&self) -> u64 {
        2 * u64::from(self.coord)
    }

    /// Битов на цвет вершины.
    pub(crate) fn color_bits(&self) -> u64 {
        self.n as u64 * u64::from(self.comp)
    }

    /// Точка (x, y) без выравнивания.
    pub(crate) fn point(&self, b: &mut Bits<'_>) -> Option<(f32, f32)> {
        let (x0, x1) = self.pair(0);
        let (y0, y1) = self.pair(1);
        let x = decode(b.read(self.coord)?, self.coord, x0, x1);
        let y = decode(b.read(self.coord)?, self.coord, y0, y1);
        Some((x, y))
    }

    /// Цвет вершины без выравнивания — в конец `out`; не хватает данных — `false`.
    fn color_into(&self, b: &mut Bits<'_>, out: &mut Vec<f32>) -> bool {
        for k in 0..self.n {
            let (d0, d1) = self.pair(2 + k);
            let Some(v) = b.read(self.comp) else {
                return false;
            };
            out.push(decode(v, self.comp, d0, d1));
        }
        true
    }

    /// Цвет вершины без выравнивания.
    pub(crate) fn color(&self, b: &mut Bits<'_>) -> Option<Vec<f32>> {
        (0..self.n)
            .map(|k| {
                let (d0, d1) = self.pair(2 + k);
                Some(decode(b.read(self.comp)?, self.comp, d0, d1))
            })
            .collect()
    }

    /// Вершина и выравнивание после неё (§11.1).
    pub(crate) fn vertex(&self, b: &mut Bits<'_>) -> Option<Vertex> {
        let (x, y) = self.point(b)?;
        let c = self.color(b)?;
        b.align();
        Some(Vertex { x, y, c })
    }

    /// Флаг с нового байта.
    fn flag(&self, b: &mut Bits<'_>) -> Option<u32> {
        b.align();
        b.read(self.flag)
    }
}

/// Тип 4 (§11.1): треугольники по флагам.
pub(crate) struct FreeForm<'a> {
    layout: &'a Layout,
    bits: Bits<'a>,
    /// Вершины a, b, c прежнего треугольника; `None` — треугольников ещё не было.
    last: Option<[Vertex; 3]>,
}

impl<'a> FreeForm<'a> {
    pub(crate) fn new(layout: &'a Layout, data: &'a [u8]) -> FreeForm<'a> {
        FreeForm {
            layout,
            bits: Bits::new(data),
            last: None,
        }
    }

    /// Следующий треугольник. Флаг 0 — три вершины (флаги второй и третьей читаются и не
    /// используются); 1 — (b, c, новая); 2 — (a, c, новая); первый флаг ≠ 0 — отказ
    /// всегда (Р8: у gs итог невоспроизводим).
    pub(crate) fn next(&mut self) -> Next<[Vertex; 3]> {
        let l = self.layout;
        self.bits.align();
        if self.bits.left() < u64::from(l.flag) {
            return Next::End;
        }
        let Some(flag) = l.flag(&mut self.bits) else {
            return Next::End;
        };
        let tri = match (flag, self.last.take()) {
            (0, _) => {
                let mut out: Vec<Vertex> = Vec::with_capacity(3);
                for k in 0..3 {
                    if k > 0 && l.flag(&mut self.bits).is_none() {
                        return Next::Broken("mesh stream is cut in the middle of a triangle");
                    }
                    let Some(v) = l.vertex(&mut self.bits) else {
                        return Next::Broken("mesh stream is cut in the middle of a triangle");
                    };
                    out.push(v);
                }
                let Ok(tri) = <[Vertex; 3]>::try_from(out) else {
                    return Next::Broken("mesh stream is cut in the middle of a triangle");
                };
                tri
            }
            (1 | 2, None) => return Next::Broken("type 4: the first flag is not 0"),
            (1, Some([_, vb, vc])) => {
                let Some(v) = l.vertex(&mut self.bits) else {
                    return Next::Broken("mesh stream is cut in the middle of a triangle");
                };
                [vb, vc, v]
            }
            (2, Some([va, _, vc])) => {
                let Some(v) = l.vertex(&mut self.bits) else {
                    return Next::Broken("mesh stream is cut in the middle of a triangle");
                };
                [va, vc, v]
            }
            _ => return Next::Broken("type 4: the flag is above 2"),
        };
        self.last = Some(tri.clone());
        Next::Item(tri)
    }
}

/// Ряд решётки типа 5 (§11.4) без `Vec` на вершину (Р13; ревью диффа части 3, п. 1):
/// точки устройства и компоненты цвета подряд, `n` на вершину. Ёмкость — ровно ряд,
/// выделяется один раз ([`lattice_memory`]).
pub(crate) struct Row {
    pub(crate) points: Vec<P>,
    pub(crate) comps: Vec<f32>,
}

impl Row {
    pub(crate) fn with_capacity(row_vertices: usize, n: usize) -> Row {
        Row {
            points: Vec::with_capacity(row_vertices),
            comps: Vec::with_capacity(row_vertices.saturating_mul(n)),
        }
    }

    /// Компоненты вершины `i`.
    fn color(&self, i: usize, n: usize) -> &[f32] {
        self.comps.get(i * n..(i + 1) * n).unwrap_or_default()
    }
}

/// Память рядов, которые держит рисование решётки (ряд сверху и ряд снизу, [`Row`]):
/// `row_vertices` × 2 × (точка устройства + `n` компонент `f32`). Решётка, которой
/// [`Lattice::new`] откажет, — 0: отказ (Р8) без выделения.
pub(crate) fn lattice_memory(mesh: &Mesh) -> u64 {
    if mesh.kind != 5 || Lattice::new(&mesh.layout, &mesh.data, mesh.row_vertices).is_err() {
        return 0;
    }
    let vertex = std::mem::size_of::<P>() as u64 + 4 * mesh.layout.n as u64;
    (mesh.row_vertices as u64).saturating_mul(2 * vertex)
}

/// Тип 5 (§11.4): решётка по рядам из `row_vertices` вершин, ряд за рядом (без сборки всей
/// решётки в памяти, Р13). Ряд длиннее данных и `row_vertices` < 2 — до выделения.
pub(crate) struct Lattice<'a> {
    layout: &'a Layout,
    bits: Bits<'a>,
    row_vertices: usize,
    /// Битов на вершину с выравниванием.
    vertex_bits: u64,
    /// Полных рядов осталось.
    rows: u64,
}

impl<'a> Lattice<'a> {
    pub(crate) fn new(
        layout: &'a Layout,
        data: &'a [u8],
        row_vertices: usize,
    ) -> Result<Lattice<'a>, &'static str> {
        let vertex_bits = (layout.point_bits() + layout.color_bits()).div_ceil(8) * 8;
        let total = data.len() as u64 * 8;
        let row_bits = vertex_bits.saturating_mul(row_vertices as u64);
        if row_vertices < 2 {
            return Err("type 5: VerticesPerRow is less than 2");
        }
        if row_bits == 0 || row_bits > total {
            return Err("type 5: a lattice row is longer than the data");
        }
        Ok(Lattice {
            layout,
            bits: Bits::new(data),
            row_vertices,
            vertex_bits,
            rows: total / row_bits,
        })
    }

    /// Следующий ряд — в `row` (точки — через `to_p`); после полных рядов — `End`, если
    /// за ними меньше вершины, иначе `Broken` (неполный ряд).
    pub(crate) fn next_row(
        &mut self,
        row: &mut Row,
        to_p: &mut impl FnMut(f32, f32) -> P,
    ) -> Next<()> {
        if self.rows == 0 {
            if self.bits.left() >= self.vertex_bits {
                return Next::Broken("type 5: an incomplete lattice row");
            }
            return Next::End;
        }
        self.rows -= 1;
        row.points.clear();
        row.comps.clear();
        for _ in 0..self.row_vertices {
            let Some((x, y)) = self.layout.point(&mut self.bits) else {
                return Next::Broken("type 5: a lattice row is cut");
            };
            if !self.layout.color_into(&mut self.bits, &mut row.comps) {
                return Next::Broken("type 5: a lattice row is cut");
            }
            self.bits.align();
            row.points.push(to_p(x, y));
        }
        Next::Item(())
    }
}

/// Патч типов 6 и 7 в порядке потока: 12 граничных точек (кривая k — точки 3k…3k + 3 по
/// кругу), 4 цвета вершин 0…3, у типа 7 — 4 внутренние в порядке потока.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawPatch {
    pub(crate) points: [(f32, f32); 12],
    pub(crate) colors: [Vec<f32>; 4],
    pub(crate) inner: Option<[(f32, f32); 4]>,
}

/// Типы 6 и 7 (§12.1): патчи по флагам.
pub(crate) struct Patches<'a> {
    layout: &'a Layout,
    bits: Bits<'a>,
    tensor: bool,
    last: Option<RawPatch>,
}

impl<'a> Patches<'a> {
    pub(crate) fn new(layout: &'a Layout, data: &'a [u8], tensor: bool) -> Patches<'a> {
        Patches {
            layout,
            bits: Bits::new(data),
            tensor,
            last: None,
        }
    }

    /// Следующий патч. Флаг 0 — все точки и 4 цвета; 1, 2, 3 — край предыдущего патча
    /// (ISO 32000-1 §8.7.4.5.7): его точки 3…6, 6…9, 9…11 и 0 с цветами 1–2, 2–3, 3–0
    /// становятся точками 0…3 и цветами 0–1. Первый патч с флагом ≠ 0 — `Broken`.
    pub(crate) fn next(&mut self) -> Next<RawPatch> {
        let l = self.layout;
        self.bits.align();
        if self.bits.left() < u64::from(l.flag) {
            return Next::End;
        }
        let Some(flag) = l.flag(&mut self.bits) else {
            return Next::End;
        };
        const CUT: &str = "mesh stream is cut in the middle of a patch";
        let mut points = [(0f32, 0f32); 12];
        let mut colors: [Vec<f32>; 4] = Default::default();
        let first = match (flag, &self.last) {
            (0, _) => 0,
            (1..=3, None) => return Next::Broken("the first patch has a flag other than 0"),
            (1..=3, Some(prev)) => {
                let k = flag as usize * 3;
                for (j, slot) in points.iter_mut().take(4).enumerate() {
                    *slot = prev.points.get((k + j) % 12).copied().unwrap_or_default();
                }
                let c = flag as usize;
                for (j, slot) in colors.iter_mut().take(2).enumerate() {
                    *slot = prev.colors.get((c + j) % 4).cloned().unwrap_or_default();
                }
                4
            }
            _ => return Next::Broken("patch flag is above 3"),
        };
        for slot in points.iter_mut().skip(first) {
            let Some(p) = l.point(&mut self.bits) else {
                return Next::Broken(CUT);
            };
            *slot = p;
        }
        let inner = if self.tensor {
            let mut inner = [(0f32, 0f32); 4];
            for slot in &mut inner {
                let Some(p) = l.point(&mut self.bits) else {
                    return Next::Broken(CUT);
                };
                *slot = p;
            }
            Some(inner)
        } else {
            None
        };
        let from = if first == 0 { 0 } else { 2 };
        for slot in colors.iter_mut().skip(from) {
            let Some(c) = l.color(&mut self.bits) else {
                return Next::Broken(CUT);
            };
            *slot = c;
        }
        let patch = RawPatch {
            points,
            colors,
            inner,
        };
        self.last = Some(patch.clone());
        Next::Item(patch)
    }
}

/// Полюса `P[v][u]` патча из точек потока (§6.1): кривая 0 — точки 0…3 (вершина 0,
/// контрольные `P[1][0]`, `P[2][0]`, вершина 1), кривая 1 — 3…6, кривая 2 — 6…9, кривая 3 —
/// 9…11 и 0; внутренние типа 7 — `P11 = i0`, `P12 = i3`, `P22 = i2`, `P21 = i1` (§12.1).
/// `None` во внутренних — по Кунсу у вызывающего.
pub(crate) fn poles<T: Copy + Default>(s: &[T; 12], inner: Option<&[T; 4]>) -> ([[T; 4]; 4], bool) {
    let mut p = [[T::default(); 4]; 4];
    p[0][0] = s[0];
    p[1][0] = s[1];
    p[2][0] = s[2];
    p[3][0] = s[3];
    p[3][1] = s[4];
    p[3][2] = s[5];
    p[3][3] = s[6];
    p[2][3] = s[7];
    p[1][3] = s[8];
    p[0][3] = s[9];
    p[0][2] = s[10];
    p[0][1] = s[11];
    match inner {
        Some(&[i0, i1, i2, i3]) => {
            p[1][1] = i0;
            p[1][2] = i3;
            p[2][2] = i2;
            p[2][1] = i1;
            (p, true)
        }
        None => (p, false),
    }
}

// ---- рисование ----

/// Разобранная сетка (§2): тип, раскладка вершины, `VerticesPerRow`, распакованный поток.
pub(crate) struct Mesh {
    pub(crate) kind: u8,
    pub(crate) layout: Layout,
    pub(crate) row_vertices: usize,
    /// Распакованный поток — из кеша сеток страницы (Р13).
    pub(crate) data: std::sync::Arc<Vec<u8>>,
}

/// Таблица Indexed (§10.2): `width` байт базы на индекс; компонента базы — по её
/// области: `lo + байт·(hi − lo)/255` (ISO 32000-1 §8.6.6.3).
pub(crate) struct Palette {
    pub(crate) table: Vec<u8>,
    pub(crate) width: usize,
    pub(crate) hival: u8,
    /// Запись — b/255 без ограничения пространством, как gs (база ICCBased с `/Range` не
    /// [0, 1], ревью диффа S1-28, п. 1).
    pub(crate) raw: bool,
}

/// Компоненты базы записи `index` таблицы: `lo + байт·(hi − lo)/255` (ISO 32000-1
/// §8.6.6.3); `ranges` — области компонент базы; у `raw` — b/255.
fn palette_comps(p: &Palette, index: usize, ranges: &[(f32, f32)]) -> Vec<f32> {
    let at = index * p.width;
    (0..p.width)
        .map(|j| {
            let byte = f32::from(p.table.get(at + j).copied().unwrap_or(0));
            let (lo, hi) = if p.raw {
                (0.0, 1.0)
            } else {
                ranges.get(j).copied().unwrap_or((0.0, 1.0))
            };
            lo + byte * (hi - lo) / 255.0
        })
        .collect()
}

/// Цвет `Background` у Indexed (ревью диффа части 3, п. 7; замер gs): индекс — `trunc`
/// числа, зажатый в [0, `hival`] (у вершины вне таблицы — ошибка, §10.2).
pub(crate) fn palette_entry(p: &Palette, value: f32, ranges: &[(f32, f32)]) -> Vec<f32> {
    let index = value.trunc().clamp(0.0, f32::from(p.hival)) as usize;
    palette_comps(p, index, ranges)
}

/// Текст `pdf.by_standard`: значение функции в вершине сетки ограничено пространством.
const VERTEX_BY_STANDARD: &str = "shading: the colour of a mesh vertex is limited by the space per ISO 32000-1 Tables 82, 83; for type 5 and for an array of functions gs does not limit the function value at a vertex";

/// Indexed: индекс вершины вне таблицы (§10.2).
const OUTSIDE_PALETTE: &str = "Indexed: the vertex index is outside the table";

/// Индекс Indexed (§10.2): `trunc` числа; вне [0, `hival`] — `None`.
fn palette_index(p: &Palette, first: f32) -> Option<usize> {
    let index = first.trunc();
    (index >= 0.0 && index <= f32::from(p.hival)).then_some(index as usize)
}

/// Цвет вершины (§11.2, §10.2): при `Function` — `t`, зажатый в область функции, и цвет
/// функцией; Indexed — `trunc` числа, вне таблицы — ошибка; иначе компоненты с
/// ограничением пространством.
fn vertex_col(
    f: &mut Filler<'_, '_, '_>,
    c: &[f32],
    palette: Option<&Palette>,
) -> Result<Col, &'static str> {
    let first = c.first().copied().unwrap_or(0.0);
    if f.colors.funcs.some() {
        let t = match f.colors.funcs.domain() {
            Some((d0, d1)) => first.max(d0).min(d1),
            None => first,
        };
        f.colors.changed = false;
        let col = f.colors.at(t);
        // Типы 4, 5: gs ограничивает вершину только у типа 4 с одной функцией (замер S1-28
        // т45, Л-р4); у типа 5 и массива — нет. Рисуем по стандарту.
        if f.colors.changed && f.colors.free_vertices && f.by_standard.is_none() {
            f.by_standard = Some(VERTEX_BY_STANDARD);
        }
        return Ok(col);
    }
    if let Some(p) = palette {
        let Some(index) = palette_index(p, first) else {
            return Err(OUTSIDE_PALETTE);
        };
        let mut comps = palette_comps(p, index, &f.colors.standard);
        if !p.raw {
            f.colors.restrict(&mut comps);
        }
        return Ok(Col::direct(comps));
    }
    let mut comps = c.to_vec();
    f.colors.restrict(&mut comps);
    Ok(Col::direct(comps))
}

/// Точка сетки в `fixed` (§11.2, §1.1); вне `fixed` — с насыщением, вне эталона (Р13).
fn point(f: &mut Filler<'_, '_, '_>, m: &[f32; 6], x: f32, y: f32) -> P {
    let (x, y) = (f64::from(x), f64::from(y));
    match num::to_fixed(m, x, y) {
        Some(p) => p,
        None => {
            f.far = true;
            num::to_fixed_saturated(m, x, y)
        }
    }
}

/// Рисование сетки (§11.3, §11.4, §12): элементы по порядку потока, позже — сверху.
/// `Some(вид)` — поток нарушен (Р8); нарисованное до нарушения остаётся («черновик» —
/// как gs).
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    mesh: &Mesh,
    m: &[f32; 6],
    palette: Option<&Palette>,
) -> Option<&'static str> {
    // gs не ограничивает значение функции в вершине у типа 5 и массива функций; у
    // DeviceGray и DeviceRGB перевод в устройство зажимает сам — разницы с gs нет (замер
    // S1-28 т45, `measurements.md` §9), `pdf.by_standard` не нужен (ревью диффа, п. 8).
    f.colors.free_vertices = matches!(mesh.kind, 4 | 5)
        && (mesh.kind == 5 || matches!(f.colors.funcs, Funcs::Many(_)))
        && !matches!(
            *f.colors.space,
            ifpdf_content::ColorSpace::DeviceGray | ifpdf_content::ColorSpace::DeviceRGB
        );
    match mesh.kind {
        4 => {
            let mut reader = FreeForm::new(&mesh.layout, &mesh.data);
            loop {
                if f.stopped() {
                    return None;
                }
                match reader.next() {
                    Next::Item(tri) => {
                        let [a, b, c] = &tri;
                        let p = [a, b, c].map(|v| point(f, m, v.x, v.y));
                        let mut cols = Vec::with_capacity(3);
                        for v in &tri {
                            match vertex_col(f, &v.c, palette) {
                                Ok(c) => cols.push(c),
                                Err(kind) => return Some(kind),
                            }
                        }
                        if let [a, b, c] = cols.as_slice() {
                            f.grid_triangle(p, [a, b, c]);
                        }
                    }
                    Next::End => return None,
                    Next::Broken(kind) => return Some(kind),
                }
            }
        }
        5 => {
            let mut rows = match Lattice::new(&mesh.layout, &mesh.data, mesh.row_vertices) {
                Ok(rows) => rows,
                Err(kind) => return Some(kind),
            };
            // Два ряда — точки и компоненты подряд; цвет вершины — при рисовании ячейки
            // (память — [`lattice_memory`], сверена до чтения).
            let n = mesh.layout.n;
            let mut prev = Row::with_capacity(mesh.row_vertices, n);
            let mut cur = Row::with_capacity(mesh.row_vertices, n);
            let mut first = true;
            let check = !f.colors.funcs.some() && palette.is_some();
            loop {
                if f.stopped() {
                    return None;
                }
                match rows.next_row(&mut cur, &mut |x, y| point(f, m, x, y)) {
                    Next::Item(()) => {}
                    Next::End => return None,
                    Next::Broken(kind) => return Some(kind),
                }
                // Индекс вне таблицы — до рисования ячеек ряда (§10.2).
                if let Some(p) = palette.filter(|_| check)
                    && (0..cur.points.len()).any(|i| {
                        let first = cur.color(i, n).first().copied().unwrap_or(0.0);
                        palette_index(p, first).is_none()
                    })
                {
                    return Some(OUTSIDE_PALETTE);
                }
                if first {
                    // Цвета первого ряда — по порядку, как у прочих рядов в ячейках (жалоба
                    // функции — у первой вершины потока, и у решётки из одного ряда).
                    for i in 0..cur.points.len() {
                        if let Err(kind) = vertex_col(f, cur.color(i, n), palette) {
                            return Some(kind);
                        }
                    }
                } else {
                    // §11.4: ячейка между рядами r и r + 1, столбцами i − 1 и i —
                    // диагональ (r, i) → (r + 1, i − 1); сначала верхний треугольник.
                    let mut left: Option<(P, P, Col, Col)> = None;
                    for (i, (&up, &down)) in prev.points.iter().zip(&cur.points).enumerate() {
                        if f.stopped() {
                            return None;
                        }
                        let top = match vertex_col(f, prev.color(i, n), palette) {
                            Ok(c) => c,
                            Err(kind) => return Some(kind),
                        };
                        let bottom = match vertex_col(f, cur.color(i, n), palette) {
                            Ok(c) => c,
                            Err(kind) => return Some(kind),
                        };
                        if let Some((pa, pc, a, c)) = &left {
                            f.grid_triangle([*pa, up, *pc], [a, &top, c]);
                            f.grid_triangle([up, *pc, down], [&top, c, &bottom]);
                        }
                        left = Some((up, down, top, bottom));
                    }
                }
                first = false;
                std::mem::swap(&mut prev, &mut cur);
            }
        }
        kind => {
            let mut reader = Patches::new(&mesh.layout, &mesh.data, kind == 7);
            loop {
                if f.stopped() {
                    return None;
                }
                let raw = match reader.next() {
                    Next::Item(raw) => raw,
                    Next::End => return None,
                    Next::Broken(kind) => return Some(kind),
                };
                let points = raw.points.map(|(x, y)| point(f, m, x, y));
                let inner = raw.inner.map(|inner| inner.map(|(x, y)| point(f, m, x, y)));
                let (mut p, given) = poles(&points, inner.as_ref());
                if !given {
                    coons(&mut p);
                }
                let mut cols = Vec::with_capacity(4);
                for c in &raw.colors {
                    match vertex_col(f, c, palette) {
                        Ok(c) => cols.push(c),
                        Err(kind) => return Some(kind),
                    }
                }
                let Ok([c0, c1, c2, c3]) = <[Col; 4]>::try_from(cols) else {
                    return None;
                };
                // Цвета вершин 0…3 (§6.1): C[0][0], C[1][0], C[1][1], C[0][1].
                f.patch(&Patch {
                    p,
                    c: [[c0, c3], [c1, c2]],
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Запись чисел старшим битом вперёд: (значение, биты), `None` — выравнивание.
    fn pack(items: &[Option<(u32, u8)>]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut pos = 0u64;
        for item in items {
            match item {
                None => pos = pos.div_ceil(8) * 8,
                Some((v, n)) => {
                    for k in (0..*n).rev() {
                        let bit = (u64::from(*v) >> k) & 1;
                        let byte = (pos / 8) as usize;
                        if out.len() <= byte {
                            out.resize(byte + 1, 0);
                        }
                        if bit == 1 {
                            out[byte] |= 0x80 >> (pos % 8);
                        }
                        pos += 1;
                    }
                }
            }
        }
        out.resize(pos.div_ceil(8) as usize, 0);
        out
    }

    #[test]
    fn bits_all_widths() {
        for n in [1u8, 2, 4, 8, 12, 16, 24, 32] {
            let max = if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
            let values = [0, max, max / 3, 1.min(max)];
            let data = pack(&values.map(|v| Some((v, n))));
            let mut b = Bits::new(&data);
            for v in values {
                assert_eq!(b.read(n), Some(v), "{n} бит");
            }
        }
    }

    #[test]
    fn decode_endpoints() {
        for n in [1u8, 8, 16, 32] {
            let max = if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
            assert_eq!(decode(0, n, -5.0, 7.0), -5.0);
            assert_eq!(decode(max, n, -5.0, 7.0), 7.0);
        }
        assert_eq!(decode(128, 8, 0.0, 255.0), 128.0);
    }

    fn layout(coord: u8, comp: u8, flag: u8, n: usize) -> Layout {
        let mut decode = vec![0.0, 1000.0, 0.0, 1000.0];
        for _ in 0..n {
            decode.extend([0.0, 1.0]);
        }
        Layout {
            coord,
            comp,
            flag,
            decode,
            n,
        }
    }

    /// Тип 4: флаг с нового байта, выравнивание после вершины; флаги 1 и 2 берут вершины
    /// прежнего треугольника по ISO 32000-1 §8.7.4.5.5.
    #[test]
    fn free_form_flags_and_alignment() {
        let l = layout(4, 2, 2, 1);
        let v = |x: u32, y: u32, c: u32| [Some((x, 4)), Some((y, 4)), Some((c, 2)), None];
        // Флаг — сразу перед вершиной, выравнивание — после неё.
        let mut items = vec![Some((0, 2))];
        items.extend(v(1, 2, 0));
        items.push(Some((3, 2)));
        items.extend(v(3, 4, 1));
        items.push(Some((0, 2)));
        items.extend(v(5, 6, 2));
        items.push(Some((1, 2)));
        items.extend(v(7, 8, 3));
        items.push(Some((2, 2)));
        items.extend(v(9, 10, 3));
        let data = pack(&items);
        let mut f = FreeForm::new(&l, &data);
        let xs = |t: &[Vertex; 3]| t.clone().map(|v| (v.x / (1000.0 / 15.0)).round() as i32);
        let Next::Item(t0) = f.next() else { panic!() };
        assert_eq!(xs(&t0), [1, 3, 5]);
        let Next::Item(t1) = f.next() else { panic!() };
        assert_eq!(xs(&t1), [3, 5, 7]);
        let Next::Item(t2) = f.next() else { panic!() };
        assert_eq!(xs(&t2), [3, 7, 9]);
        assert_eq!(f.next(), Next::End);
    }

    #[test]
    fn free_form_first_flag_and_cut() {
        let l = layout(8, 8, 8, 1);
        let data = pack(&[Some((1, 8)), Some((1, 8)), Some((1, 8)), Some((1, 8))]);
        assert!(matches!(FreeForm::new(&l, &data).next(), Next::Broken(_)));
        // Флаг 0 и полторы вершины.
        let data = pack(&[
            Some((0, 8)),
            Some((1, 8)),
            Some((1, 8)),
            Some((1, 8)),
            Some((0, 8)),
        ]);
        assert!(matches!(FreeForm::new(&l, &data).next(), Next::Broken(_)));
    }

    #[test]
    fn lattice_rows_checked_before_allocation() {
        let l = layout(8, 8, 8, 1);
        let data = vec![0u8; 3 * 4];
        let mut rows = Lattice::new(&l, &data, 2).unwrap();
        let mut row = Row::with_capacity(2, 1);
        let mut to_p = |x: f32, y: f32| P::new(x as i64, y as i64);
        for _ in 0..2 {
            assert_eq!(rows.next_row(&mut row, &mut to_p), Next::Item(()));
            assert_eq!((row.points.len(), row.comps.len()), (2, 2));
        }
        assert_eq!(rows.next_row(&mut row, &mut to_p), Next::End);
        assert!(Lattice::new(&l, &data, 2_147_483_647).is_err());
        assert!(Lattice::new(&l, &data, 1).is_err());
        // 9 байт: ряд (6) и ещё одна вершина (3) — неполный ряд.
        let short = [0u8; 9];
        let mut rows = Lattice::new(&l, &short, 2).unwrap();
        assert!(matches!(rows.next_row(&mut row, &mut to_p), Next::Item(())));
        assert!(matches!(
            rows.next_row(&mut row, &mut to_p),
            Next::Broken(_)
        ));
    }

    /// Флаги 1–3 у патча: точки 0…3 и цвета 0–1 — край прежнего (ISO 32000-1 §8.7.4.5.7).
    #[test]
    fn patch_flags_share_edges() {
        let l = layout(8, 8, 8, 1);
        let mut items = vec![Some((0u32, 8u8))];
        for k in 0..12 {
            items.extend([Some((k, 8)), Some((100 + k, 8))]);
        }
        for c in 0..4 {
            items.push(Some((c * 60, 8)));
        }
        for flag in 1..=3u32 {
            items.extend([None, Some((flag, 8))]);
            for k in 0..8 {
                items.extend([Some((20 * flag + k, 8)), Some((0, 8))]);
            }
            items.extend([Some((10, 8)), Some((20, 8))]);
        }
        let data = pack(&items);
        let mut p = Patches::new(&l, &data, false);
        let Next::Item(first) = p.next() else {
            panic!()
        };
        let mut prev = first;
        for flag in 1..=3usize {
            let Next::Item(next) = p.next() else { panic!() };
            for j in 0..4 {
                assert_eq!(
                    next.points[j],
                    prev.points[(3 * flag + j) % 12],
                    "флаг {flag}"
                );
            }
            assert_eq!(next.colors[0], prev.colors[flag]);
            assert_eq!(next.colors[1], prev.colors[(flag + 1) % 4]);
            prev = next;
        }
        assert_eq!(p.next(), Next::End);
    }

    /// Тип 7: внутренние точки потока i0…i3 — `P11`, `P21`, `P22`, `P12` (§12.1).
    #[test]
    fn tensor_inner_order() {
        let s: [u8; 12] = std::array::from_fn(|k| k as u8);
        let (p, given) = poles(&s, Some(&[100, 101, 102, 103]));
        assert!(given);
        assert_eq!([p[1][1], p[2][1], p[2][2], p[1][2]], [100, 101, 102, 103]);
        assert_eq!([p[0][0], p[3][0], p[3][3], p[0][3]], [0, 3, 6, 9]);
        assert_eq!([p[1][0], p[2][0], p[3][1], p[0][1]], [1, 2, 4, 11]);
    }
}
