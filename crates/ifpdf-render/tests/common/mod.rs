//! Общее для тестов рендера: построитель PDF, чтение чисел как gs, генератор, сторона
//! `gsref` (растр, хеш пластин, эталон gs).
#![allow(dead_code)]

pub mod robust;
pub mod shared;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Bits, Plates, Samples};

/// Имена (а) S1-50 Ц5а — пустое, `N`, `No`, `Non`. В наборах с эталонами gs они — средство
/// пути запасного (`/Separation /Non …`): по стандарту это краски со своей пластиной
/// (ISO 32000-2 §8.6.6.4), у gs — запасное. Строка ведёт их краской, которой нет на
/// устройстве (`Options::unavailable`): путь движка тот же, что у gs, числа прежние. Где
/// имя — предмет строки, `unavailable` не ставится.
pub const NAMES_MEANS: [&[u8]; 4] = [b"", b"N", b"No", b"Non"];

/// [`NAMES_MEANS`] для `Options::unavailable`.
pub fn names_means() -> Vec<Vec<u8>> {
    NAMES_MEANS.iter().map(|name| name.to_vec()).collect()
}

/// Параметры рендера в настройке gs (бриф S1-50, посадка 1, «Инфраструктура» (б)): всё, что
/// сравнивается с эталоном gs, рендерит с ними — `Options::new(dpi)` и `bpc: true` (у gs
/// компенсация чёрной точки при Relative и Saturation включена, буфер группы — с ней при
/// любом ключе; `docs/tasks/S1-50/measurements.md`, сцена 13). Где эталона gs нет —
/// умолчание `Options::new`.
pub fn gs_options(dpi: u32) -> ifpdf_render::Options {
    let mut options = ifpdf_render::Options::new(dpi);
    options.bpc = true;
    options
}

/// Строка набора с эталоном gs, ушедшая из «совпал» по виду S1-50 (бриф S1-50, «Принцип»,
/// «Наборы с эталонами gs»; вариант ожидания по строке): в TSV у строки остаётся хеш gs.
/// Проверка ([`kind_row_check`]): свой хеш ≠ хешу файла; `color_gs_differs[вид] > 0`;
/// рендер с этим видом в наборе (прочие поля — как у строки) = хешу файла.
#[allow(dead_code)]
pub struct KindRow {
    /// Имя случая (страницы) набора.
    pub case: &'static str,
    /// Устройство: `tiffsep` или `psdcmyk16`.
    pub device: &'static str,
    /// Разрешение; 0 — любое разрешение набора.
    pub dpi: u32,
    pub kind: ifpdf_render::ColorKind,
    /// Ещё виды, по которым строка уходит из «совпал» (посадка 2: страница семейства §10
    /// уходит и по Ц1, и по Ц3) — тоже в наборе у рендера с видами и тоже со счётом > 0.
    pub also: &'static [ifpdf_render::ColorKind],
    /// Причина — правило стандарта против правила gs.
    pub why: &'static str,
}

/// Причина строки вида Ц2 (бриф S1-50, посадка 2).
#[allow(dead_code)]
pub const LAB_WHITE_WHY: &str = "Lab с /WhitePoint ≠ D50: XYZ по белой, линейный Bradford к D50 (ISO 32000-2 §8.6.5.4; ICC.1:2022 приложение E); gs — значения Lab как D50 без адаптации";
/// Причина строки вида Ц3 (бриф S1-50, посадка 2).
#[allow(dead_code)]
pub const CAL_WHY: &str = "CalRGB и CalGray: точная гамма, линейный Bradford к D50 (ISO 32000-2 §8.6.5.2–§8.6.5.3; ICC.1:2022 приложение E); gs — CAT02 и гамма ⌊γ·256⌋/256";

/// Строка списка варианта по ключу работы.
#[allow(dead_code)]
pub fn kind_row<'a>(
    rows: &'a [KindRow],
    case: &str,
    device: &str,
    dpi: u32,
) -> Option<&'a KindRow> {
    rows.iter()
        .find(|r| r.case == case && r.device == device && (r.dpi == 0 || r.dpi == dpi))
}

/// Параметры строки с видом строки в наборе (правило gs вида).
#[allow(dead_code)]
pub fn with_kind(options: &ifpdf_render::Options, row: &KindRow) -> ifpdf_render::Options {
    let mut options = options.clone();
    options.color_gs = options.color_gs.with(row.kind);
    for &kind in row.also {
        options.color_gs = options.color_gs.with(kind);
    }
    options
}

/// Проверка строки варианта: `own` — свой хеш по стандарту и его счёт, `kind_hash` —
/// хеш рендера с видом в наборе, `file` — хеш gs строки в TSV.
#[allow(dead_code)]
pub fn kind_row_check(
    row: &KindRow,
    own: &str,
    spent: &ifpdf_render::Spent,
    kind_hash: &str,
    file: &str,
) -> Result<(), String> {
    let kind = row.kind.name();
    if own == file {
        return Err(format!("по стандарту = gs, а строка в списке вида {kind}"));
    }
    for each in std::iter::once(row.kind).chain(row.also.iter().copied()) {
        if spent.color_gs_differs[each.index()] == 0 {
            return Err(format!(
                "≠ gs без счёта вида {}: {:?}",
                each.name(),
                spent.color_gs_differs
            ));
        }
    }
    // A kind without gs code (S1-50 C10, variant V3): no switch — the row is "by the
    // standard without gs reproduction", own ≠ gs with a count.
    if row.kind.has_gs_code() && kind_hash != file {
        return Err(format!("с видом {kind} в наборе {kind_hash} ≠ gs {file}"));
    }
    Ok(())
}

/// Сужение правила «строка „совпал“ — без записи `pdf.by_standard`» на записи S1-50 (бриф
/// S1-50, «Наборы с эталонами gs»): законна только запись «первого события» Ц1 (оценка
/// сверху); точный под-счёт Ц1 и счёт прочих видов на строке «совпал» — ошибка.
#[allow(dead_code)]
pub fn kinds_on_match(spent: &ifpdf_render::Spent) -> Option<String> {
    let gray = ifpdf_render::ColorKind::Gray.index();
    let others = spent
        .color_gs_differs
        .iter()
        .enumerate()
        .any(|(k, &n)| k != gray && n > 0);
    (spent.color.gray_exact > 0 || others).then(|| {
        format!(
            "совпадение с gs, а счёт вида S1-50 (точный Ц1 {}, виды {:?})",
            spent.color.gray_exact, spent.color_gs_differs
        )
    })
}

/// Строка «совпал» с точным под-счётом Ц1 (бриф S1-50, «Наборы с эталонами gs»; решение
/// координатора 4 третьей остановки посадки 1): счёт по правилу, а пиксели совпали с gs —
/// причина обязательна. Пиксели сверяются как у любой строки «совпал».
#[allow(dead_code)]
pub struct SameRow {
    pub case: &'static str,
    pub device: &'static str,
    /// Разрешение; 0 — любое разрешение набора.
    pub dpi: u32,
    /// Почему счёт есть, а пиксели равны.
    pub why: &'static str,
}

/// Строка списка «совпал со счётом Ц1» по ключу работы.
#[allow(dead_code)]
pub fn same_row<'a>(
    rows: &'a [SameRow],
    case: &str,
    device: &str,
    dpi: u32,
) -> Option<&'a SameRow> {
    rows.iter()
        .find(|r| r.case == case && r.device == device && (r.dpi == 0 || r.dpi == dpi))
}

/// Сужение [`kinds_on_match`] для строки [`SameRow`]: точный под-счёт Ц1 законен, а
/// обязателен (иначе строка в списке лишняя); счёт прочих видов — ошибка.
#[allow(dead_code)]
pub fn kinds_on_same(spent: &ifpdf_render::Spent) -> Option<String> {
    let gray = ifpdf_render::ColorKind::Gray.index();
    let others = spent
        .color_gs_differs
        .iter()
        .enumerate()
        .any(|(k, &n)| k != gray && n > 0);
    if others {
        return Some(format!(
            "строка «совпал со счётом Ц1», а счёт прочих видов S1-50: {:?}",
            spent.color_gs_differs
        ));
    }
    (spent.color.gray_exact == 0).then(|| {
        "строка «совпал со счётом Ц1» без точного под-счёта Ц1 — лишняя в списке".to_string()
    })
}

/// Есть ли запись `pdf.by_standard`, кроме записи «первого события» Ц1 (с ней строка
/// «совпал» законна; бриф S1-50, «Наборы с эталонами gs»).
#[allow(dead_code)]
pub fn by_standard_beyond_first(warnings: &[ifpdf_model::Warning]) -> bool {
    warnings.iter().any(|w| {
        w.code == "pdf.by_standard" && !w.text.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
    })
}

/// Есть ли запись `pdf.by_standard`, кроме обеих записей Ц1 (точного под-счёта и «первого
/// события»): строка «совпал со счётом Ц1» ([`SameRow`]) законна только с ними.
#[allow(dead_code)]
pub fn by_standard_beyond_gray(warnings: &[ifpdf_model::Warning]) -> bool {
    warnings.iter().any(|w| {
        w.code == "pdf.by_standard"
            && !w.text.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
            && !w.text.starts_with(ifpdf_render::GRAY_BY_STANDARD)
    })
}

/// «Режим gs = gs» наборов (бриф S1-50, «Принцип», «Правила gs — отдельным полем-набором
/// видов»): включённый ставит **оба** — прежние правила gs (`gs_mode`) и все виды S1-50 с
/// кодом gs ([`ifpdf_render::ColorGs::all_gs`]); выключенный — ни того, ни другого.
pub fn gs_rules(options: &mut ifpdf_render::Options, on: bool) {
    options.gs_mode = on;
    options.color_gs = if on {
        ifpdf_render::ColorGs::all_gs()
    } else {
        ifpdf_render::ColorGs::NONE
    };
}

/// Страница PDF: ключи страницы, ресурсы, содержимое и свои объекты с номера 5.
#[derive(Clone, Debug, Default)]
pub struct Pdf {
    /// Ключи словаря страницы: `/MediaBox [..] /Rotate 90 …`.
    pub page: String,
    /// Ключи узла `/Pages` (наследуемые атрибуты).
    pub pages: String,
    /// Словарь ресурсов без `<< >>`.
    pub resources: String,
    pub content: Vec<u8>,
    /// Объекты 5, 6, …: тела.
    pub objects: Vec<Vec<u8>>,
    /// Ключи каталога сверх `/Type /Pages` с пробелом впереди: ` /OCProperties <<…>>`.
    pub catalog: String,
}

impl Pdf {
    pub fn new(media: &str, content: &str) -> Pdf {
        Pdf {
            page: format!("/MediaBox [{media}]"),
            content: content.as_bytes().to_vec(),
            ..Pdf::default()
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut objects: Vec<Vec<u8>> = vec![
            format!("<< /Type /Catalog /Pages 2 0 R{} >>", self.catalog).into_bytes(),
            format!("<< /Type /Pages /Kids [3 0 R] /Count 1 {} >>", self.pages).into_bytes(),
            format!(
                "<< /Type /Page /Parent 2 0 R {} /Resources << {} >> /Contents 4 0 R >>",
                self.page, self.resources
            )
            .into_bytes(),
            stream("", &self.content),
        ];
        objects.extend(self.objects.iter().cloned());
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

/// Контуров в глифе «A» фикстуры `dots.ttf` (`docs/tasks/S1-18/method/fixtures.py`,
/// `dots`): каждый — одна точка, у пути — один `Move`.
pub const DOTS: u64 = 4_000;

/// Страница с встроенным TrueType `/F1` из фикстуры `crates/ifpdf-font/tests/fixtures/
/// dots.ttf` (код 65 — глиф из [`DOTS`] одноточечных контуров); объекты 5 и 6.
pub fn dots_pdf(media: &str, content: &str) -> Pdf {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-font/tests/fixtures/dots.ttf");
    let font = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestDots \
                     /FirstChar 65 /LastChar 65 /Widths [667] /FontDescriptor 6 0 R >> >>"
        .into();
    pdf.objects = vec![
        stream(&format!("/Length1 {}", font.len()), &font),
        b"<< /Type /FontDescriptor /FontName /PdfeTestDots /Flags 32 \
           /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
    ];
    pdf
}

/// Поток: ключи словаря и данные.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("файл открывается")
}

/// Вещественное из потока по `research/21` §1.1: целая часть — 32 бита, дробь —
/// частное двух `f32` с одним округлением на шаге 10·n + цифра, сумма во `f32`.
pub fn gs_number(token: &str) -> f32 {
    let Some((int, frac)) = token.split_once('.') else {
        return token.parse::<i64>().unwrap() as f32;
    };
    let negative = int.starts_with('-');
    let int = int.trim_start_matches(['-', '+']);
    let whole = int.bytes().fold(0i32, |n, d| {
        n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
    });
    let (mut n, mut d) = (0f32, 1f32);
    for digit in frac.bytes() {
        if n > (f32::MAX - 9.0) / 10.0 {
            break;
        }
        n = 10f32.mul_add(n, f32::from(digit - b'0'));
        d *= 10.0;
    }
    let v = whole as f32 + n / d;
    if negative { -v } else { v }
}

/// u = ⌊c·65535⌋ (`research/23` §5.2 п. 1) у числа, прочитанного как gs.
pub fn unit_of(token: &str) -> u32 {
    let c = gs_number(token).clamp(0.0, 1.0);
    (f64::from(c) * 65535.0).floor() as u32
}

/// Десятичная запись компоненты с u = ⌊c·65535⌋ ровно `u`.
pub fn component_for(u: u32) -> String {
    if u == 65535 {
        return "1".into();
    }
    for digits in [9, 10, 8, 11] {
        for shift in [0.5, 0.25, 0.75] {
            let text = format!("{:.*}", digits, (f64::from(u) + shift) / 65535.0);
            if unit_of(&text) == u {
                return text;
            }
        }
    }
    panic!("нет записи для u = {u}")
}

/// Детерминированный генератор (64-битный LCG Кнута).
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 11
    }

    /// Равномерно в [0, 1).
    pub fn unit(&mut self) -> f64 {
        self.next() as f64 / (1u64 << 53) as f64
    }

    /// Целое в [0, n).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// Число в [lo, hi) с шагом 1/256.
    pub fn grid(&mut self, lo: f64, hi: f64) -> String {
        let steps = ((hi - lo) * 256.0) as u64;
        let v = lo + self.below(steps) as f64 / 256.0;
        fmt(v)
    }

    /// Число в [lo, hi) с 2–3 знаками.
    pub fn decimal(&mut self, lo: f64, hi: f64) -> String {
        let digits = 2 + self.below(2) as usize;
        format!("{:.*}", digits, lo + (hi - lo) * self.unit())
    }
}

/// Запись числа без экспоненты и лишних нулей.
pub fn fmt(v: f64) -> String {
    let mut s = format!("{v:.10}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".into() } else { s }
}

// ---------- профили (бриф S1-15, Р13) ----------

pub const GREY: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");
pub const SRGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
pub const ISOCOATED: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
pub const CGATS: &[u8] =
    include_bytes!("../../../ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc");
pub const PSO: &[u8] =
    include_bytes!("../../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");

/// Набор профилей прогона: эталонный (`gsref.txt`) или чужой CMYK (`gsref-foreign.txt`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Set {
    Gsref,
    Foreign,
}

impl Set {
    pub fn name(self) -> &'static str {
        match self {
            Set::Gsref => "gsref",
            Set::Foreign => "foreign",
        }
    }

    /// Файл списка `--profiles` рецепта `gsref`.
    pub fn list(self) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color");
        match self {
            Set::Gsref => root.join("profiles/gsref.txt"),
            Set::Foreign => root.join("tests/fixtures/gsref-foreign.txt"),
        }
    }

    /// Профили рецепта `gsref`.
    pub fn recipe(self) -> gsref::Profiles {
        gsref::Profiles::load(&self.list()).expect("список профилей")
    }

    /// Профили рендера: встроенные или те же байты, что у рецепта; один набор на процесс
    /// (связи умолчания строятся раз).
    pub fn render(self) -> ifpdf_render::Profiles {
        use std::sync::{Arc, OnceLock};
        static FOREIGN: OnceLock<ifpdf_render::Profiles> = OnceLock::new();
        match self {
            Set::Gsref => ifpdf_render::Profiles::default(),
            Set::Foreign => FOREIGN
                .get_or_init(|| {
                    let cmyk: Arc<[u8]> = Arc::from(ISOCOATED);
                    ifpdf_render::Profiles::new(
                        Arc::from(GREY),
                        Arc::from(SRGB),
                        Arc::from(CGATS),
                        cmyk,
                    )
                })
                .clone(),
        }
    }
}

// ---------- gsref ----------

/// Растр стороны `gsref` из пластин рендера.
pub fn to_gsref(plates: &Plates) -> gsref::Rendered {
    let bits = match plates.bits {
        Bits::Eight => gsref::Bits::Eight,
        Bits::Sixteen => gsref::Bits::Sixteen,
    };
    gsref::Rendered {
        width: plates.width,
        height: plates.height,
        bits,
        plates: plates
            .planes
            .iter()
            .map(|plane| gsref::Plane {
                name: plane.name.as_bytes().to_vec(),
                ink: match &plane.samples {
                    Samples::U8(v) => gsref::Samples::U8(v.clone()),
                    Samples::U16(v) => gsref::Samples::U16(v.clone()),
                },
            })
            .collect(),
        rgb: None,
        composite: None,
    }
}

/// Растр стороны `gsref` при `psdcmyk16` (бриф S1-15, Р13): как [`to_gsref`] и, если
/// в общем буфере свободных мест краска, его копии без имени на каждое свободное место
/// — как сторона `pdfe` стенда.
pub fn to_gsref_psd(plates: &Plates) -> gsref::Rendered {
    let mut rendered = to_gsref(plates);
    if let Some(shared) = &plates.shared {
        let ink = match shared {
            Samples::U8(v) => gsref::Samples::U8(v.clone()),
            Samples::U16(v) => gsref::Samples::U16(v.clone()),
        };
        if !ink.is_blank() {
            for _ in 0..plates.free {
                rendered.plates.push(gsref::Plane {
                    name: Vec::new(),
                    ink: ink.clone(),
                });
            }
        }
    }
    rendered
}

/// Хеш набора пластин (бриф A3): sha256 от `gsref::plane_hash` пластин по порядку — C,
/// M, Y, K, затем плашки в порядке `tiffsep`.
pub fn plates_hash(rendered: &gsref::Rendered) -> String {
    let mut all = Vec::new();
    for plane in &rendered.plates {
        all.extend_from_slice(&gsref::plane_hash(
            rendered.width,
            rendered.height,
            rendered.bits,
            plane,
        ));
    }
    gsref::hex(&gsref::sha256(&all))
}

/// Идёт ли сверка с gs: вне macOS — пропуск со строкой в stderr; на macOS — только
/// `PDFE_GSREF_SKIP=1`. На macOS без gs или при чужом манифесте тест падает.
pub fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: пропуск — эталон gs считается только на macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: пропуск — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

pub const GS: &str = "/opt/homebrew/bin/gs";

/// Кеш эталонов: `PDFE_GSREF_CACHE` или `corpus-private/gsref` основной копии.
pub fn cache() -> gsref::Cache {
    let root = gsref::cli::cache_root(None).expect("корень кеша");
    gsref::Cache::open(&root, Path::new(GS), gsref::Options::default()).expect("кеш gsref")
}

/// Временная папка, удаляется в конце.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(name: &str) -> Temp {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("pdfe-render-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Temp(fs::canonicalize(&dir).unwrap())
    }

    pub fn keep(self) -> PathBuf {
        let path = self.0.clone();
        std::mem::forget(self);
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Вход `gsref`: файл в папке `dir`, имя — sha256.
pub fn input(dir: &Path, name: &str, pdf: &[u8]) -> gsref::Input {
    let sha256 = gsref::sha256(pdf);
    let path = dir.join(format!("{}.pdf", gsref::hex(&sha256)));
    if !path.exists() {
        fs::write(&path, pdf).unwrap();
    }
    gsref::Input {
        path,
        label: Some(name.to_string()),
        sha256,
        tags: Vec::new(),
    }
}

/// Тот же файл с явным `/SA false` в начале содержимого: приращение (новые объекты 3 —
/// страница с `/PDFE_SA0` в `/ExtGState` — и поток `/PDFE_SA0 gs`, `/Contents [N 0 R 4
/// 0 R]`). Начальное `/SA` по ISO 32000-1 (табл. 52) — `false`, gs ниже 150 dpi включает
/// подгонку сам (ответ координатора 2026-11-29, `review.md`): это равносильный вход gs.
/// Файлы — из `Pdf::bytes` и `Page::bytes` синтетики текста (каталог — объект 1,
/// страница — 3, поток — 4).
pub fn sa_false(pdf: &[u8]) -> Vec<u8> {
    let find = |from: usize, what: &[u8]| {
        pdf[from..]
            .windows(what.len())
            .position(|w| w == what)
            .map(|k| k + from)
    };
    let start = find(0, b"\n3 0 obj\n").expect("страница — объект 3") + 9;
    let end = find(start, b"\nendobj").expect("конец объекта 3");
    let page = String::from_utf8(pdf[start..end].to_vec()).expect("словарь страницы");
    let tail = String::from_utf8_lossy(&pdf[pdf.len().saturating_sub(64)..]).into_owned();
    let size: usize = {
        let t = String::from_utf8_lossy(pdf);
        let k = t.rfind("/Size ").expect("/Size");
        t[k + 6..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let prev: usize = tail
        .rsplit("startxref")
        .next()
        .and_then(|t| t.split_whitespace().next())
        .and_then(|t| t.parse().ok())
        .expect("startxref");
    assert!(page.contains("/Contents 4 0 R"), "{page}");
    let page = page.replace("/Contents 4 0 R", &format!("/Contents [{size} 0 R 4 0 R]"));
    let page = if page.contains("/ExtGState <<") {
        page.replacen(
            "/ExtGState <<",
            "/ExtGState << /PDFE_SA0 << /SA false >>",
            1,
        )
    } else {
        assert!(page.contains("/Resources << "), "{page}");
        page.replacen(
            "/Resources << ",
            "/Resources << /ExtGState << /PDFE_SA0 << /SA false >> >> ",
            1,
        )
    };
    let mut out = pdf.to_vec();
    let at_page = out.len();
    out.extend_from_slice(format!("3 0 obj\n{page}\nendobj\n").as_bytes());
    let at_stream = out.len();
    let body = b"/PDFE_SA0 gs\n";
    out.extend_from_slice(
        format!("{size} 0 obj\n<< /Length {} >>\nstream\n", body.len()).as_bytes(),
    );
    out.extend_from_slice(body);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let xref = out.len();
    out.extend_from_slice(
        format!(
            "xref\n3 1\n{at_page:010} 00000 n \n{size} 1\n{at_stream:010} 00000 n \ntrailer\n<< \
             /Size {} /Root 1 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n",
            size + 1
        )
        .as_bytes(),
    );
    out
}

/// Глубина проверки A2 у [`render_with`] (решение координатора «A10 и время `shading`»,
/// п. 3: покрытие случаев то же, способ дешевле; узкое ревью посадки 3, п. 1–3). Порядок —
/// по глубине: `Off` < `Light` < `Full`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum A2 {
    /// Без проверки: этот вход с этими настройками в процессе уже проверен не мельче (принцип
    /// 5 — рендер тот же).
    Off,
    /// Одна малая высота полосы — [`LIGHT_ROWS`] строк (у страницы не выше 13 строк —
    /// половина её высоты: шов полос есть у страницы любой высоты), 4 потока при 8 битах и 1
    /// при 16; без проходов.
    Light,
    /// Полный набор: все высоты полосы 1, 2, 3, 7, 64 строки и случайная (1–32 строки), потоки
    /// 4 и 1 попеременно, и проходы (2–3 прохода, полосы 1–16 строк, 1 или 4 потока). Ход —
    /// от ключа задания (хеш рендера одной полосой и настроек), а не от счётчика: высоты и
    /// потоки вызова не зависят от порядка вызовов и потоков теста.
    Full,
}

/// Высота полосы лёгкой проверки A2 (решение координатора, узкое ревью посадки 3, п. 3).
pub const LIGHT_ROWS: u32 = 7;

/// Рендер с проверкой A2 брифа S1-36: тот же рендер полосами (высоты 1, 2, 3, 7, 64
/// строки и случайная; потоки 1 и 4) и проходами даёт те же пластины, `Spent` (кроме
/// `memory`), предупреждения, жалобы и ошибки, что рендер одной полосой (`band_rows`
/// вызывающего). Отказ по аддитивному пределу `pixels` или `memory` — только вид и предел
/// (Р4).
pub fn render(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
) -> Result<ifpdf_render::Rendered, ifpdf_render::Error> {
    render_with(doc, page, options, A2::Full)
}

/// Ключ задания для хода [`A2::Full`]: хеш рендера одной полосой (размеры пластин и всё
/// прочее строкой — [`banded_view`]) и настроек, которые проверка не меняет. Принцип 5:
/// тот же вход с теми же настройками — тот же ключ при любом порядке вызовов.
fn seed(options: &ifpdf_render::Options, want: &(Option<Plates>, String)) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    want.1.hash(&mut h);
    if let Some(plates) = &want.0 {
        (plates.width, plates.height, plates.planes.len()).hash(&mut h);
    }
    (
        options.dpi,
        options.bits == Bits::Sixteen,
        options.draft,
        options.smooth_mask,
        options.band_rows,
        options.threads,
        options.pass_rows,
    )
        .hash(&mut h);
    h.finish()
}

/// Множитель Фибоначчи — разброс битов ключа.
const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;

/// [`render`] с выбранной глубиной проверки.
pub fn render_with(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
    depth: A2,
) -> Result<ifpdf_render::Rendered, ifpdf_render::Error> {
    let one = ifpdf_render::render_measured(doc, page, options);
    if depth == A2::Off {
        return one.0;
    }
    let want = banded_view(&one);
    let seed = seed(options, &want);
    if depth == A2::Light {
        let height = one.0.as_ref().map_or(48, |r| r.plates.height);
        let rows = LIGHT_ROWS.min(height.div_ceil(2)).max(1);
        let threads = if options.bits == Bits::Sixteen { 1 } else { 4 };
        same_in_bands(doc, page, options, &want, (rows, threads, seed));
        return one.0;
    }
    let spread = seed.wrapping_mul(SPREAD);
    let random = 1 + (spread >> 59) as u32;
    for (k, rows) in [1, 2, 3, 7, 64, random].into_iter().enumerate() {
        let threads = if (seed ^ k as u64).is_multiple_of(2) {
            4
        } else {
            1
        };
        same_in_bands(doc, page, options, &want, (rows, threads, seed));
    }
    // Проходы (Р2, Р3): 2 или 3 прохода потокового рендера — те же строки и итог.
    let parts = 2 + ((seed >> 8) % 2) as u32;
    let mut passed = options.clone();
    passed.pass_rows = match &one.0 {
        Ok(r) => r.plates.height.div_ceil(parts).max(1),
        Err(_) => 16,
    };
    passed.band_rows = 1 + (spread.rotate_left(16) >> 60) as u32;
    passed.threads = if (seed >> 16).is_multiple_of(3) { 1 } else { 4 };
    // Ошибка в первом проходе — работа полос (`pixels`, `touched`, «gs иначе»
    // компоновщика) только его строк: при ошибке она не сравнивается.
    let mut rows = rows_measured(doc, page, &passed);
    // Работа на проход (решение координатора 2026-12-02): фаза А повторяется на каждом
    // проходе из бюджета страницы, и страница, чья работа одним проходом в пределе,
    // проходами может отказать пределом работы — `need` — сумма проходов, кратная работе
    // прохода, больше предела. Тогда — те же проходы с пределами работы × 64: строки и итог
    // — как одним проходом.
    if let (Err(ifpdf_render::Error::Limit { what, need, limit }), Ok(_)) = (&rows.0, &one.0) {
        let each = pass_work(what, &one.1, &format!("{:?}", one.2));
        assert!(
            each.iter()
                .any(|&w| w > 0 && w <= *limit && need % w == 0 && need / w >= 2)
                && need > limit,
            "A2: проходы по {} строк — отказ {what} {need} > {limit}, работа прохода {each:?}",
            passed.pass_rows
        );
        scale_work(&mut passed, 64);
        rows = rows_measured(doc, page, &passed);
    }
    let want = match (&rows.0, &one.0) {
        (Err(_), Err(error)) => {
            let mut whole = (Err(error.clone()), one.1, one.2);
            for spent in [&mut rows.1, &mut whole.1] {
                spent.pixels = 0;
                spent.touched = 0;
                spent.compose_gs_differs = Default::default();
            }
            banded_view(&whole)
        }
        _ => want,
    };
    let got = banded_view(&rows);
    assert!(
        got.0 == want.0 && got.1 == want.1,
        "A2: проходы по {} строк, полосы по {}, потоков {} (ключ {seed:016x}) ≠ одна \
         полоса:\n{}\n{}",
        passed.pass_rows,
        passed.band_rows,
        passed.threads,
        got.1,
        want.1
    );
    one.0
}

/// Рендер полосами по `rows` строк в `threads` потоках (ключ задания `seed`) — тот же,
/// что одной полосой (`want`).
fn same_in_bands(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
    want: &(Option<Plates>, String),
    (rows, threads, seed): (u32, usize, u64),
) {
    let mut banded = options.clone();
    banded.band_rows = rows;
    banded.threads = threads;
    let got = banded_view(&ifpdf_render::render_measured(doc, page, &banded));
    assert!(
        got.0 == want.0 && got.1 == want.1,
        "A2: полосы по {rows} строк, потоков {threads} (ключ {seed:016x}) ≠ одна полоса:\n{}\n{}",
        got.1,
        want.1
    );
}

/// Работа одного прохода по имени предела работы проходов (`ifpdf_render`,
/// `pass_work_over`): из `Spent` рендера или из `Spent` интерпретатора (его `Debug` —
/// модуль включают крейты без `ifpdf-content`). У `decoded` — оба счётчика.
fn pass_work(what: &str, spent: &ifpdf_render::Spent, content: &str) -> Vec<u64> {
    let field = |name: &str| -> Option<u64> {
        let at = content.find(&format!(" {name}: "))? + name.len() + 3;
        content[at..]
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    };
    let render = match what {
        "work" => Some(spent.work),
        "image_work" => Some(spent.image_work),
        "stroke_segments" => Some(spent.stroke_segments),
        "stroke_edges" => Some(spent.stroke_edges),
        "stroke_thin_pixels" => Some(spent.stroke_thin_pixels),
        "shade_bytes" => Some(spent.shade_bytes),
        "shade_pieces" => Some(spent.shade_pieces),
        "function_ops" => Some(spent.color.function_ops),
        "links" => Some(u64::from(spent.color.links)),
        "decoded" => Some(spent.color.decoded),
        "opcodes" => Some(spent.fonts.opcodes),
        "loads" => Some(spent.fonts.loads),
        "sizes" => Some(spent.fonts.sizes),
        "programs" => Some(spent.fonts.programs),
        _ => None,
    };
    let interpreter = match what {
        "operators" | "bytes" | "glyphs" | "decoded" => field(what),
        _ => None,
    };
    render.into_iter().chain(interpreter).collect()
}

/// Пределы работы проходов × `k` (с насыщением).
pub fn scale_work(o: &mut ifpdf_render::Options, k: u64) {
    let u = |v: &mut u64| *v = v.saturating_mul(k);
    let z = |v: &mut usize| *v = v.saturating_mul(k as usize);
    u(&mut o.content.operators);
    u(&mut o.content.bytes);
    u(&mut o.content.glyphs);
    z(&mut o.content.decoded);
    u(&mut o.limits.work);
    u(&mut o.limits.image_work);
    u(&mut o.limits.stroke_segments);
    u(&mut o.limits.stroke_edges);
    u(&mut o.limits.stroke_thin_pixels);
    u(&mut o.limits.shade_bytes);
    u(&mut o.limits.shade_pieces);
    u(&mut o.color.function_ops);
    o.color.links = o.color.links.saturating_mul(k as u32);
    z(&mut o.color.decoded);
    u(&mut o.fonts.opcodes);
    u(&mut o.fonts.loads);
    u(&mut o.fonts.sizes);
    u(&mut o.fonts.programs);
}

/// Потоковый рендер ([`ifpdf_render::render_rows_masked_measured`]) с пластинами, собранными
/// из строк проходов; the masks of the passes are joined into `Rendered::smooth` (S1-75 P4c:
/// every test that sets `smooth_mask` compares the mask of 2–3 passes with that of `render`). Работа интерпретатора — без имени типа: модуль включают и крейты без
/// `ifpdf-content` в зависимостях (`ifpdf-preview`).
pub fn rows_measured(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
) -> (
    Result<ifpdf_render::Rendered, ifpdf_render::Error>,
    ifpdf_render::Spent,
    impl std::fmt::Debug + use<>,
) {
    let mut parts: Vec<Plates> = Vec::new();
    let mut masks: Vec<ifpdf_render::SmoothMask> = Vec::new();
    let mut next = 0u32;
    let mut sink = |y0: u32, rows: Plates, mask: Option<ifpdf_render::SmoothMask>| {
        assert_eq!(y0, next, "строки проходов не по порядку");
        next = y0 + rows.height;
        assert_eq!(mask.is_some(), options.smooth_mask, "a mask per pass");
        if let Some(mask) = mask {
            assert_eq!(
                (mask.width, mask.height, mask.sources.len()),
                (
                    rows.width,
                    rows.height,
                    rows.width as usize * rows.height as usize
                ),
                "the mask covers the rows of its pass"
            );
            masks.push(mask);
        }
        parts.push(rows);
        Ok(())
    };
    let (result, spent, content) =
        ifpdf_render::render_rows_masked_measured(doc, page, options, &mut sink);
    let result = result.map(|mut rendered| {
        assert!(rendered.smooth.is_none(), "the outcome keeps no mask");
        if options.smooth_mask {
            rendered.smooth = Some(ifpdf_render::SmoothMask {
                width: rendered.plates.width,
                height: masks.iter().map(|mask| mask.height).sum(),
                sources: masks.iter().flat_map(|mask| mask.sources.clone()).collect(),
            });
        }
        for (index, plane) in rendered.plates.planes.iter_mut().enumerate() {
            for part in &parts {
                match (&mut plane.samples, &part.planes[index].samples) {
                    (Samples::U8(all), Samples::U8(rows)) => all.extend_from_slice(rows),
                    (Samples::U16(all), Samples::U16(rows)) => all.extend_from_slice(rows),
                    _ => panic!("разрядность проходов"),
                }
            }
        }
        if let Some(shared) = &mut rendered.plates.shared {
            for part in &parts {
                match (&mut *shared, &part.shared) {
                    (Samples::U8(all), Some(Samples::U8(rows))) => all.extend_from_slice(rows),
                    (Samples::U16(all), Some(Samples::U16(rows))) => all.extend_from_slice(rows),
                    _ => panic!("общий буфер проходов"),
                }
            }
        }
        rendered
    });
    (result, spent, content)
}

/// Сравнимое у рендера: пластины и всё прочее строкой (`Spent::memory` — 0).
fn banded_view<C: std::fmt::Debug>(
    r: &(
        Result<ifpdf_render::Rendered, ifpdf_render::Error>,
        ifpdf_render::Spent,
        C,
    ),
) -> (Option<Plates>, String) {
    let mut spent = r.1;
    spent.memory = 0;
    match &r.0 {
        Ok(rendered) => {
            let mut inner = rendered.spent;
            inner.memory = 0;
            (
                Some(rendered.plates.clone()),
                format!(
                    "{:?} {:?} {:?} {:?} {:?} {:?}",
                    rendered.warnings,
                    rendered.repairs,
                    rendered.skipped,
                    inner,
                    rendered.content,
                    rendered.smooth
                ),
            )
        }
        Err(ifpdf_render::Error::Limit {
            what: what @ ("pixels" | "memory"),
            limit,
            ..
        }) => (None, format!("{what} {limit}")),
        Err(error) => (None, format!("{error:?} {spent:?} {:?}", r.2)),
    }
}

/// Профиль ICC v2 GRAY γ 2,2 (как `gray_icc` в `docs/tasks/S1-49/method/s149_default.py`):
/// не выходной серый шага 0.
pub fn g22_icc() -> Vec<u8> {
    fn s15(x: f64) -> [u8; 4] {
        ((x * 65536.0).round() as i32).to_be_bytes()
    }
    let mut desc = b"desc\0\0\0\0".to_vec();
    desc.extend(9u32.to_be_bytes());
    desc.extend(b"s149 g22\0");
    desc.extend([0u8; 78]);
    let mut wtpt = b"XYZ \0\0\0\0".to_vec();
    for v in [0.9642, 1.0, 0.8249] {
        wtpt.extend(s15(v));
    }
    let mut trc = b"curv\0\0\0\0".to_vec();
    trc.extend(1u32.to_be_bytes());
    trc.extend(563u16.to_be_bytes());
    trc.extend([0u8; 2]);
    let mut tags = vec![(*b"desc", desc), (*b"wtpt", wtpt), (*b"kTRC", trc)];
    let off = 128 + 4 + 12 * tags.len();
    let mut table = (tags.len() as u32).to_be_bytes().to_vec();
    let mut body = Vec::new();
    for (sig, data) in &mut tags {
        while data.len() % 4 != 0 {
            data.push(0);
        }
        table.extend_from_slice(sig);
        table.extend(((off + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
    }
    let size = (off + body.len()) as u32;
    let mut head = size.to_be_bytes().to_vec();
    head.extend([0u8; 4]);
    head.extend([2, 0x10, 0, 0]);
    head.extend(b"mntrGRAYXYZ ");
    head.extend([0u8; 12]);
    head.extend(b"acsp");
    head.extend([0u8; 28]);
    for v in [0.9642, 1.0, 0.8249] {
        head.extend(s15(v));
    }
    head.extend([0u8; 48]);
    assert_eq!(head.len(), 128);
    head.extend(table);
    head.extend(body);
    head
}
