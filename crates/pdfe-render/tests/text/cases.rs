//! Случаи синтетики текста (бриф S1-18, A5): генератор по столбцам таблицы §19
//! `research/25` и свои семейства П, Р, Ш, К, О, Т, Н. Зёрна и число случаев каждого
//! семейства — здесь; смена генератора после первой сверки — строкой `result.md`.
#![allow(dead_code)]

use std::sync::Arc;

use crate::build::{FontDef, Page, Program, fixture, fmt, ls, pdf_string, stream};
use crate::common::Lcg;

/// Метки неготового (бриф Р11, A5).
pub const ILYA: &str = "Ilya";
pub const LATER: &str = "R8+";
/// До S1-24 — у случаев 118 и 119; с S1-24 обводка готова (бриф S1-24, Р12).
pub const STROKE_T3: &str = "R4 обводка (S1-24)";
pub const GS_ONLY: &str = "gs draws, we do not";

/// Ожидание случая.
#[derive(Clone, Debug)]
pub enum Expect {
    /// «Совпал» с gs, `missing() == []`.
    Match,
    /// Отказ `NotReady`, в списке — метка задачи.
    NotReady(&'static str),
    /// Отказ `NotReady` с меткой; в «черновике» — «совпал» с gs.
    Draft(&'static str),
}

/// Итог gs из таблицы §19 (ещё одна проверка, бриф A5): число закрашенных пикселей
/// пластины и рамка K (столбцы и строки включительно) при `dpi`.
#[derive(Clone, Debug, Default)]
pub struct Check {
    pub dpi: u32,
    pub k: Option<u64>,
    pub c: Option<u64>,
    pub m: Option<u64>,
    pub cols: Option<(i32, i32)>,
    pub rows: Option<(i32, i32)>,
}

#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub dpis: Vec<u32>,
    pub expect: Expect,
    pub check: Option<Check>,
    /// Есть невстроенный шрифт: эталон зависит от карты в рецепте.
    pub unembedded: bool,
    /// Имя случая с теми же пикселями (метод e12: невстроенный = встроенный Liberation).
    pub same: Option<String>,
    /// MediaBox, pt: кадр gs при dpi — [`Case::frame`].
    pub size: (f64, f64),
    /// Известное расхождение gs со стандартом (решение Ильи 2026-11-29 «стандарт
    /// сильнее gs»): эталон — gs на равносильном входе, где поведение по стандарту
    /// записано явно, и пункт стандарта.
    pub standard: Option<(Equivalent, &'static str)>,
    /// Символьные шрифты движка в рецепте эталона (бриф S1-74, Р6): строки карты
    /// `/Symbol`, `/ZapfDingbats` на программы Type 1 подстановки. Только у этих случаев:
    /// у прочих ключ кеша прежний.
    pub symbolic: bool,
    /// Чтение gs без режима gs выбора глифа (бриф S1-74, A3): страница, которую свой рендер
    /// по стандарту рисует так, как gs — исходный файл (у подстановки Type 1 имя
    /// кодировки gs не применяет — та же страница без `/Encoding`).
    pub gs_reading: Option<Vec<u8>>,
}

/// Равносильный вход gs у известного расхождения со стандартом.
#[derive(Clone, Debug)]
pub enum Equivalent {
    /// Свой файл.
    Page(Vec<u8>),
    /// Контур кусков своей обводки заливкой при 72 dpi (`stroke/contour.rs`, S1-24):
    /// страница в пикселях устройства — у gs та же сетка при любом разрешении случая.
    /// Случай — только обводка текста одной краской K без обтравки; равносильность
    /// проверяет `hashes` (свой рендер контура = свой рендер случая).
    Contour,
}

/// Четыре разрешения — у страниц не больше 100 × 100 pt (бриф A5).
pub const DPIS: [u32; 4] = [72, 150, 300, 600];

pub fn dpis(own: &[u32], page: &Page) -> Vec<u32> {
    let mut list = own.to_vec();
    if page.width <= 100.0 && page.height <= 100.0 {
        list.extend(DPIS);
    }
    list.sort_unstable();
    list.dedup();
    list
}

pub fn case(name: impl Into<String>, page: &Page, own: &[u32], expect: Expect) -> Case {
    Case {
        name: name.into(),
        pdf: page.bytes(),
        dpis: dpis(own, page),
        expect,
        check: None,
        unembedded: false,
        same: None,
        size: (page.width, page.height),
        standard: None,
        symbolic: false,
        gs_reading: None,
    }
}

/// Байт на пиксель кадра страницы: 4 канала × 2 байта (`psdcmyk16`; у `tiffsep` меньше).
pub const FRAME_BYTES: u64 = 8;
/// Наибольший кадр gs, байт (правило нагрузки координатора 2026-11-29: не больше 4 ГБ).
pub const FRAME_LIMIT: u64 = 4_000_000_000;
/// Компонент кадра gs у рецепта пластин: 4 + `-dMaxSpots=60`.
pub const GS_COMPONENTS: u64 = 64;

/// `-dMaxBitmap` рецепта пластин, байт ([`gsref::recipe::MAX_BITMAP`]).
pub fn gs_max_bitmap() -> u64 {
    gsref::recipe::MAX_BITMAP
        .strip_prefix("-dMaxBitmap=")
        .and_then(|v| v.parse().ok())
        .expect("MAX_BITMAP — «-dMaxBitmap=<байт>»")
}

/// Пикселей кадра `w × h` pt при `dpi`.
fn pixels(w: f64, h: f64, dpi: u32) -> u64 {
    let px = |pt: f64| (pt * f64::from(dpi) / 72.0).ceil() as u64;
    px(w) * px(h)
}

impl Case {
    pub fn check(mut self, check: Check) -> Case {
        self.check = Some(check);
        self
    }

    pub fn k(self, dpi: u32, k: u64) -> Case {
        self.check(Check {
            dpi,
            k: Some(k),
            ..Check::default()
        })
    }

    pub fn unembedded(mut self) -> Case {
        self.unembedded = true;
        self
    }

    /// Невстроенный Symbol или ZapfDingbats: эталон — с символьными шрифтами в рецепте
    /// ([`Case::symbolic`]).
    pub fn symbolic(mut self) -> Case {
        self.unembedded = true;
        self.symbolic = true;
        self
    }

    /// Кадр страницы при `dpi`, байт: ⌈w·dpi/72⌉ × ⌈h·dpi/72⌉ × [`FRAME_BYTES`].
    pub fn frame(&self, dpi: u32) -> u64 {
        pixels(self.size.0, self.size.1, dpi) * FRAME_BYTES
    }

    /// Кадр страницы у gs, байт: [`GS_COMPONENTS`] компонент × `bytes` (1 — `tiffsep`,
    /// 2 — `psdcmyk16`).
    pub fn gs_page(&self, dpi: u32, bytes: u64) -> u64 {
        pixels(self.size.0, self.size.1, dpi) * GS_COMPONENTS * bytes
    }

    /// Память кадров gs по рецепту пластин, байт (замер `measurements.md`, «Память gs» и
    /// «Рецепт gsref: вариант 3 — полная сверка»): gs открывает устройство на Letter
    /// (612 × 792 pt), затем — на странице; кадр не больше [`gs_max_bitmap`] держит
    /// целым, больший режет на полосы (их память — десятки МБ, здесь 0). Сумма — верхняя
    /// граница: замеренный пик ближе к большему из двух.
    pub fn gs_frame(&self, dpi: u32, bytes: u64) -> u64 {
        let whole = |frame: u64| if frame <= gs_max_bitmap() { frame } else { 0 };
        whole(pixels(612.0, 792.0, dpi) * GS_COMPONENTS * bytes) + whole(self.gs_page(dpi, bytes))
    }

    /// Эталон gs — на равносильном файле `page` (поведение по стандарту, пункт `clause`).
    pub fn standard(mut self, page: &Page, clause: &'static str) -> Case {
        self.standard = Some((Equivalent::Page(page.bytes()), clause));
        self
    }

    /// Эталон gs — на контуре кусков своей обводки ([`Equivalent::Contour`]).
    pub fn contour(mut self, clause: &'static str) -> Case {
        self.standard = Some((Equivalent::Contour, clause));
        self
    }

    /// Вход gs, если он не зависит от своего рендера: равносильный файл у известного
    /// расхождения со стандартом, иначе свой; у контура — `None`.
    pub fn gs_pdf(&self) -> Option<&[u8]> {
        match &self.standard {
            None => Some(&self.pdf),
            Some((Equivalent::Page(pdf), _)) => Some(pdf),
            Some((Equivalent::Contour, _)) => None,
        }
    }

    /// sha256 входа для строки `text.tsv`: свой файл, у известного расхождения со
    /// стандартом — свой и равносильный подряд (правка любого делает строку устаревшей);
    /// у контура — свой и метка `contour`.
    pub fn input_sha(&self) -> String {
        match &self.standard {
            None => gsref::hex(&gsref::sha256(&self.pdf)),
            Some((Equivalent::Page(pdf), _)) => {
                gsref::hex(&gsref::sha256(&[self.pdf.as_slice(), pdf].concat()))
            }
            Some((Equivalent::Contour, _)) => {
                gsref::hex(&gsref::sha256(&[self.pdf.as_slice(), b"contour"].concat()))
            }
        }
    }

    /// Чтение gs исходного — свой рендер страницы `page` ([`Case::gs_reading`]).
    pub fn gs_reading(mut self, page: &Page) -> Case {
        self.gs_reading = Some(page.bytes());
        self
    }

    pub fn same(mut self, other: &str) -> Case {
        self.same = Some(other.into());
        self
    }
}

/// Все случаи: §19, затем семейства.
pub fn all() -> Vec<Case> {
    let mut cases = research25();
    cases.extend(families());
    cases.extend(cmaps());
    cases
}

// ---------- шрифты ----------

/// LS: Liberation Sans, встроен в `FontFile2`, WinAnsi, флаг 32, `/Widths` из `hmtx`.
pub fn ls_font() -> FontDef {
    FontDef::tt(ls())
}

/// Пункты стандарта у известных расхождений gs (решение Ильи 2026-11-29 «стандарт
/// сильнее gs», `result.draft.md`, таблица сверки правил).
pub const CLIP_NO_GLYPHS: &str = "ISO 32000-1 §9.3.6";
/// CID без глифа в CIDFont — notdef-запись кода, иначе CID 0 (бриф S1-41, Р2).
pub const CID_NOTDEF: &str = "ISO 32000-1 §9.7.6.3";
pub const TT_ENCODING: &str = "ISO 32000-1 §9.6.6.4";
pub const MAC_OS_ROMAN: &str = "ISO 32000-1 §9.6.6.4, Table 115";
pub const T1_BASE: &str = "ISO 32000-1 Table 114";
pub const T1_NAMED: &str = "ISO 32000-1 Table 111";
pub const T1_NOTDEF: &str = "ISO 32000-1 §9.6.6.2";
pub const T1_BUILTIN: &str = "ISO 32000-1 Table 111, Annex D";
pub const T3_NO_PROC: &str = "ISO 32000-1 §9.6.5";
/// Скрытый показ сдвигает позицию, его глифы входят в обтравку (ревью диффа шага 4, Н2).
pub const OC_HIDDEN: &str = "ISO 32000-1 §8.11.3.1";
/// Код вне FirstChar…LastChar у Type 3 — ширина 0 (ревью диффа шага 4, Н12).
pub const T3_WIDTH: &str = "ISO 32000-1 Table 112";
/// Обводка текста: параметры линии в пространстве пользователя, заливка и обводка по
/// глифу (бриф S1-18, шаг 5). Пункт — тот же, что у обтравки без глифов: слова
/// «обводка текста» отличают случай (режим gs — только у обводки).
pub const TEXT_STROKE: &str = "ISO 32000-1 §9.3.6, text stroke";

/// Пункт стандарта: показ в режиме 3 сдвигает положение на ширины глифов, `Tc` и `Tw`
/// (решение Ильи 2026-11-29; gs 10.08.0 не сдвигает, `measurements.md`, «Режим 3»).
pub const TR3_ADVANCE: &str = "ISO 32000-1 §9.4.4";

/// Сдвиг показа `text` шрифтом `font` кеглем `size` без `Tc`, `Tw` и `Tz` — число для
/// `Td` равносильного файла (ширины из `/Widths`, ISO 32000-1 §9.4.4).
pub fn advance(font: &FontDef, text: &[u8], size: f64) -> String {
    let sum: f64 = text
        .iter()
        .map(|&c| font.width(c).expect("ширина кода в /Widths"))
        .sum();
    format!("{}", sum * size / 1000.0)
}

/// Строка показа `Tj` из ASCII.
pub fn tj(text: &str) -> String {
    format!("{} Tj", pdf_string(text.as_bytes()))
}

/// Ширина строки в тысячных у LS (оценка места на странице).
pub fn ls_extent(text: &str) -> f64 {
    text.chars()
        .map(|c| if c == ' ' { 278.0 } else { 610.0 })
        .sum()
}

// ---------- §19 ----------

fn research25() -> Vec<Case> {
    let mut v = Vec::new();
    v.extend(e1());
    v.extend(e2());
    v.extend(e3());
    v.extend(e4_e5());
    v.extend(e6());
    v.extend(e7());
    v.extend(e8());
    v.extend(e9());
    v.extend(e10());
    v.extend(e11_e12());
    v.extend(s141_substitute());
    v.extend(e13());
    v.extend(e14());
    v.extend(e15());
    v.extend(e17());
    v.extend(e18());
    v
}

const HAMBURG: &str = "Hamburgefonstiv 0123";

/// Строка `text` шрифтом `font` кеглем `size` с `Td x y`; страница по месту.
pub fn line(font: FontDef, text: &str, size: f64, x: f64, y: f64) -> Page {
    let width = (x + ls_extent(text) * size / 1000.0 + 10.0)
        .ceil()
        .max(20.0);
    let height = (y + size + 10.0).ceil().max(20.0);
    Page::new(
        width,
        height,
        vec![font],
        format!(
            "BT /F0 {} Tf {} {} Td {} ET",
            fmt(size),
            fmt(x),
            fmt(y),
            tj(text)
        ),
    )
}

/// e1: размеры и разрешения TrueType (1–17).
fn e1() -> Vec<Case> {
    let rows: [(u32, f64, u32, Option<u64>); 17] = [
        (1, 4.0, 72, Some(70)),
        (2, 7.0, 72, Some(164)),
        (3, 12.0, 72, Some(329)),
        (4, 33.0, 72, Some(2354)),
        // 5, 9, 80: K на нашей странице — строка в ней целиком; таблица §19 — на 600 и
        // 500 pt (`research/25` §23 п. 7: правило то же, gs на наших страницах — эти числа).
        (5, 72.0, 72, Some(11_181)),
        (6, 4.0, 150, Some(180)),
        (7, 9.0, 150, Some(828)),
        (8, 24.0, 150, Some(5497)),
        (9, 72.0, 150, Some(48_470)),
        (10, 6.0, 300, Some(1378)),
        (11, 11.0, 300, Some(4595)),
        (12, 20.0, 300, Some(14_901)),
        (13, 48.0, 300, Some(86_396)),
        (14, 8.0, 600, Some(9676)),
        (15, 17.0, 600, Some(43_065)),
        (16, 48.0, 600, Some(342_875)),
        (17, 72.0, 600, None),
    ];
    rows.iter()
        .map(|&(n, size, dpi, k)| {
            let page = line(ls_font(), HAMBURG, size, 10.3, 50.0);
            let c = case(format!("§19-{n}"), &page, &[dpi], Expect::Match);
            match k {
                Some(k) => c.k(dpi, k),
                None => c,
            }
        })
        .collect()
}

/// e2: начало, матрицы, `Tz`/`Ts`/`Tc`/`Tw`, контурные размеры (18–61).
fn e2() -> Vec<Case> {
    let mut v = Vec::new();
    // 18–34: начало §3 на странице 200 × 120 pt при 72 dpi.
    let origin: [(u32, &str, &str, &str); 17] = [
        (18, "Hil", "10", "50"),
        (19, "Hil", "10.4375", "50"),
        (20, "Hil", "10.5", "50"),
        (21, "Hil", "11.4375", "50"),
        (22, "Hil", "11.5", "50"),
        (23, "Hil", "10", "50.5"),
        (24, "Hil", "10", "50.625"),
        (25, "Hil", "10", "51.5"),
        (26, "Hil", "10", "51.625"),
        (27, "H", "10.5", "50"),
        (28, "H", "10.49609375", "50"),
        (29, "H", "10.50390625", "50"),
        (30, "H", "10.498046875", "50"),
        (31, "H", "10.501953125", "50"),
        (32, "H", "10", "50.5"),
        (33, "H", "10", "50.49609375"),
        (34, "H", "10", "50.50390625"),
    ];
    for (n, text, x, y) in origin {
        let page = Page::new(
            200.0,
            120.0,
            vec![ls_font()],
            format!("BT /F0 12 Tf {x} {y} Td {} ET", tj(text)),
        );
        let c = case(format!("§19-{n}"), &page, &[72], Expect::Match);
        v.push(if n == 18 { c.k(72, 40) } else { c });
    }
    // 35, 36: левый край обрезан.
    let page = Page::new(
        100.0,
        100.0,
        vec![ls_font()],
        format!("BT /F0 24 Tf -3.3 50 Td {} ET", tj("HH")),
    );
    v.push(case("§19-35", &page, &[72], Expect::Match).k(72, 155));
    let page = Page::new(
        100.0,
        100.0,
        vec![ls_font()],
        format!("BT /F0 24 Tf 0.3 50 Td {} ET", tj("HH")),
    );
    v.push(case("§19-36", &page, &[150], Expect::Match).k(150, 824));
    // 37–48: повороты, зеркала, наклон, анизотропия при 150 dpi.
    let rotations: [(u32, f64, u64); 8] = [
        (37, 5.0, 784),
        (38, 30.0, 789),
        (39, 45.0, 811),
        (40, 90.0, 813),
        (41, 135.0, 808),
        (42, 180.0, 820),
        (43, 270.0, 820),
        (44, 333.0, 791),
    ];
    for (n, deg, k) in rotations {
        let (s, c) = deg.to_radians().sin_cos();
        let tm = format!(
            "{} {} {} {} 150 60 Tm",
            fmt(round6(c)),
            fmt(round6(s)),
            fmt(round6(-s)),
            fmt(round6(c))
        );
        let page = Page::new(
            300.0,
            150.0,
            vec![ls_font()],
            format!("BT /F0 14 Tf {tm} {} ET", tj("Hamburg")),
        );
        v.push(case(format!("§19-{n}"), &page, &[150], Expect::Match).k(150, k));
    }
    let matrices: [(u32, &str, u64); 4] = [
        (45, "-1 0 0 1 250 60", 819),
        (46, "1 0 0 -1 50 60", 815),
        (47, "1 0 0.3 1 50 60", 786),
        (48, "2 0 0 0.5 20 60", 825),
    ];
    for (n, tm, k) in matrices {
        let page = Page::new(
            300.0,
            150.0,
            vec![ls_font()],
            format!("BT /F0 14 Tf {tm} Tm {} ET", tj("Hamburg")),
        );
        v.push(case(format!("§19-{n}"), &page, &[150], Expect::Match).k(150, k));
    }
    // 49–57: Tz, Ts, Tc, Tw.
    let params: [(u32, &str, &str, Option<u64>); 9] = [
        (49, "50 Tz", "Hamburg", Some(400)),
        (50, "75 Tz", "Hamburg", Some(612)),
        (51, "150 Tz", "Hamburg", Some(1199)),
        (52, "200 Tz", "Hamburg", Some(1550)),
        (53, "3.3 Ts", "Hamburg", None),
        (54, "-2.7 Ts", "Hamburg", None),
        (55, "1.37 Tc", "Hamburg", None),
        (56, "-0.5 Tc", "Hamburg", None),
        (57, "5.3 Tw", "Ham burg", None),
    ];
    for (n, op, text, k) in params {
        let page = Page::new(
            300.0,
            150.0,
            vec![ls_font()],
            format!("BT /F0 14 Tf {op} 20 60 Td {} ET", tj(text)),
        );
        let c = case(format!("§19-{n}"), &page, &[150], Expect::Match);
        v.push(match k {
            Some(k) => c.k(150, k),
            None => c,
        });
    }
    // 58–61: «W» контуром при 300 dpi.
    for (n, size) in [(58, 130.0), (59, 136.0), (60, 160.0), (61, 300.0)] {
        let page = line(ls_font(), "W", size, 5.0, 20.0);
        v.push(case(format!("§19-{n}"), &page, &[300], Expect::Match));
    }
    v
}

pub fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// e3, e3b: порог «битмап/контур» (62–78).
fn e3() -> Vec<Case> {
    let rows: [(u32, &str, f64, u32); 17] = [
        (62, "o", 162.25, 300),
        (63, "o", 162.5, 300),
        (64, "O", 112.25, 300),
        (65, "O", 112.5, 300),
        (66, "g", 68.0, 600),
        (67, "g", 68.25, 600),
        (68, "o", 679.75, 72),
        (69, "o", 680.0, 72),
        (70, "o", 40.625, 1200),
        (71, "o", 40.9375, 1200),
        (72, "o", 41.0, 1200),
        (73, "o", 20.3125, 2400),
        (74, "o", 42.5, 2400),
        (75, "o", 42.5625, 2400),
        (76, "o", 10.1875, 4800),
        (77, "o", 22.8125, 4800),
        (78, "o", 22.875, 4800),
    ];
    rows.iter()
        .map(|&(n, ch, size, dpi)| {
            let page = line(ls_font(), ch, size, 5.0, 20.0);
            case(format!("§19-{n}"), &page, &[dpi], Expect::Match)
        })
        .collect()
}

/// Простой Type 1 (`t1.pfb`), CFF и OpenType-CFF из контуров LS с WinAnsi.
pub fn t1_font() -> FontDef {
    FontDef::simple(
        "Type1",
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(Program::type1(fixture("t1.pfb"))),
    )
    .with_widths(32, 255)
}

pub fn cff_font() -> FontDef {
    FontDef::simple(
        "Type1",
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(Program::file3("Type1C", fixture("cff-nomatrix.cff"))),
    )
    .with_widths(32, 255)
}

pub fn otf_font() -> FontDef {
    FontDef::simple(
        "Type1",
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(Program::file3("OpenType", fixture("otf-cff.otf"))),
    )
    .with_widths(32, 255)
}

/// e4, e5: Type 1, CFF, OpenType-CFF (79–90).
fn e4_e5() -> Vec<Case> {
    let text = "Hamburgefonstiv";
    type Row = (u32, fn() -> FontDef, f64, u32, Option<u64>);
    let rows: [Row; 12] = [
        (79, t1_font, 6.0, 72, Some(107)),
        (80, t1_font, 100.0, 72, Some(16_696)),
        (81, t1_font, 12.0, 150, Some(982)),
        (82, t1_font, 48.0, 300, Some(66_422)),
        (83, t1_font, 24.0, 600, Some(66_422)),
        (84, t1_font, 100.0, 600, None),
        (85, cff_font, 6.0, 72, Some(107)),
        (86, cff_font, 48.0, 72, Some(3840)),
        (87, cff_font, 17.0, 300, Some(8200)),
        (88, otf_font, 9.0, 72, Some(158)),
        (89, otf_font, 24.0, 300, Some(16_708)),
        (90, otf_font, 48.0, 300, Some(66_422)),
    ];
    rows.iter()
        .map(|&(n, font, size, dpi, k)| {
            let page = line(font(), text, size, 10.3, 50.0);
            let c = case(format!("§19-{n}"), &page, &[dpi], Expect::Match);
            match k {
                Some(k) => c.k(dpi, k),
                None => c,
            }
        })
        .collect()
}

/// e6, e6b: режимы `Tr` (91–111). Страница 300 × 100 pt.
fn e6() -> Vec<Case> {
    let mut v = Vec::new();
    let hob = |x: &str, y: &str, pre: &str, tr: u8, after: &str| {
        Page::new(
            300.0,
            100.0,
            vec![ls_font()],
            format!(
                "{pre} BT /F0 40 Tf {x} {y} Td {tr} Tr {} ET {after}",
                tj("Hob")
            ),
        )
    };
    let k_rect = "0 0 300 100 re f";
    let c_rect = "1 0 0 0 k 0 0 300 100 re f";
    let rows: Vec<(u32, Page, u32, Expect, Check)> = vec![
        (
            91,
            hob("20", "30", "", 0, ""),
            72,
            Expect::Match,
            kc(72, 668),
        ),
        (
            92,
            hob("20.25", "30", "", 0, ""),
            72,
            Expect::Match,
            kc(72, 668),
        ),
        (93, hob("20", "30", "0 w", 2, ""), 72, Expect::Match, none()),
        (
            94,
            hob("20.25", "30", "0 w", 2, ""),
            72,
            Expect::Match,
            none(),
        ),
        (95, hob("20", "30", "1 w", 1, ""), 72, Expect::Match, none()),
        (96, hob("20", "30", "0 w", 1, ""), 72, Expect::Match, none()),
        (
            97,
            hob("20", "30", "", 7, k_rect),
            72,
            Expect::Match,
            kc(72, 657),
        ),
        (
            98,
            hob("20.25", "30", "", 7, k_rect),
            72,
            Expect::Match,
            kc(72, 656),
        ),
        (
            99,
            hob("20.25", "30", "", 4, c_rect),
            72,
            Expect::Match,
            Check {
                dpi: 72,
                c: Some(656),
                ..Check::default()
            },
        ),
        (
            103,
            hob("20", "30", "1 w", 5, c_rect),
            72,
            Expect::Match,
            none(),
        ),
        (
            104,
            hob("20", "30", "0 w", 6, c_rect),
            72,
            Expect::Match,
            none(),
        ),
        (
            105,
            hob("20", "30", "", 0, ""),
            300,
            Expect::Match,
            kc(300, 11_469),
        ),
        (
            106,
            hob("20", "30", "0 w", 2, ""),
            300,
            Expect::Match,
            none(),
        ),
        (
            107,
            hob("20.25", "30", "0 w", 2, ""),
            300,
            Expect::Match,
            none(),
        ),
        (
            108,
            hob("20", "30", "", 7, k_rect),
            300,
            Expect::Match,
            kc(300, 11_549),
        ),
        (
            110,
            hob("20.25", "30.4", "", 7, k_rect),
            72,
            Expect::Match,
            none(),
        ),
        (
            111,
            hob("20.6", "30.1", "", 7, k_rect),
            300,
            Expect::Match,
            none(),
        ),
    ];
    for (n, page, dpi, expect, check) in rows {
        let c = case(format!("§19-{n}"), &page, &[dpi], expect);
        v.push(if check.dpi == 0 { c } else { c.check(check) });
    }
    // 100: невидимый «Hob», затем «H».
    let shown = |explicit: &str| {
        Page::new(
            300.0,
            100.0,
            vec![ls_font()],
            format!(
                "BT /F0 40 Tf 20 30 Td 3 Tr {} 0 Tr {explicit}{} ET",
                tj("Hob"),
                tj("H")
            ),
        )
    };
    // Равносильный файл: «H» — явным `Td` туда, куда его ставит стандарт.
    let equivalent = shown(&format!("{} 0 Td ", advance(&ls_font(), b"Hob", 40.0)));
    v.push(
        case("§19-100", &shown(""), &[72], Expect::Match)
            .k(72, 269)
            .standard(&equivalent, TR3_ADVANCE),
    );
    // 101: смена 7 → 0 после глифа — жалоба gs (класс Г): «Илья», в «черновике» — gs.
    let page = Page::new(
        300.0,
        100.0,
        vec![ls_font()],
        format!(
            "BT /F0 40 Tf 20 30 Td 7 Tr {} 0 Tr {} ET {c_rect}",
            tj("H"),
            tj("o")
        ),
    );
    v.push(
        case("§19-101", &page, &[72], Expect::Draft(ILYA)).check(Check {
            dpi: 72,
            c: Some(269),
            ..Check::default()
        }),
    );
    // 102: пустая текстовая обтравка.
    let page = Page::new(
        300.0,
        100.0,
        vec![ls_font()],
        format!("BT 7 Tr ET {k_rect}"),
    );
    // Обтравки нет (ISO 32000-1 §9.3.6; gs — обрезано всё): K — весь прямоугольник,
    // 300 × 100 pt при 72 dpi. Равносильный файл — без текстового объекта.
    let equivalent = Page::new(300.0, 100.0, vec![ls_font()], k_rect.to_string());
    v.push(
        case("§19-102", &page, &[72], Expect::Match)
            .k(72, 30_000)
            .standard(&equivalent, CLIP_NO_GLYPHS),
    );
    // 109: «o» у (0, 0) после неявных ET/BT.
    let page = Page::new(
        100.0,
        100.0,
        vec![ls_font()],
        format!(
            "BT /F0 300 Tf -20 -50 Td 7 Tr {} 0 Tr /F0 20 Tf {} ET",
            tj("H"),
            tj("o")
        ),
    );
    v.push(
        case("§19-109", &page, &[72], Expect::Draft(ILYA)).check(Check {
            dpi: 72,
            cols: Some((5, 9)),
            rows: Some((89, 99)),
            ..Check::default()
        }),
    );
    v
}

pub fn kc(dpi: u32, k: u64) -> Check {
    Check {
        dpi,
        k: Some(k),
        ..Check::default()
    }
}

pub fn none() -> Check {
    Check::default()
}

/// Type 3: FontMatrix 0,001, `/Widths` 1000; глифы — процедуры по кодам `A`, `B`, ….
pub fn type3(procs: &[(u8, &str)]) -> FontDef {
    let mut extra = Vec::new();
    let mut entries = Vec::new();
    let mut diffs = Vec::new();
    for (k, (code, proc)) in procs.iter().enumerate() {
        extra.push(stream("", proc.as_bytes()));
        let name = format!("g{code}");
        entries.push(format!("/{name} {{{k}}} 0 R"));
        diffs.push(format!("{code} /{name}"));
    }
    let first = procs.iter().map(|p| p.0).min().unwrap_or(65);
    let last = procs.iter().map(|p| p.0).max().unwrap_or(65);
    let widths = vec!["1000"; usize::from(last - first) + 1].join(" ");
    FontDef::Raw {
        body: format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << {} >> \
             /Encoding << /Type /Encoding /Differences [{}] >> /FirstChar {first} \
             /LastChar {last} /Widths [{widths}] /Resources << >> >>",
            entries.join(" "),
            diffs.join(" ")
        ),
        extra,
    }
}

/// e7: Type 3 (112–127). Страница 100 × 100 pt.
fn e7() -> Vec<Case> {
    let square = "1000 0 0 0 1000 1000 d1 100 100 600 600 re f";
    let font = || {
        type3(&[
            (b'A', square),
            (
                b'B',
                "1000 0 0 0 1000 1000 d1 1 0 0 rg 100 100 600 600 re f",
            ),
            (b'C', "1000 0 d0 1 0 0 rg 100 100 600 600 re f"),
            (b'D', "1000 0 0 0 1000 1000 d1 100 500 m 900 500 l S"),
            (b'E', "1000 0 d0 100 500 m 900 500 l S"),
            (b'F', "1000 0 0 0 300 300 d1 0 0 900 900 re f"),
            (b'G', "1000 0 d0 0 0 900 900 re f"),
            (b'H', "1000 0 0 0 1000 1000 d1 103 107 413 417 re f"),
            (b'I', "1000 0 d0 103 107 413 417 re f"),
        ])
    };
    let show = |n: u32, size: &str, x: &str, y: &str, pre: &str, body: &str, post: &str| {
        let page = Page::new(
            100.0,
            100.0,
            vec![font()],
            format!("{pre} BT /F0 {size} Tf {x} {y} Td {body} ET {post}"),
        );
        (n, page)
    };
    let mut v = Vec::new();
    let rows: Vec<(u32, Page, Expect, Check)> = vec![
        {
            let (n, p) = show(112, "40", "10", "20", "", "(A) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(576),
                    cols: Some((14, 37)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(113, "40", "10.3", "20", "", "(A) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(576),
                    cols: Some((14, 37)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(114, "40", "10.6", "20", "", "(A) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(576),
                    cols: Some((15, 38)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(116, "40", "10", "20", "", "(B) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(576),
                    m: Some(0),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(117, "40", "10", "20", "", "(C) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(0),
                    m: Some(576),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(118, "40", "10", "20", "1 w", "(D) Tj", "");
            // Обводка готова с S1-24 (бриф S1-24, Р12): «совпал» с gs; `1 w` в глифе —
            // тоньше пикселя, в глифе — тонким путём, как у gs (ISO 32000-1 §10.6.4,
            // последний абзац).
            (n, p, Expect::Match, none())
        },
        {
            let (n, p) = show(119, "40", "10", "20", "1 w", "(E) Tj", "");
            // Обводка готова с S1-24 (бриф S1-24, Р12): «совпал» с gs; `1 w` в глифе —
            // тоньше пикселя, в глифе — тонким путём, как у gs (ISO 32000-1 §10.6.4,
            // последний абзац).
            (n, p, Expect::Match, none())
        },
        {
            let (n, p) = show(120, "40", "10", "20", "", "(F) Tj", "");
            (n, p, Expect::Match, kc(72, 182))
        },
        {
            let (n, p) = show(121, "40", "10", "20", "", "(G) Tj", "");
            (n, p, Expect::Match, kc(72, 1296))
        },
        {
            let (n, p) = show(122, "10", "10.3", "20.2", "", "(H) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(25),
                    cols: Some((11, 15)),
                    rows: Some((74, 78)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(123, "10", "10.3", "20.2", "", "(I) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(25),
                    cols: Some((11, 15)),
                    rows: Some((74, 78)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(124, "40", "10", "20", "1 0 0 0 K", "1 Tr (A) Tj", "");
            (n, p, Expect::Match, kc(72, 576))
        },
        // 125 — ниже: у Type 3 действует только режим 3, обтравки нет (ISO 32000-1 §9.3.6).
        // 126 — ниже: эталон на равносильном файле (режим 3 по стандарту).
        {
            let (n, p) = show(127, "140", "10", "-20", "", "(F) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    dpi: 72,
                    k: Some(1012),
                    cols: Some((10, 53)),
                    ..Check::default()
                },
            )
        },
    ];
    for (n, page, expect, check) in rows {
        let c = case(format!("§19-{n}"), &page, &[72], expect);
        v.push(if check.dpi == 0 { c } else { c.check(check) });
    }
    // 125: `7 Tr` у Type 3 — глиф рисуется, обтравки нет (ISO 32000-1 §9.3.6; gs —
    // обтравка пустая, C 0): C-прямоугольник после `ET` — вся страница 100 × 100 pt и
    // выбивает K глифа. Равносильный файл — `0 Tr`.
    let c_rect = "1 0 0 0 k 0 0 100 100 re f";
    let (n, original) = show(125, "40", "10", "20", "", "7 Tr (A) Tj", c_rect);
    let (_, equivalent) = show(n, "40", "10", "20", "", "0 Tr (A) Tj", c_rect);
    v.push(
        case(format!("§19-{n}"), &original, &[72], Expect::Match)
            .check(Check {
                dpi: 72,
                k: Some(0),
                c: Some(10_000),
                ..Check::default()
            })
            .standard(&equivalent, CLIP_NO_GLYPHS),
    );
    // 126: режим 3 сдвигает положение (ISO 32000-1 §9.4.4); равносильный файл — второй «A»
    // явным `Td` на ширину первого.
    let (n, original) = show(126, "40", "10", "20", "", "3 Tr (A) Tj 0 Tr (A) Tj", "");
    let step = advance(&font(), b"A", 40.0);
    let explicit = format!("3 Tr (A) Tj 0 Tr {step} 0 Td (A) Tj");
    let (_, equivalent) = show(n, "40", "10", "20", "", &explicit, "");
    v.push(
        case(format!("§19-{n}"), &original, &[72], Expect::Match)
            .check(kc(72, 576))
            .standard(&equivalent, TR3_ADVANCE),
    );
    // 115: путь для сравнения.
    let page = Page::new(100.0, 100.0, vec![], "14.3 24 24 24 re f");
    v.push(case("§19-115", &page, &[72], Expect::Match).k(72, 600));
    v
}

/// Простой TrueType из `data` с флагами, `/BaseFont` и ключами (`/Encoding` …);
/// `/Widths` из программы.
pub fn tt_with(data: Arc<[u8]>, base: &str, flags: u32, keys: &str) -> FontDef {
    FontDef::simple("TrueType", base, keys, flags, Some(Program::truetype(data)))
        .with_widths(32, 255)
}

/// Один код `code` кеглем 40 pt в `Td 10 15` на странице 60 × 60 pt.
pub fn one_code(font: FontDef, code: u8, size: &str, x: &str, y: &str) -> Page {
    Page::new(
        60.0,
        60.0,
        vec![font],
        format!("BT /F0 {size} Tf {x} {y} Td {} Tj ET", pdf_string(&[code])),
    )
}

/// e8: кодировки TrueType (128–152).
fn e8() -> Vec<Case> {
    let win = "/Encoding /WinAnsiEncoding";
    let diff = |d: &str| format!("/Encoding << /Type /Encoding /Differences [{d}] >>");
    let lib = |name: &str| fixture(&format!("{name}.ttf"));
    let rows: Vec<(u32, FontDef, u8)> = vec![
        (128, tt_with(ls(), "PdfeTest", 32, win), 0x41),
        (
            129,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /uni0416")),
            0x41,
        ),
        (
            130,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /afii10023")),
            0x41,
        ),
        (
            131,
            tt_with(ls(), "PdfeTest", 32, &diff("68 /foobar")),
            0x44,
        ),
        (
            132,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /foobar")),
            0x41,
        ),
        (
            133,
            tt_with(lib("libpost"), "PdfeTest", 32, &diff("66 /myglyph")),
            0x42,
        ),
        (134, tt_with(ls(), "PdfeTest", 32, win), 0x80),
        (135, tt_with(ls(), "PdfeTest", 32, ""), 0x80),
        (
            136,
            tt_with(ls(), "PdfeTest", 32, "/Encoding /MacRomanEncoding"),
            0xDB,
        ),
        (137, tt_with(lib("lib30"), "PdfeTest", 4, ""), 0x41),
        (138, tt_with(lib("lib30"), "PdfeTest", 4, ""), 0x42),
        (139, tt_with(lib("lib30"), "PdfeTest", 4, win), 0x41),
        (140, tt_with(lib("lib30"), "PdfeTest", 32, win), 0x41),
        (141, tt_with(lib("lib30"), "PdfeTest", 32, win), 0x42),
        (
            142,
            tt_with(lib("lib31"), "PdfeTest", 4, &diff("65 /B")),
            0x41,
        ),
        (143, tt_with(lib("lib31"), "PdfeTest", 4, ""), 0x41),
        (144, tt_with(lib("lib31"), "PdfeTest", 4, ""), 0x80),
        (145, tt_with(lib("lib31"), "PdfeTest", 4, ""), 0xC0),
        (146, tt_with(lib("lib10"), "PdfeTest", 4, ""), 0xDB),
        (147, tt_with(lib("lib10"), "PdfeTest", 32, win), 0x80),
        (148, tt_with(ls(), "PdfeTest", 36, &diff("65 /B")), 0x41),
        (
            149,
            tt_with(lib("lib31"), "Symbol", 4, &diff("65 /B")),
            0x41,
        ),
        (150, tt_with(ls(), "Symbol", 32, &diff("65 /B")), 0x41),
        (
            151,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /.notdef")),
            0x41,
        ),
        (152, tt_with(lib("lib30"), "PdfeTest", 4, ""), 0x7F),
    ];
    rows.into_iter()
        .map(|(n, font, code)| {
            let page = one_code(font, code, "40", "10", "15");
            let c = case(format!("§19-{n}"), &page, &[72], Expect::Match);
            match n {
                // Флаг Nonsymbolic — таблица имён, имя `/BaseFont` не в счёт (gs — A):
                // равносильный файл — то же с `/BaseFont /PdfeTest`.
                150 => {
                    let font = tt_with(ls(), "PdfeTest", 32, &diff("65 /B"));
                    c.standard(&one_code(font, code, "40", "10", "15"), TT_ENCODING)
                }
                // `.notdef` из `post` рисуется (gs — пусто): равносильный файл — глиф 0
                // того же LS через CIDFontType2 с `/CIDToGIDMap /Identity`.
                151 => {
                    let page = Page::new(
                        60.0,
                        60.0,
                        vec![cid2("Identity-H", "")],
                        format!("BT /F0 40 Tf 10 15 Td {} Tj ET", codes(&[0])),
                    );
                    c.standard(&page, TT_ENCODING)
                }
                _ => c,
            }
        })
        .collect()
}

/// e9: ширины простых шрифтов (153–161): LS «AHII» 20 pt в `Td 10,3 15`.
fn e9() -> Vec<Case> {
    let base = |keys: &str| {
        FontDef::simple(
            "TrueType",
            "PdfeTest",
            &format!("/Encoding /WinAnsiEncoding {keys}"),
            32,
            Some(Program::truetype(ls())),
        )
    };
    let many = vec!["700"; 256].join(" ");
    let rows: Vec<(u32, FontDef)> = vec![
        (
            153,
            base("/FirstChar 65 /LastChar 73 /Widths [1000 0 0 0 0 0 0 500 250]"),
        ),
        (154, base("/FirstChar 65 /LastChar 66 /Widths [667 667]")),
        (
            155,
            base("/FirstChar 65 /LastChar 73 /Widths [600 600 600]"),
        ),
        (
            156,
            base("/FirstChar 65 /LastChar 73 /Widths [667 0 0 0 0 0 0 /x 278]"),
        ),
        (157, base("")),
        (
            158,
            base(&format!("/FirstChar 80 /LastChar 70 /Widths [{many}]")),
        ),
        (
            159,
            base("/FirstChar 65 /LastChar 73 /Widths [667 0 0 0 0 0 0 722 278 500 500 500]"),
        ),
        (
            160,
            base("/FirstChar 65 /LastChar 73 /Widths [-300 0 0 0 0 0 0 722 278]"),
        ),
        (
            161,
            base("/FirstChar 65 /LastChar 73 /Widths [1000.7 0 0 0 0 0 0 500.3 278]"),
        ),
    ];
    rows.into_iter()
        .map(|(n, font)| {
            let page = Page::new(
                100.0,
                40.0,
                vec![font],
                format!("BT /F0 20 Tf 10.3 15 Td {} ET", tj("AHII")),
            );
            case(format!("§19-{n}"), &page, &[72], Expect::Match)
        })
        .collect()
}

/// CIDFontType2 из LS (GID как у §19): Identity-H или -V, ключи потомка.
pub fn cid2(encoding: &str, keys: &str) -> FontDef {
    FontDef::Type0 {
        encoding: format!("/{encoding}"),
        descendant: format!("/Subtype /CIDFontType2 /CIDToGIDMap /Identity {keys}"),
        program: Some(Program::truetype(ls())),
    }
}

/// Двухбайтовые коды строкой PDF.
pub fn codes(cids: &[u16]) -> String {
    let bytes: Vec<u8> = cids.iter().flat_map(|c| c.to_be_bytes()).collect();
    pdf_string(&bytes)
}

/// e10: CIDFontType2 (162–171).
fn e10() -> Vec<Case> {
    const A: u16 = 36;
    const B: u16 = 37;
    let show = |font: FontDef, body: String| {
        Page::new(
            100.0,
            40.0,
            vec![font],
            format!("BT /F0 20 Tf 10.3 15 Td {body} ET"),
        )
    };
    let mut v = Vec::new();
    let rows: Vec<(u32, FontDef, String)> = vec![
        (
            162,
            cid2("Identity-H", ""),
            format!("{} Tj", codes(&[A, B])),
        ),
        (
            163,
            cid2("Identity-H", "/W [36 [500] 37 37 300]"),
            format!("{} Tj", codes(&[A, B, A])),
        ),
        (
            164,
            cid2("Identity-H", "/W [31 41 700 36 [400]]"),
            format!("{} Tj", codes(&[A, B])),
        ),
        (
            165,
            cid2("Identity-H", "/DW 600"),
            format!("{} Tj", codes(&[A, B])),
        ),
        (
            168,
            cid2("Identity-H", ""),
            format!("9 Tw {} Tj", codes(&[A, 0x20, B])),
        ),
        (
            170,
            cid2("Identity-H", ""),
            format!("{} Tj", pdf_string(&[0x00, 0x24, 0x00])),
        ),
        (
            171,
            cid2("Identity-H", ""),
            format!("{} Tj", codes(&[0, A])),
        ),
    ];
    for (n, font, body) in rows {
        v.push(case(
            format!("§19-{n}"),
            &show(font, body),
            &[72],
            Expect::Match,
        ));
    }
    // 166: CIDToGIDMap меняет A и B; 167: карта 20 байт.
    let mut swap = Vec::new();
    for cid in 0u16..=B {
        let gid = match cid {
            A => B,
            B => A,
            other => other,
        };
        swap.extend_from_slice(&gid.to_be_bytes());
    }
    for (n, map, body) in [
        (166, swap, codes(&[A, B])),
        (167, vec![0u8; 20], codes(&[A, 5])),
    ] {
        let font = FontDef::Raw {
            body: "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding /Identity-H \
                   /DescendantFonts [{3} 0 R] >>"
                .into(),
            extra: vec![
                stream("", &ls()),
                stream("", &map),
                b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 4 \
                  /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                  /CapHeight 700 /StemV 80 /FontFile2 {0} 0 R >>"
                    .to_vec(),
                b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTest /CIDSystemInfo << \
                  /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {2} 0 R \
                  /CIDToGIDMap {1} 0 R >>"
                    .to_vec(),
            ],
        };
        v.push(case(
            format!("§19-{n}"),
            &show(font, format!("{body} Tj")),
            &[72],
            Expect::Match,
        ));
    }
    // 169: свой CMap-поток (бриф S1-41, посадка 2).
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def \
/CMapName /PdfeTest def /CMapType 1 def 2 begincodespacerange <00> <7F> <8000> <FFFF> \
endcodespacerange 2 begincidrange <00> <7F> 0 <8000> <FFFF> 128 endcidrange endcmap \
CMapName currentdict /CMap defineresource pop end end";
    let font = FontDef::Type0 {
        encoding: "STREAM".into(),
        descendant: "/Subtype /CIDFontType2 /CIDToGIDMap /Identity".into(),
        program: Some(Program::truetype(ls())),
    };
    let font = with_cmap_stream(font, cmap);
    v.push(case(
        "§19-169",
        &show(
            font,
            format!("9 Tw {} Tj", pdf_string(&[0x41, 0x20, 0x42, 0x80, 0x41])),
        ),
        &[72],
        Expect::Match,
    ));
    v
}

/// Type0 с CMap-потоком `cmap` вместо имени `/Encoding`.
fn with_cmap_stream(font: FontDef, cmap: &[u8]) -> FontDef {
    let FontDef::Type0 {
        descendant,
        program,
        ..
    } = font
    else {
        return font;
    };
    let program = program.unwrap();
    FontDef::Raw {
        body: "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding {0} 0 R \
               /DescendantFonts [{3} 0 R] >>"
            .into(),
        extra: vec![
            stream(
                "/Type /CMap /CMapName /PdfeTest /CIDSystemInfo << /Registry (Adobe) \
                    /Ordering (Identity) /Supplement 0 >>",
                cmap,
            ),
            stream(&program.dict, &program.data),
            b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 4 \
              /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
              /CapHeight 700 /StemV 80 /FontFile2 {1} 0 R >>"
                .to_vec(),
            format!(
                "<< /Type /Font {descendant} /BaseFont /PdfeTest /CIDSystemInfo << \
                 /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                 /FontDescriptor {{2}} 0 R >>"
            )
            .into_bytes(),
        ],
    }
}

/// e11, e12: невстроенные и битые (172–189); рецепт с картой (Р13).
fn e11_e12() -> Vec<Case> {
    let mut v = Vec::new();
    let text = "Hamburgefonstiv";
    let widths = || {
        // Ширины Liberation Sans — те же, что даст карта.
        let FontDef::Simple { keys, .. } = ls_font() else {
            unreachable!()
        };
        keys
    };
    let unembedded = |subtype: &'static str, base: &str, flags: Option<u32>| FontDef::Simple {
        subtype,
        base: base.into(),
        keys: widths(),
        flags,
        program: None,
    };
    let show = |font: FontDef| {
        Page::new(
            200.0,
            40.0,
            vec![font],
            format!("BT /F0 20 Tf 10.3 15 Td {} ET", tj(text)),
        )
    };
    let rows: Vec<(u32, FontDef, u32, Expect)> = vec![
        (
            172,
            unembedded("Type1", "Helvetica", Some(32)),
            72,
            Expect::Match,
        ),
        (
            173,
            unembedded("TrueType", "Arial", Some(32)),
            72,
            Expect::Match,
        ),
        (
            174,
            unembedded("TrueType", "Georgia", Some(34)),
            72,
            Expect::Match,
        ),
        (
            175,
            unembedded("Type1", "FooBarSerif", Some(2)),
            72,
            Expect::Match,
        ),
        (
            176,
            unembedded("Type1", "FooBarFixed", Some(1)),
            72,
            Expect::Match,
        ),
        (
            177,
            unembedded("Type1", "FooBarSB", Some(2 + 0x40000)),
            72,
            Expect::Match,
        ),
        (
            178,
            unembedded("Type1", "FooBarI", Some(0x40)),
            72,
            Expect::Match,
        ),
        (
            179,
            unembedded("Type1", "FooBar-Bold", Some(32)),
            72,
            Expect::Match,
        ),
        (
            180,
            unembedded("Type1", "FooBarNoFD", None),
            72,
            Expect::Match,
        ),
        (
            185,
            unembedded("TrueType", "Helvetica", Some(32)),
            150,
            Expect::Match,
        ),
        (
            186,
            unembedded("Type1", "Helvetica", Some(32)),
            150,
            Expect::Match,
        ),
        (
            187,
            unembedded("Type1", "FooBar", Some(32)),
            150,
            Expect::Match,
        ),
        (
            188,
            unembedded("TrueType", "Arial", Some(32)),
            150,
            Expect::Match,
        ),
        (
            189,
            FontDef::Simple {
                subtype: "Type1",
                base: "Helvetica".into(),
                keys: "/Encoding /WinAnsiEncoding".into(),
                flags: Some(32),
                program: None,
            },
            150,
            Expect::Match,
        ),
    ];
    for (n, font, dpi, expect) in rows {
        v.push(case(format!("§19-{n}"), &show(font), &[dpi], expect).unembedded());
    }
    // 181–183: битые программы — «Илья: битая программа»; 184 — TrueType в FontFile.
    let data = ls();
    let broken: Vec<(u32, Program, Expect)> = vec![
        (
            181,
            Program::truetype(Arc::from(&b"this is not a font program at all"[..])),
            Expect::NotReady(ILYA),
        ),
        (
            182,
            Program::truetype(Arc::from(&data[..data.len() / 3])),
            Expect::NotReady(ILYA),
        ),
        (
            183,
            Program::truetype(Arc::from(&b""[..])),
            Expect::NotReady(ILYA),
        ),
        (
            184,
            Program {
                key: "FontFile",
                dict: String::new(),
                data: data.clone(),
            },
            Expect::Match,
        ),
    ];
    for (n, program, expect) in broken {
        let font = FontDef::Simple {
            subtype: "TrueType",
            base: "PdfeTest".into(),
            keys: widths(),
            flags: Some(32),
            program: Some(program),
        };
        v.push(case(format!("§19-{n}"), &show(font), &[72], expect));
    }
    v
}

/// e13: некэшированный глиф у края (190–194); страница 200 × 150 pt.
fn e13() -> Vec<Case> {
    let rows: [(u32, u32, &str, &str); 5] = [
        (190, 180, "-20", "20"),
        (191, 180, "20", "20"),
        (192, 100, "-12", "20"),
        (193, 180, "30", "100"),
        (194, 100, "30", "110"),
    ];
    rows.iter()
        .map(|&(n, size, x, y)| {
            let page = Page::new(
                200.0,
                150.0,
                vec![ls_font()],
                format!("BT /F0 1 Tf {size} 0 0 {size} {x} {y} Tm {} ET", tj("i")),
            );
            case(format!("§19-{n}"), &page, &[72], Expect::Match)
        })
        .collect()
}

/// e14: кодировки Type 1 (195–206): `t1.pfb`, встроенная 65 → B.
fn e14() -> Vec<Case> {
    let font = |base: &str, flags: u32, keys: &str| {
        FontDef::simple(
            "Type1",
            base,
            keys,
            flags,
            Some(Program::type1(fixture("t1.pfb"))),
        )
        .with_widths(32, 255)
    };
    let diff = |d: &str| format!("/Encoding << /Type /Encoding /Differences [{d}] >>");
    let rows: Vec<(u32, FontDef, u8)> = vec![
        (195, font("PdfeTest", 32, ""), 0x41),
        (
            196,
            font("PdfeTest", 32, "/Encoding /WinAnsiEncoding"),
            0x41,
        ),
        (197, font("PdfeTest", 32, &diff("65 /H")), 0x42),
        (198, font("PdfeTest", 4, &diff("65 /H")), 0x42),
        (199, font("PdfeTest", 4, &diff("65 /H")), 0x41),
        (200, font("Symbol", 32, "/Encoding /WinAnsiEncoding"), 0x41),
        (201, font("PdfeTest", 32, &diff("65 /Q")), 0x41),
        (202, font("PdfeTest", 32, &diff("65 /afii10024")), 0x41),
        (203, font("PdfeTest", 32, &diff("65 /uni00C0")), 0x41),
        (204, font("PdfeTest", 32, &diff("65 /Agrave")), 0x41),
        (205, font("PdfeTest", 32, &diff("65 (x) /H")), 0x41),
        (206, font("PdfeTest", 32, &diff("-1 /H /H")), 0x41),
    ];
    // Равносильные файлы (стандарт сильнее gs): 197 — `/Differences` с именем встроенной
    // кодировки; 200 — без имени Symbol; 203, 204 — `/.notdef` явно; 206 — без
    // `/Encoding` (код 0x41 — встроенная).
    let equivalent = |n: u32| -> Option<(FontDef, &'static str)> {
        Some(match n {
            197 => (font("PdfeTest", 32, &diff("65 /H 66 /C")), T1_BASE),
            200 => (font("PdfeTest", 32, "/Encoding /WinAnsiEncoding"), T1_NAMED),
            203 | 204 => (font("PdfeTest", 32, &diff("65 /.notdef")), T1_NOTDEF),
            206 => (font("PdfeTest", 32, ""), T1_BASE),
            _ => return None,
        })
    };
    rows.into_iter()
        .map(|(n, font, code)| {
            let page = one_code(font, code, "30", "10", "15");
            let c = case(format!("§19-{n}"), &page, &[72], Expect::Match);
            match equivalent(n) {
                Some((font, clause)) => c.standard(&one_code(font, code, "30", "10", "15"), clause),
                None => c,
            }
        })
        .collect()
}

/// e15: ошибки байткода (207–212).
fn e15() -> Vec<Case> {
    let rows: [(u32, &str, f64); 6] = [
        (207, "e15-glyph-0x28", 9.0),
        (208, "e15-glyph-0x28", 13.0),
        (209, "e15-glyph-0x28", 20.0),
        (210, "e15-glyph-pop", 13.0),
        (211, "e15-prep-0x28", 9.0),
        (212, "e15-prep-0x28", 20.0),
    ];
    rows.iter()
        .map(|&(n, file, size)| {
            let font = FontDef::tt(fixture(&format!("{file}.ttf")));
            let page = line(font, "nooo", size, 10.3, 20.0);
            case(format!("§19-{n}"), &page, &[72], Expect::Match)
        })
        .collect()
}

/// e17: вертикальное письмо (221–229). Страница 100 × 170 pt.
fn e17() -> Vec<Case> {
    let mut v = Vec::new();
    let abh = codes(&[36, 37, 43]);
    let rows: [(u32, &str, &str, &str); 7] = [
        (221, "", "20", "1 0 0 1 40.3 150.6"),
        (222, "/W [36 [600 700]]", "20", "1 0 0 1 40.3 150.6"),
        (223, "/DW2 [800 -1200]", "20", "1 0 0 1 40.3 150.6"),
        (224, "/W2 [37 37 -900 300 700]", "20", "1 0 0 1 40.3 150.6"),
        (
            225,
            "/W2 [36 [-800 250 650 -700 100 500]]",
            "20",
            "1 0 0 1 40.3 150.6",
        ),
        (226, "", "20", "0.866025 0.5 -0.5 0.866025 40.3 150.6"),
        (227, "", "13.3", "1 0 0 1 40.37 150.21"),
    ];
    for (n, keys, size, tm) in rows {
        let page = Page::new(
            100.0,
            170.0,
            vec![cid2("Identity-V", keys)],
            format!("BT /F0 {size} Tf {tm} Tm {abh} Tj ET"),
        );
        v.push(case(format!("§19-{n}"), &page, &[72, 300], Expect::Match));
    }
    // 228, 229: случайные кегли, положения и повороты.
    let ahbo = codes(&[36, 43, 37, 82]);
    let mut rng = Lcg(228);
    for k in 0..24 {
        let size = rng.grid(6.0, 30.0);
        let (x, y) = (rng.grid(10.0, 80.0), rng.grid(100.0, 160.0));
        let page = Page::new(
            100.0,
            170.0,
            vec![cid2("Identity-V", "/DW2 [873 -1013]")],
            format!("BT /F0 {size} Tf 1 0 0 1 {x} {y} Tm {ahbo} Tj ET"),
        );
        v.push(case(
            format!("§19-228-{k}"),
            &page,
            &[72, 300, 600],
            Expect::Match,
        ));
    }
    let mut rng = Lcg(229);
    for k in 0..16 {
        let size = rng.grid(6.0, 30.0);
        let (s, c) = (rng.unit() * std::f64::consts::TAU).sin_cos();
        let (x, y) = (rng.grid(30.0, 70.0), rng.grid(90.0, 140.0));
        let tm = format!(
            "{} {} {} {} {x} {y}",
            fmt(round6(c)),
            fmt(round6(s)),
            fmt(round6(-s)),
            fmt(round6(c))
        );
        let page = Page::new(
            100.0,
            170.0,
            vec![cid2("Identity-V", "/DW2 [873 -1013]")],
            format!("BT /F0 {size} Tf {tm} Tm {ahbo} Tj ET"),
        );
        v.push(case(
            format!("§19-229-{k}"),
            &page,
            &[72, 300],
            Expect::Match,
        ));
    }
    v
}

/// e18: `TJ` и цепочки `Tj` (230–231): 10 случайных строк каждая.
fn e18() -> Vec<Case> {
    let mut v = Vec::new();
    let mut rng = Lcg(230);
    for k in 0..10 {
        let size = rng.grid(5.0, 13.0);
        let tz = if rng.below(2) == 0 { "87.5" } else { "100" };
        let tc = rng.decimal(-0.21, 0.37);
        let mut items = Vec::new();
        for part in ["Ha", "mb", "ur", "ge", "fo", "ns"] {
            items.push(pdf_string(part.as_bytes()));
            items.push(format!("{}", rng.below(801) as i64 - 400));
        }
        let page = Page::new(
            150.0,
            40.0,
            vec![ls_font()],
            format!(
                "BT /F0 {size} Tf {tz} Tz {tc} Tc 10.3 15 Td [{}] TJ ET",
                items.join(" ")
            ),
        );
        v.push(case(
            format!("§19-230-{k}"),
            &page,
            &[72, 300, 600],
            Expect::Match,
        ));
    }
    let mut rng = Lcg(231);
    for k in 0..10 {
        let size = rng.grid(5.0, 13.0);
        let tz = if rng.below(2) == 0 { "87.5" } else { "100" };
        let tc = rng.decimal(-0.21, 0.37);
        let shows: Vec<String> = ["Ha", "mb", "ur", "ge", "fo", "ns"]
            .iter()
            .map(|p| tj(p))
            .collect();
        let page = Page::new(
            150.0,
            40.0,
            vec![ls_font()],
            format!(
                "BT /F0 {size} Tf {tz} Tz {tc} Tc 10.3 15 Td {} ET",
                shows.join(" ")
            ),
        );
        v.push(case(
            format!("§19-231-{k}"),
            &page,
            &[72, 300, 600],
            Expect::Match,
        ));
    }
    v
}

// ---------- семейства ----------

fn families() -> Vec<Case> {
    crate::families::all()
}

/// Подстановка невстроенных простых шрифтов вне карты (бриф S1-41, Р6, А4): файл карты по
/// флагам, псевдоним `Helv`, префикс подмножества — по флагам, подгонка ширины при узких
/// `/Widths` (ширины Liberation Sans × f), без `/Widths`; сумма ширин подгонки 0 — без
/// подгонки (ревью диффа посадки 1, М1); `Symbol` — подстановка Type 1 S1-74 (эталон с
/// символьными шрифтами в рецепте; имя кодировки gs не применяет — равносильный файл со
/// словарём `/BaseEncoding`), `ABCDEF+ZapfDingbats` — по флагам (бриф S1-74, Р5).
fn s141_substitute() -> Vec<Case> {
    let FontDef::Simple { keys, .. } = ls_font() else {
        unreachable!()
    };
    // Ширины Liberation Sans × f, округлённые до целого (`/Encoding` — как у `ls_font`).
    let scaled = |f: f64| -> String {
        let (head, tail) = keys.split_once("/Widths [").unwrap();
        let (list, rest) = tail.split_once(']').unwrap();
        let list: Vec<String> = list
            .split_whitespace()
            .map(|w| format!("{}", (w.parse::<f64>().unwrap() * f).round()))
            .collect();
        format!("{head}/Widths [{}]{rest}", list.join(" "))
    };
    // Ширины подгонки в сумме 0 (ревью диффа посадки 1, М1): у кодов 97…122 — 500, у кода
    // 96 (в показе его нет) — −13 000, прочие — Liberation Sans. Ширины кратны 1/8 кегля:
    // сумма 0 точна и в долях кегля (`measurements.md`, «Ревью диффа посадки 1»).
    let zero_sum = || -> String {
        let (head, tail) = keys.split_once("/Widths [").unwrap();
        let (list, rest) = tail.split_once(']').unwrap();
        let first: usize = head
            .split_once("/FirstChar ")
            .and_then(|(_, r)| r.split_whitespace().next())
            .unwrap()
            .parse()
            .unwrap();
        let list: Vec<&str> = list
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| match i + first {
                96 => "-13000",
                97..=122 => "500",
                _ => w,
            })
            .collect();
        format!("{head}/Widths [{}]{rest}", list.join(" "))
    };
    let font =
        |subtype: &'static str, base: &str, keys: String, flags: Option<u32>| FontDef::Simple {
            subtype,
            base: base.into(),
            keys,
            flags,
            program: None,
        };
    let show = |font: FontDef| {
        Page::new(
            220.0,
            40.0,
            vec![font],
            format!("BT /F0 20 Tf 10.3 15 Td {} ET", tj("Hamburgefonstiv quiz")),
        )
    };
    let rows: Vec<(&str, FontDef, Expect)> = vec![
        (
            "fit-sans",
            font("Type1", "FooBar", scaled(0.873), Some(32)),
            Expect::Match,
        ),
        (
            "fit-serif-bold",
            font("Type1", "Myriad-Bold", scaled(0.8), Some(0x40022)),
            Expect::Match,
        ),
        (
            "fit-nofd",
            font("TrueType", "FooBar", scaled(0.9), None),
            Expect::Match,
        ),
        (
            "fit-zero-sum",
            font("Type1", "FooBar", zero_sum(), Some(32)),
            Expect::Match,
        ),
        (
            "wide-bold-italic",
            font("Type1", "FooBar", scaled(1.1), Some(0x40060)),
            Expect::Match,
        ),
        (
            "no-widths-mono",
            font(
                "TrueType",
                "FooBar",
                "/Encoding /WinAnsiEncoding".into(),
                Some(33),
            ),
            Expect::Match,
        ),
        (
            "prefix-flags",
            font("Type1", "ABCDEF+Helvetica-Bold", scaled(1.0), Some(32)),
            Expect::Match,
        ),
        (
            "helv-alias",
            font("Type1", "Helv", scaled(0.8), Some(0x40022)),
            Expect::Match,
        ),
        (
            "symbolic-flag",
            font("TrueType", "Wingdings-Regular", scaled(1.0), Some(4)),
            Expect::Match,
        ),
        (
            "symbol",
            font("Type1", "Symbol", scaled(1.0), None),
            Expect::Match,
        ),
        (
            "zapf-prefix",
            font("Type1", "ABCDEF+ZapfDingbats", scaled(1.0), Some(4)),
            Expect::Match,
        ),
    ];
    // Symbol (бриф S1-74, шаг 6): `/Encoding /WinAnsiEncoding` gs у подстановки Type 1 не
    // применяет (`measurements.md` S1-74, §1.1), словарь с `/BaseEncoding` — применяет.
    let base = scaled(1.0).replace(
        "/Encoding /WinAnsiEncoding",
        "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding >>",
    );
    let symbol = show(font("Type1", "Symbol", base, None));
    // Чтение gs (S1-74, A3 (б)): та же страница без `/Encoding`.
    let no_encoding = scaled(1.0).replace("/Encoding /WinAnsiEncoding", "");
    let reading = show(font("Type1", "Symbol", no_encoding, None));
    rows.into_iter()
        .map(|(name, font, expect)| {
            let c = case(
                format!("S1-41-{name}"),
                &show(font),
                &[72, 300, 600],
                expect,
            )
            .unembedded();
            match name {
                "symbol" => c
                    .symbolic()
                    .standard(&symbol, T1_BUILTIN)
                    .gs_reading(&reading),
                _ => c,
            }
        })
        .collect()
}

// ---------- S1-41, посадка 2: CMap (А2, А3) ----------

/// CMap случая: имя `/X` или поток (ключи словаря сверх обязательных, тело; `{5}` в
/// ключах — второй поток `base`, основа `/UseCMap`).
enum CMapSrc {
    Name(&'static str),
    Stream {
        dict: &'static str,
        body: String,
        base: Option<String>,
    },
}

/// Тело CMap-потока вокруг записей.
fn cmap_body(records: &str) -> String {
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def \
         /CMapName /PdfeTest def /CMapType 1 def\n{records}\nendcmap CMapName currentdict \
         /CMap defineresource pop end end"
    )
}

/// Type0 с CMap `src`; потомок — Liberation Sans CIDFontType2 с ROS `ros`,
/// `CIDToGIDMap`: CID c → GID 3 + c mod 2600 (глиф есть у любого CID до 65 535); ключи
/// потомка `keys` (`/W`, `/DW`, `/W2`, `/DW2`).
fn cmap_font(src: CMapSrc, ros: Ros, keys: &str) -> FontDef {
    let mut map = Vec::with_capacity(2 * 65_536);
    for cid in 0..65_536u32 {
        map.extend_from_slice(&((3 + cid % 2600) as u16).to_be_bytes());
    }
    let (encoding, cmap, base) = match src {
        CMapSrc::Name(name) => (format!("/{name}"), b"null".to_vec(), b"null".to_vec()),
        CMapSrc::Stream { dict, body, base } => (
            "{0} 0 R".to_string(),
            stream(
                &format!(
                    "/Type /CMap /CMapName /PdfeTest /CIDSystemInfo << /Registry (Adobe) \
                     /Ordering (Identity) /Supplement 0 >> {dict}"
                ),
                body.as_bytes(),
            ),
            base.map_or(b"null".to_vec(), |b| {
                stream(
                    "/Type /CMap /CMapName /PdfeBase /CIDSystemInfo << /Registry (Adobe) \
                     /Ordering (Identity) /Supplement 0 >>",
                    b.as_bytes(),
                )
            }),
        ),
    };
    let (reg, ord, sup) = ros;
    FontDef::Raw {
        body: format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding {encoding} \
             /DescendantFonts [{{3}} 0 R] >>"
        ),
        extra: vec![
            cmap,
            stream("", &ls()),
            b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 4 \
              /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
              /CapHeight 700 /StemV 80 /FontFile2 {1} 0 R >>"
                .to_vec(),
            format!(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTest /CIDSystemInfo << \
                 /Registry ({reg}) /Ordering ({ord}) /Supplement {sup} >> \
                 /FontDescriptor {{2}} 0 R /CIDToGIDMap {{4}} 0 R {keys} >>"
            )
            .into_bytes(),
            stream("", &map),
            base,
        ],
    }
}

/// Регистр, порядок и дополнение `/CIDSystemInfo` потомка.
type Ros = (&'static str, &'static str, u32);
/// Случай: имя, CMap, ROS потомка, ключи потомка, коды строки (hex через пробел).
type CMapRow = (&'static str, CMapSrc, Ros, &'static str, &'static str);

const IDENTITY: (&str, &str, u32) = ("Adobe", "Identity", 0);
const JAPAN1: (&str, &str, u32) = ("Adobe", "Japan1", 6);
const GB1: (&str, &str, u32) = ("Adobe", "GB1", 5);
/// Текст `pdf.by_standard` неверного кода CMap — пункт стандарта.
pub const CMAP_CODE: &str = "ISO 32000-1 §9.7.6.2–9.7.6.3";

fn hexs(codes: &str) -> String {
    format!("<{}>", codes.replace(' ', ""))
}

/// А2, А3 брифа S1-41: деление строки, потоки, `usecmap`, `Tw`, WMode, ширины по CID —
/// побайтно как gs (замеры 2.1); неверные коды — по стандарту, эталон gs — тот же
/// текст CID в `Identity-H`.
fn cmaps() -> Vec<Case> {
    let mixed = "2 begincodespacerange <00> <7F> <8040> <9FFC> endcodespacerange \
                 3 begincidrange <00> <7F> 1 <8040> <80FC> 200 <8140> <81FC> 400 endcidrange";
    let byte = "1 begincodespacerange <00> <FF> endcodespacerange ";
    let stream_of = |records: &str| CMapSrc::Stream {
        dict: "",
        body: cmap_body(records),
        base: None,
    };
    let horizontal = |font: FontDef, body: String| {
        Page::new(
            100.0,
            40.0,
            vec![font],
            format!("BT /F0 12 Tf 2.3 15 Td {body} ET"),
        )
    };
    let vertical = |font: FontDef, body: String| {
        Page::new(
            40.0,
            100.0,
            vec![font],
            format!("BT /F0 12 Tf 14.3 90 Td {body} ET"),
        )
    };
    let mut v = Vec::new();
    let push = |v: &mut Vec<Case>, name: &str, page: Page, expect: Expect| {
        v.push(case(format!("S1-41-cmap-{name}"), &page, &[72], expect));
    };
    let rows: Vec<CMapRow> = vec![
        ("mixed", stream_of(mixed), IDENTITY, "", "41 8041 42 8150"),
        (
            "partial-a",
            stream_of(
                "2 begincodespacerange <8140> <81FE> <A1A1A1> <A1FEFE> endcodespacerange \
                 2 begincidrange <8140> <81FE> 100 <A1A1A1> <A1A1FE> 1000 endcidrange",
            ),
            IDENTITY,
            "",
            "FFFF 8141",
        ),
        (
            "partial-b",
            stream_of(
                "2 begincodespacerange <8140> <817E> <8180A1> <81FEFE> endcodespacerange \
                 2 begincidrange <8140> <817E> 100 <8180A1> <8180FE> 2000 endcidrange",
            ),
            IDENTITY,
            "",
            "818041 8141 8142",
        ),
        ("tail", stream_of(mixed), IDENTITY, "", "41 42 80"),
        (
            "notdef",
            stream_of(&format!(
                "{byte}1 beginnotdefrange <00> <1F> 5 endnotdefrange \
                 1 beginnotdefchar <7F> 9 endnotdefchar 1 begincidrange <20> <7E> 10 endcidrange"
            )),
            IDENTITY,
            "",
            // Замер 2.1 `05 41 80` (80 — верный код без записи, gs = стандарт, без
            // `pdf.by_standard`) и `notdefchar` 7F.
            "05 41 7F 80",
        ),
        (
            "overlap",
            stream_of(&format!(
                "{byte}2 begincidrange <20> <7E> 10 <41> <45> 500 endcidrange \
                 1 begincidchar <46> 900 endcidchar"
            )),
            IDENTITY,
            "",
            "41 42 46 47",
        ),
        (
            "rect",
            stream_of(
                "1 begincodespacerange <8140> <82FE> endcodespacerange \
                 1 begincidrange <8140> <8250> 1000 endcidrange",
            ),
            IDENTITY,
            "",
            "8145 8245 8150 8250",
        ),
        (
            "lohi",
            stream_of(&format!(
                "{byte}3 begincidrange <50> <40> 100 <20> <7E> 10 <20> <007E> 300 endcidrange"
            )),
            IDENTITY,
            "",
            "45 50",
        ),
        (
            "five",
            stream_of(
                "2 begincodespacerange <00> <7F> <8000000000> <80FFFFFFFF> endcodespacerange \
                 2 begincidrange <00> <7F> 1 <8000000041> <8000000045> 300 endcidrange",
            ),
            IDENTITY,
            "",
            "41 8000000041 42",
        ),
        (
            "usecmap",
            stream_of("/90ms-RKSJ-H usecmap 1 begincidrange <8140> <8140> 300 endcidrange"),
            JAPAN1,
            "",
            "41 824F 8140",
        ),
        // Основа `Identity-H` (ISO 32000-1, табл. 118, 120; ревью диффа посадки 2, Ж1):
        // gs берёт её и перекрывает записью потока.
        (
            "use-identity",
            stream_of("/Identity-H usecmap 1 begincidchar <0025> 40 endcidchar"),
            IDENTITY,
            "",
            "0024 0025 0026",
        ),
        (
            "usekey",
            CMapSrc::Stream {
                dict: "/UseCMap /90ms-RKSJ-H",
                body: cmap_body("1 begincidrange <8140> <8140> 300 endcidrange"),
                base: None,
            },
            JAPAN1,
            "",
            "41 824F 8140",
        ),
        (
            "usekey-stream",
            CMapSrc::Stream {
                dict: "/UseCMap {5} 0 R",
                body: cmap_body("1 begincidchar <42> 777 endcidchar"),
                base: Some(cmap_body(mixed)),
            },
            IDENTITY,
            "",
            "41 42 8041",
        ),
        (
            "rksj",
            CMapSrc::Name("90ms-RKSJ-H"),
            JAPAN1,
            "",
            "41 824F A1 8140 5C",
        ),
        (
            "gbk2k",
            CMapSrc::Name("GBK2K-H"),
            GB1,
            "",
            "41 8140 81308436 82369435",
        ),
        (
            "w-unijis",
            CMapSrc::Name("UniJIS-UCS2-H"),
            JAPAN1,
            "/W [34 [600] 35 35 300 34 34 900] /DW 700",
            "0041 0042 0043",
        ),
        (
            "w-rksj",
            CMapSrc::Name("90ms-RKSJ-H"),
            JAPAN1,
            "/W [264 [400 500]] /DW 800",
            "41 42 8140",
        ),
        (
            "wmode-dict",
            CMapSrc::Stream {
                dict: "/WMode 1",
                body: cmap_body(&format!("{byte}1 begincidrange <00> <FF> 1 endcidrange")),
                base: None,
            },
            IDENTITY,
            "",
            "41 42 43",
        ),
        (
            "usecmap-v",
            stream_of("/90ms-RKSJ-V usecmap"),
            JAPAN1,
            "",
            "8141 8142 41",
        ),
    ];
    for (name, src, ros, keys, codes) in rows {
        let font = cmap_font(src, ros, keys);
        push(
            &mut v,
            name,
            horizontal(font, format!("{} Tj", hexs(codes))),
            Expect::Match,
        );
    }
    // `Tw` — у однобайтового кода 32 (90ms-RKSJ-H: 1 и 2 байта).
    let font = cmap_font(CMapSrc::Name("90ms-RKSJ-H"), JAPAN1, "");
    push(
        &mut v,
        "tw",
        horizontal(font, format!("9 Tw {} Tj", hexs("41 20 42 8140"))),
        Expect::Match,
    );
    // Вертикаль: `/WMode 1` тела, `-V` с `/W2`, `/DW2` и без.
    let verticals: Vec<CMapRow> = vec![
        (
            "wmode-body",
            stream_of(&format!(
                "{byte}/WMode 1 def 1 begincidrange <00> <FF> 1 endcidrange"
            )),
            IDENTITY,
            "",
            "41 42 43",
        ),
        (
            "v",
            CMapSrc::Name("UniJIS-UCS2-V"),
            JAPAN1,
            "",
            "0041 3001 3002 0042",
        ),
        (
            "v-w2",
            CMapSrc::Name("UniJIS-UCS2-V"),
            JAPAN1,
            "/W [34 [600]] /W2 [34 [-700 300 800] 7887 7888 -1100 400 900] /DW2 [850 -950]",
            "0041 3001 3002 0042",
        ),
        (
            "rksj-v",
            CMapSrc::Name("90ms-RKSJ-V"),
            JAPAN1,
            "/DW 900",
            "8141 41 8142",
        ),
        // Контроль: те же CID, что у `v`, через `Identity-V`.
        (
            "v-identity",
            CMapSrc::Name("Identity-V"),
            JAPAN1,
            "",
            "0022 1ECF 1ED0 0023",
        ),
    ];
    for (name, src, ros, keys, codes) in verticals {
        let font = cmap_font(src, ros, keys);
        push(
            &mut v,
            name,
            vertical(font, format!("{} Tj", hexs(codes))),
            Expect::Match,
        );
        // При 150 dpi вертикаль `/DW2` по умолчанию расходится с gs на краевых пикселях
        // («с допуском») и у `Identity-V` тех же CID — до S1-41 этот путь при 150 dpi не
        // сверялся (строка очереди 2026-12-02); здесь — 72, 300, 600.
        if let Some(last) = v.last_mut() {
            last.dpis.retain(|&dpi| dpi != 150);
        }
    }
    // Неизвестная CMap и битый поток — отказ шрифта (Р5): gs подменяет шрифт. Отказ видит
    // перепись до прохода (ревью диффа посадки 2, М3) — «gs рисует, мы нет» (там же, п. 6).
    let unknown = cmap_font(CMapSrc::Name("UniAKR-UTF16-H"), IDENTITY, "");
    push(
        &mut v,
        "unknown",
        horizontal(unknown, "<0041> Tj".into()),
        Expect::NotReady(GS_ONLY),
    );
    let broken = cmap_font(
        CMapSrc::Stream {
            dict: "",
            body: format!("begincmap {byte}1 begincidrange <00> <7F> 1"),
            base: None,
        },
        IDENTITY,
        "",
    );
    push(
        &mut v,
        "broken",
        horizontal(broken, "<4142> Tj".into()),
        Expect::NotReady(GS_ONLY),
    );
    // Неверные и неотображённые коды — по стандарту; эталон gs — CID по стандарту в
    // `Identity-H` (тот же потомок, `/DW` — те же позиции).
    let standard: Vec<(&str, String, &str, &[u16])> = vec![
        (
            "std-tie",
            "2 begincodespacerange <8140> <817E> <81A0A1> <81FEFE> endcodespacerange \
             2 begincidrange <8140> <817E> 100 <81A0A1> <81A0FE> 2000 endcidrange"
                .into(),
            "8130 8141",
            &[0, 101],
        ),
        (
            "std-unmapped",
            "3 begincodespacerange <00> <7F> <81308130> <8139FE39> <8140> <81FE> \
             endcodespacerange 1 begincidrange <00> <7F> 1 endcidrange"
                .into(),
            "81308130 41",
            &[0, 66],
        ),
        (
            "std-space",
            "2 begincodespacerange <00> <7F> <8040> <81A0> endcodespacerange \
             1 begincidrange <00> <7F> 1 endcidrange 1 begincidchar <80B0> 500 endcidchar"
                .into(),
            "80B0 41",
            &[0, 66],
        ),
    ];
    for (name, records, string, cids) in standard {
        let font = cmap_font(stream_of(&records), IDENTITY, "");
        let page = horizontal(font, format!("{} Tj", hexs(string)));
        let same = horizontal(
            cmap_font(CMapSrc::Name("Identity-H"), IDENTITY, ""),
            format!("{} Tj", codes(cids)),
        );
        v.push(
            case(format!("S1-41-cmap-{name}"), &page, &[72], Expect::Match)
                .standard(&same, CMAP_CODE),
        );
    }
    v
}
