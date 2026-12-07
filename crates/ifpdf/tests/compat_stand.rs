//! Модуль стенда совместимости (бриф S1-47 П6а, «Проверки», «Стенд»): отбор выборки,
//! заголовки выхода, признак рисования. Заголовки строятся здесь по описанию формата и
//! читаются модулем обратно.

mod common;

#[path = "../examples/compat_stand/check.rs"]
mod check;

#[path = "../examples/compat_stand/k4.rs"]
mod k4;

use check::{
    DETAIL_MAX, GS_SPOTS, K11, Kind, Out, ROT_AUTO, ROT_INPUT, SPOTS, Set, Sheet, cov, detail,
    device_kind, drawing, error_line, frames, not_ready_causes, outcome, render_gap, rotation,
    select, spots_over_ten,
};

fn list(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| (*s).to_owned()).collect()
}

/// Отбор по имени — до прореживания; шаг — каждый 10-й с первого по байтам пути.
#[test]
fn selection() {
    let all = list(&["MAP.tsv", "x/b2-01.pdf", "y/A.PDF", "y/b2-01.pdf.bak"]);
    assert_eq!(select(Set::Web, &all, 1), list(&["x/b2-01.pdf", "y/A.PDF"]));
    assert_eq!(select(Set::Prod, &all, 1), list(&["x/b2-01.pdf"]));
    let names: Vec<String> = (0..25).rev().map(|i| format!("f{i:02}.pdf")).collect();
    let mut noisy = names.clone();
    noisy.extend(list(&["a.txt", "b.pdf.bak", "c/d.tsv"]));
    assert_eq!(
        select(Set::Web, &noisy, 10),
        list(&["f00.pdf", "f10.pdf", "f20.pdf"])
    );
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn jpeg(w: u16, h: u16) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xDB, 0, 3, 0];
    b.extend([0xFF, 0xC0, 0, 11, 8]);
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend([1, 1, 0x11, 0, 0xFF, 0xD9]);
    b
}

/// TIFF `MM` из IFD с тегами 256 (SHORT), 257 (LONG) по одному на кадр.
fn tiff(sizes: &[(u16, u32)]) -> Vec<u8> {
    let mut b = b"MM\0*".to_vec();
    b.extend(8u32.to_be_bytes());
    for (k, (w, h)) in sizes.iter().enumerate() {
        b.extend(2u16.to_be_bytes());
        b.extend([1, 0, 0, 3, 0, 0, 0, 1]);
        b.extend(w.to_be_bytes());
        b.extend([0, 0]);
        b.extend([1, 1, 0, 4, 0, 0, 0, 1]);
        b.extend(h.to_be_bytes());
        let next = if k + 1 < sizes.len() {
            b.len() as u32 + 4
        } else {
            0
        };
        b.extend(next.to_be_bytes());
    }
    b
}

fn pam(w: usize, h: usize) -> Vec<u8> {
    let mut b = format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n")
        .into_bytes();
    b.extend(vec![0u8; w * h * 4]);
    b
}

fn psd(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"8BPS\0\x01\0\0\0\0\0\0\0\x04".to_vec();
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend([0, 8, 0, 4]);
    b
}

#[test]
fn headers() {
    assert_eq!(frames(Kind::Png, &png(300, 7)), Some(vec![(300, 7)]));
    assert_eq!(frames(Kind::Jpeg, &jpeg(513, 2)), Some(vec![(513, 2)]));
    assert_eq!(
        frames(Kind::Tiff, &tiff(&[(72, 36), (144, 70_000)])),
        Some(vec![(72, 36), (144, 70_000)])
    );
    // `tiff64nc` (S1-78): 16 бит на канал, W × H — те же теги (бриф П6б, шаг 2).
    assert_eq!(device_kind("tiff64nc"), Some(("tif", Kind::Tiff)));
    let mut b16 = b"II*\0".to_vec();
    b16.extend(8u32.to_le_bytes());
    b16.extend(3u16.to_le_bytes());
    for (tag, typ, value) in [(256u16, 4u16, 4099u32), (257, 4, 65_537), (258, 3, 16)] {
        b16.extend(tag.to_le_bytes());
        b16.extend(typ.to_le_bytes());
        b16.extend(1u32.to_le_bytes());
        b16.extend(value.to_le_bytes());
    }
    b16.extend(0u32.to_le_bytes());
    assert_eq!(frames(Kind::Tiff, &b16), Some(vec![(4099, 65_537)]));
    // BigTIFF (подпись 43; наш `tiffsep` при 60 008 × 60 008, решение 3 координатора П6б):
    // смещения по 8 байт, запись IFD — 20 байт, W — LONG8 (тип 16), H — LONG.
    let mut big = b"II".to_vec();
    for x in [43u16, 8, 0] {
        big.extend(x.to_le_bytes());
    }
    big.extend(16u64.to_le_bytes());
    big.extend(2u64.to_le_bytes());
    for (tag, typ, value) in [(256u16, 16u16, 60_008u64), (257, 4, 70_000)] {
        big.extend(tag.to_le_bytes());
        big.extend(typ.to_le_bytes());
        big.extend(1u64.to_le_bytes());
        big.extend(value.to_le_bytes());
    }
    big.extend(0u64.to_le_bytes());
    assert_eq!(frames(Kind::Tiff, &big), Some(vec![(60_008, 70_000)]));
    big[4] = 4;
    assert_eq!(
        frames(Kind::Tiff, &big),
        None,
        "BigTIFF со смещением не 8 байт"
    );
    let mut two = pam(3, 2);
    two.extend(pam(5, 1));
    assert_eq!(frames(Kind::Pam, &two), Some(vec![(3, 2), (5, 1)]));
    assert_eq!(frames(Kind::Psd, &psd(640, 480)), Some(vec![(640, 480)]));
    // Нечитаемый выход — «не читается», без паники.
    for kind in [
        Kind::Png,
        Kind::Jpeg,
        Kind::Tiff,
        Kind::Pam,
        Kind::Psd,
        Kind::Pbm,
    ] {
        assert_eq!(frames(kind, b"junk"), None, "{kind:?}");
        assert_eq!(frames(kind, &two[..20]), None, "{kind:?}");
    }
}

/// Только `q`, `Q`, `cm` — не рисование (замер Г).
#[test]
fn drawing_flag() {
    let pdf = common::pdf(&["q 0.1 0 0 0.1 0 0 cm Q", "0 0 m 1 1 l S"]);
    assert_eq!(drawing(&pdf), Some(vec![false, true]));
    assert_eq!(drawing(b"%PDF-1.7 junk"), None);
}

/// Выход `tiffsep` страницы `page` (`o<page>.tif`): файл страницы, четыре процессные
/// пластины и плашки `S<k>` для `k` из `spots`; кадр каждого — `size`.
fn sep(page: u32, spots: std::ops::Range<usize>, size: (u32, u32)) -> Vec<Out> {
    let mut v: Vec<String> = vec![format!("o{page}.tif")];
    for ink in ["Cyan", "Magenta", "Yellow", "Black"] {
        v.push(format!("o{page}({ink}).tif"));
    }
    v.extend(spots.map(|k| format!("o{page}(S{k}).tif")));
    v.into_iter().map(|n| (n, Some(vec![size]))).collect()
}

/// «Плашки сверх 10» (решение координатора по `stop.md` П6а): gs — ровно 10 пластин плашек
/// на странице, мы — все; лишнее у нас — только пластины плашек такой страницы, общие файлы
/// равны по кадрам и W × H. Каждое нарушение условия — не этот класс.
#[test]
fn spots_over_ten_class() {
    let a = (72, 36);
    let gs = sep(1, 0..GS_SPOTS, a);
    let ours = sep(1, 0..GS_SPOTS + 3, a);
    assert!(spots_over_ten(&gs, &ours));
    // Две страницы, у обеих gs упёрся в предел.
    let two = |n: usize| [sep(1, 0..n, a), sep(2, 0..n, a)].concat();
    assert!(spots_over_ten(&two(GS_SPOTS), &two(GS_SPOTS + 1)));
    // Лишних файлов нет — не этот класс.
    assert!(!spots_over_ten(&gs, &gs));
    // У gs на странице плашек меньше 10 — gs не упирался в предел.
    let nine = sep(1, 0..GS_SPOTS - 1, a);
    assert!(!spots_over_ten(&nine, &sep(1, 0..GS_SPOTS, a)));
    // Вторая страница у gs не упёрлась в предел, лишняя пластина — на ней.
    let gs2 = [sep(1, 0..GS_SPOTS, a), sep(2, 0..3, a)].concat();
    let ours2 = [sep(1, 0..GS_SPOTS, a), sep(2, 0..4, a)].concat();
    assert!(!spots_over_ten(&gs2, &ours2));
    // Лишний файл — не пластина (страница сверх gs).
    let mut page = gs.clone();
    page.push(("o2.tif".to_owned(), Some(vec![a])));
    assert!(!spots_over_ten(&gs, &page));
    // Лишний файл — процессная пластина.
    let no_black: Vec<Out> = gs
        .iter()
        .filter(|f| f.0 != "o1(Black).tif")
        .cloned()
        .collect();
    assert!(!spots_over_ten(&no_black, &gs));
    // Общий файл другого размера.
    let mut big = ours.clone();
    big[0].1 = Some(vec![(144, 72)]);
    assert!(!spots_over_ten(&gs, &big));
    // У нас нет пластины gs — имена gs не подмножество наших.
    let lost: Vec<Out> = ours
        .iter()
        .filter(|f| f.0 != "o1(S0).tif")
        .cloned()
        .collect();
    assert!(!spots_over_ten(&gs, &lost));
}

/// Графа К11 «не готово рендера / предел» (решение координатора, `stop.md` П6а, второе):
/// только наш код 1 с `render.not_ready` или `pdf.limit` при выходе gs и коде вне колонки
/// «Ожидание»; иной код 1 остаётся «красным», код из колонки — (б).
#[test]
fn render_gap_class() {
    let none: &[&str] = &[];
    assert_eq!(
        render_gap(true, Some(1), "render.not_ready", none),
        Some("render.not_ready")
    );
    assert_eq!(
        render_gap(true, Some(1), "pdf.limit", none),
        Some("pdf.limit")
    );
    // Иной код 1 при выходе gs — «красное», не графа.
    assert_eq!(render_gap(true, Some(1), "pdf.malformed", none), None);
    assert_eq!(render_gap(true, Some(1), "render.limit", none), None);
    assert_eq!(render_gap(true, Some(1), "", none), None);
    // Код из колонки — исход (б).
    assert_eq!(
        render_gap(true, Some(1), "render.not_ready", &["render.not_ready"]),
        None
    );
    // gs не дал выхода — исход (в); наш код 0 или падение — не отказ.
    assert_eq!(render_gap(false, Some(1), "render.not_ready", none), None);
    assert_eq!(render_gap(true, Some(0), "render.not_ready", none), None);
    assert_eq!(render_gap(true, None, "pdf.limit", none), None);
}

/// Исход пары вызывающих в К11 (бриф, «Проверки», К11): падение и наш код 1 без `Error:` —
/// красное и тогда, когда gs выхода не дал; иначе без выхода gs — (в). При выходе gs код 1 —
/// (б) только с кодом колонки «Ожидание», `render.not_ready` вне колонки — графа, иной код —
/// красное; код 0 — (а), с «плашками сверх 10» — их графа, с иным расхождением — красное.
#[test]
fn k11_outcome() {
    let col: &[&str] = &["switch.unsupported"];
    let none: &[&str] = &[];
    for gave in [false, true] {
        assert_eq!(outcome(gave, None, false, "", none, None), K11::Red);
        assert_eq!(outcome(gave, Some(1), false, "", col, None), K11::Red);
    }
    assert_eq!(outcome(false, Some(0), false, "", none, None), K11::GsNone);
    assert_eq!(
        outcome(false, Some(1), false, "pdf.malformed", none, None),
        K11::GsNone
    );
    assert_eq!(outcome(false, None, true, "", none, None), K11::GsNone);
    assert_eq!(outcome(true, Some(0), false, "", none, None), K11::Same);
    assert_eq!(
        outcome(true, Some(0), false, "", none, Some(SPOTS)),
        K11::Spots
    );
    assert_eq!(
        outcome(true, Some(0), false, "", none, Some("размер")),
        K11::Red
    );
    assert_eq!(
        outcome(true, Some(1), false, "switch.unsupported", col, None),
        K11::Refused
    );
    assert_eq!(
        outcome(true, Some(1), false, "switch.unsupported", none, None),
        K11::Red
    );
    assert_eq!(
        outcome(true, Some(1), false, "render.not_ready", none, None),
        K11::Gap("render.not_ready")
    );
    assert_eq!(outcome(true, None, true, "", none, None), K11::Red);
    // Решения координатора 1 и 4 (`stop.md` П6б): отказ читателя на входе и поворот gs —
    // свои графы при выходе gs; без выхода gs — (в), в колонке — (б).
    assert_eq!(
        outcome(true, Some(1), false, "pdf.unsupported", none, None),
        K11::Reader("pdf.unsupported")
    );
    assert_eq!(
        outcome(false, Some(1), false, "pdf.unsupported", none, None),
        K11::GsNone
    );
    assert_eq!(
        outcome(
            true,
            Some(1),
            false,
            "pdf.unsupported",
            &["pdf.unsupported"],
            None
        ),
        K11::Refused
    );
    assert_eq!(
        outcome(true, Some(1), false, "pdf.malformed", none, None),
        K11::Red
    );
    for (class, graph) in [(ROT_AUTO, K11::Rotation), (ROT_INPUT, K11::RotateInput)] {
        assert_eq!(outcome(true, Some(0), false, "", none, Some(class)), graph);
    }
    assert_eq!(
        outcome(true, Some(0), false, "", none, Some("боксы")),
        K11::Red
    );
}

fn sheet(size: [f64; 2], trim: [f64; 4], rotate: u16) -> Sheet {
    let media = [0.0, 0.0, size[0], size[1]];
    Sheet {
        boxes: [media, media, media, trim, media],
        rotate,
        unit: 1.0,
    }
}

/// Класс поворота `pdfwrite` (решение координатора 4; замер `measurements.md`, П6б):
/// `/Rotate` другой при равных боксах — эвристика gs, только без `-dAutoRotatePages`; боксы
/// gs повёрнуты на `/Rotate` входа — у gs `/Rotate` 0 (с ключом) или любой (без ключа).
#[test]
fn rotation_class() {
    let one = |s: &Sheet| vec![s.clone()];
    let page = sheet([200.0, 300.0], [10.0, 20.0, 190.0, 260.0], 0);
    let turned_in = sheet([200.0, 300.0], [10.0, 20.0, 190.0, 260.0], 90);
    // Те же боксы у gs после переноса поворота 90 в страницу: W и H местами.
    let turned_gs = |r| sheet([300.0, 200.0], [40.0, 10.0, 280.0, 190.0], r);
    let auto = Sheet {
        rotate: 90,
        ..page.clone()
    };
    assert_eq!(rotation(&one(&page), &one(&page), false), None);
    assert_eq!(rotation(&one(&page), &one(&auto), false), Some(ROT_AUTO));
    assert_eq!(rotation(&one(&page), &one(&auto), true), None);
    // Наш `/Rotate` не 0 при равных боксах — наша ошибка, не класс (ревью диффа П6б, п. 2).
    assert_eq!(rotation(&one(&auto), &one(&page), false), None);
    for explicit in [false, true] {
        assert_eq!(
            rotation(&one(&turned_in), &[turned_gs(0)], explicit),
            Some(ROT_INPUT)
        );
    }
    assert_eq!(
        rotation(&one(&turned_in), &[turned_gs(270)], false),
        Some(ROT_INPUT)
    );
    assert_eq!(rotation(&one(&turned_in), &[turned_gs(270)], true), None);
    assert_eq!(
        rotation(
            &[page.clone(), turned_in.clone()],
            &[auto.clone(), turned_gs(0)],
            false
        ),
        Some(ROT_INPUT)
    );
    // Иные боксы — не поворот; разное число страниц — не поворот.
    let trim = sheet([200.0, 300.0], [0.0, 0.0, 200.0, 300.0], 0);
    assert_eq!(rotation(&one(&page), &one(&trim), false), None);
    assert_eq!(
        rotation(&one(&turned_in), &[turned_gs(0), trim], false),
        None
    );
    let unit = Sheet { unit: 2.0, ..auto };
    assert_eq!(rotation(&[page], &[unit], false), None);
}

/// Признаки `render.not_ready` по строке `Error:` нашего stderr: задачи через `; `,
/// признаки через `, `, виды в скобках (и со скобками внутри) пропускаются.
#[test]
fn not_ready_causes_parse() {
    let causes = |s: &str| {
        not_ready_causes(s).map(|v| {
            v.into_iter()
                .map(|(_, name)| name)
                .fold(Vec::<String>::new(), |mut a, n| {
                    if !a.contains(&n) {
                        a.push(n);
                    }
                    a
                })
                .join(" ")
        })
    };
    let one = "Error: render.not_ready: /x/a b.pdf: page 1: R11+ (S1-21): annotation_synth\n";
    assert_eq!(causes(one).as_deref(), Some("annotation_synth"));
    let kinds = "Warning: w: x\nError: render.not_ready: /x/a.pdf: page 2: \
        Ilya: gs_repair (изображение: DCT: поток (1) не разжат; ещё); \
        Ilya: text_unembedded, gs_repair (шрифт вне карты /ZapfDingbats)";
    assert_eq!(causes(kinds).as_deref(), Some("gs_repair text_unembedded"));
    // Без места входа и страницы (`Display` ошибки рендера).
    let bare = "Error: render.not_ready: R5+: transfer";
    assert_eq!(causes(bare).as_deref(), Some("transfer"));
    // Нет строки отказа рендера, незакрытая скобка, признак не из `[a-z0-9_]`.
    assert_eq!(causes("Error: pdf.limit: x"), None);
    assert_eq!(causes("Error: render.not_ready: R5+: transfer (вид"), None);
    assert_eq!(causes("Error: render.not_ready: R5+: Перенос"), None);
}

/// Пары [задача, признак] `render.not_ready` (бриф П6б, п. 2): задача целиком, со скобками.
#[test]
fn not_ready_pairs() {
    let pairs = |s: &str| not_ready_causes(s).expect("разбор");
    let line = "Error: render.not_ready: <in>: page 3: R5+: transfer; Ilya: gs_repair (…); \
        R10 (S1-20, шаг 5): x";
    let want = [
        ("R5+", "transfer"),
        ("Ilya", "gs_repair"),
        ("R10 (S1-20, шаг 5)", "x"),
    ];
    let want: Vec<(String, String)> = want
        .iter()
        .map(|(t, n)| ((*t).to_owned(), (*n).to_owned()))
        .collect();
    assert_eq!(pairs(line), want);
}

/// Запись `error` и `detail` (бриф П6б, п. 2): путь входа заменён, место снято, кириллица
/// длиннее 200 байт обрезается по границе символа без паники.
#[test]
fn error_detail() {
    let input = "/корпус/web/файл.pdf";
    let long = "щ".repeat(150);
    let stderr = format!("Warning: x\nError: pdf.limit: {input}: page 12: {long} {input}\n");
    let error = error_line(&stderr, input).expect("строка");
    assert!(!error.contains(input) && error.contains("<in>"), "{error}");
    let d = detail(&error);
    assert!(
        d.len() <= DETAIL_MAX && d.len() >= DETAIL_MAX - 1,
        "{}",
        d.len()
    );
    assert!(d.starts_with('щ'), "{d}");
    assert_eq!(detail("Error: pdf.limit: <in>: глубина 65"), "глубина 65");
    assert_eq!(detail("Error: pdf.limit: глубина 65"), "глубина 65");
    // Оба вида места в записях `REC` 2 дают одну причину (П6б, графа «отказ читателя»).
    assert_eq!(
        detail("Error: pdf.unsupported: <in>: page 1: внешний поток"),
        detail("Error: pdf.unsupported: <in>: стр. 1: внешний поток")
    );
    assert_eq!(error_line("Warning: x", input), None);
}

/// `cov` строки `%8.5f` — целыми в единицах 10⁻⁵ без `f64` (бриф П6б, п. 2).
#[test]
fn cov_parse() {
    let out = " 0.00007  0.12351  0.00000 99.99999 CMYK OK\nPage 2\n";
    assert_eq!(cov(out), vec![[7, 12_351, 0, 9_999_999]]);
    assert_eq!(cov("1.5 2 3 4 CMYK OK"), Vec::<[i64; 4]>::new());
}

/// Число ненулевых, суммы и `z` по каналу на плоскостях 2 × 2 (бриф П6б, «Проверки»,
/// «Модуль»): `z` — пиксели, где у одной стороны 0, а у другой 1, в любом порядке сторон.
#[test]
fn k4_stats_z() {
    let a = [0, 1, 255, 7, 1, 0, 0, 7, 0, 0, 1, 0, 2, 1, 0, 0];
    let b = [1, 1, 255, 0, 0, 0, 0, 7, 0, 1, 0, 0, 2, 0, 0, 1];
    assert_eq!(k4::stats(&a), ([2, 2, 2, 2], [3, 2, 256, 14]));
    assert_eq!(k4::stats(&b), ([2, 2, 1, 2], [3, 2, 255, 8]));
    assert_eq!(k4::zero_one(&a, &b), [2, 2, 1, 1]);
    assert_eq!(k4::zero_one(&b, &a), [2, 2, 1, 1]);
}

fn k4_side(w: u32, h: u32, nonzero: u64, sum: u64) -> k4::Side {
    k4::Side {
        w,
        h,
        stats: Some(([nonzero, 0, 0, 0], [sum, 0, 0, 0])),
    }
}

/// Допуск К4 (бриф П6б, п. 5) на странице 10 × 10, k = 0: `inkcov` с Δ = 1 пиксель из 100
/// проходит только с `z` = 1; `ink_cov` с Δ = 1/255 тона одного пикселя — только с 1/255;
/// «размер», «велика», сверка формулы у нас и у gs.
#[test]
fn k4_tolerance() {
    use k4::{Dev, Page, page};
    let cls = [[0u64; 3]; 4];
    let (gs, ours) = (k4_side(10, 10, 10, 10), k4_side(10, 10, 11, 11));
    // 10/100 = 0,10000; 11/100 = 0,11000.
    let (gc, oc) = ([10_000, 0, 0, 0], [11_000, 0, 0, 0]);
    let share = |z: u64| {
        page(
            Dev::Share,
            &gs,
            &ours,
            gc,
            oc,
            Some(&cls),
            Some(&[z, 0, 0, 0]),
        )
    };
    assert_eq!(share(1), Page::Within { slack: true });
    assert_eq!(share(0), Page::Outside);
    // 255 · 100 / (100 · 255) = 1,00000; 256 · 100 / 25 500 = 1,00392.
    let (gs, ours) = (k4_side(10, 10, 1, 255), k4_side(10, 10, 2, 256));
    let (gc, oc) = ([100_000, 0, 0, 0], [100_392, 0, 0, 0]);
    let z = [0u64; 4];
    let tone = |o: &k4::Side, oc| page(Dev::Tone, &gs, o, gc, oc, Some(&cls), Some(&z));
    assert_eq!(tone(&ours, oc), Page::Within { slack: true });
    // 12 750 · 100 / 25 500 = 50,00000.
    assert_eq!(
        tone(&k4_side(10, 10, 50, 12_750), [5_000_000, 0, 0, 0]),
        Page::Outside
    );
    assert_eq!(tone(&ours, [100_394, 0, 0, 0]), Page::OurFormula);
    assert_eq!(
        page(
            Dev::Tone,
            &gs,
            &ours,
            [100_002, 0, 0, 0],
            oc,
            Some(&cls),
            Some(&z)
        ),
        Page::GsFormula
    );
    assert_eq!(tone(&k4_side(10, 11, 2, 256), oc), Page::Size);
    let big = k4::Side {
        w: 10_000,
        h: 5_001,
        stats: None,
    };
    assert_eq!(page(Dev::Tone, &big, &big, gc, oc, None, None), Page::Big);
}

/// Файл «страницы» (бриф П6б, п. 5): у стороны строк устройства не столько, сколько кадров,
/// или у сторон разное число страниц — на 2 и 3 кадрах.
#[test]
fn k4_pages() {
    assert!(!k4::pages_differ(2, 2, 2, 2));
    assert!(!k4::pages_differ(3, 3, 3, 3));
    assert!(k4::pages_differ(3, 3, 2, 3));
    assert!(k4::pages_differ(3, 3, 3, 2));
    assert!(k4::pages_differ(2, 3, 2, 3));
}
