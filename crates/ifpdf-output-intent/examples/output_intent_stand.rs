//! Стенд S1-45 (бриф, В): правка API `edit` на корпусе (S1-46, Р3 — поля явные).
//!
//! Запуск (release, по одному процессу):
//! `cargo run --release -p ifpdf-output-intent --example output_intent_stand -- <выход.jsonl>
//! <набор>:<папка|список> [...]`. Папка — все `*.pdf` по порядку путей, список — путь в
//! строке. Строка выхода на файл; файлы, уже записанные в выход, пропускаются.
//!
//! На файл: контрольная запись без правки (`SaveOptions::default()`); прогоны `replace` с
//! `FOGRA39` (встроенный профиль CMYK, строки реестра ICC), `remove` всех, `if_missing` с
//! `FOGRA39`; у файлов с намерениями ещё `replace` тем же профилем и теми же строками
//! первого намерения (`same`). У прогона: исход, коды предупреждений, `compare::compare`
//! по Р11, заголовок выхода равен контрольному, `ifpdf_info::output_intents` выхода равен
//! данным правки, выход равен
//! входу при `kept`/`no_match`. `--write <папка> <pdf>…` — файлы внешних сверок (Б3):
//! контрольная запись и `replace` с `FOGRA39`. Набор `prod` — в выход только метка (имя файла без
//! расширения: `bN-NN`, `prod-N`), коды и числа: ни строк из файла, ни текстов ошибок.
use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ifpdf_cos::testing::compare;
use ifpdf_cos::{Body, File, Object};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
use ifpdf_output_intent::{Change, Info, Intent, Options, edit};
use serde_json::{Value, json};

/// Текст условия `FOGRA39` реестра ICC (https://registry.color.org/cmyk-registry/fogra39).
const FOGRA39_CONDITION: &str = "ISO 12647-2:2004 / Amd 1, Offset commercial and specialty \
                                 printing according to ISO 12647-2, paper type 1 or 2 (gloss \
                                 or matte coated offset, 115 g/m2), screen frequency 60/cm";

/// `GTS_PDFX` `FOGRA39`: встроенный профиль CMYK, строки реестра ICC, `/Info` — описание.
fn fogra39() -> Intent<'static> {
    Intent {
        subtype: b"GTS_PDFX".to_vec(),
        profile: Some(ifpdf_color::builtin_cmyk_profile()),
        condition_identifier: "FOGRA39".to_string(),
        condition: Some(FOGRA39_CONDITION.to_string()),
        registry_name: Some("http://www.color.org".to_string()),
        info: Info::Description,
    }
}

fn options(change: Change) -> Options {
    Options { change }
}

fn files(spec: &str) -> (String, Option<PathBuf>, Vec<PathBuf>) {
    let (label, path) = spec.split_once(':').expect("набор:путь");
    let path = PathBuf::from(path);
    if path.is_dir() {
        let mut out = Vec::new();
        let mut stack = vec![path.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("папка") {
                let entry = entry.expect("запись");
                let item = entry.path();
                if item.is_dir() {
                    stack.push(item);
                } else if item
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
                {
                    out.push(item);
                }
            }
        }
        out.sort();
        return (label.to_string(), Some(path), out);
    }
    let list = std::fs::read_to_string(&path).expect("список");
    let out = list
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(PathBuf::from)
        .collect();
    (label.to_string(), None, out)
}

fn ident(label: &str, root: Option<&Path>, path: &Path) -> String {
    if label == "prod" {
        return path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    match root {
        Some(root) => path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

fn header(bytes: &[u8]) -> String {
    let line = bytes
        .split(|&b| b == b'\n' || b == b'\r')
        .next()
        .unwrap_or(&[]);
    String::from_utf8_lossy(&line[..line.len().min(16)]).into_owned()
}

/// Строка текстового ключа словаря: нет или не строка — `None`.
fn text_of(doc: &Document, dict: &ifpdf_model::Dict, key: &[u8]) -> Option<String> {
    let object = match dict.get(key) {
        Some(Object::Ref(id)) => match &doc.get(*id).ok().flatten()?.body {
            Body::Object(object) => object.clone(),
            _ => return None,
        },
        Some(object) => object.clone(),
        None => return None,
    };
    match object {
        Object::Str(bytes) => Some(ifpdf_info::text(&bytes)),
        _ => None,
    }
}

/// Строки и профиль первого намерения: тот же `/S`, те же строки, те же байты профиля.
struct Same {
    subtype: Vec<u8>,
    profile: Option<Vec<u8>>,
    identifier: Option<String>,
    condition: Option<String>,
    registry_name: Option<String>,
    info: Option<String>,
}

fn same_intent(doc: &Document) -> Option<Same> {
    let intents = doc.output_intents().ok()?.value;
    let first = intents.first()?;
    let dict = first.value.dict()?;
    let subtype = first.subtype.as_ref()?;
    let profile = match first.profile {
        Some(id) => {
            let parsed = doc.get(id).ok()??;
            let Body::Stream(stream) = &parsed.body else {
                return None;
            };
            let mut bytes = Vec::new();
            let mut work = Work::new(64 << 20);
            doc.decode(stream, 64 << 20, &mut work, |chunk| {
                bytes.extend_from_slice(chunk)
            })
            .ok()?;
            Some(bytes)
        }
        None => None,
    };
    Some(Same {
        subtype: subtype.as_bytes().to_vec(),
        profile,
        identifier: text_of(doc, dict, b"OutputConditionIdentifier"),
        condition: text_of(doc, dict, b"OutputCondition"),
        registry_name: text_of(doc, dict, b"RegistryName"),
        info: text_of(doc, dict, b"Info"),
    })
}

/// Прогон правки и проверки выхода.
fn run(input: &[u8], options: &Options, control: Option<&str>, private: bool) -> Value {
    let start = Instant::now();
    let edited = match edit(input.to_vec(), options) {
        Ok(edited) => edited,
        Err(error) => {
            return json!({ "status": error.code, "time": start.elapsed().as_secs_f64() });
        }
    };
    let elapsed = start.elapsed().as_secs_f64();
    let mut codes: Vec<String> = edited
        .warnings
        .iter()
        .map(|(code, _)| code.to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    codes.sort();
    let data = serde_json::to_value(&edited.data).expect("данные");
    let action = data["action"].clone();
    let unchanged = matches!(action.as_str(), Some("kept" | "no_match"));
    let mut out = json!({
        "status": "ok",
        "action": action,
        "profile": data["profile"],
        "removed": data["removed"],
        "warnings": codes,
        "time": elapsed,
    });
    if unchanged {
        out["input_bytes"] = json!(edited.bytes[..] == *input);
        return out;
    }
    let source = File::open(Bytes::from(input.to_vec()), &Limits::default());
    let output = File::open(edited.bytes.clone(), &Limits::default());
    out["compare"] = match (&source, &output) {
        (Ok(source), Ok(output)) => {
            match compare::compare(edited.doc.store(), output, &compare::linearization(source)) {
                Ok(_) => json!("ok"),
                Err(text) if private => json!(format!("err {}", text.len())),
                Err(text) => json!(format!("err: {text}")),
            }
        }
        (_, Err(error)) => json!(format!("выход не открывается: {}", error.code())),
        (Err(error), _) => json!(format!("вход: {}", error.code())),
    };
    out["header"] = json!(control.is_some_and(|control| header(&edited.bytes) == control));
    let back = Document::open(edited.bytes.clone(), &Limits::default());
    out["info"] = match back {
        Ok(back) => match ifpdf_info::output_intents(&back) {
            Ok((intents, _)) => {
                json!(serde_json::to_value(&intents).expect("данные") == data["output_intents"])
            }
            Err(error) => json!(error.code()),
        },
        Err(error) => json!(error.code()),
    };
    out
}

fn one(path: &Path, private: bool) -> Value {
    let input = match std::fs::read(path) {
        Ok(input) => input,
        Err(_) => return json!({ "open": "read" }),
    };
    let mut rec = json!({ "bytes": input.len() });
    let doc = match Document::open(Bytes::from(input.clone()), &Limits::default()) {
        Ok(doc) => doc,
        Err(error) => {
            rec["open"] = json!(error.code());
            return rec;
        }
    };
    rec["open"] = json!("ok");
    rec["intents"] = match doc.output_intents() {
        Ok(read) => json!(read.value.len()),
        Err(error) => json!(error.code()),
    };
    let control = match doc.save(&SaveOptions::default()) {
        Ok(saved) => Some(header(&saved.bytes)),
        Err(error) => {
            rec["control"] = json!(error.code());
            None
        }
    };
    if !private {
        rec["control_header"] = json!(control);
    }
    let same = same_intent(&doc);
    drop(doc);
    let mut runs = serde_json::Map::new();
    for (name, change) in [
        ("replace", Change::Replace(fogra39())),
        ("remove", Change::Remove(None)),
        ("if_missing", Change::IfMissing(fogra39())),
    ] {
        runs.insert(
            name.into(),
            run(&input, &options(change), control.as_deref(), private),
        );
    }
    if let Some(same) = same {
        // Без профиля условие — из реестра: нужны идентификатор и реестр.
        let out = match (&same.identifier, &same.profile, &same.registry_name) {
            (None, None, _) | (_, None, None) => json!({ "status": "ticket.invalid" }),
            (identifier, profile, _) => {
                let intent = Intent {
                    subtype: same.subtype.clone(),
                    profile: profile.as_deref(),
                    condition_identifier: identifier.clone().unwrap_or_else(|| "Custom".into()),
                    condition: same.condition.clone(),
                    registry_name: same.registry_name.clone(),
                    info: Info::Text(same.info.clone()),
                };
                run(
                    &input,
                    &options(Change::Replace(intent)),
                    control.as_deref(),
                    private,
                )
            }
        };
        runs.insert("same".into(), out);
    }
    rec["runs"] = Value::Object(runs);
    rec
}

/// Внешние сверки (Б3): `<stem>.control.pdf` — запись без правки, `<stem>.fogra39.pdf` —
/// `replace` с `FOGRA39`.
fn write(dir: &Path, inputs: &[String]) {
    for input in inputs {
        let path = Path::new(input);
        let stem = path
            .file_stem()
            .expect("имя")
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(path).expect("вход");
        let doc = Document::open(Bytes::from(bytes.clone()), &Limits::default()).expect("открытие");
        let control = doc.save(&SaveOptions::default()).expect("запись");
        std::fs::write(dir.join(format!("{stem}.control.pdf")), &control.bytes[..]).expect("выход");
        let edited = edit(bytes, &options(Change::Replace(fogra39()))).expect("правка");
        std::fs::write(dir.join(format!("{stem}.fogra39.pdf")), &edited.bytes[..]).expect("выход");
        println!(
            "{stem}\t{}\t{}",
            header(&control.bytes),
            header(&edited.bytes)
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some((flag, rest)) = args.split_first()
        && flag == "--write"
    {
        let (dir, inputs) = rest.split_first().expect("папка и входы");
        write(Path::new(dir), inputs);
        return;
    }
    let (out_path, specs) = args.split_first().expect("выход и наборы");
    let mut done: BTreeSet<(String, String)> = BTreeSet::new();
    if let Ok(existing) = std::fs::File::open(out_path) {
        for line in std::io::BufReader::new(existing).lines() {
            let line = line.expect("строка");
            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                done.insert((
                    value["set"].as_str().unwrap_or_default().to_string(),
                    value["id"].as_str().unwrap_or_default().to_string(),
                ));
            }
        }
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out_path)
        .expect("выход");
    for spec in specs {
        let (label, root, paths) = files(spec);
        let private = label == "prod";
        for path in paths {
            let id = ident(&label, root.as_deref(), &path);
            if done.contains(&(label.clone(), id.clone())) {
                continue;
            }
            let start = Instant::now();
            let result = std::panic::catch_unwind(|| one(&path, private));
            let mut rec = match result {
                Ok(rec) => rec,
                Err(_) => json!({ "open": "panic" }),
            };
            rec["set"] = json!(label);
            rec["id"] = json!(id);
            rec["time"] = json!(start.elapsed().as_secs_f64());
            writeln!(out, "{}", serde_json::to_string(&rec).expect("строка")).expect("запись");
            out.flush().expect("запись");
        }
    }
}
