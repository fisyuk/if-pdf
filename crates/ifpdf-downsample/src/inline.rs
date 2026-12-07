//! Встроенные изображения (бриф S1-56, Т10): весь `BI … EI` — одной заменой span на месте
//! потока (`Rewrite` с `Scope::Object`), ключи — сокращения табл. 91–92, проверка
//! ложного `EI` до записи, перечитывание потока `operators` после транзакции.
use std::collections::BTreeMap;

use ifpdf_content::edit::{OpTarget, Prepared, Rewrite, Scope, operators};
use ifpdf_content::{Pos, Span};
use ifpdf_cos::lexer::{boundary, delimiter, whitespace};
use ifpdf_image::encode::{Encoded, Shape};
use ifpdf_model::{Dict, Document, Name, ObjId, Object};

use crate::{Error, Place, Reason, Target, codes};

/// Словарь и длина данных встроенного во входе; версия документа 2.0 (`/L`, §8.9.7).
pub(crate) struct InlineSrc {
    pub dict: Dict,
    pub before: u64,
    pub v20: bool,
}

/// Замена одного встроенного: span `BI … EI`, новые байты и ожидаемый хвост (`ID … EI`).
pub(crate) struct InlineChange {
    pub target: Target,
    pub span: Span,
    /// Страница (с 1), если поток — часть `/Contents`: перечитывание — по странице.
    pub page: Option<usize>,
    pub bytes: Vec<u8>,
    pub tail: Vec<u8>,
}

/// Правило конца встроенного `ifpdf-content` (Т10, решение координатора 6): в данных с
/// фильтром конец — первое `EI`, перед которым пробельный (или начало данных), а после —
/// пробельный, разделитель или конец данных (за данными запись ставит LF). Без фильтра
/// конец — по длине `H · ⌈W · компоненты · BPC / 8⌉`, и `EI` в данных его не сдвигает.
pub(crate) fn false_ei(data: &[u8], filtered: bool) -> bool {
    filtered
        && data.windows(2).enumerate().any(|(at, pair)| {
            pair == b"EI"
                && (at == 0 || whitespace(data[at - 1]))
                && data.get(at + 2).is_none_or(|b| boundary(*b))
        })
}

/// Сокращение имени фильтра (табл. 92).
fn short_filter(name: &Name) -> Name {
    match name.as_bytes() {
        b"FlateDecode" => Name::new("Fl"),
        b"DCTDecode" => Name::new("DCT"),
        b"CCITTFaxDecode" => Name::new("CCF"),
        _ => name.clone(),
    }
}

/// Поставить ключ сокращением `short`, сняв полное имя `long`; `None` — снять оба.
fn set(d: &mut Dict, short: &str, long: &[u8], value: Option<Object>) {
    d.remove(long);
    match value {
        Some(v) => {
            d.insert(Name::new(short), v);
        }
        None => {
            d.remove(short.as_bytes());
        }
    }
}

/// Новый словарь встроенного (Т10): `/W`, `/H`, `/BPC` — выхода, `/F`, `/DP` — по Т7,
/// `/L` — если во входе был `/L` или `/Length` или версия 2.0; прочие ключи — как были.
pub(crate) fn inline_dict(dict: &Dict, shape: &Shape, enc: &Encoded, v20: bool) -> Dict {
    let mut d = dict.clone();
    set(
        &mut d,
        "W",
        b"Width",
        Some(Object::Int(i64::from(shape.width))),
    );
    set(
        &mut d,
        "H",
        b"Height",
        Some(Object::Int(i64::from(shape.height))),
    );
    set(
        &mut d,
        "BPC",
        b"BitsPerComponent",
        Some(Object::Int(i64::from(enc.bits))),
    );
    set(
        &mut d,
        "F",
        b"Filter",
        enc.filter.as_ref().map(|n| Object::Name(short_filter(n))),
    );
    set(
        &mut d,
        "DP",
        b"DecodeParms",
        enc.parms.clone().map(Object::Dict),
    );
    if v20 || dict.get(b"L").is_some() || dict.get(b"Length").is_some() {
        set(
            &mut d,
            "L",
            b"Length",
            Some(Object::Int(enc.data.len() as i64)),
        );
    }
    d
}

fn name(out: &mut Vec<u8>, n: &[u8]) {
    out.push(b'/');
    for &b in n {
        if (0x21..=0x7e).contains(&b) && !delimiter(b) && b != b'#' {
            out.push(b);
        } else {
            out.extend_from_slice(format!("#{b:02X}").as_bytes());
        }
    }
}

/// Значение словаря встроенного (строки — шестнадцатеричными, вещественные — лексемой
/// входа).
fn value(out: &mut Vec<u8>, o: &Object) {
    match o {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Int(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(r) => out.extend_from_slice(r.lexeme()),
        Object::Str(s) => {
            out.push(b'<');
            for b in s {
                out.extend_from_slice(format!("{b:02X}").as_bytes());
            }
            out.push(b'>');
        }
        Object::Name(n) => name(out, n.as_bytes()),
        Object::Array(a) => {
            out.push(b'[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                value(out, x);
            }
            out.push(b']');
        }
        Object::Dict(d) => {
            out.extend_from_slice(b"<<");
            for (k, v) in d.iter() {
                name(out, k.as_bytes());
                out.push(b' ');
                value(out, v);
            }
            out.extend_from_slice(b">>");
        }
        Object::Ref(r) => out.extend_from_slice(format!("{} {} R", r.num, r.r#gen).as_bytes()),
    }
}

/// Байты `BI <словарь> ID <данные> LF EI` и хвост от `ID` до конца `EI`.
pub(crate) fn inline_bytes(dict: &Dict, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut out = b"BI".to_vec();
    for (k, v) in dict.iter() {
        out.push(b' ');
        name(&mut out, k.as_bytes());
        out.push(b' ');
        value(&mut out, v);
    }
    out.push(b'\n');
    let mut tail = b"ID ".to_vec();
    tail.extend_from_slice(data);
    tail.extend_from_slice(b"\nEI");
    out.extend_from_slice(&tail);
    (out, tail)
}

/// Оператор потока до записи: имя, место, хвост встроенного.
type Record = (Vec<u8>, Pos, Option<Vec<u8>>);

/// Ожидание перечитывания одного потока после транзакции.
pub(crate) struct Check {
    stream: ObjId,
    page: Option<usize>,
    before: Vec<Record>,
    /// Замены в потоке: начало span, длины до и после, новый хвост.
    edits: Vec<(u64, u64, u64, Vec<u8>, Target)>,
}

/// Подготовленная запись встроенных: правки и проверки потоков.
pub(crate) struct Batch {
    pub prepared: Prepared,
    pub checks: Vec<Check>,
}

fn records(doc: &Document, stream: ObjId, page: Option<usize>) -> Result<Vec<Record>, String> {
    let page_value;
    let target = match page {
        Some(n) => match doc.page(n) {
            Some(Ok(p)) => {
                page_value = p;
                OpTarget::Page(&page_value)
            }
            _ => return Err(format!("page {n} did not open")),
        },
        None => OpTarget::Stream(stream),
    };
    let list = operators(doc, target).map_err(|e| e.to_string())?;
    Ok(list
        .into_iter()
        .map(|r| (r.name, r.span.from, r.inline.map(|i| i.tail)))
        .collect())
}

fn rewrite(changes: &[&InlineChange]) -> Rewrite {
    let mut rw = Rewrite::new();
    for c in changes {
        rw.replace(Scope::Object, c.span, c.bytes.clone());
    }
    rw
}

/// До записи: операторы потоков и подготовленные правки. Поток, который правка не
/// принимает или который не читается, — его встроенные в «оставлено» (повреждено).
pub(crate) fn prepare(
    doc: &Document,
    changes: Vec<InlineChange>,
    kept: &mut Vec<(Target, Reason)>,
) -> Option<Batch> {
    let mut by_stream: BTreeMap<ObjId, Vec<InlineChange>> = BTreeMap::new();
    for c in changes {
        by_stream
            .entry(c.span.from.stream.id())
            .or_default()
            .push(c);
    }
    let mut checks = Vec::new();
    let mut good: Vec<InlineChange> = Vec::new();
    for (stream, list) in by_stream {
        let page = list.iter().find_map(|c| c.page);
        let refs: Vec<&InlineChange> = list.iter().collect();
        let fail = match records(doc, stream, page) {
            Err(e) => Some(e),
            Ok(before) => match rewrite(&refs).prepare(doc) {
                Err(e) => Some(e.to_string()),
                Ok(_) => {
                    checks.push(Check {
                        stream,
                        page,
                        before,
                        edits: list
                            .iter()
                            .map(|c| {
                                (
                                    c.span.from.offset,
                                    c.span.to.offset - c.span.from.offset,
                                    c.bytes.len() as u64,
                                    c.tail.clone(),
                                    c.target,
                                )
                            })
                            .collect(),
                    });
                    None
                }
            },
        };
        match fail {
            Some(text) => kept.extend(
                list.iter()
                    .map(|c| (c.target, Reason::Damaged(format!("stream edit: {text}")))),
            ),
            None => good.extend(list),
        }
    }
    if good.is_empty() {
        return None;
    }
    let refs: Vec<&InlineChange> = good.iter().collect();
    let prepared = rewrite(&refs).prepare(doc).ok()?;
    Some(Batch { prepared, checks })
}

fn mismatch(target: Target, text: String) -> Error {
    Error::at(codes::IMAGE_INLINE, text, Place::Image(target))
}

/// После транзакции: операторы и места `BI` — как ожидалось, данные — новые байты;
/// расхождение — ошибка кода `transform.image_inline` (Т10).
pub(crate) fn verify(doc: &Document, checks: &[Check]) -> Result<(), Error> {
    for c in checks {
        let first = c
            .edits
            .first()
            .map(|e| e.4)
            .unwrap_or(Target::Object(c.stream));
        let after = records(doc, c.stream, c.page).map_err(|e| mismatch(first, e))?;
        if after.len() != c.before.len() {
            return Err(mismatch(
                first,
                format!(
                    "operators after writing {}, before {}",
                    after.len(),
                    c.before.len()
                ),
            ));
        }
        for ((name, pos, tail), (name2, pos2, tail2)) in c.before.iter().zip(&after) {
            if name != name2 {
                return Err(mismatch(
                    first,
                    format!("operator at place {}: a different name", pos.offset),
                ));
            }
            if name.as_slice() != b"BI" {
                continue;
            }
            let same = pos.stream.id() == c.stream;
            let shift: i128 = c
                .edits
                .iter()
                .filter(|e| same && e.0 < pos.offset)
                .map(|e| i128::from(e.2) - i128::from(e.1))
                .sum();
            let edit = c.edits.iter().find(|e| same && e.0 == pos.offset);
            let target = edit.map_or(first, |e| e.4);
            if i128::from(pos2.offset) != i128::from(pos.offset) + shift
                || pos2.stream != pos.stream
            {
                return Err(mismatch(
                    target,
                    "BI place after writing is different".into(),
                ));
            }
            let want = match edit {
                Some(e) => Some(&e.3),
                None => tail.as_ref(),
            };
            if tail2.as_ref() != want {
                return Err(mismatch(
                    target,
                    "inline data after writing are different".into(),
                ));
            }
        }
    }
    Ok(())
}
