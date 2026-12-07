//! Модульные тесты изображений: формулы §2 и §4 против перебора и случаи
//! `research/24` §9 (столбец «Ожидается» — замер gs 10.08.0). Без gs.

use super::place::{Dda, Edge, ceil_div, parallelogram};
use super::*;
use crate::region::PixelRect;

/// Детерминированный xorshift.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % (hi - lo + 1) as u64) as i64
    }
}

// ---------------------------------------------------------------- перебор §2.4–2.6

/// Шаг, промежуток которого содержит центр ячейки `x`, — перебором всех шагов.
fn brute_step(dda: &Dda, x: i64, edge: Edge) -> Option<i64> {
    let c = 256 * x + 128;
    (0..dda.n).find(|&k| {
        let (a, b) = (dda.at(k), dda.at(k + 1));
        let (lo, hi) = (a.min(b), a.max(b));
        match edge {
            Edge::Low => lo <= c && c < hi,
            Edge::High => lo < c && c <= hi,
        }
    })
}

#[test]
fn dda_steps_match_brute_force() {
    let mut rng = Rng(0x5EED_1717);
    for _ in 0..4000 {
        let n = rng.range(1, 12);
        let d = rng.range(-3000, 3000);
        let base = rng.range(-2000, 2000);
        let dda = Dda { base, d, n };
        for edge in [Edge::Low, Edge::High] {
            let (lo, hi) = (base.min(base + d) / 256 - 3, base.max(base + d) / 256 + 3);
            for x in lo..=hi {
                let want = brute_step(&dda, x, edge);
                assert_eq!(dda.step_at(x, edge), want, "{dda:?} {edge:?} x = {x}");
                if let Some(k) = want {
                    let (x0, x1) = dda.cells(k, edge);
                    assert!(
                        x0 <= x && x < x1,
                        "{dda:?} {edge:?} k = {k}: {x0}..{x1} ∌ {x}"
                    );
                }
            }
            // Ячейки всех шагов — объединение ячеек шагов.
            let (a0, a1) = dda.all(edge);
            for x in lo..=hi {
                assert_eq!((a0..a1).contains(&x), brute_step(&dda, x, edge).is_some());
            }
        }
    }
}

/// §2.4: пол честный и при отрицательной протяжённости; DDA точно ⌊k·D/N⌋.
#[test]
fn dda_floor_is_honest() {
    let dda = Dda {
        base: 0,
        d: -300,
        n: 4,
    };
    let got: Vec<i64> = (0..=4).map(|k| dda.at(k)).collect();
    assert_eq!(got, [0, -75, -150, -225, -300]);
    let dda = Dda {
        base: 10,
        d: -7,
        n: 3,
    };
    // ⌊−7/3⌋ = −3, ⌊−14/3⌋ = −5.
    assert_eq!((dda.at(1), dda.at(2)), (7, 5));
    assert_eq!(ceil_div(-7, 2), -3);
}

/// Пиксели размещения перебором: у каждого пикселя страницы — отсчёт, промежутки
/// которого по обеим осям содержат центр (по `Dda::at`, без `step_at` и `cells`).
fn brute_ortho(p: &Placement, page: &PixelRect) -> Vec<(i32, i32, u32, u32)> {
    let (along, across) = p.axes();
    let mut out = Vec::new();
    for y in page.y0..page.y1 {
        for x in page.x0..page.x1 {
            let (a, c) = match p.orientation {
                Orientation::Landscape => (i64::from(y), i64::from(x)),
                _ => (i64::from(x), i64::from(y)),
            };
            if let (Some(i), Some(j)) = (
                brute_step(&along, a, p.along),
                brute_step(&across, c, Edge::Low),
            ) {
                out.push((x, y, i as u32, j as u32));
            }
        }
    }
    out.sort();
    out
}

fn spans_of(p: &Placement, page: &PixelRect) -> Vec<(i32, i32, u32, u32)> {
    let mut out = Vec::new();
    for j in 0..p.height {
        p.row_spans(j, page, u64::MAX, |y, x0, x1, i| {
            for x in x0..x1 {
                out.push((x, y, i, j));
            }
        })
        .unwrap();
    }
    out.sort();
    out
}

fn random_ctm(rng: &mut Rng, skew: bool) -> [f32; 6] {
    let v =
        |rng: &mut Rng, lo: i64, hi: i64, den: i64| (rng.range(lo, hi) as f64 / den as f64) as f32;
    let (a, b, c, d) = if skew {
        (
            v(rng, -40, 40, 8),
            v(rng, -40, 40, 8),
            v(rng, -40, 40, 8),
            v(rng, -40, 40, 8),
        )
    } else if rng.next().is_multiple_of(2) {
        (v(rng, -48, 48, 8), 0.0, 0.0, v(rng, -48, 48, 8))
    } else {
        (0.0, v(rng, -48, 48, 8), v(rng, -48, 48, 8), 0.0)
    };
    [a, b, c, d, v(rng, -64, 128, 16), v(rng, -64, 128, 16)]
}

#[test]
fn ortho_spans_match_brute_force() {
    let mut rng = Rng(0xD0_17);
    let page = PixelRect {
        x0: -8,
        y0: -8,
        x1: 24,
        y1: 24,
    };
    let mut checked = 0;
    for _ in 0..3000 {
        let ctm = random_ctm(&mut rng, false);
        let (w, h) = (rng.range(1, 7) as u32, rng.range(1, 7) as u32);
        let branch = [Branch::Mono, Branch::Color, Branch::Frac][(rng.next() % 3) as usize];
        let kind = [Kind::Image, Kind::Stencil][(rng.next() % 2) as usize];
        let p = Placement::new(&ctm, w, h, branch, kind, Context::Page, &Rules::default());
        if p.orientation == Orientation::Skew {
            continue;
        }
        checked += 1;
        assert_eq!(
            spans_of(&p, &page),
            brute_ortho(&p, &page),
            "{ctm:?} {w}×{h} {branch:?}"
        );
        // Все закрашенные пиксели — внутри bounds().
        let b = p.bounds();
        for (x, y, _, _) in spans_of(&p, &page) {
            assert!(x >= b.x0 && x < b.x1 && y >= b.y0 && y < b.y1);
        }
    }
    assert!(checked > 2500);
}

/// Сдвиг размещения на целое число пикселей (бриф S1-49, посадка 3, правило 3, Ж2):
/// отсчёты размещения со сдвигом — те же, что без сдвига, смещённые на (dx, dy), у прямых
/// и косых размещений, и далеко от начала (|X| ≥ 2¹⁶).
#[test]
fn offset_shifts_placement_exactly() {
    let mut rng = Rng(0x5149);
    let page = PixelRect {
        x0: -8,
        y0: -8,
        x1: 24,
        y1: 24,
    };
    for n in 0..600 {
        let ctm = random_ctm(&mut rng, n % 3 == 0);
        let (w, h) = (rng.range(1, 7) as u32, rng.range(1, 7) as u32);
        let branch = [Branch::Mono, Branch::Color, Branch::Frac][(rng.next() % 3) as usize];
        let kind = [Kind::Image, Kind::Stencil][(rng.next() % 2) as usize];
        let p = Placement::new(&ctm, w, h, branch, kind, Context::Page, &Rules::default());
        let want = spans_of(&p, &page);
        for (dx, dy) in [(3, -5), (70_001, 90_003)] {
            let q = p.clone().with_offset(dx, dy);
            let seen = PixelRect {
                x0: page.x0 + dx,
                y0: page.y0 + dy,
                x1: page.x1 + dx,
                y1: page.y1 + dy,
            };
            let got: Vec<_> = spans_of(&q, &seen)
                .into_iter()
                .map(|(x, y, i, j)| (x - dx, y - dy, i, j))
                .collect();
            assert_eq!(got, want, "{ctm:?} {w}×{h} ({dx}, {dy})");
            let (b, c) = (p.bounds(), q.bounds());
            assert_eq!(
                (c.x0 - dx, c.y0 - dy, c.x1 - dx, c.y1 - dy),
                (b.x0, b.y0, b.x1, b.y1)
            );
        }
    }
}

/// Пиксель параллелограмма перебором (§2.6): центр (xc, yc) с y_min ≤ yc < y_max внутри
/// замкнутого параллелограмма p0 + s·a + t·b (s, t ∈ [0, 1]) и остаётся внутри при
/// сдвиге вправо на бесконечно малое — это и есть X_l ≤ xc < X_r. Точно в целых.
fn brute_inside(quad: &[(i64, i64); 4], xc: i128, yc: i128) -> bool {
    let p0 = (i128::from(quad[0].0), i128::from(quad[0].1));
    let a = (i128::from(quad[1].0) - p0.0, i128::from(quad[1].1) - p0.1);
    let b = (i128::from(quad[3].0) - p0.0, i128::from(quad[3].1) - p0.1);
    let det = a.0 * b.1 - a.1 * b.0;
    if det == 0 {
        return false;
    }
    let ys = quad.iter().map(|p| i128::from(p.1));
    let (ymin, ymax) = (ys.clone().min().unwrap(), ys.max().unwrap());
    if !(ymin <= yc && yc < ymax) {
        return false;
    }
    let sg = det.signum();
    let (dx, dy) = (xc - p0.0, yc - p0.1);
    let s = (dx * b.1 - dy * b.0) * sg;
    let t = (a.0 * dy - a.1 * dx) * sg;
    let (ds, dt) = (b.1 * sg, -a.1 * sg);
    let full = det.abs();
    let lower = |v: i128, dv: i128| v > 0 || (v == 0 && dv >= 0);
    let upper = |v: i128, dv: i128| v < full || (v == full && dv <= 0);
    lower(s, ds) && upper(s, ds) && lower(t, dt) && upper(t, dt)
}

#[test]
fn parallelograms_match_brute_force() {
    let mut rng = Rng(0xFA11_0717);
    let page = PixelRect {
        x0: -6,
        y0: -6,
        x1: 12,
        y1: 12,
    };
    for case in 0..6000 {
        // Углы на сетке 1/256 и на кратных 128 (центры) — чтобы ловить ничьи.
        let grid = if case % 2 == 0 { 1 } else { 128 };
        let p0 = (
            rng.range(-512, 1536) / grid * grid,
            rng.range(-512, 1536) / grid * grid,
        );
        let a = (
            rng.range(-900, 900) / grid * grid,
            rng.range(-900, 900) / grid * grid,
        );
        let b = (
            rng.range(-900, 900) / grid * grid,
            rng.range(-900, 900) / grid * grid,
        );
        let quad = [
            p0,
            (p0.0 + a.0, p0.1 + a.1),
            (p0.0 + a.0 + b.0, p0.1 + a.1 + b.1),
            (p0.0 + b.0, p0.1 + b.1),
        ];
        let mut got = Vec::new();
        parallelogram(&quad, &page, |y, x0, x1| {
            for x in x0..x1 {
                got.push((x, y));
            }
        });
        got.sort();
        let mut want = Vec::new();
        for y in page.y0..page.y1 {
            for x in page.x0..page.x1 {
                if brute_inside(&quad, 256 * i128::from(x) + 128, 256 * i128::from(y) + 128) {
                    want.push((x, y));
                }
            }
        }
        want.sort();
        // У вырожденного (площадь 0) перебор пуст; правило трапеций — тоже.
        assert_eq!(got, want, "{quad:?}");
    }
}

/// Соседние параллелограммы наклона делят стороны точно: каждый пиксель — не больше
/// одного отсчёта (§2.6).
#[test]
fn skew_samples_do_not_overlap() {
    let mut rng = Rng(0x5_1717);
    let page = PixelRect {
        x0: -16,
        y0: -16,
        x1: 32,
        y1: 32,
    };
    for _ in 0..400 {
        let ctm = random_ctm(&mut rng, true);
        let (w, h) = (rng.range(1, 6) as u32, rng.range(1, 6) as u32);
        let p = Placement::new(
            &ctm,
            w,
            h,
            Branch::Mono,
            Kind::Image,
            Context::Page,
            &Rules::default(),
        );
        let all = spans_of(&p, &page);
        let mut pixels: Vec<(i32, i32)> = all.iter().map(|q| (q.0, q.1)).collect();
        pixels.dedup();
        assert_eq!(pixels.len(), all.len(), "{ctm:?} {w}×{h}");
    }
}

// ---------------------------------------------------------------- случаи §9

/// CTM одного `cm` на базовой матрице страницы (§2.1): [s 0 0 −s 0 Hpx] во float32,
/// s = f32(dpi/72), Hpx = ⌊H·dpi/72 + 0,5⌋ (H во float32); CTM = (f32(a·s), f32(−b·s),
/// f32(c·s), f32(−d·s), f32(e·s), f32(−f·s + Hpx)), a…f — float32.
fn page_ctm(cm: [f64; 6], height: f64, dpi: f64) -> [f32; 6] {
    let s = f64::from((dpi / 72.0) as f32);
    let hpx = (f64::from(height as f32) * dpi / 72.0 + 0.5).floor();
    let [a, b, c, d, e, f] = cm.map(|v| f64::from(v as f32));
    [
        (a * s) as f32,
        (-b * s) as f32,
        (c * s) as f32,
        (-d * s) as f32,
        (e * s) as f32,
        (-f * s + hpx) as f32,
    ]
}

fn pixels(side: f64, dpi: f64) -> i32 {
    (f64::from(side as f32) * dpi / 72.0 + 0.5).floor() as i32
}

/// cm «поворот α масштаб s, сдвиг (tx ty)» (§9, «Как читать»).
fn rot(deg: f64, s: f64, tx: f64, ty: f64) -> [f64; 6] {
    let (sin, cos) = deg.to_radians().sin_cos();
    [s * cos, s * sin, -s * sin, s * cos, tx, ty]
}

/// Маска `/Mask` случая: ширина, высота, биты по строкам (1 закрывает), `/Decode [1 0]`.
struct MaskOf {
    w: u32,
    h: u32,
    bits: &'static str,
    inverted: bool,
}

/// Случай §9: изображение w × h, значение пластины у каждого отсчёта по строкам
/// (`plate`), ветка, вид, cm, страница, dpi, ожидаемое «x… y…: строки».
struct Case {
    id: &'static str,
    w: u32,
    h: u32,
    plate: &'static [u8],
    branch: Branch,
    kind: Kind,
    cm: [f64; 6],
    page: (f64, f64),
    dpi: f64,
    mask: Option<MaskOf>,
    expect: &'static str,
}

const G: Branch = Branch::Mono;
const C: Branch = Branch::Color;
const F: Branch = Branch::Frac;
const I: Kind = Kind::Image;
const S: Kind = Kind::Stencil;

#[allow(clippy::too_many_arguments)]
fn case(
    id: &'static str,
    w: u32,
    h: u32,
    plate: &'static [u8],
    branch: Branch,
    kind: Kind,
    cm: [f64; 6],
    page: (f64, f64),
    expect: &'static str,
) -> Case {
    Case {
        id,
        w,
        h,
        plate,
        branch,
        kind,
        cm,
        page,
        dpi: 72.0,
        mask: None,
        expect,
    }
}

/// Диапазон «0–3» или «5».
fn range(text: &str) -> (i32, i32) {
    match text.split_once('–') {
        Some((a, b)) => (a.parse().unwrap(), b.parse().unwrap()),
        None => {
            let v = text.parse().unwrap();
            (v, v)
        }
    }
}

/// Ожидаемая пластина страницы: «x0–1 y0–1: DF 9F / 5F 1F» или «пусто».
fn expected(text: &str, width: i32, height: i32) -> Vec<u8> {
    let mut plate = vec![0u8; (width * height) as usize];
    if text == "пусто" {
        return plate;
    }
    let (head, rows) = text.split_once(": ").unwrap();
    let (xs, ys) = head.split_once(' ').unwrap();
    let ((x0, _), (y0, _)) = (range(&xs[1..]), range(&ys[1..]));
    for (dy, row) in rows.split(" / ").enumerate() {
        for (dx, token) in row.split(' ').enumerate() {
            let v = if token == ".." {
                0
            } else {
                u8::from_str_radix(token, 16).unwrap()
            };
            plate[((y0 + dy as i32) * width + x0 + dx as i32) as usize] = v;
        }
    }
    plate
}

/// Пластина нашего размещения: пиксель берёт значение своего отсчёта; у `/Mask` — если
/// отсчёт маски у его центра открывает (§5.2).
fn rendered(c: &Case, rules: &Rules) -> Vec<u8> {
    let (width, height) = (pixels(c.page.0, c.dpi), pixels(c.page.1, c.dpi));
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: width,
        y1: height,
    };
    let ctm = page_ctm(c.cm, c.page.1, c.dpi);
    let mut open = vec![true; (width * height) as usize];
    if let Some(m) = &c.mask {
        open.fill(false);
        let bits: Vec<bool> = m
            .bits
            .chars()
            .filter(|ch| *ch != '/')
            .map(|ch| ch == '1')
            .collect();
        let p = Placement::new(
            &ctm,
            m.w,
            m.h,
            Branch::Mono,
            Kind::Mask {
                width: c.w,
                height: c.h,
            },
            Context::Page,
            rules,
        );
        for j in 0..m.h {
            p.row_spans(j, &page, u64::MAX, |y, x0, x1, i| {
                let closed = bits[(j * m.w + i) as usize] != m.inverted;
                for x in x0..x1 {
                    open[(y * width + x) as usize] = !closed;
                }
            })
            .unwrap();
        }
    }
    let p = Placement::new(&ctm, c.w, c.h, c.branch, c.kind, Context::Page, rules);
    let mut plate = vec![0u8; (width * height) as usize];
    for j in 0..c.h {
        p.row_spans(j, &page, u64::MAX, |y, x0, x1, i| {
            for x in x0..x1 {
                let at = (y * width + x) as usize;
                if open[at] {
                    plate[at] = c.plate[(j * c.w + i) as usize];
                }
            }
        })
        .unwrap();
    }
    plate
}

/// Случаи §9 групп A, B, R и маски M8–M12 (значения пластин — 255 − v у серого, v у
/// CMYK и красок, FF у закрашенного отсчёта маски).
fn cases() -> Vec<Case> {
    let gray2 = &[0xBF, 0x3F];
    let k2 = &[0x40, 0xC0];
    let r2 = [2.0, 0.0, 0.0, 1.0, 0.5, 0.0];
    let land = [0.0, -2.0, 1.0, 0.0, 0.0, 2.5];
    let quad = &[0xDF, 0x9F, 0x5F, 0x1F];
    let mut all = vec![
        case("A1", 2, 1, gray2, G, I, r2, (3.0, 1.0), "x0–1 y0: BF 3F"),
        case("A2", 2, 1, k2, C, I, r2, (3.0, 1.0), "x1–2 y0: 40 C0"),
        case("A3", 2, 1, gray2, F, I, r2, (3.0, 1.0), "x1–2 y0: BF 3F"),
        case(
            "A4",
            2,
            1,
            &[0x3F, 0xBF],
            F,
            I,
            r2,
            (3.0, 1.0),
            "x1–2 y0: 3F BF",
        ),
        case("A5", 2, 1, &[0xFF, 0x00], G, I, r2, (3.0, 1.0), "x0 y0: FF"),
        case("A6", 2, 1, &[0x00, 0xFF], G, S, r2, (3.0, 1.0), "x1 y0: FF"),
        case(
            "A7",
            2,
            1,
            &[0xBB, 0x33],
            G,
            I,
            r2,
            (3.0, 1.0),
            "x0–1 y0: BB 33",
        ),
        case(
            "A8",
            2,
            1,
            &[0x32, 0x82],
            G,
            I,
            r2,
            (3.0, 1.0),
            "x0–1 y0: 32 82",
        ),
        case("A9", 2, 1, k2, G, I, r2, (3.0, 1.0), "x0–1 y0: 40 C0"),
        case("A10", 2, 1, k2, C, I, r2, (3.0, 1.0), "x1–2 y0: 40 C0"),
        case("A11", 2, 1, gray2, G, I, r2, (3.0, 1.0), "x0–1 y0: BF 3F"),
        case(
            "A12",
            2,
            1,
            gray2,
            G,
            I,
            land,
            (1.0, 3.0),
            "x0 y0–1: BF / 3F",
        ),
        case("A13", 2, 1, k2, C, I, land, (1.0, 3.0), "x0 y1–2: 40 / C0"),
        case(
            "A14",
            2,
            1,
            &[0x3F, 0xBF],
            F,
            I,
            land,
            (1.0, 3.0),
            "x0 y0–1: 3F / BF",
        ),
        case(
            "A15",
            1,
            2,
            gray2,
            G,
            I,
            [1.0, 0.0, 0.0, 2.0, 0.0, 0.5],
            (1.0, 3.0),
            "x0 y0–1: BF / 3F",
        ),
        case(
            "A16",
            1,
            2,
            k2,
            C,
            I,
            [1.0, 0.0, 0.0, 2.0, 0.0, 0.5],
            (1.0, 3.0),
            "x0 y0–1: 40 / C0",
        ),
        case(
            "A17",
            1,
            2,
            gray2,
            G,
            I,
            [1.0, 0.0, 0.0, -2.0, 0.0, 2.5],
            (1.0, 3.0),
            "x0 y0–1: 3F / BF",
        ),
        case(
            "A18",
            2,
            1,
            gray2,
            G,
            I,
            [-2.0, 0.0, 0.0, 1.0, 2.5, 0.0],
            (3.0, 1.0),
            "x0–1 y0: 3F BF",
        ),
        case(
            "A19",
            2,
            1,
            k2,
            C,
            I,
            [-2.0, 0.0, 0.0, 1.0, 2.5, 0.0],
            (3.0, 1.0),
            "x1–2 y0: C0 40",
        ),
        case(
            "A20",
            4,
            1,
            &[0xEF, 0xAF, 0x6F, 0x2F],
            G,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.5, 0.0],
            (5.0, 1.0),
            "x0–3 y0: EF AF 6F 2F",
        ),
        case(
            "A21",
            4,
            1,
            &[0x10, 0x50, 0x90, 0xD0],
            C,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.5, 0.0],
            (5.0, 1.0),
            "x1–4 y0: 10 50 90 D0",
        ),
        case(
            "A22",
            4,
            1,
            &[0xEF, 0xAF, 0x6F, 0x2F],
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: AF 2F",
        ),
        case(
            "A23",
            4,
            1,
            &[0x10, 0x50, 0x90, 0xD0],
            C,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: 10 90",
        ),
        case(
            "A24",
            6,
            1,
            &[0xEF, 0xCF, 0xAF, 0x8F, 0x6F, 0x4F],
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: CF 6F",
        ),
        case(
            "A25",
            2,
            1,
            gray2,
            G,
            I,
            [6.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (6.0, 1.0),
            "x0–5 y0: BF BF BF 3F 3F 3F",
        ),
        case(
            "A26",
            3,
            1,
            &[0xDF, 0x7F, 0x1F],
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: DF 1F",
        ),
        case(
            "A27",
            3,
            1,
            &[0xDF, 0x7F, 0x1F],
            G,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (4.0, 1.0),
            "x0–3 y0: DF 7F 7F 1F",
        ),
        case(
            "A28",
            3,
            1,
            &[0x20, 0x80, 0xE0],
            C,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (4.0, 1.0),
            "x0–3 y0: 20 80 80 E0",
        ),
        Case {
            dpi: 300.0,
            ..case(
                "A29",
                1,
                2,
                gray2,
                G,
                I,
                [1.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                (1.0, 14.0),
                "x0–3 y50–57: BF BF BF BF / BF BF BF BF / BF BF BF BF / BF BF BF BF / 3F 3F 3F 3F / 3F 3F 3F 3F / 3F 3F 3F 3F / 3F 3F 3F 3F",
            )
        },
        case(
            "A30",
            1,
            1,
            &[0xFF],
            G,
            I,
            [1.4, 0.0, 0.0, 1.0, 0.3, 0.0],
            (3.0, 1.0),
            "x0–1 y0: FF FF",
        ),
        case(
            "A31",
            2,
            1,
            gray2,
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, -0.5, 0.0],
            (2.0, 1.0),
            "x0 y0: 3F",
        ),
        case(
            "A32",
            2,
            1,
            gray2,
            G,
            I,
            [2.0078125, 0.0, 0.0, 1.0, 0.5, 0.0],
            (3.0, 1.0),
            "x0–2 y0: BF BF 3F",
        ),
        case(
            "B1",
            1,
            1,
            &[0xFF],
            G,
            I,
            [0.4, 0.0, 0.0, 0.4, 0.1, 0.1],
            (2.0, 2.0),
            "x0 y1: FF",
        ),
        case(
            "B2",
            2,
            1,
            &[0xFF, 0xFF],
            G,
            I,
            [0.4, 0.0, 0.0, 0.4, 0.1, 0.1],
            (2.0, 2.0),
            "пусто",
        ),
        case(
            "B3",
            1,
            1,
            &[0xFF],
            G,
            S,
            [0.3, 0.0, 0.0, 0.3, 0.6, 0.6],
            (2.0, 2.0),
            "x0 y1: FF",
        ),
        case(
            "B4",
            1,
            4,
            &[0xFF; 4],
            G,
            S,
            [0.2, 0.0, 0.0, 4.0, 1.7, 0.0],
            (3.0, 4.0),
            "x1 y0–3: FF / FF / FF / FF",
        ),
        case(
            "B5",
            1,
            4,
            &[0xFF; 4],
            G,
            I,
            [0.2, 0.0, 0.0, 4.0, 1.7, 0.0],
            (3.0, 4.0),
            "x1 y0–3: FF / FF / FF / FF",
        ),
        case(
            "B6",
            2,
            4,
            &[0xFF; 8],
            G,
            S,
            [0.2, 0.0, 0.0, 4.0, 1.7, 0.0],
            (3.0, 4.0),
            "пусто",
        ),
        case(
            "B7",
            1,
            1,
            &[0xFF],
            G,
            S,
            [1.2, 0.0, 0.0, 1.2, 0.6, 0.6],
            (3.0, 3.0),
            "x0–1 y1–2: FF FF / FF FF",
        ),
        case(
            "B8",
            1,
            1,
            &[0xFF],
            G,
            I,
            [1.2, 0.0, 0.0, 1.2, 0.6, 0.6],
            (3.0, 3.0),
            "x1 y1: FF",
        ),
        case(
            "B9",
            4,
            1,
            &[0xFF; 4],
            G,
            S,
            [4.0, 0.0, 0.0, 0.1, 0.0, 1.45],
            (4.0, 3.0),
            "x0–3 y1: FF FF FF FF",
        ),
        case(
            "B10",
            4,
            1,
            &[0xFF; 4],
            G,
            I,
            [4.0, 0.0, 0.0, 0.1, 0.0, 1.45],
            (4.0, 3.0),
            "x0–3 y1: FF FF FF FF",
        ),
        case(
            "B11",
            3,
            3,
            &[0xFF; 9],
            G,
            S,
            [3.0, 0.0, 0.0, 3.0, -0.5, -0.5],
            (3.0, 3.0),
            "x0–1 y0–2: FF FF / FF FF / FF FF",
        ),
        case(
            "B12",
            1,
            1,
            &[0xFF],
            G,
            S,
            [0.0, 0.3, -0.3, 0.0, 1.9, 0.6],
            (3.0, 2.0),
            "x1 y1: FF",
        ),
        case(
            "B13",
            1,
            4,
            &[0xFF; 4],
            G,
            S,
            [0.2, 0.0, 0.0, 4.0, 1.85, 0.0],
            (4.0, 4.0),
            "x1–2 y0–3: FF FF / FF FF / FF FF / FF FF",
        ),
        Case {
            mask: Some(MaskOf {
                w: 1,
                h: 4,
                bits: "0000",
                inverted: false,
            }),
            ..case(
                "B14",
                1,
                4,
                &[0xFF; 4],
                G,
                I,
                [0.2, 0.0, 0.0, 4.0, 1.85, 0.0],
                (4.0, 4.0),
                "x1 y0–3: FF / FF / FF / FF",
            )
        },
        case(
            "R1",
            2,
            2,
            quad,
            G,
            I,
            [0.0, 2.0, -2.0, 0.0, 2.0, 0.0],
            (2.0, 2.0),
            "x0–1 y0–1: 9F 1F / DF 5F",
        ),
        case(
            "R2",
            2,
            2,
            quad,
            G,
            I,
            [-2.0, 0.0, 0.0, -2.0, 2.0, 2.0],
            (2.0, 2.0),
            "x0–1 y0–1: 1F 5F / 9F DF",
        ),
        case(
            "R3",
            2,
            2,
            quad,
            G,
            I,
            [0.0, -2.0, 2.0, 0.0, 0.0, 2.0],
            (2.0, 2.0),
            "x0–1 y0–1: 5F DF / 1F 9F",
        ),
        case(
            "R4",
            2,
            2,
            quad,
            G,
            I,
            rot(0.001, 2.0, 0.5, 0.5),
            (3.0, 3.0),
            "x0–1 y0–1: DF 9F / 5F 1F",
        ),
        case(
            "R5",
            2,
            2,
            quad,
            G,
            I,
            rot(1.0, 2.0, 0.5, 0.5),
            (3.0, 3.0),
            "x0–1 y0–1: DF 9F / 5F 1F",
        ),
        case(
            "R6",
            2,
            2,
            quad,
            G,
            I,
            rot(30.0, 2.0, 1.5, 0.2),
            (4.0, 4.0),
            "x1–2 y1–3: 9F .. / DF 1F / 5F ..",
        ),
        case(
            "R7",
            2,
            2,
            &[0x20, 0x60, 0xA0, 0xE0],
            C,
            I,
            rot(45.0, 2.0, 2.0, 0.0),
            (4.0, 3.0),
            "x1–2 y1–2: 20 E0 / A0 ..",
        ),
        case(
            "R8",
            2,
            2,
            quad,
            G,
            I,
            [2.0, 0.0, 1.0, 2.0, 0.0, 0.0],
            (3.0, 2.0),
            "x0–2 y0–1: .. DF 9F / 5F 1F ..",
        ),
        case(
            "R9",
            2,
            1,
            &[0x3F, 0xBF],
            F,
            I,
            [2.0, 0.0, 0.5, 1.0, 0.5, 0.0],
            (3.0, 1.0),
            "x1–2 y0: 3F BF",
        ),
        case(
            "R10",
            3,
            3,
            &[0xFF, 0, 0xFF, 0, 0xFF, 0, 0xFF, 0, 0xFF],
            G,
            S,
            rot(30.0, 3.0, 1.5, 0.0),
            (4.0, 4.0),
            "x0–3 y0–3: .. .. FF .. / FF .. .. .. / .. .. .. FF / .. FF .. ..",
        ),
        case(
            "R11",
            2,
            2,
            quad,
            G,
            I,
            rot(89.999, 2.0, 2.0, 0.0),
            (2.0, 2.0),
            "x0–1 y0–1: 9F 1F / DF 5F",
        ),
        case(
            "R12",
            2,
            2,
            quad,
            G,
            I,
            [0.0, 2.0, 2.0, 0.0, 0.0, 0.0],
            (2.0, 2.0),
            "x0–1 y0–1: 1F 9F / 5F DF",
        ),
    ];
    let k22 = &[0x40, 0x80, 0xC0, 0xFF];
    let m4 = [4.0, 0.0, 0.0, 4.0, 0.0, 0.0];
    let with_mask = |c: Case, w, h, bits, inverted| Case {
        mask: Some(MaskOf {
            w,
            h,
            bits,
            inverted,
        }),
        ..c
    };
    all.push(with_mask(
        case(
            "M8",
            2,
            2,
            k22,
            C,
            I,
            m4,
            (4.0, 4.0),
            "x0–3 y0–3: 40 .. .. 80 / .. 40 80 .. / C0 .. .. FF / .. C0 FF ..",
        ),
        4,
        4,
        "0110/1001/0110/1001",
        false,
    ));
    all.push(with_mask(
        case(
            "M9",
            2,
            2,
            k22,
            C,
            I,
            m4,
            (4.0, 4.0),
            "x0–3 y0–3: .. 40 80 .. / 40 .. .. 80 / .. C0 FF .. / C0 .. .. FF",
        ),
        4,
        4,
        "0110/1001/0110/1001",
        true,
    ));
    let m10: &'static [u8] = &[
        0xFF, 0xF5, 0xEB, 0xE1, 0xD7, 0xCD, 0xC3, 0xB9, 0xAF, 0xA5, 0x9B, 0x91, 0x87, 0x7D, 0x73,
        0x69,
    ];
    all.push(with_mask(
        case(
            "M10",
            4,
            4,
            m10,
            G,
            I,
            m4,
            (4.0, 4.0),
            "x0–3 y0–3: FF F5 .. .. / D7 CD .. .. / .. .. 9B 91 / .. .. 73 69",
        ),
        2,
        2,
        "01/10",
        false,
    ));
    all.push(with_mask(
        case(
            "M11",
            2,
            2,
            k22,
            C,
            I,
            [0.0, 4.0, -4.0, 0.0, 4.0, 0.0],
            (4.0, 4.0),
            "x0–3 y0–3: 80 .. FF .. / .. 80 .. FF / .. 40 .. C0 / 40 .. C0 ..",
        ),
        4,
        4,
        "0110/1001/0110/1001",
        false,
    ));
    all.push(with_mask(
        case("M12", 2, 1, k2, C, I, r2, (3.0, 1.0), "пусто"),
        4,
        1,
        "0110",
        false,
    ));
    // Цепочка float32 матрицы `/Mask` (§5.2; ревью диффа шагов 4–5, п. 4): серое 1×1
    // с маской 7×1 «0101010» на [s 0 0 2 e 0], s = k/512 pt — там, где цепочка и точная
    // матрица маски кладут на пиксель разные отсчёты. Ожидается — замер gs 10.08.0
    // (`method/mask_f32.py`).
    for (id, k, e, page, expect) in [
        ("F1", 339, 0.125, 2.0, "x0–1 y0–1: .. .. / .. .."),
        ("F2", 769, 0.0, 3.0, "x0–2 y0–1: FF FF .. / FF FF .."),
        ("F3", 899, 0.25, 4.0, "x0–3 y0–1: .. FF .. .. / .. FF .. .."),
        (
            "F4",
            1153,
            0.25,
            4.0,
            "x0–3 y0–1: FF .. FF .. / FF .. FF ..",
        ),
        (
            "F5",
            1357,
            0.125,
            4.0,
            "x0–3 y0–1: FF .. FF .. / FF .. FF ..",
        ),
        ("F6", 601, 0.0, 3.0, "x0–2 y0–1: FF .. .. / FF .. .."),
    ] {
        let cm = [f64::from(k) / 512.0, 0.0, 0.0, 2.0, e, 0.0];
        all.push(with_mask(
            case(id, 1, 1, &[0xFF], G, I, cm, (page, 2.0), expect),
            7,
            1,
            "0101010",
            false,
        ));
    }
    all
}

/// Случаи, которые расходятся с §9 при правилах `rules`.
fn failures(rules: &Rules) -> Vec<String> {
    let mut out = Vec::new();
    for c in cases() {
        let (width, height) = (pixels(c.page.0, c.dpi), pixels(c.page.1, c.dpi));
        if rendered(&c, rules) != expected(c.expect, width, height) {
            out.push(c.id.to_string());
        }
    }
    out
}

/// §9 A, B, R, M8–M12: пиксели и отсчёты — как у gs.
#[test]
fn section_9_geometry_cases_match_ghostscript() {
    let mut report = Vec::new();
    for c in cases() {
        let (width, height) = (pixels(c.page.0, c.dpi), pixels(c.page.1, c.dpi));
        let got = rendered(&c, &Rules::default());
        let want = expected(c.expect, width, height);
        if got != want {
            report.push(format!("{}: {:02X?} ≠ {:02X?}", c.id, got, want));
        }
    }
    assert!(report.is_empty(), "{}", report.join("\n"));
}

/// A2: откат правила валит хотя бы один случай §9, который его ловит.
#[test]
fn geometry_rollbacks_fail_their_cases() {
    let off = |f: fn(&mut Rules)| {
        let mut rules = Rules::default();
        f(&mut rules);
        failures(&rules)
    };
    let branches = off(|r| r.branches = false);
    for id in ["A2", "A3", "A4", "A10", "A13", "A19", "A21", "A23", "M12"] {
        assert!(
            branches.contains(&id.to_string()),
            "ветки: {id} ∉ {branches:?}"
        );
    }
    let shift = off(|r| r.shift = false);
    for id in ["B1", "B5"] {
        assert!(shift.contains(&id.to_string()), "сдвиг: {id} ∉ {shift:?}");
    }
    // B3 и B4 подгонку не ловят: без неё сдвиг в 1 отсчёт кладёт середину в тот же
    // пиксель.
    let fit = off(|r| r.grid_fit = false);
    for id in ["B7", "B13"] {
        assert!(fit.contains(&id.to_string()), "подгонка: {id} ∉ {fit:?}");
    }
    // B14 откат маски не ловит: изображение и само закрывает один столбец. Правило §5.2
    // («та же тонкая полоса закрашивает 2 столбца как ImageMask и 1 столбец как /Mask»)
    // — на самой маске полосы B13: с откатом она закрывает 2 столбца.
    let columns = |rules: &Rules| {
        let p = Placement::new(
            &page_ctm([0.2, 0.0, 0.0, 4.0, 1.85, 0.0], 4.0, 72.0),
            1,
            4,
            Branch::Mono,
            Kind::Mask {
                width: 1,
                height: 4,
            },
            Context::Page,
            rules,
        );
        let page = PixelRect {
            x0: 0,
            y0: 0,
            x1: 4,
            y1: 4,
        };
        let mut xs = Vec::new();
        p.row_spans(0, &page, u64::MAX, |_, x0, x1, _| xs.extend(x0..x1))
            .unwrap();
        xs
    };
    assert_eq!(columns(&Rules::default()), [1]);
    let fitted = Rules {
        mask_unfitted: false,
        ..Rules::default()
    };
    assert_eq!(columns(&fitted), [1, 2]);
    // Цепочка float32 матрицы `/Mask`: точная матрица кладёт на пиксель соседний отсчёт.
    let exact = off(|r| r.mask_f32 = false);
    for id in ["F2", "F3", "F4", "F5", "F6"] {
        assert!(
            exact.contains(&id.to_string()),
            "цепочка /Mask: {id} ∉ {exact:?}"
        );
    }
    // Поза и DDA строки случаи §9 не различают (R4, R11 — серые: у наклона то же
    // правило [a, b)); их ловят два теста ниже.
    assert!(off(|r| r.orientation_by_extents = false).is_empty());
    assert!(off(|r| r.row_dda = false).is_empty());
}

/// §2.3: поза — по округлённым протяжённостям. CMYK 2×1 A2 с наклоном осей на 2⁻¹⁶
/// (сдвиг e поправлен так, что M.tx = 0,5 точно и граница отсчётов — снова на центре
/// пикселя 1) даёт Ry = Cx = 0 — портрет — и те же пиксели, что A2 (замер gs: x1–2,
/// правило (a, b] ветки CMYK). Откат «по матрице» делает его наклоном с [·, ·).
#[test]
fn tiny_skew_is_still_portrait() {
    let a2 = cases().into_iter().find(|c| c.id == "A2").unwrap();
    let t = 1.0 / 65536.0;
    let c = Case {
        cm: [2.0, t, -t, 1.0, 0.5 + t, 0.0],
        ..a2
    };
    let p = Placement::new(
        &page_ctm(c.cm, 1.0, 72.0),
        2,
        1,
        c.branch,
        c.kind,
        Context::Page,
        &Rules::default(),
    );
    assert_eq!(
        (p.orientation, p.origin.0, p.m[1] != 0.0),
        (Orientation::Portrait, 128, true)
    );
    let want = expected(c.expect, 3, 1);
    assert_eq!(rendered(&c, &Rules::default()), want);
    let by_matrix = Rules {
        orientation_by_extents: false,
        ..Rules::default()
    };
    assert_ne!(rendered(&c, &by_matrix), want);
}

/// §2.4, §2.6: DDA строки стартует с начала строки — сторона a = P(i+1, j) − P(i, j)
/// не зависит от j, сторона b = P(i, j+1) − P(i, j) — от i («b у всех отсчётов строки
/// одинаков»). Откат «общее округление по i и j» это ломает.
#[test]
fn row_dda_restarts_each_row() {
    let check = |rules: &Rules| {
        let mut rng = Rng(0xDDA_1717);
        let mut broken = 0;
        for _ in 0..500 {
            let ctm = random_ctm(&mut rng, true);
            let (w, h) = (rng.range(2, 7) as u32, rng.range(2, 7) as u32);
            let p = Placement::new(&ctm, w, h, Branch::Mono, Kind::Image, Context::Page, rules);
            let side = |i: u32, j: u32, di: u32, dj: u32| {
                let (a, b) = (p.corner(i, j), p.corner(i + di, j + dj));
                (b.0 - a.0, b.1 - a.1)
            };
            let ok = (0..w).all(|i| (0..h).all(|j| side(i, j, 1, 0) == side(i, 0, 1, 0)))
                && (0..w).all(|i| (0..h).all(|j| side(i, j, 0, 1) == side(0, j, 0, 1)));
            broken += usize::from(!ok);
        }
        broken
    };
    assert_eq!(check(&Rules::default()), 0);
    let joint = Rules {
        row_dda: false,
        ..Rules::default()
    };
    assert!(check(&joint) > 0);
}

/// Р10 S1-37: углы строки приращением (`row_corners`) = `corner` делением на всех ячейках
/// 10⁶ случайных размещений — наклон, повороты, отражения, вырожденные матрицы, DDA строки
/// и общее округление.
#[test]
fn row_corners_equal_corner_on_every_cell() {
    let mut rng = Rng(0x5137_0010);
    let joint = Rules {
        row_dda: false,
        ..Rules::default()
    };
    let mut cells = 0usize;
    for case in 0..1_000_000 {
        let mut ctm = random_ctm(&mut rng, case % 3 != 0);
        if case % 17 == 0 {
            // вырожденная: столбцы пропорциональны или нулевые
            ctm[2] = ctm[0] * 0.5;
            ctm[3] = ctm[1] * 0.5;
        }
        let (w, h) = (rng.range(1, 5) as u32, rng.range(1, 5) as u32);
        let rules = if case % 2 == 0 {
            Rules::default()
        } else {
            joint
        };
        let p = Placement::new(&ctm, w, h, Branch::Mono, Kind::Image, Context::Page, &rules);
        for j in 0..=h {
            let mut row = p.row_corners(j);
            for i in 0..=w {
                assert_eq!(row.corner(), p.corner(i, j), "случай {case}: ({i}, {j})");
                row.advance();
                cells += 1;
            }
        }
    }
    assert!(cells > 10_000_000);
}

/// ⌊(a + k·b)/c⌋ приращением = делением: знаки, большие a и b, c от 1.
#[test]
fn floor_steps_equal_floor_div() {
    use super::place::{FloorSteps, floor_div};
    let mut rng = Rng(0x5137_0011);
    for case in 0..100_000 {
        let scale = [1i64, 300, 1 << 20, 1 << 40][case % 4];
        let a = i128::from(rng.range(-scale, scale)) * i128::from(rng.range(1, 3));
        let b = i128::from(rng.range(-scale, scale));
        let c = i128::from(rng.range(1, [1i64, 7, 1000, 1 << 30][case % 4 / 2 + case % 2]));
        let mut steps = FloorSteps::new(a, b, c);
        for k in 0..20i128 {
            assert_eq!(steps.value(), floor_div(a + k * b, c), "{a} {b} {c} {k}");
            steps.advance();
        }
    }
}

// ---------------------------------------------------------------- §4.1–4.3

fn placement(cm: [f64; 6], w: u32, h: u32, page_h: f64) -> Placement {
    Placement::new(
        &page_ctm(cm, page_h, 72.0),
        w,
        h,
        Branch::Mono,
        Kind::Image,
        Context::Page,
        &Rules::default(),
    )
}

/// §4.2: ширина от протяжённости (I10, I11), левый край — по правилу центра; ландшафт
/// (I12); за краем страницы геометрия сохраняется (I13).
#[test]
fn interpolation_rectangles() {
    let rect = |cm, w, h, page_h| placement(cm, w, h, page_h).interpolates(true).unwrap().rect;
    let r = |x0, y0, x1, y1| PixelRect { x0, y0, x1, y1 };
    // I3: 2 → 3; I10: со сдвигом 0,6 — столбцы 1…3; I11: 0,3…1,7 — один столбец.
    assert_eq!(
        rect([3.0, 0.0, 0.0, 1.0, 0.0, 0.0], 2, 1, 1.0),
        r(0, 0, 3, 1)
    );
    assert_eq!(
        rect([3.0, 0.0, 0.0, 1.0, 0.6, 0.0], 2, 1, 1.0),
        r(1, 0, 4, 1)
    );
    assert_eq!(
        rect([1.4, 0.0, 0.0, 1.0, 0.3, 0.0], 2, 1, 1.0),
        r(0, 0, 1, 1)
    );
    // I1: 8×8 со сдвигом 1,3; I12 — ландшафт [0 8 −8 0 9.3 1.3]; I13 — за левым краем.
    assert_eq!(
        rect([8.0, 0.0, 0.0, 8.0, 1.3, 1.3], 2, 2, 10.0),
        r(1, 1, 9, 9)
    );
    let i12 = placement([0.0, 8.0, -8.0, 0.0, 9.3, 1.3], 2, 2, 10.0);
    assert_eq!(i12.orientation, Orientation::Landscape);
    assert_eq!(i12.interpolates(true).unwrap().rect, r(1, 1, 9, 9));
    assert_eq!(
        rect([8.0, 0.0, 0.0, 8.0, -3.3, 1.3], 2, 2, 10.0),
        r(-3, 1, 5, 9)
    );
    // Откат «от краёв» (A2) ловит I11.
    let edges = Rules {
        interp_by_extent: false,
        ..Rules::default()
    };
    let i11 = Placement::new(
        &page_ctm([1.4, 0.0, 0.0, 1.0, 0.3, 0.0], 1.0, 72.0),
        2,
        1,
        Branch::Mono,
        Kind::Image,
        Context::Page,
        &edges,
    );
    assert_eq!(i11.interpolation().unwrap().rect, r(0, 0, 2, 1));
}

/// §4.1: 1:1 по обеим осям (I2), 1×1 (I6), наклон (I4) — без интерполяции; 1:1 по одной
/// оси — с ней (I18); уменьшение — тоже (I9). Признак уменьшения на границе Wout = w.
#[test]
fn interpolation_switch_and_shrink_flag() {
    assert!(
        placement([2.0, 0.0, 0.0, 2.0, 0.0, 0.0], 2, 2, 2.0)
            .interpolates(true)
            .is_none()
    );
    assert!(
        placement([3.0, 0.0, 0.0, 3.0, 0.0, 0.0], 1, 1, 3.0)
            .interpolates(true)
            .is_none()
    );
    assert!(
        placement([4.0, 0.0, 1.0, 4.0, 0.0, 0.0], 2, 2, 4.0)
            .interpolates(true)
            .is_none()
    );
    assert!(
        placement([3.0, 0.0, 0.0, 2.0, 0.0, 0.0], 3, 1, 2.0)
            .interpolates(false)
            .is_none()
    );
    let i18 = placement([3.0, 0.0, 0.0, 2.0, 0.0, 0.0], 3, 1, 2.0)
        .interpolates(true)
        .unwrap();
    assert_eq!((i18.wout, i18.hout), (3, 2));
    assert!(!i18.shrinks(), "Wout = w — не уменьшение");
    let i9 = placement([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], 4, 1, 1.0)
        .interpolates(true)
        .unwrap();
    assert_eq!((i9.wout, i9.hout), (2, 1));
    assert!(i9.shrinks());
    // На 1/256 меньше w: 3 отсчёта на 2,998 пикселя — Wout = 3, ещё не уменьшение;
    // на 2,99 — Wout = 3 по округлению (|Rx| + 127) >> 8; на 2,5 — 2, уменьшение.
    for (scale, wout, shrinks) in [(3.0 - 1.0 / 512.0, 3, false), (2.49, 2, true)] {
        let p = placement([scale, 0.0, 0.0, 2.0, 0.0, 0.0], 3, 1, 2.0)
            .interpolates(true)
            .unwrap();
        assert_eq!((p.wout, p.shrinks()), (wout, shrinks), "{scale}");
    }
    // Паттерн: при уменьшении — интерполяция и без /Interpolate (§2.7).
    let pattern = Placement::new(
        &page_ctm([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], 1.0, 72.0),
        4,
        1,
        Branch::Mono,
        Kind::Image,
        Context::Pattern,
        &Rules::default(),
    );
    assert!(pattern.interpolates(false).is_some());
}

/// §4.3: сглаживающее увеличение маски при s₁ или s₂ > 2 — граница 2 и 2 ± 10⁻⁵, одна ось.
#[test]
fn mask_upscale_switch() {
    let ctm = |sx: f64, sy: f64| page_ctm([sx, 0.0, 0.0, sy, 0.0, 0.0], 100.0, 72.0);
    assert!(!mask_upscale_on(&ctm(4.0, 2.0), 2, 1), "s = 2 — нет");
    assert!(
        mask_upscale_on(&ctm(4.0 + 2e-5, 2.0), 2, 1),
        "2 + 10⁻⁵ — есть"
    );
    assert!(!mask_upscale_on(&ctm(4.0 - 2e-5, 2.0), 2, 1));
    assert!(
        mask_upscale_on(&ctm(1.0, 8.0), 2, 2),
        "одной оси достаточно"
    );
    // I7 (8 на 2 отсчёта — s = 4) и I8 (3 на 2 — 1,5).
    assert!(mask_upscale_on(&ctm(8.0, 8.0), 2, 2));
    assert!(!mask_upscale_on(&ctm(3.0, 1.0), 2, 1));
    // Наклон: длина вектора, а не элемент матрицы.
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let tilted = page_ctm([4.2 * cos, 4.2 * sin, -sin, cos, 0.0, 0.0], 100.0, 72.0);
    assert!(mask_upscale_on(&tilted, 2, 1));
}

// ---------------------------------------------------------------- §4.4

/// п. 3–4: сумма целых весов выхода близка к 4096·r; веса считаются по окну с
/// повтором края; постоянный вход даёт постоянный выход при увеличении.
#[test]
fn taps_sum_and_edges() {
    let rules = FilterRules::default();
    for (n, m) in [
        (2u32, 16u32),
        (5, 8),
        (16, 3),
        (9, 3),
        (300, 7),
        (3, 200),
        (1, 9),
    ] {
        for r in [1.0, 255.0 / 32760.0, 32760.0 / 255.0] {
            let taps = Taps::new(Axis { n, m }, r, 0..m, &rules, u64::MAX).unwrap();
            for i in 0..m {
                let sum: i64 = taps.of(i).iter().map(|t| i64::from(t.1)).sum();
                let exact = 4096.0 * r;
                // Перенос ошибки: остаток e после окна — в (−3/2, 1/2] (усечение к нулю
                // у отрицательных, п. 4).
                assert!(
                    (sum as f64 - exact).abs() < 1.5,
                    "{n}→{m} r {r} i {i}: {sum} против {exact}"
                );
                assert!(taps.of(i).iter().all(|t| t.0 < n));
                assert!(taps.of(i).windows(2).all(|w| w[0].0 < w[1].0));
            }
        }
    }
    // I23: ось x 16 бит — сумма 33 или 32 при точной 31,88.
    let taps = Taps::new(Axis { n: 2, m: 4 }, 255.0 / 32760.0, 0..4, &rules, u64::MAX).unwrap();
    let sums: Vec<i32> = (0..4)
        .map(|i| taps.of(i).iter().map(|t| t.1).sum())
        .collect();
    assert!(sums.iter().all(|s| *s == 32 || *s == 33), "{sums:?}");
}

/// Строка входа только по [`Filter::columns`] (`push_window`) даёт тот же выход, что
/// строка целиком (ревью диффа S1-17 части 3, п. 1); столбцы — внутри строки.
#[test]
fn window_row_equals_whole_row() {
    let mut rng = Rng(0x1717_5555);
    for _ in 0..300 {
        let spec = FilterSpec {
            x: Axis {
                n: rng.range(1, 60) as u32,
                m: rng.range(1, 60) as u32,
            },
            y: Axis {
                n: rng.range(1, 6) as u32,
                m: rng.range(1, 12) as u32,
            },
            components: rng.range(1, 4) as usize,
            depth: if rng.next().is_multiple_of(2) {
                Depth::Byte
            } else {
                Depth::Frac
            },
            target: if rng.next().is_multiple_of(3) {
                Target::Mask
            } else {
                Target::Image
            },
            reverse_row: rng.next().is_multiple_of(2),
        };
        let comps = spec.components;
        let rows: Vec<Vec<u16>> = (0..spec.y.n)
            .map(|_| {
                (0..spec.x.n as usize * comps)
                    .map(|_| rng.range(0, 255) as u16)
                    .collect()
            })
            .collect();
        let c0 = rng.range(0, i64::from(spec.x.m) - 1) as u32;
        let c1 = rng.range(i64::from(c0) + 1, i64::from(spec.x.m)) as u32;
        let new = || {
            Filter::new(
                &spec,
                c0..c1,
                0..spec.y.m,
                &FilterRules::default(),
                &crate::Limits::default(),
            )
            .unwrap()
        };
        let (mut whole, mut window) = (new(), new());
        let columns = window.columns();
        assert!(columns.end <= spec.x.n, "{spec:?} {columns:?}");
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for (j, row) in rows.iter().enumerate() {
            whole
                .push(j as u32, row, |i, out| a.push((i, out.to_vec())))
                .unwrap();
            let part = &row[columns.start as usize * comps..columns.end as usize * comps];
            window
                .push_window(j as u32, columns.start, part, |i, out| {
                    b.push((i, out.to_vec()))
                })
                .unwrap();
        }
        assert_eq!(a, b, "{spec:?} {c0}..{c1} {columns:?}");
    }
}

/// Видимая часть: выход по столбцам и строкам подмножества равен выходу целиком (п. 9);
/// строки вне нужных пропускаются.
#[test]
fn visible_part_equals_whole() {
    let mut rng = Rng(0x1717_4444);
    for _ in 0..200 {
        let spec = FilterSpec {
            x: Axis {
                n: rng.range(1, 9) as u32,
                m: rng.range(1, 20) as u32,
            },
            y: Axis {
                n: rng.range(1, 9) as u32,
                m: rng.range(1, 20) as u32,
            },
            components: rng.range(1, 4) as usize,
            depth: if rng.next().is_multiple_of(2) {
                Depth::Byte
            } else {
                Depth::Frac
            },
            target: Target::Image,
            reverse_row: rng.next().is_multiple_of(2),
        };
        let top = if spec.depth == Depth::Byte {
            255
        } else {
            32760
        };
        let rows: Vec<Vec<u16>> = (0..spec.y.n)
            .map(|_| {
                (0..spec.x.n as usize * spec.components)
                    .map(|_| rng.range(0, top) as u16)
                    .collect()
            })
            .collect();
        let run = |cols: std::ops::Range<u32>, out_rows: std::ops::Range<u32>| {
            let mut f = Filter::new(
                &spec,
                cols,
                out_rows,
                &FilterRules::default(),
                &crate::Limits::default(),
            )
            .unwrap();
            let mut got = std::collections::BTreeMap::new();
            for (j, row) in rows.iter().enumerate() {
                f.push(j as u32, row, |i, out| {
                    got.insert(i, out.to_vec());
                })
                .unwrap();
            }
            assert!(f.done());
            got
        };
        let whole = run(0..spec.x.m, 0..spec.y.m);
        let (c0, c1) = (rng.range(0, i64::from(spec.x.m) - 1) as u32, spec.x.m);
        let (r0, r1) = (rng.range(0, i64::from(spec.y.m) - 1) as u32, spec.y.m);
        let part = run(c0..c1, r0..r1);
        for (i, row) in part {
            let full = &whole[&i];
            let comps = spec.components;
            assert_eq!(
                &row[..],
                &full[c0 as usize * comps..c1 as usize * comps],
                "{spec:?}"
            );
        }
    }
}

/// Пределы: память весов и кольца — до выделения, работа — в счёте.
#[test]
fn filter_limits() {
    let spec = FilterSpec {
        x: Axis { n: 1 << 22, m: 1 },
        y: Axis { n: 1, m: 1 },
        components: 1,
        depth: Depth::Byte,
        target: Target::Image,
        reverse_row: false,
    };
    let limits = crate::Limits {
        memory: 1 << 20,
        ..crate::Limits::default()
    };
    // Окно одного выхода ≈ 2·2²² отсчётов (64 МБ весов) — предел памяти до выделения:
    // у весов оси и у фильтра целиком.
    let err = Taps::new(spec.x, 1.0, 0..1, &FilterRules::default(), 1 << 20).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "memory", .. }),
        "{err:?}"
    );
    let err = Filter::new(&spec, 0..1, 0..1, &FilterRules::default(), &limits).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "memory", .. }),
        "{err:?}"
    );
    // Кольцо строк: 1 000 столбцов × окно 2·10⁴ строк при уменьшении 10⁴ → 1.
    let spec = FilterSpec {
        x: Axis { n: 1000, m: 1000 },
        y: Axis { n: 10_000, m: 1 },
        ..spec
    };
    let err = Filter::new(&spec, 0..1000, 0..1, &FilterRules::default(), &limits).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "memory", .. }),
        "{err:?}"
    );
    // Работа: строка входа 1 000 столбцов × окно ≥ 1 — сверх предела 100.
    let spec = FilterSpec {
        x: Axis { n: 10, m: 1000 },
        y: Axis { n: 1, m: 1 },
        ..spec
    };
    let limits = crate::Limits {
        work: 100,
        ..crate::Limits::default()
    };
    let mut f = Filter::new(&spec, 0..1000, 0..1, &FilterRules::default(), &limits).unwrap();
    let err = f.push(0, &[0; 10], |_, _| {}).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "work", .. }),
        "{err:?}"
    );
}

/// Бомба A5 (ревью диффа шагов 4–5, п. 1): `ImageMask` 10⁸ × 1 под 30° в 1 pt. Наклон
/// перебирает все отсчёты строки, хотя закрашен один пиксель: без проверки до обхода
/// строка шла 8,7 с (release). Остаток работы меньше `width` — `Limit work` до обхода.
#[test]
fn skew_row_work_is_checked_before_walk() {
    let width = 100_000_000u32;
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let ctm = page_ctm([cos, sin, -sin, cos, 0.5, 0.5], 2.0, 72.0);
    let p = Placement::new(
        &ctm,
        width,
        1,
        Branch::Mono,
        Kind::Stencil,
        Context::Page,
        &Rules::default(),
    );
    assert_eq!(p.orientation, Orientation::Skew);
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: 2,
        y1: 2,
    };
    let left = u64::from(width) - 1;
    let started = std::time::Instant::now();
    let err = p.row_spans(0, &page, left, |_, _, _, _| {}).unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(
        err,
        crate::Error::Limit {
            what: "work",
            need: u64::from(width),
            limit: left
        }
    );
    assert!(elapsed.as_secs_f64() < 0.1, "{elapsed:?}");
    // Небольшая строка под тем же правилом: работа — отсчёты плюс строки, в остатке.
    let small = Placement::new(
        &page_ctm([4.0 * cos, 4.0 * sin, -sin, cos, 0.5, 0.5], 4.0, 72.0),
        4,
        1,
        Branch::Mono,
        Kind::Stencil,
        Context::Page,
        &Rules::default(),
    );
    let all = PixelRect {
        x0: 0,
        y0: 0,
        x1: 8,
        y1: 8,
    };
    let work = small.row_spans(0, &all, u64::MAX, |_, _, _, _| {}).unwrap();
    assert!(work >= 4);
    assert!(small.row_spans(0, &all, work, |_, _, _, _| {}).is_ok());
    assert!(matches!(
        small.row_spans(0, &all, work - 1, |_, _, _, _| {}),
        Err(crate::Error::Limit { what: "work", .. })
    ));
}

/// Р7, флаги R9 и R10 (ревью диффа шагов 4–5, п. 3): подгонка к сетке по месту
/// ([`Context::grid_fit`], §2.7 «Где ещё есть подгонка») на тонкой полосе B13 — 1 × 4
/// отсчёта шириной 0,2 пикселя у x = 1,85: подогнанная закрывает столбцы 1–2 (B13 —
/// `ImageMask` на странице), без подгонки — один. Изображение в паттерне подгоняется,
/// `ImageMask` в паттерне — нет, `/Mask` в мягкой маске — да.
#[test]
fn grid_fit_by_context() {
    let columns = |kind: Kind, context: Context, rules: &Rules| {
        let p = Placement::new(
            &page_ctm([0.2, 0.0, 0.0, 4.0, 1.85, 0.0], 4.0, 72.0),
            1,
            4,
            Branch::Mono,
            kind,
            context,
            rules,
        );
        let page = PixelRect {
            x0: 0,
            y0: 0,
            x1: 4,
            y1: 4,
        };
        let mut xs = Vec::new();
        p.row_spans(0, &page, u64::MAX, |_, x0, x1, _| xs.extend(x0..x1))
            .unwrap();
        xs
    };
    let mask = Kind::Mask {
        width: 1,
        height: 4,
    };
    let gs = Rules::default();
    let fitted = columns(Kind::Stencil, Context::Page, &gs);
    assert_eq!(fitted, [1, 2], "B13");
    // Без подгонки: изображение на странице, `ImageMask` в глифе, `/Mask` на странице.
    let image = columns(Kind::Image, Context::Page, &gs);
    assert_ne!(image, fitted);
    assert_ne!(columns(Kind::Stencil, Context::Glyph, &gs), fitted);
    assert_ne!(columns(mask, Context::Page, &gs), fitted);
    // Флаги.
    assert_eq!(
        columns(Kind::Image, Context::Pattern, &gs),
        fitted,
        "изображение в паттерне"
    );
    assert_eq!(
        columns(Kind::Stencil, Context::Pattern, &gs),
        columns(Kind::Stencil, Context::Glyph, &gs),
        "ImageMask в паттерне"
    );
    assert_eq!(
        columns(mask, Context::SoftMask, &gs),
        fitted,
        "/Mask в мягкой маске"
    );
    assert_eq!(columns(Kind::Image, Context::SoftMask, &gs), fitted);
}

/// Изображение в паттерне (S1-49, посадка 3; замер `docs/tasks/S1-49/method/s149_img.py`,
/// gs 10.08.0 `tiffsep`): ортогональное изображение подгоняется по всем сторонам — отсчёты
/// те же, что у изображения в мягкой маске; `ImageMask` в паттерне — как в глифе. Опора
/// замера: 72 dpi, чёрное 2 × 2 под `cm` [15 0 0 15 2,3 2,3] — в ячейке столбцы 2–17
/// (края 2,3…17,3, «любая часть»), на странице 2–16 (центр пикселя).
#[test]
fn pattern_image_fits_all_sides() {
    let mut rng = Rng(0x5149_0003);
    let page = PixelRect {
        x0: -8,
        y0: -8,
        x1: 24,
        y1: 24,
    };
    let rules = Rules::default();
    for _ in 0..1500 {
        let ctm = random_ctm(&mut rng, false);
        let (w, h) = (rng.range(1, 7) as u32, rng.range(1, 7) as u32);
        let branch = [Branch::Mono, Branch::Color, Branch::Frac][(rng.next() % 3) as usize];
        let at = |kind: Kind, context: Context| {
            spans_of(
                &Placement::new(&ctm, w, h, branch, kind, context, &rules),
                &page,
            )
        };
        assert_eq!(
            at(Kind::Image, Context::Pattern),
            at(Kind::Image, Context::SoftMask),
            "{ctm:?} {w}×{h}"
        );
        assert_eq!(
            at(Kind::Stencil, Context::Pattern),
            at(Kind::Stencil, Context::Glyph),
            "{ctm:?} {w}×{h}"
        );
    }
    let columns = |context: Context| {
        let p = Placement::new(
            &page_ctm([15.0, 0.0, 0.0, 15.0, 2.3, 2.3], 100.0, 72.0),
            2,
            2,
            Branch::Mono,
            Kind::Image,
            context,
            &rules,
        );
        let wide = PixelRect {
            x0: 0,
            y0: 0,
            x1: 100,
            y1: 100,
        };
        let xs: Vec<i32> = spans_of(&p, &wide).iter().map(|s| s.0).collect();
        (xs.iter().copied().min(), xs.iter().copied().max())
    };
    assert_eq!(columns(Context::Pattern), (Some(2), Some(17)), "ячейка");
    assert_eq!(columns(Context::Page), (Some(2), Some(16)), "страница");
}

/// Работа фильтра (ревью диффа шагов 4–5, п. 4): умножения весов на отсчёты. Счёт
/// фильтра равен счёту по весам осей: каждая нужная строка входа — Σ по видимым
/// столбцам числа весов оси x × компоненты (проход x), каждая строка выхода — число
/// весов оси y × столбцы × компоненты (проход y). Строки без выхода прибавляют только
/// проход x.
#[test]
fn filter_work_counts_multiplications() {
    let rules = FilterRules::default();
    let spec = FilterSpec {
        x: Axis { n: 7, m: 19 },
        y: Axis { n: 9, m: 4 },
        components: 3,
        depth: Depth::Byte,
        target: Target::Image,
        reverse_row: false,
    };
    let (cols, rows) = (2..15, 1..4);
    let mut filter = Filter::new(
        &spec,
        cols.clone(),
        rows.clone(),
        &rules,
        &crate::Limits::default(),
    )
    .unwrap();
    let x = Taps::new(spec.x, 1.0, cols.clone(), &rules, u64::MAX).unwrap();
    let y = Taps::new(
        spec.y,
        f64::from(FRAC_ONE) / 255.0,
        rows.clone(),
        &rules,
        u64::MAX,
    )
    .unwrap();
    let comps = spec.components as u64;
    let x_pass: u64 = cols.clone().map(|c| x.of(c).len() as u64).sum::<u64>() * comps;
    let y_pass = |i: u32| y.of(i).len() as u64 * cols.len() as u64 * comps;
    assert!(
        x_pass > cols.len() as u64 * comps,
        "у столбца больше одного веса"
    );
    let row = vec![100u16; 7 * 3];
    let mut emitted = Vec::new();
    let mut want = 0;
    for j in 0..spec.y.n {
        let before = filter.work();
        let mut now = Vec::new();
        filter.push(j, &row, |i, _| now.push(i)).unwrap();
        let mut step = 0;
        if filter.needs().contains(&j) {
            step += x_pass;
        }
        step += now.iter().map(|&i| y_pass(i)).sum::<u64>();
        assert_eq!(filter.work() - before, step, "строка {j}");
        want += step;
        emitted.extend(now);
    }
    assert!(filter.done());
    assert_eq!(emitted, rows.collect::<Vec<_>>());
    assert_eq!(filter.work(), want);
}

/// §2.2 п. 1 (ревью диффа шагов 4–5, п. 4): линейная часть CTM поэлементно равна
/// ImageMatrix [w 0 0 −h 0 h] — «отсчёт = пиксель», M = [1 0 0 1 tx (ty − h)] ровно.
/// Общая формула п. 2 даёт в double (1/w)·w, а это не 1 у части w — отсюда и случай.
#[test]
fn sample_equals_pixel_matrix_is_exact() {
    let inexact: Vec<u32> = (1..=300u32)
        .filter(|&w| (1.0 / f64::from(w)) * f64::from(w) != 1.0)
        .collect();
    assert!(!inexact.is_empty());
    for w in 1..=300u32 {
        for h in [1u32, 3, 49, 98, 300] {
            let page = 400.0;
            let (e, f) = (0.375, 7.25);
            let ctm = page_ctm([f64::from(w), 0.0, 0.0, f64::from(h), e, f], page, 72.0);
            assert_eq!(ctm[..4], [w as f32, 0.0, 0.0, -(h as f32)]);
            let p = Placement::new(
                &ctm,
                w,
                h,
                Branch::Mono,
                Kind::Image,
                Context::Page,
                &Rules::default(),
            );
            let want = [
                1.0,
                0.0,
                0.0,
                1.0,
                f64::from(ctm[4]),
                f64::from(ctm[5]) - f64::from(h as f32),
            ];
            assert_eq!(p.m, want, "w {w}, h {h}");
        }
    }
}

/// Подгонка всех сторон в мягкой маске (S1-20, шаг 5; замер
/// `docs/tasks/S1-20/method/m_img.py`): изображение N × 1 под `/SMask` из 255 в
/// компоновщике — строка пластины gs `tiffsep` (номер отсчёта на пиксель, `.` — пусто).
/// Страница 100 × 8 pt, `cm` [sx 0 0 4 tx 2]; `comps` 4 — CMYK (ветка Color), 1 — серое
/// (Mono). Строки — те, где без маски gs рисует иначе (23 из 30). На странице изображение
/// по всем сторонам не подгоняется; `ImageMask` в мягкой маске — тоже нет.
#[test]
fn soft_mask_fits_all_sides() {
    let rows: [(u8, u32, u32, f64, f64, &str); 23] = [
        (4, 72, 5, 13.0, 0.3, "00011122333444"),
        (4, 72, 7, 9.7, 2.6, "..00122344566"),
        (4, 72, 3, 20.0, 0.5, "000000011111112222222"),
        (4, 72, 6, 11.0, 1.25, ".001122334455"),
        (4, 150, 4, 8.0, 1.0, "..00001111122223333"),
        (4, 150, 5, 13.0, 0.3, "0000001111122222233333444444"),
        (4, 150, 6, 11.0, 1.25, "..000011112222333344445555"),
        (
            4,
            300,
            4,
            8.0,
            1.0,
            "....0000000001111111122222222233333333",
        ),
        (
            4,
            300,
            5,
            13.0,
            0.3,
            ".0000000000011111111111222222222223333333333344444444444",
        ),
        (
            4,
            300,
            7,
            9.7,
            2.6,
            "..........000000111111222222333333444444555555666666",
        ),
        (
            4,
            300,
            3,
            20.0,
            0.5,
            "..000000000000000000000000000011111111111111111111111111112222222222222222222222222222",
        ),
        (
            4,
            300,
            6,
            11.0,
            1.25,
            ".....00000000111111112222222233333334444444455555555",
        ),
        (1, 72, 5, 13.0, 0.3, "00011122333444"),
        (1, 72, 7, 9.7, 2.6, "..00122344566"),
        (1, 72, 3, 20.0, 0.5, "000000011111112222222"),
        (1, 72, 6, 11.0, 1.25, ".001122334455"),
        (1, 150, 5, 13.0, 0.3, "0000001111122222233333444444"),
        (1, 150, 6, 11.0, 1.25, "..000011112222333344445555"),
        (
            1,
            300,
            4,
            8.0,
            1.0,
            "....0000000011111111122222222333333333",
        ),
        (
            1,
            300,
            5,
            13.0,
            0.3,
            ".0000000000011111111111222222222223333333333344444444444",
        ),
        (
            1,
            300,
            7,
            9.7,
            2.6,
            "..........000000111111222222333333444444555555666666",
        ),
        (
            1,
            300,
            3,
            20.0,
            0.5,
            "..000000000000000000000000000011111111111111111111111111112222222222222222222222222222",
        ),
        (
            1,
            300,
            6,
            11.0,
            1.25,
            ".....00000000111111112222222333333334444444455555555",
        ),
    ];
    let row = |comps: u8, dpi: u32, n: u32, sx: f64, tx: f64, kind: Kind, context: Context| {
        let ctm = page_ctm([sx, 0.0, 0.0, 4.0, tx, 2.0], 8.0, f64::from(dpi));
        let branch = if comps == 4 {
            Branch::Color
        } else {
            Branch::Mono
        };
        let p = Placement::new(&ctm, n, 1, branch, kind, context, &Rules::default());
        let width = (100 * dpi).div_ceil(72) as i32;
        let height = (8.0 * f64::from(dpi) / 72.0 + 0.5).floor() as i32;
        let page = PixelRect {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
        };
        let middle = height / 2;
        let mut line = vec![b'.'; width as usize];
        p.row_spans(0, &page, u64::MAX, |y, x0, x1, i| {
            if y == middle {
                for x in x0..x1 {
                    line[x as usize] = b'0' + i as u8;
                }
            }
        })
        .unwrap();
        let text = String::from_utf8(line).unwrap();
        text.trim_end_matches('.').to_string()
    };
    for (comps, dpi, n, sx, tx, gs) in rows {
        let fitted = row(comps, dpi, n, sx, tx, Kind::Image, Context::SoftMask);
        assert_eq!(fitted, gs, "{comps} {dpi} {n} {sx} {tx}");
        let page = row(comps, dpi, n, sx, tx, Kind::Image, Context::Page);
        assert_ne!(page, gs, "на странице: {comps} {dpi} {n} {sx} {tx}");
    }
    // `ImageMask` в мягкой маске — как на странице.
    let (comps, dpi, n, sx, tx, _) = rows[0];
    assert_eq!(
        row(comps, dpi, n, sx, tx, Kind::Stencil, Context::SoftMask),
        row(comps, dpi, n, sx, tx, Kind::Stencil, Context::Page)
    );
}
