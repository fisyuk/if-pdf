//! S1-61 П2: модель и полная запись починенного входа (бриф П2, проверки (а) и (б)).
//! Случаи — `ifpdf_cos::testing::broken::cases`: `all()` и `save_p2()`.
use std::collections::BTreeSet;

use ifpdf_cos::testing::broken::{cases, ink, inks};
use ifpdf_cos::{Entry, File};
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Bytes, Document, Error, ErrorKind, Layout, Limits, ObjId, Object, Repair, RepairKind,
    SaveOptions, Saved,
};

/// Отказ модели по дереву страниц при любом наборе (Р9): дерево не чинится.
const M: &[&str] = &[
    "kids_cycle",
    "catalog_no_pages",
    "catalog_no_pages_shift",
    "cut_mid_obj3",
    "cut_mid_obj4",
    "root_page_cat_notype",
    "count_more",
    "count_less",
    "page_no_type",
    "kids_missing_ref",
];

/// Отказ модели по дереву только при `off()`: файл открывается, а каталог — страница
/// (`root_not_catalog`) или лист дерева нечитаем без `xref_zero` (`dupok_zero3`, Р9:
/// элемент `/Kids` на нечитаемый объект). Строка в `measurements.md`, «Посадка 2».
const M_OFF: &[&str] = &["root_not_catalog", "dupok_zero3"];

/// Коды видов починки тела (Р5).
const BODY: [RepairKind; 5] = [
    RepairKind::Length,
    RepairKind::Truncated,
    RepairKind::Endobj,
    RepairKind::StreamKeyword,
    RepairKind::Generation,
];

fn no_choice() -> Repair {
    Repair::only(Repair::gs().kinds().filter(|kind| !kind.choice()))
}

fn bytes(data: &[u8]) -> Bytes {
    Bytes::from(data.to_vec())
}

fn file(data: &[u8], repair: Repair) -> Result<File, Error> {
    File::open_with(bytes(data), &Limits::default(), repair)
}

fn doc(data: &[u8], repair: Repair) -> Result<Document, Error> {
    Document::open_with(bytes(data), &Limits::default(), repair)
}

/// Краски распакованного `/Contents` каждой страницы через `Page`. Ошибка чтения —
/// «ошибка»; ссылка на отсутствующий объект — «нет объекта» (модель её отвергает).
fn model_inks(doc: &Document) -> Vec<String> {
    (1..=doc.page_count())
        .map(|number| {
            let page = match doc.page(number) {
                Some(Ok(page)) => page,
                _ => return String::from("ошибка"),
            };
            let streams = match page.contents() {
                Ok(read) => read.value,
                Err(error) if error.message.contains("missing object") => {
                    return String::from("no object");
                }
                Err(_) => return String::from("ошибка"),
            };
            let mut data = Vec::new();
            let mut failed = false;
            for value in streams {
                let Some(stream) = value.stream() else {
                    return String::from("not a stream");
                };
                if stream.dict.get(b"Filter").is_none() {
                    data.extend_from_slice(&stream.data);
                    continue;
                }
                let mut work = Work::new(1 << 24);
                let decoded = doc.decode(stream, 1 << 24, &mut work, |block| {
                    data.extend_from_slice(block);
                });
                failed |= decoded.is_err();
            }
            if failed {
                format!("{} (ошибка распаковки)", ink(&data))
            } else {
                ink(&data)
            }
        })
        .collect()
}

/// Краски уровня файла в словаре `model_inks`.
fn file_inks(file: &File) -> Vec<String> {
    inks(file)
        .into_iter()
        .map(|ink| match ink.as_str() {
            "нечитаемо" => String::from("ошибка"),
            "нет /Contents" => String::from("пусто"),
            _ => ink,
        })
        .collect()
}

/// Проверка (а): `Document::open_with` открывает тогда и только тогда, когда открывает
/// `File::open_with` (кроме М); краски страниц и набор — как у файла.
#[test]
fn model_opens_like_file() {
    let sets = [
        ("off", Repair::off()),
        ("gs", Repair::gs()),
        ("gs-choice", no_choice()),
    ];
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        for (set, repair) in sets {
            let (f, d) = (file(&data, repair), doc(&data, repair));
            if M.contains(&name) || (set == "off" && M_OFF.contains(&name)) {
                if d.is_ok() {
                    failures.push(format!("{name} {set}: модель открыла случай М"));
                }
                continue;
            }
            match (f, d) {
                (Ok(f), Ok(d)) => {
                    let (left, right) = (file_inks(&f), model_inks(&d));
                    if left != right {
                        failures.push(format!("{name} {set}: файл {left:?}, модель {right:?}"));
                    }
                    if d.repair() != f.repair() || d.repaired() != f.repaired() {
                        failures.push(format!("{name} {set}: набор или repaired"));
                    }
                }
                (Err(_), Err(_)) => {}
                (f, d) => failures.push(format!(
                    "{name} {set}: файл {:?}, модель {:?}",
                    f.err().map(|e| e.message),
                    d.err().map(|e| e.message)
                )),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn save(doc: &Document, layout: Layout, strip: bool) -> Result<Saved, Error> {
    doc.save(&SaveOptions {
        layout,
        strip_unreachable: strip,
        ..SaveOptions::default()
    })
}

fn refused(result: &Result<Saved, Error>, text: &str) -> bool {
    matches!(result, Err(error) if error.kind == ErrorKind::Malformed
        && error.message.starts_with(text))
}

const REPAIRED: &str = "save.repaired";
const DEFECTIVE: &str = "reference to object";

/// Номера с починкой тела во входе: предупреждения открытия и чтения номера.
fn body_fixed(file: &File) -> BTreeSet<u32> {
    let codes: Vec<&str> = BODY.iter().map(|kind| kind.code()).collect();
    let mut warnings = file.warnings().to_vec();
    for (&num, entry) in &file.index().entries {
        if let Entry::ZeroOffset { r#gen } = entry
            && let Ok(Some(parsed)) = file.get(ObjId::new(num, *r#gen))
        {
            warnings.extend(parsed.warnings.iter().cloned());
        }
    }
    // Только предупреждения живого тела: смещение в границах тела записи (замкнутый
    // отрезок); мёртвое тело того же номера номер не метит (ревью диффа П2, п. 1).
    let in_live = |num: u32, at: Option<usize>| match (file.index().entries.get(&num), at) {
        (Some(Entry::Direct { span, .. }), Some(at)) => span.start <= at && at <= span.end,
        _ => true,
    };
    warnings
        .iter()
        .filter(|warning| codes.contains(&warning.code))
        .filter_map(|warning| warning.object.map(|id| (id.num, warning.offset)))
        .filter(|&(num, at)| in_live(num, at))
        .map(|(num, _)| num)
        .collect()
}

/// Выход открывают `File::open` и `Document::open`: те же страницы и краски, что у входа
/// при наборе; байты номеров без починки тела — исходные.
fn check_output(name: &str, input: &File, before: &[String], saved: &Saved) -> Vec<String> {
    let mut failures = Vec::new();
    let out = match File::open(saved.bytes.clone(), &Limits::default()) {
        Ok(out) => out,
        Err(error) => return vec![format!("{name}: выход не открывается: {error}")],
    };
    match Document::open(saved.bytes.clone(), &Limits::default()) {
        Ok(out_doc) => {
            let after = model_inks(&out_doc);
            if after != before {
                failures.push(format!("{name}: краски входа {before:?}, выхода {after:?}"));
            }
        }
        Err(error) => failures.push(format!("{name}: модель выхода: {error}")),
    }
    if file_inks(&out) != before {
        failures.push(format!("{name}: краски файла выхода {:?}", file_inks(&out)));
    }
    let fixed = body_fixed(input);
    let classic = saved.summary.layout == Layout::Classic;
    for (&num, entry) in &input.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } | Entry::ZeroOffset { r#gen } => ObjId::new(num, *r#gen),
            Entry::Packed { .. } => ObjId::new(num, 0),
            _ => continue,
        };
        let live = |file: &File, num: u32| {
            matches!(
                file.index().entries.get(&num),
                Some(Entry::Direct { .. } | Entry::Packed { .. })
            )
        };
        if fixed.contains(&num) || !live(&out, num) {
            continue;
        }
        if input
            .length_ref(id)
            .is_some_and(|target| !live(&out, target.num))
        {
            continue;
        }
        let direct = matches!(entry, Entry::Direct { .. } | Entry::ZeroOffset { .. });
        let same = if classic && direct {
            input.raw(id).ok().flatten() == out.raw(id).ok().flatten()
        } else {
            input.raw_value(id).ok().flatten() == out.raw_value(id).ok().flatten()
        };
        if !same {
            failures.push(format!("{name}: байты объекта {num} в выходе не исходные"));
        }
    }
    failures
}

/// Отказы записи при наборе (бриф П2, (б)); `None` — запись удаётся.
fn expected_refusal(name: &str, repair: Repair, strip: bool) -> Option<&'static str> {
    match name {
        "unterm_then_dup6_shift" if !strip => Some(REPAIRED),
        "unterm_ref7" | "gen_refs_both" => Some(REPAIRED),
        "gen_refs_dead" if !strip => Some(REPAIRED),
        "ref_body_noentry" | "xref_zero_nobody" => Some(DEFECTIVE),
        "zero_dup6" if !repair.contains(RepairKind::Duplicate) => Some(DEFECTIVE),
        _ => None,
    }
}

/// Проверка (б): запись каждого случая, который модель открывает при `gs()` и при `gs()`
/// без «Выбор», в `Auto` и `Compact`, без чистки и с ней.
#[test]
fn repaired_documents_save() {
    let mut failures = Vec::new();
    for (name, data) in [cases::all(), cases::save_p2()].concat() {
        for (set, repair) in [("gs", Repair::gs()), ("gs-choice", no_choice())] {
            let (Ok(input), Ok(document)) = (file(&data, repair), doc(&data, repair)) else {
                continue;
            };
            let before = model_inks(&document);
            for layout in [Layout::Auto, Layout::Compact] {
                for strip in [false, true] {
                    let label = format!("{name} {set} {layout:?} strip={strip}");
                    let result = save(&document, layout, strip);
                    match (expected_refusal(name, repair, strip), &result) {
                        (Some(text), _) if refused(&result, text) => {}
                        (Some(text), _) => failures.push(format!(
                            "{label}: ждали отказ «{text}», итог {:?}",
                            result.as_ref().err().map(|e| &e.message)
                        )),
                        (None, Ok(saved)) => {
                            failures.extend(check_output(&label, &input, &before, saved));
                        }
                        (None, Err(error)) => failures.push(format!("{label}: {error}")),
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn case(name: &str) -> Vec<u8> {
    [cases::all(), cases::save_p2()]
        .concat()
        .into_iter()
        .find(|(case, _)| *case == name)
        .map(|(_, data)| data)
        .unwrap_or_else(|| panic!("нет случая {name}"))
}

fn saved_file(name: &str, repair: Repair, layout: Layout, strip: bool) -> File {
    let document = doc(&case(name), repair).expect("открытие");
    let saved = save(&document, layout, strip).expect("запись");
    File::open(saved.bytes, &Limits::default()).expect("выход")
}

fn generation(file: &File, num: u32) -> Option<u16> {
    match file.index().entries.get(&num) {
        Some(Entry::Direct { r#gen, .. }) => Some(*r#gen),
        _ => None,
    }
}

/// Т10: поколение выхода — поколение ссылок до чистки; без ссылок — записи.
#[test]
fn generation_of_output() {
    for name in ["gen_mismatch", "gen_entry1_body0"] {
        for strip in [false, true] {
            let out = saved_file(name, Repair::gs(), Layout::Auto, strip);
            assert_eq!(generation(&out, 6), Some(0), "{name} strip={strip}");
            assert_eq!(inks(&out).get(1).map(String::as_str), Some("M"), "{name}");
        }
    }
    let out = saved_file("gen_unref", Repair::gs(), Layout::Auto, false);
    assert_eq!(generation(&out, 9), Some(0));
    let out = saved_file("gen_refs_dead", Repair::gs(), Layout::Auto, true);
    assert_eq!(generation(&out, 6), Some(0));
}

/// Словарь линеаризации с починкой тела выбрасывается так же, как без неё (бриф П2, п. 3:
/// линеаризация — как до П2; ревью диффа П2, п. 2).
#[test]
fn repaired_linearization_dropped() {
    let dropped = |name: &str| {
        let document = doc(&case(name), Repair::gs()).expect("открытие");
        save(&document, Layout::Auto, false)
            .expect("запись")
            .summary
            .dropped
            .linearization
    };
    let clean = dropped("lin_endobj");
    assert!(!clean.is_empty(), "lin_endobj: словарь не выброшен");
    assert_eq!(dropped("lin_noendobj"), clean);
}

/// Т11: у потока без `length`/`truncated` словарь — байтами входа.
#[test]
fn stream_dict_bytes_kept() {
    for (name, num) in [
        ("stream_cr", 5),
        ("stream_cr_tight", 5),
        ("no_endobj_stream", 5),
        ("gen_mismatch", 6),
    ] {
        let input = file(&case(name), Repair::gs()).expect("вход");
        let out = saved_file(name, Repair::gs(), Layout::Auto, false);
        let id = ObjId::new(num, 0);
        let entry_id = match input.index().entries.get(&num) {
            Some(Entry::Direct { r#gen, .. }) => ObjId::new(num, *r#gen),
            _ => id,
        };
        assert_eq!(
            input.raw_value(entry_id).expect("вход").as_deref(),
            out.raw_value(id).expect("выход").as_deref(),
            "{name}"
        );
    }
}

/// Р3а: найденное тело пишется, стр. 2 — M; без ссылок не пишется.
#[test]
fn zero_offset_bodies() {
    for name in ["xref_zero_off", "dupok_zero5", "dupok_zero3", "zero_lenbad"] {
        let document = doc(&case(name), Repair::gs()).expect("открытие");
        let saved = save(&document, Layout::Auto, false).expect(name);
        assert_eq!(saved.summary.dropped.not_live, 0, "{name}");
        let out = File::open(saved.bytes, &Limits::default()).expect("выход");
        assert_eq!(inks(&out).get(1).map(String::as_str), Some("M"), "{name}");
    }
    let data = case("xref_zero_unref");
    let gs = save(&doc(&data, Repair::gs()).expect("gs"), Layout::Auto, false).expect("gs");
    let off = save(
        &doc(&data, Repair::off()).expect("off"),
        Layout::Auto,
        false,
    )
    .expect("off");
    assert_eq!(gs.bytes, off.bytes);

    let out = saved_file("zero_dict_compact", Repair::gs(), Layout::Compact, false);
    assert!(matches!(
        out.index().entries.get(&7),
        Some(Entry::Packed { .. })
    ));
    assert_eq!(
        out.raw_value(ObjId::new(7, 0)).expect("7").as_deref(),
        Some(&b"<< /X 1 >>"[..])
    );

    let mut document = doc(&case("zero_lenref"), Repair::gs()).expect("открытие");
    document.free(ObjId::new(9, 0)).expect("free");
    let saved = save(&document, Layout::Auto, false).expect("запись");
    let out = File::open(saved.bytes, &Limits::default()).expect("выход");
    let parsed = out.get(ObjId::new(6, 0)).expect("6").expect("6");
    let Body::Stream(stream) = &parsed.body else {
        panic!("6 — не поток");
    };
    assert!(matches!(stream.dict.get(b"Length"), Some(Object::Int(_))));

    let gs = doc(&case("zero_dup6"), Repair::gs()).expect("gs");
    let out = save(&gs, Layout::Auto, false).expect("zero_dup6");
    let out = File::open(out.bytes, &Limits::default()).expect("выход");
    assert_eq!(inks(&out).get(1).map(String::as_str), Some("K"));
    let only = Repair::only([RepairKind::XrefZero]);
    let document = doc(&case("zero_dup6"), only).expect("only");
    assert!(refused(&save(&document, Layout::Auto, false), DEFECTIVE));
}

/// Нечитаемое тело: отказ `save.repaired`; недостижимое при чистке выбрасывается;
/// `put` снимает отказ.
#[test]
fn unreadable_bodies() {
    let mut document = doc(&case("unterm_then_dup6_shift"), Repair::gs()).expect("открытие");
    assert!(refused(&save(&document, Layout::Auto, false), REPAIRED));
    assert!(save(&document, Layout::Auto, true).is_ok());
    document
        .put(ObjId::new(7, 0), ifpdf_model::Put::Object(Object::Int(1)))
        .expect("put");
    assert!(save(&document, Layout::Auto, false).is_ok());
    let document = doc(&case("unterm_ref7"), Repair::gs()).expect("открытие");
    assert!(refused(&save(&document, Layout::Auto, true), REPAIRED));
}

/// Коды [`Document::repair_warnings`].
fn repair_codes(doc: &Document) -> Vec<&'static str> {
    doc.repair_warnings()
        .iter()
        .map(|warning| warning.code)
        .collect()
}

/// Прочитать страницу и её `/Contents`.
fn read_page(doc: &Document, number: usize) {
    let page = doc
        .page(number)
        .expect("страница есть")
        .expect("страница читается");
    page.contents().expect("содержимое читается");
}

/// S1-61 П4, шаг 1: предупреждения починки — открытия, затем тел со смещением 0,
/// прочитанных к этому часу; при `off()` — пусто.
#[test]
fn repair_warnings_follow_reads() {
    let len_short = doc(&case("len_short"), Repair::gs()).expect("открытие");
    assert_eq!(repair_codes(&len_short), ["pdf.repair_length"]);

    let zero = doc(&case("xref_zero_off"), Repair::gs()).expect("открытие");
    assert!(
        !repair_codes(&zero).contains(&"pdf.repair_xref_zero"),
        "до чтения стр. 2: {:?}",
        repair_codes(&zero)
    );
    read_page(&zero, 2);
    assert!(
        repair_codes(&zero).contains(&"pdf.repair_xref_zero"),
        "после чтения стр. 2: {:?}",
        repair_codes(&zero)
    );

    let lenbad = doc(&case("zero_lenbad"), Repair::gs()).expect("открытие");
    read_page(&lenbad, 2);
    assert_eq!(
        repair_codes(&lenbad),
        ["pdf.repair_length", "pdf.repair_xref_zero"]
    );

    for (name, data) in [cases::all(), cases::save_p2()].concat() {
        let Ok(document) = doc(&data, Repair::off()) else {
            continue;
        };
        for number in 1..=document.page_count() {
            if let Some(Ok(page)) = document.page(number) {
                let _ = page.contents();
            }
        }
        assert!(
            document.repair_warnings().is_empty(),
            "{name}: {:?}",
            repair_codes(&document)
        );
    }
}
