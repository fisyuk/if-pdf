//! Разбор CMap и деление строки (бриф S1-41, Р1, Р2, Р13; замеры gs — `measurements.md`,
//! «Шаг 2.1»).
use std::collections::BTreeSet;

use super::*;

/// Тело CMap-потока вокруг записей `text`.
fn body(text: &str) -> Vec<u8> {
    format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def\n\
         /CMapName /T def\n{text}\nendcmap\nCMapName currentdict /CMap defineresource pop\n\
         end\nend\n"
    )
    .into_bytes()
}

fn hex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| (b as char).to_digit(16).unwrap() as u8)
        .collect();
    digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect()
}

fn cids(cmap: &CMap, s: &str) -> Vec<u32> {
    split(cmap, &hex(s))
        .into_iter()
        .map(|(cid, _)| cid)
        .collect()
}

fn kinds(cmap: &CMap, s: &str) -> Vec<Kind> {
    let bytes = hex(s);
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let d = cmap.decode(&bytes[at..]);
        out.push(d.kind);
        at += d.len;
    }
    out
}

const MIXED: &str = "2 begincodespacerange <00> <7F> <8040> <9FFC> endcodespacerange\n\
                     3 begincidrange <00> <7F> 1 <8040> <80FC> 200 <8140> <81FC> 400 endcidrange";
const BYTE: &str = "1 begincodespacerange <00> <FF> endcodespacerange\n";

fn stream(text: &str) -> CMap {
    load_stream(&body(text)).unwrap()
}

/// Все коды с записью (свои и основы) по возрастанию (длина, код).
fn codes(cmap: &CMap, out: &mut BTreeSet<(usize, u64)>) {
    for table in [&cmap.cids, &cmap.notdefs] {
        for &(first, last, _) in &table.pieces {
            let len = (first >> 64) as usize;
            for code in (first as u64)..=(last as u64) {
                out.insert((len, code));
            }
        }
        assert!(table.wide.is_empty());
    }
    if let Some(base) = &cmap.base {
        codes(base, out);
    }
}

/// А1: каждая из 141 CMap блоба разбирается; коды с записью и их CID — как у скрипта
/// `method/cmapcount.py` (число и свёртка FNV-1a).
#[test]
fn predefined_match_script() {
    let want = include_str!("counts.tsv");
    let mut seen = 0;
    for line in want.lines() {
        let mut parts = line.split('\t');
        let (name, count, hash) = (
            parts.next().unwrap(),
            parts.next().unwrap().parse::<usize>().unwrap(),
            u64::from_str_radix(parts.next().unwrap(), 16).unwrap(),
        );
        let cmap = load_predefined(name)
            .unwrap_or_else(|| panic!("{name}: нет в блобе"))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut all = BTreeSet::new();
        codes(&cmap, &mut all);
        let mut h: u64 = 0xcbf29ce484222325;
        for &(len, code) in &all {
            let bytes = &code.to_be_bytes()[8 - len..];
            let (cid, used) = cmap
                .lookup(bytes)
                .unwrap_or_else(|| panic!("{name}: {code:x} без записи"));
            assert_eq!(used, len, "{name}: {code:x}");
            let text: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            for b in format!("{text}:{cid}\n").bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
            }
        }
        assert_eq!(all.len(), count, "{name}: число кодов");
        assert_eq!(h, hash, "{name}: свёртка");
        assert!(cmap.notes.is_empty(), "{name}: {:?}", cmap.notes);
        seen += 1;
    }
    assert_eq!(seen, 141);
    assert_eq!(index().count(), 141);
}

/// `-V` — `/WMode 1` своего тела; основа `usecmap` (`-H`) — общая с `-H`.
#[test]
fn vertical_and_base_shared() {
    let h = load_predefined("90ms-RKSJ-H").unwrap().unwrap();
    let v = load_predefined("90ms-RKSJ-V").unwrap().unwrap();
    assert_eq!((h.wmode, v.wmode), (0, 1));
    assert!(Arc::ptr_eq(v.base.as_ref().unwrap(), &h));
    assert!(load_predefined("UniAKR-UTF16-H").is_none());
    // `Identity-H`/`-V` — встроенные (ревью диффа посадки 2, Ж1): CID = код, `-V` — WMode 1.
    let ih = load_predefined("Identity-H").unwrap().unwrap();
    let iv = load_predefined("Identity-V").unwrap().unwrap();
    assert_eq!((ih.wmode, iv.wmode), (0, 1));
    assert_eq!(cids(&ih, "0000 0102 FFFF 41"), [0, 0x102, 0xFFFF, 0]);
}

/// Деление по §9.7.6.2–9.7.6.3 там, где gs делит так же (замер 2.1).
#[test]
fn division_as_gs() {
    let m = stream(MIXED);
    assert_eq!(cids(&m, "41 8041 42 8150"), [66, 201, 67, 416]);
    assert_eq!(cids(&m, "41 80"), [66, 0]);
    assert_eq!(kinds(&m, "41 80"), [Kind::Mapped, Kind::Partial]);
    let a = stream(
        "2 begincodespacerange <8140> <81FE> <A1A1A1> <A1FEFE> endcodespacerange\n\
         2 begincidrange <8140> <81FE> 100 <A1A1A1> <A1A1FE> 1000 endcidrange",
    );
    assert_eq!(cids(&a, "FFFF 8141"), [0, 101]);
    let b = stream(
        "2 begincodespacerange <8140> <817E> <8180A1> <81FEFE> endcodespacerange\n\
         2 begincidrange <8140> <817E> 100 <8180A1> <8180FE> 2000 endcidrange",
    );
    assert_eq!(cids(&b, "818041 8141 8142"), [0, 101, 102]);
    let t = stream(
        "1 begincodespacerange <A1A1A1> <A1FEFE> endcodespacerange\n\
         1 begincidrange <A1A1A1> <A1A1FE> 1000 endcidrange",
    );
    assert_eq!(cids(&t, "A1A1A2 A1A1"), [1001, 0]);
    let n = stream(&format!(
        "{BYTE}1 beginnotdefrange <00> <1F> 5 endnotdefrange\n\
         1 begincidrange <20> <7E> 10 endcidrange"
    ));
    assert_eq!(cids(&n, "05 41 80"), [5, 43, 0]);
    assert_eq!(
        kinds(&n, "05 41 80"),
        [Kind::Notdef, Kind::Mapped, Kind::Unmapped]
    );
    let f = stream(
        "2 begincodespacerange <00> <7F> <8140> <81FE> endcodespacerange\n\
         1 begincidrange <00> <7F> 1 endcidrange\n\
         1 beginnotdefrange <8100> <81FF> 9 endnotdefrange",
    );
    assert_eq!(cids(&f, "8130 41"), [9, 66]);
    assert_eq!(cids(&f, "8140 41"), [9, 66]);
}

/// Неверные и неотображённые коды — по стандарту (gs делит иначе, замер 2.1).
#[test]
fn division_by_standard() {
    let tie = stream(
        "2 begincodespacerange <8140> <817E> <81A0A1> <81FEFE> endcodespacerange\n\
         2 begincidrange <8140> <817E> 100 <81A0A1> <81A0FE> 2000 endcidrange",
    );
    // §9.7.6.3 б): равные частичные — самое короткое пространство (gs: 0, 0).
    assert_eq!(cids(&tie, "8130 8141"), [0, 101]);
    let space = stream(
        "2 begincodespacerange <00> <7F> <8040> <81A0> endcodespacerange\n\
         1 begincidrange <00> <7F> 1 endcidrange\n1 begincidchar <80B0> 500 endcidchar",
    );
    // Побайтно 80B0 вне <8040>…<81A0> (gs по записи — 500).
    assert_eq!(cids(&space, "80B0 41"), [0, 66]);
    assert_eq!(kinds(&space, "80B0 41"), [Kind::Invalid, Kind::Mapped]);
    let gbk = stream(
        "3 begincodespacerange <00> <7F> <81308130> <8139FE39> <8140> <81FE> endcodespacerange\n\
         1 begincidrange <00> <7F> 1 endcidrange",
    );
    // Верный 4-байтовый без записи — один код (gs — по байту).
    assert_eq!(cids(&gbk, "81308130 41"), [0, 66]);
    assert_eq!(kinds(&gbk, "81308130 41"), [Kind::Unmapped, Kind::Mapped]);
}

/// Где стандарт молчит — как gs: поздняя запись, прямоугольник, отброшенные записи.
#[test]
fn records_as_gs() {
    let late = stream(&format!(
        "{BYTE}2 begincidrange <20> <7E> 10 <41> <45> 500 endcidrange"
    ));
    assert_eq!(cids(&late, "41 42 46"), [500, 501, 48]);
    let early = stream(&format!(
        "{BYTE}2 begincidrange <41> <45> 500 <20> <7E> 10 endcidrange"
    ));
    assert_eq!(cids(&early, "41 42 46"), [43, 44, 48]);
    let ch = stream(&format!(
        "{BYTE}1 begincidrange <20> <7E> 10 endcidrange\n1 begincidchar <41> 900 endcidchar"
    ));
    assert_eq!(cids(&ch, "41 42"), [900, 44]);
    let rect = stream(
        "1 begincodespacerange <8140> <82FE> endcodespacerange\n\
         1 begincidrange <8140> <8250> 1000 endcidrange",
    );
    assert_eq!(
        cids(&rect, "8145 8245 81A0 8260 8150 8250"),
        [1005, 1022, 0, 0, 1016, 1033]
    );
    let wide = stream(
        "1 begincodespacerange <8140> <82FE> endcodespacerange\n\
         1 begincidrange <8140> <82FE> 1000 endcidrange",
    );
    assert_eq!(cids(&wide, "8141 8241 81FE"), [1001, 1192, 1190]);
    let cross = stream(
        "1 begincodespacerange <8140> <82FE> endcodespacerange\n\
         1 begincidrange <81F0> <8250> 1000 endcidrange",
    );
    assert_eq!(cids(&cross, "81F5 81FE 8241 8250"), [0, 0, 0, 0]);
    assert_eq!(cross.notes, ["CMap entries dropped (lo > hi): 1"]);
    let lohi = stream(&format!(
        "{BYTE}2 begincidrange <50> <40> 100 <20> <7E> 10 endcidrange"
    ));
    assert_eq!(cids(&lohi, "45 50 51"), [47, 58, 59]);
    let lens = stream(&format!(
        "{BYTE}2 begincidrange <20> <007E> 10 <41> <45> 500 endcidrange"
    ));
    assert_eq!(cids(&lens, "21 41"), [0, 500]);
    let five = stream(
        "2 begincodespacerange <00> <7F> <8000000000> <80FFFFFFFF> endcodespacerange\n\
         2 begincidrange <00> <7F> 1 <8000000041> <8000000045> 300 endcidrange",
    );
    assert_eq!(cids(&five, "41 8000000041 42"), [66, 300, 67]);
    assert_eq!(five.notes.len(), 1);
    let nine = stream(
        "2 begincodespacerange <00> <7F> <800000000000000000> <80FFFFFFFFFFFFFFFF> \
         endcodespacerange\n1 begincidrange <00> <7F> 1 endcidrange",
    );
    assert_eq!(
        nine.notes,
        ["CMap entries dropped (code longer than 8 bytes): 1"]
    );
    // Прямоугольник шире 256 строк — перебором.
    let big = stream(
        "1 begincodespacerange <000000> <FFFFFF> endcodespacerange\n\
         1 begincidrange <000000> <FFFFFF> 0 endcidrange",
    );
    assert_eq!(big.cids.wide.len(), 1);
    assert_eq!(cids(&big, "000102 FFFFFF"), [258, 0xFF_FFFF]);
    // 8-байтовый прямоугольник: номер кода + CID за `u64` — CID 0, не переполнение
    // (ревью диффа посадки 2, С1).
    let eight = stream(
        "1 begincodespacerange <0000000000000000> <FFFFFFFFFFFFFFFF> endcodespacerange\n\
         1 begincidrange <0000000000000000> <FFFFFFFFFFFFFFFF> 1 endcidrange",
    );
    assert_eq!(split(&eight, &hex("FFFFFFFFFFFFFFFF")), [(0, 8)]);
}

/// Предел «широких» прямоугольников — на всю цепочку основ: поиск кода идёт по цепочке
/// (ревью диффа посадки 2, М1).
#[test]
fn wide_limit_on_chain() {
    let wide = |from: u32, count: u32| {
        let mut text =
            String::from("1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange\n");
        for k in from..from + count {
            text.push_str(&format!(
                "1 begincidrange <00{k:02X}0000> <FF{k:02X}FFFF> {k} endcidrange\n"
            ));
        }
        body(&text)
    };
    let base = Arc::new(assemble(parse(&wide(0, 40)).unwrap(), None).unwrap());
    assert_eq!(base.cids.wide.len(), 40);
    assert!(assemble(parse(&wide(40, 24)).unwrap(), Some(base.clone())).is_ok());
    assert!(assemble(parse(&wide(40, 25)).unwrap(), Some(base)).is_err());
}

/// `usecmap` тела и битые потоки (Р5): оператор пропускается, обрыв и пустое пространство —
/// ошибка.
#[test]
fn base_and_broken() {
    let rk = load_predefined("90ms-RKSJ-H").unwrap().unwrap();
    let (a, _) = rk.lookup(&[0x41]).unwrap();
    let (b, _) = rk.lookup(&[0x82, 0x4f]).unwrap();
    let own = stream("/90ms-RKSJ-H usecmap\n1 begincidrange <8140> <8140> 3000 endcidrange");
    assert_eq!(cids(&own, "41 824F 8140"), [a, b, 3000]);
    assert_eq!((a, b), (264, 780));
    let op = stream(&format!(
        "{BYTE}foo bar\n1 begincidrange <00> <FF> 1 endcidrange"
    ));
    assert_eq!(cids(&op, "41 42"), [66, 67]);
    let trunc = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
                  1 begincodespacerange <00> <FF> endcodespacerange\n1 begincidrange <00> <7F> 1";
    assert!(load_stream(trunc).is_err());
    assert!(load_stream(b"\x00\x01garbage(((<<").is_err());
    assert!(load_stream(&body("1 begincidrange <00> <FF> 1 endcidrange")).is_err());
    assert!(load_stream(&body("/NoSuch-H usecmap")).is_err());
    assert_eq!(stream(&format!("{BYTE}/WMode 1 def")).wmode, 1);
}

/// Битый блоб — ошибка, не паника; длина — ровно по индексу.
#[test]
fn broken_blob() {
    let total = index().map(|(_, at, len, _)| at + len).max().unwrap();
    assert_eq!(blob().unwrap().len(), total);
    let mut bad = compressed().to_vec();
    let mid = bad.len() / 2;
    for b in &mut bad[mid..mid + 64] {
        *b ^= 0x5a;
    }
    assert!(unpack(&bad, total).is_err());
    assert!(unpack(&compressed()[..1000], total).is_err());
    assert!(unpack(compressed(), total - 1).is_err());
}

/// А6: откат «частичное совпадение §9.7.6.3 б) снято» проваливает свои случаи деления.
#[test]
fn rollback_partial() {
    let cases: Vec<(&str, &str, Vec<u32>)> = vec![
        (MIXED, "41 8041 42 8150", vec![66, 201, 67, 416]),
        (MIXED, "41 80", vec![66, 0]),
        (
            "2 begincodespacerange <8140> <81FE> <A1A1A1> <A1FEFE> endcodespacerange\n\
             2 begincidrange <8140> <81FE> 100 <A1A1A1> <A1A1FE> 1000 endcidrange",
            "FFFF 8141",
            vec![0, 101],
        ),
        (
            "2 begincodespacerange <8140> <817E> <8180A1> <81FEFE> endcodespacerange\n\
             2 begincidrange <8140> <817E> 100 <8180A1> <8180FE> 2000 endcidrange",
            "818041 8141 8142",
            vec![0, 101, 102],
        ),
        (
            "2 begincodespacerange <8140> <817E> <81A0A1> <81FEFE> endcodespacerange\n\
             2 begincidrange <8140> <817E> 100 <81A0A1> <81A0FE> 2000 endcidrange",
            "8130 8141",
            vec![0, 101],
        ),
        (
            "3 begincodespacerange <00> <7F> <81308130> <8139FE39> <8140> <81FE> \
             endcodespacerange\n1 begincidrange <00> <7F> 1 endcidrange",
            "81308130 41",
            vec![0, 66],
        ),
        (
            "2 begincodespacerange <00> <7F> <8140> <81FE> endcodespacerange\n\
             1 begincidrange <00> <7F> 1 endcidrange\n\
             1 beginnotdefrange <8100> <81FF> 9 endnotdefrange",
            "8130 41",
            vec![9, 66],
        ),
    ];
    let mut failed = 0;
    for (records, string, want) in &cases {
        let cmap = stream(records);
        assert_eq!(&cids(&cmap, string), want, "{string}");
        let bytes = hex(string);
        let mut got = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let d = cmap.decode_with(&bytes[at..], false);
            got.push(d.cid);
            at += d.len;
        }
        failed += usize::from(&got != want);
    }
    assert_eq!(failed, 2, "откат проваливает свои случаи");
}
