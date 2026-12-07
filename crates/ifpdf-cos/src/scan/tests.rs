use super::*;

fn find(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
        .unwrap()
}

fn ids(bytes: &[u8]) -> Vec<(u32, u16)> {
    scan(bytes, 0, &Limits::default())
        .unwrap()
        .headers
        .iter()
        .map(|header| (header.id.num, header.id.r#gen))
        .collect()
}

/// Заголовки и `trailer` внутри строк, комментариев и данных потока не видны (п. 2, 3);
/// снаружи — видны где угодно, без начала строки (п. 1).
#[test]
fn hidden_where_the_lexer_hides() {
    let bytes = b"%PDF-1.7\n1 0 obj (2 0 obj (3 0 obj) trailer << /Root 2 0 R >>) endobj\n\
        % 4 0 obj\n\
        5 0 obj << /Length 99 >> stream\n6 0 obj trailer << /Root 6 0 R >>\nendstream\nendobj 7 0 obj 1 endobj\n\
        trailer << /Root 1 0 R >>";
    assert_eq!(ids(bytes), [(1, 0), (5, 0), (7, 0)]);
    let found = scan(bytes, 0, &Limits::default()).unwrap();
    assert_eq!(found.trailers.len(), 1);
    assert!(found.headers.iter().all(|header| header.end.is_some()));
}

/// `5 0obj` — одна лексема `0obj`, не заголовок (п. 1).
#[test]
fn glued_obj_is_not_a_header() {
    assert_eq!(ids(b"%PDF-1.7\n5 0obj 1 endobj 6 0 obj 2 endobj"), [(6, 0)]);
}

/// Незакрытая строка поглощает остаток файла (п. 2).
#[test]
fn unterminated_string_hides_the_rest() {
    assert_eq!(
        ids(b"%PDF-1.7\n1 0 obj (a) endobj 2 0 obj (b endobj 3 0 obj 1 endobj"),
        [(1, 0), (2, 0)]
    );
}

/// Данные потока — до первого `endstream` по байтам, не по `/Length` (п. 3); за ним не
/// `endobj` — к следующему `endobj`; нет `endstream` — остаток файла — данные (п. 4).
#[test]
fn stream_data_ends_at_the_first_endstream() {
    let bytes =
        b"%PDF-1.7\n1 0 obj << /Length 40 >> stream\nab endstream endobj 2 0 obj 1 endobj\n\
        3 0 obj << >> stream\nx\nendstream 4 0 obj 1 endobj 5 0 obj 1 endobj\n\
        6 0 obj << >> stream\n7 0 obj 1 endobj";
    let found = scan(bytes, 0, &Limits::default()).unwrap();
    let ids = found
        .headers
        .iter()
        .map(|header| header.id.num)
        .collect::<Vec<_>>();
    assert_eq!(ids, [1, 2, 3, 5, 6]);
    assert!(matches!(found.headers[0].data, Some(Data::Ended { .. })));
    let keyword = find(bytes, b"stream\n7");
    assert_eq!(found.headers[4].data, Some(Data::Truncated { keyword }));
    assert_eq!(found.headers[4].end, None);
}

/// `startxref` с числом; словарь после `trailer` — только закрытый.
#[test]
fn trailers_and_startxrefs() {
    let bytes = b"%PDF-1.7\ntrailer << /Size 3 /Root 1 0 R >> startxref 17\n\
        trailer << /A << /B 1 >> /Root 2 0 R >>\nstartxref\nx\ntrailer << /Root 3 0 R 4 0 obj";
    let found = scan(bytes, 0, &Limits::default()).unwrap();
    let roots = found
        .trailers
        .iter()
        .map(|trailer| format!("{:?}", trailer.dict.get(b"Root".as_slice())))
        .collect::<Vec<_>>();
    assert_eq!(roots.len(), 2, "{roots:?}");
    assert_eq!(found.startxrefs, [(find(bytes, b"startxref 17"), 17)]);
    assert_eq!(found.headers.len(), 1);
}

/// Заголовков и позиций ключевых слов — не больше `chain_entries` (Р8).
#[test]
fn counts_are_limited() {
    let limits = Limits {
        chain_entries: 3,
        ..Limits::default()
    };
    let headers = b"%PDF-1.7\n1 0 obj 2 0 obj 3 0 obj 4 0 obj".as_slice();
    let error = scan(headers, 0, &limits).unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::Limit, "{error}");
    let words = b"%PDF-1.7\n(endobj endobj endobj endobj)".as_slice();
    let error = scan(words, 0, &limits).unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::Limit, "{error}");
    assert!(scan(b"%PDF-1.7\n1 0 obj 2 0 obj 3 0 obj", 0, &limits).is_ok());
}

/// Одиночные `<` без `>` до конца файла — ошибки лексемы: байт пропускается, заголовки
/// за ними видны (п. 5); после первой такой `<` остальные не разбираются (Р8).
#[test]
fn lone_angles_are_skipped() {
    let mut bytes = b"%PDF-1.7\n1 0 obj 1 endobj\n".to_vec();
    bytes.extend(std::iter::repeat_n(b"< ".as_slice(), 4).flatten());
    bytes.extend_from_slice(b"2 0 obj");
    assert_eq!(ids(&bytes), [(1, 0), (2, 0)]);
}

/// Каталог 1, поток 2 и за его `endstream` — `tail`, перевод строки и `endobj`; каталог 3
/// и трейлер с `/Root 3 0 R` (ревью диффа посадки 1, повторное, п. 1).
fn after_endstream(tail: &str) -> Vec<u8> {
    format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog >> endobj\n\
         2 0 obj << /Length 1 >> stream\nX\nendstream{tail}\nendobj\n\
         3 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 3 0 R >>\n"
    )
    .into_bytes()
}

/// Комментарий за `endstream` — пробельное (§7.2.3): следующая лексема — `endobj` после
/// него, тело 2 кончается ею (п. 3). `endobj`, `(` и заголовок внутри комментария не
/// видны: тела 3 и трейлер не теряются, тела 7 нет.
#[test]
fn comment_after_endstream_is_whitespace() {
    for tail in [
        " % endobj (draft",
        " % endobj 7 0 obj << /Type /Catalog >> endobj",
        " % (draft",
    ] {
        let bytes = after_endstream(tail);
        let found = scan(&bytes, 0, &Limits::default()).unwrap();
        assert_eq!(ids(&bytes), [(1, 0), (2, 0), (3, 0)], "{tail}");
        assert_eq!(found.trailers.len(), 1, "{tail}");
        let endobj = find(&bytes, b"\nendobj\n3 0 obj") + 1;
        assert_eq!(found.headers[1].end, Some(endobj + ENDOBJ.len()), "{tail}");
    }
}
