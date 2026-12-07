//! Хук байткода (бриф S1-18, Р4): пошаговое исполнение даёт те же байты, что
//! `TT_RunIns` целиком; опкоды и прогоны считаются за вызов и за библиотеку;
//! бюджет опкодов на вызов и на библиотеку — `Limit`.

use super::golden::{Case, cases, fonts, run_facade};
use super::{TT_FLAGS, liberation};
use crate::{ErrorKind, Face, Library, Limits, LoadFlags};

/// Пошаговый хук и `TT_RunIns` целиком дают одинаковый выход на всех
/// TrueType-случаях A4 с хинтингом.
#[test]
fn stepping_equals_whole_runs() {
    let fonts = fonts();
    let cases: Vec<Case> = cases(&fonts)
        .into_iter()
        .filter(|c| fonts[c.font].truetype && !c.flags.contains(LoadFlags::NO_HINTING))
        .collect();
    assert!(cases.len() > 100);
    let stepping = Library::new(&Limits::default()).unwrap();
    let whole = Library::with_stepping(&Limits::default(), false).unwrap();
    for case in &cases {
        let font = &fonts[case.font];
        let a = run_facade(&stepping, font, case);
        let b = run_facade(&whole, font, case);
        assert!(a == b, "{}: пошаговый хук ≠ TT_RunIns целиком", case.name);
    }
    let s = stepping.spent();
    let w = whole.spent();
    assert_eq!(s.runs, w.runs, "прогоны");
    assert!(
        s.opcodes > 0 && w.opcodes == 0,
        "опкоды считает только пошаговый хук"
    );
}

/// Счёт за вызов и за библиотеку: `fpgm` и `prep` при первой загрузке,
/// программа глифа — на каждой.
#[test]
fn opcodes_and_runs_are_counted() {
    let lib = Library::new(&Limits::default()).unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    let gid = face.char_index(u32::from('a')).unwrap();
    face.load(gid, TT_FLAGS).unwrap();
    let first = lib.spent();
    assert!(first.call_runs >= 2, "fpgm/prep и глиф: {first:?}");
    assert!(first.call_opcodes > 0);
    face.load(gid, TT_FLAGS).unwrap();
    let second = lib.spent();
    assert!(
        second.call_runs >= 1 && second.call_runs < first.call_runs,
        "{second:?}"
    );
    assert_eq!(second.opcodes, first.opcodes + second.call_opcodes);
    assert_eq!(second.runs, first.runs + second.call_runs);
    face.load(gid, TT_FLAGS | LoadFlags::NO_HINTING).unwrap();
    assert_eq!(lib.spent().call_runs, 0, "без хинтинга байткод не идёт");
}

/// Бюджет опкодов на вызов и на библиотеку — `Limit`, что бы ни вернула
/// FreeType.
#[test]
fn opcode_budgets() {
    let lib = Library::new(&Limits {
        call_opcodes: 100,
        ..Limits::default()
    })
    .unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    let gid = face.char_index(u32::from('a')).unwrap();
    let err = face.load(gid, TT_FLAGS).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert_eq!(lib.spent().call_opcodes, 100);

    let lib = Library::new(&Limits::default()).unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    face.load(gid, TT_FLAGS).unwrap();
    let total = lib.spent().opcodes;
    let lib = Library::new(&Limits {
        opcodes: total + 10,
        ..Limits::default()
    })
    .unwrap();
    let mut face = Face::new(&lib, liberation("LiberationSans-Regular")).unwrap();
    face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
    face.load(gid, TT_FLAGS).unwrap();
    let err = face.load(gid, TT_FLAGS).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert_eq!(lib.spent().opcodes, total + 10);
}
