//! Устройство файла и тела из всех секций xref (бриф S1-60, П1; Т3, Т5, Т24): заголовок
//! (6.1.2), трейлер и `/ID` (6.1.3), xref (6.1.4), шестнадцатеричные строки (6.1.6),
//! рамка потока (6.1.7.1; ч.1 — 6.1.7), рамка косвенного объекта (6.1.9; ч.1 — 6.1.8),
//! пределы объектов (6.1.13; ч.1 — 6.1.12). Номера пунктов — частей 2 и 3; у части 1
//! свои (`requirements.md`, строки 1–5, 8, 10).
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Limits, Place};
use ifpdf_cos::{Body, Dict, Entry, File, ObjId, Object, SectionKind};

use super::lex::{self, Scan, Top};
use super::{Ctx, at, at_key};

fn eol(byte: u8) -> bool {
    byte == b'\r' || byte == b'\n'
}

fn white(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

/// Правила обхода тел: шестнадцатеричные строки, рамки, пределы.
const BODY_RULES: [&str; 2] = ["6.1.6-1", "6.1.6-2"];

pub(super) fn run(cx: &mut Ctx<'_>, limits: &Limits) {
    let Some(file) = cx.doc.store().file() else {
        return;
    };
    header(cx, file);
    trailer(cx, file);
    xref(cx, file);
    // Тело читается раз, сколько бы секций на него ни указывало (`bodies` — по смещению
    // начала), поэтому цена обхода — размер файла.
    let budget = limits.ceiling.bytes;
    let size = file.bytes().len() as u64;
    if size > budget {
        let reason = format!("{size} bytes over the cap of {budget}");
        for tail in BODY_RULES
            .iter()
            .chain(limit_rules(cx.number))
            .chain(frame_rules(cx.number))
        {
            cx.unchecked(tail, reason.clone(), Cause::Engine);
        }
        return;
    }
    bodies(cx, file);
}

/// Заголовок: ч.2/3 — ровно `%PDF-1.[0-7]` с байта 0 (и действующая версия не 2.0, Т5);
/// ч.1 — `%PDF-d.d` с байта 0 (решение координатора 3 о Т5). Байт 0 — начало входа как
/// дан (`File::input`), не хвоста от `%PDF-` (ISO 19005-2, 6.1.2). Затем за строкой
/// заголовка — EOL, `%` и четыре байта > 127. Строка заголовка — с первого `%PDF-` входа:
/// разбор принимает его только в своём окне начала файла, а файл открыт — значит, он там,
/// при любой базе смещений (от `%` или от байта 0).
fn header(cx: &mut Ctx<'_>, file: &File) {
    let input: &[u8] = file.input();
    let line = first_line(input).0;
    let ok = if cx.number == 1 {
        line.len() >= 8
            && line.starts_with(b"%PDF-")
            && line.get(5).is_some_and(u8::is_ascii_digit)
            && line.get(6) == Some(&b'.')
            && line.get(7).is_some_and(u8::is_ascii_digit)
    } else {
        line.len() == 8
            && line.starts_with(b"%PDF-1.")
            && line
                .get(7)
                .is_some_and(|digit| (b'0'..=b'7').contains(digit))
    };
    if !ok {
        cx.fail(
            "6.1.2-1",
            at(None),
            format!(
                "header '{}'",
                String::from_utf8_lossy(line.get(..64).unwrap_or(line))
            ),
        );
    } else if cx.number > 1 && cx.doc.version().major >= 2 {
        cx.fail(
            "6.1.2-1",
            at_key(None, "Version"),
            "effective version 2.0 (T5)",
        );
    }
    let start = input
        .windows(5)
        .position(|window| window == b"%PDF-")
        .unwrap_or(0);
    let bytes = input.get(start..).unwrap_or_default();
    let line_end = first_line(bytes).1;
    let next = match (bytes.get(line_end), bytes.get(line_end + 1)) {
        (Some(b'\r'), Some(b'\n')) => line_end + 2,
        (Some(b'\r' | b'\n'), _) => line_end + 1,
        _ => line_end,
    };
    let comment = bytes.get(next..next + 5);
    let binary = comment.is_some_and(|comment| {
        comment.first() == Some(&b'%') && comment.iter().skip(1).all(|byte| *byte > 127)
    });
    if !binary {
        cx.fail(
            "6.1.2-2",
            at(None),
            "no comment of four bytes > 127 after the header",
        );
    }
}

/// Первая строка `bytes` без EOL и её конец.
fn first_line(bytes: &[u8]) -> (&[u8], usize) {
    let end = bytes
        .iter()
        .position(|byte| eol(*byte))
        .unwrap_or(bytes.len());
    (bytes.get(..end).unwrap_or_default(), end)
}

/// Значение за ссылкой (не ссылка — как есть); объекта нет или это поток — `null`.
/// Битый объект — 6.1.3-1 и 6.1.3-4 «не проверено», итог `Err`.
fn id_part(cx: &mut Ctx<'_>, object: &Object) -> Result<Object, ()> {
    let Object::Ref(id) = object else {
        return Ok(object.clone());
    };
    match cx.doc.get(*id) {
        Ok(Some(parsed)) => Ok(match &parsed.body {
            Body::Object(object) => object.clone(),
            Body::Stream(_) => Object::Null,
        }),
        Ok(None) => Ok(Object::Null),
        Err(error) => {
            let reason = format!(
                "object {} {}: {} ({error})",
                id.num,
                id.r#gen,
                error.kind.code()
            );
            cx.unchecked("6.1.3-1", reason.clone(), Cause::File);
            cx.unchecked("6.1.3-4", reason, Cause::File);
            Err(())
        }
    }
}

/// `/ID` трейлера со снятыми ссылками: массив и его строки могут быть косвенными
/// объектами — прямыми ISO 32000-1, табл. 15 требует их только при `/Encrypt`. Ключа
/// нет — `Ok(None)`.
fn id_value(cx: &mut Ctx<'_>, trailer: &Dict) -> Result<Option<Object>, ()> {
    let Some(id) = trailer.get(b"ID") else {
        return Ok(None);
    };
    match id_part(cx, id)? {
        // Короткий массив: длиннее двух — уже изъян, его элементы не читаются.
        Object::Array(items) if items.len() == 2 => {
            let mut parts = Vec::with_capacity(2);
            for item in &items {
                parts.push(id_part(cx, item)?);
            }
            Ok(Some(Object::Array(parts)))
        }
        other => Ok(Some(other)),
    }
}

/// Изъян `/ID` трейлера — не массив из двух непустых строк (Т24) — или `None`.
fn id_flaw(id: Option<&Object>) -> Option<&'static str> {
    match id {
        None => Some("trailer has no /ID"),
        Some(Object::Array(items)) if items.len() == 2 => {
            if items.iter().all(|item| matches!(item, Object::Str(_))) {
                if items
                    .iter()
                    .any(|item| matches!(item, Object::Str(text) if text.is_empty()))
                {
                    Some("empty string in the trailer /ID (T24)")
                } else {
                    None
                }
            } else {
                Some("trailer /ID is not two strings")
            }
        }
        Some(_) => Some("trailer /ID is not two strings"),
    }
}

/// Трейлер: `/ID` (Т24), `/Encrypt`, данные после последнего `%%EOF`. Трейлер файла —
/// последний в файле, у линеаризованного — трейлер первой страницы во всех частях
/// (ISO 19005-1, 6.1.3; ISO 32000-1, F.3.4: секция первой страницы — обновление
/// документа, который индексирует основная таблица). Файл линеаризован, только пока `/L`
/// равен его длине ([`linearized`]): с дописанным обновлением трейлер — последний.
fn trailer(cx: &mut Ctx<'_>, file: &File) {
    let revisions = &file.index().revisions;
    let last = revisions.iter().max_by_key(|revision| revision.offset);
    let first = revisions.iter().min_by_key(|revision| revision.offset);
    let linearized = linearized(cx, file);
    let checked = if linearized { first } else { last };
    let checked_id = match checked {
        Some(revision) => id_value(cx, &revision.trailer),
        None => Ok(None),
    };
    if let Ok(id) = &checked_id
        && let Some(flaw) = id_flaw(id.as_ref())
    {
        cx.fail("6.1.3-1", at_key(None, "ID"), flaw);
    }
    // ISO 19005-1 Cor.2, 6.1.3: равенство требуется, когда `/ID` есть в обоих трейлерах
    // (бриф, Т30). Сравнение — по значениям со снятыми ссылками; `checked_id` у
    // линеаризованного — `/ID` трейлера первой страницы.
    if linearized
        && cx.number == 1
        && let Some(last) = last
        && let Ok(Some(first_id)) = &checked_id
        && let Ok(Some(last_id)) = id_value(cx, &last.trailer)
        && *first_id != last_id
    {
        cx.fail(
            "6.1.3-4",
            at_key(None, "ID"),
            "first-page trailer /ID is not equal to the last",
        );
    }
    if revisions
        .first()
        .is_some_and(|revision| revision.trailer.get(b"Encrypt").is_some())
    {
        cx.fail("6.1.3-2", at_key(None, "Encrypt"), "trailer has /Encrypt");
    }
    let bytes: &[u8] = file.bytes();
    let tail = bytes
        .windows(5)
        .rposition(|window| window == b"%%EOF")
        .and_then(|position| bytes.get(position + 5..));
    let clean = tail.is_some_and(|tail| matches!(tail, b"" | b"\n" | b"\r" | b"\r\n"));
    if !clean {
        cx.fail(
            "6.1.3-3",
            at(None),
            "after the last %%EOF there is not one optional EOL",
        );
    }
}

/// Линеаризован ли файл: первое по смещению тело — словарь с `/Linearized`, и его `/L`
/// равен длине файла. ISO 32000-1, табл. F.1, `L`: несовпадение значит, что файл не
/// линеаризован и читается как обычный PDF (так после дописанного обновления); ISO 19005-1
/// Cor.2, 6.1.3 при несовпадении `/L` правило о линеаризованном файле не применяет.
fn linearized(cx: &mut Ctx<'_>, file: &File) -> bool {
    let first = file
        .index()
        .entries
        .iter()
        .filter_map(|(num, entry)| match entry {
            Entry::Direct { r#gen, span } => Some((span.start, ObjId::new(*num, *r#gen))),
            _ => None,
        })
        .min();
    let Some((_, id)) = first else {
        return false;
    };
    let Ok(Some(parsed)) = cx.doc.get(id) else {
        return false;
    };
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        return false;
    };
    if !dict.contains_key(b"Linearized") {
        return false;
    }
    let length = cx
        .value(dict, b"L", &["6.1.3-1", "6.1.3-4"])
        .as_ref()
        .and_then(super::Got::int);
    length.is_some_and(|length| u64::try_from(length).ok() == Some(file.bytes().len() as u64))
}

/// Таблицы xref: за `xref` — один EOL и заголовок подсекции (6.1.4-2); ч.1 — начало и
/// счёт подсекции через один пробел (6.1.4-1) и нет потоков xref (6.1.4-3).
fn xref(cx: &mut Ctx<'_>, file: &File) {
    let bytes: &[u8] = file.bytes();
    let mut seen = BTreeSet::new();
    let mut streams = false;
    for revision in &file.index().revisions {
        if !seen.insert(revision.offset) {
            continue;
        }
        match revision.kind {
            SectionKind::Stream(_) => {
                streams = true;
                continue;
            }
            SectionKind::Hybrid { .. } => streams = true,
            SectionKind::Table => {}
            // Таблица перестроена сканом (S1-61 Р3): секции в файле нет, проверять нечего;
            // такой вид бывает только при открытии с починкой.
            SectionKind::Rebuilt => continue,
        }
        let offset = revision.offset;
        let place = Place {
            span: Some(offset..offset + 4),
            ..Place::default()
        };
        if bytes.get(offset..offset + 4) != Some(b"xref") {
            continue;
        }
        let mut at = offset + 4;
        let eol_len = match (bytes.get(at), bytes.get(at + 1)) {
            (Some(b'\r'), Some(b'\n')) => 2,
            (Some(b'\r' | b'\n'), _) => 1,
            _ => 0,
        };
        at += eol_len;
        if eol_len == 0 || !bytes.get(at).is_some_and(u8::is_ascii_digit) {
            cx.fail(
                "6.1.4-2",
                place.clone(),
                "after xref there is not one EOL before the subsection header",
            );
        }
        if cx.number == 1 && !subsections(bytes, at) {
            cx.fail(
                "6.1.4-1",
                place,
                "start and count of the subsection are not separated by one space",
            );
        }
    }
    if streams {
        cx.fail("6.1.4-3", at(None), "the file has an xref stream");
    }
}

/// Заголовки подсекций с `at`: начало, один пробел, счёт; записи по 20 байт.
fn subsections(bytes: &[u8], mut at: usize) -> bool {
    loop {
        while bytes.get(at).copied().is_some_and(white) {
            at += 1;
        }
        if !bytes.get(at).is_some_and(u8::is_ascii_digit) {
            return true;
        }
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        let gap = bytes
            .get(at..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| white(**byte))
            .count();
        if gap != 1 || bytes.get(at) != Some(&b' ') {
            return false;
        }
        at += 1;
        let start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        let count: usize = std::str::from_utf8(bytes.get(start..at).unwrap_or_default())
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(0);
        while bytes.get(at).is_some_and(|byte| !eol(*byte)) {
            at += 1;
        }
        for _ in 0..count {
            while bytes.get(at).copied().is_some_and(white) {
                at += 1;
            }
            at += 18;
            if at >= bytes.len() {
                return true;
            }
        }
    }
}

/// Правила пределов части.
fn limit_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.1.12-1", "6.1.12-2", "6.1.12-3", "6.1.12-4", "6.1.12-5", "6.1.12-6",
        ]
    } else {
        &["6.1.13-1", "6.1.13-2", "6.1.13-3", "6.1.13-4", "6.1.13-5"]
    }
}

/// Правила, которые решает только обход тел, кроме [`BODY_RULES`] и [`limit_rules`]:
/// рамка потока, рамка косвенного объекта, число косвенных объектов.
fn frame_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &["6.1.7-1", "6.1.7-2", "6.1.7-3", "6.1.8-1", "6.1.12-7"]
    } else {
        &["6.1.7.1-1", "6.1.7.1-2", "6.1.7.1-3", "6.1.9-1", "6.1.13-7"]
    }
}

/// Тела из всех секций xref (Т3) и живые члены `/ObjStm`.
fn bodies(cx: &mut Ctx<'_>, file: &File) {
    let bytes: &[u8] = file.bytes();
    let index = file.index();
    let mut seen = BTreeSet::new();
    for revision in &index.revisions {
        for (num, entry) in &revision.entries {
            let Entry::Direct { r#gen, span } = entry else {
                continue;
            };
            if !seen.insert(span.start) {
                continue;
            }
            let id = ObjId::new(*num, *r#gen);
            let Some(body) = bytes.get(span.clone()) else {
                continue;
            };
            let old = !matches!(
                index.entries.get(num),
                Some(Entry::Direct { span: live, .. }) if live.start == span.start
            );
            direct(cx, bytes, id, span.clone(), body, old);
        }
    }
    for (num, entry) in &index.entries {
        if !matches!(entry, Entry::Packed { .. }) {
            continue;
        }
        let id = ObjId::new(*num, 0);
        match file.raw(id) {
            Ok(Some(body)) => {
                let scan = lex::scan(&body, 0);
                values(cx, id, None, &scan);
            }
            Ok(None) => {}
            Err(error) => {
                let reason = format!("object {num} 0: {}", error.kind.code());
                for tail in BODY_RULES.iter().chain(limit_rules(cx.number)) {
                    cx.unchecked(tail, reason.clone(), Cause::File);
                }
            }
        }
    }
    let live = index
        .entries
        .values()
        .filter(|entry| matches!(entry, Entry::Direct { .. } | Entry::Packed { .. }))
        .count();
    if live > 8_388_607 {
        let tail = if cx.number == 1 {
            "6.1.12-7"
        } else {
            "6.1.13-7"
        };
        cx.fail(tail, at(None), format!("{live} indirect objects"));
    }
}

/// Прямое тело: рамка `N G obj … endobj`, значения, рамка потока. `old` — тело прежней
/// ревизии (Т3): помечается в тексте находки рамки потока.
fn direct(
    cx: &mut Ctx<'_>,
    bytes: &[u8],
    id: ObjId,
    span: std::ops::Range<usize>,
    body: &[u8],
    old: bool,
) {
    let frame = if cx.number == 1 { "6.1.8-1" } else { "6.1.9-1" };
    let place = Place {
        object: Some(id),
        span: Some(span.clone()),
        ..Place::default()
    };
    let mut ok = span.start > 0 && bytes.get(span.start - 1).copied().is_some_and(eol);
    let mut at = 0;
    while body.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    let gap = |at: usize| {
        body.get(at..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| white(**byte))
            .count()
    };
    ok &= gap(at) == 1;
    at += gap(at);
    while body.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    ok &= gap(at) == 1;
    at += gap(at);
    ok &= body.get(at..at + 3) == Some(b"obj");
    at += 3;
    ok &= body.get(at).copied().is_some_and(eol);
    let end = body.len().saturating_sub(6);
    ok &= body.get(end..) == Some(b"endobj");
    ok &= end > 0 && body.get(end - 1).copied().is_some_and(eol);
    ok &= bytes.get(span.end).copied().is_some_and(eol);
    if !ok {
        cx.fail(
            frame,
            place.clone(),
            "N G obj … endobj frame is not single spaces and EOL",
        );
    }
    let scan = lex::scan(body, at.min(body.len()));
    values(cx, id, Some(span.start), &scan);
    if let Some(stream) = scan.stream {
        frame_stream(cx, id, place, body, stream, &scan, old);
    }
}

/// Шестнадцатеричные строки и пределы значений тела.
fn values(cx: &mut Ctx<'_>, id: ObjId, base: Option<usize>, scan: &Scan) {
    let place = |offset: usize| Place {
        object: Some(id),
        span: base.map(|base| base + offset..base + offset + 1),
        ..Place::default()
    };
    for offset in &scan.hex_odd {
        cx.fail(
            "6.1.6-1",
            place(*offset),
            "odd number of digits in a hexadecimal string",
        );
    }
    for offset in &scan.hex_bad {
        cx.fail(
            "6.1.6-2",
            place(*offset),
            "character outside 0–9, A–F in a hexadecimal string",
        );
    }
    let one = cx.number == 1;
    let (ints, reals, strings, names) = if one {
        ("6.1.12-1", "6.1.12-2", "6.1.12-3", "6.1.12-4")
    } else {
        ("6.1.13-1", "6.1.13-2", "6.1.13-3", "6.1.13-4")
    };
    for offset in &scan.int_bad {
        cx.fail(ints, place(*offset), "integer outside [-2³¹, 2³¹ − 1]");
    }
    for (offset, value) in &scan.reals {
        let magnitude = value.abs();
        if one && magnitude > 32_767.0 {
            cx.fail(reals, place(*offset), format!("real {value} > 32 767"));
        }
        if !one && magnitude > 3.403e38 {
            cx.fail(reals, place(*offset), format!("real {value} > 3.403·10³⁸"));
        }
        if !one && magnitude != 0.0 && magnitude < 1.175e-38 {
            cx.fail(
                "6.1.13-5",
                place(*offset),
                format!("real {value} closer to 0 than 1.175·10⁻³⁸"),
            );
        }
    }
    let max_string = if one { 65_535 } else { 32_767 };
    for (offset, length) in &scan.strings {
        if *length > max_string {
            cx.fail(strings, place(*offset), format!("string of {length} bytes"));
        }
    }
    for (offset, length) in &scan.names {
        cx.fail(names, place(*offset), format!("name of {length} bytes"));
    }
    if one {
        for (offset, length) in &scan.arrays {
            cx.fail(
                "6.1.12-5",
                place(*offset),
                format!("array of {length} elements"),
            );
        }
        for (offset, length) in &scan.dicts {
            cx.fail(
                "6.1.12-6",
                place(*offset),
                format!("dictionary of {length} pairs"),
            );
        }
    }
}

/// Рамка потока: `stream` + CRLF или LF, EOL перед `endstream`, `/Length` = числу байт
/// данных, нет `/F`, `/FFilter`, `/FDecodeParms`.
fn frame_stream(
    cx: &mut Ctx<'_>,
    id: ObjId,
    place: Place,
    body: &[u8],
    stream: usize,
    scan: &Scan,
    old: bool,
) {
    let (length_rule, eol_rule, keys_rule) = if cx.number == 1 {
        ("6.1.7-1", "6.1.7-2", "6.1.7-3")
    } else {
        ("6.1.7.1-1", "6.1.7.1-2", "6.1.7.1-3")
    };
    let (start, keyword_ok) = match (body.get(stream), body.get(stream + 1)) {
        (Some(b'\r'), Some(b'\n')) => (stream + 2, true),
        (Some(b'\n'), _) => (stream + 1, true),
        (Some(b'\r'), _) => (stream + 1, false),
        _ => (stream, false),
    };
    let end = body.windows(9).rposition(|window| window == b"endstream");
    let Some(end) = end.filter(|end| *end >= start) else {
        cx.fail(eol_rule, place, "no endstream");
        return;
    };
    let eol_len = match (
        end.checked_sub(2).and_then(|at| body.get(at)),
        end.checked_sub(1).and_then(|at| body.get(at)),
    ) {
        (Some(b'\r'), Some(b'\n')) if end - 2 >= start => 2,
        (_, Some(b'\r' | b'\n')) if end > start => 1,
        _ => 0,
    };
    if !keyword_ok || eol_len == 0 {
        cx.fail(
            eol_rule,
            place.clone(),
            "after stream: not CRLF or LF, or no EOL before endstream",
        );
    }
    let real = end - eol_len - start;
    let declared = scan
        .top
        .iter()
        .find(|(key, _)| key == b"Length")
        .map(|(_, value)| *value);
    let length = match declared {
        Some(Top::Int(value)) => Some(value),
        Some(Top::Ref(target)) => match cx.doc.get(target) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Object(Object::Int(value)) => Some(*value),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    // Перед `endstream` CRLF: CR может быть последним байтом данных, а EOL — один LF
    // (ISO 19005-1, 6.1.7; -2, 6.1.7.1: данные — до «the EOL marker before the endstream»).
    let lengths = [Some(real), (eol_len == 2).then_some(real + 1)];
    if !lengths
        .iter()
        .flatten()
        .any(|real| length == i64::try_from(*real).ok())
    {
        cx.fail(
            length_rule,
            at_key(Some(id), "Length"),
            format!(
                "/Length {length:?}, data {real} bytes{}",
                if old {
                    ", body of the earlier revision (T3)"
                } else {
                    ""
                }
            ),
        );
    }
    for key in [&b"F"[..], b"FFilter", b"FDecodeParms"] {
        if scan.top.iter().any(|(name, _)| name == key) {
            cx.fail(
                keys_rule,
                at_key(Some(id), &String::from_utf8_lossy(key)),
                "external stream data",
            );
        }
    }
}
