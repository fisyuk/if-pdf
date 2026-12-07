//! Ключи аннотаций `pdfwrite` (бриф S1-57 П3, Пр7–Пр15). Ожидания — тройки «оставлена /
//! впечатана / снята» по номерам видов замеров gs (`docs/tasks/S1-57/measurements.md`
//! §1, §3, §4), кроме классов «по стандарту» (`/OC`, всплывающая, связи) — те по нашему
//! правилу (S1-57 `design.md`, «Наше правило»). Входы — модуль синтетики `pdfe-content`
//! без правки: вид N — заливка `N/64 0.5 0.25 rg`.

#[path = "../../pdfe-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

mod common;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use common::dir;
use inputs::{Doc, Input, TYPES};
use pdfe_engine_cli::{GsEnv, run};
use pdfe_model::{Body, Dict, Document, ObjId, Object};

/// Набор D: подтипы, которые gs без ключей оставляет аннотациями (§1 п. 1).
const D: [&str; 18] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Ink",
    "FileAttachment",
    "Sound",
    "Popup",
    "Movie",
    "TrapNet",
];

struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite …` в процессе; `{d}` в аргументах — папка теста.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("путь UTF-8");
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(args.iter().map(|a| OsString::from(a.replace("{d}", dir))));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("запись входа");
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn resolve(doc: &Document, object: Option<&Object>) -> Option<Object> {
    match object? {
        Object::Ref(id) => match &doc.get(*id).ok()??.body {
            Body::Object(o) => Some(o.clone()),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

fn dict(doc: &Document, object: Option<&Object>) -> Option<Dict> {
    match resolve(doc, object)? {
        Object::Dict(d) => Some(d),
        _ => None,
    }
}

/// Номер вида по заливке `N/64 0.5 0.25 rg` потока `id`.
fn view(doc: &Document, id: ObjId) -> Option<u32> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(s) = &parsed.body else {
        return None;
    };
    let text = std::str::from_utf8(s.data.as_ref()).ok()?;
    let (r, rest) = text.split_once(' ')?;
    if !rest.starts_with("0.5 0.25 rg") {
        return None;
    }
    Some((r.parse::<f64>().ok()? * 64.0).round() as u32)
}

/// Исход выхода: виды оставленных аннотаций, впечатанные виды (в `/XObject` страниц),
/// подтипы и `/Rect` аннотаций по страницам, есть ли `/AcroForm`.
#[derive(Debug, Default, PartialEq)]
struct Fate {
    kept: BTreeSet<u32>,
    stamped: BTreeSet<u32>,
    annots: Vec<(usize, String, String)>,
    acroform: bool,
}

fn fate(bytes: &[u8]) -> Fate {
    let doc = common::open(bytes);
    let mut f = Fate {
        acroform: doc.catalog().contains_key(b"AcroForm"),
        ..Fate::default()
    };
    for n in 1..=doc.page_count() {
        let page = doc.page(n).expect("страница").expect("страница");
        let items = match resolve(&doc, page.dict().get(b"Annots")) {
            Some(Object::Array(items)) => items,
            _ => Vec::new(),
        };
        for item in &items {
            let Some(a) = dict(&doc, Some(item)) else {
                continue;
            };
            let subtype = a
                .get(b"Subtype")
                .and_then(Object::as_name)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_default();
            let rect = format!("{:?}", a.get(b"Rect"));
            f.annots.push((n, subtype, rect));
            let ap = dict(&doc, a.get(b"AP"));
            match ap.as_ref().and_then(|ap| ap.get(b"N")) {
                Some(Object::Ref(id)) => f.kept.extend(view(&doc, *id)),
                Some(Object::Dict(states)) => {
                    for (_, v) in states.iter() {
                        if let Some(id) = v.as_ref_id() {
                            f.kept.extend(view(&doc, id));
                        }
                    }
                }
                _ => {}
            }
        }
        let resources = dict(&doc, page.dict().get(b"Resources"));
        let xobjects = resources.and_then(|r| dict(&doc, r.get(b"XObject")));
        for (_, v) in xobjects.iter().flat_map(|x| x.iter()) {
            if let Some(id) = v.as_ref_id() {
                f.stamped.extend(view(&doc, id));
            }
        }
    }
    f
}

fn set(views: &[u32]) -> BTreeSet<u32> {
    views.iter().copied().collect()
}

/// Виды `types` (вид N — подтип `TYPES[N - 1]`) из D или вне D.
fn types_views(in_d: bool) -> Vec<u32> {
    (1..=TYPES.len() as u32)
        .filter(|&i| D.contains(&TYPES[i as usize - 1]) == in_d)
        .collect()
}

/// Код 0, без `/AcroForm`; оставлены и впечатаны — `kept`, `stamped`.
fn expect(d: &Path, args: &[&str], kept: &[u32], stamped: &[u32]) -> Vec<u8> {
    let _ = std::fs::remove_file(d.join("o.pdf"));
    let mut all = args.to_vec();
    all.extend(["-o", "{d}/o.pdf"]);
    let label = args.join(" ");
    let input = all.remove(args.len() - 1);
    all.push(input);
    let r = pdfwrite(d, &all);
    assert_eq!(r.code, 0, "{label}: {}", r.err);
    let out = read(d, "o.pdf");
    let f = fate(&out);
    assert_eq!(f.kept, set(kept), "{label}: оставлены");
    assert_eq!(f.stamped, set(stamped), "{label}: впечатаны");
    assert!(!f.acroform, "{label}: /AcroForm в выходе");
    out
}

/// Случай Пр7: ключи, вход, виды оставленных и впечатанных.
type Case<'a> = (Vec<&'a str>, &'a str, Vec<u32>, Vec<u32>);

/// Пр7: ключи → поля (`keep`, `stamp`, `purpose`) по тройкам §1 пп. 1, 3–5, §3 пп. 1–3, 6.
/// Откат 3 (`-dPrinted=false` не доходит до `purpose`) — `flags` с экраном красный.
#[test]
fn keys_to_fields() {
    let d = dir("pw-annots-keys");
    for (name, input) in [
        ("types", inputs::types()),
        ("flags", inputs::flags_with(false)),
        ("popup", inputs::popup()),
        ("pairs", inputs::pairs()),
        ("acro", inputs::acro()),
    ] {
        write(&d, &format!("{name}.pdf"), &input.bytes);
    }
    let all: Vec<u32> = (1..=TYPES.len() as u32).collect();
    let (t_d, t_out) = (types_views(true), types_views(false));
    let pre = "-dPreserveAnnots=false";
    let scr = "-dPrinted=false";
    let off = "-dShowAnnots=false";
    // (ключи, вход, оставлены, впечатаны). Без ключа значения — умолчание (операция
    // включена любым из четырёх ключей).
    let cases: Vec<Case<'_>> = vec![
        // §1 п. 1: D остаются, прочие видимые — впечатаны.
        (
            vec!["-dPreserveAnnots=true"],
            "types",
            t_d.clone(),
            t_out.clone(),
        ),
        (
            vec!["-dShowAcroForm=true"],
            "types",
            t_d.clone(),
            t_out.clone(),
        ),
        // §1 п. 3: все видимые впечатаны.
        (vec![pre], "types", vec![], all.clone()),
        (vec![scr], "types", t_d.clone(), t_out.clone()),
        (vec![pre, scr], "types", vec![], all.clone()),
        // §1 п. 5: ни аннотаций, ни видов.
        (vec![off], "types", vec![], vec![]),
        // §1 п. 3: печать — `Print` и не `Hidden` (виджеты 8, 11, 13, 14).
        (
            vec!["-dPreserveAnnots=true"],
            "flags",
            (1..=7).collect(),
            vec![8, 11, 13, 14],
        ),
        (vec![pre], "flags", vec![], vec![1, 4, 6, 7, 8, 11, 13, 14]),
        // §1 п. 4: экран — не `Hidden` и не `NoView`.
        (
            vec![scr],
            "flags",
            (1..=7).collect(),
            vec![8, 9, 12, 13, 14],
        ),
        (
            vec![pre, scr],
            "flags",
            vec![],
            vec![1, 2, 5, 6, 7, 8, 9, 12, 13, 14],
        ),
        (vec![off], "flags", vec![], vec![]),
        // §3 п. 1: закрытые всплывающие.
        (
            vec!["-dShowAcroForm=true"],
            "popup",
            vec![1, 2, 3, 4],
            vec![],
        ),
        (vec![pre], "popup", vec![], vec![3]),
        (vec![scr], "popup", vec![1, 2, 3, 4], vec![]),
        (vec![pre, scr], "popup", vec![], vec![3, 4]),
        (vec![off], "popup", vec![], vec![]),
        // §3 пп. 2–3, 5; всплывающая 6 ушедшего `Polygon` — по нашему правилу (Т9).
        (
            vec!["-dPreserveAnnots=true"],
            "pairs",
            vec![7, 8, 10, 11],
            vec![5, 6, 9],
        ),
        (vec![pre], "pairs", vec![], vec![5, 6, 7, 8, 9, 10, 11]),
        (vec![scr], "pairs", vec![7, 8, 10, 11], vec![5, 6, 9]),
        (vec![off], "pairs", vec![], vec![]),
        // §3 п. 6: `/AcroForm` без виджетов снят.
        (vec!["-dPreserveAnnots=true"], "acro", vec![], vec![]),
        (vec![pre], "acro", vec![], vec![]),
        (vec!["-dShowAcroForm=false"], "acro", vec![], vec![]),
    ];
    for (keys, input, kept, stamped) in &cases {
        let mut args = keys.clone();
        let path = format!("{{d}}/{input}.pdf");
        args.push(&path);
        expect(&d, &args, kept, stamped);
    }
    // §1 п. 6: `-dShowAcroForm=false` — те же байты, что с `true`.
    for input in ["types", "flags", "popup", "pairs", "acro"] {
        let path = format!("{{d}}/{input}.pdf");
        let on = pdfwrite(&d, &["-dShowAcroForm=true", "-o", "{d}/t.pdf", &path]);
        let off = pdfwrite(&d, &["-dShowAcroForm=false", "-o", "{d}/f.pdf", &path]);
        assert_eq!(
            (on.code, off.code),
            (0, 0),
            "{input}: {} {}",
            on.err,
            off.err
        );
        assert!(read(&d, "t.pdf") == read(&d, "f.pdf"), "{input}: байты");
    }
}

/// Пр8: без ключей — копия: те же аннотации (подтип и `/Rect` по страницам) и
/// `/AcroForm`; документ без аннотаций вне D и без `/AcroForm` с `-dPreserveAnnots=true`
/// — байты как без ключа.
#[test]
fn no_keys_copy() {
    let d = dir("pw-annots-copy");
    let types = inputs::types();
    write(&d, "types.pdf", &types.bytes);
    let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/types.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let (before, after) = (fate(&types.bytes), fate(&read(&d, "o.pdf")));
    assert!(before.acroform && after.acroform, "/AcroForm");
    assert_eq!(after.annots, before.annots, "аннотации");
    assert_eq!(after.kept, before.kept);
    write(&d, "order.pdf", &inputs::order().bytes);
    let plain = pdfwrite(&d, &["-o", "{d}/a.pdf", "{d}/order.pdf"]);
    let keyed = pdfwrite(
        &d,
        &["-dPreserveAnnots=true", "-o", "{d}/b.pdf", "{d}/order.pdf"],
    );
    assert_eq!(
        (plain.code, keyed.code),
        (0, 0),
        "{}{}",
        plain.err,
        keyed.err
    );
    assert!(
        read(&d, "a.pdf") == read(&d, "b.pdf"),
        "байты с ключом ≠ без ключа"
    );
}

/// Пр9: снятое недостижимо — в выходе нет поля-виджета и словарей аннотаций. Откат 2
/// (признак `strip` не доходит до `save`) — красный.
#[test]
fn removed_not_written() {
    let d = dir("pw-annots-strip");
    write(&d, "types.pdf", &inputs::types().bytes);
    let all: Vec<u32> = (1..=TYPES.len() as u32).collect();
    let out = expect(&d, &["-dPreserveAnnots=false", "{d}/types.pdf"], &[], &all);
    for (number, raw) in common::raws(&out) {
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("/T (w"), "{number}: поле-виджет записан");
        assert!(
            !text.contains("/Type /Annot"),
            "{number}: словарь аннотации записан"
        );
    }
}

/// Вход §4: `Square` (`/F 4`), `Polygon` (`/F 4`), `Polygon` (`/F 0`); виды `base`,
/// `base + 2`, `base + 4`. С `widget` вместо `Square` — печатный виджет поля с видом.
fn ab(base: u32, widget: bool) -> Input {
    let mut d = Doc::new();
    let first = if widget { "Widget" } else { "Square" };
    let field = if widget { "/FT /Tx /T (f) " } else { "" };
    for (k, (subtype, f)) in [(first, 4), ("Polygon", 4), ("Polygon", 0)]
        .into_iter()
        .enumerate()
    {
        if widget && k == 2 {
            break;
        }
        let v = base + 2 * k as u32;
        let ap = d.ap(v, "");
        let n = d.annot(
            format!(
                "<< /Type /Annot /Subtype /{subtype} /Rect {} /F {f} {field}/AP << /N {ap} 0 R >> >>",
                inputs::rect(k as u32 + 1)
            ),
            subtype,
            Some(v),
            true,
        );
        if subtype == "Widget" {
            d.fields.push(n);
        }
    }
    d.build("")
}

/// Пр10: позиция ключей (§4 п. 1). Откат 5 (`PreserveAnnots` не в `INPUT_KEYS`) —
/// красный.
#[test]
fn key_position() {
    let d = dir("pw-annots-position");
    write(&d, "a.pdf", &ab(5, false).bytes);
    write(&d, "b.pdf", &ab(21, false).bytes);
    // Перед обоими входами — тройки обоих.
    let r = pdfwrite(
        &d,
        &[
            "-dPreserveAnnots=false",
            "-o",
            "{d}/o.pdf",
            "{d}/a.pdf",
            "{d}/b.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let f = fate(&read(&d, "o.pdf"));
    assert_eq!((f.kept, f.stamped), (set(&[]), set(&[5, 7, 21, 23])));
    // Между входами — значения у частей разные.
    for (key, name) in [
        ("-dPreserveAnnots=false", "PreserveAnnots"),
        ("-dShowAnnots=false", "ShowAnnots"),
        ("-dPrinted=false", "Printed"),
    ] {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/a.pdf", key, "{d}/b.pdf"]);
        assert_eq!(r.code, 1, "{key}");
        assert_eq!(
            r.err,
            format!("Error: switch.unsupported: -d{name}: annotation keys differ between inputs\n"),
            "{key}"
        );
        assert!(!d.join("o.pdf").exists(), "{key}: файл записан");
    }
    // После последнего входа — значений не меняет.
    let after = pdfwrite(
        &d,
        &["-o", "{d}/x.pdf", "{d}/a.pdf", "-dPreserveAnnots=false"],
    );
    let before = pdfwrite(
        &d,
        &["-dPreserveAnnots=true", "-o", "{d}/y.pdf", "{d}/a.pdf"],
    );
    assert_eq!(
        (after.code, before.code),
        (0, 0),
        "{}{}",
        after.err,
        before.err
    );
    assert!(read(&d, "x.pdf") == read(&d, "y.pdf"), "байты");
    let f = fate(&read(&d, "x.pdf"));
    assert_eq!((f.kept, f.stamped), (set(&[5]), set(&[7])));
    let r = pdfwrite(
        &d,
        &["-o", "{d}/z.pdf", "{d}/a.pdf", "-dShowAcroForm=false"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
}

/// Пр11: виджеты второго входа (§4 п. 3). Откат 6 (нет отказа Р8) — красный.
#[test]
fn widgets_of_second_input() {
    let d = dir("pw-annots-widgets");
    write(&d, "w1.pdf", &ab(5, true).bytes);
    write(&d, "w2.pdf", &ab(21, true).bytes);
    let r = pdfwrite(
        &d,
        &[
            "-dPreserveAnnots=true",
            "-o",
            "{d}/o.pdf",
            "{d}/w1.pdf",
            "{d}/w2.pdf",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    // Метка входа — строка аргумента как есть (`{d}/w2.pdf`), а не путь с разделителем ОС.
    let w2 = format!("{}/w2.pdf", d.display());
    assert_eq!(
        r.err,
        format!(
            "Error: switch.unsupported: -dPreserveAnnots=true: {}: widgets of this input are not \
             carried into a merged output; gs flattens them\n",
            w2
        )
    );
    assert!(!d.join("o.pdf").exists(), "файл записан");
    // `-dShowAnnots=false`: gs их тоже снимает — отказа нет.
    let r = pdfwrite(
        &d,
        &[
            "-dShowAnnots=false",
            "-o",
            "{d}/o.pdf",
            "{d}/w1.pdf",
            "{d}/w2.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let f = fate(&read(&d, "o.pdf"));
    assert!(
        f.annots.is_empty() && f.stamped.is_empty() && !f.acroform,
        "{f:?}"
    );
    // Без ключей — копия: предупреждение переноса, виджет `w1` на месте.
    let r = pdfwrite(&d, &["-o", "{d}/c.pdf", "{d}/w1.pdf", "{d}/w2.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("Warning: transfer.widget_dropped"),
        "{}",
        r.err
    );
    let f = fate(&read(&d, "c.pdf"));
    assert!(f.kept.contains(&5), "{f:?}");
    assert!(f.acroform);
}

/// Пр12: отказы — исходный `flags` (`Link` без вида с рамкой) и `/PreserveAnnotTypes`.
#[test]
fn refusals() {
    let d = dir("pw-annots-refusals");
    write(&d, "flags.pdf", &inputs::flags().bytes);
    let r = pdfwrite(
        &d,
        &["-dPreserveAnnots=false", "-o", "{d}/o.pdf", "{d}/flags.pdf"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.starts_with("Error: annots.own_view: "), "{}", r.err);
    assert!(!d.join("o.pdf").exists());
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/o.pdf",
            "-c",
            "/PreserveAnnotTypes [/Square] def",
            "-f",
            "{d}/flags.pdf",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    // Прежний отказ Р6 S1-47: `-c` с определениями не разбирается.
    assert!(
        r.err
            .starts_with("Error: postscript.unsupported: -c /PreserveAnnotTypes"),
        "{}",
        r.err
    );
    assert!(!d.join("o.pdf").exists());
}

/// Пр13: предупреждение операции — строкой `Warning:` с меткой входа.
#[test]
fn warnings_of_operation() {
    let d = dir("pw-annots-warn");
    write(&d, "needapp.pdf", &inputs::needapp().bytes);
    let r = pdfwrite(
        &d,
        &[
            "-dPreserveAnnots=false",
            "-o",
            "{d}/o.pdf",
            "{d}/needapp.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let label = format!("{}/needapp.pdf", d.display());
    let line = format!("Warning: annots.need_appearances: {label}: ");
    assert!(r.err.contains(&line), "{}", r.err);
}

/// Пр14: `%d` — файл на страницу; ключи — входа страницы (§4 п. 4).
#[test]
fn page_files() {
    let d = dir("pw-annots-pages");
    write(&d, "a.pdf", &ab(5, false).bytes);
    write(&d, "b.pdf", &ab(21, false).bytes);
    // Две страницы с аннотациями вне D: склейка без ключей — копия.
    let r = pdfwrite(&d, &["-o", "{d}/ab.pdf", "{d}/a.pdf", "{d}/b.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r = pdfwrite(
        &d,
        &["-o", "{d}/p%d.pdf", "-dPreserveAnnots=false", "{d}/ab.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let (one, two) = (fate(&read(&d, "p1.pdf")), fate(&read(&d, "p2.pdf")));
    assert_eq!((one.kept, one.stamped), (set(&[]), set(&[5, 7])));
    assert_eq!((two.kept, two.stamped), (set(&[]), set(&[21, 23])));
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/q%d.pdf",
            "{d}/a.pdf",
            "-dPreserveAnnots=false",
            "{d}/b.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let (one, two) = (fate(&read(&d, "q1.pdf")), fate(&read(&d, "q2.pdf")));
    assert_eq!((one.kept, one.stamped), (set(&[5]), set(&[7])));
    assert_eq!((two.kept, two.stamped), (set(&[]), set(&[21, 23])));
}

/// Пр15: печатный виджет без `/FT` и `/T` (строка `QUEUE.md` 2026-12-04 о
/// `pdf.malformed`) при `-dPreserveAnnots=true`: отказ `pdf.malformed` чтения аннотаций
/// страницы, код 1, файла нет; исход — `measurements.md`, «Посадка 3».
#[test]
fn widget_without_field_keys() {
    let d = dir("pw-annots-bare-widget");
    let mut doc = Doc::new();
    let ap = doc.ap(5, "");
    doc.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /Rect [10 10 30 30] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Widget",
        Some(5),
        true,
    );
    write(&d, "bare.pdf", &doc.build("").bytes);
    let r = pdfwrite(
        &d,
        &["-dPreserveAnnots=true", "-o", "{d}/o.pdf", "{d}/bare.pdf"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    let label = format!("{}/bare.pdf", d.display());
    assert!(
        r.err
            .starts_with(&format!("Error: pdf.malformed: {label}: ")),
        "{}",
        r.err
    );
    assert!(!d.join("o.pdf").exists());
}
