//! Стенд `ifpdf-pdfx` (бриф S1-53, П1б, шаг 3).
//!
//! ```text
//! pdfx_stand corpus [--part x4] <корень> <метка:путь>... > stand.jsonl
//! pdfx_stand verapdf <корень veraPDF-corpus>
//! pdfx_stand census <root> <label:path>...
//! ```
//!
//! - `census` (brief П3в–П6, B5; design "П4", "Проверки"): for each file with a claim, the
//!   time of `check` against `Interpreter::census` of every page with an empty receiver
//!   (opening not counted); totals per set and the ratio on stderr.
//!
//! - `corpus` — наборы как в переписи (`method/p1b_census.py`): путь — папка (все `*.pdf`
//!   вглубь, по байтам пути) или список `.list` (путь в строке); относительные пути — от
//!   `<корень>`. По строке JSONL на файл: набор, файл (у `prod` — номер в списке, не путь),
//!   заявленная часть, вердикт, правила с числом находок по уровням, `unchecked` по причинам,
//!   заметки, полный отчёт и время проверки `us` (микросекунды, чтение файла не входит). Ошибка
//!   проверки — `error` с кодом, паника — `panic`. Часть — заявка файла (`Options.part =
//!   None`); `--part x4` — X-4 всем файлам (бриф П3а, проверка 11). Итоги по наборам — в
//!   stderr: файлов, паник, ошибок, вердикты, `unchecked` по причинам, медиана и максимум
//!   времени. Два прогона сравниваются без поля `us`.
//! - `verapdf` — файлы набора veraPDF (`PDF_A-2b`) пунктов-пар П1б, П3а и П3б (раздел 8
//!   `requirements.md`): наш отчёт с частью X-4 по правилу-паре против имени файла
//!   (`-pass-`/`-fail-`). `unchecked` с причиной `Engine` только у `pdfx.intent` («посадка
//!   П4») вердикт не меняет: сверяется проверенная часть; у прочих правил-пар он — «unchecked».
//!   Код выхода 1 — есть расхождение.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use ifpdf_conform::Part;
use ifpdf_conform::{Cause, Level, Options, Report, Verdict};
use ifpdf_model::Bytes;
use ifpdf_pdfx::{X4, check_bytes};
use serde_json::{Value, json};

/// Файлы набора: ключ в выводе и путь для чтения.
fn files(root: &Path, label: &str, spec: &str) -> Vec<(Value, PathBuf)> {
    let path = root.join(spec);
    if path.is_dir() {
        let mut out = Vec::new();
        walk(&path, spec, &mut out);
        out.sort();
        return out
            .into_iter()
            .map(|(key, path)| (Value::String(key), path))
            .collect();
    }
    if spec.ends_with(".list") {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("список {}: {e}", path.display()));
        return text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .enumerate()
            .map(|(index, line)| {
                let key = if label == "prod" {
                    json!(index)
                } else {
                    json!(line)
                };
                (key, root.join(line))
            })
            .collect();
    }
    vec![(json!(spec), path)]
}

/// Все `*.pdf` папки вглубь; ссылки на папки не раскрываются, ссылки на файлы — берутся.
fn walk(dir: &Path, key: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        eprintln!("папка не читается: {}", dir.display());
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let child = format!("{key}/{name}");
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(&path, &child, out);
        } else if name.to_lowercase().ends_with(".pdf") && path.is_file() {
            out.push((child, path));
        }
    }
}

fn counts<'a>(items: impl Iterator<Item = &'a str>) -> BTreeMap<&'a str, usize> {
    let mut map = BTreeMap::new();
    for item in items {
        *map.entry(item).or_insert(0) += 1;
    }
    map
}

fn verdict_name(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Conforms => "conforms",
        Verdict::Fails => "fails",
        Verdict::Undetermined => "undetermined",
        Verdict::NotClaimed => "not_claimed",
    }
}

fn line(report: &Report) -> Value {
    let level = |level: Level| {
        counts(
            report
                .findings
                .iter()
                .filter(move |f| f.level == level)
                .map(|f| f.rule),
        )
    };
    json!({
        "part": report.part.map(|part| part.name),
        "verdict": verdict_name(report.verdict),
        "errors": level(Level::Error),
        "warnings": level(Level::Warning),
        "unchecked": counts(report.unchecked.iter().map(|u| u.reason.as_str())),
        "notes": counts(report.notes.iter().map(|n| n.code)),
        "report": report,
    })
}

#[derive(Default)]
struct Tally {
    files: usize,
    panics: usize,
    errors: BTreeMap<String, usize>,
    verdicts: BTreeMap<&'static str, usize>,
    unchecked: BTreeMap<String, usize>,
    times: Vec<u128>,
}

fn corpus(root: &Path, specs: &[String], part: Option<&'static Part>) -> ExitCode {
    let mut stdout = std::io::stdout().lock();
    for spec in specs {
        let Some((label, path)) = spec.split_once(':') else {
            eprintln!("набор — метка:путь: {spec}");
            return ExitCode::from(2);
        };
        let mut tally = Tally::default();
        for (key, path) in files(root, label, path) {
            tally.files += 1;
            let mut out = json!({ "set": label, "file": key });
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    out["error"] = json!(format!("read: {}", e.kind()));
                    *tally.errors.entry("read".to_string()).or_insert(0) += 1;
                    writeln(&mut stdout, &out);
                    continue;
                }
            };
            let options = Options {
                part,
                limits: Default::default(),
            };
            let start = Instant::now();
            let result = std::panic::catch_unwind(|| check_bytes(Bytes::from(bytes), &options));
            let us = start.elapsed().as_micros();
            tally.times.push(us);
            match result {
                Ok(Ok(report)) => {
                    *tally
                        .verdicts
                        .entry(verdict_name(report.verdict))
                        .or_insert(0) += 1;
                    for unchecked in &report.unchecked {
                        *tally
                            .unchecked
                            .entry(format!("{:?}", unchecked.cause))
                            .or_insert(0) += 1;
                    }
                    if let (Value::Object(out), Value::Object(fields)) = (&mut out, line(&report)) {
                        out.extend(fields);
                    }
                }
                Ok(Err(error)) => {
                    *tally.errors.entry(error.code.to_string()).or_insert(0) += 1;
                    out["error"] = json!(error.code);
                }
                Err(panic) => {
                    tally.panics += 1;
                    let text = panic
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_default();
                    out["panic"] = json!(text);
                }
            }
            out["us"] = json!(us);
            writeln(&mut stdout, &out);
        }
        tally.times.sort_unstable();
        let median = tally.times.get(tally.times.len() / 2).copied().unwrap_or(0);
        let max = tally.times.last().copied().unwrap_or(0);
        eprintln!(
            "== {label}: файлов {}, паник {}, ошибок {:?}, вердикты {:?}, unchecked {:?}, время: медиана {median} мкс, максимум {max} мкс",
            tally.files, tally.panics, tally.errors, tally.verdicts, tally.unchecked
        );
    }
    ExitCode::SUCCESS
}

fn writeln(out: &mut impl std::io::Write, value: &Value) {
    let text = serde_json::to_string(value).unwrap_or_else(|e| panic!("JSON: {e}"));
    out.write_all(text.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .unwrap_or_else(|e| panic!("stdout: {e}"));
}

/// Пункты-пары П1б, П3а и П3б с файлами в наборе veraPDF (раздел 8 `requirements.md`): префикс
/// имени файла — правила X-4. Файлы набора `6-6-2-1-t01-fail-a`…`-c` — тесты 1–3 пункта
/// 6.6.2.1 (нет `/Metadata`, `bytes=`, `encoding=` — по `expected message` файла): пара — три
/// правила. Файлы П3а — по тесту профиля, который файл валит в veraPDF 1.30.4 (замер,
/// `measurements.md`, «Посадка P3a», шаг 5): `6-1-7-1-t04-*` — 6.1.7.1-3, `6-2-8-1-t01-fail-b`
/// — 6.2.8-2 (`fail-a` — 6.2.8-1, не пара), `6-2-9-1-t01-*` — 6.2.9-1, `6-2-9-2-t01-` —
/// 6.2.9-2, `6-2-9-3-t01-` — 6.2.9-3. Файлов теста 6.1.7.2-1 (фильтры) в наборе нет. Файлы
/// П3б — так же («Посадка P3b», шаг 5): `6-2-5-t01-fail-a` — 6.2.5-1, `-fail-b` — 6.2.5-3,
/// `6-2-5-t02-` — 6.2.5-2, `6-2-5-t03-fail-a` — 6.2.5-4, `-fail-b` — 6.2.5-6, `6-2-5-t04-` —
/// 6.2.5-5, `6-2-5-t05-` и `6-2-6-t01-` — 6.2.6-1, `6-2-10-t02-` — 6.2.10-1, `6-4-2-t01-` —
/// 6.4.2-1; прочие файлы `6-2-10-` — тесты 6.2.10-2 и 6.2.4.3, не пары. Файлов 6.10
/// (презентации) в наборе нет. П3в: of folder 6.9 (optional content) the set holds only
/// `6-9-t03-pass-a`; a pass file passes every 6.9 test, so it is bound to all three OC rules.
/// П5 (measured with veraPDF 1.30.4, `measurements.md` "Landing П5", C3): `6-2-11-4-1-t01-` —
/// 6.2.11.4.1-1, `6-2-11-5-t01-` — 6.2.11.5-1, `6-2-11-6-t02-` and `-t03-` — 6.2.11.6-2 and
/// -3, `6-2-11-8-t01-` — 6.2.11.8-1, `6-2-8-3-t01-`, `-t02-`, `-t04-`, `-t05-` — 6.2.8.3-1,
/// -2, -4, -5; `6-2-11-4-1-t02-` (6.2.11.4.1-2) and `6-2-8-3-t03-` (6.2.8.3-3) are not pairs.
const PAIRS: [(&str, &[&str]); 27] = [
    ("6-1-3-t01-", &["pdfx.trailer.id"]),
    ("6-1-3-t02-", &["pdfx.encrypt"]),
    ("6-1-12-t01-", &["pdfx.perms"]),
    (
        "6-6-2-1-t01-",
        &[
            "pdfx.meta.present",
            "pdfx.meta.packet_header",
            "pdfx.meta.wellformed",
        ],
    ),
    ("6-1-7-1-t04-", &["pdfx.external.stream_f"]),
    ("6-2-8-1-t01-fail-b", &["pdfx.external.opi"]),
    ("6-2-9-1-t01-", &["pdfx.external.opi", "pdfx.ps.xobject"]),
    ("6-2-9-2-t01-", &["pdfx.external.ref"]),
    ("6-2-9-3-t01-", &["pdfx.ps.xobject"]),
    ("6-2-5-t01-", &["pdfx.gs.transfer"]),
    ("6-2-5-t02-", &["pdfx.gs.transfer"]),
    ("6-2-5-t03-", &["pdfx.gs.halftone"]),
    ("6-2-5-t04-", &["pdfx.gs.halftone"]),
    ("6-2-5-t05-", &["pdfx.intent"]),
    ("6-2-6-t01-", &["pdfx.intent"]),
    ("6-2-10-t02-", &["pdfx.gs.blend_mode"]),
    ("6-4-2-t01-", &["pdfx.xfa"]),
    ("6-9-t03-", &["pdfx.oc.name", "pdfx.oc.order", "pdfx.oc.as"]),
    ("6-2-11-4-1-t01-", &["pdfx.font.embedded"]),
    ("6-2-11-5-t01-", &["pdfx.font.widths"]),
    ("6-2-11-6-t02-", &["pdfx.font.truetype_encoding"]),
    ("6-2-11-6-t03-", &["pdfx.font.truetype_encoding"]),
    ("6-2-11-8-t01-", &["pdfx.font.notdef"]),
    ("6-2-8-3-t01-", &["pdfx.jpx.channels"]),
    ("6-2-8-3-t02-", &["pdfx.jpx.colr_count"]),
    ("6-2-8-3-t04-", &["pdfx.jpx.ciejab"]),
    ("6-2-8-3-t05-", &["pdfx.jpx.depth"]),
];

/// Различия, названные в разделе 8 `requirements.md`: файл набора и строка раздела.
const KNOWN: [(&str, &str); 3] = [
    (
        "6-1-3-t01-fail-b.pdf",
        "строка `pdfx.trailer.id`: `/ID [<><>]` — тест требует непустую строку, 15930-7 §6.10.4 — только наличие `/ID`",
    ),
    (
        "6-2-5-t03-fail-b.pdf",
        "строка `pdfx.gs.halftone` (`TransferFunction`): компоненты `/Red`, `/Green`, `/Blue` без ключа — у veraPDF основные только Cyan…Black и у прочей краски ключ обязателен, Т12 — нет ключа не нарушение",
    ),
    (
        "6-2-11-6-t02-pass-d.pdf",
        "row `pdfx.font.truetype_encoding`: a nonsymbolic TrueType with `/Differences [96 /grave]` — 6.2.11.6-2 lets Unicode-compliant names pass, X-4 6.5.4 forbids `/Differences`",
    ),
];

/// Различия до посадки части, которая закрывает проверку (`unchecked` `Engine` правила):
/// файл набора и причина.
/// Empty since П4 (`6-2-6-t01-fail-a`: `/Intent /Custom` of an inline image, brief П3в–П6 B5).
const LATER: [(&str, &str); 0] = [];

fn verapdf(root: &Path) -> ExitCode {
    let mut all = Vec::new();
    walk(&root.join("PDF_A-2b"), "PDF_A-2b", &mut all);
    all.sort();
    let (mut same, mut named, mut later, mut diff) = (0usize, 0usize, 0usize, 0usize);
    for (key, path) in all {
        let name = key.rsplit('/').next().unwrap_or_default();
        let Some(test) = name.strip_prefix("veraPDF test suite ") else {
            continue;
        };
        let Some((_, pair)) = PAIRS.iter().find(|(prefix, _)| test.starts_with(prefix)) else {
            continue;
        };
        let expected = test.contains("-fail-");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                eprintln!("{key}: не читается: {e}");
                diff += 1;
                continue;
            }
        };
        let options = Options {
            part: Some(&X4),
            limits: Default::default(),
        };
        let ours = match check_bytes(Bytes::from(bytes), &options) {
            Ok(report) => {
                if report
                    .findings
                    .iter()
                    .any(|f| pair.contains(&f.rule) && f.level == Level::Error)
                {
                    "fail".to_string()
                } else if report.unchecked.iter().any(|u| {
                    pair.contains(&u.rule) && !(u.rule == "pdfx.intent" && u.cause == Cause::Engine)
                }) {
                    "unchecked".to_string()
                } else {
                    "pass".to_string()
                }
            }
            Err(error) => format!("error {}", error.code),
        };
        let expected = if expected { "fail" } else { "pass" };
        let known = KNOWN.iter().find(|(file, _)| test.ends_with(file));
        let wait = LATER.iter().find(|(file, _)| test.ends_with(file));
        let class = match (ours == expected, known, wait) {
            (true, None, None) => {
                same += 1;
                "совпал".to_string()
            }
            (false, Some((_, line)), _) => {
                named += 1;
                format!("различие раздела 8: {line}")
            }
            (false, None, Some((_, why))) => {
                later += 1;
                format!("ждёт посадки: {why}")
            }
            (false, None, None) => {
                diff += 1;
                "расхождение".to_string()
            }
            (true, _, _) => {
                diff += 1;
                "совпал, а различие ждалось".to_string()
            }
        };
        let rules = pair.join(",");
        println!("{key}\t{rules}\tveraPDF {expected}\tмы {ours}\t{class}");
    }
    println!(
        "совпало {same}, различий раздела 8 {named}, ждут посадки {later}, расхождений {diff}"
    );
    if diff == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Receiver that takes nothing: the cost of the census itself.
struct Empty;

impl ifpdf_content::Sink for Empty {}

fn census_time(root: &Path, specs: &[String]) -> ExitCode {
    let (mut all_check, mut all_census) = (0u128, 0u128);
    for spec in specs {
        let Some((label, path)) = spec.split_once(':') else {
            eprintln!("set is label:path: {spec}");
            return ExitCode::from(2);
        };
        let (mut n, mut check_us, mut census_us) = (0usize, 0u128, 0u128);
        for (_, path) in files(root, label, path) {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(doc) = ifpdf_model::Document::open(Bytes::from(bytes), &Default::default())
            else {
                continue;
            };
            let start = Instant::now();
            let Ok(report) = ifpdf_pdfx::check(&doc, &Options::default()) else {
                continue;
            };
            let checked = start.elapsed().as_micros();
            if report.part.is_none() {
                continue;
            }
            let start = Instant::now();
            if let Ok(read) =
                ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
            {
                for number in 1..=doc.page_count() {
                    if let Some(Ok(page)) = doc.page(number) {
                        let _ = read.value.census(&page, &mut Empty);
                    }
                }
            }
            census_us += start.elapsed().as_micros();
            check_us += checked;
            n += 1;
        }
        eprintln!(
            "== {label}: files {n}, check {check_us} us, census {census_us} us, ratio {:.2}",
            check_us as f64 / census_us.max(1) as f64
        );
        all_check += check_us;
        all_census += census_us;
    }
    eprintln!(
        "== all: check {all_check} us, census {all_census} us, ratio {:.2}",
        all_check as f64 / all_census.max(1) as f64
    );
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode, flag, part, root, specs @ ..]
            if mode == "corpus" && flag == "--part" && part == "x4" && !specs.is_empty() =>
        {
            corpus(Path::new(root), specs, Some(&X4))
        }
        [mode, root, specs @ ..] if mode == "corpus" && root != "--part" && !specs.is_empty() => {
            corpus(Path::new(root), specs, None)
        }
        [mode, root] if mode == "verapdf" => verapdf(Path::new(root)),
        [mode, root, specs @ ..] if mode == "census" && !specs.is_empty() => {
            census_time(Path::new(root), specs)
        }
        _ => {
            eprintln!(
                "pdfx_stand corpus [--part x4] <корень> <метка:путь>... | pdfx_stand verapdf <корень набора>"
            );
            ExitCode::from(2)
        }
    }
}
