//! Сохранение соответствия (бриф S1-53, П2а, «Проверки» 1–13): `Guard`, `write_checked`,
//! вид правки (Т31), Т32, `identify`, `conform.repaired` — на `testing::toy` и двух наборах
//! этого теста: `layout` (правило устройства файла и правило `/Info`) и `counting` (копия
//! `toy::DONE` со счётчиком вызовов `identify`).
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_conform::testing::toy::{DONE, FULL, TOY};
use ifpdf_conform::{
    BROKEN, Carrier, Claim, Collector, DROPPED, Date, Edit, Error, Expect, GUARD, Guard,
    Identified, Level, Limits, OnBreak, Options, Part, Place, Preserve, Preserved, REPAIRED,
    Report, Rule, RuleSet, Scope, Status, Strength, Verdict, WRITER, check, write_checked,
};
use ifpdf_cos::SectionKind;
use ifpdf_cos::testing::{document, page, paint, position, stream_object, zlib};
use ifpdf_model::{
    Batch, Body, Bytes, Dict, Document, Layout, Limits as CosLimits, Name, ObjId, Object, Put,
    Repair, SaveOptions, Saved, StreamData, Version,
};

// --- Исходники и помощники ---

/// Исходник: каталог 1 (`catalog` — его доп. ключи), страницы 2, страница 3, содержимое 4,
/// `/Info` 5 (`info` — тело словаря), `extra` — объекты с 6. Трейлер — с `/Info 5 0 R`.
fn source(catalog: &str, info: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page("4 0 R", ""),
        paint("0 g"),
        format!("<< {info} >>").into_bytes(),
    ];
    objects.extend_from_slice(extra);
    replace(
        &document(&objects),
        b"/Root 1 0 R >>",
        b"/Root 1 0 R /Info 5 0 R >>",
    )
}

fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = position(bytes, from).unwrap();
    let mut out = bytes[..at].to_vec();
    out.extend_from_slice(to);
    out.extend_from_slice(&bytes[at + from.len()..]);
    out
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &CosLimits::default()).unwrap()
}

fn reopen(saved: &Saved) -> Document {
    Document::open(saved.bytes.clone(), &CosLimits::default()).unwrap()
}

/// Дата ведения с поясом.
fn day() -> Date {
    Date::new(2026, 12, 5, 10, 0, 0, Some(180)).unwrap()
}

fn preserve(on_break: OnBreak) -> Preserve {
    Preserve {
        date: day(),
        on_break,
    }
}

fn begin(doc: &Document, sets: &[&'static dyn RuleSet]) -> Guard {
    match Guard::begin(doc, sets, &Limits::default()) {
        Ok(guard) => guard,
        Err(error) => panic!("begin: {error}"),
    }
}

/// Ошибка вызова; `Ok` — паника.
fn refused<T>(result: Result<T, Error>) -> Error {
    match result {
        Ok(_) => panic!("ждали отказ"),
        Err(error) => error,
    }
}

const INFO: ObjId = ObjId { num: 5, r#gen: 0 };
const CONTENTS: ObjId = ObjId { num: 4, r#gen: 0 };
const METADATA: ObjId = ObjId { num: 6, r#gen: 0 };

/// Правка `/Info` (объект 5) вызывающим.
fn edit_info(doc: &mut Document, f: impl FnOnce(&mut Dict)) {
    doc.edit(INFO, |put| {
        if let Put::Object(Object::Dict(dict)) = put {
            f(dict);
        }
        Ok(())
    })
    .unwrap();
}

fn name(value: &str) -> Object {
    Object::Name(Name::new(value))
}

fn metadata_dict() -> Dict {
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), name("Metadata"));
    dict.insert(Name::new("Subtype"), name("XML"));
    dict
}

fn plain(bytes: &[u8]) -> StreamData {
    StreamData::Plain(Bytes::from(bytes.to_vec()))
}

/// Новый поток содержимого страницы — правка содержимого.
fn edit_contents(doc: &mut Document) {
    let data = plain(b"1 g 0 0 10 10 re f");
    doc.put(
        CONTENTS,
        Put::Stream {
            dict: Dict::default(),
            data,
        },
    )
    .unwrap();
}

/// Словарь и байты (как в файле) потока `/Metadata` каталога.
fn metadata(doc: &Document) -> (Dict, Vec<u8>) {
    let id = doc
        .catalog()
        .get(b"Metadata")
        .and_then(Object::as_ref_id)
        .unwrap();
    let parsed = doc.get(id).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("/Metadata — не поток");
    };
    (stream.dict.clone(), stream.data.to_vec())
}

fn toy() -> Vec<&'static dyn RuleSet> {
    vec![&DONE]
}

fn toy_claim() -> Claim {
    Claim {
        part: &TOY,
        carrier: Carrier::Info,
        value: "Toy-1".to_owned(),
    }
}

// --- Набор `layout` ---

static LAYOUT: Part = Part {
    set: "layout",
    name: "Layout-1",
    standard: "Layout 1:2026",
    supported: true,
};

static LAYOUT_PARTS: [&Part; 1] = [&LAYOUT];

static NO_XREF_STREAM: Rule = Rule {
    id: "layout.no_xref_stream",
    clauses: &[(&LAYOUT, "1")],
    strength: Strength::Shall,
    scope: Scope::Bytes,
    status: Status::Checked,
};

static MARKER: Rule = Rule {
    id: "layout.marker",
    clauses: &[(&LAYOUT, "2")],
    strength: Strength::Shall,
    scope: Scope::Document,
    status: Status::Checked,
};

/// Пакет, который кладёт `drop_claim` набора `layout`.
const DROPPED_XMP: &[u8] = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>";

/// Заявка — `/Info /LayoutPart (Layout-1)`. `layout.no_xref_stream`: у какой-либо ревизии
/// файла поток xref (`Stream` или `Hybrid`) — `error`; `layout.marker`: в `/Info` есть
/// `/LayoutBreak` — `error`. `maintain` ничего не пишет; `drop_claim` убирает
/// `/LayoutPart` и кладёт поток `/Metadata` каталога заново как `Plain`.
struct LayoutSet;

static LAYOUT_SET: LayoutSet = LayoutSet;

impl RuleSet for LayoutSet {
    fn set(&self) -> &'static str {
        "layout"
    }

    fn parts(&self) -> &'static [&'static Part] {
        &LAYOUT_PARTS
    }

    fn rules(&self) -> Vec<&'static Rule> {
        vec![&NO_XREF_STREAM, &MARKER]
    }

    fn claims(&self, doc: &Document, _limits: &Limits) -> Result<Vec<Claim>, Error> {
        match doc.info().and_then(|info| info.get(b"LayoutPart")) {
            Some(Object::Str(value)) if value == LAYOUT.name.as_bytes() => Ok(vec![Claim {
                part: &LAYOUT,
                carrier: Carrier::Info,
                value: LAYOUT.name.to_owned(),
            }]),
            _ => Ok(Vec::new()),
        }
    }

    fn run(
        &self,
        doc: &Document,
        _part: &'static Part,
        scopes: &[Scope],
        _limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        if scopes.contains(&Scope::Bytes) {
            let stream = doc.store().file().is_some_and(|file| {
                file.index().revisions.iter().any(|revision| {
                    matches!(
                        revision.kind,
                        SectionKind::Stream(_) | SectionKind::Hybrid { .. }
                    )
                })
            });
            if stream {
                out.finding(
                    "layout.no_xref_stream",
                    Level::Error,
                    Place::default(),
                    "поток xref",
                );
            }
        }
        if scopes.contains(&Scope::Document)
            && doc
                .info()
                .is_some_and(|info| info.contains_key(b"LayoutBreak"))
        {
            out.finding("layout.marker", Level::Error, Place::default(), "метка");
        }
        Ok(())
    }

    fn maintain(
        &self,
        _batch: &mut Batch<'_>,
        _claim: &Claim,
        _edit: Edit,
        _date: &Date,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn drop_claim(&self, batch: &mut Batch<'_>, _claim: &Claim) -> Result<(), Error> {
        let info = batch
            .store()
            .trailer()
            .get(b"Info")
            .and_then(Object::as_ref_id)
            .unwrap();
        batch.edit(info, |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.remove(b"LayoutPart");
            }
            Ok(())
        })?;
        let root = batch.store().root().unwrap();
        let catalog = batch.get(root)?.unwrap();
        let Body::Object(Object::Dict(catalog)) = &catalog.body else {
            panic!("каталог — не словарь");
        };
        if let Some(id) = catalog.get(b"Metadata").and_then(Object::as_ref_id) {
            let stream = Put::Stream {
                dict: metadata_dict(),
                data: plain(DROPPED_XMP),
            };
            batch.put(id, stream)?;
        }
        Ok(())
    }
}

// --- Набор `counting` ---

/// Вызовы `identify` набора `counting`; его зовёт только проверка 8.
static IDENTIFY: AtomicUsize = AtomicUsize::new(0);

/// Копия `toy::DONE` со счётчиком вызовов `identify`.
struct Counting;

static COUNTING: Counting = Counting;

impl RuleSet for Counting {
    fn set(&self) -> &'static str {
        DONE.set()
    }

    fn parts(&self) -> &'static [&'static Part] {
        DONE.parts()
    }

    fn rules(&self) -> Vec<&'static Rule> {
        DONE.rules()
    }

    fn claims(&self, doc: &Document, limits: &Limits) -> Result<Vec<Claim>, Error> {
        DONE.claims(doc, limits)
    }

    fn identify(&self, doc: &Document, limits: &Limits) -> Result<Identified, Error> {
        IDENTIFY.fetch_add(1, Ordering::SeqCst);
        DONE.identify(doc, limits)
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        DONE.run(doc, part, scopes, limits, out)
    }

    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error> {
        DONE.maintain(batch, claim, edit, date)
    }

    fn drop_claim(&self, batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
        DONE.drop_claim(batch, claim)
    }
}

// --- Набор `faulty` ---

/// Код отказа `maintain` набора `faulty`.
const FAULTY: &str = "faulty.maintain";

/// Копия `toy::DONE`: `maintain` ведёт даты как `toy` и при `fail` затем отказывает
/// (откат записанного, проверка 5); `drop_claim` ничего не делает (проверка снятия).
struct Faulty {
    fail: bool,
}

static FAILING: Faulty = Faulty { fail: true };
static STUCK: Faulty = Faulty { fail: false };

impl RuleSet for Faulty {
    fn set(&self) -> &'static str {
        DONE.set()
    }

    fn parts(&self) -> &'static [&'static Part] {
        DONE.parts()
    }

    fn rules(&self) -> Vec<&'static Rule> {
        DONE.rules()
    }

    fn claims(&self, doc: &Document, limits: &Limits) -> Result<Vec<Claim>, Error> {
        DONE.claims(doc, limits)
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        DONE.run(doc, part, scopes, limits, out)
    }

    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error> {
        DONE.maintain(batch, claim, edit, date)?;
        if self.fail {
            return Err(Error::new(FAULTY, "отказ после записи"));
        }
        Ok(())
    }

    fn drop_claim(&self, _batch: &mut Batch<'_>, _claim: &Claim) -> Result<(), Error> {
        Ok(())
    }
}

// --- 1. begin ---

#[test]
fn begin_refuses_edited_sourceless_and_foreign() {
    let bytes = source("", "/ToyPart (Toy-1)", &[]);
    let mut doc = open(&bytes);
    doc.set_trailer(Name::new("ToyKey"), Some(Object::Int(1)))
        .unwrap();
    assert_eq!(
        refused(Guard::begin(&doc, &toy(), &Limits::default())).code,
        GUARD
    );

    let fresh = Document::new(Version { major: 1, minor: 7 }, &CosLimits::default()).unwrap();
    assert_eq!(
        refused(Guard::begin(&fresh, &toy(), &Limits::default())).code,
        GUARD
    );

    let doc = open(&bytes);
    let guard = begin(&doc, &toy());
    let mut other = open(&bytes);
    let result = guard.save(
        &mut other,
        &preserve(OnBreak::Refuse),
        &SaveOptions::default(),
    );
    assert_eq!(refused(result).code, GUARD);
}

/// `reuse` on another open of the same bytes is `begin` on it: the same edit gives the same
/// written bytes, dropped claims and warnings (S1-53 diff review DD7). An edited document,
/// another source, or `save` on the document of the first `begin` is refused.
#[test]
fn reuse_is_begin_on_another_open() {
    let bytes = source("", "/ToyPart (Toy-1)", &[]);
    let first = open(&bytes);
    let guard = begin(&first, &toy());
    let written = |guard: &Guard, doc: &mut Document| {
        edit_info(doc, |dict| {
            dict.insert(Name::new("ToyMissing"), Object::Bool(true));
        });
        guard
            .save(doc, &preserve(OnBreak::Drop), &SaveOptions::default())
            .unwrap()
    };
    let mut fresh = open(&bytes);
    let began = written(&begin(&fresh, &toy()), &mut fresh);
    let mut again = open(&bytes);
    let reused = guard.reuse(&again).unwrap();
    let kept = written(&reused, &mut again);
    assert_eq!(kept.saved.bytes, began.saved.bytes);
    assert_eq!(kept.dropped, began.dropped);
    assert_eq!(kept.warnings, began.warnings);
    assert_dropped(&kept);

    let mut first = first;
    let result = reused.save(
        &mut first,
        &preserve(OnBreak::Refuse),
        &SaveOptions::default(),
    );
    assert_eq!(refused(result).code, GUARD);
    let other = open(&source("", "/ToyPart (Toy-1) /Title (other)", &[]));
    assert_eq!(refused(guard.reuse(&other)).code, GUARD);
    let mut edited = open(&bytes);
    edited
        .set_trailer(Name::new("ToyKey"), Some(Object::Int(1)))
        .unwrap();
    assert_eq!(refused(guard.reuse(&edited)).code, GUARD);
    // The same bytes under other open limits or another repair set: another document.
    let smaller = CosLimits {
        depth: CosLimits::default().depth - 1,
        ..CosLimits::default()
    };
    let narrow = Document::open(Bytes::from(bytes.clone()), &smaller).unwrap();
    assert_eq!(refused(guard.reuse(&narrow)).code, GUARD);
    let repaired = Document::open_with(
        Bytes::from(bytes.clone()),
        &CosLimits::default(),
        Repair::gs(),
    )
    .unwrap();
    assert_eq!(refused(guard.reuse(&repaired)).code, GUARD);
}

// --- 2. Т34 ---

#[test]
fn broken_compares_rules_not_counts() {
    let bytes = source("", "/ToyPart (Toy-1) /ToyError [1]", &[]);
    let mut doc = open(&bytes);
    let guard = begin(&doc, &toy());
    edit_info(&mut doc, |dict| {
        dict.remove(b"ToyError");
        dict.insert(Name::new("ToyMissing"), Object::Bool(true));
    });
    let error = refused(guard.save(
        &mut doc,
        &preserve(OnBreak::Refuse),
        &SaveOptions::default(),
    ));
    assert_eq!(error.code, BROKEN);
    let broken: BTreeSet<_> = error.broken.iter().copied().collect();
    assert_eq!(broken, BTreeSet::from([(TOY.name, "toy.missing")]));

    let mut doc = open(&bytes);
    let guard = begin(&doc, &toy());
    edit_info(&mut doc, |dict| {
        let pages = vec![Object::Int(1), Object::Int(2)];
        dict.insert(Name::new("ToyError"), Object::Array(pages));
    });
    guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();

    // `unchecked` правила `Should` вердикт не меняет — и заявку не ломает.
    let mut doc = open(&bytes);
    let guard = begin(&doc, &toy());
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("ToyUnread"), Object::Bool(true));
    });
    let preserved = guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();
    assert!(preserved.dropped.is_empty());
}

// --- 3, 4. Refuse и Drop ---

/// Итог снятия заявки `toy`: снята, предупреждение, выход без заявки.
fn assert_dropped(preserved: &Preserved) {
    assert_eq!(preserved.dropped, [toy_claim()]);
    let codes: Vec<_> = preserved.warnings.iter().map(|note| note.code).collect();
    assert_eq!(codes, [DROPPED]);
    let out = reopen(&preserved.saved);
    let report = check(&out, &DONE, &Options::default()).unwrap();
    assert_eq!(report.verdict, Verdict::NotClaimed);
}

/// Исходник с заявкой `toy`, `begin` и правка, которая ломает `toy.missing`.
fn broken_toy() -> (Document, Guard) {
    let mut doc = open(&source("", "/ToyPart (Toy-1)", &[]));
    let guard = begin(&doc, &toy());
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("ToyMissing"), Object::Bool(true));
    });
    (doc, guard)
}

#[test]
fn refuse_keeps_edits_then_drop() {
    let (mut doc, guard) = broken_toy();
    let error = refused(guard.save(
        &mut doc,
        &preserve(OnBreak::Refuse),
        &SaveOptions::default(),
    ));
    assert_eq!(error.code, BROKEN);
    // Поломку нашла проверка в памяти до записи: выход не писался.
    assert!(error.message.contains("by the edit"), "{}", error.message);
    let info = doc.info().unwrap();
    assert_eq!(info.get(b"ToyMissing"), Some(&Object::Bool(true)));
    let stamp = info.get(b"ModDate").cloned();
    assert_eq!(stamp, Some(Object::Str(day().pdf().unwrap())));

    let preserved = guard
        .save(&mut doc, &preserve(OnBreak::Drop), &SaveOptions::default())
        .unwrap();
    assert_dropped(&preserved);
    let out = reopen(&preserved.saved);
    assert_eq!(out.info().unwrap().get(b"ModDate").cloned(), stamp);
}

#[test]
fn drop_at_once() {
    let (mut doc, guard) = broken_toy();
    let preserved = guard
        .save(&mut doc, &preserve(OnBreak::Drop), &SaveOptions::default())
        .unwrap();
    assert_dropped(&preserved);
    let out = reopen(&preserved.saved);
    assert_eq!(
        out.info().unwrap().get(b"ModDate"),
        Some(&Object::Str(day().pdf().unwrap()))
    );
}

// --- 5, 6. Отказ до записи: документ — как после правки вызывающего ---

#[test]
fn maintain_error_rolls_back_its_batch() {
    let mut doc = open(&source("", "/ToyPart (Toy-1)", &[]));
    let guard = begin(&doc, &toy());
    doc.set_trailer(Name::new("Info"), None).unwrap();
    let changed: Vec<ObjId> = doc.store().changed().collect();
    let trailer = doc.store().trailer().clone();
    let error = refused(guard.save(
        &mut doc,
        &preserve(OnBreak::Refuse),
        &SaveOptions::default(),
    ));
    assert_eq!(error.code, "toy.info");
    assert_eq!(doc.store().changed().collect::<Vec<_>>(), changed);
    assert_eq!(doc.store().trailer(), &trailer);

    // `maintain` записал `/ModDate` и отказал: запись откатывается.
    let mut doc = open(&source("", "/ToyPart (Toy-1)", &[]));
    let guard = begin(&doc, &[&FAILING]);
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("Title"), Object::Str(b"t".to_vec()));
    });
    let changed: Vec<ObjId> = doc.store().changed().collect();
    let info = doc.info().unwrap().clone();
    let error = refused(guard.save(
        &mut doc,
        &preserve(OnBreak::Refuse),
        &SaveOptions::default(),
    ));
    assert_eq!(error.code, FAULTY);
    assert_eq!(doc.store().changed().collect::<Vec<_>>(), changed);
    assert_eq!(doc.info(), Some(&info));
}

#[test]
fn date_without_zone_touches_nothing() {
    let mut doc = open(&source("", "/ToyPart (Toy-1)", &[]));
    let guard = begin(&doc, &toy());
    edit_contents(&mut doc);
    let changed: Vec<ObjId> = doc.store().changed().collect();
    let preserve = Preserve {
        date: Date::new(2026, 12, 5, 10, 0, 0, None).unwrap(),
        on_break: OnBreak::Drop,
    };
    let error = refused(guard.save(&mut doc, &preserve, &SaveOptions::default()));
    assert_eq!(error.code, ifpdf_conform::date::CODE);
    assert_eq!(doc.store().changed().collect::<Vec<_>>(), changed);
    assert!(doc.info().unwrap().get(b"ModDate").is_none());
}

// --- 7. Вид правки ---

/// `/ToyEdit` `/Info` выхода после правки `edit` файла с потоком `/Metadata` (объект 6).
fn toy_edit(edit: impl FnOnce(&mut Document)) -> Option<Object> {
    let xmp = stream_object(b"<x/>", "/Type /Metadata /Subtype /XML");
    let mut doc = open(&source("/Metadata 6 0 R", "/ToyPart (Toy-1)", &[xmp]));
    let guard = begin(&doc, &toy());
    edit(&mut doc);
    let preserved = guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();
    let out = reopen(&preserved.saved);
    out.info().unwrap().get(b"ToyEdit").cloned()
}

/// Поток `/Metadata` каталога без `/Type` — метаданные (Т31; случай 13б брифа П2б).
#[test]
fn edit_kind_catalog_metadata_without_type() {
    let xmp = stream_object(b"<x/>", "/Subtype /XML");
    let mut doc = open(&source("/Metadata 6 0 R", "/ToyPart (Toy-1)", &[xmp]));
    let guard = begin(&doc, &toy());
    let mut dict = Dict::default();
    dict.insert(Name::new("Subtype"), name("XML"));
    doc.put(
        METADATA,
        Put::Stream {
            dict,
            data: plain(b"<y/>"),
        },
    )
    .unwrap();
    let preserved = guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();
    let out = reopen(&preserved.saved);
    assert_eq!(out.info().unwrap().get(b"ToyEdit"), None);
}

#[test]
fn edit_kind_content_or_metadata() {
    let content = Some(name("Content"));
    assert_eq!(toy_edit(edit_contents), content);
    assert_eq!(
        toy_edit(|doc| {
            let info = doc.info().unwrap().clone();
            doc.put(INFO, Put::Object(Object::Dict(info))).unwrap();
        }),
        None
    );
    assert_eq!(
        toy_edit(|doc| {
            let stream = Put::Stream {
                dict: metadata_dict(),
                data: plain(b"<y/>"),
            };
            doc.put(METADATA, stream).unwrap();
        }),
        None
    );
    // Новый поток метаданных и каталог, у которого изменён только `/Metadata`.
    assert_eq!(
        toy_edit(|doc| {
            let stream = Put::Stream {
                dict: metadata_dict(),
                data: plain(b"<z/>"),
            };
            let id = doc.add(stream).unwrap();
            let root = doc.store().root().unwrap();
            doc.edit(root, |put| {
                if let Put::Object(Object::Dict(catalog)) = put {
                    catalog.insert(Name::new("Metadata"), Object::Ref(id));
                }
                Ok(())
            })
            .unwrap();
        }),
        None
    );
    assert_eq!(
        toy_edit(|doc| doc
            .set_trailer(Name::new("ToyKey"), Some(Object::Int(1)))
            .unwrap()),
        content
    );
    // Каталог изменён не только в `/Metadata`.
    assert_eq!(
        toy_edit(|doc| {
            let root = doc.store().root().unwrap();
            doc.edit(root, |put| {
                if let Put::Object(Object::Dict(catalog)) = put {
                    catalog.insert(Name::new("ToyCat"), Object::Int(1));
                }
                Ok(())
            })
            .unwrap();
        }),
        content
    );
}

#[test]
fn no_edits_keep_info_bytes() {
    let bytes = source("", "/ToyPart (Toy-1)", &[]);
    let mut doc = open(&bytes);
    let guard = begin(&doc, &toy());
    let preserved = guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();
    let raw_info = |doc: &Document| {
        let id = doc
            .store()
            .trailer()
            .get(b"Info")
            .and_then(Object::as_ref_id)
            .unwrap();
        let file = doc.store().file().unwrap();
        file.raw_value(id).unwrap().unwrap().into_owned()
    };
    assert_eq!(raw_info(&reopen(&preserved.saved)), raw_info(&open(&bytes)));
}

// --- 8. identify — один раз ---

#[test]
fn check_identifies_once() {
    let doc = open(&source("", "/ToyPart (Toy-1)", &[]));
    let report = check(&doc, &COUNTING, &Options::default()).unwrap();
    assert_eq!(report.verdict, Verdict::Conforms);
    assert_eq!(IDENTIFY.load(Ordering::SeqCst), 1);
}

// --- 9. Повторная проверка выхода ---

#[test]
fn written_layout_is_checked() {
    let bytes = source("", "/LayoutPart (Layout-1)", &[]);
    let doc = open(&bytes);
    let sets: [&dyn RuleSet; 1] = [&LAYOUT_SET];
    let parts: [&'static Part; 1] = [&LAYOUT];
    let compact = SaveOptions {
        layout: Layout::Compact,
        ..SaveOptions::default()
    };
    let classic = SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    };
    let limits = Limits::default();
    let error = refused(write_checked(
        &doc,
        &sets,
        &Expect::Conforms(&parts),
        &compact,
        &limits,
    ));
    assert_eq!(error.code, WRITER);
    let written = write_checked(&doc, &sets, &Expect::Conforms(&parts), &classic, &limits).unwrap();
    let verdicts: Vec<_> = written
        .reports
        .iter()
        .map(|report| report.verdict)
        .collect();
    assert_eq!(verdicts, [Verdict::Conforms]);

    let mut doc = open(&bytes);
    let guard = begin(&doc, &[&LAYOUT_SET]);
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("Title"), Object::Str(b"t".to_vec()));
    });
    let error = refused(guard.save(&mut doc, &preserve(OnBreak::Drop), &compact));
    assert_eq!(error.code, BROKEN);
    assert!(error.message.contains("by the write"), "{}", error.message);
    assert_eq!(error.broken, [(LAYOUT.name, "layout.no_xref_stream")]);
}

// --- 10. Т32 ---

#[test]
fn edited_metadata_is_written_unfiltered() {
    let flate = stream_object(
        &zlib(b"<x/>"),
        "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
    );
    let mut doc = open(&source("/Metadata 6 0 R", "/ToyPart (Toy-1)", &[flate]));
    let guard = begin(&doc, &toy());
    let packet = b"<x:xmpmeta new/>";
    let stream = Put::Stream {
        dict: metadata_dict(),
        data: plain(packet),
    };
    doc.put(METADATA, stream).unwrap();
    let compress = SaveOptions {
        compress: true,
        ..SaveOptions::default()
    };
    let preserved = guard
        .save(&mut doc, &preserve(OnBreak::Refuse), &compress)
        .unwrap();
    let (dict, data) = metadata(&reopen(&preserved.saved));
    assert!(dict.get(b"Filter").is_none());
    assert_eq!(data, packet);
}

#[test]
fn dropped_claim_metadata_is_written_unfiltered() {
    let flate = stream_object(
        &zlib(b"<x/>"),
        "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
    );
    let mut doc = open(&source(
        "/Metadata 6 0 R",
        "/LayoutPart (Layout-1)",
        &[flate],
    ));
    let guard = begin(&doc, &[&LAYOUT_SET]);
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("LayoutBreak"), Object::Bool(true));
    });
    let compress = SaveOptions {
        compress: true,
        ..SaveOptions::default()
    };
    let preserved = guard
        .save(&mut doc, &preserve(OnBreak::Drop), &compress)
        .unwrap();
    let dropped: Vec<_> = preserved.dropped.iter().map(|claim| claim.part).collect();
    assert_eq!(dropped, [&LAYOUT]);
    let (dict, data) = metadata(&reopen(&preserved.saved));
    assert!(dict.get(b"Filter").is_none());
    assert_eq!(data, DROPPED_XMP);
}

// --- 11. Две заявки ---

#[test]
fn two_claims_drop_one() {
    let mut doc = open(&source("", "/ToyPart (Toy-1) /LayoutPart (Layout-1)", &[]));
    let guard = begin(&doc, &[&DONE, &LAYOUT_SET]);
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("ToyError"), Object::Array(vec![Object::Int(1)]));
    });
    let preserved = guard
        .save(&mut doc, &preserve(OnBreak::Drop), &SaveOptions::default())
        .unwrap();
    assert_eq!(preserved.dropped, [toy_claim()]);
    let sets: Vec<_> = preserved.reports.iter().map(|report| report.set).collect();
    assert_eq!(sets, ["layout"]);
    let claims: Vec<_> = preserved.reports[0]
        .claims
        .iter()
        .map(|claim| claim.part)
        .collect();
    assert_eq!(claims, [&LAYOUT]);
}

// --- 12. Файл без заявок ---

#[test]
fn no_claims_is_write_checked() {
    let mut doc = open(&source("", "/Title (t)", &[]));
    let guard = begin(&doc, &toy());
    edit_contents(&mut doc);
    let preserved = guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();
    let sets: [&dyn RuleSet; 1] = [&DONE];
    let written = write_checked(
        &doc,
        &sets,
        &Expect::NoNew(&[]),
        &SaveOptions::default(),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(&*preserved.saved.bytes, &*written.saved.bytes);
    assert!(preserved.reports.is_empty());
    assert!(preserved.dropped.is_empty() && preserved.warnings.is_empty());
    let out = reopen(&preserved.saved);
    let info = out.info().unwrap();
    assert!(info.get(b"ModDate").is_none() && info.get(b"ToyEdit").is_none());
}

// --- 13. Вход с починкой ---

#[test]
fn repaired_input_is_noted() {
    let bytes = source("", "/ToyPart (Toy-1)", &[]);
    let intact = check(&open(&bytes), &DONE, &Options::default()).unwrap();
    // `startxref` — внутрь тела каталога.
    let value = position(&bytes, b"startxref\n").unwrap() + b"startxref\n".len();
    let end = value + position(&bytes[value..], b"\n").unwrap();
    let inside = position(&bytes, b"/Type /Catalog").unwrap();
    let mut broken = bytes[..value].to_vec();
    broken.extend_from_slice(inside.to_string().as_bytes());
    broken.extend_from_slice(&bytes[end..]);
    let doc =
        Document::open_with(Bytes::from(broken), &CosLimits::default(), Repair::gs()).unwrap();
    assert!(doc.repaired());
    let report = check(&doc, &DONE, &Options::default()).unwrap();
    let codes: Vec<_> = report.notes.iter().map(|note| note.code).collect();
    assert_eq!(codes.first(), Some(&REPAIRED), "{codes:?}");
    assert_eq!(report.verdict, intact.verdict);
    assert!(intact.notes.iter().all(|note| note.code != REPAIRED));
}

// --- Ревью диффа П2: заявка не снята или пропала; отчёты выхода по всем правилам ---

#[test]
fn claim_not_dropped_or_gone_is_writer_error() {
    let mut doc = open(&source("", "/ToyPart (Toy-1)", &[]));
    let guard = begin(&doc, &[&STUCK]);
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("ToyMissing"), Object::Bool(true));
    });
    let error = refused(guard.save(&mut doc, &preserve(OnBreak::Drop), &SaveOptions::default()));
    assert_eq!(error.code, WRITER);
    assert!(
        error.message.contains("is not dropped"),
        "{}",
        error.message
    );

    let claimed = check(
        &open(&source("", "/ToyPart (Toy-1)", &[])),
        &DONE,
        &Options::default(),
    )
    .unwrap();
    let sets: [&dyn RuleSet; 1] = [&DONE];
    let error = refused(write_checked(
        &open(&source("", "/Title (t)", &[])),
        &sets,
        &Expect::NoNew(&[claimed]),
        &SaveOptions::default(),
        &Limits::default(),
    ));
    assert_eq!(error.code, WRITER);
    assert!(error.message.contains("was lost"), "{}", error.message);
}

/// Отчёт выхода `report` и полная проверка перечитанного `saved` той же части: вердикт и
/// правила находок и `unchecked` совпадают.
fn same_as_full(report: &Report, saved: &Saved) {
    let options = Options {
        part: report.part,
        ..Options::default()
    };
    let full = check(&reopen(saved), &FULL, &options).unwrap();
    let rules = |report: &Report| {
        let found: BTreeSet<_> = report.findings.iter().map(|f| (f.rule, f.level)).collect();
        let unchecked: BTreeSet<_> = report.unchecked.iter().map(|u| u.rule).collect();
        (report.verdict, found, unchecked)
    };
    assert_eq!(rules(report), rules(&full));
}

#[test]
fn written_reports_cover_all_rules() {
    let bytes = source("", "/ToyPart (Toy-1) /ToyWarn true", &[]);
    let sets: Vec<&'static dyn RuleSet> = vec![&FULL];
    // Правок нет: обходы вне `Document`, `Objects`, `Bytes` — из отчёта «до».
    let mut doc = open(&bytes);
    let guard = begin(&doc, &sets);
    let preserved = guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();
    same_as_full(&preserved.reports[0], &preserved.saved);
    // Правка: из проверки в памяти шага 3.
    edit_info(&mut doc, |dict| {
        dict.insert(Name::new("Title"), Object::Str(b"t".to_vec()));
    });
    let preserved = guard
        .save(
            &mut doc,
            &preserve(OnBreak::Refuse),
            &SaveOptions::default(),
        )
        .unwrap();
    same_as_full(&preserved.reports[0], &preserved.saved);
    // `write_checked`: проверка `doc` по обходам вне `WRITTEN`.
    let before = check(&doc, &FULL, &Options::default()).unwrap();
    let sets: [&dyn RuleSet; 1] = [&FULL];
    let written = write_checked(
        &doc,
        &sets,
        &Expect::NoNew(&[before]),
        &SaveOptions::default(),
        &Limits::default(),
    )
    .unwrap();
    same_as_full(&written.reports[0], &written.saved);
    assert_eq!(written.reports[0].verdict, Verdict::Undetermined);
}
