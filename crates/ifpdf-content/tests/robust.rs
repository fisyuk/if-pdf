//! A4: устойчивость (решение 14). На любом входе — `Ok` или `Err`, без паники; у `Ok`
//! каждый `enter` закрыт `leave`.
//!
//! Catches: a panic or an unbalanced `enter`/`leave` of the interpreter on hostile content;
//! axes: token kind — the lexer and operator paths, fixed seeds — the same inputs each run.
mod common;

use common::cases;
use common::*;
use ifpdf_content::{Interpreter, NoSink, Options};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, Limits};

/// Зерно генераторов: тест повторяем.
const SEED: u64 = 0x5112_c0de_2026_1128;

/// xorshift64*: псевдослучайные числа без зависимостей.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Байты замены.
const REPLACEMENTS: [u8; 6] = [0x00, b'(', b'[', b'<', b'9', b'/'];

/// Прогон страниц файла (всех или первой): открытие и прогон могут отказать, но не
/// упасть.
fn exercise(bytes: &[u8], first_only: bool) {
    let Ok(doc) = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()) else {
        return;
    };
    let Ok(read) = Interpreter::new(&doc, Options::default()) else {
        return;
    };
    let interpreter = read.value;
    let last = if first_only { 1 } else { doc.page_count() };
    for number in 1..=last {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let mut sink = Recorder {
            quiet: true,
            ..Recorder::default()
        };
        if interpreter.run(&page, &mut sink).is_ok() {
            assert_eq!(sink.depth, 0, "enter без leave");
        }
        let _ = interpreter.inks(&page);
    }
}

/// Данные потока объекта `object` в файле нашего построителя.
fn stream_range(bytes: &[u8], object: u32) -> Option<std::ops::Range<usize>> {
    let head = format!("{object} 0 obj\n");
    let start = find(bytes, head.as_bytes())?;
    let length_at = start + find(&bytes[start..], b"/Length ")? + 8;
    let digits: String = bytes[length_at..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .map(|&byte| byte as char)
        .collect();
    let length: usize = digits.parse().ok()?;
    let data = start + find(&bytes[start..], b"stream\n")? + 7;
    Some(data..data + length)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len())
        .position(|window| window == needle)
}

/// Позиции замены по всем диапазонам файла: все, если их не больше 10 000, иначе
/// 10 000 по зерну.
fn positions(ranges: &[std::ops::Range<usize>], rng: &mut Rng) -> Vec<usize> {
    let all: usize = ranges.iter().map(|range| range.len()).sum();
    let pick = |mut index: usize| {
        for range in ranges {
            if index < range.len() {
                return range.start + index;
            }
            index -= range.len();
        }
        0
    };
    if all <= 10_000 {
        return (0..all).map(pick).collect();
    }
    (0..10_000).map(|_| pick(rng.below(all))).collect()
}

/// Замены байта в данных `ranges`: каждая позиция — каждым из шести байтов.
fn mutate(
    bytes: &[u8],
    ranges: &[std::ops::Range<usize>],
    rng: &mut Rng,
    first_only: bool,
) -> usize {
    let mut runs = 0;
    let mut copy = bytes.to_vec();
    for position in positions(ranges, rng) {
        let original = copy[position];
        for replacement in REPLACEMENTS {
            copy[position] = replacement;
            exercise(&copy, first_only);
            runs += 1;
        }
        copy[position] = original;
    }
    runs
}

/// Пять файлов синтетики из таблиц: текст Type 3, формы и паттерны, встроенное
/// изображение, DeviceN с `/Colorants`, marked content с аннотацией.
#[test]
fn byte_replacements_in_synthetic_content() {
    let names = [
        "t3_d0",
        "pattern_unc_colorop",
        "inline_ok",
        "v1",
        "t7c_unclosed_bdc_cs_annotation",
    ];
    let all = cases::all();
    let mut rng = Rng(SEED);
    let mut runs = 0;
    for name in names {
        let case = all
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("строка {name}"));
        let range = stream_range(&case.bytes, 4).expect("поток содержимого");
        runs += mutate(&case.bytes, &[range], &mut rng, false);
    }
    assert!(runs > 0);
}

/// Число после ключа `key` в последнем трейлере.
fn trailer_number(bytes: &[u8], key: &[u8]) -> Option<(u64, Option<u64>)> {
    let trailer = bytes.windows(7).rposition(|window| window == b"trailer")?;
    let at = trailer + find(&bytes[trailer..], key)? + key.len();
    let text = String::from_utf8_lossy(&bytes[at..(at + 32).min(bytes.len())]).into_owned();
    let mut words = text.split_whitespace();
    let first = words.next()?.trim_end_matches(">>").parse().ok()?;
    let second = words.next().and_then(|word| word.parse().ok());
    Some((first, second))
}

/// `prod-3`: части содержимого сжаты LZW. Инкрементное обновление кладёт их без фильтра
/// (те же номера объектов), замены — в этих данных.
#[test]
#[ignore]
fn byte_replacements_in_prod3() {
    let path = main_checkout().join("corpus-private/prod/prod-3.pdf");
    let Ok(original) = std::fs::read(&path) else {
        eprintln!("byte_replacements_in_prod3: пропуск — нет файла");
        return;
    };
    let doc = Document::open(Bytes::from(original.clone()), &Limits::default()).expect("открытие");
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let parts = page.contents().expect("содержимое").value;
    let mut bytes = original.clone();
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    let mut entries = Vec::new();
    let mut ranges = Vec::new();
    for part in &parts {
        let id = part.id().expect("часть — косвенный объект");
        let stream = part.stream().expect("поток");
        let mut data = Vec::new();
        let mut work = Work::new(usize::MAX);
        doc.decode(stream, usize::MAX, &mut work, |block| {
            data.extend_from_slice(block)
        })
        .expect("распаковка");
        entries.push((id, bytes.len()));
        bytes.extend_from_slice(
            format!(
                "{} {} obj\n<</Length {}>>stream\n",
                id.num,
                id.r#gen,
                data.len()
            )
            .as_bytes(),
        );
        ranges.push(bytes.len()..bytes.len() + data.len());
        bytes.extend_from_slice(&data);
        bytes.extend_from_slice(b"\nendstream\nendobj\n");
    }
    let size = trailer_number(&original, b"/Size").expect("/Size").0;
    let root = trailer_number(&original, b"/Root").expect("/Root");
    let start = original
        .windows(9)
        .rposition(|w| w == b"startxref")
        .expect("startxref");
    let prev: u64 = String::from_utf8_lossy(&original[start + 9..])
        .split_whitespace()
        .next()
        .and_then(|word| word.parse().ok())
        .expect("смещение xref");
    let xref = bytes.len();
    bytes.extend_from_slice(b"xref\n");
    for (id, offset) in &entries {
        bytes.extend_from_slice(
            format!("{} 1\n{offset:010} {:05} n\r\n", id.num, id.r#gen).as_bytes(),
        );
    }
    bytes.extend_from_slice(
        format!(
            "trailer\n<</Size {size} /Root {} {} R /Prev {prev}>>\nstartxref\n{xref}\n%%EOF\n",
            root.0,
            root.1.unwrap_or(0)
        )
        .as_bytes(),
    );
    // Обновлённый файл без замен читается так же, как исходный.
    let base = Document::open(Bytes::from(bytes.clone()), &Limits::default()).expect("обновление");
    assert_eq!(base.page_count(), doc.page_count());
    let mut rng = Rng(SEED);
    let runs = mutate(&bytes, &ranges, &mut rng, true);
    eprintln!(
        "byte_replacements_in_prod3: частей {}, прогонов {runs}",
        parts.len()
    );
    assert!(runs > 0);
}

/// Операторы табл. A.1.
const OPERATORS: [&str; 73] = [
    "b", "B", "b*", "B*", "BDC", "BI", "BMC", "BT", "BX", "c", "cm", "CS", "cs", "d", "d0", "d1",
    "Do", "DP", "EI", "EMC", "ET", "EX", "f", "F", "f*", "G", "g", "gs", "h", "i", "ID", "j", "J",
    "K", "k", "l", "m", "M", "MP", "n", "q", "Q", "re", "RG", "rg", "ri", "s", "S", "SC", "sc",
    "SCN", "scn", "sh", "T*", "Tc", "Td", "TD", "Tf", "Tj", "TJ", "TL", "Tm", "Tr", "Ts", "Tw",
    "Tz", "v", "w", "W", "W*", "y", "'", "\"",
];

/// Ресурсы, чьи имена встречаются в случайных потоках.
fn rich_page(content: &[u8]) -> Vec<u8> {
    let a = sep("SpotA", "0 1 0 0");
    let resources = [
        b"<</ColorSpace <</CSA ".as_slice(),
        &a,
        b" /PCS [/Pattern /DeviceGray]>> /Font <</F 14 0 R /H <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /XObject <</Fm1 10 0 R /Im1 11 0 R>> /Pattern <</P1 12 0 R>> /ExtGState <</G1 <</CA 0.5 /SMask <</S /Luminosity /G 10 0 R>>>>>> /Shading <</Sh1 <</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>>> /Properties <</oc1 20 0 R>>>>",
    ]
    .concat();
    Page::new(content, &resources)
        .obj(10, &form(b"0 g 0 0 1 1 re f /Fm1 Do", Some(b"<<>>"), b""))
        .obj(
            11,
            &stream(
                b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x80",
            ),
        )
        .obj(
            12,
            &stream(
                b"/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <</Pattern <</P1 12 0 R>>>>",
                b"/Pattern cs /P1 scn 0 0 5 5 re f",
            ),
        )
        .obj(
            14,
            b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <<>>>>",
        )
        .obj(15, &stream(b"", b"1000 0 d0 0 0 1 1 re f (A) Tj"))
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .page_extra(b" /Annots [16 0 R]")
        .obj(
            16,
            b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP <</N 10 0 R>>>>",
        )
        .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
        .bytes()
}

/// Случайная лексема: число, имя, строка, массив, словарь, оператор или мусор.
fn token(rng: &mut Rng, out: &mut Vec<u8>) {
    const NAMES: [&str; 14] = [
        "/CSA", "/PCS", "/F", "/H", "/Fm1", "/Im1", "/P1", "/G1", "/Sh1", "/oc1", "/OC",
        "/Pattern", "/DeviceN", "/X",
    ];
    match rng.below(12) {
        0..=2 => out.extend_from_slice(format!("{}", (rng.next() % 2001) as i64 - 1000).as_bytes()),
        3 => out.extend_from_slice(format!("{}.{}", rng.below(100), rng.below(1000)).as_bytes()),
        4 => out.extend_from_slice(NAMES[rng.below(NAMES.len())].as_bytes()),
        5 => out.extend_from_slice(b"(A\\)B)"),
        6 => out.extend_from_slice(b"<4142>"),
        7 => out.extend_from_slice(b"[(A) -500 (A)]"),
        8 => out.extend_from_slice(b"<</MCID 0>>"),
        9 => out.extend_from_slice(match rng.below(6) {
            0 => b"[".as_slice(),
            1 => b"]",
            2 => b"<<",
            3 => b">>",
            4 => b"(",
            _ => b"%c\n",
        }),
        10 => out.extend_from_slice(b"BI /W 1 /H 1 /BPC 8 /CS /G ID \x80 EI"),
        _ => out.extend_from_slice(OPERATORS[rng.below(OPERATORS.len())].as_bytes()),
    }
    out.push(b' ');
}

/// 100 000 случайных потоков из лексем и операторов.
///
/// Count (S1-81-P5, step 4): the seed is fixed, so every run feeds the same streams and a
/// repeat after the first green run catches nothing new; a debug run takes the first 10 000
/// of the sequence, a release run all 100 000.
#[test]
fn random_token_streams() {
    let mut rng = Rng(SEED ^ 0xa4);
    let streams = if cfg!(debug_assertions) {
        10_000
    } else {
        100_000
    };
    for _ in 0..streams {
        let count = 1 + rng.below(40);
        let mut content = Vec::new();
        for _ in 0..count {
            token(&mut rng, &mut content);
        }
        let bytes = rich_page(&content);
        let doc = open(&bytes);
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("интерпретатор")
            .value;
        let page = doc.page(1).expect("страница 1").expect("страница");
        let mut sink = Recorder {
            quiet: true,
            ..Recorder::default()
        };
        if interpreter.run(&page, &mut sink).is_ok() {
            assert_eq!(
                sink.depth,
                0,
                "enter без leave: {}",
                String::from_utf8_lossy(&content)
            );
        }
        let _ = interpreter.inks(&page);
        let _ = interpreter.run(&page, &mut NoSink);
    }
}

/// Все операторы табл. A.1 с неверными операндами и без них, внутри и вне `BT`.
#[test]
fn all_operators_with_wrong_operands() {
    let mut content = Vec::new();
    for wrong in ["", "/X (s) [1] <<>> ", "1 2 3 4 5 6 7 8 9 ", "true null "] {
        for inside in [false, true] {
            if inside {
                content.extend_from_slice(b"BT ");
            }
            for operator in OPERATORS {
                content.extend_from_slice(wrong.as_bytes());
                content.extend_from_slice(operator.as_bytes());
                content.push(b'\n');
            }
            if inside {
                content.extend_from_slice(b"ET\n");
            }
        }
    }
    let bytes = rich_page(&content);
    exercise(&bytes, false);
    let (outcome, _) = run(&bytes);
    assert!(!outcome.repairs.is_empty(), "неверные операнды — починки");
}

/// Огромные позиции текста (ревью диффа S1-18, п. 4): начало глифа в 24.8 насыщено,
/// и сборка CTM глифа Type 3 из него не переполняется — ни при `Tm` 10³⁵, ни при
/// −10³⁵, ни при огромном масштабе. Число — вещественное: целое вне i64 не операнд.
#[test]
fn huge_text_positions() {
    let huge = "1".to_string() + &"0".repeat(35) + ".0";
    for tm in [
        format!("1 0 0 1 {huge} 10 Tm"),
        format!("1 0 0 1 -{huge} -{huge} Tm"),
        format!("{huge} 0 0 {huge} 0 0 Tm"),
        format!("1 0 0 1 10 {huge} Tm 0 -{huge} Td"),
    ] {
        let content = format!("BT /F 12 Tf {tm} (A) Tj [(A) -{huge} (A)] TJ ET");
        let bytes = rich_page(content.as_bytes());
        exercise(&bytes, true);
    }
}

/// Main checkout: the parent of `git rev-parse --path-format=absolute --git-common-dir`
/// (S1-82: the corpus is read from `<main checkout>/corpus-private`).
fn main_checkout() -> std::path::PathBuf {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("git rev-parse");
    let common = std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    common
        .parent()
        .expect("git common dir has a parent")
        .to_path_buf()
}
