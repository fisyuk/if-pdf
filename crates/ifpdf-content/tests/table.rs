//! A2/A3 по таблицам К1, Е1, О1, П1 замеров S1-12 и таблице «S1-22 ресурсы»: у каждой
//! строки — краски по замеру gs, сброс, класс и предупреждения с потоком и местом, у
//! строк S1-22 — разделы сводки gs со `stream inherited a resource`. Первый тест
//! сверяет интерпретатор со строкой таблицы; второй — со свежим запуском `gs tiffsep`
//! (только macOS, пропуск при `PDFE_GSREF_SKIP=1`).
mod common;

use common::Sections;
use common::cases::{self, Case, Class};
use common::*;
use ifpdf_content::{Interpreter, Options, Outcome};
use ifpdf_model::ObjId;

/// Ожидание W/E строки Гп: `stream inherited a resource` только в warnings.
const W: Sections = Sections {
    warnings: true,
    errors: false,
};

/// Первая позиция `needle` в `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len())
        .position(|window| window == needle)
}

/// Объекты процедур Type 3 по порядку исполнения: поток первого оператора после
/// входа в глиф.
fn glyph_procs(sink: &Recorder) -> Vec<u32> {
    let mut out = Vec::new();
    let mut waiting = false;
    for event in &sink.events {
        match event {
            Event::Enter("glyph") => waiting = true,
            Event::Operator { span, .. } if waiting => {
                out.push(span.from.stream.id().num);
                waiting = false;
            }
            _ => {}
        }
    }
    out
}

/// Ширины и обе цепочки (бриф S1-18, Р7): ширины видимых глифов — как в строке; позиции
/// известны в обеих цепочках или ни в одной; сдвиг начала gs (24.8) между соседними
/// глифами равен точному с точностью до усечения по слагаемым и округления (3/256).
fn chains(case: &Case, sink: &Recorder) -> Vec<String> {
    let mut problems = Vec::new();
    if let Some(expected) = &case.widths {
        let got: Vec<Option<f64>> = sink.glyphs.iter().map(|glyph| glyph.1).collect();
        if &got != expected {
            problems.push(format!("ширины {got:?}, ждали {expected:?}"));
        }
        for glyph in &sink.glyphs {
            if glyph.2.is_some() != glyph.3.is_some() {
                problems.push(format!("цепочки расходятся в известности: {glyph:?}"));
            }
        }
        for pair in sink.glyphs.windows(2) {
            let (Some(a), Some(b), Some(ga), Some(gb)) =
                (pair[0].2, pair[1].2, pair[0].3, pair[1].3)
            else {
                continue;
            };
            for axis in 0..2 {
                let exact = b[4 + axis] - a[4 + axis];
                let gs = (gb.origin[axis] - ga.origin[axis]) as f64 / 256.0;
                if (exact - gs).abs() > 3.0 / 256.0 {
                    problems.push(format!("сдвиг по оси {axis}: точный {exact}, gs {gs}"));
                }
            }
        }
    }
    if let Some(expected) = &case.procs {
        let got = glyph_procs(sink);
        if &got != expected {
            problems.push(format!("процедуры Type 3 {got:?}, ждали {expected:?}"));
        }
    }
    problems
}

/// `run` и `inks` первой страницы и приёмник прогона; `gs_rule` — форма без своих
/// `/Resources` по правилу gs (посадка Ц6 S1-50).
fn both_with_sink(case: &Case, gs_rule: bool) -> (Outcome, Outcome, Recorder) {
    let doc = open(&case.bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Recorder::default();
    let run = interpreter
        .run(&page, &mut sink)
        .unwrap_or_else(|error| panic!("{}: прогон: {error:?}", case.name));
    assert_eq!(sink.depth, 0, "{}: каждый enter закрыт leave", case.name);
    let inks = interpreter
        .inks(&page)
        .unwrap_or_else(|error| panic!("{}: inks: {error:?}", case.name));
    (run, inks, sink)
}

/// Отклонения строки от таблицы; пустой список — строка сходится.
fn check(case: &Case, run: &Outcome, inks: &Outcome) -> Vec<String> {
    let mut problems = Vec::new();
    let got: Vec<&[u8]> = run.inks.spots.iter().map(|name| name.as_bytes()).collect();
    // Строка «по стандарту» — свои краски, иначе — замер gs (бриф S1-21, ответ
    // координатора на остановку части 1).
    let (want, of) = match (case.class, &case.own_spots) {
        (Class::Std, Some(own)) => {
            if *own == case.spots {
                problems.push(String::from(
                    "по стандарту, а свои краски равны замеру gs: строка устарела",
                ));
            }
            (own, "по стандарту")
        }
        (Class::Std, None) => {
            problems.push(String::from("класс Std без own_spots"));
            (&case.spots, "по замеру")
        }
        _ => (&case.spots, "по замеру"),
    };
    if got != *want {
        problems.push(format!(
            "краски {:?}, {of} {:?}",
            got.iter()
                .map(|n| String::from_utf8_lossy(n))
                .collect::<Vec<_>>(),
            want.iter()
                .map(|n| String::from_utf8_lossy(n))
                .collect::<Vec<_>>()
        ));
    }
    if run.inks.dropped.is_empty() == case.drop {
        problems.push(format!(
            "сброс {:?}, по замеру {}",
            run.inks.dropped, case.drop
        ));
    }
    if inks.inks != run.inks {
        problems.push(format!("inks {:?} ≠ run {:?}", inks.inks, run.inks));
    }
    let has = |code: &str| {
        run.warnings
            .iter()
            .chain(&run.repairs)
            .any(|warning| warning.code == code)
    };
    let accepted = has("pdf.gs_accepted");
    let ok = match case.class {
        Class::One => {
            !has("pdf.content") && !has("pdf.gs_reading") && !accepted && run.repairs.is_empty()
        }
        Class::OneNe => has("pdf.gs_reading") && run.repairs.is_empty(),
        Class::Two | Class::A => has("pdf.content") && !accepted && run.repairs.is_empty(),
        Class::G => !run.repairs.is_empty(),
        Class::P => has("pdf.gs_limit") && run.repairs.is_empty(),
        Class::Accepted => accepted && run.repairs.is_empty(),
        Class::Std => has("pdf.by_standard") && run.repairs.is_empty(),
    };
    if !ok {
        problems.push(format!(
            "класс {:?}: предупреждения {:?}, починки {:?}",
            case.class, run.warnings, run.repairs
        ));
    }
    // Гп — только поиск у вызывающих форм и страницы: у gs — только warnings (бриф S1-22).
    if case.class == Class::Accepted && case.inherited != Some(W) {
        problems.push(format!(
            "Гп с ожиданием W/E {:?}, а не только W",
            case.inherited
        ));
    }
    for note in &case.notes {
        let offset = note.needle.map(|needle| {
            let data = case
                .streams
                .iter()
                .find(|(object, _)| *object == note.object)
                .map(|(_, data)| data.as_slice())
                .unwrap_or_else(|| panic!("{}: нет потока {}", case.name, note.object));
            find(data, needle)
                .unwrap_or_else(|| panic!("{}: в потоке {} нет места", case.name, note.object))
        });
        let found = run.warnings.iter().chain(&run.repairs).any(|warning| {
            warning.code == note.code
                && warning.text.contains(note.text)
                && warning.object == Some(ObjId::new(note.object, 0))
                && (offset.is_none() || warning.offset == offset)
        });
        if !found {
            problems.push(format!(
                "нет {} «{}» в {} у {:?}: {:?} {:?}",
                note.code, note.text, note.object, offset, run.warnings, run.repairs
            ));
        }
    }
    problems
}

/// Строки с правилом gs (посадка Ц6 S1-50) — по замеру, счёт Ц6 0; по стандарту —
/// ушедшие ([`cases::FORM_RESOURCES_ROWS`]) по странице, счёт Ц6 > 0 ровно у отмеченных.
#[test]
fn rows_follow_the_tables() {
    let mut failed = Vec::new();
    let all = cases::all();
    eprintln!("rows_follow_the_tables: строк {}", all.len());
    for row in cases::FORM_RESOURCES_ROWS {
        assert!(
            all.iter().any(|case| case.name == row.0),
            "строки Ц6 {} нет в таблицах",
            row.0
        );
    }
    for (gs_rule, rows) in [(true, cases::all()), (false, cases::all_standard())] {
        for case in &rows {
            let (run, inks, sink) = both_with_sink(case, gs_rule);
            let mut problems = check(case, &run, &inks);
            problems.extend(chains(case, &sink));
            let gone = cases::FORM_RESOURCES_ROWS
                .iter()
                .any(|row| row.0 == case.name && row.4);
            let counted = run.form_resources_differs > 0;
            if counted != (gone && !gs_rule)
                || inks.form_resources_differs != run.form_resources_differs
            {
                problems.push(format!(
                    "счёт Ц6 run {} inks {}, ушедшая {gone}",
                    run.form_resources_differs, inks.form_resources_differs
                ));
            }
            if !problems.is_empty() {
                failed.push(format!(
                    "{} {} (правило gs {gs_rule}): {}",
                    case.table,
                    case.name,
                    problems.join("; ")
                ));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "строк {}, разошлись {}:\n{}",
        all.len(),
        failed.len(),
        failed.join("\n")
    );
}

/// Свежий `gs tiffsep`: краски по порядку, сброс, жалобы и код по классу.
#[test]
fn rows_match_ghostscript() {
    if !gs_ready("rows_match_ghostscript") {
        return;
    }
    let temp = Temp::new("table");
    let mut failed = Vec::new();
    let all = cases::all();
    eprintln!("rows_match_ghostscript: строк {}", all.len());
    for case in &all {
        let gs = tiffsep(&case.bytes, &temp.0, case.name);
        let mut problems = Vec::new();
        let expected: Vec<Vec<u8>> = case.spots.iter().map(|name| name.to_vec()).collect();
        if gs.spots != expected {
            problems.push(format!(
                "gs краски {:?}",
                gs.spots
                    .iter()
                    .map(|n| String::from_utf8_lossy(n).into_owned())
                    .collect::<Vec<_>>()
            ));
        }
        if gs.skipping() != case.drop {
            problems.push(format!("gs сброс {}", gs.skipping()));
        }
        let silent = !gs.complains() && !gs.skipping();
        let class_ok = match case.class {
            Class::One | Class::OneNe | Class::Two | Class::Std => silent && gs.code == 0,
            Class::A | Class::G | Class::Accepted => !silent && gs.code == 0,
            Class::P => gs.code != 0,
        };
        if !class_ok {
            problems.push(format!(
                "класс {:?}: gs код {}, жалобы {:?}",
                case.class, gs.code, gs.messages
            ));
        }
        if let Some(expected) = case.inherited
            && gs.inherited() != expected
        {
            problems.push(format!(
                "W/E: gs {:?}, по замеру {expected:?}; сводка {:?}",
                gs.inherited(),
                gs.messages
            ));
        }
        if !problems.is_empty() {
            failed.push(format!(
                "{} {}: {}",
                case.table,
                case.name,
                problems.join("; ")
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "строк {}, разошлись с gs {}:\n{}",
        all.len(),
        failed.len(),
        failed.join("\n")
    );
}
