//! Стенд совместимости S1-47 П6а (бриф П6а, пп. 2, 3, 5): чтение выхода без распаковки
//! пикселей, признак рисования страницы `pdfwrite`, отбор выборки корпуса. Общий для
//! примера `compat_stand`, тестов `compat_stand` и `callers` (`#[path]`).
#![allow(dead_code)]

use ifpdf_model::{Bytes, Document};

/// Формат выхода устройства.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Tiff,
    Pam,
    Psd,
    Pbm,
    /// `inkcov`, `ink_cov`: строки текста.
    Lines,
    Pdf,
    /// `nullpage`: выхода нет.
    Null,
}

/// Устройство → расширение выхода и формат (бриф П6а, п. 2). Вне таблицы — `None`.
pub fn device_kind(device: &str) -> Option<(&'static str, Kind)> {
    Some(match device {
        "png16m" | "pngalpha" | "png16malpha" | "pnggray" | "pngmono" | "pngmonod" => {
            ("png", Kind::Png)
        }
        "jpeg" | "jpeggray" | "jpegcmyk" => ("jpg", Kind::Jpeg),
        "tiffsep" | "tiff32nc" | "tiff64nc" | "tiff24nc" | "tiffgray" | "tiffscaled32" => {
            ("tif", Kind::Tiff)
        }
        "pamcmyk32" => ("pam", Kind::Pam),
        "psdcmyk" | "psdcmyk16" | "psdrgb" | "psdrgb16" => ("psd", Kind::Psd),
        "pbmraw" => ("pbm", Kind::Pbm),
        "inkcov" | "ink_cov" => ("txt", Kind::Lines),
        "pdfwrite" => ("pdf", Kind::Pdf),
        "nullpage" => ("", Kind::Null),
        _ => return None,
    })
}

/// Кадры файла (W × H каждого) из заголовков; `None` — не читается.
pub fn frames(kind: Kind, b: &[u8]) -> Option<Vec<(u32, u32)>> {
    match kind {
        Kind::Png => png(b).map(|f| vec![f]),
        Kind::Jpeg => jpeg(b).map(|f| vec![f]),
        Kind::Tiff => tiff(b),
        Kind::Pam => pam(b),
        Kind::Psd => psd(b).map(|f| vec![f]),
        Kind::Pbm => pbm(b),
        Kind::Lines | Kind::Pdf | Kind::Null => None,
    }
}

fn be32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// PNG: IHDR — первый блок после подписи.
fn png(b: &[u8]) -> Option<(u32, u32)> {
    (b.get(..8)? == b"\x89PNG\r\n\x1a\n" && b.get(12..16)? == b"IHDR")
        .then(|| Some((be32(b, 16)?, be32(b, 20)?)))?
}

/// JPEG: первый маркер SOF (C0–CF, кроме C4, C8, CC).
fn jpeg(b: &[u8]) -> Option<(u32, u32)> {
    if b.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut i = 2;
    loop {
        while *b.get(i)? != 0xFF {
            i += 1;
        }
        while *b.get(i)? == 0xFF {
            i += 1;
        }
        let marker = *b.get(i)?;
        i += 1;
        if matches!(marker, 0xD0..=0xD9 | 0x01) {
            continue;
        }
        let len = usize::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let h = u16::from_be_bytes([*b.get(i + 3)?, *b.get(i + 4)?]);
            let w = u16::from_be_bytes([*b.get(i + 5)?, *b.get(i + 6)?]);
            return Some((u32::from(w), u32::from(h)));
        }
        i += len;
    }
}

/// TIFF: теги 256, 257 каждого IFD цепочки, `II` и `MM`; классический TIFF (подпись 42) и
/// BigTIFF (подпись 43: смещения по 8 байт, число записей IFD — 8 байт, запись — 20 байт,
/// тип 16 — LONG8; https://www.awaresystems.be/imaging/tiff/bigtiff.html). Наш `tiffsep`
/// при 60 008 × 60 008 пишет BigTIFF (замер, `measurements.md`, П6б, решение 3).
fn tiff(b: &[u8]) -> Option<Vec<(u32, u32)>> {
    let le = match b.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let int = |i: usize, n: usize| -> Option<u64> {
        let x = b.get(i..i.checked_add(n)?)?;
        let mut v = 0u64;
        for k in 0..n {
            let byte = if le { x[n - 1 - k] } else { x[k] };
            v = (v << 8) | u64::from(byte);
        }
        Some(v)
    };
    // (размер смещения, размер числа записей, размер записи)
    let (off, cnt, ent): (usize, usize, usize) = match int(2, 2)? {
        42 => (4, 2, 12),
        43 if int(4, 2)? == 8 && int(6, 2)? == 0 => (8, 8, 20),
        _ => return None,
    };
    let at = |i: u64| usize::try_from(i).ok();
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let mut ifd = at(int(4 + 4 * (off / 8), off)?)?;
    while ifd != 0 {
        if seen.contains(&ifd) || seen.len() > 100_000 {
            return None;
        }
        seen.push(ifd);
        let n = at(int(ifd, cnt)?)?;
        let (mut w, mut h) = (None, None);
        for k in 0..n {
            let e = ifd.checked_add(cnt)?.checked_add(ent.checked_mul(k)?)?;
            let v = e.checked_add(4 + off)?;
            let v = match int(e + 2, 2)? {
                3 => int(v, 2)?,
                4 => int(v, 4)?,
                16 if off == 8 => int(v, 8)?,
                _ => continue,
            };
            match int(e, 2)? {
                256 => w = Some(u32::try_from(v).ok()?),
                257 => h = Some(u32::try_from(v).ok()?),
                _ => {}
            }
        }
        out.push((w?, h?));
        ifd = at(int(
            ifd.checked_add(cnt)?.checked_add(ent.checked_mul(n)?)?,
            off,
        )?)?;
    }
    Some(out)
}

/// Слово заголовка PNM/PAM: пропуск пробелов и комментариев `#`.
fn word<'a>(b: &'a [u8], i: &mut usize) -> Option<&'a [u8]> {
    loop {
        match *b.get(*i)? {
            b'#' => {
                while *b.get(*i)? != b'\n' {
                    *i += 1;
                }
            }
            c if c.is_ascii_whitespace() => *i += 1,
            _ => break,
        }
    }
    let start = *i;
    while b.get(*i).is_some_and(|c| !c.is_ascii_whitespace()) {
        *i += 1;
    }
    Some(&b[start..*i])
}

fn number(w: &[u8]) -> Option<u64> {
    std::str::from_utf8(w).ok()?.parse().ok()
}

/// PAM: `WIDTH`, `HEIGHT` каждого изображения; данные пропускаются по `DEPTH`, `MAXVAL`.
fn pam(b: &[u8]) -> Option<Vec<(u32, u32)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if word(b, &mut i)? != b"P7" {
            return None;
        }
        let (mut w, mut h, mut depth, mut max) = (None, None, None, None);
        loop {
            match word(b, &mut i)? {
                b"ENDHDR" => break,
                b"WIDTH" => w = number(word(b, &mut i)?),
                b"HEIGHT" => h = number(word(b, &mut i)?),
                b"DEPTH" => depth = number(word(b, &mut i)?),
                b"MAXVAL" => max = number(word(b, &mut i)?),
                b"TUPLTYPE" => {
                    word(b, &mut i)?;
                }
                _ => return None,
            }
        }
        i += 1;
        let (w, h) = (w?, h?);
        let sample = if max? > 255 { 2 } else { 1 };
        i = i.checked_add(usize::try_from(w * h * depth? * sample).ok()?)?;
        if i > b.len() {
            return None;
        }
        out.push((u32::try_from(w).ok()?, u32::try_from(h).ok()?));
    }
    (!out.is_empty()).then_some(out)
}

/// PSD: высота — байты 14–17, ширина — 18–21, big-endian.
fn psd(b: &[u8]) -> Option<(u32, u32)> {
    (b.get(..4)? == b"8BPS").then(|| Some((be32(b, 18)?, be32(b, 14)?)))?
}

/// PBM (`P4`): ширина и высота каждого изображения.
fn pbm(b: &[u8]) -> Option<Vec<(u32, u32)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if word(b, &mut i)? != b"P4" {
            return None;
        }
        let w = number(word(b, &mut i)?)?;
        let h = number(word(b, &mut i)?)?;
        i += 1;
        i = i.checked_add(usize::try_from(w.div_ceil(8) * h).ok()?)?;
        if i > b.len() {
            return None;
        }
        out.push((u32::try_from(w).ok()?, u32::try_from(h).ok()?));
    }
    (!out.is_empty()).then_some(out)
}

/// Страница `pdfwrite`: действующие боксы от начала MediaBox (Media, Crop, Bleed, Trim,
/// Art), `/Rotate`, `/UserUnit` (`ifpdf-info`, как `sheets` в `tests/pdfwrite_gs.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub boxes: [[f64; 4]; 5],
    pub rotate: u16,
    pub unit: f64,
}

impl Sheet {
    /// Равны с допуском 0,01 pt (бриф П6а, п. 5).
    pub fn near(&self, o: &Sheet) -> bool {
        self.rotate == o.rotate
            && (self.unit - o.unit).abs() <= 1e-6
            && self
                .boxes
                .iter()
                .flatten()
                .zip(o.boxes.iter().flatten())
                .all(|(a, b)| (a - b).abs() <= 0.01)
    }
}

fn open(bytes: &[u8]) -> Option<Document> {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()).ok()
}

/// Страницы PDF по порядку номеров; `None` — не читается.
pub fn sheets(bytes: &[u8]) -> Option<Vec<Sheet>> {
    let doc = open(bytes)?;
    let data = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())
        .ok()?
        .data;
    let mut out: Vec<(u32, Sheet)> = Vec::new();
    for group in &data.pages {
        let b = group.boxes.as_ref()?;
        let (x, y) = (b.media[0], b.media[1]);
        let rel = |r: [f64; 4]| [r[0] - x, r[1] - y, r[2] - x, r[3] - y];
        let sheet = Sheet {
            boxes: [b.media, b.crop, b.bleed, b.trim, b.art].map(rel),
            rotate: group.rotate.unwrap_or(0),
            unit: group.user_unit.unwrap_or(1.0),
        };
        for [first, last] in &group.numbers {
            for n in *first..=*last {
                out.push((n, sheet.clone()));
            }
        }
    }
    out.sort_by_key(|(n, _)| *n);
    (out.len() == data.page_count as usize).then(|| out.into_iter().map(|(_, s)| s).collect())
}

/// Есть ли на странице рисование: в содержимом есть оператор кроме `q`, `Q`, `cm`
/// (бриф П6а, п. 5; замер Г). По странице; `None` — не читается.
pub fn drawing(bytes: &[u8]) -> Option<Vec<bool>> {
    let doc = open(bytes)?;
    let mut out = Vec::new();
    for n in 1..=doc.page_count() {
        let page = doc.page(n)?.ok()?;
        let mut data = Vec::new();
        for part in page.contents().ok()?.value {
            let stream = part.stream()?;
            let mut work = ifpdf_model::filter::Work::new(1 << 30);
            doc.decode(stream, 1 << 30, &mut work, |c| data.extend_from_slice(c))
                .ok()?;
            data.push(b'\n');
        }
        out.push(draws(&data));
    }
    Some(out)
}

/// Операторы содержимого: слова вне строк, имён, чисел и словарей.
pub fn draws(b: &[u8]) -> bool {
    let delim = |c: u8| c.is_ascii_whitespace() || b"()<>[]{}/%".contains(&c);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            _ if c.is_ascii_whitespace() || b"[]{}".contains(&c) => i += 1,
            b'%' => {
                while i < b.len() && b[i] != b'\n' && b[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                let mut depth = 0usize;
                while i < b.len() {
                    match b[i] {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i += 1;
            }
            b'<' if b.get(i + 1) == Some(&b'<') => i += 2,
            b'>' if b.get(i + 1) == Some(&b'>') => i += 2,
            b'<' => {
                while i < b.len() && b[i] != b'>' {
                    i += 1;
                }
                i += 1;
            }
            _ => {
                let start = i;
                i += 1;
                while i < b.len() && !delim(b[i]) {
                    i += 1;
                }
                let w = &b[start..i];
                let numeric = w.iter().all(|c| c.is_ascii_digit() || b"+-.".contains(c));
                if c == b'/' || numeric || matches!(w, b"true" | b"false" | b"null") {
                    continue;
                }
                if !matches!(w, b"q" | b"Q" | b"cm") {
                    return true;
                }
            }
        }
    }
    false
}

/// Выборка корпуса (бриф П6а, п. 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    /// `corpus-private/web`: `*.pdf` без учёта регистра.
    Web,
    /// `corpus-private/prod`: имена `bN-NN.pdf`.
    Prod,
}

/// Подходит ли путь (относительно корня выборки) к выборке — по имени файла.
pub fn fits(set: Set, path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match set {
        Set::Web => name.to_ascii_lowercase().ends_with(".pdf"),
        Set::Prod => {
            let Some(stem) = name.strip_suffix(".pdf") else {
                return false;
            };
            let Some((a, b)) = stem.split_once('-') else {
                return false;
            };
            a.strip_prefix('b')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
                && !b.is_empty()
                && b.bytes().all(|c| c.is_ascii_digit())
        }
    }
}

/// Отбор: фильтр имени, сортировка по байтам пути, каждый `step`-й с первого.
pub fn select(set: Set, paths: &[String], step: usize) -> Vec<String> {
    let mut list: Vec<&String> = paths.iter().filter(|p| fits(set, p)).collect();
    list.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    list.into_iter().step_by(step.max(1)).cloned().collect()
}

/// Файл выхода стороны пары: имя и кадры (W × H каждого), `None` — не читается.
pub type Out = (String, Option<Vec<(u32, u32)>>);

/// Пластин плашек на странице у gs без `-dMaxSpots`: не больше 10 (`docs/FACTS.md`,
/// плашки `tiffsep`, замер S1-13).
pub const GS_SPOTS: usize = 10;

/// Процессные пластины `tiffsep`.
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// Пластина `tiffsep`: `<основа>(<краска>).<расш>`, где `<основа>.<расш>` — файл страницы
/// из того же списка (самая короткая такая основа). Итог — (файл страницы, краска).
fn plate<'a>(name: &'a str, all: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let body = stem.strip_suffix(')')?;
    all.iter()
        .filter_map(|page| {
            let base = page.strip_suffix(ext)?.strip_suffix('.')?;
            let ink = body.strip_prefix(base)?.strip_prefix('(')?;
            Some((*page, base.len(), ink))
        })
        .min_by_key(|(_, len, _)| *len)
        .map(|(page, _, ink)| (page, ink))
}

/// Класс «плашки сверх 10» (решение координатора, `stop.md` П6а; `design.md`, строка
/// `-dMaxSpots`): gs без `-dMaxSpots` пишет на странице 10 пластин плашек, мы — все
/// (принцип 4). Истина, если имена gs — строгое подмножество наших; каждый лишний наш
/// файл — пластина плашки страницы, у которой gs записал ровно [`GS_SPOTS`] пластин
/// плашек; общие файлы равны по кадрам и W × H.
pub fn spots_over_ten(gs: &[Out], ours: &[Out]) -> bool {
    let theirs: Vec<&str> = gs.iter().map(|f| f.0.as_str()).collect();
    let mine: Vec<&str> = ours.iter().map(|f| f.0.as_str()).collect();
    let same = gs
        .iter()
        .all(|g| ours.iter().any(|o| o.0 == g.0 && o.1 == g.1));
    let extra: Vec<&str> = mine
        .iter()
        .copied()
        .filter(|n| !theirs.contains(n))
        .collect();
    let spots = |page: &str| {
        theirs
            .iter()
            .filter_map(|n| plate(n, &theirs))
            .filter(|(p, ink)| *p == page && !PROCESS.contains(ink))
            .count()
    };
    same && !extra.is_empty()
        && extra.iter().all(|n| {
            plate(n, &mine).is_some_and(|(page, ink)| {
                !PROCESS.contains(&ink) && theirs.contains(&page) && spots(page) == GS_SPOTS
            })
        })
}

/// Коды графы К11 «не готово рендера / предел» (решение координатора, `stop.md` П6а,
/// второе): явный отказ с `Error:` и кодом 1 — не молча другой выход.
pub const GAP_CODES: [&str; 2] = ["render.not_ready", "pdf.limit"];

/// Графа К11 «не готово рендера / предел»: gs дал выход (`gs_gave`, бриф п. 5), у нас
/// код 1 с кодом `err` из [`GAP_CODES`], и колонка «Ожидание» строки (`column`) этого кода
/// не содержит. Итог — наш код; иначе `None`: код из колонки — исход (б), иной код 1 при
/// выходе gs — «красное».
pub fn render_gap(
    gs_gave: bool,
    code: Option<i64>,
    err: &str,
    column: &[&str],
) -> Option<&'static str> {
    if !gs_gave || code != Some(1) || column.contains(&err) {
        return None;
    }
    GAP_CODES.iter().copied().find(|c| *c == err)
}

/// Класс расхождения «плашки сверх 10» (`spots_over_ten`): в К11 — своя графа, не «а» и не
/// «красное».
pub const SPOTS: &str = "плашки сверх 10";

/// Коды графы К11 «отказ читателя» (решение координатора 1, `stop.md` П6б, `ea4a5dc1`):
/// наш отказ читателя на входе при выходе gs — не «красное», своя графа с числом.
pub const READER_CODES: [&str; 1] = ["pdf.unsupported"];

/// Графа К11 «отказ читателя».
pub const READER: &str = "отказ читателя";

/// Класс «поворот gs по умолчанию» (решение координатора 4, `stop.md` П6б): боксы и
/// `/UserUnit` равны, наш `/Rotate` 0, у gs другой — эвристика `-dAutoRotatePages` gs
/// `pdfwrite`; с `-dAutoRotatePages=/None` в строке класс исчезает (замер `measurements.md`,
/// П6б). При равных боксах `/Rotate` входа — 0 (gs переносит его в боксы), поэтому наш
/// не 0 — наша ошибка, а не класс (ревью диффа П6б, п. 2).
pub const ROT_AUTO: &str = "поворот gs по умолчанию";

/// Класс «`/Rotate` входа в боксах у gs»: у нас `/Rotate` входа (принцип 1), gs переносит
/// поворот в страницу — боксы gs повёрнуты (при 90 и 270 W и H меняются местами), его
/// `/Rotate` — 0, без `/None` — любой (замер `measurements.md`, П6б; справка `-h`).
pub const ROT_INPUT: &str = "/Rotate входа в боксах у gs";

/// Графа К11 класса [`ROT_AUTO`] (решение координатора 4).
pub const ROTATION: &str = "поворот gs по умолчанию";

/// Графа К11 класса [`ROT_INPUT`] — сознательное отличие из справки `-h` (ревью диффа П6б,
/// п. 5): посылка решения 4 для класса не выполняется.
pub const ROTATE_INPUT: &str = "/Rotate входа (справка -h)";

/// Класс поворота страниц `pdfwrite` (`ours`, `gs` — по порядку номеров) или `None`:
/// [`ROT_INPUT`], если хоть одна страница повёрнута у gs в боксы, иначе [`ROT_AUTO`]; `None` —
/// страницы равны ([`Sheet::near`]) или хоть одна расходится иначе. `explicit` — в строке
/// есть `-dAutoRotatePages`: тогда только [`ROT_INPUT`] с `/Rotate` gs 0.
pub fn rotation(ours: &[Sheet], gs: &[Sheet], explicit: bool) -> Option<&'static str> {
    if ours.len() != gs.len() {
        return None;
    }
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= 0.01);
    let size = |r: [f64; 4], turn: bool| {
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        if turn {
            [0.0, 0.0, h, w]
        } else {
            [0.0, 0.0, w, h]
        }
    };
    let (mut auto, mut input) = (false, false);
    for (o, g) in ours.iter().zip(gs) {
        if o.near(g) {
            continue;
        }
        if (o.unit - g.unit).abs() > 1e-6 {
            return None;
        }
        let same = o.boxes.iter().zip(&g.boxes).all(|(a, b)| near(*a, *b));
        let turned = o.rotate % 90 == 0
            && o.rotate != 0
            && (!explicit || g.rotate == 0)
            && o.boxes
                .iter()
                .zip(&g.boxes)
                .all(|(a, b)| near(size(*a, o.rotate % 180 == 90), size(*b, false)));
        if same && !explicit && o.rotate == 0 {
            auto = true;
        } else if turned {
            input = true;
        } else {
            return None;
        }
    }
    match (auto, input) {
        (_, true) => Some(ROT_INPUT),
        (true, false) => Some(ROT_AUTO),
        _ => None,
    }
}

/// Исход пары вызывающих в К11 (бриф, «Проверки», К11; графы — решения координатора по
/// `stop.md` П6а).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum K11 {
    /// (а): оба код 0, расхождения по п. 5 нет.
    Same,
    /// (б): наш код 1 с кодом из колонки «Ожидание».
    Refused,
    /// (в): gs выхода не дал (п. 5); наш исход — в отчёт.
    GsNone,
    /// Графа [`SPOTS`].
    Spots,
    /// Графа [`READER`]: наш код.
    Reader(&'static str),
    /// Графа [`ROTATION`].
    Rotation,
    /// Графа [`ROTATE_INPUT`].
    RotateInput,
    /// Графа «не готово рендера / предел» (`render_gap`): наш код.
    Gap(&'static str),
    /// Красное.
    Red,
}

/// Исход пары вызывающих в К11. `code` — наш код выхода (`None` — сигнал или «время»),
/// `timed_out` — наше «время», `err` — код нашей строки `Error: <код>:` (пусто — строки нет),
/// `column` — колонка «Ожидание» строки, `div` — класс расхождения при «оба код 0» (`None` —
/// совпадение). Красное без оговорки: падение у нас и наш код 1 без `Error:`. Иначе gs не
/// дал выхода — (в); при выходе gs красное — код 0 с расхождением вне [`SPOTS`], [`ROT_AUTO`],
/// [`ROT_INPUT`], код 1 вне колонки, [`READER_CODES`] и графы `render_gap`, наше «время».
pub fn outcome(
    gs_gave: bool,
    code: Option<i64>,
    timed_out: bool,
    err: &str,
    column: &[&str],
    div: Option<&str>,
) -> K11 {
    let crashed = !matches!(code, Some(0 | 1)) && !timed_out;
    if crashed || (code == Some(1) && err.is_empty()) {
        return K11::Red;
    }
    if !gs_gave {
        return K11::GsNone;
    }
    match code {
        Some(0) if div.is_none() => K11::Same,
        Some(0) if div == Some(SPOTS) => K11::Spots,
        Some(0) if div == Some(ROT_AUTO) => K11::Rotation,
        Some(0) if div == Some(ROT_INPUT) => K11::RotateInput,
        Some(1) if column.contains(&err) => K11::Refused,
        Some(1) if READER_CODES.contains(&err) => READER_CODES
            .iter()
            .copied()
            .find(|c| *c == err)
            .map_or(K11::Red, K11::Reader),
        _ => render_gap(gs_gave, code, err, column).map_or(K11::Red, K11::Gap),
    }
}

/// Причины отказа `render.not_ready` из нашего stderr. Строка — первая
/// `Error: render.not_ready: <вход>: стр. <N>: <задача>: <признак>, … [(<виды>)]; …`
/// (`ifpdf-render`, `Error::NotReady`; места `<вход>: стр. <N>: ` может не быть). Итог —
/// пары [задача, признак] по порядку без повторов: задача целиком (`R10 (S1-20, шаг 5)`),
/// признак без вида в скобках (бриф П6б, п. 2); `None` — строки нет или она не
/// разбирается.
pub fn not_ready_causes(stderr: &str) -> Option<Vec<(String, String)>> {
    let line = stderr
        .lines()
        .find_map(|l| l.strip_prefix("Error: render.not_ready: "))?;
    let mut rest = match line.find(": page ") {
        Some(i) => {
            let page = &line[i + ": page ".len()..];
            let (n, tail) = page.split_once(": ")?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            tail
        }
        None => line,
    };
    let mut out: Vec<(String, String)> = Vec::new();
    loop {
        let (task, after) = rest.split_once(": ")?;
        let end = after.find(['(', ';']).unwrap_or(after.len());
        for name in after[..end].trim_end().split(", ") {
            let ok = !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if !ok {
                return None;
            }
            let pair = (task.to_owned(), name.to_owned());
            if !out.contains(&pair) {
                out.push(pair);
            }
        }
        rest = &after[end..];
        if rest.starts_with('(') {
            let mut depth = 0usize;
            let close = rest.char_indices().find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(i)
            })?;
            rest = &rest[close + 1..];
        }
        match rest.strip_prefix("; ") {
            Some(r) => rest = r,
            None if rest.is_empty() => return Some(out),
            None => return None,
        }
    }
}

/// Наша запись `error` (бриф П6б, п. 2): первая строка `Error: …` stderr целиком, путь входа
/// `input` заменён на `<in>`; `None` — строки нет.
pub fn error_line(stderr: &str, input: &str) -> Option<String> {
    let line = stderr.lines().find(|l| l.starts_with("Error: "))?;
    Some(if input.is_empty() {
        line.to_owned()
    } else {
        line.replace(input, "<in>")
    })
}

/// Предел `detail` (бриф П6б, п. 2), байт.
pub const DETAIL_MAX: usize = 200;

/// `detail` строки `error`: текст после кода без места `<in>: стр. N: ` (или `<in>: `), не
/// длиннее [`DETAIL_MAX`] байт с обрезкой по границе символа. Место `<in>: page N: ` — тоже:
/// оба вида есть в наших записях `REC` 2 (`pdf.unsupported`, замер П6б).
pub fn detail(error: &str) -> String {
    let rest = error.strip_prefix("Error: ").unwrap_or(error);
    let mut rest = rest.split_once(": ").map_or("", |(_, r)| r);
    if let Some(r) = rest.strip_prefix("<in>: ") {
        rest = r;
        if let Some(page) = rest
            .strip_prefix("стр. ")
            .or_else(|| rest.strip_prefix("page "))
            && let Some((n, r)) = page.split_once(": ")
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
        {
            rest = r;
        }
    }
    let mut end = rest.len().min(DETAIL_MAX);
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    rest[..end].to_owned()
}

/// Число `%8.5f` в единицах 10⁻⁵ без `f64` (бриф П6б, п. 2): цифры, точка, ровно пять
/// цифр; иначе `None`.
pub fn fixed5(text: &str) -> Option<i64> {
    let (int, frac) = text.split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || frac.len() != 5 || !digits(frac) || int.len() > 12 {
        return None;
    }
    Some(int.parse::<i64>().ok()? * 100_000 + frac.parse::<i64>().ok()?)
}

/// `cov` выхода `inkcov`, `ink_cov` (бриф П6б, п. 2): на строку страницы — C, M, Y, K в
/// единицах 10⁻⁵. Строка страницы — четыре первых слова читаются [`fixed5`]; прочие
/// строки пропускаются.
pub fn cov(stdout: &str) -> Vec<[i64; 4]> {
    stdout
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().take(4).collect();
            if w.len() != 4 {
                return None;
            }
            Some([fixed5(w[0])?, fixed5(w[1])?, fixed5(w[2])?, fixed5(w[3])?])
        })
        .collect()
}
