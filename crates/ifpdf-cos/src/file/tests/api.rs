//! Проверка A2 брифа S1-10: трейлер, `get`, `raw`, повтор открытия, `decode`.
use super::*;

const INCREMENTAL: &[u8] = include_bytes!("../../../tests/fixtures/qpdf/incremental-1.pdf");
const HYBRID: &[u8] = include_bytes!("../../../tests/fixtures/qpdf/hybrid-xref.pdf");
const BAD_XREF: &[u8] = include_bytes!("../../../tests/fixtures/qpdf/bad-xref.pdf");
const DAMAGED: &[u8] = include_bytes!("../../../tests/fixtures/qpdf/damaged-stream.pdf");

/// `File` можно делить между потоками: проверка при компиляции.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<File>();
};

fn objects() -> Vec<Vec<u8>> {
    vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        PAGES.to_vec(),
        page("4 0 R", ""),
        paint(RED),
        b"<< /Producer (test) >>".to_vec(),
    ]
}

fn info_and_id(file: &File) -> (Option<&Object>, Option<&Object>) {
    (file.trailer().get(b"Info"), file.trailer().get(b"ID"))
}

#[test]
fn trailer_gives_info_and_id_of_the_newest_section() {
    let id = "/ID [<0102> <0304>]";
    // Одна классическая секция.
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    let info = file.obj(5, 0, b"<< /Title (one) >>");
    rows.push((5, Row::At(info, 0)));
    let xref = file.table(&rows, &format!("/Size 6 /Root 1 0 R /Info 5 0 R {id}"));
    file.startxref(xref);
    let classic = open(&file.0).unwrap();
    let id_value = Object::Array(vec![Object::Str(vec![1, 2]), Object::Str(vec![3, 4])]);
    assert_eq!(
        info_and_id(&classic),
        (Some(&Object::Ref(ObjId::new(5, 0))), Some(&id_value))
    );
    assert_eq!(classic.index().revisions[0].kind, SectionKind::Table);

    // Один поток xref.
    let mut file = Builder::new("1.5");
    let mut rows = file.base(RED);
    let info = file.obj(5, 0, b"<< /Title (one) >>");
    rows.push((5, Row::At(info, 0)));
    let xref = file.stream(
        6,
        &rows,
        &format!("/Size 7 /Root 1 0 R /Info 5 0 R {id}"),
        true,
    );
    file.startxref(xref);
    let stream = open(&file.0).unwrap();
    assert_eq!(
        info_and_id(&stream),
        (Some(&Object::Ref(ObjId::new(5, 0))), Some(&id_value))
    );
    assert_eq!(
        stream.index().revisions[0].kind,
        SectionKind::Stream(ObjId::new(6, 0))
    );

    // Цепочка: обновление меняет `/Info`.
    let first = file.0.len();
    let second_info = file.obj(7, 0, b"<< /Title (two) >>");
    let update = file.stream(
        8,
        &[(7, Row::At(second_info, 0))],
        &format!("/Size 9 /Root 1 0 R /Info 7 0 R {id} /Prev {xref}"),
        true,
    );
    assert!(update >= first);
    file.startxref(update);
    let chain = open(&file.0).unwrap();
    assert_eq!(
        chain.trailer().get(b"Info"),
        Some(&Object::Ref(ObjId::new(7, 0)))
    );
    assert_eq!(
        chain.index().revisions[1].trailer.get(b"Info"),
        Some(&Object::Ref(ObjId::new(5, 0)))
    );

    // Фикстуры qpdf: у гибрида — трейлер таблицы.
    for pdf in [HYBRID, INCREMENTAL] {
        let file = open(pdf).unwrap();
        // У фикстур qpdf нет ни `/Info`, ни `/ID`: трейлер — самой новой секции.
        assert_eq!(info_and_id(&file), (None, None));
        assert_eq!(file.trailer(), &file.index().revisions[0].trailer);
        assert!(file.trailer().contains_key(b"Root"));
    }
    let hybrid = open(HYBRID).unwrap();
    assert!(matches!(
        hybrid.index().revisions[0].kind,
        SectionKind::Hybrid { .. }
    ));
    assert!(!hybrid.trailer().contains_key(b"Type"));
}

#[test]
fn get_distinguishes_absent_and_broken_numbers() {
    // Живой 4 1, свободный 6, служебный поток xref 7, отсутствующий 9.
    let mut file = Builder::new("1.5");
    let catalog = file.obj(1, 0, b"<< /Type /Catalog /Pages 2 0 R >>");
    let pages = file.obj(2, 0, PAGES);
    let page_at = file.obj(3, 0, &page("4 1 R", ""));
    let content = file.obj(4, 1, &paint(RED));
    let xref = file.stream(
        7,
        &[
            (0, Row::Free(65535)),
            (1, Row::At(catalog, 0)),
            (2, Row::At(pages, 0)),
            (3, Row::At(page_at, 0)),
            (4, Row::At(content, 1)),
            (6, Row::Free(1)),
        ],
        "/Size 8 /Root 1 0 R",
        true,
    );
    file.startxref(xref);
    let opened = open(&file.0).unwrap();
    for (number, generation) in [(0, 0), (4, 0), (7, 0), (6, 0), (6, 1), (9, 0)] {
        assert_eq!(
            opened.get(ObjId::new(number, generation)).unwrap(),
            None,
            "{number} {generation}"
        );
    }
    assert!(opened.get(ObjId::new(4, 1)).unwrap().is_some());

    // `ZeroOffset` и тело вне секций — `Malformed` с местом.
    let zero = synthetic()
        .into_iter()
        .find(|case| case.name == "nzero_get")
        .unwrap();
    let error = open(&zero.bytes)
        .unwrap()
        .get(ObjId::new(5, 0))
        .unwrap_err();
    assert_eq!(
        (error.kind, error.object),
        (ErrorKind::Malformed, Some(ObjId::new(5, 0)))
    );
    let orphan = synthetic()
        .into_iter()
        .find(|case| case.name == "body_noentry_get")
        .unwrap();
    let file = open(&orphan.bytes).unwrap();
    assert!(file.index().orphans.contains(&ObjId::new(5, 0)));
    let error = file.get(ObjId::new(5, 0)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.offset.is_some());
}

/// Ошибка значения в нечитаемом объекте и в соседнем члене `/ObjStm` — ошибка `get`
/// этого объекта, а не `open`.
#[test]
fn value_errors_are_lazy() {
    let pdf = document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        PAGES.to_vec(),
        page("4 0 R", ""),
        paint(RED),
        b"<< /A 99999999999999999999 >>".to_vec(),
    ]);
    let file = open(&pdf).unwrap();
    assert!(file.warnings().is_empty());
    get(&file, 3, 0);
    let error = file.get(ObjId::new(5, 0)).unwrap_err();
    assert_eq!(error.object, Some(ObjId::new(5, 0)));
    assert_eq!(error.offset, position(&pdf, b"99999999999999999999"));

    let sibling = synthetic()
        .into_iter()
        .find(|case| case.name == "objstm_big_member")
        .unwrap();
    let file = open(&sibling.bytes).unwrap();
    assert!(file.warnings().is_empty());
    get(&file, 6, 0);
    let error = file.get(ObjId::new(5, 0)).unwrap_err();
    assert_eq!(error.object, Some(ObjId::new(5, 0)));
    let Some(Entry::Packed { stream, .. }) = file.index().entries.get(&5) else {
        panic!()
    };
    let Some(Entry::Direct { span, .. }) = file.index().entries.get(stream) else {
        panic!()
    };
    assert_eq!(error.offset, Some(span.start));
    assert!(
        error.message.contains("compressed object in /ObjStm"),
        "{error}"
    );
}

#[test]
fn duplicate_keys_warn_on_read_and_repeated_reads_agree() {
    let mut objects = objects();
    objects[4] = b"<< /Producer (a) /Producer (b) >>".to_vec();
    let pdf = document(&objects);
    let file = open(&pdf).unwrap();
    assert!(file.warnings().is_empty());
    let first = get(&file, 5, 0);
    assert_eq!(codes(&first.warnings), ["pdf.duplicate_key"]);
    let Body::Object(Object::Dict(dict)) = &first.body else {
        panic!()
    };
    assert_eq!(dict.get(b"Producer"), Some(&Object::Str(b"a".to_vec())));
    let again = get(&file, 5, 0);
    assert_eq!(first, again);
    assert!(Arc::ptr_eq(&first, &again));
    assert!(file.warnings().is_empty());
}

#[test]
fn raw_returns_original_bytes() {
    let pdf = document(&objects());
    let file = open(&pdf).unwrap();
    for number in 1..=5 {
        let Some(Entry::Direct { span, .. }) = file.index().entries.get(&number) else {
            panic!()
        };
        let raw = file.raw(ObjId::new(number, 0)).unwrap().unwrap();
        assert_eq!(&*raw, &pdf[span.clone()]);
        assert!(raw.starts_with(format!("{number} 0 obj").as_bytes()));
        assert!(raw.ends_with(b"endobj"));
    }
    // Член `/ObjStm` — его байты.
    let packed = synthetic()
        .into_iter()
        .find(|case| case.name == "objstm_ok")
        .unwrap();
    let file = open(&packed.bytes).unwrap();
    assert_eq!(
        &*file.raw(ObjId::new(6, 0)).unwrap().unwrap(),
        b"<< /Type /ExtGState /ca 0.5 >>"
    );
}

/// Принцип 5: два открытия одних байтов дают равные индекс и предупреждения, и они не
/// зависят от того, что читали между ними.
#[test]
fn opening_is_deterministic() {
    for case in synthetic() {
        let (Ok(first), Ok(second)) = (open(&case.bytes), open(&case.bytes)) else {
            continue;
        };
        for &number in first.index().entries.keys() {
            let _ = first.get(ObjId::new(number, 0));
        }
        assert_eq!(first.index(), second.index(), "{}", case.name);
        assert_eq!(first.warnings(), second.warnings(), "{}", case.name);
    }
}

fn decode_with(entries: &str, data: &[u8], extra: &[Vec<u8>]) -> Result<(Vec<u8>, Decoded), Error> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        PAGES.to_vec(),
        page("4 0 R", ""),
        stream_object(data, entries),
    ];
    objects.extend_from_slice(extra);
    let file = open(&document(&objects)).unwrap();
    let parsed = get(&file, 4, 0);
    let Body::Stream(stream) = &parsed.body else {
        panic!()
    };
    let mut out = Vec::new();
    let decoded = file.decode(stream, 1 << 20, &mut Work::new(usize::MAX), |block| {
        out.extend_from_slice(block)
    })?;
    Ok((out, decoded))
}

#[test]
fn decode_stops_at_an_image_codec() {
    let jpeg = b"\xff\xd8\xff\xd9";
    let (out, decoded) = decode_with(
        "/Filter [/FlateDecode /DCTDecode] /DecodeParms [null << /ColorTransform 0 >>]",
        &zlib(jpeg),
        &[],
    )
    .unwrap();
    assert_eq!(out, jpeg);
    let image = decoded.image.unwrap();
    assert_eq!(image.name.as_bytes(), b"DCTDecode");
    assert_eq!(
        image.params.unwrap().get(b"ColorTransform"),
        Some(&Object::Int(0))
    );
    let (out, decoded) = decode_with("/Filter /DCT", jpeg, &[]).unwrap();
    assert_eq!((out.as_slice(), decoded.image.is_some()), (&jpeg[..], true));
    for entries in ["/Filter [/DCTDecode /FlateDecode]", "/Filter [/DCT /CCF]"] {
        let error = decode_with(entries, jpeg, &[]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported, "{entries}");
        assert_eq!(error.object, Some(ObjId::new(4, 0)));
    }
}

/// `/Filter` и `/DecodeParms` разбираются со ссылками, как `stream_codec` в `pdfe-doc`.
#[test]
fn decode_resolves_filter_references_and_checks_parameters() {
    let data = b"0 0 1 1 re f";
    let (out, _) = decode_with(
        "/Filter 5 0 R /DecodeParms [6 0 R]",
        &zlib(data),
        &[b"[/FlateDecode]".to_vec(), b"<< /Predictor 1 >>".to_vec()],
    )
    .unwrap();
    assert_eq!(out, data);
    for (entries, kind) in [
        // Предиктор PNG (S1-17, Р4): строка «0 0 1 1 re f» открывается тегом '0' (48) —
        // тег 5 и больше, ошибка потока.
        (
            "/Filter /FlateDecode /DecodeParms << /Predictor 12 >>",
            ErrorKind::Malformed,
        ),
        (
            "/Filter /FlateDecode /DecodeParms << /Predictor 7 >>",
            ErrorKind::Malformed,
        ),
        ("/Filter /Crypt", ErrorKind::Unsupported),
        ("/Filter /JPEG2000", ErrorKind::Unsupported),
        (
            "/Filter /FlateDecode /DecodeParms [null null]",
            ErrorKind::Malformed,
        ),
        ("/Filter 7", ErrorKind::Malformed),
        ("/F (x.bin) /Filter /FlateDecode", ErrorKind::Unsupported),
        (
            "/Filter /LZWDecode /DecodeParms << /EarlyChange 2 >>",
            ErrorKind::Malformed,
        ),
    ] {
        let error = decode_with(entries, &zlib(data), &[]).unwrap_err();
        assert_eq!(error.kind, kind, "{entries}: {error}");
        assert_eq!(error.object, Some(ObjId::new(4, 0)), "{entries}");
        assert!(error.offset.is_some(), "{entries}");
    }
}

#[test]
fn qpdf_bad_xref_is_refused_and_damaged_stream_fails_on_decode() {
    let error = open(BAD_XREF).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    let file = open(DAMAGED).unwrap();
    let parsed = get(&file, 5, 0);
    let Body::Stream(stream) = &parsed.body else {
        panic!()
    };
    assert_eq!(
        stream.dict.get(b"Filter"),
        Some(&Object::Name(Name::new("LZWDecode")))
    );
    let error = file
        .decode(stream, 64 << 20, &mut Work::new(usize::MAX), |_| {})
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.message.contains("invalid LZWDecode code"), "{error}");
    assert_eq!(error.object, Some(ObjId::new(5, 0)));
}

/// Член `/ObjStm` — не одна ссылка.
#[test]
fn object_stream_member_is_not_a_bare_reference() {
    let case = synthetic()
        .into_iter()
        .find(|case| case.name == "objstm_ok")
        .unwrap();
    let mut broken = case.bytes.clone();
    let at = position(&broken, b"<< /Unread true >>").unwrap();
    broken[at..at + 18].copy_from_slice(b"  9 0 R           ");
    let file = open(&broken).unwrap();
    let error = file.get(ObjId::new(5, 0)).unwrap_err();
    assert!(error.message.contains("single reference"), "{error}");
}

/// Файл из `count` объектов-массивов по 4 элемента, номера 5…
fn arrays(count: u32) -> Vec<u8> {
    let mut objects: Vec<(u32, u16, Vec<u8>)> = vec![
        (1, 0, CATALOG.to_vec()),
        (2, 0, PAGES.to_vec()),
        (3, 0, page("4 0 R", "")),
        (4, 0, paint(RED)),
    ];
    for number in 5..5 + count {
        objects.push((number, 0, format!("[{number} 1 2 3]").into_bytes()));
    }
    let borrowed = objects
        .iter()
        .map(|(number, generation, body)| (*number, *generation, body.as_slice()))
        .collect::<Vec<_>>();
    flat("1.7", &borrowed)
}

fn open_with(pdf: &[u8], limits: Limits) -> File {
    File::open(Bytes::from(pdf.to_vec()), &limits).unwrap()
}

/// Кеш `get` держит не больше `cache_items` элементов; вытесненный объект читается
/// заново равным (S1-11, п. 12).
#[test]
fn cache_is_bounded_by_cache_items() {
    let pdf = arrays(20);
    let file = open_with(
        &pdf,
        Limits {
            cache_items: 10,
            ..Limits::default()
        },
    );
    let first = get(&file, 5, 0);
    for number in 5..25 {
        get(&file, number, 0);
        assert!(file.cached_items() <= 10, "{}", file.cached_items());
    }
    assert_eq!(file.cached_items(), 8);
    // Объект 5 вытеснен давно; повторный разбор даёт равное значение.
    assert_eq!(*get(&file, 5, 0), *first);
    assert!(file.cached_items() <= 10);
    // Значение тяжелее предела не кешируется.
    let small = open_with(
        &pdf,
        Limits {
            cache_items: 3,
            ..Limits::default()
        },
    );
    get(&small, 5, 0);
    assert_eq!(small.cached_items(), 0);
    get(&small, 1, 0);
    assert_eq!(small.cached_items(), 2);
}

#[test]
fn zero_cache_items_means_no_cache() {
    let file = open_with(
        &arrays(3),
        Limits {
            cache_items: 0,
            ..Limits::default()
        },
    );
    for number in [1, 5, 6, 5, 100] {
        let _ = file.get(ObjId::new(number, 0)).unwrap();
    }
    assert_eq!(file.cached_items(), 0);
}

/// Одна запись из двух потоков сразу не удваивает счёт.
#[test]
fn the_same_object_from_two_threads_is_counted_once() {
    let pdf = arrays(1);
    let single = open_with(&pdf, Limits::default());
    get(&single, 5, 0);
    let expected = single.cached_items();
    assert_eq!(expected, 4);
    for _ in 0..20 {
        let file = open_with(&pdf, Limits::default());
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    barrier.wait();
                    get(&file, 5, 0);
                });
            }
        });
        assert_eq!(file.cached_items(), expected);
    }
    // Повторная вставка того же номера, как у второго из двух потоков.
    let file = open_with(&pdf, Limits::default());
    let parsed = get(&file, 5, 0);
    file.cache
        .lock()
        .unwrap()
        .insert(ObjId::new(5, 0), Ok(parsed), 4, 100);
    assert_eq!(file.cached_items(), expected);
}

/// `Parsed::items` — вес, который берёт кеш `get` (бриф S1-12, п. 11): прирост
/// `cached_items` после первого чтения равен весу; у значения без элементов — 1.
#[test]
fn parsed_items_is_the_cache_weight() {
    let pdf = arrays(3);
    let file = open_with(&pdf, Limits::default());
    for number in [5, 6, 1, 3] {
        let before = file.cached_items();
        let parsed = get(&file, number, 0);
        assert_eq!(
            parsed.items,
            file.cached_items() - before,
            "объект {number}"
        );
        assert!(parsed.items >= 1);
    }
    // Повторное чтение из кеша отдаёт тот же вес.
    let again = get(&file, 5, 0);
    assert_eq!(again.items, 4);
    // Без кеша вес тот же: он не зависит от кеша.
    let uncached = open_with(
        &pdf,
        Limits {
            cache_items: 0,
            ..Limits::default()
        },
    );
    for number in [5, 6, 1, 3] {
        assert_eq!(
            get(&uncached, number, 0).items,
            get(&file, number, 0).items,
            "объект {number}"
        );
    }
}

/// Счёт разборов `get` (бриф S1-32, Р4): промах — разбор, попадание в кеш — нет; без
/// кеша — разбор на каждое чтение живого объекта; отсутствующий объект — не разбор.
/// Сумма растёт на `Parsed::items` разобранного. `open_items` по умолчанию —
/// 16 000 000 = 4 × `cache_items` (бриф S1-32, Р2, В1).
#[test]
fn parse_count_counts_parses_not_reads() {
    let limits = Limits::default();
    assert_eq!(limits.open_items, 16_000_000);
    assert_eq!(limits.open_items, 4 * limits.cache_items);
    let pdf = arrays(3);
    let absent = ObjId::new(100, 0);

    let cached = open_with(&pdf, limits);
    let (count, items) = (cached.parse_count(), cached.parsed_items());
    let five = get(&cached, 5, 0);
    assert_eq!(cached.parse_count(), count + 1);
    assert_eq!(cached.parsed_items(), items + five.items);
    get(&cached, 5, 0);
    assert_eq!(cached.parse_count(), count + 1, "попадание в кеш");
    assert_eq!(cached.get(absent).unwrap(), None);
    assert_eq!(cached.parse_count(), count + 1, "отсутствующий");

    let uncached = open_with(
        &pdf,
        Limits {
            cache_items: 0,
            ..limits
        },
    );
    let (count, items) = (uncached.parse_count(), uncached.parsed_items());
    let mut weight = 0;
    for number in [5, 6, 5, 1, 5] {
        weight += get(&uncached, number, 0).items;
    }
    assert_eq!(uncached.parse_count(), count + 5);
    assert_eq!(uncached.parsed_items(), items + weight);
    assert_eq!(uncached.get(absent).unwrap(), None);
    assert_eq!(uncached.parse_count(), count + 5, "отсутствующий");
}

/// Имена значения делят байты с клонами: копия общего имени не множится.
#[test]
fn name_clones_share_bytes() {
    let long = "N".repeat(10_000);
    let pdf = flat(
        "1.7",
        &[
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>".as_slice()),
            (2, 0, b"<< /Type /Pages /Kids [] /Count 0 >>".as_slice()),
            (3, 0, format!("<< /{long} 1 >>").as_bytes()),
        ],
    );
    let file = open_with(&pdf, Limits::default());
    let parsed = get(&file, 3, 0);
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        panic!("не словарь")
    };
    let (name, _) = dict.iter().next().unwrap();
    let copy = name.clone();
    assert!(copy.shares(name));
    assert_eq!(copy.as_bytes().len(), 10_000);
    assert!(!Name::new(long.as_bytes()).shares(name));
}

/// Предиктор через `File::decode` (бриф S1-17, Р4): у последнего звена — строки;
/// у звена не последним — `Unsupported`; дробная запись — предупреждение.
#[test]
fn decode_applies_predictor_of_last_link() {
    // PNG, Columns 2: строки [1 2] и [3 4] тегами 0 и 2 (Up: 3−1, 4−2).
    let png = [0u8, 1, 2, 2, 2, 2];
    let (out, decoded) = decode_with(
        "/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 2 >>",
        &zlib(&png),
        &[],
    )
    .unwrap();
    assert_eq!(out, [1, 2, 3, 4]);
    assert!(decoded.warnings.is_empty());
    let (out, decoded) = decode_with(
        "/Filter /FlateDecode /DecodeParms << /Predictor 12.0 /Columns 2 >>",
        &zlib(&png),
        &[],
    )
    .unwrap();
    assert_eq!(out, [1, 2, 3, 4]);
    assert_eq!(decoded.warnings[0].code, "pdf.predictor_real");
    let error = decode_with(
        "/Filter [/FlateDecode /FlateDecode] /DecodeParms [<< /Predictor 12 >> null]",
        &zlib(&zlib(&png)),
        &[],
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
}

/// Ключи предиктора без `/Predictor` (или при `/Predictor 1`) не читаются: Flate-серое
/// 4×1 с `<</Columns 1.5>>` или `<</Colors /Foo>>` — пиксели 00 40 80 C0, как у gs 10.08.0
/// без сообщений (ревью диффа части 1 S1-17, п. 5; `method/m_dict.py … m9b`). С
/// `/Predictor 12` те же ключи — ошибка.
#[test]
fn predictor_keys_are_read_only_with_a_predictor() {
    let pixels = [0x00u8, 0x40, 0x80, 0xC0];
    for parms in ["<< /Columns 1.5 >>", "<< /Colors /Foo >>"] {
        for predictor in ["", " /Predictor 1"] {
            let parms = parms.replace(" >>", &format!("{predictor} >>"));
            let entries = format!("/Filter /FlateDecode /DecodeParms {parms}");
            let (out, decoded) = decode_with(&entries, &zlib(&pixels), &[]).unwrap();
            assert_eq!(out, pixels, "{entries}");
            assert!(decoded.warnings.is_empty(), "{entries}");
        }
        let entries = format!(
            "/Filter /FlateDecode /DecodeParms {}",
            parms.replace(" >>", " /Predictor 12 >>")
        );
        let error = decode_with(&entries, &zlib(&pixels), &[]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{entries}");
    }
}
