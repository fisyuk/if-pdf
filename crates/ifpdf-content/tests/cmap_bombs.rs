//! Бомбы CMap-потока (бриф S1-41, Р13): перекрывающиеся несортированные диапазоны и
//! длинная строка — в пределах времени; прямоугольники и `usecmap` не разворачиваются.
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::time::{Duration, Instant};

use ifpdf_content::cmap::{MAX_RECORDS, load_stream, split};

/// Псевдослучайные числа без зависимостей (LCG, как в прочих бомбах).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }
}

fn body(records: &str) -> Vec<u8> {
    format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         1 begincodespacerange <0000> <FFFF> endcodespacerange\n{records}\nendcmap\nend\nend\n"
    )
    .into_bytes()
}

/// Пороги — замер первой версии × 3 (`measurements.md`, «Шаг 2.2»; отладочная сборка,
/// load 10): 0,51 с и 1,64 с.
/// The limits bound the CPU time of the test thread (`cpu_time`), not the wall clock, so
/// that other processes loading the machine do not count (brief S1-81-P3).
const OVERLAP_LIMIT: Duration = Duration::from_millis(1600);
const WIDE_LIMIT: Duration = Duration::from_secs(5);

/// 100 тыс. перекрывающихся несортированных диапазонов × строка в 1 млн кодов.
#[test]
fn overlapping_ranges_long_string() {
    let mut rng = Lcg(41);
    let mut records = String::with_capacity(100_000 * 24);
    for _ in 0..1000 {
        records.push_str("100 begincidrange\n");
        for _ in 0..100 {
            let high = rng.next() % 256;
            let lo = rng.next() % 256;
            let hi = (lo + rng.next() % 256).min(255);
            let cid = rng.next() % 60_000;
            records.push_str(&format!(
                "<{high:02X}{lo:02X}> <{high:02X}{hi:02X}> {cid}\n"
            ));
        }
        records.push_str("endcidrange\n");
    }
    let data = body(&records);
    let text: Vec<u8> = (0..2_000_000).map(|_| (rng.next() % 256) as u8).collect();
    let start = cpu_time::now();
    let cmap = load_stream(&data).unwrap();
    let built = cpu_time::now() - start;
    let codes = split(&cmap, &text);
    let spent = cpu_time::now() - start;
    eprintln!("разбор {built:?}, всего {spent:?}");
    assert_eq!(codes.len(), 1_000_000);
    assert!(spent < OVERLAP_LIMIT, "{spent:?}");
}

/// Прямоугольники шириной в 65 536 строк: перебором, предел — 64 штуки; больше — ошибка.
#[test]
fn wide_rectangles() {
    let mut records = String::new();
    records.push_str("1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange\n");
    for k in 0..64u32 {
        records.push_str(&format!(
            "1 begincidrange <00{k:02X}0000> <FF{k:02X}FFFF> {k} endcidrange\n"
        ));
    }
    let data = format!("begincmap\n{records}endcmap\n").into_bytes();
    let cmap = load_stream(&data).unwrap();
    let text: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8).collect();
    let (spent, codes) = cpu_time::spent(|| split(&cmap, &text));
    assert_eq!(codes.len(), 1_000_000);
    eprintln!("перебор {spent:?}");
    assert!(spent < WIDE_LIMIT, "{spent:?}");
    let more = format!(
        "begincmap\n{records}1 begincidrange <00000000> <FFFFFFFF> 9 endcidrange\nendcmap\n"
    );
    assert!(load_stream(more.as_bytes()).is_err());
}

/// Записей тела больше `MAX_RECORDS` — ошибка разбора (отказ шрифта), индекс не строится
/// (ревью диффа посадки 2, Ж2).
#[test]
fn too_many_records() {
    let n = MAX_RECORDS + 1;
    let mut records = String::with_capacity(n * 16 + 64);
    records.push_str("100 begincidchar\n");
    for k in 0..n {
        records.push_str(&format!("<{:04X}> {k}\n", k % 65_536));
    }
    records.push_str("endcidchar\n");
    let err = load_stream(&body(&records)).unwrap_err();
    assert!(err.contains("CMap entries"), "{err}");
}

/// `<00000000> <FFFFFFFF>` — одна запись, не 4 млрд кодов.
#[test]
fn whole_space_is_one_record() {
    let data = b"begincmap\n1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange\n\
                 1 begincidrange <00000000> <FFFFFFFF> 0 endcidrange\nendcmap\n";
    let cmap = load_stream(data).unwrap();
    assert_eq!(cmap.counts(), (1, 0));
    assert_eq!(split(&cmap, &[0, 0, 1, 2]), [(258, 4)]);
}

/// Первое обращение к блобу (Б3 брифа): распаковка всех 141 CMap и разбор одной — один
/// раз на процесс; второе обращение — тот же `Arc` из кеша. Время печатается
/// (`measurements.md`, «Шаг 2.5»; release: `cargo test --release -p ifpdf-content --test
/// cmap_bombs first_access -- --nocapture`).
#[test]
fn first_access() {
    use ifpdf_content::cmap::load_predefined;
    let start = Instant::now();
    let first = load_predefined("UniJIS-UTF16-H").unwrap().unwrap();
    let spent = start.elapsed();
    let start = Instant::now();
    let again = load_predefined("UniJIS-UTF16-H").unwrap().unwrap();
    let cached = start.elapsed();
    let start = Instant::now();
    let other = load_predefined("90ms-RKSJ-V").unwrap().unwrap();
    let next = start.elapsed();
    eprintln!("первое {spent:?}, из кеша {cached:?}, другая CMap {next:?}");
    assert!(std::sync::Arc::ptr_eq(&first, &again));
    assert_eq!(other.wmode(), 1);
}

/// `/ToUnicode` подстановки CID (бриф S1-41, Р7): `bfchar` и `bfrange` (строка и массив)
/// дают то же назначение кода; 1–2 байта — юникод, длиннее — нет; повтор — поздняя запись.
#[test]
fn tounicode_entries() {
    let body = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
        3 beginbfchar <0001> <0041> <0002> <41> <0003> <D83CDD00> endbfchar\n\
        2 beginbfrange <0010> <0012> <0061> <0020> <0021> [<0062> <00630064>] endbfrange\n\
        1 beginbfchar <0011> <0078> endbfchar\nendcmap\n";
    let t = ifpdf_content::cmap::load_tounicode(body).unwrap();
    assert_eq!(t.get(2, 1), Some(Some(0x41)));
    assert_eq!(t.get(2, 1), t.get(2, 2));
    assert_eq!(t.get(2, 3), Some(None));
    assert_eq!(t.get(2, 0x10), Some(Some(0x61)));
    assert_eq!(t.get(2, 0x11), Some(Some(0x78)));
    assert_eq!(t.get(2, 0x12), Some(Some(0x63)));
    assert_eq!(t.get(2, 0x20), Some(Some(0x62)));
    assert_eq!(t.get(2, 0x21), Some(None));
    assert_eq!(t.get(2, 0x13), None);
    assert_eq!(t.get(1, 1), None);
}

/// Диапазон `bfrange` шире предела записей — ошибка, а не 2³² записей (Р13).
#[test]
fn tounicode_range_bomb() {
    let body = b"begincmap 1 beginbfrange <00000000> <FFFFFFFF> <0041> endbfrange endcmap";
    assert!(ifpdf_content::cmap::load_tounicode(body).is_err());
}
