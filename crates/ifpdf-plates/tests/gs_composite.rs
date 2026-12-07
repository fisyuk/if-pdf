//! A3 (бриф S1-16): композит из пластин gs без своего рендера. Пластины, числа
//! `%%SeparationColor` и композит `p1.tif` берутся из эталона `tiffsep` через `gsref`;
//! `composite_row8` по пластинам с этими числами равен `p1.tif` побайтно. Откаты правила
//! (FACTS, S1-16; `measurements.md` З3, З4, М4) — каждый роняет свой случай.
//!
//! Вне macOS и при `PDFE_GSREF_SKIP=1` тест пропускается со строкой в stderr.

mod pdf;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gsref::inputs::{Resolved, Row, Store};
use gsref::{Cache, Device, Options, Recipe, Rendered, Samples, reference_full};
use ifpdf_plates::{Equivalent, FULL, Ink, TiffCompression, composite_row8, tiff_composite};
use pdf::{Grid, Pdf, num};

const GS: &str = "/opt/homebrew/bin/gs";

/// Идёт ли тест с gs (как S1-13): вне macOS — пропуск; на macOS — только
/// `PDFE_GSREF_SKIP=1`.
fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: пропуск — эталон gs считается только на macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: пропуск — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("pdfe-plates-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(&dir).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Эталон `tiffsep` 72 dpi страницы 1 с композитом.
struct Stand {
    temp: Temp,
    cache: Cache,
    store: Store,
}

impl Stand {
    fn new(name: &str) -> Self {
        let temp = Temp::new(name);
        let cache = Cache::open(&temp.0.join("cache"), Path::new(GS), Options::default()).unwrap();
        let store = Store::open(&temp.0.join("inputs")).unwrap();
        Self { temp, cache, store }
    }

    fn reference(&self, name: &str, pdf: &[u8]) -> Rendered {
        let source = self.temp.0.join(format!("{name}.pdf"));
        fs::write(&source, pdf).unwrap();
        let row = Row {
            line: 1,
            path: source,
            label: Some(name.to_string()),
            pages: vec![1],
            tags: Vec::new(),
            sha256: None,
        };
        let Resolved::Ready(input) = self.store.resolve(&row).unwrap() else {
            panic!("вход {name} не найден");
        };
        let (rendered, _) =
            reference_full(&self.cache, &input, 1, &Recipe::new(Device::Tiffsep, 72))
                .unwrap_or_else(|e| panic!("{name}: нет эталона: {e:?}"));
        rendered
    }
}

const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// Пластины эталона с эквивалентами: процессные — свой канал на 100 %, плашки — числа
/// `%%SeparationColor` по порядку.
fn plates(rendered: &Rendered) -> Vec<(&[u8], Equivalent)> {
    let composite = rendered.composite.as_ref().expect("композит tiffsep");
    let spots = rendered.plates.len() - 4;
    assert_eq!(
        composite.colors.len(),
        spots,
        "чисел столько, сколько плашек"
    );
    rendered
        .plates
        .iter()
        .enumerate()
        .map(|(k, plate)| {
            let Samples::U8(ink) = &plate.ink else {
                panic!("пластина tiffsep не 8 бит")
            };
            let equivalent = match PROCESS.iter().position(|p| *p == plate.name) {
                Some(c) if k < 4 => Equivalent::PROCESS[c],
                _ => Equivalent(composite.colors[k - 4]),
            };
            (ink.as_slice(), equivalent)
        })
        .collect()
}

/// Правило композита и его откаты.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// `composite_row8`: K_c = min(255, ⌊Σ v·e / 32760⌋).
    Rule,
    /// Откат: отбрасывание по слагаемым, Σ ⌊v·e / 32760⌋.
    Factor,
    /// Откат: округление суммы, ⌊(2Σ + 32760) / 65520⌋.
    Round,
    /// Откат: эквивалент в байтах, Σ v·⌊(e·255 + 16380) / 32760⌋ / 255.
    Bytes,
}

fn model(rows: &[(&[u8], Equivalent)], w: usize, h: usize, mode: Mode) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    for (y, line) in out.chunks_exact_mut(w * 4).enumerate() {
        let row: Vec<(&[u8], Equivalent)> = rows
            .iter()
            .map(|(ink, e)| (&ink[y * w..(y + 1) * w], *e))
            .collect();
        if mode == Mode::Rule {
            composite_row8(&row, line);
            continue;
        }
        let full = u64::from(FULL);
        for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            for (c, dst) in pixel.iter_mut().enumerate() {
                let value = |(ink, Equivalent(e)): &(&[u8], Equivalent)| {
                    (u64::from(ink[x]), u64::from(e[c]))
                };
                let k = match mode {
                    Mode::Rule => unreachable!(),
                    Mode::Factor => row.iter().map(value).map(|(v, e)| v * e / full).sum(),
                    Mode::Round => {
                        let sum: u64 = row.iter().map(value).map(|(v, e)| v * e).sum();
                        (2 * sum + full) / (2 * full)
                    }
                    Mode::Bytes => {
                        let sum: u64 = row
                            .iter()
                            .map(value)
                            .map(|(v, e)| v * ((e * 255 + full / 2) / full))
                            .sum();
                        sum / 255
                    }
                };
                *dst = k.min(255) as u8;
            }
        }
    }
    out
}

/// Пикселей, где композиты расходятся.
fn diff(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(p, q)| p != q)
        .count()
}

/// Расхождения правила и откатов с `p1.tif`.
fn check(name: &str, rendered: &Rendered) -> [usize; 4] {
    let composite = rendered.composite.as_ref().unwrap();
    let (w, h) = (rendered.width as usize, rendered.height as usize);
    let rows = plates(rendered);
    let counts = [Mode::Rule, Mode::Factor, Mode::Round, Mode::Bytes]
        .map(|mode| diff(&model(&rows, w, h, mode), &composite.cmyk));
    eprintln!(
        "{name}: {w} × {h}, пластин {}, расхождений с p1.tif: правило {}, пофакторно {}, \
         округление {}, в байтах {}",
        rows.len(),
        counts[0],
        counts[1],
        counts[2],
        counts[3]
    );
    assert_eq!(counts[0], 0, "{name}: composite_row8 ≠ p1.tif");
    counts
}

/// Плашки З3 с запасным DeviceCMYK.
const SPOTS: [(&str, [f64; 4]); 3] = [
    ("Sa", [0.7, 0.1, 0.0, 0.05]),
    ("Sb", [0.05, 0.6, 0.3, 0.1]),
    ("Sc", [0.2, 0.25, 0.8, 0.4]),
];

fn spot_resources(pdf: &mut Pdf, extra: &str) -> String {
    let spaces: Vec<String> = SPOTS
        .iter()
        .map(|(name, c1)| {
            let f = pdf.fn2(c1);
            format!("/{name} {} 0 R", pdf.sep(name, "/DeviceCMYK", f))
        })
        .collect();
    format!("<< /ColorSpace << {} >> {extra} >>", spaces.join(" "))
}

/// Рампы трёх плашек: 3 × 256 тонов, одна плашка в пикселе.
fn ramps() -> Vec<u8> {
    let mut pdf = Pdf::default();
    let grid = Grid::new(768);
    let resources = spot_resources(&mut pdf, "");
    let mut content = String::new();
    for (s, (name, _)) in SPOTS.iter().enumerate() {
        content.push_str(&format!("/{name} cs\n"));
        for t in 0..256 {
            let tone = num(f64::from(t) / 255.0);
            content.push_str(&format!(
                "{tone} scn {} f\n",
                grid.rect(s * 256 + t as usize)
            ));
        }
    }
    pdf.page(&content, &resources, grid.width(), grid.height())
}

/// Псевдослучайные числа теста (LCG, зерно задано).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
}

/// 512 наложений трёх плашек с `/OP true /op true` поверх случайного CMYK.
fn overlays(seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut pdf = Pdf::default();
    let grid = Grid::new(512);
    let op = pdf.obj("<< /Type /ExtGState /OP true /op true /OPM 0 >>");
    let resources = spot_resources(&mut pdf, &format!("/ExtGState << /OP1 {op} 0 R >>"));
    let mut content = String::new();
    for i in 0..512 {
        let base: Vec<String> = (0..4)
            .map(|_| num(f64::from(rng.below(256)) / 255.0))
            .collect();
        content.push_str(&format!(
            "q {} k {} f /OP1 gs\n",
            base.join(" "),
            grid.rect(i)
        ));
        for (name, _) in SPOTS {
            if rng.below(10) < 8 {
                let tone = num(f64::from(rng.below(256)) / 255.0);
                content.push_str(&format!("/{name} cs {tone} scn {} f\n", grid.rect(i)));
            }
        }
        content.push_str("Q\n");
    }
    pdf.page(&content, &resources, grid.width(), grid.height())
}

/// `All` 0,5 до регистрации `SpotLate`; `SpotEarly` зарегистрирована без рисования,
/// `SpotNever` — только в ресурсах (М4, З4). Запасное `SpotNever` — C1 [0 0 0.5 0].
fn all_with_unregistered() -> Vec<u8> {
    let mut pdf = Pdf::default();
    let grid = Grid::new(2);
    let space = |pdf: &mut Pdf, name: &str, c1: [f64; 4]| {
        let f = pdf.fn2(&c1);
        pdf.sep(name, "/DeviceCMYK", f)
    };
    let early = space(&mut pdf, "SpotEarly", [0.5, 0.0, 0.0, 0.0]);
    let late = space(&mut pdf, "SpotLate", [0.0, 0.5, 0.0, 0.0]);
    let never = space(&mut pdf, "SpotNever", [0.0, 0.0, 0.5, 0.0]);
    let all = space(&mut pdf, "All", [1.0, 1.0, 1.0, 1.0]);
    let content = format!(
        "/E cs /A cs 0.5 scn {} f /L cs 1 scn {} f\n",
        grid.rect(0),
        grid.rect(1)
    );
    let resources =
        format!("<< /ColorSpace << /E {early} 0 R /L {late} 0 R /X {never} 0 R /A {all} 0 R >> >>");
    pdf.page(&content, &resources, grid.width(), grid.height())
}

/// DeviceN `[/SpotX /SpotY]` с функцией (x, y) → (0,3x, 0,6y, 0, 0) — с `/Colorants`
/// (`SpotX` — C1 [0.5 0 0 0]) или без; 16 × 16 пар тонов (М2).
fn device_n(colorants: bool) -> Vec<u8> {
    let mut pdf = Pdf::default();
    let grid = Grid::new(256);
    let f = pdf.fn4("{ 0.6 mul exch 0.3 mul exch 0 0 }", 2, 4);
    let attributes = if colorants {
        let fx = pdf.fn2(&[0.5, 0.0, 0.0, 0.0]);
        let sx = pdf.sep("SpotX", "/DeviceCMYK", fx);
        format!(" << /Colorants << /SpotX {sx} 0 R >> >>")
    } else {
        String::new()
    };
    let space = pdf.obj(&format!(
        "[/DeviceN [/SpotX /SpotY] /DeviceCMYK {f} 0 R{attributes}]"
    ));
    let mut content = String::from("/DN cs\n");
    for i in 0..256 {
        let x = num(f64::from((i % 16) as u32) / 15.0);
        let y = num(f64::from((i / 16) as u32) / 15.0);
        content.push_str(&format!("{x} {y} scn {} f\n", grid.rect(i)));
    }
    let resources = format!("<< /ColorSpace << /DN {space} 0 R >> >>");
    pdf.page(&content, &resources, grid.width(), grid.height())
}

#[test]
fn composite_equals_tiffsep() {
    if !gs_ready("composite_equals_tiffsep") {
        return;
    }
    let stand = Stand::new("a3");

    // Рампы: одна плашка в пикселе — пофакторное отбрасывание совпадает с правилом,
    // округление и эквивалент в байтах расходятся.
    let ramps = stand.reference("ramps", &ramps());
    let [_, factor, round, bytes] = check("рампы", &ramps);
    assert_eq!(factor, 0, "одна плашка в пикселе: по слагаемым = сумма");
    assert!(round > 0, "откат «округление» не роняет рампы");
    assert!(bytes > 0, "откат «эквивалент в байтах» не роняет рампы");

    // Наложения с оверпринтом роняют все три отката.
    let overlays = stand.reference("overlays", &overlays(16));
    let [_, factor, round, bytes] = check("512 наложений с OP", &overlays);
    assert!(factor > 0, "откат «по слагаемым» не роняет наложения");
    assert!(round > 0, "откат «округление» не роняет наложения");
    assert!(bytes > 0, "откат «эквивалент в байтах» не роняет наложения");

    // `All` и незарегистрированная плашка: в композит входят все именованные пластины,
    // в том числе `SpotLate` после `All`; место без имени (`SpotNever`) — нет.
    let all = stand.reference("all", &all_with_unregistered());
    check("All с незарегистрированной плашкой", &all);
    let names: Vec<&[u8]> = all.plates.iter().map(|p| p.name.as_slice()).collect();
    assert_eq!(
        names,
        [
            b"Cyan".as_slice(),
            b"Magenta",
            b"Yellow",
            b"Black",
            b"SpotEarly",
            b"SpotLate"
        ]
    );
    let composite = all.composite.as_ref().unwrap();
    let (w, h) = (all.width as usize, all.height as usize);
    // Откат «учёт безымянных мест»: `SpotNever` получил бы тон `All` там же, где
    // `SpotEarly` (обе рисует только `All`), с эквивалентом своего запасного.
    let mut rows = plates(&all);
    let early = rows[4].0;
    let frac = |c: f64| ((c * 65535.0).floor() * f64::from(FULL) / 65535.0 + 0.5).floor() as u16;
    rows.push((early, Equivalent([0, 0, frac(0.5), 0])));
    assert!(
        diff(&model(&rows, w, h, Mode::Rule), &composite.cmyk) > 0,
        "откат «учёт безымянных мест» не роняет случай All"
    );
    // Без `SpotLate` (тон `All` на ней) — тоже расходится.
    let without_late: Vec<(&[u8], Equivalent)> = plates(&all)
        .into_iter()
        .enumerate()
        .filter(|(k, _)| *k != 5)
        .map(|(_, row)| row)
        .collect();
    assert!(diff(&model(&without_late, w, h, Mode::Rule), &composite.cmyk) > 0);

    // DeviceN с `/Colorants` и без.
    for colorants in [false, true] {
        let name = if colorants {
            "DeviceN с /Colorants"
        } else {
            "DeviceN без /Colorants"
        };
        let rendered = stand.reference(
            &format!("devicen{}", u8::from(colorants)),
            &device_n(colorants),
        );
        check(name, &rendered);
    }

    // Файл `tiff_composite` из тех же пластин читается `gsref` в байты `p1.tif`.
    let rows = plates(&overlays);
    let inks: Vec<(Ink<'_>, Equivalent)> = rows.iter().map(|(v, e)| (Ink::U8(v), *e)).collect();
    for compression in [TiffCompression::Lzw, TiffCompression::None] {
        let file = tiff_composite(
            overlays.width,
            overlays.height,
            &inks,
            72,
            compression,
            u64::MAX,
        )
        .unwrap();
        let (w, h, cmyk) = gsref::read::tiff_composite(&file, u64::MAX).unwrap();
        assert_eq!((w, h), (overlays.width, overlays.height));
        assert_eq!(
            cmyk,
            overlays.composite.as_ref().unwrap().cmyk,
            "{compression:?}"
        );
    }
}
