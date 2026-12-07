//! A7 (бриф S1-18): шрифты готовых страниц корпуса с текстом — сухой прогон
//! `Fonts::program` (без рендера) и счёт шрифтов при рендере страницы. `#[ignore]`: нужен
//! список `corpus-private/s118/ready.tsv` основной копии (`docs/tasks/S1-18/method/corpus.sh
//! census`).
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test text_corpus -- --ignored --nocapture --test-threads=1
//! ```
//!
//! В отчёт — только числа и метки `<sha256, 12>-p<N>` (бриф A12): имён шрифтов и файлов
//! нет.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_content::{Flow, Font, FontKind, Interpreter, Paint, PaintKind, Sink};
use ifpdf_font::{Fonts, Library, Limits, Refusal};
use ifpdf_render::{Error, render};

/// Шрифты показов страницы: по объекту `Arc` (тот же словарь — тот же `Arc`).
#[derive(Default)]
struct Shown {
    fonts: Vec<Arc<Font>>,
    seen: BTreeSet<usize>,
}

impl Sink for Shown {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind
            && self.seen.insert(Arc::as_ptr(font) as *const () as usize)
        {
            self.fonts.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// Строки `ready.tsv`: путь, страница, метка `<sha256, 12>-p<N>`.
fn ready() -> Vec<(String, usize, String)> {
    let root = gsref::cli::main_checkout().expect("основная копия");
    let list = root.join("corpus-private/s118/ready.tsv");
    let text = std::fs::read_to_string(&list).expect("corpus-private/s118/ready.tsv");
    text.lines()
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let page: usize = c[2].parse().unwrap();
            (c[0].to_string(), page, format!("{}-p{page}", &c[4][..12]))
        })
        .collect()
}

/// Вид отказа для счёта.
fn kind(refusal: &Refusal) -> &'static str {
    match refusal {
        Refusal::Unmapped(_) => "Unmapped",
        Refusal::Broken(_) => "Broken",
        Refusal::GsOnly(_) => "GsOnly",
        Refusal::CMap(_) => "CMap",
        Refusal::Later(_) => "Later",
        Refusal::Limit { .. } => "Limit",
        Refusal::Pdf(_) => "Pdf",
    }
}

/// Наибольшее значение и где.
#[derive(Default)]
struct Max(u64, String);

impl Max {
    fn put(&mut self, v: u64, at: &str) {
        if v > self.0 {
            self.0 = v;
            self.1 = at.to_string();
        }
    }
}

/// A7: все программы шрифтов готовых страниц с текстом проходят `Fonts::program`; число
/// граней, отказов по видам, подстановок; затем рендер страницы при 300 dpi — наибольшие
/// `loads`, `sizes`, опкоды и прогоны байткода, память шрифтов на страницу. Время
/// сухого прогона — время загрузки шрифтов страницы (A11).
#[test]
#[ignore]
fn ready_fonts_dry_run() {
    let rows = ready();
    let limits = Limits::default();
    let mut faces = 0u64;
    let mut type3 = 0u64;
    let mut refusals: BTreeMap<(&'static str, String), u64> = BTreeMap::new();
    let mut substitutes: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut mismatched = 0u64;
    let mut formats: BTreeMap<String, u64> = BTreeMap::new();
    let mut fonts_total = 0u64;
    // Шрифты считаются по документу: объект в другой странице того же файла — тот же.
    let mut counted: BTreeSet<(String, String)> = BTreeSet::new();
    let (mut loads, mut sizes, mut opcodes, mut runs, mut memory, mut programs) = (
        Max::default(),
        Max::default(),
        Max::default(),
        Max::default(),
        Max::default(),
        Max::default(),
    );
    let mut load_time = (Duration::ZERO, String::new());
    let mut load_total = Duration::ZERO;
    let mut errors = Vec::new();
    let mut not_ready: BTreeMap<String, u64> = BTreeMap::new();
    for (path, number, label) in &rows {
        let bytes = std::fs::read(path).unwrap();
        let doc = open(&bytes);
        let page = doc.page(*number).unwrap().unwrap();
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let mut shown = Shown::default();
        if let Err(e) = interpreter.run(&page, &mut shown) {
            errors.push(format!("{label}: прогон {}", e.code()));
            continue;
        }
        let library = Library::new(&limits.freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &library, &limits).unwrap();
        let start = Instant::now();
        for font in &shown.fonts {
            if font.kind == FontKind::Type3 {
                type3 += 1;
                continue;
            }
            let outcome = fonts.program(font);
            // Ключ шрифта в документе — его словарь (`Debug` значения: без имён в отчёте).
            let key = (
                label.split('-').next().unwrap().to_string(),
                format!("{:?}", font.value),
            );
            let first = counted.insert(key);
            if first {
                fonts_total += 1;
            }
            match outcome {
                Ok(program) => {
                    if first {
                        faces += 1;
                        *formats
                            .entry(format!(
                                "{:?}{}",
                                program.format,
                                if program.cid { " CID" } else { "" }
                            ))
                            .or_default() += 1;
                        if let Some(file) = program.substitute {
                            *substitutes.entry(file).or_default() += 1;
                        }
                        mismatched += u64::from(program.mismatch);
                    }
                }
                Err(refusal) => {
                    if first {
                        let why = match &refusal {
                            Refusal::Unmapped(_) => String::new(),
                            other => other.to_string(),
                        };
                        *refusals.entry((kind(&refusal), why)).or_default() += 1;
                    }
                }
            }
        }
        let took = start.elapsed();
        load_total += took;
        if took > load_time.0 {
            load_time = (took, label.clone());
        }
        match render(&doc, &page, &common::gs_options(300)) {
            Ok(r) => {
                let f = r.spent.fonts;
                loads.put(f.loads, label);
                sizes.put(f.sizes, label);
                opcodes.put(f.opcodes, label);
                runs.put(f.runs, label);
                memory.put(f.memory, label);
                programs.put(f.programs, label);
            }
            Err(Error::NotReady(missing)) => {
                // Виды отказа — без имён шрифтов (A12): только задача, признаки и
                // число видов.
                for m in missing {
                    let features: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
                    *not_ready
                        .entry(format!(
                            "{}: {} (видов {})",
                            m.task,
                            features.join(", "),
                            m.kinds.len()
                        ))
                        .or_default() += 1;
                }
            }
            Err(e) => errors.push(format!("{label}: {}", e.code())),
        }
    }
    eprintln!(
        "A7: страниц {}, шрифтов (по документу) {fonts_total}, граней {faces}, Type 3 (показов) {type3}",
        rows.len()
    );
    for (format, n) in &formats {
        eprintln!("A7: грань {format} — {n}");
    }
    for ((kind, why), n) in &refusals {
        eprintln!("A7: отказ {kind} {why} — {n}");
    }
    for (file, n) in &substitutes {
        eprintln!("A7: подстановка {file} — {n}");
    }
    eprintln!("A7: тип не по ключу — {mismatched}");
    let limits = ifpdf_render::FontLimits::default();
    for (what, max, limit) in [
        ("loads", &loads, limits.loads),
        ("sizes", &sizes, limits.sizes),
        ("opcodes", &opcodes, limits.opcodes),
        ("runs", &runs, 0),
        ("memory", &memory, limits.memory as u64),
        ("programs", &programs, limits.programs),
    ] {
        let margin = if limit > 0 {
            format!("{}×", limit / max.0.max(1))
        } else {
            "-".into()
        };
        eprintln!(
            "A7: наибольшее {what}\t{}\tпредел {limit}\tзапас {margin}\t{}",
            max.0, max.1
        );
    }
    eprintln!(
        "A11: загрузка шрифтов страницы (сухой прогон): наибольшая {:.1} мс ({}), в среднем {:.2} мс",
        load_time.0.as_secs_f64() * 1e3,
        load_time.1,
        load_total.as_secs_f64() * 1e3 / rows.len().max(1) as f64
    );
    for (what, n) in &not_ready {
        eprintln!("A7: не умеем при 300 dpi: {what} — {n}");
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Значение после разыменования ссылок (не глубже 8).
fn deref(
    doc: &ifpdf_model::Document,
    value: Option<ifpdf_model::Value>,
) -> Option<ifpdf_model::Value> {
    let mut value = value?;
    for _ in 0..8 {
        match value.object() {
            Some(ifpdf_model::Object::Ref(id)) => value = doc.value(*id).ok()??,
            _ => return Some(value),
        }
    }
    None
}

/// Программа `FontFile3` потомка CIDFontType0 у Type0, распакованная.
fn cid_type0_program(doc: &ifpdf_model::Document, font: &Font) -> Option<Vec<u8>> {
    let descendant = deref(doc, deref(doc, font.value.key(b"DescendantFonts"))?.item(0))?;
    let subtype = deref(doc, descendant.key(b"Subtype"))?;
    if subtype.object().and_then(ifpdf_model::Object::as_name) != Some(b"CIDFontType0") {
        return None;
    }
    let descriptor = deref(doc, descendant.key(b"FontDescriptor"))?;
    let program = deref(doc, descriptor.key(b"FontFile3"))?;
    let stream = program.stream()?;
    let mut data = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(64 << 20);
    doc.decode(stream, 64 << 20, &mut work, |b| data.extend_from_slice(b))
        .ok()?;
    Some(data)
}

/// Дробное число в `/W` потомка CIDFontType0 у Type0 (ревью диффа шага 6, п. 2: gs
/// читает его во `f32`); не CIDFontType0 — `None`.
fn cid_type0_fractional_w(doc: &ifpdf_model::Document, font: &Font) -> Option<bool> {
    let descendant = deref(doc, deref(doc, font.value.key(b"DescendantFonts"))?.item(0))?;
    let subtype = deref(doc, descendant.key(b"Subtype"))?;
    if subtype.object().and_then(ifpdf_model::Object::as_name) != Some(b"CIDFontType0") {
        return None;
    }
    let fractional = |v: &ifpdf_model::Value| matches!(v.object(), Some(ifpdf_model::Object::Real(r)) if r.value().fract() != 0.0);
    let Some(w) = deref(doc, descendant.key(b"W")) else {
        return Some(false);
    };
    for i in 0.. {
        let Some(item) = deref(doc, w.item(i)) else {
            break;
        };
        if fractional(&item) {
            return Some(true);
        }
        for j in 0.. {
            let Some(inner) = deref(doc, item.item(j)) else {
                break;
            };
            if fractional(&inner) {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// Матрица числами (A12: только числа).
fn matrix_text(m: &Option<Option<[f64; 6]>>) -> String {
    match m {
        None => "нет".into(),
        Some(None) => "битая".into(),
        Some(Some(v)) => format!(
            "[{}]",
            v.iter()
                .map(|x| format!("{x}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    }
}

/// Ревью диффа шага 6, пп. 1–2: программы CIDFontType0 (CFF) на всех страницах переписи
/// `corpus-private/s118/pages.tsv` — FontMatrix верхнего словаря (есть или нет), матрицы
/// FD — и итог `Fonts::program` (FontMatrix программы для матрицы символа или отказ).
/// Программа считается по содержимому; страницы — где показан её шрифт. Ещё — шрифты
/// CIDFontType0 с дробным числом в `/W` (п. 2). Только числа.
///
/// ```sh
/// cargo test --release -p ifpdf-render --test text_corpus cid_font_matrices -- --ignored --nocapture
/// ```
#[test]
#[ignore]
fn cid_font_matrices() {
    use std::hash::{Hash, Hasher};
    let root = gsref::cli::main_checkout().expect("основная копия");
    let text = std::fs::read_to_string(root.join("corpus-private/s118/pages.tsv"))
        .expect("corpus-private/s118/pages.tsv");
    let mut files: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for line in text.lines() {
        let c: Vec<&str> = line.split('\t').collect();
        files
            .entry(c[0].to_string())
            .or_default()
            .push(c[2].parse().unwrap());
    }
    let ready: BTreeSet<(String, usize)> = ready()
        .into_iter()
        .map(|(path, page, _)| (path, page))
        .collect();
    // Шрифты CIDFontType0 с дробным `/W` (п. 2): (показов, страниц, готовых страниц).
    let mut fractional = (0u64, 0u64, 0u64);
    let limits = Limits::default();
    // Вид программы → (программ, страниц); программа — по хешу содержимого.
    let mut classes: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut seen: BTreeSet<(u64, usize)> = BTreeSet::new();
    let (mut pages, mut errors, mut shown_cid) = (0u64, 0u64, 0u64);
    for (path, numbers) in &files {
        let bytes = std::fs::read(path).unwrap();
        let doc = open(&bytes);
        for number in numbers {
            pages += 1;
            let Some(Ok(page)) = doc.page(*number) else {
                errors += 1;
                continue;
            };
            let Ok(interpreter) = Interpreter::new(&doc, ifpdf_content::Options::default()) else {
                errors += 1;
                continue;
            };
            let mut shown = Shown::default();
            if interpreter.value.run(&page, &mut shown).is_err() {
                errors += 1;
            }
            let library = Library::new(&limits.freetype).unwrap();
            let mut fonts = Fonts::new(&doc, &library, &limits).unwrap();
            let mut on_page: BTreeSet<String> = BTreeSet::new();
            let mut fractional_here = false;
            for font in &shown.fonts {
                if font.kind != FontKind::Type0 {
                    continue;
                }
                if cid_type0_fractional_w(&doc, font) == Some(true) {
                    fractional.0 += 1;
                    fractional_here = true;
                }
                let Some(data) = cid_type0_program(&doc, font) else {
                    continue;
                };
                shown_cid += 1;
                let Some((ros, top, fds)) = ifpdf_font::probe::font_matrices(&data) else {
                    continue;
                };
                let with = fds.iter().filter(|m| matches!(m, Some(Some(_)))).count();
                let mut fd_values: BTreeSet<String> = fds.iter().map(matrix_text).collect();
                if fd_values.len() > 4 {
                    fd_values = [format!("{} разных", fd_values.len())].into();
                }
                let outcome = match fonts.program(font) {
                    Ok(p) => format!("матрица символа {}", matrix_text(&Some(Some(p.matrix)))),
                    Err(r) => format!("отказ {} ({r})", kind(&r)),
                };
                let class = format!(
                    "{}; верхний {}; FD {} (с FontMatrix {with}): {}; {outcome}",
                    if ros { "CID-keyed" } else { "без ROS" },
                    matrix_text(&top),
                    fds.len(),
                    fd_values.into_iter().collect::<Vec<_>>().join(", "),
                );
                let mut h = std::collections::hash_map::DefaultHasher::new();
                data.hash(&mut h);
                let entry = classes.entry(class.clone()).or_default();
                if seen.insert((h.finish(), data.len())) {
                    entry.0 += 1;
                }
                if on_page.insert(class) {
                    entry.1 += 1;
                }
            }
            if fractional_here {
                fractional.1 += 1;
                fractional.2 += u64::from(ready.contains(&(path.clone(), *number)));
            }
        }
    }
    eprintln!(
        "п. 1: страниц {pages}, файлов {}, показов шрифтов CIDFontType0 с FontFile3 {shown_cid}, ошибок прогона {errors}",
        files.len()
    );
    for (class, (n, p)) in &classes {
        eprintln!("п. 1: {class} — программ {n}, страниц {p}");
    }
    eprintln!(
        "п. 2: CIDFontType0 с дробным /W — показов шрифтов {}, страниц {}, из них готовых с текстом {}",
        fractional.0, fractional.1, fractional.2
    );
}
