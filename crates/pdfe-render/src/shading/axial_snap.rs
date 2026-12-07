//! S1-70, снимок (`docs/tasks/S1-70/design.md` §3): подрезка углов осевого патча рамкой
//! (`research/26` §7.4, §7.6 п. 2) чёрным ящиком — в fixed и в `f64` устройства, оба
//! варианта (как у gs и по стандарту). Входы пишет генератор с закреплённым зерном в
//! `$SNAP_IN`, переходники `run_fixed`, `run_f64` дают выход строкой в `$SNAP_OUT`.
//! Тесты `#[ignore]`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use super::super::num::{P, to_fixed};
use super::D;

/// Splitmix64: закреплённое зерно — те же входы.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// Равномерно в [a, b).
    fn f(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * ((self.next() >> 11) as f64 / (1u64 << 53) as f64)
    }
}

fn dir(var: &str) -> PathBuf {
    PathBuf::from(std::env::var(var).unwrap_or_else(|_| panic!("нет {var}")))
}

/// Вход подрезки: углы (x, y), параметры цвета, рамка `[x0, y0, x1, y1]`. Для fixed —
/// `i64`, для `f64` — биты `f64`; запись — 112 байт LE.
struct Case {
    c: [[u64; 2]; 4],
    k: [f32; 4],
    r: [u64; 4],
}

fn encode(out: &mut Vec<u8>, case: &Case) {
    for v in case.c.iter().flatten().chain(&case.r) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in case.k {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn decode(bytes: &[u8]) -> Vec<Case> {
    bytes
        .as_chunks::<112>()
        .0
        .iter()
        .map(|b| {
            let u = |i: usize| u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap());
            let f = |i: usize| f32::from_le_bytes(b[96 + 4 * i..100 + 4 * i].try_into().unwrap());
            Case {
                c: [[u(0), u(1)], [u(2), u(3)], [u(4), u(5)], [u(6), u(7)]],
                r: [u(8), u(9), u(10), u(11)],
                k: [f(0), f(1), f(2), f(3)],
            }
        })
        .collect()
}

/// Переходник fixed: «нечего рисовать» или новые углы и параметры.
fn run_fixed(case: &Case, standard: bool) -> String {
    let mut c = case.c.map(|[x, y]| P::new(x as i64, y as i64));
    let mut k = case.k;
    let r = case.r.map(|v| v as i64);
    if !super::trim(&mut c, &mut k, r, standard) {
        return "false".into();
    }
    format!("true {:?} {:?}", c.map(|p| (p.x, p.y)), k.map(f32::to_bits))
}

/// Переходник `f64` устройства.
fn run_f64(case: &Case, standard: bool) -> String {
    let mut c = case.c.map(|[x, y]| D {
        x: f64::from_bits(x),
        y: f64::from_bits(y),
    });
    let mut k = case.k;
    let r = case.r.map(f64::from_bits);
    if !super::trim(&mut c, &mut k, r, standard) {
        return "false".into();
    }
    format!(
        "true {:?} {:?}",
        c.map(|p| (p.x.to_bits(), p.y.to_bits())),
        k.map(f32::to_bits)
    )
}

/// Ось, рамка кадра (u поперёк, v вдоль) и углы §7.1 п. 4 в пользовательских
/// координатах; параметры цвета `ta, tb, tb, ta` в `Domain`.
fn frame(g: &mut Rng) -> ([(f64, f64); 4], [f32; 4]) {
    let a = |g: &mut Rng| g.f(-100.0, 900.0) as f32;
    let (x0, y0) = (a(g), a(g));
    let (x1, y1) = match g.below(4) {
        0 => (x0, a(g)),
        1 => (a(g), y0),
        _ => (a(g), a(g)),
    };
    let (dx, dy) = (f64::from(x1 - x0), f64::from(y1 - y0));
    let (x0, y0) = (f64::from(x0), f64::from(y0));
    let pair = |g: &mut Rng, lo: f64, hi: f64| {
        let (p, q) = (g.f(lo, hi) as f32 as f64, g.f(lo, hi) as f32 as f64);
        (p.min(q), p.max(q))
    };
    let (u0, u1) = pair(g, -3.0, 3.0);
    let (v0, v1) = pair(g, -0.5, 1.5);
    let (ax, ay) = (dx.mul_add(v0, x0), dy.mul_add(v0, y0));
    let (bx, by) = (dx.mul_add(v1, x0), dy.mul_add(v1, y0));
    let c = [
        (ax + dy * u0, ay - dx * u0),
        (bx + dy * u0, by - dx * u0),
        (bx + dy * u1, by - dx * u1),
        (ax + dy * u1, ay - dx * u1),
    ];
    let (d0, d1) = if g.below(3) == 0 {
        pair(g, -5.0, 5.0)
    } else {
        (0.0, 1.0)
    };
    let ta = g.f(d0, d1) as f32;
    let tb = if g.below(8) == 0 {
        ta
    } else {
        g.f(d0, d1) as f32
    };
    (c, [ta, tb, tb, ta])
}

/// Матрица страницы: поворот (часто кратный 90°), масштаб, переворот y, разрешение.
fn page_matrix(g: &mut Rng, scale: f64) -> [f64; 6] {
    let t = if g.below(3) == 0 {
        g.below(4) as f64 * std::f64::consts::FRAC_PI_2
    } else {
        g.f(0.0, std::f64::consts::TAU)
    };
    let k = [72.0, 150.0, 300.0, 600.0][g.below(4) as usize] / 72.0;
    let (cs, sn) = (k * scale * t.cos(), k * scale * t.sin());
    let (tx, ty, h) = (g.f(-300.0, 300.0), g.f(-300.0, 300.0), g.f(200.0, 800.0));
    [cs, -sn, -sn, -cs, k * tx, k * h - k * ty]
}

/// Рамка у углов: край страницы, край у координаты угла ±4 или вложенная.
fn near(g: &mut Rng, xs: [f64; 4], ys: [f64; 4], page: [f64; 4], eps: f64) -> [f64; 4] {
    let lo = |v: [f64; 4]| v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = |v: [f64; 4]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    match g.below(3) {
        0 => page,
        1 => {
            let pick =
                |g: &mut Rng, v: [f64; 4]| v[g.below(4) as usize] + eps * (g.below(9) as f64 - 4.0);
            let (a, b, c, d) = (pick(g, xs), pick(g, xs), pick(g, ys), pick(g, ys));
            [a.min(b), c.min(d), a.max(b), c.max(d)]
        }
        _ => {
            let (x0, x1, y0, y1) = (lo(xs), hi(xs), lo(ys), hi(ys));
            let (w, h) = (x1 - x0, y1 - y0);
            let (p, q) = (g.f(-0.2, 1.2), g.f(-0.2, 1.2));
            let (s, t) = (g.f(-0.2, 1.2), g.f(-0.2, 1.2));
            [
                x0 + w * p.min(q),
                y0 + h * s.min(t),
                x0 + w * p.max(q),
                y0 + h * s.max(t),
            ]
        }
    }
}

fn fixed_case(g: &mut Rng) -> Case {
    loop {
        let (user, k) = frame(g);
        let scale = 10f64.powf(g.f(-1.0, 1.7));
        let m = page_matrix(g, scale).map(|v| v as f32);
        let c: Option<Vec<P>> = user.iter().map(|&(x, y)| to_fixed(&m, x, y)).collect();
        let Some(c) = c else { continue };
        let xs = [c[0].x, c[1].x, c[2].x, c[3].x].map(|v| v as f64);
        let ys = [c[0].y, c[1].y, c[2].y, c[3].y].map(|v| v as f64);
        let w = (g.f(100.0, 10000.0) * 256.0).floor();
        let r = near(g, xs, ys, [0.0, 0.0, w, w], 1.0).map(|v| v.floor() as i64 as u64);
        return Case {
            c: [0, 1, 2, 3].map(|i| [c[i].x as u64, c[i].y as u64]),
            k,
            r,
        };
    }
}

/// Часть дальнего пути (§7.6): патч при огромной CTM в `f64` пикселях, клетка деления
/// уровня 0…31; рамка — в пикселях или растянутая (·256).
fn f64_case(g: &mut Rng) -> Case {
    let (user, k) = frame(g);
    let scale = 10f64.powf(g.f(-1.0, 14.0));
    let m = page_matrix(g, scale);
    let dev = user.map(|(x, y)| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]));
    let n = g.below(32) as i32;
    let cells = 2f64.powi(n);
    let (i, j) = (g.f(0.0, cells).floor(), g.f(0.0, cells).floor());
    let at = |a: f64, b: f64| {
        let (p, q) = (dev[0], dev[1]);
        let (s, t) = (dev[3], dev[2]);
        let (lx, ly) = (p.0 + (s.0 - p.0) * b, p.1 + (s.1 - p.1) * b);
        let (rx, ry) = (q.0 + (t.0 - q.0) * b, q.1 + (t.1 - q.1) * b);
        (lx + (rx - lx) * a, ly + (ry - ly) * a)
    };
    let (a0, a1, b0, b1) = (i / cells, (i + 1.0) / cells, j / cells, (j + 1.0) / cells);
    let c = [at(a0, b0), at(a1, b0), at(a1, b1), at(a0, b1)];
    let w = g.f(100.0, 10000.0);
    let page = if g.below(2) == 0 {
        [0.0, 0.0, w, w]
    } else {
        [0.0, 0.0, w * 256.0, w * 256.0]
    };
    let eps = [0.0, 0.0001, 0.0003, 1.0][g.below(4) as usize];
    let r = near(g, c.map(|p| p.0), c.map(|p| p.1), page, eps);
    Case {
        c: c.map(|(x, y)| [x.to_bits(), y.to_bits()]),
        k,
        r: r.map(f64::to_bits),
    }
}

/// Вне достижимой области, четвёрки: произвольные углы и рамка (fixed — в пределах ±2³¹,
/// `f64` — конечные), параметры конечные, но не парные.
fn wild_quad(g: &mut Rng, float: bool) -> Case {
    let mut case = if float { f64_case(g) } else { fixed_case(g) };
    for v in case.c.iter_mut().flatten().chain(case.r.iter_mut()) {
        if g.below(3) == 0 {
            *v = if float {
                [g.f(-1e300, 1e300), g.f(-1e12, 1e12), g.f(-1e3, 1e3)][g.below(3) as usize]
                    .to_bits()
            } else {
                ((g.next() % (1 << 32)) as i64 - (1 << 31)) as u64
            };
        }
    }
    for v in &mut case.k {
        if g.below(3) == 0 {
            *v = g.f(-1e30, 1e30) as f32;
        }
    }
    case
}

/// Вне достижимой области, параметры: углы достижимые, параметры не конечные.
fn wild_k(g: &mut Rng, float: bool) -> Case {
    let mut case = if float { f64_case(g) } else { fixed_case(g) };
    let i = g.below(4) as usize;
    case.k[i] = [f32::NAN, f32::INFINITY, -f32::INFINITY][g.below(3) as usize];
    case
}

type Make = fn(&mut Rng) -> Case;
type Run = fn(&Case, bool) -> String;

/// Файлы входов: имя, число, генератор, переходник.
const FILES: [(&str, usize, Make, Run); 6] = [
    ("trim_fixed", 1_000_000, fixed_case, run_fixed),
    ("trim_f64", 100_000, f64_case, run_f64),
    (
        "trim_fixed_quad",
        50_000,
        |g| wild_quad(g, false),
        run_fixed,
    ),
    ("trim_fixed_k", 50_000, |g| wild_k(g, false), run_fixed),
    ("trim_f64_quad", 50_000, |g| wild_quad(g, true), run_f64),
    ("trim_f64_k", 50_000, |g| wild_k(g, true), run_f64),
];

/// Генератор: `trim_fixed.bin`, `trim_f64.bin` — достижимая область; `*_quad.bin`,
/// `*_k.bin` — вне её.
#[test]
#[ignore]
fn snap_trim_inputs() {
    let out = dir("SNAP_IN");
    fs::create_dir_all(&out).unwrap();
    let mut g = Rng(0x5170_0045);
    for (name, n, make, _) in FILES {
        let mut bytes = Vec::new();
        for _ in 0..n {
            encode(&mut bytes, &make(&mut g));
        }
        fs::write(out.join(format!("{name}.bin")), bytes).unwrap();
    }
}

/// Выход: строка на вход — итог как у gs, затем по стандарту (`panic` — паника). Случай
/// дольше 10 с — строка `hang <номер>`, остаток файла не идёт (поток зависшего случая
/// брошен до конца процесса).
#[test]
#[ignore]
fn snap_trim() {
    let (input, output) = (dir("SNAP_IN"), dir("SNAP_OUT"));
    fs::create_dir_all(&output).unwrap();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    for (name, _, _, run) in FILES {
        let Ok(bytes) = fs::read(input.join(format!("{name}.bin"))) else {
            continue;
        };
        let mut out =
            std::io::BufWriter::new(fs::File::create(output.join(format!("{name}.txt"))).unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for case in decode(&bytes) {
                let one = |standard| {
                    std::panic::catch_unwind(|| run(&case, standard))
                        .unwrap_or_else(|_| "panic".into())
                };
                if tx.send(format!("{} | {}", one(false), one(true))).is_err() {
                    break;
                }
            }
        });
        let mut n = 0usize;
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(line) => writeln!(out, "{line}").unwrap(),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    writeln!(out, "hang {n}").unwrap();
                    break;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
            n += 1;
        }
    }
    std::panic::set_hook(hook);
}
