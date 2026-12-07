//! ExtGState, полутоны и намерения П3б (бриф S1-53 П3б, проверки 1–5): 15930-7 §6.13, 6.20,
//! 6.23 на обходе П3а. Пары — Принцип (а): правила `error` мутации минус правила базы = E_r.
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Level, Limits, Report, Status, Verdict};
use ifpdf_pdfx::{RULES, X1a2001, X4, X4p, old_variant};

mod common;
use common::{
    Base, TONE, VeraCase, gs, gstate, pattern2, report_bytes, stream, swap, trapped,
    verapdf_agrees, widget_gs,
};

const TRANSFER: &str = "pdfx.gs.transfer";
const HALFTONE: &str = "pdfx.gs.halftone";
const BLEND: &str = "pdfx.gs.blend_mode";
const INTENT: &str = "pdfx.intent";
const ACTIONS: &str = "pdfx.actions";
const PRESENTATIONS: &str = "pdfx.presentations";
const XFA: &str = "pdfx.xfa";
/// Правила П3б на обходе (без `xfa`: он обход не строит).
const WALKED: [&str; 6] = [TRANSFER, HALFTONE, BLEND, INTENT, ACTIONS, PRESENTATIONS];

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

/// Пара: E_r = правила `error` мутации минус правила базы.
#[track_caller]
fn pair(
    base: &Base,
    part: &'static ifpdf_conform::Part,
    expected: &[&str],
    mutate: impl Fn(&mut Base),
) -> Report {
    let before = base.report(Some(part));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(part));
    let diff: BTreeSet<&str> = errors(&after)
        .difference(&errors(&before))
        .copied()
        .collect();
    assert_eq!(
        diff,
        expected.iter().copied().collect(),
        "{:#?}\n{:#?}",
        after.findings,
        after.unchecked
    );
    after
}

fn count(report: &Report, rule: &str) -> usize {
    report.findings.iter().filter(|f| f.rule == rule).count()
}

fn objects(report: &Report, rule: &str) -> Vec<u32> {
    report
        .findings
        .iter()
        .filter(|f| f.rule == rule)
        .filter_map(|f| f.place.object.map(|id| id.num))
        .collect()
}

/// Полутон типа 5 в `/HT` ExtGState 10: `/Default` — тип 1, `components` — остальные ключи.
fn five(default: &str, components: &str) -> String {
    format!("/HT << /HalftoneType 5 /Default << {TONE}{default} >> {components} >>")
}

const TF: &str = " /TransferFunction /Identity";

/// Мутация базы с параметром (полутон `/HalftoneName`).
type Mutation = fn(&mut Base, &str);

#[test]
fn bases() {
    // 1. Без находок П3б; «не реализовано» — ровно правила со статусом `NotImplemented`; у
    // `intent` — «посадка П4».
    for (base, part) in [
        (Base::x4(), &X4),
        (Base::x4p(), &X4p),
        (gs(), &X4),
        (widget_gs(), &X4),
        (pattern2(), &X4),
        (trapped(), &X4),
    ] {
        let report = base.report(Some(part));
        let p3b: Vec<_> = report
            .findings
            .iter()
            .filter(|f| WALKED.contains(&f.rule) || f.rule == XFA)
            .collect();
        assert!(p3b.is_empty(), "{p3b:#?}");
        let not_implemented: BTreeSet<&str> = report
            .unchecked
            .iter()
            .filter(|u| u.reason.starts_with("not implemented"))
            .map(|u| u.rule)
            .collect();
        let expected: BTreeSet<&str> = RULES
            .iter()
            .filter(|(rule, _)| {
                matches!(rule.status, Status::NotImplemented { .. }) && rule.clause(part).is_some()
            })
            .map(|(rule, _)| rule.id)
            .collect();
        assert_eq!(not_implemented, expected);
        let p3b_unchecked: Vec<_> = report
            .unchecked
            .iter()
            .filter(|u| WALKED.contains(&u.rule) || u.rule == XFA)
            .collect();
        // The `ri` and inline image `unchecked` ("посадка П4") is gone since П4.
        assert!(p3b_unchecked.is_empty(), "{p3b_unchecked:#?}");
    }
}

#[test]
fn transfer() {
    let b = gs();
    // 2. Откат 1 (`/TR2 /Default`), откат 17 (ссылка на `null`).
    pair(&b, &X4, &[TRANSFER], |m| gstate(m, "/TR /Identity"));
    pair(&b, &X4, &[TRANSFER], |m| gstate(m, "/HTP [0 0]"));
    pair(&b, &X4, &[TRANSFER], |m| gstate(m, "/TR2 /Identity"));
    pair(&b, &X4, &[], |m| gstate(m, "/TR2 /Default"));
    pair(&b, &X4, &[], |m| gstate(m, "/TR 99 0 R"));
    pair(&b, &X4, &[], |m| {
        gstate(m, "/HTP 13 0 R");
        m.extra.push("null".to_string());
    });
    // Косвенный `/ExtGState` с прямым и косвенным ExtGState c `/TR` — две находки. Откат 7.
    let mut map = gs();
    swap(
        &mut map.page,
        "/ExtGState << /G0 10 0 R >>",
        "/ExtGState 13 0 R",
    );
    map.extra
        .push("<< /G0 10 0 R /G1 << /CA 1 >> >>".to_string());
    let report = pair(&map, &X4, &[TRANSFER], |m| {
        gstate(m, "/TR /Identity");
        swap(
            &mut m.extra[3],
            "/G1 << /CA 1 >>",
            "/G1 << /CA 1 /TR /Identity >>",
        );
    });
    assert_eq!(
        objects(&report, TRANSFER),
        vec![10, 13],
        "{:#?}",
        report.findings
    );
    // ExtGState по месту, а не по ключам: `/TR` мягкой маски, `/TR` вне ресурсов. Откат 6.
    pair(&b, &X4, &[], |m| {
        m.extra
            .push("<< /S /Luminosity /TR /Identity >>".to_string())
    });
}

#[test]
fn halftone() {
    let b = gs();
    // 2. Тип и имя. Откат 9 (компоненты типа 5).
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, "/HT << /HalftoneType 6 >>")
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &format!("/HT << {TONE} /HalftoneName (x) >>"))
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &five("", "/Cyan << /HalftoneType 10 >>"))
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, "/HT << /Frequency 60 >>")
    });
    // Вещественное — не «не имя» (ревью диффа П3б, ДД5).
    let report = pair(&b, &X4, &[HALFTONE], |m| {
        gstate(
            m,
            "/HT << /HalftoneType 1.0 /Frequency 60 /Angle 0 /SpotFunction /Round >>",
        )
    });
    let texts: Vec<&str> = report
        .findings
        .iter()
        .filter(|f| f.rule == HALFTONE)
        .map(|f| f.text.as_str())
        .collect();
    assert!(
        texts
            .iter()
            .all(|text| text.contains("not the integer 1 or 5")),
        "{texts:?}"
    );
    pair(&b, &X4, &[], |m| gstate(m, "/HT /Default"));
    // `/TransferFunction` (Т12, с. 476). Откат 8.
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &format!("/HT << {TONE}{TF} >>"))
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>")))
    });
    pair(&b, &X4, &[HALFTONE], |m| gstate(m, &five(TF, "")));
    let report = pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &five("", "/Spot1 13 0 R /Cyan 13 0 R"));
        m.extra.push(format!("<< {TONE}{TF} >>"));
    });
    assert_eq!(
        objects(&report, HALFTONE),
        vec![13],
        "{:#?}",
        report.findings
    );
    pair(&b, &X4, &[], |m| {
        gstate(m, &five("", &format!("/Spot1 << {TONE}{TF} >>")))
    });
    pair(&b, &X4, &[], |m| {
        gstate(m, &five(TF, &format!("/Spot1 << {TONE} >>")))
    });
    pair(&b, &X4, &[], |m| {
        gstate(m, &five(TF, ""));
        swap(
            &mut m.page,
            "/XObject",
            "/ColorSpace << /CS0 13 0 R >> /XObject",
        );
        m.extra.push(
            "[/Separation /Spot2 /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>]"
                .to_string(),
        );
    });
}

#[test]
fn halftone_without_space() {
    // 2. Без `GTS_PDFX`: ключ у основной краски не решается (Т43). Откат 13.
    let mut b = gs();
    swap(&mut b.catalog, " /OutputIntents [5 0 R]", "");
    let unknown = |report: &Report| {
        report.unchecked.iter().any(|u| {
            u.rule == HALFTONE
                && u.cause == Cause::File
                && u.reason.starts_with("no GTS_PDFX intent")
        })
    };
    let report = pair(&b, &X4, &[], |m| {
        gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>")))
    });
    assert!(unknown(&report), "{:#?}", report.unchecked);
    let report = pair(&b, &X4, &[], |m| {
        gstate(m, &five("", &format!("/Spot1 << {TONE}{TF} >>")))
    });
    assert!(!unknown(&report), "{:#?}", report.unchecked);
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(
            m,
            &five("", &format!("/Cyan << {TONE}{TF} /HalftoneName (x) >>")),
        )
    });
    // X-4p: пространство — `/ProfileCS (CMYK)` (15930-7 прил. A.2).
    let mut p = Base::x4p();
    p.page = gs().page;
    p.extra = gs().extra;
    pair(&p, &X4p, &[HALFTONE], |m| {
        gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>")))
    });
}

#[test]
fn blend_mode() {
    let b = gs();
    // 2. Откат 10 (`Compatible`), откат 11 (массив).
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM /Foo"));
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM [/Multiply /Foo]"));
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM 7"));
    pair(&b, &X4, &[BLEND], |m| {
        gstate(m, "/BM 13 0 R");
        m.extra.push("/Foo".to_string());
    });
    pair(&b, &X4, &[], |m| gstate(m, "/BM /Compatible"));
    pair(&b, &X4, &[], |m| gstate(m, "/BM [/Luminosity /Normal]"));
    // Элемент не имя посреди массива и последним (ревью диффа П3б, ДД1: один проход).
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM [/Normal 5 /Normal]"));
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM [/Normal null]"));
}

#[test]
fn intent() {
    let b = gs();
    // 2.
    pair(&b, &X4, &[INTENT], |m| gstate(m, "/RI /Foo"));
    pair(&b, &X4, &[INTENT], |m| {
        swap(
            &mut m.extra[2],
            "/BitsPerComponent 8",
            "/BitsPerComponent 8 /Intent /Bar",
        )
    });
    pair(&b, &X4, &[], |m| gstate(m, "/RI /Perceptual"));
    pair(&b, &X4, &[], |m| {
        swap(
            &mut m.catalog,
            "/Type /Catalog",
            "/Type /Catalog /OCProperties << /OCGs [13 0 R] /D << /Name (D) /Order [13 0 R] >> >>",
        );
        m.extra
            .push("<< /Type /OCG /Name (L) /Intent /View >>".to_string());
    });
    pair(&b, &X4, &[], |m| {
        m.extra.push(
            "<< /Type /Annot /Subtype /Widget /FT /Btn /Rect [0 0 0 0] /MK << /RI 12 0 R >> >>"
                .to_string(),
        );
    });
    pair(&b, &X4, &[], |m| {
        m.extra.push(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 0 0] /BM /Foo /RI /Foo >>".to_string(),
        );
    });
}

#[test]
fn pattern_type_2() {
    // 2. `/ExtGState` узора типа 2 — само ExtGState (табл. 4.26). Откат 12.
    let b = pattern2();
    let at = "/ExtGState << /CA 1 >>";
    pair(&b, &X4, &[TRANSFER], |m| {
        swap(&mut m.extra[3], at, "/ExtGState << /CA 1 /TR /Identity >>")
    });
    pair(&b, &X4, &[BLEND], |m| {
        swap(&mut m.extra[3], at, "/ExtGState << /CA 1 /BM /Foo >>")
    });
    pair(&b, &X4, &[], |m| {
        swap(
            &mut m.extra[3],
            at,
            "/ExtGState << /CA 1 /SMask << /S /Luminosity /G 15 0 R /TR /Identity >> >>",
        );
        m.extra.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency >>",
            "",
        ));
    });
}

#[test]
fn exemption() {
    // 3. Освобождение 6.2: ExtGState с `/TR`, полутон с `/HalftoneName`, изображение с
    // `/Intent /Bar`.
    let named = format!("/HT << {TONE} /HalftoneName (x) >>");
    let w = widget_gs();
    let cases: [(&str, Mutation); 3] = [
        (TRANSFER, |m, _| {
            swap(&mut m.extra[2], "/CA 1", "/CA 1 /TR /Identity")
        }),
        (HALFTONE, |m, named| {
            swap(&mut m.extra[2], "/CA 1", &format!("/CA 1 {named}"))
        }),
        (INTENT, |m, _| {
            swap(
                &mut m.extra[4],
                "/BitsPerComponent 8",
                "/BitsPerComponent 8 /Intent /Bar",
            )
        }),
    ];
    let mut shared = w.clone();
    shared
        .page
        .push_str(" /Resources << /ExtGState << /G0 12 0 R >> /XObject << /Im0 14 0 R >> >>");
    for (rule, mutate) in cases {
        // а. Только в ресурсах вида виджета со страницы. Откат 3.
        pair(&w, &X4, &[], |m| mutate(m, &named));
        // б. И в ресурсах страницы.
        pair(&shared, &X4, &[rule], |m| mutate(m, &named));
        // д. (б) в X-1a:2001: «посадка П6», находок П3б нет. Brief П3в–П6, D1: a rule whose
        // old variant is written finds it in X-1a:2001 (T2: only colour is exempt).
        let mut old = shared.clone();
        mutate(&mut old, &named);
        let report = old.report(Some(&X1a2001));
        assert!(
            report
                .findings
                .iter()
                .all(|f| !WALKED.contains(&f.rule) || (f.rule == rule && old_variant(rule))),
            "{:#?}",
            report.findings
        );
        if old_variant(rule) {
            assert!(
                report.findings.iter().any(|f| f.rule == rule),
                "{:#?}",
                report.findings
            );
        } else if rule != INTENT {
            assert!(
                report
                    .unchecked
                    .iter()
                    .any(|u| u.rule == rule && u.reason.contains("part P6")),
                "{:#?}",
                report.unchecked
            );
        }
    }
    // в. Ресурсы вида TrapNet — печатные.
    let mut t = trapped();
    t.ap.push_str(" /Resources << /ExtGState << /G0 10 0 R >> >>");
    t.extra = vec!["<< /Type /ExtGState /CA 1 >>".to_string()];
    pair(&t, &X4, &[TRANSFER], |m| {
        swap(&mut m.extra[0], "/CA 1", "/CA 1 /TR /Identity")
    });
    // г. Недостижимый `/Type /ExtGState` с полутоном `/HalftoneName`. Откат 4.
    pair(&gs(), &X4, &[HALFTONE], |m| {
        m.extra.push(format!("<< /Type /ExtGState {named} >>"));
    });
}

const BROKEN: &str = "<< /Type /XObject /Subtype /Image /Width >>";

fn unchecked_walked(report: &Report, text: &str) {
    for rule in WALKED {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File && u.reason.contains(text)),
            "{rule}: {:#?}",
            report.unchecked
        );
    }
    assert!(
        report.unchecked.iter().all(|u| u.rule != XFA),
        "{:#?}",
        report.unchecked
    );
}

#[test]
fn broken() {
    // 4а. Битый номер из ресурсов страницы. Откат 16.
    let mut b = gs();
    swap(&mut b.page, "/Im0 12 0 R", "/Im0 12 0 R /B 13 0 R");
    swap(&mut b.page, " /Contents", " /Annots [15 0 R] /Contents");
    gstate(&mut b, &format!("/TR /Identity {}", five(TF, "")));
    b.extra.push(BROKEN.to_string());
    b.extra
        .push("<< /Type /ExtGState /TR /Identity >>".to_string());
    b.extra.push(
        "<< /Type /Annot /Subtype /Link /Rect [0 0 0 0] /A << /S /URI /URI (http://x) >> >>"
            .to_string(),
    );
    let report = b.report(Some(&X4));
    unchecked_walked(&report, "objects not read");
    assert_ne!(report.verdict, Verdict::Conforms);
    assert_eq!(
        objects(&report, TRANSFER),
        vec![10],
        "{:#?}",
        report.findings
    );
    assert_eq!(count(&report, HALFTONE), 0, "{:#?}", report.findings);
    assert_eq!(
        objects(&report, ACTIONS),
        vec![15],
        "{:#?}",
        report.findings
    );
    // б. Битый объект без ссылок на него: находка по недостижимому есть.
    let mut orphan = gs();
    orphan.extra.push(BROKEN.to_string());
    orphan
        .extra
        .push("<< /Type /ExtGState /TR /Identity >>".to_string());
    let report = orphan.report(Some(&X4));
    unchecked_walked(&report, "objects not read");
    assert_eq!(
        objects(&report, TRANSFER),
        vec![14],
        "{:#?}",
        report.findings
    );
}

#[test]
fn ceiling() {
    // 4в.
    let mut limits = Limits::default();
    limits.ceiling.items = 1;
    let report = report_bytes(gs().bytes(), Some(&X4), limits);
    unchecked_walked(&report, "over the walk cap");
}

#[test]
fn shared_indirect() {
    // 5. Общий косвенный объект у s держателей: находка одна на объект (откат 15 —
    // однократность разбора проверяет модульный тест `walk.rs`).
    let s = 3_000;
    // Косвенный `/ExtGState` 14 у s форм; в нём ExtGState с `/TR`.
    let mut forms = gs();
    let names: Vec<String> = (0..s).map(|i| format!("/F{i} {} 0 R", 15 + i)).collect();
    swap(
        &mut forms.page,
        "/Im0 12 0 R",
        &format!("/Im0 12 0 R {}", names.join(" ")),
    );
    forms.extra.push("null".to_string());
    forms
        .extra
        .push("<< /G0 << /TR /Identity >> >>".to_string());
    forms.extra.extend((0..s).map(|_| {
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /ExtGState 14 0 R >>",
            "",
        )
    }));
    let report = forms.report(Some(&X4));
    assert_eq!(
        objects(&report, TRANSFER),
        vec![14],
        "{:#?}",
        report.findings
    );
    // `/BM` 13 у s ExtGState: находка на каждом ExtGState.
    let mut blend = gs();
    let names: Vec<String> = (0..s)
        .map(|i| format!("/G{} {} 0 R", i + 1, 14 + i))
        .collect();
    swap(
        &mut blend.page,
        "/G0 10 0 R",
        &format!("/G0 10 0 R {}", names.join(" ")),
    );
    blend.extra.push("/Foo".to_string());
    blend
        .extra
        .extend((0..s).map(|_| "<< /BM 13 0 R >>".to_string()));
    let report = blend.report(Some(&X4));
    assert_eq!(count(&report, BLEND), s, "{:#?}", report.unchecked);
    // Компонент 13 у s полутонов типа 5 под разными красками: находка одна.
    let mut tones = gs();
    let names: Vec<String> = (0..s)
        .map(|i| format!("/G{} {} 0 R", i + 1, 14 + i))
        .collect();
    swap(
        &mut tones.page,
        "/G0 10 0 R",
        &format!("/G0 10 0 R {}", names.join(" ")),
    );
    tones.extra.push(format!("<< {TONE} /HalftoneName (x) >>"));
    tones.extra.extend(
        (0..s).map(|i| {
            format!("<< /HT << /HalftoneType 5 /Default << {TONE} >> /Spot{i} 13 0 R >> >>")
        }),
    );
    let report = tones.report(Some(&X4));
    assert_eq!(
        objects(&report, HALFTONE),
        vec![13],
        "{:#?}",
        report.findings
    );
}

#[test]
fn linear_time() {
    // Ревью диффа П3б, ДД1–ДД2: один объект с n элементами — полная проверка < 1 с (откаты —
    // поиск элемента `/BM` перебором, места полутона списком с `contains`). Вход — один
    // массив или словарь, чтобы линейная часть была мала; размеры — `measurements.md`.
    let (n, s) = (100_000, 20_000);
    let mut cases: Vec<(&str, Base, &str, Vec<u32>)> = Vec::new();
    // `/BM` из n допустимых имён: находок нет.
    let mut blend = gs();
    gstate(&mut blend, &format!("/BM [{}]", "/Normal ".repeat(n)));
    cases.push(("blend", blend, BLEND, vec![]));
    // Полутон типа 5 с s красками на общий компонент 13: находка одна, на 13.
    let mut tones = gs();
    let spots: Vec<String> = (0..s).map(|i| format!("/Spot{i} 13 0 R")).collect();
    gstate(&mut tones, &five("", &spots.join(" ")));
    tones.extra.push(format!("<< {TONE} /HalftoneName (x) >>"));
    cases.push(("tones", tones, HALFTONE, vec![13]));
    for (name, base, rule, expected) in cases {
        let start = std::time::Instant::now();
        let report = base.report(Some(&X4));
        let elapsed = start.elapsed();
        eprintln!("{name}: {elapsed:?}");
        assert!(elapsed.as_secs_f64() < 1.0, "{name}: {elapsed:?}");
        assert_eq!(count(&report, rule), expected.len(), "{name}");
        assert_eq!(objects(&report, rule), expected, "{name}");
    }
}

/// Изображение 12 базы [`gs`] с `/Intent /Bar`.
fn bad_intent(m: &mut Base) {
    swap(
        &mut m.extra[2],
        "/BitsPerComponent 8",
        "/BitsPerComponent 8 /Intent /Bar",
    );
}

/// Пары П3б с veraPDF `--flavour 2b` (проверка 8): ExtGState 10 — `gs` в `/Contents` базы
/// [`gs`], изображение 12 — `Do`.
const VERA_CASES: [VeraCase; 10] = [
    VeraCase {
        name: "tr",
        rule: TRANSFER,
        tests: &[("6.2.5", "1")],
        mutate: |m| gstate(m, "/TR /Identity"),
    },
    VeraCase {
        name: "tr2",
        rule: TRANSFER,
        tests: &[("6.2.5", "2")],
        mutate: |m| gstate(m, "/TR2 /Identity"),
    },
    VeraCase {
        name: "htp",
        rule: TRANSFER,
        tests: &[("6.2.5", "3")],
        mutate: |m| gstate(m, "/HTP [0 0]"),
    },
    VeraCase {
        name: "halftone_type",
        rule: HALFTONE,
        tests: &[("6.2.5", "4")],
        mutate: |m| gstate(m, "/HT << /HalftoneType 6 >>"),
    },
    VeraCase {
        name: "halftone_name",
        rule: HALFTONE,
        tests: &[("6.2.5", "5")],
        mutate: |m| gstate(m, &format!("/HT << {TONE} /HalftoneName (x) >>")),
    },
    VeraCase {
        name: "tf_top",
        rule: HALFTONE,
        tests: &[("6.2.5", "6")],
        mutate: |m| gstate(m, &format!("/HT << {TONE}{TF} >>")),
    },
    VeraCase {
        name: "tf_cyan",
        rule: HALFTONE,
        tests: &[("6.2.5", "6")],
        mutate: |m| gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>"))),
    },
    VeraCase {
        name: "bm",
        rule: BLEND,
        tests: &[("6.2.10", "1")],
        mutate: |m| gstate(m, "/BM /Foo"),
    },
    VeraCase {
        name: "ri",
        rule: INTENT,
        tests: &[("6.2.6", "1")],
        mutate: |m| gstate(m, "/RI /Foo"),
    },
    VeraCase {
        name: "image_intent",
        rule: INTENT,
        tests: &[("6.2.6", "1")],
        mutate: bad_intent,
    },
];

/// Проверка 8, Принцип (д): синтетика П3б. Вторая база — `/TransferFunction` у `/Default`
/// при `/Spot1` (разрешён, с. 476); у `/Spot1` ключ есть: без него 6.2.5-6 veraPDF падает
/// (раздел 8 `requirements.md`, «у прочей краски ключ обязателен»). Мутация — ключ ещё у
/// `/Cyan`.
#[test]
fn verapdf_agrees_on_p3b_pairs() {
    verapdf_agrees("p3b", &gs(), &VERA_CASES);
    let mut spot = gs();
    gstate(&mut spot, &five(TF, &format!("/Spot1 << {TONE}{TF} >>")));
    verapdf_agrees(
        "p3b-default",
        &spot,
        &[VeraCase {
            name: "tf_cyan_spot",
            rule: HALFTONE,
            tests: &[("6.2.5", "6")],
            mutate: |m| {
                swap(
                    &mut m.extra[0],
                    "/Spot1 <<",
                    &format!("/Cyan << {TONE}{TF} >> /Spot1 <<"),
                )
            },
        }],
    );
}
