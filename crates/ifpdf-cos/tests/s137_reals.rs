//! S1-37, B3 (Р8): быстрый разбор вещественного на всех лексемах корпуса — то же `f64`,
//! что `str::parse`. Игнорируемый: корпус — папки из `PDFE_REALS_CORPUS` (через `:`), файлы
//! `.pdf` и `.ai`; печатаются только числа (файлов, лексем, потоков), лексемы — нет.
//! Лексер идёт по потокам с синтаксисом PDF (`syntax`): двоичные потоки (изображения,
//! шрифты, профили) лексем не содержат, а незакрытая `(` в двоичных данных с откатом на байт
//! делает проход квадратичным.

use std::path::{Path, PathBuf};

use ifpdf_cos::filter::Work;
use ifpdf_cos::lexer::{self, Lexer, TokenKind};
use ifpdf_cos::{Body, Bytes, Dict, File, Limits, ObjId, Object};

/// Поток с синтаксисом PDF: форма, узор, функция типа 4, поток объектов или поток без
/// `/Type` и `/Subtype` (содержимое страницы, процедура символа Type 3), если в словаре нет
/// признаков двоичных данных (`/Width`, `/BitsPerComponent` — изображение и миниатюра;
/// `/Length1…3` — шрифт; `/N` — профиль ICC; `/FunctionType` не 4 — выборочная функция).
fn syntax(dict: &Dict) -> bool {
    let name = |key: &[u8]| dict.get(key).and_then(Object::as_name);
    if name(b"Subtype") == Some(b"Form".as_slice()) || name(b"Type") == Some(b"ObjStm".as_slice()) {
        return true;
    }
    if dict.get(b"PatternType").and_then(Object::as_int) == Some(1) {
        return true;
    }
    if let Some(kind) = dict.get(b"FunctionType") {
        return kind.as_int() == Some(4);
    }
    let binary: [&[u8]; 8] = [
        b"Type",
        b"Subtype",
        b"Width",
        b"BitsPerComponent",
        b"Length1",
        b"Length2",
        b"Length3",
        b"N",
    ];
    binary.iter().all(|key| dict.get(key).is_none())
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            files(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf") || e.eq_ignore_ascii_case("ai"))
        {
            out.push(path);
        }
    }
}

/// Лексема вещественного: `lexer::real` (быстрый путь) = `str::parse`, побитно.
fn check(lexeme: &[u8], count: &mut usize) {
    let Ok(text) = std::str::from_utf8(lexeme) else {
        return;
    };
    let want = text.parse::<f64>().ok().filter(|v| v.is_finite());
    let got = lexer::real(lexeme).ok();
    assert_eq!(
        got.map(f64::to_bits),
        want.map(f64::to_bits),
        "лексема №{count}"
    );
    *count += 1;
}

fn walk(object: &Object, count: &mut usize) {
    match object {
        Object::Real(real) => {
            check(real.lexeme(), count);
            assert_eq!(
                real.value().to_bits(),
                lexer::real(real.lexeme()).unwrap().to_bits()
            );
        }
        Object::Array(items) => items.iter().for_each(|item| walk(item, count)),
        Object::Dict(dict) => dict.iter().for_each(|(_, value)| walk(value, count)),
        _ => {}
    }
}

/// Все лексемы-числа с точкой в байтах `data` (распакованный поток).
fn lex(data: &[u8], count: &mut usize) {
    let mut lexer = Lexer::new(data, 0);
    while lexer.position() < data.len() {
        let at = lexer.position();
        match lexer.next() {
            Ok(Some(token)) => {
                let bytes = token.bytes(data);
                if token.kind == TokenKind::Number && bytes.contains(&b'.') {
                    check(bytes, count);
                }
            }
            Ok(None) => break,
            Err(_) => lexer.set_position(at + 1),
        }
    }
}

#[test]
#[ignore = "корпус по пути из PDFE_REALS_CORPUS"]
fn every_real_of_the_corpus_parses_as_str_parse() {
    let Ok(dirs) = std::env::var("PDFE_REALS_CORPUS") else {
        panic!("PDFE_REALS_CORPUS не задан");
    };
    let mut paths = Vec::new();
    for dir in dirs.split(':') {
        files(Path::new(dir), &mut paths);
    }
    let (mut count, mut opened, mut lexed, mut skipped) = (0usize, 0usize, 0usize, 0usize);
    for path in &paths {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        let Ok(file) = File::open(Bytes::from(data), &Limits::default()) else {
            continue;
        };
        opened += 1;
        let ids: Vec<ObjId> = file
            .index()
            .entries
            .iter()
            .filter_map(|(num, entry)| match entry {
                ifpdf_cos::Entry::Direct { r#gen, .. } => Some(ObjId::new(*num, *r#gen)),
                ifpdf_cos::Entry::Packed { .. } => Some(ObjId::new(*num, 0)),
                _ => None,
            })
            .collect();
        for id in ids {
            let Ok(Some(parsed)) = file.get(id) else {
                continue;
            };
            match &parsed.body {
                Body::Object(object) => walk(object, &mut count),
                Body::Stream(stream) => {
                    stream
                        .dict
                        .iter()
                        .for_each(|(_, value)| walk(value, &mut count));
                    if !syntax(&stream.dict) {
                        skipped += 1;
                        continue;
                    }
                    lexed += 1;
                    let mut data = Vec::new();
                    let mut work = Work::new(usize::MAX);
                    if file
                        .decode(stream, 1 << 28, &mut work, |block| {
                            data.extend_from_slice(block)
                        })
                        .is_ok()
                    {
                        lex(&data, &mut count);
                    }
                }
            }
        }
    }
    eprintln!(
        "файлов {opened} из {}, вещественных {count}, потоков с синтаксисом {lexed}, двоичных {skipped}",
        paths.len()
    );
    assert!(count > 0);
}
