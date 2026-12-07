//! Синтетика П1 (бриф S1-55, «Проверки»): (а) пластины исходника и перевода, (б) выход
//! gs, (в) строение, контекст, отказы, пределы, детерминизм. Пороги — по первому прогону
//! шага 6 (`review.md`, решения координатора по двум остановкам П1 на шаге 6): (а) — E(2)
//! на 72 dpi и E(4) на 300 dpi (gs сам с собой — 4: растр глифа против заливки контура),
//! а у случаев (б) — отношение E(исходник, наш) ≤ max(порог, E(исходник, выход gs)): пол
//! задаёт растр глифа исходника, gs против своих же кривых даёт то же; (б) — E(1).
mod support;

use ifpdf_model::{Document, Name, ObjId, Object, Put, SaveOptions, StreamData};
use ifpdf_text_paths::{Invisible, Limits, Report, TextPaths, Unembedded, codes, run};
use support::{
    case, content_streams, data, dict, edge, font_objects, layer_on, live, only, only_many, open,
    ops, reachable,
};

/// Порог (а) на 72 dpi (S1-27 A7).
const E72: u32 = 2;
/// Порог (а) на 300 dpi (решение 1 координатора по первой остановке).
const E300: u32 = 4;
/// Порог (б) — наш выход против выхода gs, 300 dpi (Р10).
const EGS: u32 = 1;

fn plan() -> TextPaths {
    TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    }
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

/// Перевод документа: выход (сохранён и прочитан) и отчёт.
fn translated(mut doc: Document) -> (Document, Report) {
    let report = run(&mut doc, &plan(), &Limits::default()).unwrap();
    (open(&saved(&doc)), report)
}

/// Перевод страниц случая: исходник, выход (сохранён и прочитан), отчёт.
fn translate(name: &str) -> (Document, Document, Report) {
    let (out, report) = translated(only("cases.pdf", name));
    (only("cases.pdf", name), out, report)
}

/// Наибольшие E (72, 300 dpi) двух документов по всем страницам.
fn worst(a: &Document, b: &Document) -> (u32, u32) {
    let mut w = (0, 0);
    for p in 1..=a.page_count() {
        w.0 = w.0.max(edge(a, p, b, p, 72).0);
        w.1 = w.1.max(edge(a, p, b, p, 300).0);
    }
    w
}

/// Случаи (а) П1 с рисующим рендером (узоры — только строением, решение 3).
const PLATES: [&str; 23] = [
    "fill",
    "fill-twice",
    "quote",
    "tj-kern",
    "rise-scale",
    "tm-rot",
    "ctm",
    "cid-h",
    "cid-v",
    "marked",
    "gs-in-bt",
    "form",
    "annot",
    "invisible",
    "t1",
    "t1-skew",
    "cff-2048",
    "cid-fdarray",
    "tricky",
    "smask-text",
    "shared-res",
    "inherited-res",
    "annot-shared",
];

/// Пол (а) случая: наибольшие E (72, 300 dpi) исходника против выхода gs — только у
/// случаев (б), где gs и стандарт сходятся; у прочих — (0, 0), действует порог.
fn floor(name: &str, src: &Document, gs: &Document) -> (u32, u32) {
    floor_in(&GS_PAIRS, name, src, gs)
}

/// Пол (а) по списку случаев (б) `pairs`.
fn floor_in(pairs: &[&str], name: &str, src: &Document, gs: &Document) -> (u32, u32) {
    if !pairs.contains(&name) {
        return (0, 0);
    }
    let c = case(name);
    let mut w = (0, 0);
    for p in 1..=c.pages {
        let q = c.first + p - 1;
        w.0 = w.0.max(edge(src, p, gs, q, 72).0);
        w.1 = w.1.max(edge(src, p, gs, q, 300).0);
    }
    w
}

/// (а): пластины исходника и перевода отличаются только сдвигом края: не дальше порога
/// или, у случаев (б), не дальше выхода gs от того же исходника.
#[test]
fn plates_source_against_translation() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = (0, 0);
    let mut bad = Vec::new();
    for name in PLATES {
        let (src, out, _) = translate(name);
        let w = worst(&src, &out);
        let f = floor(name, &src, &gs);
        let allowed = (E72.max(f.0), E300.max(f.1));
        println!(
            "{name}\tE72={}\tE300={}\tgs: E72={}\tE300={}",
            w.0, w.1, f.0, f.1
        );
        if w.0 > allowed.0 || w.1 > allowed.1 {
            bad.push((name, w, allowed));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    println!("наибольшее: E72={} E300={}", far.0, far.1);
    assert!(bad.is_empty(), "шире порога: {bad:?}");
}

/// (а) `unembedded`: контуры подстановки рендера (`Substitute`), предупреждение.
#[test]
fn unembedded_is_substituted_like_render() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let (out, report) = translated(open(&bytes));
    let w = worst(&open(&bytes), &out);
    println!("unembedded\tE72={}\tE300={}", w.0, w.1);
    assert!(w.0 <= E72 && w.1 <= E300, "{w:?}");
    let subs: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == codes::SUBSTITUTED)
        .collect();
    assert_eq!(subs.len(), 1, "раз на шрифт");
    assert!(subs[0].text.contains("Helvetica"), "{}", subs[0].text);
    assert_eq!(font_objects(&out), 0);
}

/// (а) `hidden-bdc`: перевод при выключенном слое (путь `visible` = false), затем слой
/// включается одной правкой в исходнике и в выходе; (в) внутри `BDC /OC … EMC` — `Do`.
#[test]
fn hidden_marked_text_is_translated_in_place() {
    let (mut src, mut out, report) = translate("hidden-bdc");
    assert_eq!(report.hidden_glyphs, 2);
    let page = dict(&out, out.page(1).unwrap().unwrap().id().unwrap());
    let contents = page.get(b"Contents").unwrap().as_ref_id().unwrap();
    let names = ops(&out, contents);
    let at = |n: &[u8]| names.iter().position(|o| o == n).unwrap();
    assert!(
        at(b"BDC") < at(b"Do") && at(b"Do") < at(b"EMC"),
        "{names:?}"
    );
    assert!(!names.iter().any(|o| o == b"BT"));
    layer_on(&mut src);
    layer_on(&mut out);
    let w = worst(&src, &out);
    println!("hidden-bdc\tE72={}\tE300={}", w.0, w.1);
    assert!(w.0 <= E72 && w.1 <= E300, "{w:?}");
    // Слой включён — текст виден: проверка не пустая.
    assert!(support::ink(&out, 1, 72) > 0);
}

/// Случаи (б): наш выход против выхода gs; без `tm-rot` (gs против стандарта, решение 2),
/// узоров (решение 3), Type 3 и обтравки (П2, П3).
const GS_PAIRS: [&str; 16] = [
    "fill",
    "fill-twice",
    "quote",
    "tj-kern",
    "rise-scale",
    "ctm",
    "cid-h",
    "cid-v",
    "marked",
    "gs-in-bt",
    "form",
    "annot",
    "t1",
    "t1-skew",
    "cff-2048",
    "cid-fdarray",
];

/// (б): контуры и положения из независимого источника — выход gs `-dNoOutputFonts`.
#[test]
fn plates_against_gs() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = 0;
    let mut bad = Vec::new();
    for name in GS_PAIRS {
        let (_, out, _) = translate(name);
        let c = case(name);
        for p in 1..=c.pages {
            let (e, count) = edge(&out, p, &gs, c.first + p - 1, 300);
            println!("{name}\tE={e}\tотлично={count}");
            far = far.max(e);
            if e > EGS {
                bad.push((name, e));
            }
        }
    }
    println!("наибольшее: E={far}");
    assert!(bad.is_empty(), "шире порога: {bad:?}");
}

/// (в): в переведённых потоках нет операторов текста; шрифтов нет; недостижимого нет.
#[test]
fn structure_has_no_text_fonts_or_unreachable() {
    let text: [&[u8]; 9] = [b"BT", b"ET", b"Tj", b"TJ", b"'", b"\"", b"Tf", b"TD", b"T*"];
    for name in PLATES
        .iter()
        .chain(["pattern", "pattern-cell", "pattern-ctx", "td-tl"].iter())
    {
        let (src, out, report) = translate(name);
        let with_text = content_streams(&out)
            .into_iter()
            .filter(|id| ops(&out, *id).iter().any(|o| text.contains(&o.as_slice())))
            .count();
        // `annot-shared`: вид `/D` вне печати остаётся текстом (Р1).
        let kept = usize::from(*name == "annot-shared");
        assert_eq!(with_text, kept, "{name}: потоков с текстом");
        if *name == "annot-shared" {
            assert!(font_objects(&out) > 0);
        } else {
            assert_eq!(font_objects(&out), 0, "{name}: шрифты");
            assert!(report.fonts_remain.is_empty(), "{name}");
        }
        // Недостижимого во входе (страницы прочих случаев) в выходе нет.
        assert!(live(&src).len() > reachable(&src).len(), "{name}: вход");
        assert_eq!(live(&out).len(), reachable(&out).len(), "{name}: выход");
        assert_eq!(report.reachable as usize, reachable(&out).len(), "{name}");
    }
}

/// Содержимое первой страницы выхода.
fn page_data(doc: &Document, n: usize) -> Vec<u8> {
    let page = dict(doc, doc.page(n).unwrap().unwrap().id().unwrap());
    data(doc, page.get(b"Contents").unwrap().as_ref_id().unwrap())
}

fn count(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

/// (в): форма на глиф — по числу ключей; повтор глифа — `Do` той же формы.
#[test]
fn one_form_per_glyph() {
    let (_, out, report) = translate("fill");
    // «AAB AAB»: A, B; пробел — ничего.
    assert_eq!(report.forms, 2);
    let content = page_data(&out, 1);
    assert_eq!(count(&content, b"/TP1 Do"), 4);
    assert_eq!(count(&content, b"/TP2 Do"), 2);
    let (_, _, report) = translate("fill-twice");
    assert_eq!(report.forms, 1);
}

/// (в) `shared-res`: общий косвенный словарь остался одним объектом, своего `/Resources` у
/// страниц нет, `/Font` в нём нет, имя формы одно.
#[test]
fn shared_resources_stay_shared() {
    let (src, out, _) = translate("shared-res");
    let res = |doc: &Document, n: usize| {
        let page = dict(doc, doc.page(n).unwrap().unwrap().id().unwrap());
        page.get(b"Resources").unwrap().as_ref_id().unwrap()
    };
    assert_eq!(res(&out, 1), res(&out, 2));
    assert_eq!(res(&out, 1), res(&src, 1));
    let shared = dict(&out, res(&out, 1));
    assert!(!shared.contains_key(b"Font"));
    let Some(Object::Dict(x)) = shared.get(b"XObject") else {
        panic!("нет /XObject");
    };
    assert_eq!(x.len(), 2, "A и B");
    assert_eq!(page_data(&out, 1), page_data(&out, 2));
}

/// (в) `inherited-res`: правка — в узле `/Pages`, у страницы `/Resources` нет.
#[test]
fn inherited_resources_edited_in_node() {
    let (_, out, _) = translate("inherited-res");
    let page = dict(&out, out.page(1).unwrap().unwrap().id().unwrap());
    assert!(!page.contains_key(b"Resources"));
    let node = dict(&out, page.get(b"Parent").unwrap().as_ref_id().unwrap());
    let Some(Object::Dict(res)) = node.get(b"Resources") else {
        panic!("нет /Resources в узле");
    };
    assert!(!res.contains_key(b"Font"));
    assert!(res.contains_key(b"XObject"));
}

/// (в) `annot-shared`: вид `/D` вне печати остался текстом, его шрифт назван в `Report`
/// с причиной, словарь общих ресурсов виджета `/Font` сохранил.
#[test]
fn appearance_outside_print_keeps_its_font() {
    let (_, out, report) = translate("annot-shared");
    assert_eq!(report.kept_appearances, 1);
    assert!(report.warnings.iter().any(|w| w.code == codes::KEPT));
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == codes::FONTS_REMAIN)
    );
    assert_eq!(
        report.fonts_remain,
        vec![(
            "AAAAAA+LiberationSans".to_string(),
            "annotation appearance outside printing"
        )]
    );
    let widget = out
        .page(1)
        .unwrap()
        .unwrap()
        .id()
        .map(|id| dict(&out, id))
        .and_then(|p| p.get(b"Annots").cloned())
        .and_then(|a| match a {
            Object::Array(a) => a.first().and_then(Object::as_ref_id),
            _ => None,
        })
        .unwrap();
    let Some(Object::Dict(ap)) = dict(&out, widget).get(b"AP").cloned() else {
        panic!("нет /AP");
    };
    let n = ap.get(b"N").unwrap().as_ref_id().unwrap();
    let d = ap.get(b"D").unwrap().as_ref_id().unwrap();
    assert!(!ops(&out, n).iter().any(|o| o == b"BT"), "/N переведён");
    assert!(ops(&out, d).iter().any(|o| o == b"BT"), "/D не тронут");
    let shared = dict(
        &out,
        dict(&out, d)
            .get(b"Resources")
            .unwrap()
            .as_ref_id()
            .unwrap(),
    );
    assert!(
        shared.contains_key(b"Font"),
        "/Font у неисполненного держателя"
    );
}

/// (в) заливка узором и поток без своих `/Resources`: путь на месте, форм нет.
#[test]
fn pattern_fill_is_path_in_place() {
    let (_, out, report) = translate("pattern");
    assert_eq!(report.forms, 0);
    assert!(report.in_place > 0);
    let content = page_data(&out, 1);
    assert_eq!(count(&content, b" Do"), 0);
    assert_eq!(
        count(&content, b"h\nf\n"),
        2,
        "путь на месте на глиф (A, B)"
    );
    // Текст в ячейке узора с своими ресурсами — формы глифов.
    let (_, _, report) = translate("pattern-cell");
    assert!(report.forms > 0);
}

/// Состояние текста (Tw, Tc, TL) на последнем операторе каждого потока страницы.
fn last_text_state(doc: &Document) -> Vec<(f64, f64, f64)> {
    struct Last(Vec<(f64, f64, f64)>);
    impl ifpdf_content::Sink for Last {
        fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> ifpdf_content::Flow {
            let t = &op.state.text;
            if let Some(last) = self.0.last_mut() {
                *last = (t.word_spacing, t.char_spacing, t.leading);
            }
            ifpdf_content::Flow::Continue
        }
    }
    let interpreter = ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let mut out = Vec::new();
    for n in 1..=doc.page_count() {
        let mut last = Last(vec![(0.0, 0.0, 0.0)]);
        interpreter
            .run(&doc.page(n).unwrap().unwrap(), &mut last)
            .unwrap();
        out.extend(last.0);
    }
    out
}

/// (в): после `"` и `TD` состояние `Tw`, `Tc`, `TL` на выходе — как на входе.
#[test]
fn text_state_after_objects_is_kept() {
    for name in ["quote", "td-tl"] {
        let (src, out, _) = translate(name);
        let (a, b) = (last_text_state(&src), last_text_state(&out));
        assert_eq!(a, b, "{name}");
        assert_ne!(a, vec![(0.0, 0.0, 0.0)], "{name}: проверка не пустая");
    }
}

/// (в): объекты, которых правка не касалась, — те же значения; изменённые — только
/// переписанные потоки, держатели ресурсов, новые и освобождённые.
#[test]
fn untouched_objects_are_the_same() {
    for name in [
        "fill",
        "form",
        "shared-res",
        "inherited-res",
        "annot",
        "stroke-tz",
        "clip-ctx",
        "pattern-tr6",
        "t3",
        "t3-stencil",
        "mixed",
    ] {
        let src = only("cases.pdf", name);
        let mut doc = only("cases.pdf", name);
        run(&mut doc, &plan(), &Limits::default()).unwrap();
        let out = open(&saved(&doc));
        let before = live(&src);
        let streams: Vec<ObjId> = content_streams(&src);
        // Новый косвенный `/Resources` формы Type 3 (прямой словарь шрифта, бриф П3, п. 5).
        let form_res: Vec<ObjId> = live(&out)
            .into_iter()
            .filter(|id| !before.contains(id))
            .filter_map(|id| dict(&out, id).get(b"Resources")?.as_ref_id())
            .collect();
        for id in live(&out) {
            if !before.contains(&id) {
                if form_res.contains(&id) {
                    continue;
                }
                // Новое — форма глифа.
                let d = dict(&out, id);
                assert_eq!(
                    d.get(b"Subtype").and_then(Object::as_name),
                    Some(&b"Form"[..])
                );
                continue;
            }
            let (a, b) = (src.get(id).unwrap().unwrap(), out.get(id).unwrap().unwrap());
            if a.body == b.body {
                continue;
            }
            let d = dict(&src, id);
            // Держатель словаря ресурсов или сам словарь ресурсов.
            let holder = [
                &b"Resources"[..],
                b"XObject",
                b"Font",
                b"ExtGState",
                b"Pattern",
            ]
            .iter()
            .any(|k| d.contains_key(k));
            assert!(
                streams.contains(&id) || holder,
                "{name}: изменён {id:?}: {:?}",
                dict(&src, id)
            );
        }
    }
}

/// Контекст: форма при разных `Tz` — отказ, документ прежний; при равном состоянии — одна
/// правка; `pattern-ctx` (CTM 1× и 2×) — одна правка, не отказ.
#[test]
fn context_mismatch_is_refused() {
    let mut doc = only("cases.pdf", "tz-ctx");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::CONTEXT, "{e}");
    assert_eq!(saved(&doc), before);
    for name in ["form", "pattern-ctx"] {
        let (_, out, _) = translate(name);
        let page = dict(&out, out.page(1).unwrap().unwrap().id().unwrap());
        let Some(Object::Dict(res)) = page.get(b"Resources") else {
            panic!("{name}: нет /Resources");
        };
        let Some(Object::Dict(x)) = res.get(b"XObject") else {
            panic!("{name}: нет /XObject");
        };
        let form = x.iter().next().unwrap().1.as_ref_id().unwrap();
        let names = ops(&out, form);
        assert!(!names.iter().any(|o| o == b"BT"), "{name}");
    }
}

fn refused(name: &str, plan: &TextPaths) -> ifpdf_text_paths::Error {
    let mut doc = only("cases.pdf", name);
    let before = saved(&doc);
    let e = run(&mut doc, plan, &Limits::default()).unwrap_err();
    assert_eq!(saved(&doc), before, "{name}: документ прежний");
    e
}

/// Отказы П1: обводка, скрытая форма с текстом, невидимый и невстроенный без выбора,
/// выбивание текста (Р12).
#[test]
fn refusals_keep_document() {
    let e = refused("hidden-form", &plan());
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("hidden"), "{e}");
    let e = refused("invisible", &TextPaths::default());
    assert_eq!(e.code, codes::INVISIBLE);
    let e = refused("alpha-tk", &plan());
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("knockout"), "{e}");
    // `/AF gs` (`TK false`) inside BT is ignored (ISO 32000-2 §9.3.8; brief S1-73-P3, D3):
    // `TK` at BT is true, the glyphs overlap: the knockout refusal (R12).
    let e = refused("alpha-notk", &plan());
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("knockout"), "{e}");
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let mut doc = open(&bytes);
    let e = run(&mut doc, &TextPaths::default(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::UNEMBEDDED);
    assert_eq!(saved(&doc), saved(&open(&bytes)));
}

/// Brief S1-73-P3, D3: `TK` set by `gs` inside a text object is ignored, so the inner `gs`
/// may leave the text object; `TK` still counts at `BT` of the next one.
#[test]
fn tk_inside_text_object_is_ignored() {
    let a: &[u8] = b"BT /F1 60 Tf /AF gs 1 0 0 rg 10 100 Td (AB) Tj ET";
    let second: &[u8] = b" BT /F1 60 Tf -20 Tc 10 40 Td (AB) Tj ET";
    // (a) No overlap: translated; the output keeps `/AF gs`, plates as the source.
    let mut src = only("cases.pdf", "alpha-notk");
    set_content(&mut src, a);
    let src = open(&saved(&src));
    let (out, _) = translated_content("alpha-notk", a);
    assert_eq!(count(&page_data(&out, 1), b"/AF gs"), 1, "(a) keeps /AF gs");
    let w = worst(&src, &out);
    assert!(w.0 <= E72 && w.1 <= E300, "(a) {w:?}");
    // (b) The inner `TK false` does not act after ET: the second object is a knockout
    // group with overlapping glyphs, refused.
    let b = [a, second].concat();
    let e = refused_content("alpha-notk", &b, |_| {});
    assert_eq!(e.code, codes::NOT_READY, "(b) {e}");
    assert!(e.text.contains("knockout"), "(b) {e}");
    // (c) `/AF gs` before the first BT: `TK` false at both BT, translated.
    let c = [b"/AF gs ".as_slice(), &b].concat();
    let mut doc = only("cases.pdf", "alpha-notk");
    set_content(&mut doc, &c);
    run(&mut doc, &plan(), &Limits::default()).expect("(c) translated");
}

/// Правка объекта `id` одной транзакцией.
fn edit(doc: &mut Document, id: ObjId, f: impl FnOnce(&mut ifpdf_model::Dict)) {
    doc.batch(|b| {
        b.edit(id, |put| {
            match put {
                Put::Object(Object::Dict(d)) => f(d),
                Put::Stream { dict, .. } => f(dict),
                Put::Object(_) => {}
            }
            Ok(())
        })
    })
    .unwrap();
}

/// Новое содержимое первой страницы (поток на месте прежнего).
pub fn set_content(doc: &mut Document, content: &[u8]) {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let id = page.get(b"Contents").unwrap().as_ref_id().unwrap();
    let content = content.to_vec();
    doc.batch(|b| {
        b.put(
            id,
            Put::Stream {
                dict: ifpdf_model::Dict::default(),
                data: StreamData::Plain(ifpdf_model::Bytes::from(content)),
            },
        )
    })
    .unwrap();
}

/// Отказ: `/Font` в ExtGState переводимого потока (§8.4.5).
#[test]
fn extgstate_font_is_refused() {
    let mut doc = only("cases.pdf", "fill");
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let f1 = {
        let p = dict(&doc, page);
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let Some(Object::Dict(f)) = res.get(b"Font") else {
            panic!()
        };
        f.get(b"F1").cloned().unwrap()
    };
    let gs = doc
        .batch(|b| {
            let mut d = ifpdf_model::Dict::default();
            d.insert(Name::new("Font"), Object::Array(vec![f1, Object::Int(24)]));
            b.add(Put::Object(Object::Dict(d)))
        })
        .unwrap();
    edit(&mut doc, page, |p| {
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let mut g = ifpdf_model::Dict::default();
        g.insert(Name::new("G"), Object::Ref(gs));
        res.insert(Name::new("ExtGState"), Object::Dict(g));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
    set_content(&mut doc, b"/G gs BT /F1 24 Tf 10 100 Td (AB) Tj ET");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("ExtGState"), "{e}");
    assert_eq!(saved(&doc), before);
}

fn name(s: &str) -> Object {
    Object::Name(Name::new(s))
}

/// Починка во внешнем текстовом объекте после маски с текстом: `gs` с `/SMask` внутри
/// `BT` исполняет группу маски со своим `BT … ET` (вложенная область), `0 0 m` после
/// неё — внутри внешнего объекта: отказ `transform.text_repair` (`enter`/`leave`
/// сохраняют открытый объект вызывающего).
#[test]
fn repair_after_mask_with_text_is_refused() {
    let mut doc = only("cases.pdf", "fill");
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let res = {
        let p = dict(&doc, page);
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        res.clone()
    };
    let group = doc
        .batch(|b| {
            let mut g = ifpdf_model::Dict::default();
            g.insert(Name::new("S"), name("Transparency"));
            g.insert(Name::new("CS"), name("DeviceGray"));
            let mut d = ifpdf_model::Dict::default();
            d.insert(Name::new("Type"), name("XObject"));
            d.insert(Name::new("Subtype"), name("Form"));
            d.insert(
                Name::new("BBox"),
                Object::Array([0, 0, 200, 200].map(Object::Int).to_vec()),
            );
            d.insert(Name::new("Group"), Object::Dict(g));
            d.insert(Name::new("Resources"), Object::Dict(res.clone()));
            b.add(Put::Stream {
                dict: d,
                data: StreamData::Plain(ifpdf_model::Bytes::from(
                    b"1 g BT /F1 24 Tf 10 100 Td (A) Tj ET".to_vec(),
                )),
            })
        })
        .unwrap();
    let gs = doc
        .batch(|b| {
            let mut m = ifpdf_model::Dict::default();
            m.insert(Name::new("S"), name("Luminosity"));
            m.insert(Name::new("G"), Object::Ref(group));
            let mut d = ifpdf_model::Dict::default();
            d.insert(Name::new("SMask"), Object::Dict(m));
            b.add(Put::Object(Object::Dict(d)))
        })
        .unwrap();
    edit(&mut doc, page, |p| {
        let mut res = res.clone();
        let mut g = ifpdf_model::Dict::default();
        g.insert(Name::new("GSm"), Object::Ref(gs));
        res.insert(Name::new("ExtGState"), Object::Dict(g));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
    set_content(&mut doc, b"BT /F1 24 Tf 10 100 Td /GSm gs 0 0 m (A) Tj ET");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::REPAIR, "{e}");
    assert_eq!(saved(&doc), before);
}

/// Невидимый текст невстроенного шрифта удаляется и без выбора `unembedded`, и без
/// предупреждения о подстановке: режим 3 решается раньше проверки встроенности.
#[test]
fn invisible_unembedded_is_dropped_without_choice() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    for unembedded in [None, Some(Unembedded::Substitute)] {
        let mut doc = open(&bytes);
        set_content(&mut doc, b"BT /H 24 Tf 3 Tr 10 100 Td (AB) Tj ET");
        let plan = TextPaths {
            invisible: Some(Invisible::Drop),
            unembedded,
            modified: None,
        };
        let report = run(&mut doc, &plan, &Limits::default()).unwrap();
        assert_eq!(report.dropped, 2, "{unembedded:?}: глифы AB");
        assert!(
            report.warnings.iter().all(|w| w.code != codes::SUBSTITUTED),
            "{unembedded:?}: {:?}",
            report.warnings
        );
    }
}

/// Вырожденная матрица глифа при обратимой CTM (вырожденная `Tm`: нулевая и ранга 1) —
/// как вырожденная CTM: глифы в `degenerate`, на их место ничего не пишется (ни формы,
/// ни `cm`). Показ при `0 Tf` и `0 Tz` до прохода не доходит: интерпретатор пропускает
/// его с починкой.
#[test]
fn degenerate_glyph_matrix_writes_nothing() {
    for content in [
        &b"BT /F1 24 Tf 0 0 0 0 10 100 Tm (AB) Tj ET"[..],
        b"BT /F1 24 Tf 1 1 1 1 10 100 Tm (AB) Tj ET",
    ] {
        let mut doc = only("cases.pdf", "fill");
        set_content(&mut doc, content);
        let (out, report) = translated(doc);
        let what = String::from_utf8_lossy(content);
        assert_eq!(report.degenerate, 2, "{what}: глифы AB");
        assert_eq!((report.forms, report.in_place), (0, 0), "{what}");
        assert_eq!(count(&page_data(&out, 1), b" cm"), 0, "{what}");
    }
}

/// Невстроенный `Symbol` подставлен (бриф S1-74, Р5: PDFE Symbol, Type 1) — текст в кривых:
/// перевод проходит, показов текста на странице не остаётся.
#[test]
fn symbol_without_program_is_substituted() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let mut doc = open(&bytes);
    edit(&mut doc, ObjId::new(5, 0), |d| {
        d.insert(Name::new("BaseFont"), Object::Name(Name::new("Symbol")));
        d.remove(b"Encoding");
    });
    let (out, report) = translated(doc);
    assert!(report.shows > 0, "показы текста");
    assert_eq!(count(&page_data(&out, 1), b"Tj"), 0);
}

/// Предел обхода «после»: без предела — N = `Report::reachable`; на свежем документе
/// `reachable` = N − 1 — `transform.limit`, документ прежний (одна транзакция). Предел
/// держателей 1 — `transform.limit`, документ прежний.
#[test]
fn reachable_and_holders_limits() {
    let (_, _, report) = translate("fill");
    let n = report.reachable as usize;
    assert!(n > 1);
    let mut doc = only("cases.pdf", "fill");
    let before = saved(&doc);
    let limits = Limits {
        reachable: n - 1,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert_eq!(saved(&doc), before);
    let limits = Limits {
        holders: 1,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert_eq!(saved(&doc), before);
}

/// Невмешательство: документ без текста, с недостижимым объектом, — `Report` с нулями,
/// запись побайтно равна записи без `run`.
#[test]
fn no_text_leaves_document_untouched() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let mut doc = open(&bytes);
    set_content(&mut doc, b"0 0 1 rg 10 10 50 50 re f");
    doc.batch(|b| b.add(Put::Object(Object::Int(7)))).unwrap();
    let before = saved(&doc);
    let report = run(&mut doc, &TextPaths::default(), &Limits::default()).unwrap();
    assert_eq!(report, Report::default());
    assert_eq!(saved(&doc), before);
    assert!(live(&open(&before)).len() > reachable(&open(&before)).len());
}

/// Случаи П1, которые переводятся: (а) и строение (узоры, `TD`).
fn translatable() -> Vec<&'static str> {
    PLATES
        .iter()
        .copied()
        .chain(["pattern", "pattern-cell", "pattern-ctx", "td-tl"])
        .chain(
            PLATES_P2
                .iter()
                .copied()
                .filter(|n| !matches!(*n, "pattern" | "pattern-cell" | "pattern-ctx")),
        )
        .chain(["dots"])
        .chain(PLATES_P3)
        .chain(["t3-d1image", "t3-d1out", "t3-clip-mixed"])
        .collect()
}

/// Переменная дочернего процесса: путь, куда записать выход.
const CHILD: &str = "PDFE_TEXT_PATHS_DETERMINISM_OUT";

/// Детерминизм (принцип 5): все переводимые случаи П1 одним документом в двух процессах —
/// байты записи равны. Дочерний процесс — этот же тест с [`CHILD`].
#[test]
fn two_processes_write_same_bytes() {
    if let Some(path) = std::env::var_os(CHILD) {
        let mut doc = only_many("cases.pdf", &translatable());
        run(&mut doc, &plan(), &Limits::default()).unwrap();
        std::fs::write(path, saved(&doc)).unwrap();
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let dir = std::env::temp_dir();
    let outs: Vec<std::path::PathBuf> = (0..2)
        .map(|i| dir.join(format!("pdfe-text-paths-{}-{i}.pdf", std::process::id())))
        .collect();
    for path in &outs {
        let status = std::process::Command::new(&exe)
            .args([
                "two_processes_write_same_bytes",
                "--exact",
                "--test-threads",
                "1",
            ])
            .env(CHILD, path)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "дочерний процесс: {status}");
    }
    let (a, b) = (
        std::fs::read(&outs[0]).unwrap(),
        std::fs::read(&outs[1]).unwrap(),
    );
    for path in &outs {
        let _ = std::fs::remove_file(path);
    }
    // Проверка не пустая: перевод что-то изменил.
    assert!(a != saved(&only_many("cases.pdf", &translatable())));
    assert!(a == b, "байты двух процессов различаются");
}

/// Бомба: 10⁶ глифов в одном показе при пределе памяти сбора 16 МиБ (куски замены —
/// 64 МБ) — `transform.limit`, документ прежний. Память сбора считается по ходу показа:
/// предел сбора (≈ 2,6 · 10⁵ кусков) срабатывает раньше предела глифов интерпретатора
/// (5 · 10⁵), а не после всего показа.
#[test]
fn million_glyphs_in_one_show_hit_memory_limit() {
    let mut doc = only("cases.pdf", "fill");
    let mut content = b"BT /F1 1 Tf 0 0 Td (".to_vec();
    content.extend(std::iter::repeat_n(b'A', 1_000_000));
    content.extend_from_slice(b") Tj ET");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 24,
        content: ifpdf_content::Limits {
            glyphs: 500_000,
            ..ifpdf_content::Limits::default()
        },
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// Бомба: 10⁵ вызовов формы с текстом. Без предела — одна правка формы, формы глифов —
/// по ключам (замена от вызова не зависит, Р8); предел глифов интерпретатора ниже
/// показанных (3 · 10⁵) — `transform.limit`, документ прежний.
#[test]
fn form_called_100k_times() {
    let bomb = || {
        let mut doc = only("cases.pdf", "form");
        set_content(&mut doc, &b"/X Do\n".repeat(100_000));
        doc
    };
    let mut doc = bomb();
    let report = run(&mut doc, &plan(), &Limits::default()).unwrap();
    assert_eq!(report.shows, 100_000);
    assert_eq!(report.forms, 2, "A и B");
    let mut doc = bomb();
    let before = saved(&doc);
    let limits = Limits {
        content: ifpdf_content::Limits {
            glyphs: 100_000,
            ..ifpdf_content::Limits::default()
        },
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert_eq!(saved(&doc), before);
}

/// Контур на пределе сегментов: сегментов `fill` S — по операторам пути форм глифов (`m`,
/// `l`, `c`, `h` — по одному на сегмент); предел S — перевод, S − 1 — `transform.limit`,
/// документ прежний.
#[test]
fn segments_limit_is_exact() {
    let (_, out, _) = translate("fill");
    let segments: usize = live(&out)
        .into_iter()
        .filter(|id| match &out.get(*id).unwrap().unwrap().body {
            ifpdf_model::Body::Stream(s) => {
                s.dict.get(b"Subtype").and_then(Object::as_name) == Some(&b"Form"[..])
            }
            _ => false,
        })
        .map(|id| {
            ops(&out, id)
                .iter()
                .filter(|o| matches!(o.as_slice(), b"m" | b"l" | b"c" | b"h"))
                .count()
        })
        .sum();
    assert!(segments > 2, "{segments}");
    let at = |limit: usize| {
        let mut doc = only("cases.pdf", "fill");
        let before = saved(&doc);
        let limits = Limits {
            segments: limit,
            ..Limits::default()
        };
        let r = run(&mut doc, &plan(), &limits);
        (r, saved(&doc) == before)
    };
    assert!(at(segments).0.is_ok());
    let (r, same) = at(segments - 1);
    let e = r.unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("segments"), "{e}");
    assert!(same, "документ прежний");
}

/// Программа `/F1` первой страницы — `dots.ttf` (`ifpdf-font/tests/fixtures`): глиф «A» —
/// 4 000 контуров-точек, сегментов нет.
fn dots_font(doc: &mut Document) {
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let p = dict(doc, page);
    let Some(Object::Dict(res)) = p.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    let f1 = fonts.get(b"F1").and_then(Object::as_ref_id).unwrap();
    let fd = dict(doc, f1)
        .get(b"FontDescriptor")
        .and_then(Object::as_ref_id)
        .unwrap();
    let ff2 = dict(doc, fd)
        .get(b"FontFile2")
        .and_then(Object::as_ref_id)
        .unwrap();
    let path = format!(
        "{}/../ifpdf-font/tests/fixtures/dots.ttf",
        env!("CARGO_MANIFEST_DIR")
    );
    let bytes = std::fs::read(path).unwrap();
    doc.batch(|b| {
        b.put(
            ff2,
            Put::Stream {
                dict: ifpdf_model::Dict::default(),
                data: StreamData::Plain(ifpdf_model::Bytes::from(bytes)),
            },
        )
    })
    .unwrap();
}

/// Точки контура — в пределе сегментов (ревью безопасности П2): у «A» `dots.ttf` 4 000
/// контуров-точек и ни одного сегмента; предел 4 000 — перевод, 3 999 — `transform.limit`,
/// документ прежний (заливка точек не пишет, но контур в кэше их держит).
#[test]
fn segments_limit_counts_points() {
    let at = |limit: usize| {
        let mut doc = only("cases.pdf", "fill");
        dots_font(&mut doc);
        set_content(&mut doc, b"BT /F1 24 Tf 10 100 Td (A) Tj ET");
        let before = saved(&doc);
        let limits = Limits {
            segments: limit,
            ..Limits::default()
        };
        let r = run(&mut doc, &plan(), &limits);
        (r, saved(&doc) == before)
    };
    assert!(at(4_000).0.is_ok());
    let (r, same) = at(3_999);
    let e = r.unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("segments"), "{e}");
    assert!(same, "документ прежний");
}

// ------------------------------------------------------------------------- Посадка 2

/// Случаи (а) П2 (Р10); `hidden-clip7` — слой выключен.
const PLATES_P2: [&str; 16] = [
    "stroke-tz",
    "fillstroke",
    "clip7",
    "clip4",
    "clip5",
    "note2",
    "dash",
    "clip-spaces",
    "clip-mixed",
    "clip-cm",
    "clip-ctx",
    "pattern-tr6",
    "pattern",
    "pattern-cell",
    "pattern-ctx",
    "hidden-clip7",
];

/// (б) П2: случаи, где gs и стандарт сходятся (`measurements.md`, «Шаг 0. Синтетика П2»):
/// у `stroke-tz`, `dash` gs масштабирует линию кеглем, у `fillstroke`, `pattern-tr6` —
/// один `B` на показ, у `clip-spaces` обтравливает всё, `hidden-clip7` — вне (б) (Р10);
/// `clip4` — вне (б): в П1 и прокси, и gs с самим собой — 99 (`measurements.md`).
const GS_PAIRS_P2: [&str; 6] = [
    "clip7",
    "clip5",
    "note2",
    "clip-mixed",
    "clip-cm",
    "clip-ctx",
];

/// (а) П2, пол рендера: растр текста и растр пути того же контура у `ifpdf-render`
/// расходятся, перевод тут ни при чём (решение 1 второй остановки П2, `measurements.md`,
/// «Шаги 1–5»). Без порога; правильность — строением (в) и `p2_by_standard`.
const RENDER_FLOOR_P2: [(&str, &str); 3] = [
    (
        "clip4",
        "край заливки глифа при 4 Tr выходит за обтравку текста",
    ),
    (
        "pattern",
        "маска глифа под узором-плиткой уже заливки контура",
    ),
    (
        "pattern-ctx",
        "маска глифа под узором-плиткой уже заливки контура",
    ),
];

/// (а) П2, обводка на 72 dpi: пол — прокси «исходник — выход gs» + 1, как (г)
/// (решение 2 второй остановки П2); на 300 dpi — порог E300.
const STROKE_72_P2: [&str; 3] = ["stroke-tz", "dash", "pattern-tr6"];

/// Прокси «исходник — выход gs» случая `name` на `dpi` — наибольший по страницам.
fn proxy(name: &str, src: &Document, gs: &Document, dpi: u32) -> u32 {
    let c = case(name);
    (1..=c.pages)
        .map(|p| edge(src, p, gs, c.first + p - 1, dpi).0)
        .max()
        .unwrap_or(0)
}

/// (а) П2: пластины исходника и перевода — сдвиг края в пределах порога или выхода gs.
#[test]
fn p2_plates_source_against_translation() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = (0, 0);
    let mut bad = Vec::new();
    for name in PLATES_P2 {
        let (src, out, _) = translate(name);
        let w = worst(&src, &out);
        if let Some((_, why)) = RENDER_FLOOR_P2.iter().find(|(n, _)| *n == name) {
            println!("{name}\tE72={}\tE300={}\tпол рендера: {why}", w.0, w.1);
            continue;
        }
        let f = floor_in(&GS_PAIRS_P2, name, &src, &gs);
        let mut allowed = (E72.max(f.0), E300.max(f.1));
        if STROKE_72_P2.contains(&name) {
            let p72 = proxy(name, &src, &gs, 72);
            println!("{name}\tпрокси E72={p72}");
            allowed.0 = allowed.0.max(p72 + 1);
        }
        println!(
            "{name}\tE72={}\tE300={}\tgs: E72={}\tE300={}",
            w.0, w.1, f.0, f.1
        );
        if w.0 > allowed.0 || w.1 > allowed.1 {
            bad.push((name, w, allowed));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    println!("наибольшее: E72={} E300={}", far.0, far.1);
    assert!(bad.is_empty(), "шире порога: {bad:?}");
}

/// (б) П2: наш выход против выхода gs, 300 dpi.
#[test]
fn p2_plates_against_gs() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut bad = Vec::new();
    for name in GS_PAIRS_P2 {
        let (_, out, _) = translate(name);
        let c = case(name);
        for p in 1..=c.pages {
            let (e, n) = edge(&out, p, &gs, c.first + p - 1, 300);
            println!("{name}\tE={e}\tотлично={n}");
            if e > EGS {
                bad.push((name, e));
            }
        }
    }
    assert!(bad.is_empty(), "шире порога: {bad:?}");
}

/// Формы страницы 1 выхода: имя → поток.
fn page_forms(doc: &Document) -> Vec<(Vec<u8>, ObjId)> {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        return Vec::new();
    };
    let Some(Object::Dict(x)) = res.get(b"XObject") else {
        return Vec::new();
    };
    x.iter()
        .filter_map(|(n, v)| Some((n.as_bytes().to_vec(), v.as_ref_id()?)))
        .collect()
}

/// Перевод содержимого `content` на странице случая `name`.
fn translated_content(name: &str, content: &[u8]) -> (Document, Report) {
    let mut doc = only("cases.pdf", name);
    set_content(&mut doc, content);
    translated(doc)
}

/// Байты пути обтравки: от конца последнего `Q`, `f`, `S`, `B` или начала до `W n`.
fn clip_path(data: &[u8]) -> Vec<u8> {
    let w = data.windows(3).position(|x| x == b"W n").expect("W n");
    let head = &data[..w];
    let from = head
        .windows(2)
        .rposition(|x| matches!(x, b"Q\n" | b"f\n" | b"S\n" | b"B\n"))
        .map_or(0, |q| q + 2);
    head[from..].to_vec()
}

/// (в) П2: строение выхода по случаям.
#[test]
fn p2_structure() {
    // Обводка: форма обводки с `S`, вызов — только сдвиг; своих `w`, `d` нет.
    for name in ["stroke-tz", "dash"] {
        let (_, out, report) = translate(name);
        let page = page_data(&out, 1);
        assert_eq!(count(&page, b"q 1 0 0 1 "), 2, "{name}");
        assert_eq!(count(&page, b" Do Q"), 2, "{name}");
        let forms = page_forms(&out);
        assert_eq!(forms.len(), 2, "{name}: форм по числу ключей");
        assert_eq!(report.forms, 2, "{name}");
        for (_, id) in &forms {
            let o = ops(&out, *id);
            assert!(o.iter().any(|x| x == b"S"), "{name}");
            assert!(
                !o.iter()
                    .any(|x| matches!(x.as_slice(), b"w" | b"d" | b"B" | b"f"))
            );
            let d = dict(&out, *id);
            let Some(Object::Array(m)) = d.get(b"Matrix") else {
                panic!("{name}: /Matrix")
            };
            let m: Vec<f64> = m
                .iter()
                .map(|v| match v {
                    Object::Int(i) => *i as f64,
                    Object::Real(r) => r.value(),
                    _ => f64::NAN,
                })
                .collect();
            assert_eq!(
                m,
                [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                "{name}: /Matrix единичная"
            );
        }
    }
    // Повтор глифа — `Do` той же формы обводки.
    let (out, report) =
        translated_content("stroke-tz", b"BT /F1 48 Tf 2 w 1 Tr 10 100 Td (AA) Tj ET");
    assert_eq!(report.forms, 1);
    assert_eq!(count(&page_data(&out, 1), b" Do Q"), 2);
    // Заливка и обводка — `Do` формы обводки с `B` на глиф.
    let (_, out, _) = translate("fillstroke");
    assert_eq!(count(&page_data(&out, 1), b" Do Q"), 2);
    for (_, id) in page_forms(&out) {
        assert!(ops(&out, id).iter().any(|x| x == b"B"), "fillstroke");
    }
    // Обтравка: на месте показа ничего, на месте ET — путь обоих глифов и `W n`.
    let (_, out, report) = translate("clip7");
    let page7 = page_data(&out, 1);
    assert_eq!(count(&page7, b"W n"), 1);
    assert_eq!(count(&page7, b" Do"), 0);
    assert_eq!(report.clips, 1);
    let both = count(&clip_path(&page7), b"h\n");
    for (name, op) in [("clip4", &b"f"[..]), ("clip5", b"S")] {
        let (_, out, _) = translate(name);
        let page = page_data(&out, 1);
        assert_eq!(count(&page, b" Do Q"), 2, "{name}");
        assert_eq!(count(&page, b"W n"), 1, "{name}");
        assert_eq!(count(&clip_path(&page), b"h\n"), both, "{name}");
        for (_, id) in page_forms(&out) {
            assert!(ops(&out, id).iter().any(|x| x == op), "{name}");
        }
    }
    let (_, out, _) = translate("clip-spaces");
    assert_eq!(count(&page_data(&out, 1), b"W"), 0);
    // В обтравку — только глиф режима 7: контуров — у обоих без контуров «A».
    let (_, out, _) = translate("clip-mixed");
    let page = page_data(&out, 1);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    let a = count(&data(&out, forms[0].1), b"h\n");
    assert_eq!(count(&clip_path(&page), b"h\n"), both - a);
    // Узор-плитка в режиме 6: путь на месте с `B` на глиф, контуры глифов в обтравке по
    // разу, в отчёте только режим 6.
    let (_, out, report) = translate("pattern-tr6");
    let page = page_data(&out, 1);
    assert_eq!(count(&page, b"B\n"), 2);
    assert_eq!(count(&page, b" Do"), 0);
    assert_eq!(count(&clip_path(&page), b"h\n"), both);
    assert!(
        report.glyphs.keys().all(|(_, mode)| *mode == 6),
        "{report:?}"
    );
    // Скрытое: `W n` внутри `BDC … EMC`, обтравок — по числу `W n`.
    let (_, out, report) = translate("hidden-clip7");
    let page = page_data(&out, 1);
    let at = |n: &[u8]| page.windows(n.len()).position(|x| x == n).unwrap();
    assert!(at(b"BDC") < at(b"W n") && at(b"W n") < at(b"EMC"));
    assert_eq!(report.clips as usize, count(&page, b"W n"));
}

/// По стандарту, у gs иначе: толщина обводки — в пространстве пользователя (`stroke-tz`:
/// вертикальная толщина на горизонтальном участке «A» — 2 pt ± 1 пиксель 300 dpi), и
/// заливка, обводка — по глифу (`fillstroke`: в перекрытии — заливка второго глифа, как
/// у показа по одному глифу, а не обводка первого, как у «всё залить, затем обвести»).
#[test]
fn p2_by_standard() {
    // Толщина — по 600 dpi в пикселях 300 dpi: по правилу «любая часть пикселя»
    // (§10.7.4) отрезок краски длиннее линии до двух пикселей растра, на 600 dpi — до
    // одного пикселя 300 dpi.
    let thickness = |doc: &Document| {
        let dpi = 600;
        let plates = support::plates(doc, 1, dpi);
        let (w, h) = (plates[0].2, plates[0].3);
        let inked = |x: usize, y: usize| plates.iter().any(|p| p.1[y * w + x] != 0);
        // «A» — до 26 pt (начало «B» при 50 Tz); середина «A» по краске.
        let split = 26 * dpi as usize / 72;
        let cols: Vec<usize> = (0..split)
            .filter(|&x| (0..h).any(|y| inked(x, y)))
            .collect();
        let x = (cols[0] + cols[cols.len() - 1]) / 2;
        // Нижний отрезок краски на столбце — нижний край перекладины.
        let mut y = h - 1;
        while !inked(x, y) {
            y -= 1;
        }
        let mut run = 0;
        while y > 0 && inked(x, y) {
            run += 1;
            y -= 1;
        }
        run as f64 * 300.0 / dpi as f64
    };
    let (src, out, _) = translate("stroke-tz");
    let (ours, theirs) = (thickness(&out), thickness(&src));
    println!("stroke-tz: толщина выхода {ours:.2}, исходника {theirs:.2} (пиксели 300 dpi)");
    let want = 2.0 * 300.0 / 72.0;
    assert!(
        (ours - want).abs() <= 1.0,
        "толщина {ours:.2} px, ждём {want:.2}"
    );

    let (_, out, _) = translate("fillstroke");
    let style = b"BT /F1 48 Tf -15 Tc 4 w 1 0 0 rg 0 0 1 RG 10 100 Td ";
    let one_by_one = [&style[..], b"2 Tr (A) Tj (B) Tj ET"].concat();
    let all_fill_first = [&style[..], b"0 Tr (AB) Tj ET ", style, b"1 Tr (AB) Tj ET"].concat();
    let mut a = only("cases.pdf", "fillstroke");
    set_content(&mut a, &one_by_one);
    let mut b = only("cases.pdf", "fillstroke");
    set_content(&mut b, &all_fill_first);
    // Где порядок меняет отсчёт (рендеры «по глифу» и «всё сразу» расходятся), выход
    // совпадает с «по глифу».
    let (p, q, r) = (
        support::plates(&out, 1, 300),
        support::plates(&a, 1, 300),
        support::plates(&b, 1, 300),
    );
    let (mut like_one, mut like_all) = (0usize, 0usize);
    for ((o, x), y) in p.iter().zip(&q).zip(&r) {
        for ((v, u), w) in o.1.iter().zip(&x.1).zip(&y.1) {
            if u.abs_diff(*w) > 64 {
                if v.abs_diff(*u) < v.abs_diff(*w) {
                    like_one += 1;
                } else {
                    like_all += 1;
                }
            }
        }
    }
    assert!(
        like_one > 100 && like_all * 10 < like_one,
        "по глифу {like_one}, всё сразу {like_all}"
    );
}

/// Контекст П2: одна правка формы при разных CTM вызовов (допуск Р8); `tr-ctx` — режим
/// зависит от вызова — `transform.text_context`.
#[test]
fn p2_context() {
    for name in ["clip-ctx", "pattern-ctx"] {
        let (_, out, _) = translate(name);
        let forms = page_forms(&out);
        assert!(!forms.is_empty(), "{name}");
        for (_, id) in forms {
            assert!(!ops(&out, id).iter().any(|o| o == b"BT"), "{name}");
        }
    }
    let e = refused("tr-ctx", &plan());
    assert_eq!(e.code, codes::CONTEXT, "{e}");
    // Сдвиг в `/XC` на ничьей округления (x.xxx5): у вызовов с разной CTM числа контуров
    // обтравки округляются в разные стороны — варианты равны только с допуском (Р8).
    let mut doc = only("cases.pdf", "clip-ctx");
    let (_, xc) = page_forms(&doc)
        .into_iter()
        .find(|(n, _)| n == b"XC")
        .unwrap();
    let dict = match doc.get(xc).unwrap().unwrap().body.clone() {
        ifpdf_model::Body::Stream(s) => s.dict.clone(),
        _ => panic!("XC — не поток"),
    };
    let data = b"BT /F1 48 Tf 7 Tr 10.0005 10.0005 Td (AB) Tj ET 0 1 0 rg 0 0 200 60 re f";
    doc.batch(|b| {
        b.put(
            xc,
            Put::Stream {
                dict,
                data: StreamData::Plain(ifpdf_model::Bytes::from(data.to_vec())),
            },
        )
    })
    .unwrap();
    let (out, _) = translated(doc);
    for (_, id) in page_forms(&out) {
        assert!(
            !ops(&out, id).iter().any(|o| o == b"BT"),
            "ничья округления"
        );
    }
}

/// Ресурсы страницы: `/ExtGState /CA5 << /CA 0.5 >>`.
fn add_ca(doc: &mut Document) {
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    edit(doc, page, |d| {
        let Some(Object::Dict(res)) = d.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let mut ca = ifpdf_model::Dict::default();
        ca.insert(
            Name::new("CA"),
            Object::Real(ifpdf_model::Real::new(0.5).unwrap()),
        );
        let mut gs = ifpdf_model::Dict::default();
        gs.insert(Name::new("CA5"), Object::Dict(ca));
        res.insert(Name::new("ExtGState"), Object::Dict(gs));
        d.insert(Name::new("Resources"), Object::Dict(res));
    });
}

/// Отказ содержимого `content` на странице случая `name`: документ прежний.
fn refused_content(
    name: &str,
    content: &[u8],
    prepare: impl FnOnce(&mut Document),
) -> ifpdf_text_paths::Error {
    let mut doc = only("cases.pdf", name);
    prepare(&mut doc);
    set_content(&mut doc, content);
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(saved(&doc), before, "{}: документ прежний", e);
    e
}

/// Отказы П2 (бриф, «Отказы»): код, причина и место; документ прежний.
#[test]
fn p2_refusals() {
    let not_ready = |name: &str, content: &[u8], prepare: &dyn Fn(&mut Document), why: &str| {
        let e = refused_content(name, content, prepare);
        let text = String::from_utf8_lossy(content);
        assert_eq!(e.code, codes::NOT_READY, "{text}: {e}");
        assert!(e.text.contains(why), "{text}: ждали «{why}»: {e}");
        assert!(!e.places.is_empty(), "{text}: нет места: {e}");
    };
    let none = |_: &mut Document| {};
    // Т17: смена 7 → 0 без показанного глифа; со скрытым глифом.
    let t17 = "(T17)";
    not_ready(
        "fill",
        b"BT /F1 24 Tf 10 100 Td 7 Tr 0 Tr (A) Tj ET",
        &none,
        t17,
    );
    not_ready(
        "hidden-clip7",
        b"BT /F1 24 Tf 10 100 Td /OC /L1 BDC 7 Tr (A) Tj EMC 0 Tr (B) Tj ET",
        &none,
        t17,
    );
    // Т18: все глифы обтравки вырождены.
    not_ready(
        "fill",
        b"BT /F1 24 Tf 7 Tr 0 0 0 0 10 100 Tm (AB) Tj ET",
        &none,
        "(T18)",
    );
    // Обводка узором-плиткой.
    not_ready(
        "pattern",
        b"BT /F1 60 Tf 1 Tr /Pattern CS /P SCN 10 100 Td (AB) Tj ET",
        &none,
        "tiling pattern",
    );
    // Точки в режиме 2 при прозрачности.
    not_ready(
        "fill",
        b"/CA5 gs BT /F1 24 Tf 2 Tr 10 100 Td (A) Tj ET",
        &|d| {
            dots_font(d);
            add_ca(d);
        },
        "glyph points under transparency",
    );
    // `Q` внутри `BT`: CTM(ET) ≠ CTM глифа обтравки.
    not_ready(
        "fill",
        b"q 2 0 0 2 0 0 cm BT /F1 24 Tf 7 Tr 5 50 Td (A) Tj Q ET",
        &none,
        "Q inside BT",
    );
    // Р12: TK, `ca` 1, `CA` 0.5, режим 1; рамки контуров не пересекаются, обводки — да.
    let knockout = "text knockout";
    not_ready(
        "fill",
        b"/CA5 gs BT /F1 24 Tf 1 Tr 20 w 8 Tc 10 100 Td (AB) Tj ET",
        &add_ca,
        knockout,
    );
    // Р12 и вырожденная обводка (det(M) = 0, путь на месте): её обводка перекрывает
    // обводку первого глифа — тот же отказ.
    not_ready(
        "fill",
        b"/CA5 gs BT /F1 24 Tf 1 Tr 20 w 10 100 Td (A) Tj 1 0 0 0 10 100 Tm (A) Tj ET",
        &add_ca,
        knockout,
    );
    // Т17 после показанного глифа — починка интерпретатора.
    let e = refused_content("fill", b"BT /F1 24 Tf 10 100 Td 7 Tr (A) Tj 0 Tr ET", none);
    assert_eq!(e.code, codes::REPAIR, "{e}");
}

/// Р12 только при перекрытии обводок: при `CA` 0.5 и `1 j` (r = w/2) строка, раздвинутая
/// на 40 pt, переводится, а та же при `8 Tc` — отказ «выбивание текста».
#[test]
fn p2_knockout_needs_overlap() {
    let row = |tc: &str| {
        format!("/CA5 gs BT /F1 24 Tf 1 Tr 20 w 1 j {tc} Tc 10 100 Td (AB) Tj ET").into_bytes()
    };
    let mut doc = only("cases.pdf", "fill");
    add_ca(&mut doc);
    set_content(&mut doc, &row("40"));
    let (_, report) = translated(doc);
    assert_eq!(report.forms, 2);
    let e = refused_content("fill", &row("8"), add_ca);
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("text knockout"), "{e}");
}

/// Точки глифа (Т19): краска только у объекта `1 Tr 1 J` — выход `dots` рисует то же, что
/// выход одного этого объекта; у `0 Tr` ничего не пишется.
#[test]
fn p2_dots() {
    let (_, out, _) = translate("dots");
    let (one, _) = translated_content("dots", b"2 w 1 J BT /D 24 Tf 1 Tr 10 160 Td (A) Tj ET");
    assert!(support::ink(&out, 1, 300) > 0);
    let (e, n) = edge(&out, 1, &one, 1, 300);
    assert_eq!((e, n), (0, 0), "краска только у 1 Tr 1 J");
    // Глиф из одних точек в режиме 2 — только обводка `S`: заливать нечего (п. 2, Т19).
    let (two, _) = translated_content("dots", b"2 w 1 J BT /D 24 Tf 2 Tr 10 80 Td (A) Tj ET");
    let forms = page_forms(&two);
    assert!(!forms.is_empty());
    for (_, id) in forms {
        let o = ops(&two, id);
        assert!(
            o.iter().any(|x| x == b"S") && !o.iter().any(|x| x == b"B"),
            "{o:?}"
        );
    }
    let (zero, _) = translated_content("dots", b"BT /D 24 Tf 0 Tr 10 40 Td (A) Tj ET");
    let page = page_data(&zero, 1);
    assert_eq!(count(&page, b" m"), 0, "{}", String::from_utf8_lossy(&page));
}

/// det(M) = 0 в обводке: путь на месте и `S`, краска есть, вырожденных нет.
#[test]
fn p2_degenerate_stroke_is_written() {
    let (out, report) =
        translated_content("fill", b"BT /F1 24 Tf 1 0 0 0 10 100 Tm 2 w 1 Tr (A) Tj ET");
    let page = page_data(&out, 1);
    assert_eq!(count(&page, b"S\n"), 1);
    assert_eq!(count(&page, b" cm"), 0);
    assert!(support::ink(&out, 1, 300) > 0);
    assert_eq!(report.degenerate, 0);
}

/// det(M) = 0 у глифов без контуров (пробелы): обтравки нет, отказа Т18 нет — одинаково в
/// режимах 5 и 7 (§9.3.6, «if any»; бриф П2, п. 3).
#[test]
fn p2_degenerate_spaces_clip_nothing() {
    for mode in ["5", "7"] {
        let content = format!("BT /F1 24 Tf {mode} Tr 0 0 0 0 10 100 Tm (   ) Tj ET");
        let (out, report) = translated_content("fill", content.as_bytes());
        assert_eq!(count(&page_data(&out, 1), b"W"), 0, "{mode} Tr");
        assert_eq!(report.degenerate, 0, "{mode} Tr");
    }
}

/// Бомба: 10⁴ коротких показов режима 7 в одном `BT` (глифов меньше пределов
/// интерпретатора), малый `Limits::memory`: контуры обтравки — в пределе памяти сбора.
#[test]
fn p2_clip_glyphs_hit_memory_limit() {
    let mut content = b"BT /F1 1 Tf 7 Tr 0 0 Td ".to_vec();
    // Без `ET`: контуры обтравки должны упереться в предел по ходу (`hold`), а не на месте
    // `ET` (там их вес считает `site`).
    for _ in 0..10_000 {
        content.extend_from_slice(b"(AAAA) Tj ");
    }
    let mut doc = only("cases.pdf", "fill");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 20,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// Много текстовых объектов обтравки: контуры каждого `ET` уходят из `hold` в место — их
/// вес в пределе памяти по числу контуров, а не один кусок (решение 3 второй остановки П2).
#[test]
fn p2_clip_objects_hit_memory_limit() {
    let mut content = Vec::new();
    for _ in 0..1_000 {
        content.extend_from_slice(b"BT /F1 1 Tf 7 Tr 0 0 Td (");
        content.extend_from_slice(&[b'A'; 100]);
        content.extend_from_slice(b") Tj ET ");
    }
    let mut doc = only("cases.pdf", "fill");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 20,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

// ---- П3: Type 3 (бриф П3, «Проверки») ----

/// Случаи (а) П3 против исходника (`t3-clip-mixed`, `t3-d1image` — против ожидания).
const PLATES_P3: [&str; 9] = [
    "t3",
    "t3-stroke",
    "t3-d1color",
    "t3-d0big",
    "mixed",
    "t3-clip7",
    "t3-stencil",
    "t3-d0w",
    "t3-space",
];

/// Случаи (б) П3: gs и стандарт сходятся (прокси шага 0.5, `tests/proxy.rs`).
const GS_PAIRS_P3: [&str; 6] = [
    "t3",
    "t3-stroke",
    "t3-d1color",
    "t3-d0big",
    "mixed",
    "t3-space",
];

/// Поток `CharProcs` глифа `glyph` шрифта `font` страницы 1.
fn char_proc(doc: &Document, font: &str, glyph: &str) -> ObjId {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    let f = fonts
        .get(font.as_bytes())
        .and_then(Object::as_ref_id)
        .unwrap();
    let Some(Object::Dict(procs)) = dict(doc, f).get(b"CharProcs").cloned() else {
        panic!()
    };
    procs
        .get(glyph.as_bytes())
        .and_then(Object::as_ref_id)
        .unwrap()
}

fn put_stream(doc: &mut Document, id: ObjId, bytes: &[u8]) {
    let bytes = bytes.to_vec();
    doc.batch(|b| {
        b.put(
            id,
            Put::Stream {
                dict: ifpdf_model::Dict::default(),
                data: StreamData::Plain(ifpdf_model::Bytes::from(bytes)),
            },
        )
    })
    .unwrap();
}

/// (а) П3: пластины исходника и перевода — сдвиг края в пределах порога или выхода gs;
/// `t3-d1image` — против исходника, где у глифа нет изображения (§8.6.8, табл. 111: рендер
/// исходника его рисует — замер шага 0.5).
#[test]
fn p3_plates_source_against_translation() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = (0, 0);
    let mut bad = Vec::new();
    for name in PLATES_P3 {
        let (src, out, _) = translate(name);
        let w = worst(&src, &out);
        let f = floor_in(&GS_PAIRS_P3, name, &src, &gs);
        let allowed = (E72.max(f.0), E300.max(f.1));
        println!(
            "{name}\tE72={}\tE300={}\tgs: E72={}\tE300={}",
            w.0, w.1, f.0, f.1
        );
        if w.0 > allowed.0 || w.1 > allowed.1 {
            bad.push((name, w, allowed));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    // Ожидания по стандарту, где рендер исходника иначе: `t3-d1image` — глиф без
    // изображения (§8.6.8, табл. 111; замер шага 0.5); `t3-clip-mixed` — обтравка только
    // контуром «A», страница без показа Type 3 (§9.3.6).
    let mut expect = only("cases.pdf", "t3-d1image");
    let img = char_proc(&expect, "T6", "img");
    put_stream(
        &mut expect,
        img,
        b"1000 0 0 0 1000 1000 d1 100 100 200 200 re f",
    );
    let mut alone = only("cases.pdf", "t3-clip-mixed");
    set_content(
        &mut alone,
        b"BT 7 Tr /F1 48 Tf 10 50 Td (A) Tj ET 0 1 0 rg 0 0 200 200 re f",
    );
    for (name, expect) in [("t3-d1image", expect), ("t3-clip-mixed", alone)] {
        let (src, out, _) = translate(name);
        let w = worst(&expect, &out);
        let r = worst(&src, &expect);
        println!(
            "{name} (ожидание)\tE72={}\tE300={}\tрендер исходника против ожидания: E72={}\tE300={}",
            w.0, w.1, r.0, r.1
        );
        if w.0 > E72 || w.1 > E300 {
            bad.push((name, w, (E72, E300)));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    println!("наибольшее: E72={} E300={}", far.0, far.1);
    assert!(bad.is_empty(), "шире порога: {bad:?}");
}

/// (б) П3: наш выход против выхода gs, 300 dpi.
#[test]
fn p3_plates_against_gs() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut bad = Vec::new();
    for name in GS_PAIRS_P3 {
        let (_, out, _) = translate(name);
        let c = case(name);
        for p in 1..=c.pages {
            let (e, n) = edge(&out, p, &gs, c.first + p - 1, 300);
            println!("{name}\tE={e}\tотлично={n}");
            if e > EGS {
                bad.push((name, e));
            }
        }
    }
    assert!(bad.is_empty(), "шире порога: {bad:?}");
}

/// Шрифт Type 3 `/T9` страницы 1: глифы `procs` (имя, поток) в `/CharProcs`, коды с 97 —
/// по именам `codes`; `/FontMatrix` `matrix`; `/Resources` `res` (`None` — нет).
fn t3_font(
    doc: &mut Document,
    procs: &[(&str, &[u8])],
    codes: &[&str],
    matrix: [f64; 6],
    res: Option<ifpdf_model::Dict>,
) {
    let mut char_procs = ifpdf_model::Dict::default();
    for (n, data) in procs {
        let data = data.to_vec();
        let id = doc
            .batch(|b| {
                b.add(Put::Stream {
                    dict: ifpdf_model::Dict::default(),
                    data: StreamData::Plain(ifpdf_model::Bytes::from(data)),
                })
            })
            .unwrap();
        char_procs.insert(Name::new(*n), Object::Ref(id));
    }
    let real = |v: f64| {
        if v.fract() == 0.0 {
            Object::Int(v as i64)
        } else {
            Object::Real(ifpdf_model::Real::new(v).unwrap())
        }
    };
    let mut enc = ifpdf_model::Dict::default();
    let mut diff = vec![Object::Int(97)];
    diff.extend(codes.iter().map(|c| name(c)));
    enc.insert(Name::new("Differences"), Object::Array(diff));
    let mut f = ifpdf_model::Dict::default();
    f.insert(Name::new("Type"), name("Font"));
    f.insert(Name::new("Subtype"), name("Type3"));
    f.insert(
        Name::new("FontBBox"),
        Object::Array(vec![real(0.0), real(0.0), real(1000.0), real(1000.0)]),
    );
    f.insert(
        Name::new("FontMatrix"),
        Object::Array(matrix.iter().map(|v| real(*v)).collect()),
    );
    f.insert(Name::new("CharProcs"), Object::Dict(char_procs));
    f.insert(Name::new("Encoding"), Object::Dict(enc));
    f.insert(Name::new("FirstChar"), Object::Int(97));
    f.insert(Name::new("LastChar"), Object::Int(96 + codes.len() as i64));
    f.insert(
        Name::new("Widths"),
        Object::Array(codes.iter().map(|_| Object::Int(1000)).collect()),
    );
    if let Some(r) = res {
        f.insert(Name::new("Resources"), Object::Dict(r));
    }
    let font = doc.batch(|b| b.add(Put::Object(Object::Dict(f)))).unwrap();
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    edit(doc, page, |p| {
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let mut fonts = match res.get(b"Font") {
            Some(Object::Dict(d)) => d.clone(),
            _ => ifpdf_model::Dict::default(),
        };
        fonts.insert(Name::new("T9"), Object::Ref(font));
        res.insert(Name::new("Font"), Object::Dict(fonts));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
}

const FM: [f64; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];

/// Словарь ресурсов с одной записью `cat` → `key` → `value`.
fn res_with(cat: &str, key: &str, value: Object) -> ifpdf_model::Dict {
    let mut inner = ifpdf_model::Dict::default();
    inner.insert(Name::new(key), value);
    let mut r = ifpdf_model::Dict::default();
    r.insert(Name::new(cat), Object::Dict(inner));
    r
}

/// Поток страницы 1 выхода.
fn page_stream(doc: &Document) -> ObjId {
    dict(doc, doc.page(1).unwrap().unwrap().id().unwrap())
        .get(b"Contents")
        .and_then(Object::as_ref_id)
        .unwrap()
}

/// (в) П3: строение выхода по случаям.
#[test]
fn p3_structure() {
    let text_ops: [&[u8]; 7] = [b"BT", b"ET", b"Tj", b"TJ", b"'", b"\"", b"Tf"];
    let check = |name: &str, out: &Document| {
        for id in content_streams(out)
            .into_iter()
            .chain(std::iter::once(page_stream(out)))
        {
            let o = ops(out, id);
            assert!(
                !o.iter().any(|x| text_ops.contains(&x.as_slice())),
                "{name}: текст в потоке {id:?}: {o:?}"
            );
        }
    };
    let do_count = |out: &Document| {
        ops(out, page_stream(out))
            .iter()
            .filter(|o| o.as_slice() == b"Do")
            .count()
    };
    // t3: форм 2, Do 4, в формах нет d0/d1; словарей Type 3 и потоков CharProcs нет.
    let (src, out, _) = translate("t3");
    check("t3", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 2, "t3: формы {forms:?}");
    assert_eq!(do_count(&out), 4);
    for (_, id) in &forms {
        let o = ops(&out, *id);
        assert!(!o.iter().any(|x| x == b"d0" || x == b"d1"), "t3: {o:?}");
    }
    let alive = reachable(&out);
    for id in &alive {
        let d = dict(&out, *id);
        assert_ne!(
            d.get(b"Subtype").and_then(Object::as_name),
            Some(&b"Type3"[..]),
            "t3: словарь Type 3 достижим"
        );
    }
    for glyph in ["sq", "tri"] {
        let p = char_proc(&src, "T3", glyph);
        assert!(
            !alive.iter().any(|id| matches!(
                out.get(*id)
                    .unwrap()
                    .map(|o| matches!(o.body, ifpdf_model::Body::Stream(_))),
                Some(true)
            ) && data(&out, *id) == data(&src, p)
                && ops(&out, *id)
                    .first()
                    .is_some_and(|o| o == b"d0" || o == b"d1")),
            "t3: поток CharProcs {glyph} достижим"
        );
    }
    // t3-stencil: /Matrix — байты FontMatrix /T5; оба BI маски в формах.
    let (_, out, _) = translate("t3-stencil");
    check("t3-stencil", &out);
    let bytes = saved(&out);
    let matrix = b"/Matrix [0.00048828125 0 0 0.00048828125 0 0]";
    assert!(
        bytes.windows(matrix.len()).any(|w| w == matrix),
        "t3-stencil: /Matrix не байт в байт"
    );
    let forms = page_forms(&out);
    let bi: usize = forms
        .iter()
        .map(|(_, id)| {
            ops(&out, *id)
                .iter()
                .filter(|o| o.as_slice() == b"BI")
                .count()
        })
        .sum();
    assert_eq!(bi, 2, "t3-stencil: BI маски в формах");
    // t3-d1color: в форме нет rg; t3-d1image: BI нет, re f есть; t3-d1out: /BBox.
    let (_, out, _) = translate("t3-d1color");
    check("t3-d1color", &out);
    for (_, id) in page_forms(&out) {
        let o = ops(&out, id);
        assert!(!o.iter().any(|x| x == b"rg"), "t3-d1color: {o:?}");
    }
    let (_, out, _) = translate("t3-d1image");
    check("t3-d1image", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    let o = ops(&out, forms[0].1);
    assert!(!o.iter().any(|x| x == b"BI"), "t3-d1image: {o:?}");
    assert!(
        o.iter().any(|x| x == b"re") && o.iter().any(|x| x == b"f"),
        "t3-d1image: {o:?}"
    );
    let (_, out, _) = translate("t3-d1out");
    check("t3-d1out", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    assert_eq!(
        dict(&out, forms[0].1).get(b"BBox"),
        Some(&Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(500),
            Object::Int(500)
        ]))
    );
    // Два кода /Differences на одно имя: форма одна, Do 2.
    let glyph: &[u8] = b"1000 0 d0 100 100 800 800 re f";
    let mut doc = only("cases.pdf", "t3");
    t3_font(
        &mut doc,
        &[("g", glyph)],
        &["g", "g"],
        FM,
        Some(Default::default()),
    );
    set_content(&mut doc, b"BT /T9 40 Tf 10 100 Td (ab) Tj ET");
    let (out, _) = translated(doc);
    assert_eq!(page_forms(&out).len(), 1, "два кода: одна форма");
    assert_eq!(do_count(&out), 2);
    // Шрифт без /Resources, глиф без имён: /Resources << >>.
    let mut doc = only("cases.pdf", "t3");
    t3_font(&mut doc, &[("g", glyph)], &["g"], FM, None);
    set_content(&mut doc, b"BT /T9 40 Tf 10 100 Td (a) Tj ET");
    let (out, _) = translated(doc);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    assert_eq!(
        dict(&out, forms[0].1).get(b"Resources"),
        Some(&Object::Dict(Default::default()))
    );
    // t3-clip7: на месте показа и ET ничего, W нет, Do нет.
    let (_, out, _) = translate("t3-clip7");
    check("t3-clip7", &out);
    let o = ops(&out, page_stream(&out));
    assert!(
        !o.iter().any(|x| x == b"W" || x == b"Do"),
        "t3-clip7: {o:?}"
    );
    // Тот же глиф, показанный и в режиме 0, в режиме 7 тоже ничего не пишет.
    let (out, _) = translated_content(
        "t3-clip7",
        b"BT /T3 40 Tf 10 150 Td (a) Tj ET BT /T3 40 Tf 7 Tr 10 100 Td (ab) Tj ET",
    );
    let o = ops(&out, page_stream(&out));
    assert!(!o.iter().any(|x| x == b"W"), "t3-clip7 и режим 0: {o:?}");
    assert_eq!(
        do_count(&out),
        1,
        "t3-clip7 и режим 0: Do только у режима 0"
    );
    // t3-d0w: рамка d0 — по всем вызовам: в ней обводка второго вызова (40 w, линия
    // 100…900 на y = 500 в пространстве глифа — полуширина 20).
    let (_, out, _) = translate("t3-d0w");
    check("t3-d0w", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    let Some(Object::Array(b)) = dict(&out, forms[0].1).get(b"BBox").cloned() else {
        panic!("t3-d0w: /BBox")
    };
    let b: Vec<f64> = b
        .iter()
        .map(|o| match o {
            Object::Int(i) => *i as f64,
            Object::Real(r) => r.value(),
            _ => f64::NAN,
        })
        .collect();
    assert!(
        b[0] <= 100.0 && b[1] <= 480.0 && b[2] >= 900.0 && b[3] >= 520.0,
        "t3-d0w: /BBox {b:?}"
    );
    // t3-clip-mixed: путь W n — только из контура «A»: как у той же страницы без Type 3.
    let (_, out, _) = translate("t3-clip-mixed");
    check("t3-clip-mixed", &out);
    let (alone, _) = translated_content(
        "t3-clip-mixed",
        b"BT 7 Tr /F1 48 Tf 10 50 Td (A) Tj ET 0 1 0 rg 0 0 200 200 re f",
    );
    let path = |d: &Document| {
        let c = clip_path(&data(d, page_stream(d)));
        let t: Vec<Vec<u8>> = c
            .split(u8::is_ascii_whitespace)
            .filter(|t| !t.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        let m = t.iter().position(|x| x == b"m").expect("m");
        t[m - 2..].to_vec()
    };
    assert_eq!(path(&out), path(&alone), "t3-clip-mixed: путь W n");
    // t3-space: форм и Do — по рисующим глифам (`sq` дважды, `sp` — ничего).
    let (_, out, _) = translate("t3-space");
    check("t3-space", &out);
    assert_eq!(page_forms(&out).len(), 1, "t3-space: формы");
    assert_eq!(do_count(&out), 2, "t3-space: Do");
}

/// Отказ перевода страницы случая `t3` с шрифтом `/T9` (`font`) и содержимым `content`:
/// документ прежний.
fn t3_refused(font: impl FnOnce(&mut Document), content: &[u8]) -> ifpdf_text_paths::Error {
    t3_refused_in("t3", font, content)
}

/// То же на странице случая `base`.
fn t3_refused_in(
    base: &str,
    font: impl FnOnce(&mut Document),
    content: &[u8],
) -> ifpdf_text_paths::Error {
    let mut doc = only("cases.pdf", base);
    font(&mut doc);
    set_content(&mut doc, content);
    let before = saved(&doc);
    match run(&mut doc, &plan(), &Limits::default()) {
        Err(e) => {
            assert_eq!(saved(&doc), before, "{e}: документ прежний");
            e
        }
        Ok(r) => panic!(
            "{}: перевод без отказа: {r:?}",
            String::from_utf8_lossy(content)
        ),
    }
}

/// Отказы П3 (бриф, «Отказы»): код, подстрока причины, непустое место; документ прежний.
#[test]
fn p3_refusals() {
    let show: &[u8] = b"BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let check = |e: ifpdf_text_paths::Error, code: &str, why: &str, what: &str| {
        assert_eq!(e.code, code, "{what}: {e}");
        assert!(e.text.contains(why), "{what}: ждали «{why}»: {e}");
        assert!(!e.places.is_empty(), "{what}: нет места: {e}");
    };
    let glyph = |proc: &'static [u8], res: Option<ifpdf_model::Dict>| {
        move |d: &mut Document| t3_font(d, &[("g", proc)], &["g"], FM, res)
    };
    let empty = || Some(ifpdf_model::Dict::default());
    let nr = codes::NOT_READY;
    // d1 с обводкой, с /G0 gs, с Do формы.
    let d1 = "d1: gs or stroke";
    let e = t3_refused(
        glyph(b"1000 0 0 0 1000 1000 d1 0 0 m 500 500 l S", empty()),
        show,
    );
    check(e, nr, d1, "d1 S");
    let mut g0 = ifpdf_model::Dict::default();
    g0.insert(Name::new("LW"), Object::Int(3));
    let e = t3_refused(
        glyph(
            b"1000 0 0 0 1000 1000 d1 /G0 gs 0 0 500 500 re f",
            Some(res_with("ExtGState", "G0", Object::Dict(g0))),
        ),
        show,
    );
    check(e, nr, d1, "d1 gs");
    let e = t3_refused(
        |d: &mut Document| {
            let form = d
                .batch(|b| {
                    let mut f = ifpdf_model::Dict::default();
                    f.insert(Name::new("Type"), name("XObject"));
                    f.insert(Name::new("Subtype"), name("Form"));
                    f.insert(
                        Name::new("BBox"),
                        Object::Array(vec![
                            Object::Int(0),
                            Object::Int(0),
                            Object::Int(1000),
                            Object::Int(1000),
                        ]),
                    );
                    b.add(Put::Stream {
                        dict: f,
                        data: StreamData::Plain(ifpdf_model::Bytes::from(
                            b"0 0 500 500 re f".to_vec(),
                        )),
                    })
                })
                .unwrap();
            t3_font(
                d,
                &[("g", b"1000 0 0 0 1000 1000 d1 /Fm0 Do")],
                &["g"],
                FM,
                Some(res_with("XObject", "Fm0", Object::Ref(form))),
            )
        },
        show,
    );
    check(e, nr, "d1: Do of a form", "d1 Do формы");
    // Скрытый показ (t3-hidden).
    let mut doc = only("cases.pdf", "t3-hidden");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(saved(&doc), before, "t3-hidden: документ прежний");
    check(e, nr, "visible = false", "t3-hidden");
    // Первый оператор не d0/d1.
    let e = t3_refused(glyph(b"1 0 0 rg 500 0 d0", empty()), show);
    check(e, nr, "first operator", "1 0 0 rg 500 0 d0");
    // sh без /BBox в d0.
    let mut sh = ifpdf_model::Dict::default();
    sh.insert(Name::new("ShadingType"), Object::Int(2));
    sh.insert(Name::new("ColorSpace"), name("DeviceGray"));
    sh.insert(
        Name::new("Coords"),
        Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(1000),
            Object::Int(0),
        ]),
    );
    let mut func = ifpdf_model::Dict::default();
    func.insert(Name::new("FunctionType"), Object::Int(2));
    func.insert(
        Name::new("Domain"),
        Object::Array(vec![Object::Int(0), Object::Int(1)]),
    );
    func.insert(Name::new("N"), Object::Int(1));
    sh.insert(Name::new("Function"), Object::Dict(func));
    let e = t3_refused(
        glyph(
            b"1000 0 d0 0 0 500 500 re W n /Sh0 sh",
            Some(res_with("Shading", "Sh0", Object::Dict(sh))),
        ),
        show,
    );
    check(e, nr, "sh without the shading /BBox", "sh d0");
    // Текст внутри глифа; Type 3 в глифе Type 3.
    let text = "text inside a glyph";
    let e = t3_refused_in(
        "mixed",
        |d: &mut Document| {
            let page = dict(d, d.page(1).unwrap().unwrap().id().unwrap());
            let Some(Object::Dict(res)) = page.get(b"Resources") else {
                panic!()
            };
            let Some(Object::Dict(fonts)) = res.get(b"Font") else {
                panic!()
            };
            let f1 = fonts.get(b"F1").cloned().unwrap();
            t3_font(
                d,
                &[("g", b"1000 0 d0 BT /F1 1 Tf (x) Tj ET")],
                &["g"],
                FM,
                Some(res_with("Font", "F1", f1)),
            )
        },
        show,
    );
    check(e, nr, text, "BT в d0");
    let e = t3_refused_in(
        "mixed",
        |d: &mut Document| {
            let page = dict(d, d.page(1).unwrap().unwrap().id().unwrap());
            let Some(Object::Dict(res)) = page.get(b"Resources") else {
                panic!()
            };
            let Some(Object::Dict(fonts)) = res.get(b"Font") else {
                panic!()
            };
            let t3 = fonts.get(b"T3").cloned().unwrap();
            t3_font(
                d,
                &[("g", b"1000 0 d0 BT /T3 1 Tf (a) Tj ET")],
                &["g"],
                FM,
                Some(res_with("Font", "T3", t3)),
            )
        },
        show,
    );
    check(e, nr, text, "Type 3 в глифе Type 3");
    // `Tf` в глифе без `BT` — тот же отказ п. 8 (ревью диффа П3, 4).
    let e = t3_refused(glyph(b"1000 0 d0 /T9 1 Tf 0 0 500 500 re f", empty()), show);
    check(e, nr, text, "Tf в d0");
    // `d1` не первым — отказ с местом (ревью диффа П3, 6).
    let e = t3_refused(
        glyph(
            b"0 0 0 0 1000 1000 d1 0 0 500 500 re f 0 0 0 0 1000 1000 d1",
            empty(),
        ),
        show,
    );
    check(e, nr, "not the first", "повторный d1");
    // TK true (по умолчанию) и /ca 0.5; с глифом `BT` — тоже Р12: отказ места показа
    // раньше отказа глифа (п. 9, ревью диффа П3, 2).
    for proc in [&b"1000 0 d0 0 0 500 500 re f"[..], b"1000 0 d0 BT ET"] {
        let e = t3_refused(
            |d: &mut Document| {
                glyph(proc, empty())(d);
                let page = d.page(1).unwrap().unwrap().id().unwrap();
                edit(d, page, |p| {
                    let Some(Object::Dict(res)) = p.get(b"Resources") else {
                        panic!()
                    };
                    let mut res = res.clone();
                    let mut ca = ifpdf_model::Dict::default();
                    ca.insert(
                        Name::new("ca"),
                        Object::Real(ifpdf_model::Real::new(0.5).unwrap()),
                    );
                    let mut gs = match res.get(b"ExtGState") {
                        Some(Object::Dict(g)) => g.clone(),
                        _ => ifpdf_model::Dict::default(),
                    };
                    gs.insert(Name::new("ca5"), Object::Dict(ca));
                    res.insert(Name::new("ExtGState"), Object::Dict(gs));
                    p.insert(Name::new("Resources"), Object::Dict(res));
                });
            },
            b"/ca5 gs BT /T9 40 Tf 10 100 Td (a) Tj ET",
        );
        check(e, nr, "text knockout (TK)", &String::from_utf8_lossy(proc));
    }
    // Узор заливки: режим 0 и режим 1.
    for content in [
        &b"/Pattern cs /P scn BT /T9 40 Tf 10 100 Td (a) Tj ET"[..],
        b"BT /T9 40 Tf 1 Tr /Pattern cs /P scn 0 G 10 100 Td (a) Tj ET",
    ] {
        let e = t3_refused_in(
            "pattern",
            glyph(b"1000 0 d0 0 0 500 500 re f", empty()),
            content,
        );
        check(e, nr, "pattern", &String::from_utf8_lossy(content));
    }
    // Type 3 в форме без /Resources.
    let e = t3_refused(
        |d: &mut Document| {
            glyph(b"1000 0 d0 0 0 500 500 re f", empty())(d);
            let form = d
                .batch(|b| {
                    let mut f = ifpdf_model::Dict::default();
                    f.insert(Name::new("Type"), name("XObject"));
                    f.insert(Name::new("Subtype"), name("Form"));
                    f.insert(
                        Name::new("BBox"),
                        Object::Array(vec![
                            Object::Int(0),
                            Object::Int(0),
                            Object::Int(200),
                            Object::Int(200),
                        ]),
                    );
                    b.add(Put::Stream {
                        dict: f,
                        data: StreamData::Plain(ifpdf_model::Bytes::from(show.to_vec())),
                    })
                })
                .unwrap();
            let page = d.page(1).unwrap().unwrap().id().unwrap();
            edit(d, page, |p| {
                let Some(Object::Dict(res)) = p.get(b"Resources") else {
                    panic!()
                };
                let mut res = res.clone();
                let mut x = match res.get(b"XObject") {
                    Some(Object::Dict(g)) => g.clone(),
                    _ => ifpdf_model::Dict::default(),
                };
                x.insert(Name::new("XN"), Object::Ref(form));
                res.insert(Name::new("XObject"), Object::Dict(x));
                p.insert(Name::new("Resources"), Object::Dict(res));
            });
        },
        b"/XN Do",
    );
    check(e, nr, "no /Resources of its own", "форма без /Resources");
    // Шрифт без /Resources, глиф зовёт /Im0 Do.
    let e = t3_refused(glyph(b"1000 0 d0 /Im0 Do", None), show);
    check(e, nr, "font has no /Resources", "/Im0 Do без /Resources");
    // BI с /CS /CS0 и с /ColorSpace /CS0.
    for proc in [
        &b"1000 0 d0 q 500 0 0 500 0 0 cm BI /W 1 /H 1 /CS /CS0 /BPC 8 ID \x80 EI Q"[..],
        b"1000 0 d0 q 500 0 0 500 0 0 cm BI /W 1 /H 1 /ColorSpace /CS0 /BPC 8 ID \x80 EI Q",
    ] {
        let e = t3_refused(
            |d: &mut Document| {
                t3_font(
                    d,
                    &[("g", proc)],
                    &["g"],
                    FM,
                    Some(res_with("ColorSpace", "CS0", name("DeviceGray"))),
                )
            },
            show,
        );
        check(
            e,
            nr,
            "BI with a colour space resource name",
            &String::from_utf8_lossy(proc),
        );
    }
    // Вырожденная FontMatrix — transform.text_repair.
    let e = t3_refused(
        |d: &mut Document| {
            t3_font(
                d,
                &[("g", b"1000 0 d0 0 0 500 500 re f")],
                &["g"],
                [0.0; 6],
                Some(Default::default()),
            )
        },
        show,
    );
    assert_eq!(e.code, codes::REPAIR, "вырожденная FontMatrix: {e}");
    assert!(
        !e.places.is_empty(),
        "вырожденная FontMatrix: нет места: {e}"
    );
}

/// Бомба: глиф `d1` со 100 000 вырезаемых `0 g`, `Limits::memory` = 1 МиБ —
/// `transform.limit` с `memory` по ходу лексического прохода (ревью диффа П3, 1); документ
/// прежний.
#[test]
fn p3_lex_memory() {
    let mut doc = only("cases.pdf", "t3");
    let mut proc = b"0 0 0 0 1000 1000 d1".to_vec();
    for _ in 0..100_000 {
        proc.extend_from_slice(b" 0 g");
    }
    t3_font(
        &mut doc,
        &[("g", &proc)],
        &["g"],
        FM,
        Some(Default::default()),
    );
    set_content(&mut doc, b"BT /T9 40 Tf 10 100 Td (a) Tj ET");
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 20,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// Режим 7: глиф не пишется, его поток не проверяется (ревью диффа П3, 2) — глиф без
/// `d0`/`d1` не даёт отказа.
#[test]
fn p3_clip_mode_skips_glyph() {
    let mut doc = only("cases.pdf", "t3");
    t3_font(
        &mut doc,
        &[("g", b"0 0 500 500 re f")],
        &["g"],
        FM,
        Some(Default::default()),
    );
    set_content(&mut doc, b"BT /T9 40 Tf 7 Tr 10 100 Td (a) Tj ET");
    run(&mut doc, &plan(), &Limits::default()).unwrap();
}

/// Два прямых Type 3 в `/Font` страницы (ревью диффа П3, 3): после `q /F1 Tf Q` формы
/// `/F0` берут копию своего `/Resources` (`/Z0`), а не `/F1` (`/Z1`).
#[test]
fn p3_direct_fonts() {
    let mut doc = only("cases.pdf", "t3");
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let mut direct = Vec::new();
    for (z, proc) in [
        ("Z0", &b"1000 0 d0 0 0 500 500 re f"[..]),
        ("Z1", b"1000 0 d0 0 0 400 400 re f"),
    ] {
        let res = res_with("ColorSpace", z, name("DeviceGray"));
        t3_font(&mut doc, &[("g", proc)], &["g"], FM, Some(res));
        let Some(Object::Dict(r)) = dict(&doc, page).get(b"Resources").cloned() else {
            panic!()
        };
        let Some(Object::Dict(f)) = r.get(b"Font") else {
            panic!()
        };
        direct.push(dict(
            &doc,
            f.get(b"T9").and_then(Object::as_ref_id).unwrap(),
        ));
    }
    edit(&mut doc, page, |p| {
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let Some(Object::Dict(fonts)) = res.get(b"Font") else {
            panic!()
        };
        let mut fonts = fonts.clone();
        fonts.remove(b"T9");
        fonts.insert(Name::new("F0"), Object::Dict(direct[0].clone()));
        fonts.insert(Name::new("F1"), Object::Dict(direct[1].clone()));
        res.insert(Name::new("Font"), Object::Dict(fonts));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
    set_content(
        &mut doc,
        b"BT /F1 40 Tf 10 100 Td (a) Tj ET BT /F0 40 Tf ET q /F1 40 Tf Q BT 10 200 Td (a) Tj ET",
    );
    run(&mut doc, &plan(), &Limits::default()).unwrap();
    let Some(Object::Dict(res)) = dict(&doc, page).get(b"Resources").cloned() else {
        panic!()
    };
    let Some(Object::Dict(xs)) = res.get(b"XObject") else {
        panic!()
    };
    let mut seen = 0;
    for (_, x) in xs.iter() {
        let form = dict(&doc, x.as_ref_id().unwrap());
        let (Some(Object::Array(bbox)), Some(r)) = (form.get(b"BBox"), form.get(b"Resources"))
        else {
            continue;
        };
        let wide = match bbox.get(2) {
            Some(Object::Int(v)) => *v > 450,
            Some(Object::Real(v)) => v.value() > 450.0,
            o => panic!("/BBox: {o:?}"),
        };
        let r = dict(&doc, r.as_ref_id().unwrap());
        let Some(Object::Dict(cs)) = r.get(b"ColorSpace") else {
            panic!("нет /ColorSpace: {r:?}")
        };
        let own = if wide { "Z0" } else { "Z1" };
        assert!(cs.contains_key(own.as_bytes()), "форма {wide}: {cs:?}");
        seen += 1;
    }
    assert_eq!(seen, 2, "{xs:?}");
}

/// Бомба: Type 3 на 200 рисующих кодов (свой поток у каждого), `Limits::forms` = 100 —
/// `transform.limit` с `forms`, документ прежний.
#[test]
fn p3_forms_limit() {
    let mut doc = only("cases.pdf", "t3");
    let names: Vec<String> = (0..200).map(|i| format!("g{i}")).collect();
    let procs: Vec<(&str, &[u8])> = names
        .iter()
        .map(|n| (n.as_str(), &b"1000 0 d0 100 100 800 800 re f"[..]))
        .collect();
    let codes: Vec<&str> = names.iter().map(String::as_str).collect();
    t3_font(&mut doc, &procs, &codes, FM, Some(Default::default()));
    // Коды 50…249: `/Differences` и `/FirstChar` с 50.
    let page = dict(&doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    let font = fonts.get(b"T9").and_then(Object::as_ref_id).unwrap();
    edit(&mut doc, font, |f| {
        let Some(Object::Dict(enc)) = f.get(b"Encoding") else {
            panic!()
        };
        let mut enc = enc.clone();
        let Some(Object::Array(diff)) = enc.get(b"Differences") else {
            panic!()
        };
        let mut diff = diff.clone();
        diff[0] = Object::Int(50);
        enc.insert(Name::new("Differences"), Object::Array(diff));
        f.insert(Name::new("Encoding"), Object::Dict(enc));
        f.insert(Name::new("FirstChar"), Object::Int(50));
        f.insert(Name::new("LastChar"), Object::Int(249));
    });
    let mut content = b"BT /T9 4 Tf 10 100 Td <".to_vec();
    for c in 50u32..250 {
        content.extend_from_slice(format!("{c:02x}").as_bytes());
    }
    content.extend_from_slice(b"> Tj ET");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        forms: 100,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("forms"), "{e}");
    assert_eq!(saved(&doc), before);
}
