//! Починка входа (бриф S1-61): чтение по стандарту при любом наборе (П1, шаг 2) и
//! запись входов шага 2 (шаг 6, проверка (ж)).
mod cpu_time;

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ifpdf_cos::testing::compare::roundtrip;
use ifpdf_cos::{
    Body, Bytes, Error, ErrorKind, File, Limits, ObjId, Repair, RepairKind, SaveOptions,
};

/// Классический PDF: `prefix`, `%PDF-1.7`, тела `objects` (номер, тело) по порядку,
/// таблица по подсекциям подряд идущих номеров, трейлер с `/Size size`. Смещения — от
/// `%` (`from_zero = false`, §7.5.2) или от байта 0.
fn pdf(prefix: &[u8], from_zero: bool, objects: &[(u32, &str)], size: u32) -> Vec<u8> {
    let base = if from_zero { 0 } else { prefix.len() };
    let mut out = prefix.to_vec();
    out.extend_from_slice(b"%PDF-1.7\n");
    let mut rows = vec![(0u32, None)];
    for &(number, body) in objects {
        rows.push((number, Some(out.len() - base)));
        out.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    rows.sort_unstable();
    let xref = out.len() - base;
    out.extend_from_slice(b"xref\n");
    let mut runs: Vec<Vec<(u32, Option<usize>)>> = Vec::new();
    for row in rows {
        match runs.last_mut() {
            Some(run) if run.last().is_some_and(|last| last.0 + 1 == row.0) => run.push(row),
            _ => runs.push(vec![row]),
        }
    }
    for run in runs {
        out.extend_from_slice(format!("{} {}\n", run[0].0, run.len()).as_bytes());
        for (_, offset) in run {
            let line = match offset {
                Some(offset) => format!("{offset:010} 00000 n \n"),
                None => String::from("0000000000 65535 f \n"),
            };
            out.extend_from_slice(line.as_bytes());
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

const CATALOG: &str = "<< /Type /Catalog /Pages 2 0 R >>";
const PAGES: &str = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
const PAGE: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R >>";
const CONTENT: &str = "<< /Length 10 >>\nstream\n0 0 1 1 re\nendstream";

fn four() -> Vec<(u32, &'static str)> {
    vec![(1, CATALOG), (2, PAGES), (3, PAGE), (4, CONTENT)]
}

fn open(bytes: &[u8], repair: Repair) -> Result<File, Error> {
    File::open_with(Bytes::from(bytes.to_vec()), &Limits::default(), repair)
}

fn codes(file: &File) -> BTreeSet<&'static str> {
    file.warnings().iter().map(|warning| warning.code).collect()
}

/// Значения всех живых объектов: равенство двух файлов по содержанию.
fn values(file: &File) -> Vec<(u32, String)> {
    file.index()
        .entries
        .keys()
        .filter_map(|&number| {
            let parsed = file.get(ObjId::new(number, 0)).ok()??;
            let text = match &parsed.body {
                Body::Object(object) => format!("{object:?}"),
                Body::Stream(stream) => format!("{:?} {:?}", stream.dict, &stream.data[..]),
            };
            Some((number, text))
        })
        .collect()
}

fn sets() -> [Repair; 2] {
    [Repair::off(), Repair::gs()]
}

/// Мусор перед `%PDF-`: смещения от `%` — по стандарту (Т1), от байта 0 — случай 2
/// (Т7); при любом наборе файл читается как тот же без мусора.
#[test]
fn bytes_before_header_keep_the_objects() {
    let clean = open(&pdf(b"", false, &four(), 5), Repair::off()).unwrap();
    for repair in sets() {
        for (from_zero, code) in [(false, "pdf.header"), (true, "pdf.offset_base")] {
            let bytes = pdf(b"junk junk (\n", from_zero, &four(), 5);
            let file = open(&bytes, repair).unwrap();
            assert!(
                codes(&file).contains(code),
                "{from_zero}: {:?}",
                codes(&file)
            );
            assert!(!file.repaired(), "{from_zero}");
            assert_eq!(values(&file), values(&clean), "{from_zero}");
            assert_eq!(&file.input()[..], &bytes[..], "{from_zero}");
        }
    }
}

/// Окно заголовка — `Limits::header_window` (Т4): `%` на `window − 1` читается, на
/// `window` — нет; окно шире — читается.
#[test]
fn header_window_is_the_limit() {
    let limits = Limits::default();
    let at = |offset: usize| pdf(&vec![b' '; offset], false, &four(), 5);
    let open =
        |bytes: Vec<u8>, limits: &Limits| File::open_with(Bytes::from(bytes), limits, Repair::gs());
    assert!(open(at(limits.header_window - 1), &limits).is_ok());
    let error = open(at(limits.header_window), &limits).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    let wider = Limits {
        header_window: limits.header_window + 1,
        ..limits
    };
    assert!(open(at(limits.header_window), &wider).is_ok());
}

/// Номер больше `/Size` — объекта нет (табл. 15, Т3) при любом наборе: чтение даёт
/// `None`, как у номера без записи; раскладка файла без промежутков.
#[test]
fn number_above_size_is_absent() {
    let mut objects = four();
    objects.push((6, "(beyond)"));
    for repair in sets() {
        let file = open(&pdf(b"", false, &objects, 5), repair).unwrap();
        assert!(codes(&file).contains("pdf.size"), "{:?}", codes(&file));
        assert!(!codes(&file).contains("pdf.gap"), "{:?}", codes(&file));
        assert_eq!(file.get(ObjId::new(6, 0)).unwrap(), None);
        assert_eq!(
            file.get(ObjId::new(6, 0)).unwrap(),
            file.get(ObjId::new(7, 0)).unwrap()
        );
        assert_eq!(file.index().size, 5);
    }
}

/// Номер, равный `/Size`, — вид `size` (Т3): без вида отказ, с видом — объект читается.
#[test]
fn number_equal_to_size_is_a_kind() {
    let mut objects = four();
    objects.push((5, "(equal)"));
    let bytes = pdf(b"", false, &objects, 5);
    let without = Repair::only(
        RepairKind::ALL
            .into_iter()
            .filter(|kind| *kind != RepairKind::Size),
    );
    for repair in [Repair::off(), without] {
        let error = open(&bytes, repair).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    }
    for repair in [Repair::only([RepairKind::Size]), Repair::gs()] {
        let file = open(&bytes, repair).unwrap();
        assert!(codes(&file).contains("pdf.repair_size"));
        assert!(file.repaired());
        assert!(file.get(ObjId::new(5, 0)).unwrap().is_some());
        assert_eq!(file.index().size, 6);
    }
}

/// Запись входов шага 2 (Р5, проверка (ж)): полная — с `%PDF-` в байте 0, без
/// предупреждений о заголовке. Половина о дописывании (байты входа целиком и новая
/// секция в той же базе) — тест крейта дописывания: он вне этого репозитория.
#[test]
fn writes_of_bytes_before_header() {
    for from_zero in [false, true] {
        let bytes = pdf(b"junk\n", from_zero, &four(), 5);
        let full = roundtrip(
            &bytes,
            &SaveOptions::default(),
            &BTreeSet::new(),
            |_| Ok(()),
        )
        .unwrap_or_else(|failure| panic!("{from_zero}: {failure:?}"));
        assert!(full.saved.bytes.starts_with(b"%PDF-"), "{from_zero}");
        let warnings = codes(&full.output);
        assert!(
            !warnings.contains("pdf.header") && !warnings.contains("pdf.offset_base"),
            "{from_zero}: {warnings:?}"
        );
    }
}

// --- Перестройка xref (Р3, шаг 3) ---

use ifpdf_cos::testing::broken;
use ifpdf_cos::{Object, Parsed};

fn case(name: &str) -> Vec<u8> {
    broken::rebuild_cases()
        .into_iter()
        .find(|(case, _)| *case == name)
        .map(|(_, bytes)| bytes)
        .unwrap_or_default()
}

fn parsed(file: &File, id: ObjId) -> Option<std::sync::Arc<Parsed>> {
    file.get(id).ok().flatten()
}

fn dict_ref(file: &File, id: ObjId, key: &[u8]) -> Option<Object> {
    match &parsed(file, id)?.body {
        Body::Object(Object::Dict(dict)) => dict.get(key).cloned(),
        _ => None,
    }
}

/// Краски содержимого страницы `page` (с 1) по дереву от `/Root`: «C+Y», «C», «M», «K»,
/// «пусто»; «ошибка» — чтение содержимого не удалось.
fn ink(file: &File, page: usize) -> String {
    let Some(Object::Ref(pages)) = dict_ref(file, file.root(), b"Pages") else {
        return String::from("нет /Pages");
    };
    let Some(Object::Array(kids)) = dict_ref(file, pages, b"Kids") else {
        return String::from("нет /Kids");
    };
    let Some(Object::Ref(leaf)) = kids.get(page - 1).cloned() else {
        return String::from("нет страницы");
    };
    let Some(Object::Ref(contents)) = dict_ref(file, leaf, b"Contents") else {
        return String::from("нет /Contents");
    };
    let data = match file.get(contents) {
        Err(_) => return String::from("ошибка"),
        Ok(Some(parsed)) => match &parsed.body {
            Body::Stream(stream) => stream.data.to_vec(),
            Body::Object(_) => return String::from("not a stream"),
        },
        Ok(None) => return String::from("no object"),
    };
    let has = |needle: &[u8]| data.windows(needle.len()).any(|window| window == needle);
    String::from(match (has(b"1 0 0 0 k"), has(b"0 0 1 0 k")) {
        (true, true) => "C+Y",
        (true, false) => "C",
        _ if has(b"0 1 0 0 k") => "M",
        _ if has(b"0 0 0 1 k") => "K",
        _ if data.is_empty() => "пусто",
        _ => "другое",
    })
}

/// Ожидание `Repair::gs()` (как у gs в §1 и §5): корень, коды `pdf.repair_*`, краски
/// стр. 1 и 2; `None` — отказ.
type Expected = Option<(u32, &'static [&'static str], &'static [&'static str])>;

fn rebuild_expectations() -> Vec<(&'static str, Expected)> {
    const XREF: &str = "pdf.repair_xref";
    const DUP: &str = "pdf.repair_duplicate";
    const CAT: &str = "pdf.repair_catalog";
    const CHOICE: &str = "pdf.repair_catalog_choice";
    vec![
        ("no_startxref", Some((1, &[XREF], &["C+Y", "M"]))),
        ("xref_shift_all", Some((1, &[XREF], &["C+Y", "M"]))),
        ("cut_after_objs", Some((1, &[XREF, CAT], &["C+Y", "M"]))),
        ("trailer_no_root_shift", None),
        ("root_not_catalog", Some((1, &[XREF, CAT], &["C+Y", "M"]))),
        ("root_missing_obj", None),
        ("dup_broken", Some((1, &[XREF, DUP], &["C+Y", "K"]))),
        (
            "two_trailers_shift",
            Some((7, &[XREF, "pdf.repair_trailer"], &["K"])),
        ),
        ("two_catalogs_cut", Some((7, &[XREF, CHOICE], &["K"]))),
        ("xs_cut_after_objs", None),
        ("emb_shift", Some((1, &[XREF], &["C+Y", "M"]))),
        (
            "unterm_then_dup6_shift",
            Some((1, &[XREF, CAT], &["C+Y", "M"])),
        ),
        ("lin_shift", Some((1, &[XREF], &["C+Y", "M"]))),
        ("inc_cut_size", Some((1, &[XREF, DUP], &["C+Y", "K"]))),
        (
            "Th_cat8_first_in_file_cut",
            Some((8, &[XREF, CHOICE], &["K"])),
        ),
        ("three_catalogs_cut", Some((12, &[XREF, CHOICE], &["C"]))),
    ]
}

fn repair_codes(file: &File) -> BTreeSet<&'static str> {
    codes(file)
        .into_iter()
        .filter(|code| code.starts_with("pdf.repair_"))
        .collect()
}

#[test]
fn rebuild_reads_like_gs() {
    let cases = broken::rebuild_cases();
    assert_eq!(cases.len(), rebuild_expectations().len());
    for (name, expected) in rebuild_expectations() {
        let bytes = case(name);
        assert!(!bytes.is_empty(), "{name}: нет построителя");
        // Р3: в `off()` перестройки нет — цепочка не читается. `root_not_catalog` в `off()`
        // открывается на уровне файла, как сейчас (каталог проверяет модель).
        let off = open(&bytes, Repair::off());
        if name == "root_not_catalog" {
            assert_eq!(
                off.map(|file| file.root().num).ok(),
                Some(3),
                "{name}: off()"
            );
        } else {
            assert!(off.is_err(), "{name}: off() открылся");
        }
        let opened = open(&bytes, Repair::gs());
        let Some((root, want, pages)) = expected else {
            assert!(opened.is_err(), "{name}: ждали отказ");
            continue;
        };
        let file = opened.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(file.root().num, root, "{name}: /Root");
        let want = want.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(repair_codes(&file), want, "{name}: коды");
        assert!(file.repaired(), "{name}: repaired()");
        let inks = (1..=pages.len())
            .map(|page| ink(&file, page))
            .collect::<Vec<_>>();
        assert_eq!(inks, pages, "{name}: краски");
        let revision = &file.index().revisions;
        assert_eq!(revision.len(), 1, "{name}: одна ревизия");
        assert_eq!(revision[0].kind, ifpdf_cos::SectionKind::Rebuilt);
        assert_eq!(revision[0].offset, 0);
    }
}

/// Р2: набор CLI по умолчанию — `gs()` без видов «Выбор»; нужен вид выбора — отказ с
/// именем вида (Р1).
#[test]
fn rebuild_without_choice_kinds() {
    let no_choice = Repair::only(Repair::gs().kinds().filter(|kind| !kind.choice()));
    for (name, expected) in rebuild_expectations() {
        let bytes = case(name);
        let needs_choice = expected.is_some_and(|(_, codes, _)| {
            codes.iter().any(|code| {
                Repair::gs()
                    .kinds()
                    .any(|kind| kind.choice() && kind.code() == *code)
            })
        });
        let opened = open(&bytes, no_choice);
        assert_eq!(
            opened.is_ok(),
            expected.is_some() && !needs_choice,
            "{name}: набор без видов выбора"
        );
        if needs_choice {
            let error = opened.err().map(|error| error.message).unwrap_or_default();
            assert!(error.contains("needs kind"), "{name}: {error}");
        }
    }
    // Откат 22: `Repair::only` без `duplicate` не читает `dup_broken`.
    let error = open(&case("dup_broken"), Repair::only([RepairKind::Xref]))
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(error.contains("duplicate"), "{error}");
}

/// Нечитаемое тело перестройки (Р3, «Индекс», п. 2): номер в индексе, чтение — ошибка,
/// открытие не отказывает.
#[test]
fn rebuild_keeps_unreadable_bodies() {
    let file =
        open(&case("unterm_then_dup6_shift"), Repair::gs()).unwrap_or_else(|e| panic!("{e}"));
    let seven = ObjId::new(7, 0);
    assert!(file.index().entries.contains_key(&7));
    assert!(matches!(file.get(seven), Err(error) if error.kind == ErrorKind::Malformed));
    assert!(file.raw(seven).is_err());
    assert_eq!(file.unreadable().collect::<Vec<_>>(), vec![seven]);
}

/// Р3а: смещение 0 — при открытии как в `off()`, чтение номера с видом `xref_zero` — тело
/// по скану, предупреждение в `Parsed::warnings`; без вида — `Malformed`.
#[test]
fn zero_offset_is_read_by_scan() {
    let mut fixed = broken::classic(&broken::base(), 0, None, true);
    // `xref_zero_off`: запись 6 — `n` со смещением 0.
    let (_, offsets) = broken::body(&broken::base());
    let row = format!("{:010} 00000 n \n", offsets.get(&6).map_or(0, |o| o.0));
    let at = fixed
        .windows(row.len())
        .position(|window| window == row.as_bytes())
        .unwrap_or_default();
    fixed.splice(at..at + row.len(), b"0000000000 00000 n \n".iter().copied());
    for (name, bytes, page2) in [
        ("xref_zero_off", fixed, "M"),
        ("dupok_zero5", broken::dup_with_zero(5), "M"),
    ] {
        let off = open(&bytes, Repair::off()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(off.index(), gs.index(), "{name}: индекс");
        assert_eq!(codes(&off), codes(&gs), "{name}: предупреждения открытия");
        assert!(
            codes(&gs).contains("pdf.xref_zero") && !gs.repaired(),
            "{name}"
        );
        assert_eq!(ink(&gs, 2), page2, "{name}: стр. 2");
        assert_eq!(ink(&gs, 1), "C+Y", "{name}: стр. 1");
        let zero = if name == "dupok_zero5" { 5 } else { 6 };
        let id = ObjId::new(zero, 0);
        assert!(
            off.get(id).is_err() && off.raw(id).is_err(),
            "{name}: off()"
        );
        let parsed = gs
            .get(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| panic!("{name}"));
        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w.code == "pdf.repair_xref_zero")
        );
        assert!(
            gs.raw(id)
                .ok()
                .flatten()
                .is_some_and(|raw| raw.starts_with(format!("{zero} 0 obj").as_bytes()))
        );
    }
}

/// Бомба перестройки: один поток `/XRef` со словарём из `n` пар и `n` строк `startxref` на
/// него. Словарь разбирается один раз в общем бюджете открытия, время линейно: размер ×4 —
/// время не больше ×6 (минимум из 3 прогонов; М7). Итог тот же — корень 1.
#[test]
fn startxref_bomb_is_linear() {
    let bomb = |n: usize| -> Vec<u8> {
        let (mut data, _) = broken::body(&broken::base());
        let at = data.len();
        let keys = (0..n).map(|i| format!("/K{i} {i} ")).collect::<String>();
        data.extend_from_slice(
            format!(
                "7 0 obj\n<< /Type /XRef /Root 1 0 R {keys}/Length 0 >>\nstream\n\nendstream\nendobj\n"
            )
            .as_bytes(),
        );
        for _ in 0..n {
            data.extend_from_slice(format!("startxref\n{at}\n").as_bytes());
        }
        data.extend_from_slice(b"%%EOF\n");
        data
    };
    let _timing = timing();
    let time = |n: usize, bytes: &[u8]| {
        let start = Instant::now();
        let root = open(bytes, Repair::gs()).map(|file| file.root().num);
        let spent = start.elapsed();
        assert_eq!(root.ok(), Some(1), "{n}: итог");
        spent
    };
    let (small, large) = (bomb(2_500), bomb(10_000));
    let (small, large) = alternate(|| time(2_500, &small), || time(10_000, &large));
    assert!(
        large <= small * 6,
        "startxref ×4 и словарь ×4: {small:?} → {large:?}"
    );
}

/// Тела 1–4 опорного файла и `streams`; записи номеров `zero` — `n` со смещением 0.
fn zero_file(streams: &[(u32, String)], zero: &[u32]) -> Vec<u8> {
    let mut objs = broken::base();
    objs.truncate(4);
    objs.extend(
        streams
            .iter()
            .map(|(num, value)| (*num, 0u16, value.clone().into_bytes())),
    );
    let (mut data, mut offsets) = broken::body(&objs);
    for num in zero {
        offsets.insert(*num, (0, 0));
    }
    let rows = objs.iter().map(|obj| obj.0 + 1).max().unwrap_or(1);
    let xref = data.len();
    data.extend_from_slice(&broken::table(&offsets, rows));
    data.extend_from_slice(
        format!("trailer\n<< /Size {rows} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    data
}

/// Р3а, принцип 7: косвенный `/Length` тела со смещением 0 на такое же тело не уходит в
/// рекурсию — самоссылка, цикл из двух потоков, цепочка из 10 000 потоков дают
/// `Malformed` с местом, а не переполнение стека.
#[test]
fn zero_offset_length_does_not_recurse() {
    let stream = |length: String| format!("<< /Length {length} >>\nstream\nX\nendstream");
    let chain_len = 10_000u32;
    let mut chain = (5..5 + chain_len)
        .map(|k| (k, stream(format!("{} 0 R", k + 1))))
        .collect::<Vec<_>>();
    chain.push((5 + chain_len, String::from("1")));
    let cases = [
        (
            "self",
            zero_file(
                &[(5, stream("5 0 R".into())), (6, stream("1".into()))],
                &[5],
            ),
        ),
        (
            "cycle",
            zero_file(
                &[(5, stream("6 0 R".into())), (6, stream("5 0 R".into()))],
                &[5, 6],
            ),
        ),
        (
            "chain",
            zero_file(&chain, &(5..=5 + chain_len).collect::<Vec<_>>()),
        ),
    ];
    for (name, bytes) in cases {
        // С видом `length` неразрешённый `/Length` — граница по `endstream` (Р4).
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            gs.get(ObjId::new(5, 0))
                .is_ok_and(|parsed| parsed.is_some()),
            "{name}"
        );
        let file = open(&bytes, Repair::only([RepairKind::XrefZero]))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let id = ObjId::new(5, 0);
        for result in [file.get(id).map(|_| ()), file.raw(id).map(|_| ())] {
            let error = result
                .err()
                .unwrap_or_else(|| panic!("{name}: ждали ошибку"));
            assert_eq!(error.kind, ErrorKind::Malformed, "{name}: {error}");
            assert!(
                error.object.is_some() && error.offset.is_some(),
                "{name}: место"
            );
        }
    }
}

/// Принцип 7: цель косвенного `/Length` у многих тел со смещением 0 разбирается один раз,
/// а цель не целое отвергается по первой лексеме, без разбора контейнера. 10 000 потоков:
/// половина — `/Length` на массив из 100 000 элементов, половина — на целое.
#[test]
fn zero_offset_length_target_is_parsed_once() {
    let streams = 10_000u32;
    let (array, integer) = (5, 6);
    let mut objs = vec![
        (array, format!("[{}]", "0 ".repeat(100_000))),
        (integer, String::from("1")),
    ];
    objs.extend((0..streams).map(|k| {
        let target = if k % 2 == 0 { array } else { integer };
        (
            7 + k,
            format!("<< /Length {target} 0 R >>\nstream\nX\nendstream"),
        )
    }));
    let zero = (7..7 + streams).collect::<Vec<_>>();
    let bytes = zero_file(&objs, &zero);
    // С видом `length` цель не целое — граница по `endstream` (Р4): чтения удачны, а
    // разрешений — так же одно на цель.
    let gs = open(&bytes, Repair::gs()).expect("открытие");
    for k in 0..streams {
        let id = ObjId::new(7 + k, 0);
        assert!(gs.get(id).is_ok_and(|parsed| parsed.is_some()), "{k}");
    }
    assert_eq!(
        gs.length_resolutions().0,
        2,
        "gs(): одно разрешение на цель"
    );
    let file = open(&bytes, Repair::only([RepairKind::XrefZero])).expect("открытие");
    for k in 0..streams {
        let id = ObjId::new(7 + k, 0);
        let (got, raw) = (file.get(id), file.raw(id));
        if k % 2 == 0 {
            let error = got.expect_err("цель — массив");
            assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
            assert_eq!(error.object, Some(id), "место — владелец");
            assert!(raw.is_err());
        } else {
            assert!(got.is_ok_and(|parsed| parsed.is_some()), "{k}");
            assert!(raw.is_ok_and(|raw| raw.is_some()), "{k}");
        }
    }
    let (resolutions, tokens) = file.length_resolutions();
    assert_eq!(resolutions, 2, "одно разрешение на цель");
    assert!(tokens <= 4, "лексем {tokens}: цель-массив разобрана");
}

/// Принцип 7: чтение `n` тел со смещением 0 линейно — тело номера ищется в индексе скана,
/// а не перебором всех заголовков: тел ×4 — время не больше ×6 (минимум из 3 прогонов).
/// The time is the CPU time of the test thread (`cpu_time`, brief S1-81-P3), one run on a
/// freshly opened file, repeated up to `cpu_time::FLOOR`.
#[test]
fn zero_offset_reads_are_linear() {
    let _timing = timing();
    let build = |n: u32| {
        let objs = (0..n)
            .map(|k| (5 + k, String::from("<< /Length 1 >>\nstream\nX\nendstream")))
            .collect::<Vec<_>>();
        zero_file(&objs, &(5..5 + n).collect::<Vec<_>>())
    };
    let time = |n: u32, bytes: &[u8]| {
        let (spent, _file) = cpu_time::per_run(
            || open(bytes, Repair::gs()).expect("открытие"),
            // The file is returned: it is dropped outside the measurement.
            |file| {
                for k in 0..n {
                    let id = ObjId::new(5 + k, 0);
                    assert!(file.get(id).is_ok_and(|parsed| parsed.is_some()), "{k}");
                }
                file
            },
        );
        spent
    };
    let (small, large) = (build(2_500), build(10_000));
    let (small, large) = alternate(|| time(2_500, &small), || time(10_000, &large));
    eprintln!("zero offset reads, bodies ×4: {small:?} → {large:?}");
    assert!(large <= small * 6, "тел ×4: {small:?} → {large:?}");
}

/// Данные потока 4 или вид ошибки чтения.
fn data4(file: &File, id: ObjId) -> Result<Option<Vec<u8>>, ErrorKind> {
    match file.get(id) {
        Err(error) => Err(error.kind),
        Ok(None) => Ok(None),
        Ok(Some(parsed)) => match &parsed.body {
            Body::Stream(stream) => Ok(Some(stream.data.to_vec())),
            Body::Object(_) => Ok(Some(b"<object>".to_vec())),
        },
    }
}

/// Заменить первое вхождение `from` на `to` той же длины: смещения не меняются.
fn patch(bytes: &mut [u8], from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    let at = bytes
        .windows(from.len())
        .position(|window| window == from)
        .unwrap_or_else(|| panic!("нет {}", String::from_utf8_lossy(from)));
    bytes[at..at + to.len()].copy_from_slice(to);
}

/// П1, шаг 5 (Р4, Т2, Г6, Г7): виды уровня тела и записи. `off()` — отказ, `gs()` — данные
/// потока 4 и код вида; верный `/Length` берётся при любом наборе.
#[test]
fn body_kinds_read_like_gs() {
    const DATA: &[u8] = b"0 0 1 1 re";
    let with4 = |content: &str| {
        let mut objects = four();
        objects[3] = (4, Box::leak(content.to_owned().into_boxed_str()));
        pdf(b"", false, &objects, 5)
    };
    let stream = |dict: &str, after: &str| format!("<< {dict} >>\nstream{after}");
    let mut no_endobj_stream = with4(CONTENT);
    patch(
        &mut no_endobj_stream,
        b"endstream\nendobj",
        b"endstream\n      ",
    );
    let mut no_endobj_dict = pdf(b"", false, &four(), 5);
    patch(
        &mut no_endobj_dict,
        b"/Contents 4 0 R >>\nendobj",
        b"/Contents 4 0 R >>\n      ",
    );
    let mut stream_cr = with4(CONTENT);
    patch(&mut stream_cr, b"stream\n0 0", b"stream\r0 0");
    let mut entry19 = pdf(b"", false, &four(), 5);
    let table = entry19
        .windows(4)
        .position(|w| w == b"xref")
        .unwrap_or_default();
    let tail = entry19.split_off(table);
    entry19.extend(
        String::from_utf8_lossy(&tail)
            .replace(" n \n", " n\n")
            .bytes(),
    );
    let mut obj0_n = pdf(b"", false, &four(), 5);
    patch(&mut obj0_n, b"65535 f \n", b"65535 n \n");
    let in_data = format!("endstream {} xx", String::from_utf8_lossy(DATA));
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "len_short",
            with4(&stream("/Length 5", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_long",
            with4(&stream("/Length 30", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_short_crlf",
            with4(&stream("/Length 5", "\r\n0 0 1 1 re\r\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_missing",
            with4(&stream("", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "len_ref_missing",
            with4(&stream("/Length 9 0 R", "\n0 0 1 1 re\nendstream")),
            "pdf.repair_length",
        ),
        (
            "no_endstream",
            with4(&stream("/Length 10", "\n0 0 1 1 re")),
            "pdf.repair_length",
        ),
        ("stream_cr", stream_cr, "pdf.repair_stream_keyword"),
        ("no_endobj_stream", no_endobj_stream, "pdf.repair_endobj"),
        ("no_endobj_dict", no_endobj_dict, "pdf.repair_endobj"),
        ("xref_entry19", entry19, "pdf.repair_xref_entry"),
        ("xref_obj0_n", obj0_n, "pdf.repair_xref_entry"),
    ];
    for (name, bytes, code) in cases {
        let id = ObjId::new(4, 0);
        assert!(open(&bytes, Repair::off()).is_err(), "{name}: off()");
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(codes(&gs).contains(code), "{name}: {:?}", codes(&gs));
        assert!(
            !codes(&gs).contains("pdf.repair_xref"),
            "{name}: перестройка"
        );
        assert_eq!(data4(&gs, id), Ok(Some(DATA.to_vec())), "{name}");
        // Вид вне набора — отказ, как в `off()`.
        let kind = RepairKind::ALL
            .into_iter()
            .find(|kind| kind.code() == code)
            .unwrap_or(RepairKind::Xref);
        let without = Repair::only(
            RepairKind::ALL
                .into_iter()
                .filter(|other| *other != kind && *other != RepairKind::Xref),
        );
        assert!(open(&bytes, without).is_err(), "{name}: без вида");
    }
    // Верный `/Length` берётся при любом наборе, даже если в данных есть `endstream`.
    let body = stream(
        &format!("/Length {}", in_data.len()),
        &format!("\n{in_data}\nendstream"),
    );
    for repair in [Repair::off(), Repair::gs()] {
        let file = open(&with4(&body), repair).expect("верный /Length");
        assert_eq!(
            data4(&file, ObjId::new(4, 0)),
            Ok(Some(in_data.clone().into_bytes()))
        );
    }
}

/// Т2: вид `generation` — `open` принимает расхождение, `get` различает три случая.
#[test]
fn generation_kind_three_cases() {
    let base = pdf(b"", false, &four(), 5);
    let mut mismatch = base.clone();
    patch(&mut mismatch, b"4 0 obj", b"4 1 obj");
    let row = |bytes: &[u8]| {
        let at = bytes
            .windows(7)
            .position(|w| w == b"4 0 obj")
            .unwrap_or_default();
        format!("{at:010} 00000 n \n")
    };
    let mut entry1_body0 = base.clone();
    let from = row(&base);
    patch(
        &mut entry1_body0,
        from.as_bytes(),
        from.replace("00000 n", "00001 n").as_bytes(),
    );
    let mut entry1_body1 = entry1_body0.clone();
    patch(&mut entry1_body1, b"4 0 obj", b"4 1 obj");
    let id = ObjId::new(4, 0);
    for (name, bytes, off_opens, expected) in [
        (
            "gen_mismatch",
            mismatch,
            false,
            Some(b"0 0 1 1 re".to_vec()),
        ),
        (
            "gen_entry1_body0",
            entry1_body0,
            false,
            Some(b"0 0 1 1 re".to_vec()),
        ),
        ("gen_entry1_body1", entry1_body1, true, None),
    ] {
        assert_eq!(
            open(&bytes, Repair::off()).is_ok(),
            off_opens,
            "{name}: off()"
        );
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(data4(&gs, id), Ok(expected), "{name}");
        assert_eq!(
            codes(&gs).contains("pdf.repair_generation"),
            !off_opens,
            "{name}: {:?}",
            codes(&gs)
        );
    }
}

/// Р4: граница — первый `endstream` (`endstream_in_data_badlen`); поток, оборванный концом
/// файла, — пустые данные с видом `truncated`, без него — нечитаемое тело (Р3).
#[test]
fn first_endstream_and_truncated() {
    let mut objects = four();
    objects[3] = (
        4,
        "<< /Length 3 >>\nstream\n1 0 0 0 k\nendstream 0 1 0 0 k\nendstream",
    );
    let bytes = pdf(b"", false, &objects, 5);
    let gs = open(&bytes, Repair::gs()).expect("endstream_in_data_badlen");
    assert_eq!(
        data4(&gs, ObjId::new(4, 0)),
        Ok(Some(b"1 0 0 0 k".to_vec()))
    );
    let whole = pdf(b"", false, &four(), 5);
    let cut = whole
        .windows(11)
        .position(|w| w == b"stream\n0 0 ")
        .map_or(whole.len(), |at| at + 10);
    let cut = &whole[..cut];
    let gs = open(cut, Repair::gs()).expect("cut_mid_obj4");
    let repairs = repair_codes(&gs);
    assert!(
        repairs.contains("pdf.repair_truncated") && repairs.contains("pdf.repair_xref"),
        "{repairs:?}"
    );
    assert_eq!(data4(&gs, ObjId::new(4, 0)), Ok(Some(Vec::new())));
    let without = Repair::only(
        RepairKind::ALL
            .into_iter()
            .filter(|kind| *kind != RepairKind::Truncated),
    );
    let file = open(cut, without).expect("без truncated: тело нечитаемо");
    assert!(file.get(ObjId::new(4, 0)).is_err());
    assert_eq!(file.unreadable().collect::<Vec<_>>(), [ObjId::new(4, 0)]);
}

/// Поток без `endstream` при читаемой таблице (решение координатора 2026-12-04, Т9; замер
/// gs `tt_*`): тело ограничено следующим смещением таблицы, остальное читается. Есть
/// `endobj` — данные до него; нет — до границы; целый `/Length` и ни `endstream`, ни
/// `endobj` до конца файла — данные пусты. Один EOL перед границей в данные не входит.
#[test]
fn truncated_with_table_is_bounded() {
    const NEXT: &str = "<< /Length 9 >>\nstream\n1 0 0 0 k\nendstream";
    let build = |content: &'static str, last: bool| {
        let mut objects = vec![(1, CATALOG), (2, PAGES), (4, content), (3, PAGE), (5, NEXT)];
        if last {
            objects = vec![(1, CATALOG), (2, PAGES), (3, PAGE), (4, content)];
        }
        pdf(b"", false, &objects, 6)
    };
    // Данные по байтам файла: от `stream\n` тела 4 до `to`, без одного EOL перед ним.
    let between = |bytes: &[u8], to: &[u8]| {
        let find = |needle: &[u8], from: usize| {
            bytes[from..]
                .windows(needle.len())
                .position(|window| window == needle)
                .map(|at| at + from)
                .unwrap_or_else(|| panic!("нет {}", String::from_utf8_lossy(needle)))
        };
        let start = find(b"stream\n", find(b"4 0 obj", 0)) + 7;
        bytes[start..find(to, start) - 1].to_vec()
    };
    let no_endobj = |bytes: &mut Vec<u8>| {
        let at = bytes
            .windows(13)
            .position(|window| window == b"4 0 obj\n<< /L" || window == b"4 0 obj\n<< >>")
            .expect("тело 4");
        let end = bytes[at..]
            .windows(6)
            .position(|window| window == b"endobj")
            .expect("endobj тела 4");
        bytes[at + end..at + end + 6].copy_from_slice(b"      ");
    };
    let four_id = ObjId::new(4, 0);
    // Есть `endobj`: данные до него при любом `/Length`, который не сходится с `endstream`.
    for content in [
        "<< >>\nstream\n0 0 1 1 re",
        "<< /Length 3 >>\nstream\n0 0 1 1 re",
    ] {
        let bytes = build(content, false);
        assert!(open(&bytes, Repair::off()).is_err(), "{content}: off()");
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{content}: {e}"));
        assert_eq!(
            repair_codes(&gs),
            BTreeSet::from(["pdf.repair_truncated"]),
            "{content}"
        );
        assert_eq!(data4(&gs, four_id), Ok(Some(between(&bytes, b"endobj"))));
        assert_eq!(data4(&gs, four_id), Ok(Some(b"0 0 1 1 re".to_vec())));
        // Остальное читается: и словарь, и поток за границей.
        assert!(matches!(gs.get(ObjId::new(3, 0)), Ok(Some(_))), "{content}");
        assert_eq!(
            data4(&gs, ObjId::new(5, 0)),
            Ok(Some(b"1 0 0 0 k".to_vec()))
        );
        let without = Repair::only(
            RepairKind::ALL
                .into_iter()
                .filter(|kind| *kind != RepairKind::Truncated),
        );
        assert!(open(&bytes, without).is_err(), "{content}: без truncated");
    }
    // Нет `endobj`: данные до следующего смещения таблицы, `endstream` тела 5 — чужой.
    for content in [
        "<< >>\nstream\n0 0 1 1 re",
        "<< /Length 3 >>\nstream\n0 0 1 1 re",
    ] {
        let mut bytes = build(content, false);
        no_endobj(&mut bytes);
        let gs = open(&bytes, Repair::gs()).unwrap_or_else(|e| panic!("{content}: {e}"));
        assert_eq!(repair_codes(&gs), BTreeSet::from(["pdf.repair_truncated"]));
        assert_eq!(data4(&gs, four_id), Ok(Some(between(&bytes, b"3 0 obj"))));
        assert_eq!(
            data4(&gs, ObjId::new(5, 0)),
            Ok(Some(b"1 0 0 0 k".to_vec()))
        );
    }
    // Последнее тело без `endobj`, дальше нет ни `endstream`, ни `endobj`: без `/Length` —
    // до секции xref, с целым `/Length` — пусто (gs: `tt_last_noendobj_*`).
    let mut bytes = build("<< >>\nstream\n0 0 1 1 re", true);
    no_endobj(&mut bytes);
    let gs = open(&bytes, Repair::gs()).expect("последнее тело без /Length");
    assert_eq!(data4(&gs, four_id), Ok(Some(between(&bytes, b"xref"))));
    for length in [3, 10] {
        let content: &'static str =
            Box::leak(format!("<< /Length {length} >>\nstream\n0 0 1 1 re").into_boxed_str());
        let mut bytes = build(content, true);
        no_endobj(&mut bytes);
        let gs = open(&bytes, Repair::gs()).expect("последнее тело с /Length");
        assert_eq!(repair_codes(&gs), BTreeSet::from(["pdf.repair_truncated"]));
        assert_eq!(
            data4(&gs, four_id),
            Ok(Some(Vec::new())),
            "/Length {length}"
        );
        assert!(matches!(gs.get(ObjId::new(3, 0)), Ok(Some(_))));
    }
}

/// Тесты времени идут по одному: параллельно в одном процессе они мерили бы и соседей.
/// Первая строка каждого — `let _timing = timing();`.
static TIMING: Mutex<()> = Mutex::new(());

fn timing() -> MutexGuard<'static, ()> {
    TIMING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Малый и большой прогоны по очереди, у каждого — минимум из 3 (М7): нагрузка соседних
/// процессов ложится на оба размера, а не на один.
fn alternate(
    mut small: impl FnMut() -> Duration,
    mut large: impl FnMut() -> Duration,
) -> (Duration, Duration) {
    let (mut t1, mut t2) = (Duration::MAX, Duration::MAX);
    for _ in 0..3 {
        t1 = t1.min(small());
        t2 = t2.min(large());
    }
    (t1, t2)
}

/// Время открытия и итог.
type Timed = (Duration, Result<(), ErrorKind>);

/// How long one run takes: [`wall`] or [`cpu`].
type Clock = fn(&mut dyn FnMut()) -> Duration;

/// Wall-clock time of `run`.
fn wall(run: &mut dyn FnMut()) -> Duration {
    let start = Instant::now();
    run();
    start.elapsed()
}

/// CPU time of the test thread in one `run` (`cpu_time`): other processes loading the
/// machine do not count (brief S1-81-P3); `run` repeats until the sample reaches
/// `cpu_time::FLOOR`, so a coarse clock cannot read 0.
fn cpu(run: &mut dyn FnMut()) -> Duration {
    cpu_time::per_run(|| (), |()| run()).0
}

/// Время открытия малого и большого входов (`alternate`) и итог каждого; время — по `clock`.
fn open_time(small: &[u8], large: &[u8], limits: &Limits, clock: Clock) -> (Timed, Timed) {
    let open = |bytes: &[u8], result: &mut Result<(), ErrorKind>| {
        // Every run's file is kept, so none is dropped inside the next run's measurement.
        let mut opened = Vec::new();
        let spent = clock(&mut || {
            opened.push(File::open_with(
                Bytes::from(bytes.to_vec()),
                limits,
                Repair::gs(),
            ));
        });
        let last = opened.pop().expect("opened");
        *result = last.map(|_| ()).map_err(|error| error.kind);
        spent
    };
    let (mut r1, mut r2) = (Ok(()), Ok(()));
    let (t1, t2) = alternate(|| open(small, &mut r1), || open(large, &mut r2));
    ((t1, r1), (t2, r2))
}

/// Опорные тела 1–4 без таблицы и трейлера и `n` тел, которые даёт `body(k)`.
fn noxref(n: usize, body: impl Fn(usize) -> String) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    for (num, value) in four() {
        out.extend_from_slice(format!("{num} 0 obj\n{value}\nendobj\n").as_bytes());
    }
    for k in 0..n {
        out.extend_from_slice(body(k).as_bytes());
    }
    out
}

/// Каталог 1 и поток 2, после `stream` которого — `body`.
fn after_stream(body: &[u8]) -> Vec<u8> {
    let head = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n2 0 obj\n<< >>\nstream\n";
    [&head[..], body].concat()
}

/// П1, шаг 7 (Р8, проверка (д)): размер ×4 — время не больше ×6; итог при обоих размерах
/// тот же. Бомбы — `pdf.limit` или чтение, не зависание.
/// The time is the CPU time of the test thread ([`cpu`], brief S1-81-P3).
#[test]
fn rebuild_bombs_are_linear() {
    let _timing = timing();
    let defaults = Limits::default();
    let small_chain = Limits {
        chain_entries: 100_000,
        ..Limits::default()
    };
    type Build = Box<dyn Fn(usize) -> Vec<u8>>;
    type Case<'a> = (&'a str, usize, Build, &'a Limits, Result<(), ErrorKind>);
    let cases: Vec<Case> = vec![
        (
            "big_noxref",
            12_500,
            Box::new(|n| noxref(n, |k| format!("{} 0 obj\n<< /K {k} >>\nendobj\n", k + 5))),
            &defaults,
            Ok(()),
        ),
        (
            "many_dup",
            25_000,
            Box::new(|n| noxref(n, |k| format!("5 0 obj\n<< /V {k} >>\nendobj\n"))),
            &defaults,
            Ok(()),
        ),
        (
            "obj_repeats",
            4 << 20,
            Box::new(|size| [&b"%PDF-1.7\n"[..], &b"1 0 obj\n".repeat(size / 8)].concat()),
            &small_chain,
            Err(ErrorKind::Limit),
        ),
        (
            "no_endstream",
            4 << 20,
            Box::new(|size| {
                let item = |k: usize| format!("{} 0 obj\n<< >>\nstream\nxxxx\n", k + 5);
                noxref(size / item(0).len(), item)
            }),
            &defaults,
            Ok(()),
        ),
        // За `endstream` — длинная строка или комментарий с `endobj` и `stream` внутри:
        // взгляд вперёд скана — только до первого `endobj` по байтам, иначе хвост
        // читался бы у каждого `stream` заново (ревью диффа посадки 1, п. 1).
        (
            "endstream_hex",
            16_000,
            Box::new(|n| {
                let body = b"endstream< endobj stream\n".repeat(n);
                after_stream(&[&body[..], b"endstream\n>\nendobj\n"].concat())
            }),
            &defaults,
            Ok(()),
        ),
        (
            "endstream_lit",
            16_000,
            Box::new(|n| {
                let body = b"endstream( endobj stream\n".repeat(n);
                let close = b")".repeat(n);
                after_stream(&[&body[..], b"endstream\n", &close, b"\nendobj\n"].concat())
            }),
            &defaults,
            Ok(()),
        ),
        (
            "endstream_com2",
            16_000,
            Box::new(|n| {
                let body = b"endobj stream endstream %".repeat(n);
                after_stream(&[&b"endstream %"[..], &body, b"\nX\nendobj\n"].concat())
            }),
            &defaults,
            Ok(()),
        ),
    ];
    // Таблица на `n` потоков без `/Length` и без `endstream`: граница каждого — поиск
    // `endstream` в собранных позициях, а не вперёд от `stream` (откат 14).
    let streams: Build = Box::new(|n| {
        let mut objects = four();
        objects.extend((0..n).map(|k| (5 + k as u32, "<< >>\nstream\nxxxx")));
        pdf(b"", false, &objects, 5 + n as u32)
    });
    let mut cases = cases;
    // При читаемой таблице тело потока без `endstream` ограничено следующим смещением
    // таблицы (Т9): файл открывается; важно, что итог тот же и не дольше ×6.
    cases.push(("streams_no_endstream", 2_500, streams, &defaults, Ok(())));
    for (name, small, build, limits, expected) in cases {
        let ((t1, r1), (t4, r4)) = open_time(&build(small), &build(small * 4), limits, cpu);
        assert_eq!((r1, r4), (expected, expected), "{name}: итог");
        eprintln!("{name}: ×4 — {t1:?} → {t4:?}");
        assert!(t4 <= t1 * 6, "{name}: ×4 — {t1:?} → {t4:?}");
    }
    // `pdf.limit` по `entries`: 2 000 тел при пределе 1 000.
    let limits = Limits {
        entries: 1_000,
        ..Limits::default()
    };
    let bytes = noxref(2_000, |k| format!("{} 0 obj\n<< >>\nendobj\n", k + 5));
    let error = File::open_with(Bytes::from(bytes), &limits, Repair::gs()).map(|_| ());
    assert_eq!(error.map_err(|e| e.kind), Err(ErrorKind::Limit));
}

/// Опорные тела 1–4, участок из `m` байтов `filler` и перевода строки, тело 5 и `n`
/// секций xref по `/Prev`: в каждой — запись номера 5 на своё место участка, от которого
/// до заголовка `5 0 obj` только пробельные или комментарий. С `endobj_entry` запись 6
/// первой секции указывает на `endobj` тела 5 — не на заголовок (причина 4 Р3 у последней
/// по смещению записи); без неё причина 4 — только у записей, которым заголовок закрывает
/// следующая граница участка.
fn entries_in_trivia(n: usize, m: usize, filler: u8, endobj_entry: bool) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut rows = vec![String::from("0000000000 65535 f \n")];
    for (num, value) in four() {
        rows.push(format!("{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{num} 0 obj\n{value}\nendobj\n").as_bytes());
    }
    let start = out.len();
    out.extend_from_slice(&vec![filler; m]);
    out.push(b'\n');
    let places = (0..n).map(|k| start + k * (m / n)).collect::<Vec<_>>();
    out.extend_from_slice(b"5 0 obj\n<< >>\n");
    rows.push(format!("{:010} 00000 n \n", places[0]));
    if endobj_entry {
        rows.push(format!("{:010} 00000 n \n", out.len()));
    }
    out.extend_from_slice(b"endobj\n");
    let size = rows.len();
    let mut prev = out.len();
    out.extend_from_slice(
        format!(
            "xref\n0 {size}\n{}trailer\n<< /Size {size} /Root 1 0 R >>\n",
            rows.concat()
        )
        .as_bytes(),
    );
    for place in &places[1..] {
        let at = out.len();
        out.extend_from_slice(
            format!(
                "xref\n5 1\n{place:010} 00000 n \ntrailer\n<< /Size {size} /Root 1 0 R /Prev {prev} >>\n"
            )
            .as_bytes(),
        );
        prev = at;
    }
    out.extend_from_slice(format!("startxref\n{prev}\n%%EOF\n").as_bytes());
    out
}

/// Р8, до посадки 1 (находка проверки безопасности коммитов): проверка причины 4 Р3
/// перед разбором тел ведёт лексер от каждой записи только до следующей границы, как
/// разбор тела. Иначе `n` записей внутри одного участка пробельных или комментария длиной
/// `m` дают n·m; в одной секции такие записи — один номер, `n` — до `Limits::sections`.
/// Вход ×2 — время меньше ×3; итог при обоих размерах — перестройка.
#[test]
fn entry_checks_are_linear() {
    let _timing = timing();
    let limits = Limits::default();
    for (name, filler) in [("пробельные", b' '), ("комментарий", b'%')] {
        let small = entries_in_trivia(120, 1_000_000, filler, true);
        let large = entries_in_trivia(240, 2_000_000, filler, true);
        let ((t1, r1), (t2, r2)) = open_time(&small, &large, &limits, wall);
        assert!(t2 < t1 * 3, "{name}: ×2 — {t1:?} → {t2:?}");
        assert_eq!((r1, r2), (Ok(()), Ok(())), "{name}: итог");
        let file = open(&small, Repair::gs()).expect("перестройка");
        assert!(codes(&file).contains("pdf.repair_xref"), "{name}: вид");
    }
}

/// Отклонение 10 (заход 7): без записи 6 причину 4 даёт только граница. Запись номера 5
/// первой секции стоит в начале участка, запись второй — в его середине: заголовок
/// `5 0 obj` от первой закрывает граница второй. С видом `xref` — перестройка; без него
/// отказ, как раньше (ошибка тела в границе записи).
#[test]
fn entry_check_stops_at_boundary() {
    let without = Repair::only(
        RepairKind::ALL
            .into_iter()
            .filter(|kind| *kind != RepairKind::Xref),
    );
    for (name, filler) in [("пробельные", b' '), ("комментарий", b'%')] {
        let bytes = entries_in_trivia(2, 1_000, filler, false);
        let file = open(&bytes, Repair::gs()).expect("перестройка");
        assert!(codes(&file).contains("pdf.repair_xref"), "{name}: вид");
        assert_eq!(file.root().num, 1, "{name}: каталог");
        assert!(
            matches!(file.get(ObjId::new(5, 0)), Ok(Some(_))),
            "{name}: тело 5"
        );
        for repair in [Repair::off(), without] {
            assert!(open(&bytes, repair).is_err(), "{name}: {repair:?}");
        }
    }
}

/// Опорные тела 1–4 без таблицы, участок из `m` байтов `filler` и перевода строки и `n`
/// слов `startxref` с разными числами — местами участка, от которых до следующей лексемы
/// только пробельные или комментарий: цепочка не читается, перестройка.
fn startxrefs_in_trivia(n: usize, m: usize, filler: u8) -> Vec<u8> {
    let mut out = noxref(0, |_| String::new());
    let start = out.len();
    out.extend_from_slice(&vec![filler; m]);
    out.push(b'\n');
    for k in 0..n {
        out.extend_from_slice(format!("startxref\n{}\n", start + k * (m / n)).as_bytes());
    }
    out.extend_from_slice(b"%%EOF\n");
    out
}

/// Р8, до посадки 1: перестройка ищет поток xref после пробельных и комментариев от числа
/// каждого `startxref` — одним проходом вперёд, а не лексером от каждого числа заново:
/// `n` чисел внутри одного участка длиной `m` дали бы n·m (`n` — до
/// `Limits::chain_entries`). Вход ×2 — время меньше ×3; итог при обоих размерах тот же.
#[test]
fn rebuild_startxrefs_are_linear() {
    let _timing = timing();
    let limits = Limits::default();
    for (name, filler) in [("пробельные", b' '), ("комментарий", b'%')] {
        let small = startxrefs_in_trivia(1_000, 200_000, filler);
        let large = startxrefs_in_trivia(2_000, 400_000, filler);
        let ((t1, r1), (t2, r2)) = open_time(&small, &large, &limits, wall);
        assert!(t2 < t1 * 3, "{name}: ×2 — {t1:?} → {t2:?}");
        assert_eq!((r1, r2), (Ok(()), Ok(())), "{name}: итог");
    }
}

/// Повторное ревью диффа посадки 1, п. 2: входы `scan::tests::comment_after_endstream_is_whitespace`
/// при открытии. Комментарий за `endstream` — пробельное и в скане, и в разборе тел
/// перестройки (`skip_gap`): каталог — 3 по трейлеру, тела 7 из комментария нет.
#[test]
fn comment_after_endstream_on_open() {
    for tail in [
        " % endobj (draft",
        " % endobj 7 0 obj << /Type /Catalog >> endobj",
        " % (draft",
    ] {
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog >> endobj\n\
             2 0 obj << /Length 1 >> stream\nX\nendstream{tail}\nendobj\n\
             3 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 3 0 R >>\n"
        );
        let file = open(bytes.as_bytes(), Repair::gs()).expect(tail);
        assert_eq!(file.root().num, 3, "{tail}");
        assert!(matches!(file.get(ObjId::new(7, 0)), Ok(None)), "{tail}");
    }
}
