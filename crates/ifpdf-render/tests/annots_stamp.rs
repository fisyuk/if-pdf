//! Рендер выхода операции аннотаций (бриф S1-57, П1, проверка «Рендер (а)»): снятые
//! аннотации исчезают из печати, оставленные рисуются как прежде. Входы — синтетика
//! `crates/ifpdf-content/tests/edit_annots_inputs/mod.rs` без признаков компоновщика
//! (без `Highlight`, `/CA`, `/ca`, `/BM` у аннотаций); тест утверждает равенство
//! `compositor_enabled` сторон.
#[path = "../../ifpdf-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

use std::collections::BTreeSet;

use ifpdf_content::edit::annots::{self, Annotations, Purpose, Types};
use ifpdf_model::{
    Bytes, Document, EditOptions, Layout, Limits, Name, ObjId, Object, Put, SaveOptions,
};
use ifpdf_render::{Composes, Options, Plates, render};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("вход открывается")
}

/// Запись и чтение заново: рендер — у выхода как файла.
fn reopen(doc: &Document) -> Document {
    let saved = doc
        .save(&SaveOptions {
            layout: Layout::Classic,
            compress: false,
            ..SaveOptions::default()
        })
        .expect("запись");
    open(&saved.bytes)
}

/// Пластины страницы 1 и решение о компоновщике.
fn rendered(doc: &Document, annotations: bool) -> (Plates, bool) {
    let page = doc.page(1).expect("страница").expect("читается");
    let mut options = Options::new(72);
    options.annotations = annotations;
    let plates = render(doc, &page, &options).expect("рендер").plates;
    let composes = Composes::new(doc, annotations)
        .expect("слои")
        .page(&page)
        .expect("компоновщик");
    (plates, composes)
}

/// Пластины страницы 1 с аннотациями в «черновике»: неготовое (`AnnotationSynth` вида
/// поля со шрифтом из `/DR`) пропускается — для положительного контроля.
fn drafted(doc: &Document) -> Plates {
    let page = doc.page(1).expect("страница").expect("читается");
    let mut options = Options::new(72);
    options.annotations = true;
    options.draft = true;
    render(doc, &page, &options).expect("рендер").plates
}

fn run(input: &inputs::Input, keep: Types) -> Document {
    let mut doc = open(&input.bytes);
    let plan = Annotations {
        keep,
        stamp: Types::None,
        purpose: Purpose::Print,
    };
    annots::apply(&mut doc, &plan, &EditOptions::default()).expect("операция");
    reopen(&doc)
}

/// Входы без признаков компоновщика.
fn inputs() -> Vec<(&'static str, inputs::Input)> {
    vec![
        ("types", inputs::types_without(&["Highlight"])),
        ("flags", inputs::flags()),
        ("widgets", inputs::widgets()),
        ("pairs", inputs::pairs()),
    ]
}

/// Снять всё (`keep: None, stamp: None`): печать выхода = вход без аннотаций, 0 уровней.
#[test]
fn drop_all_renders_as_without_annotations() {
    for (name, input) in inputs() {
        let source = open(&input.bytes);
        let out = run(&input, Types::None);
        let (got, got_composes) = rendered(&out, true);
        let (want, want_composes) = rendered(&source, false);
        assert_eq!(got_composes, want_composes, "{name}: компоновщик");
        assert!(got == want, "{name}: пластины выхода и входа без аннотаций");
        // Положительный контроль: у входа аннотации печатаются.
        assert!(
            drafted(&source) != want,
            "{name}: у входа аннотации не видны"
        );
    }
}

/// Входу ставится `Hidden` (бит 2 `/F`) у аннотаций `ids` правкой хранилища.
fn hide(input: &inputs::Input, ids: &BTreeSet<u32>) -> Document {
    let mut doc = open(&input.bytes);
    doc.edit_pages(|edit| {
        for id in ids {
            edit.batch().edit(ObjId::new(*id, 0), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    let flags = match dict.get(b"F") {
                        Some(Object::Int(flags)) => *flags,
                        _ => 0,
                    };
                    dict.insert(Name::new("F"), Object::Int(flags | 2));
                }
                Ok(())
            })?;
        }
        Ok(())
    })
    .expect("близнец");
    reopen(&doc)
}

/// Снять часть (`keep: Only{Square, Text}`, `stamp: None`): печать выхода = печать
/// близнеца, где прочие аннотации скрыты.
#[test]
fn drop_part_renders_as_hidden_twin() {
    let keep: BTreeSet<Name> = ["Square", "Text"].into_iter().map(Name::new).collect();
    for (name, input) in inputs() {
        let others: BTreeSet<u32> = input
            .annots
            .iter()
            .filter(|a| !keep.contains(&Name::new(a.subtype.as_str())))
            .map(|a| a.id)
            .collect();
        let twin = hide(&input, &others);
        let out = run(&input, Types::Only(keep.clone()));
        let (got, got_composes) = rendered(&out, true);
        let (want, want_composes) = rendered(&twin, true);
        assert_eq!(got_composes, want_composes, "{name}: компоновщик");
        assert!(got == want, "{name}: пластины выхода и близнеца");
    }
}

/// Посадка 2, рендер (а): режим gs `-dPreserveAnnots=false` — `render(выход, true)` =
/// `render(вход, true)`, 0 уровней, на входах с одинаковым признаком компоновщика сторон
/// (тест это утверждает). Видимые впечатаны, невидимые сняты.
#[test]
fn stamp_all_renders_as_input() {
    let plan = Annotations::gs(&annots::GsKeys {
        preserve: false,
        ..annots::GsKeys::default()
    });
    for (name, input) in [
        ("types", inputs::types_without(&["Highlight"])),
        ("pairs", inputs::pairs()),
        ("order", inputs::order()),
        ("geom", inputs::geom()),
        ("flags без Link без вида", inputs::flags_with(false)),
    ] {
        let source = open(&input.bytes);
        let mut doc = open(&input.bytes);
        let report = annots::apply(&mut doc, &plan, &EditOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(
            report.stamped.values().sum::<usize>() > 0,
            "{name}: {report:?}"
        );
        let out = reopen(&doc);
        assert!(
            out.page(1)
                .expect("страница")
                .expect("читается")
                .dict()
                .get(b"Annots")
                .is_none(),
            "{name}: /Annots снят"
        );
        let (got, got_composes) = rendered(&out, true);
        let (want, want_composes) = rendered(&source, true);
        assert_eq!(got_composes, want_composes, "{name}: компоновщик");
        assert!(got == want, "{name}: пластины выхода и входа");
        assert!(
            drafted(&source) != rendered(&source, false).0,
            "{name}: у входа аннотации видны"
        );
    }
}

// ------------------------------------------------------------ посадка 2: случаи (а)

/// Впечатать всё в режиме gs `-dPreserveAnnots=false` (при `View` — с `-dPrinted=false`);
/// выход — записанный и перечитанный.
fn stamp(bytes: &[u8], purpose: Purpose) -> (Document, annots::Report) {
    let mut plan = Annotations::gs(&annots::GsKeys {
        preserve: false,
        ..annots::GsKeys::default()
    });
    plan.purpose = purpose;
    let mut doc = open(bytes);
    let report = annots::apply(&mut doc, &plan, &EditOptions::default())
        .unwrap_or_else(|e| panic!("операция: {e:?}"));
    (reopen(&doc), report)
}

/// Признак компоновщика сторон: одинаков — пластины равны; иначе — класс «компоновщик»
/// (бриф S1-57, П2 шаг 6), тест утверждает именно пару `(вход, выход)`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sides {
    Same,
    Class(bool, bool),
}

/// Печать выхода против печати входа; положительный контроль — у входа аннотации видны.
fn check(name: &str, bytes: &[u8], sides: Sides) -> annots::Report {
    let source = open(bytes);
    let (out, report) = stamp(bytes, Purpose::Print);
    assert!(
        report.stamped.values().sum::<usize>() > 0,
        "{name}: ничего не впечатано: {report:?}"
    );
    assert!(
        out.page(1)
            .expect("страница")
            .expect("читается")
            .dict()
            .get(b"Annots")
            .is_none(),
        "{name}: /Annots снят"
    );
    let (got, got_composes) = rendered(&out, true);
    let (want, want_composes) = rendered(&source, true);
    match sides {
        Sides::Same => {
            assert_eq!(
                (want_composes, got_composes),
                (want_composes, want_composes),
                "{name}: признак компоновщика сторон"
            );
            assert!(got == want, "{name}: пластины выхода и входа");
        }
        Sides::Class(input, output) => {
            assert_eq!(
                (want_composes, got_composes),
                (input, output),
                "{name}: класс «компоновщик»"
            );
        }
    }
    assert!(
        drafted(&source) != rendered(&source, false).0,
        "{name}: у входа аннотации видны"
    );
    report
}

/// Одна `Square` с видом `ap_extra` (словарь потока) и данными `data`; `page_extra` —
/// ключи страницы, `annot_extra` — аннотации.
fn single(page_extra: &str, ap_dict: &str, data: &[u8], annot_extra: &str) -> Vec<u8> {
    let mut d = inputs::Doc::new();
    d.page_extra = page_extra.to_string();
    let ap = d.add(inputs::stream(ap_dict, data));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [40 50 100 90] /F 4 {annot_extra} \
             /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    d.build("").bytes
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>";
const SQUARE: &[u8] = b"0.25 0.5 0.75 rg 2 2 16 16 re f";

/// Страница и вид: `/Rotate`, `/UserUnit`, `/CropBox`, `/Matrix` с `/BBox` вне начала,
/// вид из `/AS`, вид без `/Subtype` (Т8), `BM /Multiply` внутри вида, `/Group /CS`
/// страницы, `/OC` вкл. и выкл.
#[test]
fn stamp_cases_render_as_input() {
    let mut cases: Vec<(String, Vec<u8>, Sides)> = Vec::new();
    for rotate in [90, 180, 270] {
        cases.push((
            format!("/Rotate {rotate}"),
            single(&format!("/Rotate {rotate}"), FORM, SQUARE, ""),
            Sides::Same,
        ));
    }
    cases.push((
        "/UserUnit 2".into(),
        single("/UserUnit 2", FORM, SQUARE, ""),
        Sides::Same,
    ));
    cases.push((
        "/CropBox со смещением".into(),
        single("/CropBox [15 12 190 195]", FORM, SQUARE, ""),
        Sides::Same,
    ));
    cases.push((
        "/Matrix поворота, /BBox вне начала".into(),
        single(
            "",
            "/Type /XObject /Subtype /Form /BBox [5 5 45 25] /Matrix [0 1 -1 0 30 5] \
             /Resources << >>",
            b"0.25 0.5 0.75 rg 0 0 50 30 re f 1 0 0 rg 6 6 10 10 re f",
            "",
        ),
        Sides::Same,
    ));
    cases.push((
        "вид без /Subtype".into(),
        single("", "/BBox [0 0 20 20] /Resources << >>", SQUARE, ""),
        Sides::Same,
    ));
    cases.push((
        "BM /Multiply внутри вида".into(),
        single(
            "",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
             /Resources << /ExtGState << /G << /BM /Multiply >> >> >>",
            b"/G gs 0.25 0.5 0.75 rg 2 2 16 16 re f",
            "",
        ),
        Sides::Same,
    ));
    cases.push((
        "/Group /CS страницы".into(),
        single(
            "/Group << /S /Transparency /CS /DeviceRGB >>",
            FORM,
            SQUARE,
            "",
        ),
        Sides::Same,
    ));
    // Вид из `/AS`-состояния.
    {
        let mut d = inputs::Doc::new();
        let (on, off) = (d.ap(1, ""), d.ap(2, ""));
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /V /On /AS /On /F 4 \
                 /Rect [40 50 60 70] /AP << /N << /On {on} 0 R /Off {off} 0 R >> >> >>"
            ),
            "Widget",
            Some(1),
            true,
        );
        cases.push(("вид из /AS".into(), d.build("").bytes, Sides::Same));
    }
    // `/OC` аннотации: слой выключен (вход `oc`) и включён.
    cases.push(("/OC выкл.".into(), inputs::oc().bytes, Sides::Same));
    {
        let mut d = inputs::Doc::new();
        let ocg = d.add(b"<< /Type /OCG /Name (on) >>".to_vec());
        d.cat_extra = format!("/OCProperties << /OCGs [{ocg} 0 R] /D << /ON [{ocg} 0 R] >> >>");
        let ap = d.ap(1, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /OC {ocg} 0 R \
                 /AP << /N {ap} 0 R >> >>"
            ),
            "Square",
            Some(1),
            true,
        );
        cases.push(("/OC вкл.".into(), d.build("").bytes, Sides::Same));
    }
    // Классы «компоновщик»: признак есть у входа и нет у выхода — `Highlight` и `/CA 0.5`
    // в PDF 1.7; у выхода и нет у входа — вид с изолированной группой и выбиванием.
    {
        let mut d = inputs::Doc::new();
        let ap = d.ap(1, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Highlight /Rect [40 50 60 70] /F 4 \
                 /QuadPoints [40 70 60 70 40 50 60 50] /AP << /N {ap} 0 R >> >>"
            ),
            "Highlight",
            Some(1),
            true,
        );
        cases.push((
            "Highlight".into(),
            d.build("").bytes,
            Sides::Class(true, false),
        ));
    }
    cases.push((
        "/CA 0.5 в PDF 1.7".into(),
        single("", FORM, SQUARE, "/CA 0.5"),
        Sides::Class(true, false),
    ));
    cases.push((
        "/Group изолированная с выбиванием".into(),
        single(
            "",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >> \
             /Group << /S /Transparency /I true /K true >>",
            SQUARE,
            "",
        ),
        Sides::Class(false, true),
    ));
    // `widgets` без `Tx` без вида; вид со шрифтом только в `/DR` рендер входа не рисует
    // (`NotReady`, его ожидание — только (б)): у входа он скрыт.
    {
        let widgets = inputs::widgets_with(false);
        let twin = hide(&widgets, &BTreeSet::from([widgets.by_view(7)]));
        let bytes = twin
            .save(&SaveOptions {
                layout: Layout::Classic,
                compress: false,
                ..SaveOptions::default()
            })
            .expect("запись")
            .bytes
            .to_vec();
        cases.push(("widgets без Tx без вида".into(), bytes, Sides::Same));
    }
    for (name, bytes, sides) in &cases {
        let report = check(name, bytes, *sides);
        let opacity = report
            .warnings
            .iter()
            .any(|w| w.code == "annots.opacity_1x");
        assert_eq!(
            opacity,
            name.starts_with("/CA"),
            "{name}: annots.opacity_1x"
        );
    }
}

/// Общий вид у трёх аннотаций: в ресурсах страницы — одно имя, вызовов `Do` — три;
/// поток вида — прежний объект.
#[test]
fn shared_view_is_one_name() {
    let mut d = inputs::Doc::new();
    let ap = d.ap(1, "");
    for x in [20, 80, 140] {
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [{x} 50 {} 70] /F 4 \
                 /AP << /N {ap} 0 R >> >>",
                x + 20
            ),
            "Square",
            Some(1),
            true,
        );
    }
    let bytes = d.build("").bytes;
    let (out, _) = stamp(&bytes, Purpose::Print);
    let page = out.page(1).expect("страница").expect("читается");
    let resources = match page.dict().get(b"Resources") {
        Some(Object::Dict(dict)) => dict.clone(),
        Some(Object::Ref(id)) => match out.get(*id).expect("ресурсы").as_deref().map(|p| &p.body)
        {
            Some(ifpdf_model::Body::Object(Object::Dict(dict))) => dict.clone(),
            other => panic!("ресурсы: {other:?}"),
        },
        other => panic!("ресурсы: {other:?}"),
    };
    let xobjects = match resources.get(b"XObject") {
        Some(Object::Dict(dict)) => dict.clone(),
        other => panic!("/XObject: {other:?}"),
    };
    let views: Vec<_> = xobjects
        .iter()
        .filter(|(_, value)| **value == Object::Ref(ObjId::new(ap, 0)))
        .collect();
    assert_eq!(views.len(), 1, "одно имя вида: {xobjects:?}");
    let name = views[0].0.as_bytes().to_vec();
    let mut call = b"/".to_vec();
    call.extend_from_slice(&name);
    call.extend_from_slice(b" Do");
    // Запись без сжатия: новые части содержимого читаются как есть.
    let text = out
        .save(&SaveOptions {
            layout: Layout::Classic,
            compress: false,
            ..SaveOptions::default()
        })
        .expect("запись")
        .bytes
        .to_vec();
    let calls = text
        .windows(call.len())
        .filter(|w| *w == call.as_slice())
        .count();
    assert_eq!(calls, 3, "три вызова вида");
    check("общий вид", &bytes, Sides::Same);
}

/// Входу ставится `/F` по номерам аннотаций правкой хранилища; выход перечитан.
fn with_flags(bytes: &[u8], flags: &[(u32, i64)]) -> Document {
    let mut doc = open(bytes);
    doc.edit_pages(|edit| {
        for (id, value) in flags {
            edit.batch().edit(ObjId::new(*id, 0), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("F"), Object::Int(*value));
                }
                Ok(())
            })?;
        }
        Ok(())
    })
    .expect("близнец");
    reopen(&doc)
}

/// Экран (`purpose: View`, режим gs `-dPreserveAnnots=false -dPrinted=false`): печать
/// выхода = печать близнеца, где у видимых на экране (табл. 167: без `Hidden` и `NoView`)
/// `/F` = `Print`, у прочих — `Hidden`.
#[test]
fn view_stamp_renders_as_print_twin() {
    let input = inputs::flags_with(false);
    let source = open(&input.bytes);
    let mut twin = Vec::new();
    for annot in &input.annots {
        let dict = match source
            .get(ObjId::new(annot.id, 0))
            .expect("объект")
            .as_deref()
        {
            Some(parsed) => match &parsed.body {
                ifpdf_model::Body::Object(Object::Dict(dict)) => dict.clone(),
                other => panic!("аннотация {}: {other:?}", annot.id),
            },
            None => panic!("аннотация {}", annot.id),
        };
        let flags = match dict.get(b"F") {
            Some(Object::Int(flags)) => *flags,
            _ => 0,
        };
        let screen = flags & (2 | 32) == 0;
        twin.push((annot.id, if screen { 4 } else { 2 }));
    }
    assert!(twin.iter().any(|(_, f)| *f == 2) && twin.iter().any(|(_, f)| *f == 4));
    let twin = with_flags(&input.bytes, &twin);
    let (out, report) = stamp(&input.bytes, Purpose::View);
    assert!(report.stamped.values().sum::<usize>() > 0, "{report:?}");
    let (got, got_composes) = rendered(&out, true);
    let (want, want_composes) = rendered(&twin, true);
    assert_eq!(got_composes, want_composes, "компоновщик");
    assert!(got == want, "пластины выхода и близнеца");
    // Положительный контроль: экран и печать входа различаются.
    let (print, _) = stamp(&input.bytes, Purpose::Print);
    assert!(
        rendered(&print, true).0 != got,
        "экран и печать дают одно и то же"
    );
}

/// Часть: `keep: Only{Square}`, `stamp: All`. Оставленная после впечатываемой —
/// равенство (а); оставленная до пересекающегося `Stamp` — `annots.order`, пиксели вне
/// пересечения равны (Т7).
#[test]
fn part_stamp_keeps_order() {
    let plan = Annotations {
        keep: Types::Only(BTreeSet::from([Name::new("Square")])),
        stamp: Types::All,
        purpose: Purpose::Print,
    };
    let run = |bytes: &[u8]| {
        let mut doc = open(bytes);
        let report = annots::apply(&mut doc, &plan, &EditOptions::default()).expect("операция");
        (reopen(&doc), report)
    };
    let order = |report: &annots::Report| report.warnings.iter().any(|w| w.code == "annots.order");
    // `Stamp` раньше `Square`: порядок рисования прежний.
    let mut d = inputs::Doc::new();
    let (a1, a2) = (d.ap(1, ""), d.ap(2, ""));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [30 30 70 70] /F 4 /AP << /N {a1} 0 R >> >>"
        ),
        "Stamp",
        Some(1),
        true,
    );
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N {a2} 0 R >> >>"
        ),
        "Square",
        Some(2),
        true,
    );
    let after = d.build("");
    let (out, report) = run(&after.bytes);
    assert!(!order(&report), "{report:?}");
    assert_eq!(report.kept.values().sum::<usize>(), 1);
    assert_eq!(report.stamped.values().sum::<usize>(), 1);
    let source = open(&after.bytes);
    let (got, gc) = rendered(&out, true);
    let (want, wc) = rendered(&source, true);
    assert_eq!(gc, wc, "компоновщик");
    assert!(got == want, "пластины выхода и входа");
    // `Square` раньше `Stamp` (вход `order`): оставленная теперь над впечатанной.
    let before = inputs::order();
    let (out, report) = run(&before.bytes);
    assert!(order(&report), "{report:?}");
    let source = open(&before.bytes);
    let (got, _) = rendered(&out, true);
    let (want, _) = rendered(&source, true);
    assert!(got != want, "пересечение должно отличаться");
    // Пересечение `/Rect` [30 30 50 50] в пикселях при 72 dpi: строки сверху вниз.
    let (w, h) = (got.width as usize, got.height as usize);
    let inside = |x: usize, y: usize| {
        let (px, py) = (x as f64 + 0.5, h as f64 - (y as f64 + 0.5));
        (29.0..=51.0).contains(&px) && (29.0..=51.0).contains(&py)
    };
    for (g, wnt) in got.planes.iter().zip(&want.planes) {
        let (ifpdf_render::Samples::U8(g), ifpdf_render::Samples::U8(wnt)) =
            (&g.samples, &wnt.samples)
        else {
            panic!("8 бит");
        };
        for y in 0..h {
            for x in 0..w {
                if !inside(x, y) {
                    assert_eq!(
                        g[y * w + x],
                        wnt[y * w + x],
                        "пиксель ({x}, {y}) вне пересечения"
                    );
                }
            }
        }
    }
}

/// Т6, ревью диффа П2 (Д1, Р3): поле `Tx` без вида и без `/V` — свой вид `Empty`,
/// `stamped_empty`, печать выхода равна печати входа (рисовать нечего). То же поле с `/V`
/// рендер рисовал бы (печать входа — `NotReady`, пиксели не сравнить) — отказ
/// `annots.own_view`, а не снятие как пустого.
#[test]
fn own_without_marks_renders_as_input() {
    for value in ["", "/V (Abc)"] {
        let name = format!("поле Tx без вида {value}");
        let mut d = inputs::Doc::new();
        let ap = d.add(inputs::stream(FORM, SQUARE));
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [40 50 100 90] /F 4 \
                 /AP << /N {ap} 0 R >> >>"
            ),
            "Square",
            Some(1),
            true,
        );
        let widget = d.annot(
            format!(
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T (e) /F 4 /Rect [40 120 160 140] \
                 /MK << >> /DA (/Helv 10 Tf 0 g) {value} >>"
            ),
            "Widget",
            None,
            true,
        );
        d.fields.push(widget);
        let font = d.add(
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        );
        let bytes = d
            .build(&format!("/DR << /Font << /Helv {font} 0 R >> >>"))
            .bytes;
        let mut plan = Annotations::gs(&annots::GsKeys {
            preserve: false,
            ..annots::GsKeys::default()
        });
        plan.purpose = Purpose::Print;
        let mut doc = open(&bytes);
        let result = annots::apply(&mut doc, &plan, &EditOptions::default());
        if !value.is_empty() {
            let error = result.expect_err(&name);
            assert!(
                error.message.starts_with("annots.own_view: "),
                "{name}: {error:?}"
            );
            continue;
        }
        match result {
            Ok(report) => {
                let out = reopen(&doc);
                assert!(
                    rendered(&out, true).0 == rendered(&open(&bytes), true).0,
                    "{name}: пластины выхода и входа"
                );
                assert_eq!(
                    report.stamped_empty.get(&Name::new("Widget")),
                    Some(&1),
                    "{name}: {report:?}"
                );
            }
            Err(error) => panic!("{name}: {error:?}"),
        }
    }
}
