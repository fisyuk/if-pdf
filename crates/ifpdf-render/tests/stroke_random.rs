//! A3 обводки, случайные страницы (бриф S1-24): страницы генератора модели
//! (`docs/tasks/S1-24/method/pages.py` → `pages.tsv` и PDF по зёрнам), свой рендер против
//! gs на `tiffsep` при разрешении страницы, пластины K и C — побайтно.
//!
//! ```sh
//! python3 -I -B docs/tasks/S1-24/method/pages.py <папка>
//! PDFE_STROKE_PAGES=<папка> cargo test --release -p ifpdf-render --test stroke_random -- --ignored
//! ```
//!
//! Папка по умолчанию — `corpus-private/s124/random` основной копии; `PDFE_S124_SETS` —
//! наборы через запятую. The per-page report `report.tsv` goes into
//! `PDFE_STROKE_RANDOM_OUT`, else `<copy>/target/tmp/stroke_random` (`CARGO_TARGET_TMPDIR`,
//! S1-82); the output path goes to stderr, run with `-- --no-capture` to see it.
//! `cargo clean` and removing the worktree erase `target/`: for long runs set
//! `PDFE_STROKE_RANDOM_OUT` outside it. The former layout (the report beside the pages) —
//! `PDFE_STROKE_RANDOM_OUT=<папка>`. gs — один процесс
//! разом (решение Ильи 2026-11-29), свой рендер — в четырёх потоках. Вне macOS — пропуск.
//!
//! Ниже 150 dpi вход gs — та же страница после явного `/SA false` (`pages.py`: начальное
//! `/SA` по ISO 32000-1, табл. 52, — `false`, gs там включает подгонку сам); свой рендер
//! исходной должен быть равен своему рендеру этого входа.
//!
//! Страница, где движок нарисовал обводку по стандарту, а gs делает иначе
//! (`Spent::stroke_gs_differs` > 0 на входе gs; решение Ильи 2026-11-29 «стандарт сильнее
//! gs»), и не равная gs, рендерится ещё раз в режиме gs (`Options::gs_mode`) на входе gs:
//! равен эталону побайтно — «по стандарту», иначе — «расходится» с итогом режима gs (ревью
//! диффа шагов 4–5, п. 2; как у стенда `render_stand`). У прочих страниц — побайтно.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, render};

struct Page {
    set: String,
    seed: u64,
    dpi: u32,
    path: PathBuf,
    /// Вход gs: ниже 150 dpi — с явным `/SA false`.
    gs_path: PathBuf,
}

/// Итог страницы: «совпал», «расходится» с числом отсчётов, «отказ» стороны или gs.
enum Verdict {
    Same,
    Differs(String),
    Failed(String),
}

/// Итог и признак «по стандарту».
struct Checked {
    verdict: Verdict,
    standard: bool,
}

fn pages(dir: &std::path::Path) -> Vec<Page> {
    let sets: Option<Vec<String>> = std::env::var("PDFE_S124_SETS")
        .ok()
        .map(|s| s.split(',').map(str::to_string).collect());
    let text = fs::read_to_string(dir.join("pages.tsv"))
        .unwrap_or_else(|e| panic!("{}: {e} — сначала method/pages.py", dir.display()));
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [set, seed, dpi, file, gs_file] = cols[..] else {
                panic!("строка pages.tsv: {line} — method/pages.py заново")
            };
            Page {
                set: set.into(),
                seed: seed.parse().unwrap(),
                dpi: dpi.parse().unwrap(),
                path: dir.join(file),
                gs_path: dir.join(gs_file),
            }
        })
        .filter(|p| sets.as_ref().is_none_or(|s| s.contains(&p.set)))
        .collect()
}

fn plate<'a>(r: &'a gsref::Rendered, name: &[u8]) -> Option<&'a gsref::Samples> {
    r.plates.iter().find(|p| p.name == name).map(|p| &p.ink)
}

fn differing(a: &gsref::Samples, b: &gsref::Samples) -> usize {
    match (a, b) {
        (gsref::Samples::U8(a), gsref::Samples::U8(b)) => {
            a.iter().zip(b).filter(|(x, y)| x != y).count()
        }
        _ => usize::MAX,
    }
}

fn check(page: &Page, cache: &gsref::Cache, gs: &Mutex<()>) -> Checked {
    let mut standard = false;
    let verdict = compare(page, cache, gs, &mut standard);
    Checked { verdict, standard }
}

fn compare(page: &Page, cache: &gsref::Cache, gs: &Mutex<()>, standard: &mut bool) -> Verdict {
    let pdf = fs::read(&page.path).unwrap();
    let mut options = common::gs_options(page.dpi);
    options.bits = Bits::Eight;
    let doc = open(&pdf);
    let Some(Ok(first)) = doc.page(1) else {
        return Verdict::Failed("нет страницы".into());
    };
    let ours = match render(&doc, &first, &options) {
        Ok(r) => {
            *standard = r.spent.stroke_gs_differs > 0;
            to_gsref(&r.plates)
        }
        Err(e) => return Verdict::Failed(format!("рендер: {e}")),
    };
    let gs_pdf = if page.gs_path == page.path {
        pdf.clone()
    } else {
        let gs_pdf = fs::read(&page.gs_path).unwrap();
        let doc = open(&gs_pdf);
        let Some(Ok(first)) = doc.page(1) else {
            return Verdict::Failed("нет страницы входа gs".into());
        };
        match render(&doc, &first, &options) {
            Ok(r) => {
                if plates_hash(&to_gsref(&r.plates)) != plates_hash(&ours) {
                    return Verdict::Failed("итог ≠ итогу с явным /SA false".into());
                }
                *standard = r.spent.stroke_gs_differs > 0;
            }
            Err(e) => return Verdict::Failed(format!("рендер с /SA false: {e}")),
        }
        gs_pdf
    };
    let input = gsref::Input {
        path: page.gs_path.clone(),
        label: Some(format!("{}-{}", page.set, page.seed)),
        sha256: gsref::sha256(&gs_pdf),
        tags: Vec::new(),
    };
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, page.dpi);
    recipe.profiles = Some(Set::Gsref.recipe());
    let reference = {
        let _one = gs.lock().unwrap();
        gsref::reference(cache, &input, 1, &recipe)
    };
    let reference = match reference {
        Ok((r, _)) => r,
        Err(e) => return Verdict::Failed(format!("нет эталона gs: {e:?}")),
    };
    let diff = plates_diff(&ours, &reference);
    if diff.is_empty() {
        return Verdict::Same;
    }
    if !*standard {
        return Verdict::Differs(diff);
    }
    // «По стандарту» — только если рендер в режиме gs на входе gs побайтно равен эталону.
    options.gs_mode = true;
    let doc = open(&gs_pdf);
    let Some(Ok(first)) = doc.page(1) else {
        return Verdict::Failed("нет страницы входа gs".into());
    };
    let gs_mode = match render(&doc, &first, &options) {
        Ok(r) => to_gsref(&r.plates),
        Err(e) => return Verdict::Failed(format!("рендер в режиме gs: {e}")),
    };
    let gs_diff = plates_diff(&gs_mode, &reference);
    if gs_diff.is_empty() {
        Verdict::Differs(diff)
    } else {
        *standard = false;
        Verdict::Differs(format!("режим gs: {gs_diff}"))
    }
}

/// Отличия пластин K и C от эталона; пусто — побайтно равны.
fn plates_diff(ours: &gsref::Rendered, reference: &gsref::Rendered) -> String {
    if (ours.width, ours.height) != (reference.width, reference.height) {
        return format!(
            "размер {}x{} / {}x{}",
            ours.width, ours.height, reference.width, reference.height
        );
    }
    let mut diff = Vec::new();
    for (name, label) in [(&b"Black"[..], "K"), (&b"Cyan"[..], "C")] {
        match (plate(ours, name), plate(reference, name)) {
            (Some(a), Some(b)) => {
                let n = differing(a, b);
                if n > 0 {
                    diff.push(format!("{label} {n}"));
                }
            }
            (a, b) => diff.push(format!(
                "{label}: пластина {} / {}",
                a.is_some(),
                b.is_some()
            )),
        }
    }
    diff.join(", ")
}

#[test]
#[ignore = "16 200 страниц с gs: release, macOS, `-- --ignored`"]
fn random_pages_against_gs() {
    if !gs_ready("random_pages_against_gs") {
        return;
    }
    let dir = std::env::var_os("PDFE_STROKE_PAGES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            gsref::cli::main_checkout()
                .unwrap()
                .join("corpus-private/s124/random")
        });
    let report_dir = std::env::var_os("PDFE_STROKE_RANDOM_OUT").map_or_else(
        || PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("stroke_random"),
        PathBuf::from,
    );
    eprintln!("random_pages_against_gs: output {}", report_dir.display());
    let pages = pages(&dir);
    let cache = cache();
    let gs = Mutex::new(());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<Checked>>> = Mutex::new((0..pages.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(page) = pages.get(k) else { break };
                    let verdict = check(page, &cache, &gs);
                    out.lock().unwrap()[k] = Some(verdict);
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(1000) {
                        eprintln!("случайные страницы: {n} из {}", pages.len());
                    }
                }
            });
        }
    });
    let verdicts: Vec<Checked> = out
        .into_inner()
        .unwrap()
        .into_iter()
        .map(Option::unwrap)
        .collect();
    let mut report = String::from("# набор\tзерно\tdpi\tитог\tподробно\n");
    // совпал, расходится, отказ; со счётом «по стандарту»: совпал с gs, не совпал, а режим
    // gs равен эталону («по стандарту»).
    let mut totals: BTreeMap<&str, [usize; 5]> = BTreeMap::new();
    let mut bad = Vec::new();
    for (page, checked) in pages.iter().zip(&verdicts) {
        let slot = totals.entry(&page.set).or_default();
        let (code, detail) = match (&checked.verdict, checked.standard) {
            (Verdict::Same, false) => {
                slot[0] += 1;
                ("совпал", String::new())
            }
            (Verdict::Differs(d), false) => {
                slot[1] += 1;
                ("расходится", d.clone())
            }
            (Verdict::Failed(d), _) => {
                slot[2] += 1;
                ("отказ", d.clone())
            }
            (Verdict::Same, true) => {
                slot[3] += 1;
                ("по стандарту, совпал", String::new())
            }
            (Verdict::Differs(d), true) => {
                slot[4] += 1;
                ("по стандарту", d.clone())
            }
        };
        report.push_str(&format!(
            "{}\t{}\t{}\t{code}\t{detail}\n",
            page.set, page.seed, page.dpi
        ));
        if !matches!(
            (&checked.verdict, checked.standard),
            (Verdict::Same, _) | (Verdict::Differs(_), true)
        ) {
            bad.push(format!(
                "{} {} ({} dpi): {code} {detail}",
                page.set, page.seed, page.dpi
            ));
        }
    }
    fs::create_dir_all(&report_dir).unwrap();
    fs::write(report_dir.join("report.tsv"), report).unwrap();
    let summary: Vec<String> = totals
        .iter()
        .map(|(set, [same, differs, failed, std_same, std_differs])| {
            format!(
                "{set}: совпал {same} из {}, расходится {differs}, отказ {failed}; со \
                 счётом — совпал {std_same}, по стандарту (режим gs равен gs) {std_differs}",
                same + differs + failed + std_same + std_differs
            )
        })
        .collect();
    eprintln!("случайные страницы:\n{}", summary.join("\n"));
    assert!(
        bad.is_empty(),
        "случайные страницы: {} не так:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
