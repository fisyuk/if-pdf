//! Стенд сверки `ifpdf-pdfa` с veraPDF 1.30.4 (бриф S1-60, П1, шаг 4; «Сверка», пп. 4–5).
//!
//! ```text
//! pdfa_stand verapdf <корень набора> [--landings П1,П2а] [--exceptions <tsv>]
//! pdfa_stand corpus <sets.tsv> [--part 1b|2b|3b] [--sets pub,web,prod] [--landings П1]
//! pdfa_stand time <файл> [--part 2b]
//! pdfa_stand times <sets.tsv> [--part 2b] [--sets pub,web,prod]
//! pdfa_stand content-times <sets.tsv> [--part 2b] [--sets pub,web,prod]
//! pdfa_stand report <файл> [--part 2b]
//! pdfa_stand convert <sets.tsv | file.pdf> [--part 1b|2b|3b] [--sets …] [--policy …] [--render <dpi>]
//! ```
//!
//! Переменные — как в «Сверке»: `PDFE_VERAPDF`, `JAVA_HOME`.
//!
//! - `verapdf` — набор veraPDF: папки `PDF_A-1b` (профиль 1b), `PDF_A-2b` (2b и 3b),
//!   `PDF_A-3b` (3b), `Isartor test files` (1b, только отчёт, без ворот). Файлы — во
//!   временные плоские папки `<n>.pdf` (зашифрованные — своей папкой), отчёт — по путям
//!   набора. Наш `check` — с частью профиля. Ворота: «мы строже» и «мы мягче» вне
//!   исключений — 0; у файлов `-pass-` нет наших нарушений проверяемых правил. Код выхода 1 —
//!   ворота не пройдены.
//! - `corpus` — файлы `sets.tsv` переписи (`method/s160_census.py`): набор, метка, путь,
//!   SHA-256, часть, уровень. Часть — заявка файла (1–3), без заявки — `--part`, иначе файл
//!   пропускается. В выводе — метка (у `prod` — `bN-NN`), не путь. Под таблицей группы —
//!   охват П2а (проверка 5): файлы с нашими нарушениями по правилам П2а, с заметками, с
//!   потоками метаданных вне каталога и с вложенными PDF (обход достижимого стенда, не
//!   `check`).
//!
//! - `convert` — conversion, veraPDF on every claimed output, render before/after (module
//!   `stand/convert.rs`; S1-60-P3b step 15, K9).
//! - `content-times` — время прохода содержимого П3а-1а по страницам корпуса против базы
//!   (бриф П3а-1а, проверка 5): медиана отношений по страницам, где перепись без приёмника
//!   не меньше 1 мс, и раскладка долей; суммы правил П3а-1б (`graphics`) и П3а-2 (`color`)
//!   против прохода (бриф П3а-1б и П3а-2, проверка 5); font judges of П3б (`fonts`) per
//!   file: their median against the median of the pass per file (S1-60-P3b, K5).
//!
//! Классы пары «файл, правило посадки» — п. 4 «Сверки»: совпал, мы строже, мы мягче, не
//! проверяем, не проверено, ошибка разбора (совпал или расхождение), зашифрован. Своё
//! правило (`Entry::own`, пары в профиле veraPDF нет): наша находка — «по стандарту»
//! (`design.md`, Т6, Т52; бриф П3а-1б, проверка 3) — отдельный счёт, вне ворот «строже» и
//! ворот `-pass-`.
//! Исключения (`--exceptions`, данные — `tests/data/verapdf-corpus-exceptions.tsv`) — TSV:
//! путь в наборе, часть (1–3), хвост правила или `*` (весь файл, «разбор: расхождение»),
//! Т-строка. Исключение, которое не сработало, — тоже не пройденные ворота.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ifpdf_conform::testing::verapdf::{Flavour, Outcome, VeraPdf};
use ifpdf_conform::{Level, Options, Part, Status, Verdict};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, ObjId, Object};
use ifpdf_model::{Bytes, Document, ErrorKind, Limits};
use ifpdf_pdfa::{A1A, A1B, A2A, A2B, A2U, A3A, A3B, A3U, RULES, check_bytes};

#[path = "stand/convert.rs"]
mod convert;
#[path = "../tests/common/verapdf.rs"]
mod verapdf;

/// Класс пары «файл, правило».
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Class {
    Same,
    Stricter,
    Softer,
    Standard,
    NotChecked,
    Unchecked,
    ParseSame,
    ParseDiff,
    Encrypted,
}

const CLASSES: [(Class, &str); 9] = [
    (Class::Same, "совпал"),
    (Class::Stricter, "строже"),
    (Class::Softer, "мягче"),
    (Class::Standard, "по стандарту"),
    (Class::NotChecked, "не проверяем"),
    (Class::Unchecked, "не проверено"),
    (Class::ParseSame, "разбор: совпал"),
    (Class::ParseDiff, "разбор: расхождение"),
    (Class::Encrypted, "зашифрован"),
];

/// Файл сверки: метка для вывода, байты, профиль, ворота.
struct Input {
    label: String,
    bytes: Vec<u8>,
    flavour: Flavour,
    gated: bool,
    /// Часть папки набора = части профиля; иначе у `-pass-` не в счёт 6.6.4-2 (заявка
    /// `pdfaid:part` — часть папки, проверка — по другой части).
    native: bool,
}

/// Итог сверки профиля: счёт классов по правилу, расхождения, нарушения `-pass-`.
#[derive(Default)]
struct Tally {
    by_rule: BTreeMap<&'static str, BTreeMap<Class, usize>>,
    mismatches: Vec<String>,
    excused: usize,
    pass_failures: Vec<String>,
    /// Исключения, которые сработали (лишнее исключение — тоже не пройденные ворота).
    used: BTreeSet<(String, u8, String)>,
    /// Файлы, на которых вызов veraPDF по одному файлу оборван паникой обвязки (код выхода
    /// вне 0, 1, 7, 8) после сбоя вызова на папку.
    failed_calls: usize,
    /// Метки этих файлов — в вывод.
    failed: Vec<String>,
    /// Своё правило: файл и правило с нашей находкой («по стандарту», вне ворот).
    standard: Vec<String>,
}

fn part_of(flavour: Flavour) -> &'static Part {
    match flavour {
        Flavour::A1b => &A1B,
        Flavour::A2b => &A2B,
        Flavour::A3b => &A3B,
        Flavour::A1a => &A1A,
        Flavour::A2a => &A2A,
        Flavour::A2u => &A2U,
        Flavour::A3a => &A3A,
        Flavour::A3u => &A3U,
    }
}

fn number(flavour: Flavour) -> u8 {
    match flavour {
        Flavour::A1b | Flavour::A1a => 1,
        Flavour::A2b | Flavour::A2a | Flavour::A2u => 2,
        Flavour::A3b | Flavour::A3a | Flavour::A3u => 3,
    }
}

fn flavour(arg: &str) -> Option<Flavour> {
    match arg {
        "1" | "1b" => Some(Flavour::A1b),
        "2" | "2b" => Some(Flavour::A2b),
        "3" | "3b" => Some(Flavour::A3b),
        "1a" => Some(Flavour::A1a),
        "2a" => Some(Flavour::A2a),
        "2u" => Some(Flavour::A2u),
        "3a" => Some(Flavour::A3a),
        "3u" => Some(Flavour::A3u),
        _ => None,
    }
}

/// Правило посадки части: id, проверяется ли, своё ли (пары в профиле veraPDF нет).
struct Ruled {
    id: &'static str,
    checked: bool,
    own: bool,
}

/// Правила посадок `landings` части.
fn rules(part: &'static Part, landings: &[String]) -> Vec<Ruled> {
    RULES
        .iter()
        .filter(|entry| landings.iter().any(|landing| landing == entry.landing))
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| Ruled {
            id: entry.rule.id,
            checked: entry.rule.status == Status::Checked,
            own: entry.own,
        })
        .collect()
}

fn tail(id: &str) -> &str {
    id.split_once(':').map(|(_, tail)| tail).unwrap_or(id)
}

/// Наш итог: `None` — ошибка открытия; иначе нарушенные и «не проверено».
/// Наш итог: нарушенные правила (текст первой находки) и «не проверено»; `None` — `Err`.
type Ours = Option<(BTreeMap<&'static str, String>, BTreeSet<&'static str>)>;

fn ours(bytes: &[u8], part: &'static Part) -> (Ours, bool) {
    let encrypted = matches!(
        Document::open(Bytes::from(bytes.to_vec()), &Limits::default()),
        Err(ref error) if error.kind == ErrorKind::Encrypted
    );
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let report = match check_bytes(Bytes::from(bytes.to_vec()), &options) {
        Ok(report) => report,
        Err(_) => return (None, encrypted),
    };
    let mut failed = BTreeMap::new();
    for found in &report.findings {
        failed
            .entry(found.rule)
            .or_insert_with(|| found.text.clone());
    }
    let unchecked = report.unchecked.iter().map(|item| item.rule).collect();
    (Some((failed, unchecked)), encrypted)
}

fn encrypt_rule(number: u8) -> String {
    format!("pdfa{number}:6.1.3-2")
}

/// Вызов veraPDF на папку; паника обвязки (код выхода вне 0, 1, 7, 8) — `None`.
fn call(vera: &VeraPdf, dir: &Path, flavour: Flavour) -> Option<BTreeMap<String, Outcome>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| vera.validate(dir, flavour)))
        .ok()
        .map(|run| run.files)
}

/// Сверить файлы одного профиля: вызов veraPDF на папку (зашифрованные — своей).
fn compare(
    vera: &VeraPdf,
    work: &Path,
    flavour: Flavour,
    inputs: &[Input],
    landings: &[String],
    exceptions: &BTreeSet<(String, u8, String)>,
    tally: &mut Tally,
) {
    let part = part_of(flavour);
    let rules = rules(part, landings);
    // Ворота `-pass-` — проверенные правила, своё тоже (бриф П3а-1б, проверка 3): его
    // находка на файле `-pass-` — исключение с Т-строкой, как у Т57.
    let checked: Vec<&'static str> = rules
        .iter()
        .filter(|rule| rule.checked)
        .map(|rule| rule.id)
        .collect();
    let ours: Vec<(Ours, bool)> = inputs
        .iter()
        .map(|input| ours(&input.bytes, part))
        .collect();
    // Вызов veraPDF — на папку до `CHUNK` файлов (зашифрованные — своей папкой). Код выхода
    // вне 0, 1, 7, 8 обвязка считает паникой: такой вызов — «не проверено» его файлам.
    const CHUNK: usize = 100;
    let mut runs: BTreeMap<bool, BTreeMap<String, Outcome>> = BTreeMap::new();
    for encrypted in [false, true] {
        let members: Vec<usize> = (0..inputs.len())
            .filter(|index| ours[*index].1 == encrypted)
            .collect();
        for (chunk, indices) in members.chunks(CHUNK).enumerate() {
            let dir = work.join(format!("{}-{}-{chunk}", flavour.arg(), u8::from(encrypted)));
            std::fs::create_dir_all(&dir).expect("временная папка");
            for index in indices {
                std::fs::write(dir.join(format!("{index}.pdf")), &inputs[*index].bytes)
                    .expect("файл");
            }
            // Сбой вызова на папке (код 3 — нехватка памяти Java, `CliConstants$ExitCodes`
            // в `cli-1.30.4.jar`): повтор по одному файлу, чтобы отчёт veraPDF по прочим
            // файлам папки не терялся; «не проверено» — только файлу, на котором сбой.
            let files = match call(vera, &dir, flavour) {
                Some(files) => files,
                None => {
                    let mut files = BTreeMap::new();
                    for index in indices {
                        let single = dir.join(format!("single-{index}"));
                        std::fs::create_dir_all(&single).expect("временная папка");
                        std::fs::write(single.join(format!("{index}.pdf")), &inputs[*index].bytes)
                            .expect("файл");
                        match call(vera, &single, flavour) {
                            Some(found) => files.extend(found),
                            None => {
                                tally.failed_calls += 1;
                                tally.failed.push(format!(
                                    "{} PDF/A-{}: сбой вызова veraPDF на одном файле",
                                    inputs[*index].label,
                                    flavour.arg()
                                ));
                                files.insert(
                                    format!("{index}.pdf"),
                                    Outcome::Exception("сбой вызова".into()),
                                );
                            }
                        }
                        std::fs::remove_dir_all(&single).ok();
                    }
                    files
                }
            };
            runs.entry(encrypted).or_default().extend(files);
            std::fs::remove_dir_all(&dir).ok();
        }
    }
    for (index, input) in inputs.iter().enumerate() {
        let (mine, encrypted) = &ours[index];
        let theirs = runs
            .get(encrypted)
            .and_then(|files| files.get(&format!("{index}.pdf")))
            .expect("итог veraPDF по файлу");
        if input.gated
            && input.label.contains("-pass-")
            && let Some((failed, _)) = mine
        {
            let wrong: Vec<&str> = checked
                .iter()
                .filter(|id| failed.contains_key(*id))
                .filter(|id| input.native || tail(id) != "6.6.4-2")
                .filter(|id| {
                    let key = (input.label.clone(), number(flavour), tail(id).to_owned());
                    let excused = exceptions.contains(&key);
                    if excused {
                        tally.used.insert(key);
                    }
                    !excused
                })
                .map(|id| tail(id))
                .collect();
            if !wrong.is_empty() {
                tally.pass_failures.push(format!(
                    "{} {}: {}",
                    input.label,
                    part.name,
                    wrong.join(", ")
                ));
            }
        }
        for rule in &rules {
            let (id, is_checked, own) = (&rule.id, rule.checked, rule.own);
            let (clause, test) = tail(id).rsplit_once('-').expect("пункт и номер");
            let class = if *encrypted {
                if *id == encrypt_rule(number(flavour)) {
                    match theirs {
                        // veraPDF разобрал файл (пароль только владельца) — по его отчёту.
                        Outcome::Encrypted | Outcome::ParseError => Class::Encrypted,
                        outcome if outcome.failed(clause, test) => Class::Encrypted,
                        Outcome::Validated { .. } => Class::Stricter,
                        Outcome::Exception(_) => Class::Unchecked,
                    }
                } else {
                    Class::Unchecked
                }
            } else if !is_checked {
                Class::NotChecked
            } else {
                match (mine, theirs) {
                    // Вердикта veraPDF нет (исключение или сбой вызова) — «не проверено»,
                    // открыли мы файл или нет.
                    (_, Outcome::Exception(_)) => Class::Unchecked,
                    (None, Outcome::ParseError | Outcome::Encrypted) => Class::ParseSame,
                    (None, _) | (Some(_), Outcome::ParseError | Outcome::Encrypted) => {
                        Class::ParseDiff
                    }
                    (Some((_, unchecked)), _) if unchecked.contains(id) => Class::Unchecked,
                    (Some((failed, _)), outcome) => {
                        match (failed.contains_key(id), outcome.failed(clause, test)) {
                            (true, false) if own => Class::Standard,
                            (true, false) => Class::Stricter,
                            (false, true) => Class::Softer,
                            _ => Class::Same,
                        }
                    }
                }
            };
            *tally
                .by_rule
                .entry(id)
                .or_default()
                .entry(class)
                .or_default() += 1;
            if class == Class::Standard {
                tally
                    .standard
                    .push(format!("{} {} {}", input.label, part.name, tail(id)));
            }
            if matches!(class, Class::Stricter | Class::Softer | Class::ParseDiff) && input.gated {
                // Исключение — по правилу или `*` для всего файла при «разбор: расхождение».
                let key = (input.label.clone(), number(flavour), tail(id).to_owned());
                let whole = (input.label.clone(), number(flavour), "*".to_owned());
                let hit = if exceptions.contains(&key) {
                    Some(key)
                } else if class == Class::ParseDiff && exceptions.contains(&whole) {
                    Some(whole)
                } else {
                    None
                };
                if let Some(hit) = hit {
                    tally.excused += 1;
                    tally.used.insert(hit);
                } else {
                    let name = CLASSES
                        .iter()
                        .find(|(c, _)| *c == class)
                        .map(|(_, name)| *name)
                        .unwrap_or_default();
                    // У «строже» — текст нашей находки: класс расхождения без чтения файла.
                    let text = match (class, mine) {
                        (Class::Stricter, Some((failed, _))) => failed
                            .get(id)
                            .map(|text| format!(" — {text}"))
                            .unwrap_or_default(),
                        _ => String::new(),
                    };
                    tally.mismatches.push(format!(
                        "{} {} {}: {name}{text}",
                        input.label,
                        part.name,
                        tail(id)
                    ));
                }
            }
        }
    }
}

fn print(title: &str, tally: &Tally) {
    println!("## {title}");
    let mut header = String::from("правило");
    for (_, name) in CLASSES {
        header.push('\t');
        header.push_str(name);
    }
    println!("{header}");
    let mut totals: BTreeMap<Class, usize> = BTreeMap::new();
    for (rule, counts) in &tally.by_rule {
        let mut line = (*rule).to_owned();
        for (class, _) in CLASSES {
            let count = counts.get(&class).copied().unwrap_or(0);
            *totals.entry(class).or_default() += count;
            line.push_str(&format!("\t{count}"));
        }
        println!("{line}");
    }
    let mut line = String::from("итого");
    for (class, _) in CLASSES {
        line.push_str(&format!("\t{}", totals.get(&class).copied().unwrap_or(0)));
    }
    println!("{line}");
    println!(
        "расхождений с воротами: {}; по исключениям: {}; нарушений у -pass-: {}; сбоев вызова veraPDF: {}",
        tally.mismatches.len(),
        tally.excused,
        tally.pass_failures.len(),
        tally.failed_calls
    );
    for line in tally
        .mismatches
        .iter()
        .chain(&tally.pass_failures)
        .chain(&tally.failed)
    {
        println!("  {line}");
    }
    println!(
        "своё правило, по стандарту (вне ворот): {}",
        tally.standard.len()
    );
    for line in &tally.standard {
        println!("  {line}");
    }
}

/// `*.pdf` под `dir` рекурсивно, по порядку путей.
fn pdfs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            pdfs(&path, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
}

fn exceptions(path: Option<&String>) -> BTreeSet<(String, u8, String)> {
    let Some(path) = path else {
        return BTreeSet::new();
    };
    let text = std::fs::read_to_string(path).expect("файл исключений");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            assert!(
                cols.len() >= 3,
                "исключение: путь, часть, правило, Т — {line}"
            );
            let number = cols[1].parse().expect("часть 1–3");
            (cols[0].to_owned(), number, cols[2].to_owned())
        })
        .collect()
}

fn verapdf_mode(vera: &VeraPdf, work: &Path, root: &Path, flags: &Flags) -> bool {
    let excused = exceptions(flags.get("--exceptions"));
    let mut used = BTreeSet::new();
    // S1-86, step 5: the A and U set — `PDF_A-2a` serves 2a and 3a, `PDF_A-2u` 2u and 3u, as
    // `PDF_A-2b` serves 3b; a root without a folder skips it.
    let plan: [(&str, &[Flavour], bool); 7] = [
        ("PDF_A-1b", &[Flavour::A1b], true),
        ("PDF_A-2b", &[Flavour::A2b, Flavour::A3b], true),
        ("PDF_A-3b", &[Flavour::A3b], true),
        ("Isartor test files", &[Flavour::A1b], false),
        ("PDF_A-1a", &[Flavour::A1a], true),
        ("PDF_A-2a", &[Flavour::A2a, Flavour::A3a], true),
        ("PDF_A-2u", &[Flavour::A2u, Flavour::A3u], true),
    ];
    let mut gate = true;
    for (folder, flavours, gated) in plan {
        let mut files = Vec::new();
        pdfs(&root.join(folder), &mut files);
        if files.is_empty() {
            println!("## {folder}: файлов нет");
            continue;
        }
        for &flavour in flavours {
            let inputs: Vec<Input> = files
                .iter()
                .map(|path| Input {
                    label: path
                        .strip_prefix(root)
                        .unwrap_or(path)
                        .to_string_lossy()
                        .into_owned(),
                    bytes: std::fs::read(path).expect("файл набора"),
                    flavour,
                    gated,
                    native: folder.strip_prefix("PDF_A-").is_none_or(|rest| {
                        rest.as_bytes().first() == Some(&(b'0' + number(flavour)))
                    }),
                })
                .collect();
            let mut tally = Tally::default();
            compare(
                vera,
                work,
                flavour,
                &inputs,
                &flags.landings(),
                &excused,
                &mut tally,
            );
            print(
                &format!(
                    "{folder}, {} ({} файлов{})",
                    flavour.arg(),
                    inputs.len(),
                    if gated { "" } else { ", без ворот" }
                ),
                &tally,
            );
            used.extend(tally.used.iter().cloned());
            gate &= !gated
                || (tally.mismatches.is_empty()
                    && tally.pass_failures.is_empty()
                    && tally.failed_calls == 0);
        }
    }
    let extra: Vec<_> = excused.difference(&used).collect();
    for (path, number, rule) in &extra {
        println!("лишнее исключение: {path} ч.{number} {rule}");
    }
    gate &= extra.is_empty();
    println!(
        "ворота набора veraPDF: {}",
        if gate {
            "пройдены"
        } else {
            "не пройдены"
        }
    );
    gate
}

fn corpus_mode(vera: &VeraPdf, work: &Path, list: &Path, flags: &Flags) {
    let forced = flags
        .get("--part")
        .map(|arg| flavour(arg).expect("--part 1b|2b|3b|1a|2a|2u|3a|3u"));
    let force = flags.get("--force-part").is_some();
    assert!(!force || forced.is_some(), "--force-part needs --part");
    let tagged = flags.get("--tagged").is_some();
    let wanted: Vec<String> = flags
        .get("--sets")
        .map(|sets| sets.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["pub".into(), "web".into(), "prod".into()]);
    let text = std::fs::read_to_string(list).expect("sets.tsv");
    let mut groups: BTreeMap<(String, u8), Vec<Input>> = BTreeMap::new();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let mut untagged: BTreeMap<String, usize> = BTreeMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let [set, label, path, _sha, claimed, _level] = cols[..] else {
            panic!("sets.tsv: шесть столбцов");
        };
        if !wanted.iter().any(|want| want == set) {
            continue;
        }
        let claim = if force { None } else { flavour(claimed) };
        let Some(flavour) = claim.or(forced) else {
            *skipped.entry(set.to_owned()).or_default() += 1;
            continue;
        };
        let Ok(bytes) = std::fs::read(path) else {
            *skipped.entry(set.to_owned()).or_default() += 1;
            continue;
        };
        if tagged && !has_tree(&bytes) {
            *untagged.entry(set.to_owned()).or_default() += 1;
            continue;
        }
        groups
            .entry((set.to_owned(), number(flavour)))
            .or_default()
            .push(Input {
                label: label.to_owned(),
                bytes,
                flavour,
                gated: true,
                // The part is the claim of the file (`--part` without a claim or with `--force-part`).
                native: !force,
            });
    }
    for (set, count) in &skipped {
        println!("{set}: без заявки и без --part (или нет на диске) — {count}");
    }
    for (set, count) in &untagged {
        println!("{set}: --tagged, no /StructTreeRoot in the catalog — {count}");
    }
    let landings = flags.landings();
    for ((set, _), inputs) in &groups {
        let flavour = inputs[0].flavour;
        let mut tally = Tally::default();
        compare(
            vera,
            work,
            flavour,
            inputs,
            &landings,
            &BTreeSet::new(),
            &mut tally,
        );
        print(
            &format!("{set}, {} ({} файлов)", flavour.arg(), inputs.len()),
            &tally,
        );
        coverage(flavour, inputs, &landings);
    }
}

/// The catalog of the file has `/StructTreeRoot` (`--tagged`); a file that does not open
/// counts as untagged.
fn has_tree(bytes: &[u8]) -> bool {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default())
        .is_ok_and(|doc| doc.catalog().get(b"StructTreeRoot").is_some())
}

/// Охват группы корпуса (бриф П2а, проверка 5; П2б-1, проверка 4): числа файлов с нашими
/// нарушениями по правилам посадок `--landings` (кроме П1), с заметками по коду, с потоками
/// метаданных вне каталога, с описаниями расширений, с вложенными PDF и с оборванным
/// обходом стенда.
fn coverage(flavour: Flavour, inputs: &[Input], landings: &[String]) {
    let part = part_of(flavour);
    let p2a: BTreeSet<&str> = RULES
        .iter()
        .filter(|entry| entry.landing != "P1" && landings.iter().any(|l| l == entry.landing))
        .map(|entry| entry.rule.id)
        .collect();
    let named = landings
        .iter()
        .filter(|landing| *landing != "P1")
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    let schemas = inputs
        .iter()
        .filter(|input| {
            input
                .bytes
                .windows(EXTENSION.len())
                .any(|window| window == EXTENSION)
        })
        .count();
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    // S1-86, K4: files meeting the part, files meeting its level rules (no error finding and
    // nothing unchecked among the rules of landing S1-86), the level rules left unchecked.
    let level: BTreeSet<&str> = RULES
        .iter()
        .filter(|entry| entry.landing == "S1-86" && entry.rule.clause(part).is_some())
        .map(|entry| entry.rule.id)
        .collect();
    let (mut conforming, mut level_met) = (0usize, 0usize);
    let mut level_cut = Vec::new();
    let mut violated: BTreeMap<&str, usize> = BTreeMap::new();
    let mut notes: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut outside, mut embedded, mut cut, mut unopened) = (0usize, 0usize, 0usize, 0usize);
    for input in inputs {
        if let Ok(report) = check_bytes(Bytes::from(input.bytes.clone()), &options) {
            let rules: BTreeSet<&str> = report
                .findings
                .iter()
                .map(|found| found.rule)
                .filter(|rule| p2a.contains(rule))
                .collect();
            for rule in rules {
                *violated.entry(tail(rule)).or_default() += 1;
            }
            conforming += usize::from(report.verdict == Verdict::Conforms);
            let failed = report
                .findings
                .iter()
                .any(|found| found.level == Level::Error && level.contains(found.rule));
            let open: Vec<_> = report
                .unchecked
                .iter()
                .filter(|item| level.contains(item.rule))
                .collect();
            level_met += usize::from(!failed && open.is_empty());
            if let Some(first) = open.first() {
                level_cut.push(format!(
                    "{} {} ({} level rules): {}",
                    input.label,
                    tail(first.rule),
                    open.len(),
                    first.reason
                ));
            }
            let codes: BTreeSet<&str> = report.notes.iter().map(|note| note.code).collect();
            for code in codes {
                *notes.entry(code).or_default() += 1;
            }
        }
        match Document::open(Bytes::from(input.bytes.clone()), &Limits::default()) {
            Ok(doc) => {
                let found = reach(&doc);
                outside += usize::from(found.outside);
                embedded += usize::from(found.embedded_pdf);
                cut += usize::from(found.cut);
            }
            Err(_) => unopened += 1,
        }
    }
    let list = |counts: &BTreeMap<&str, usize>| {
        if counts.is_empty() {
            return "—".to_owned();
        }
        counts
            .iter()
            .map(|(key, count)| format!("{key} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!(
        "охват {named}: файлов с нарушениями по правилам: {}",
        list(&violated)
    );
    println!(
        "levels: {} of {}: conform {conforming}, meet the level rules {level_met}, level rules unchecked {}",
        part.name,
        inputs.len(),
        level_cut.len()
    );
    for line in &level_cut {
        println!("  level rules unchecked: {line}");
    }
    println!(
        "охват {named}: с заметками: {}; с потоками метаданных вне каталога {outside}; с описаниями расширений (по сырым байтам) {schemas}; с вложенными PDF {embedded}; обход стенда оборван {cut}; не открыто {unopened}",
        list(&notes)
    );
}

/// URI контейнера описаний расширений (ISO 19005-2, 6.6.2.3.3) — признак по сырым байтам
/// (сжатые пакеты не видны).
const EXTENSION: &[u8] = b"http://www.aiim.org/pdfa/ns/extension/";

/// Обход стенда, независимый от `check`: достижимое от трейлера по ссылкам, до
/// `REACH_OBJECTS` объектов (сверх — `cut`).
#[derive(Default)]
struct Reach {
    /// Поток-значение `/Metadata` словаря, кроме потока каталога.
    outside: bool,
    /// Поток словаря `/EF`, в первых `PDF_PROBE` байтах распаковки которого есть `%PDF-`.
    embedded_pdf: bool,
    cut: bool,
}

const REACH_OBJECTS: usize = 1_000_000;
const PDF_PROBE: usize = 1024;

fn reach(doc: &Document) -> Reach {
    let mut found = Reach::default();
    let Some(file) = doc.store().file() else {
        found.cut = true;
        return found;
    };
    let catalog_metadata = match doc.catalog().get(b"Metadata") {
        Some(Object::Ref(id)) => Some(*id),
        _ => None,
    };
    let mut work = Work::new(64 << 20);
    let mut queue: Vec<ObjId> = Vec::new();
    let mut seen = BTreeSet::new();
    let trailer = Object::Dict(file.trailer().clone());
    let mut visit = |root: &Object, queue: &mut Vec<ObjId>, found: &mut Reach| {
        let mut stack = vec![root];
        while let Some(object) = stack.pop() {
            match object {
                Object::Ref(id) => queue.push(*id),
                Object::Array(items) => stack.extend(items.iter()),
                Object::Dict(dict) => {
                    if let Some(Object::Ref(id)) = dict.get(b"Metadata")
                        && Some(*id) != catalog_metadata
                        && stream_of(doc, *id).is_some()
                    {
                        found.outside = true;
                    }
                    if embedded_pdf(doc, dict.get(b"EF"), &mut work) {
                        found.embedded_pdf = true;
                    }
                    stack.extend(dict.iter().map(|(_, value)| value));
                }
                _ => {}
            }
        }
    };
    visit(&trailer, &mut queue, &mut found);
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > REACH_OBJECTS {
            found.cut = true;
            break;
        }
        match doc.get(id) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Object(object) => visit(object, &mut queue, &mut found),
                Body::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        visit(value, &mut queue, &mut found);
                    }
                }
            },
            Ok(None) => {}
            Err(_) => found.cut = true,
        }
    }
    found
}

/// Поток косвенного объекта `id`, иначе `None`.
fn stream_of(doc: &Document, id: ObjId) -> Option<ifpdf_cos::Stream> {
    match &doc.get(id).ok()??.body {
        Body::Stream(stream) => Some(stream.clone()),
        Body::Object(_) => None,
    }
}

/// Значение `/EF` (словарь или ссылка на него): есть поток, в первых `PDF_PROBE` байтах
/// распаковки которого — `%PDF-`.
fn embedded_pdf(doc: &Document, ef: Option<&Object>, work: &mut Work) -> bool {
    let parsed;
    let ef = match ef {
        Some(Object::Dict(ef)) => ef,
        Some(Object::Ref(id)) => match doc.get(*id) {
            Ok(Some(got)) => {
                parsed = got;
                match &parsed.body {
                    Body::Object(Object::Dict(ef)) => ef,
                    _ => return false,
                }
            }
            _ => return false,
        },
        _ => return false,
    };
    ef.iter().any(|(_, value)| {
        let Object::Ref(id) = value else {
            return false;
        };
        let Some(stream) = stream_of(doc, *id) else {
            return false;
        };
        let mut head = Vec::new();
        let _ = doc.decode(&stream, PDF_PROBE, work, |chunk| {
            let room = PDF_PROBE.saturating_sub(head.len());
            head.extend_from_slice(chunk.get(..room).unwrap_or(chunk));
        });
        head.windows(5).any(|window| window == b"%PDF-")
    })
}

/// Время открытия и `check` одного файла (откат 2 П1: байтовые правила на 100 МБ). Без
/// veraPDF; при недостижимых телах словарный проход дешёв, и время `check` — верхняя оценка
/// байтовых правил.
fn time_mode(path: &Path, flags: &Flags) {
    let part = part_of(
        flags
            .get("--part")
            .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
            .unwrap_or(Flavour::A2b),
    );
    let bytes = Bytes::from(std::fs::read(path).expect("файл"));
    let size = bytes.len();
    let start = Instant::now();
    let doc = Document::open(bytes, &Limits::default()).expect("открывается");
    let opened = start.elapsed().as_secs_f64();
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let start = Instant::now();
    let report = ifpdf_pdfa::check(&doc, &options).expect("проверка");
    let checked = start.elapsed().as_secs_f64();
    println!(
        "{} МБ, {}: открытие {opened:.3} с, check {checked:.3} с; находок {}, не проверено {}",
        size / 1_000_000,
        part.name,
        report.findings.len(),
        report.unchecked.len()
    );
}

/// Время `check` на корпусе (бриф, «Общие проверки»): медиана и худший файл по
/// `sets.tsv`, без veraPDF. В вывод идут набор и размер худшего файла, имён нет.
fn times_mode(list: &Path, flags: &Flags) {
    let part = part_of(
        flags
            .get("--part")
            .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
            .unwrap_or(Flavour::A2b),
    );
    let wanted: Vec<String> = flags
        .get("--sets")
        .map(|sets| sets.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["pub".into(), "web".into(), "prod".into()]);
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let text = std::fs::read_to_string(list).expect("sets.tsv");
    // (check, открытие, набор, размер, не проверено)
    let mut times: Vec<(f64, f64, String, usize, usize)> = Vec::new();
    let (mut unread, mut unopened, mut failed) = (0usize, 0usize, 0usize);
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let [set, _label, path, ..] = cols[..] else {
            panic!("sets.tsv: шесть столбцов");
        };
        if !wanted.iter().any(|want| want == set) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            unread += 1;
            continue;
        };
        let size = bytes.len();
        let start = Instant::now();
        let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
            unopened += 1;
            continue;
        };
        let opened = start.elapsed().as_secs_f64();
        let start = Instant::now();
        let Ok(report) = ifpdf_pdfa::check(&doc, &options) else {
            failed += 1;
            continue;
        };
        let checked = start.elapsed().as_secs_f64();
        times.push((
            checked,
            opened,
            set.to_owned(),
            size,
            report.unchecked.len(),
        ));
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!(
        "{}: файлов {}, не прочитано {unread}, не открыто {unopened}, check с ошибкой {failed}",
        part.name,
        times.len()
    );
    let Some(worst) = times.last() else {
        return;
    };
    let median = times[times.len() / 2].0;
    let total: f64 = times.iter().map(|time| time.0).sum();
    println!(
        "check: медиана {median:.4} с, худший {:.3} с (набор {}, {:.1} МБ, открытие {:.3} с, не проверено {}), сумма {total:.3} с",
        worst.0,
        worst.2,
        worst.3 as f64 / 1e6,
        worst.1,
        worst.4
    );
    for (checked, opened, set, size, _) in times.iter().rev().take(5) {
        println!(
            "  {checked:.3} с — {set}, {:.1} МБ, открытие {opened:.3} с",
            *size as f64 / 1e6
        );
    }
}

/// Проход содержимого против базы по страницам корпуса (бриф П3а-1а и П3а-1б, проверка 5):
/// проход — перепись с приёмником, перечень, распаковка, записи с фактами, Т27, имена Т53;
/// база — перепись без приёмника и `each_operator` по тем же потокам. Лучшее из трёх по
/// каждой доле; в счёт медианы — страницы, где перепись без приёмника не меньше 1 мс.
/// Правила П3а-1б (`graphics`) и П3а-2 (`color`) — на файл; их суммы против суммы прохода
/// по всем страницам (порог 5 % у каждой). Имён в выводе нет.
fn content_times_mode(list: &Path, flags: &Flags) {
    let part = flags
        .get("--part")
        .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
        .unwrap_or(Flavour::A2b);
    let wanted: Vec<String> = flags
        .get("--sets")
        .map(|sets| sets.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["pub".into(), "web".into(), "prod".into()]);
    let text = std::fs::read_to_string(list).expect("sets.tsv");
    let (mut files, mut unopened, mut pages) = (0usize, 0usize, 0usize);
    let mut ratios: Vec<f64> = Vec::new();
    // Доли по страницам в счёте: перепись с приёмником, перечень, распаковка, записи, Т27,
    // имена Т53, перепись без приёмника, записи базы.
    let mut sums = [Duration::ZERO; 8];
    // Проход по всем страницам, правила П3а-1б и П3а-2 по всем файлам.
    let (mut pass_total, mut graphics_total, mut color_total) =
        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    // Per file: the font judges and the pass over all pages (S1-60-P3b, K5).
    let (mut fonts_files, mut pass_files): (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let [set, _label, path, ..] = cols[..] else {
            panic!("sets.tsv: шесть столбцов");
        };
        if !wanted.iter().any(|want| want == set) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            unopened += 1;
            continue;
        };
        let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
            unopened += 1;
            continue;
        };
        files += 1;
        let times = ifpdf_pdfa::content_times(&doc, part_of(part));
        graphics_total += times.graphics;
        color_total += times.color;
        fonts_files.push(times.fonts.as_secs_f64());
        pass_files.push(
            times
                .pages
                .iter()
                .map(|time| time.ours().as_secs_f64())
                .sum(),
        );
        for time in times.pages {
            pages += 1;
            pass_total += time.ours();
            if time.base_census < Duration::from_millis(1) {
                continue;
            }
            ratios.push(time.ours().as_secs_f64() / time.base().as_secs_f64());
            for (sum, share) in sums.iter_mut().zip([
                time.census,
                time.list,
                time.unpack,
                time.lex,
                time.t27,
                time.names,
                time.base_census,
                time.base_ops,
            ]) {
                *sum += share;
            }
        }
    }
    ratios.sort_by(f64::total_cmp);
    println!(
        "{}: файлов {files}, не открыто {unopened}, страниц {pages}, в счёте (перепись ≥ 1 мс) {}",
        part.arg(),
        ratios.len()
    );
    let Some(&worst) = ratios.last() else {
        return;
    };
    let at = |q: f64| ratios[((ratios.len() - 1) as f64 * q) as usize];
    println!(
        "отношение проход / база: медиана {:.3}, 90 % {:.3}, худшее {worst:.3} (порог медианы 1,5)",
        at(0.5),
        at(0.9)
    );
    let [
        census,
        listed,
        unpack,
        lex,
        t27,
        names,
        base_census,
        base_ops,
    ] = sums.map(|d| d.as_secs_f64());
    println!(
        "сумма, с: перепись с приёмником {census:.3} (приёмник {:.3}), перечень {listed:.3}, распаковка {unpack:.3}, записи {lex:.3}, Т27 {t27:.3}, имена Т53 {names:.3}; база: перепись {base_census:.3}, записи {base_ops:.3}",
        census - base_census
    );
    let (pass_total, graphics_total, color_total) = (
        pass_total.as_secs_f64(),
        graphics_total.as_secs_f64(),
        color_total.as_secs_f64(),
    );
    let share = |part: f64| {
        if pass_total > 0.0 {
            part / pass_total * 100.0
        } else {
            0.0
        }
    };
    println!(
        "все страницы, с: проход {pass_total:.3}, правила П3а-1б (graphics) {graphics_total:.3} — {:.2} % прохода, правила П3а-2 (color) {color_total:.3} — {:.2} % прохода (порог 5 %)",
        share(graphics_total),
        share(color_total)
    );
    let median = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied().unwrap_or(0.0)
    };
    let fonts_sum: f64 = fonts_files.iter().sum();
    let (fonts_median, pass_median) = (median(&mut fonts_files), median(&mut pass_files));
    println!(
        "font judges (fonts) per file, s: median {fonts_median:.5}, pass median {pass_median:.5} ({}), worst {:.4}, sum {fonts_sum:.3}",
        if fonts_median <= pass_median {
            "gate passed"
        } else {
            "gate missed"
        },
        fonts_files.last().copied().unwrap_or(0.0)
    );
}

/// Наш отчёт по одному файлу: находки (правило, место, текст) и «не проверено» — для
/// разбора расхождений без чтения файла глазами.
fn report_mode(path: &Path, flags: &Flags) {
    let part = part_of(
        flags
            .get("--part")
            .map(|arg| flavour(arg).expect("--part 1b|2b|3b"))
            .unwrap_or(Flavour::A2b),
    );
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    match check_bytes(Bytes::from(std::fs::read(path).expect("файл")), &options) {
        Ok(report) => {
            for found in &report.findings {
                println!("{}\t{:?}\t{}", found.rule, found.place, found.text);
            }
            for item in &report.unchecked {
                println!("{}\tне проверено\t{}", item.rule, item.reason);
            }
        }
        Err(error) => println!("ошибка\t{error}"),
    }
}

/// Флаги `--ключ значение`.
struct Flags(BTreeMap<String, String>);

/// Flags without a value (S1-86, step 5): `--force-part` — the `--part` value overrides the
/// file's claim in `corpus`; `--tagged` — `corpus` takes only files whose catalog has
/// `/StructTreeRoot`.
const SWITCHES: [&str; 2] = ["--force-part", "--tagged"];

impl Flags {
    fn parse(args: &[String]) -> Flags {
        let mut map = BTreeMap::new();
        let mut iter = args.iter();
        while let Some(key) = iter.next() {
            assert!(key.starts_with("--"), "лишний аргумент {key}");
            if SWITCHES.contains(&key.as_str()) {
                map.insert(key.clone(), String::new());
                continue;
            }
            let value = iter.next().unwrap_or_else(|| panic!("{key} без значения"));
            map.insert(key.clone(), value.clone());
        }
        Flags(map)
    }

    fn get(&self, key: &str) -> Option<&String> {
        self.0.get(key)
    }

    fn landings(&self) -> Vec<String> {
        self.get("--landings")
            .map(|list| list.split(',').map(str::to_owned).collect())
            .unwrap_or_else(|| vec!["P1".to_owned()])
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(mode), Some(target)) = (args.first(), args.get(1)) else {
        eprintln!("pdfa_stand verapdf <корень набора> | corpus <sets.tsv> | time <файл> [флаги]");
        return ExitCode::from(2);
    };
    let flags = Flags::parse(&args[2..]);
    // Метка посадки без единого правила — отказ: иначе `P2a` латиницей даёт пустую сверку.
    for landing in flags.landings() {
        if !ifpdf_pdfa::RULES
            .iter()
            .any(|entry| entry.landing == landing)
        {
            eprintln!("посадки «{landing}» нет в таблице правил (--landings)");
            return ExitCode::from(2);
        }
    }
    if mode == "time" {
        time_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    if mode == "times" {
        times_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    if mode == "content-times" {
        content_times_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    if mode == "report" {
        report_mode(Path::new(target), &flags);
        return ExitCode::SUCCESS;
    }
    let work = std::env::temp_dir().join(format!("pdfa-stand-{}", std::process::id()));
    std::fs::create_dir_all(&work).expect("временная папка");
    // Пояс veraPDF — UTC той же функцией, что в тесте (бриф П2б-1, «Как», п. 8).
    let Some(vera) = verapdf::verapdf_utc(&work.join("vera")) else {
        std::fs::remove_dir_all(&work).ok();
        eprintln!("нужна PDFE_VERAPDF");
        return ExitCode::from(2);
    };
    let ok = match mode.as_str() {
        "verapdf" => verapdf_mode(&vera, &work, Path::new(target), &flags),
        "corpus" => {
            corpus_mode(&vera, &work, Path::new(target), &flags);
            true
        }
        "convert" => convert::convert_mode(&vera, &work, Path::new(target), &flags),
        other => {
            eprintln!("mode {other}: verapdf, corpus or convert");
            false
        }
    };
    std::fs::remove_dir_all(&work).ok();
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
