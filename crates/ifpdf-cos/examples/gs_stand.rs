//! Стенд «Ghostscript против нас» (проверка A5 брифа S1-10).
//!
//! Запуск: `cargo run --release -p ifpdf-cos --example gs_stand -- <список> > итог.csv`.
//! Список — строки «путь» или «путь<TAB>метка»; метка пишется в CSV вместо пути.
//! Ghostscript — внешний процесс (`GS`, по умолчанию `/opt/homebrew/bin/gs`), команда
//! `gs -dSAFER -dBATCH -dNOPAUSE -sDEVICE=nullpage <файл>` без `-q`.
//! Выход — CSV по RFC 4180 в порядке входа; сводка времени `open` — в stderr.
//! Столбцы «открыт» … — чтение `Repair::off()`; столбец `Gs` — итог `Repair::gs()`
//! (S1-61): «прочитан», «открыт» или «нет», код ошибки и коды `pdf.repair_*` открытия.
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Entry, ErrorKind, File, Limits, ObjId, Repair};

#[path = "common/gs_classes.rs"]
mod gs_classes;

use gs_classes::ghostscript;

/// Бюджет распаковки одного потока.
const BUDGET: usize = 64 * 1024 * 1024;

fn main() {
    let Some(list) = std::env::args().nth(1) else {
        eprintln!("использование: gs_stand <список>");
        std::process::exit(2);
    };
    let gs = std::env::var("GS").unwrap_or_else(|_| "/opt/homebrew/bin/gs".into());
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("{list}: {error}");
            std::process::exit(2);
        }
    };
    let mut out = String::new();
    row(
        &mut out,
        &[
            "файл",
            "gs",
            "причины gs",
            "открыт",
            "прочитан",
            "код ошибки",
            "текст ошибки",
            "объект",
            "предупреждения open",
            "предупреждения get",
            "предупреждения decode",
            "decode: Limit и Unsupported",
            "Gs",
        ],
    );
    let mut total = Duration::ZERO;
    let mut slowest = (Duration::ZERO, String::new());
    for line in text.lines().filter(|line| !line.is_empty()) {
        let (path, label) = match line.split_once('\t') {
            Some((path, label)) => (path, label),
            None => (line, line),
        };
        let (class, reasons) = ghostscript(&gs, path);
        let (ours, gs_ours) = match std::fs::read(path) {
            Ok(bytes) => (
                ours(bytes.clone(), Repair::off()),
                ours(bytes, Repair::gs()),
            ),
            Err(error) => (
                Ours::failed(&error.to_string()),
                Ours::failed(&error.to_string()),
            ),
        };
        total += ours.time;
        if ours.time > slowest.0 {
            slowest = (ours.time, label.to_string());
        }
        row(
            &mut out,
            &[
                label,
                &class,
                &reasons.join(";"),
                yes(ours.opened),
                yes(ours.read),
                &ours.code,
                &ours.text,
                &ours.object,
                &join(&ours.open),
                &join(&ours.get),
                &join(&ours.decode),
                &join(&ours.other),
                &gs_ours.summary(),
            ],
        );
    }
    print!("{out}");
    eprintln!(
        "open: сумма {:.3} с, самый медленный {} — {:.3} с",
        total.as_secs_f64(),
        slowest.1,
        slowest.0.as_secs_f64()
    );
}

fn yes(value: bool) -> &'static str {
    if value { "да" } else { "нет" }
}

fn join(codes: &BTreeSet<String>) -> String {
    codes.iter().cloned().collect::<Vec<_>>().join(";")
}

/// Строка CSV по RFC 4180: поля с запятой, `;`, кавычкой или переводом строки — в
/// кавычках, кавычка удваивается; конец записи — CRLF.
fn row(out: &mut String, fields: &[&str]) {
    let quoted = fields
        .iter()
        .map(|field| {
            if field.contains([',', ';', '"', '\n', '\r']) {
                format!("\"{}\"", field.replace('"', "\"\""))
            } else {
                (*field).to_string()
            }
        })
        .collect::<Vec<_>>();
    let _ = write!(out, "{}\r\n", quoted.join(","));
}

struct Ours {
    opened: bool,
    read: bool,
    code: String,
    text: String,
    object: String,
    open: BTreeSet<String>,
    get: BTreeSet<String>,
    decode: BTreeSet<String>,
    other: BTreeSet<String>,
    time: Duration,
}

impl Ours {
    /// Итог одним полем: «прочитан», «открыт» или «нет», код ошибки, коды починки.
    fn summary(&self) -> String {
        let state = match (self.opened, self.read) {
            (_, true) => "прочитан",
            (true, false) => "открыт",
            (false, false) => "нет",
        };
        let repairs = self
            .open
            .iter()
            .filter(|code| code.starts_with("pdf.repair_"))
            .cloned()
            .collect::<Vec<_>>();
        [state.to_string(), self.code.clone(), repairs.join(";")]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn failed(text: &str) -> Self {
        Self {
            opened: false,
            read: false,
            code: "чтение файла".into(),
            text: text.into(),
            object: String::new(),
            open: BTreeSet::new(),
            get: BTreeSet::new(),
            decode: BTreeSet::new(),
            other: BTreeSet::new(),
            time: Duration::ZERO,
        }
    }
}

/// «Открыт» — `open` дал `Ok`; «прочитан» — ещё `get` каждой живой записи `Ok` и
/// `decode` каждого потока без `Malformed`. `Limit` и `Unsupported` от `decode`
/// считаются отдельно.
fn ours(bytes: Vec<u8>, repair: Repair) -> Ours {
    let started = Instant::now();
    let opened = File::open_with(Bytes::from(bytes), &Limits::default(), repair);
    let time = started.elapsed();
    let mut ours = Ours::failed("");
    ours.code.clear();
    ours.time = time;
    let file = match opened {
        Ok(file) => file,
        Err(error) => {
            ours.code = error.code().into();
            ours.text = error.message;
            ours.object = object(error.object);
            return ours;
        }
    };
    ours.opened = true;
    ours.open = file
        .warnings()
        .iter()
        .map(|warning| warning.code.to_string())
        .collect();
    let mut failure = None;
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let parsed = match file.get(id) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => {
                failure.get_or_insert(("get".into(), "живая запись без значения".into(), Some(id)));
                continue;
            }
            Err(error) => {
                failure.get_or_insert((error.code().to_string(), error.message, error.object));
                continue;
            }
        };
        ours.get.extend(
            parsed
                .warnings
                .iter()
                .map(|warning| warning.code.to_string()),
        );
        let Body::Stream(stream) = &parsed.body else {
            continue;
        };
        match file.decode(stream, BUDGET, &mut Work::new(usize::MAX), |_| {}) {
            Ok(decoded) => ours.decode.extend(
                decoded
                    .warnings
                    .iter()
                    .map(|warning| warning.code.to_string()),
            ),
            Err(error) if error.kind == ErrorKind::Malformed => {
                failure.get_or_insert((error.code().to_string(), error.message, error.object));
            }
            Err(error) => {
                ours.other
                    .insert(format!("{}: {}", error.code(), error.message));
            }
        }
    }
    match failure {
        None => ours.read = true,
        Some((code, text, id)) => {
            ours.code = code;
            ours.text = text;
            ours.object = object(id);
        }
    }
    ours
}

fn object(id: Option<ObjId>) -> String {
    id.map(|id| format!("{} {}", id.num, id.r#gen))
        .unwrap_or_default()
}
