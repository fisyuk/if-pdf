//! Растр сводимой страницы (бриф S1-59, П1б, шаги 2–5; Т3, Т5, Т6, Т8, Т13, Т16, Т18).
//!
//! Подготовка — на `&Document`: перепись красок страницы с теми же аннотациями, что у
//! рендера (плашка сверх ёмкости — `flatten.spots` до рендера, Т13), рендер `render_rows` в
//! пространстве страницы (`Options::page_space`, Т3), отсчёты построчно сверху вниз с
//! предиктором PNG Up и Flate полосами (Т6). Растр страницы целиком в памяти не держится:
//! в памяти — проход рендера и сжатый поток.
use std::collections::BTreeSet;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ifpdf_content::{Feature, Interpreter};
use ifpdf_model::{Bytes, Dict, Document, Name, Object, Page, Put, StreamData};
use ifpdf_render::{Bits, Plates, Samples};

use crate::error::{Error, LIMIT, RENDER, SPOTS};
use crate::{Flatten, Limits};

/// Доля `limits.memory` рендера на растр одного прохода (постановление координатора по
/// шагу 0 П1б): пик памяти рендера одним проходом ≈ 2,4 × растра прохода (замер шага 0
/// П1б, `measurements.md`: b2-05, 22 485 × 12 519 × 9 при 300 dpi — растр 2,53 ГБ, пик
/// 6,10 ГБ), поэтому растр прохода — не больше четверти предела.
const PASS_SHARE: u64 = 4;

/// Имена и CMYK-эквиваленты каналов растра.
type Head = (Vec<Name>, Vec<[u16; 4]>);

/// Строк в проходе рендера (постановление координатора по шагу 0 П1б): наибольшее число,
/// при котором растр прохода (W × `max_channels` байт на строку) не больше
/// `memory / PASS_SHARE`, но не меньше 1.
fn per_pass(memory: u64, width: u32, flatten: &Flatten) -> u32 {
    let row = u64::from(width).saturating_mul(u64::from(flatten.max_channels));
    let rows = (memory / PASS_SHARE) / row.max(1);
    u32::try_from(rows.max(1)).unwrap_or(u32::MAX)
}

/// Процессные краски растра (зарезервированные имена DeviceN, ISO 32000-2 §8.6.6.5).
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// Сжатый растр страницы и всё, что нужно записи.
pub(crate) struct Raster {
    /// Страница (с 0).
    pub(crate) page: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Каналы: Cyan, Magenta, Yellow, Black, плашки по регистрации (Т5).
    pub(crate) names: Vec<Name>,
    /// CMYK-эквиваленты каналов во frac 0…32760 (тем же порядком).
    pub(crate) equivalents: Vec<[u16; 4]>,
    /// Поток Flate с предиктором PNG Up.
    pub(crate) data: Vec<u8>,
    /// Матрица `cm` формы `A` (Т18): `W·72/(dpi·U) 0 0 H·72/(dpi·U) x0 y0`.
    pub(crate) matrix: [f64; 6],
    /// Краски `unavailable`, которые были на странице (по переписи; П2, Р5).
    pub(crate) unavailable: Vec<Name>,
}

impl Raster {
    /// Плашки растра (каналы после процессных).
    pub(crate) fn spots(&self) -> Vec<Name> {
        self.names.iter().skip(PROCESS.len()).cloned().collect()
    }

    /// Пространство изображения: DeviceCMYK без плашек, иначе DeviceN с запасным
    /// DeviceCMYK через функцию `function` (Т5); словаря атрибутов нет.
    pub(crate) fn space(&self, function: Option<ifpdf_model::ObjId>) -> Object {
        match function {
            None => Object::Name(Name::new("DeviceCMYK")),
            Some(function) => Object::Array(vec![
                Object::Name(Name::new("DeviceN")),
                Object::Array(self.names.iter().cloned().map(Object::Name).collect()),
                Object::Name(Name::new("DeviceCMYK")),
                Object::Ref(function),
            ]),
        }
    }

    /// Функция типа 4 запасного DeviceN (Т5), если плашки есть: для k ∈ {C, M, Y, K}
    /// выход_k = min(1, p_k + Σⱼ sⱼ·eⱼ,k), eⱼ,k = эквивалент / 32760 с 5 знаками.
    pub(crate) fn function(&self) -> Option<Put> {
        let n = self.names.len();
        if n <= PROCESS.len() {
            return None;
        }
        let mut program = String::from("{");
        for k in 0..PROCESS.len() {
            // Над входами лежат k готовых выходов: процессная компонента k — на глубине
            // n − 1.
            program.push_str(&format!(" {} index", n - 1));
            for (j, equivalent) in self.equivalents.iter().enumerate().skip(PROCESS.len()) {
                let e = fraction(equivalent.get(k).copied().unwrap_or(0));
                if e == "0" {
                    continue;
                }
                // Вход j — на глубине (n − 1 − j) + k + 1 (сумма на вершине).
                program.push_str(&format!(" {} index {e} mul add", n - j + k));
            }
            program.push_str(" dup 1 gt { pop 1 } if");
        }
        program.push_str(&format!(" {} 4 roll", n + 4));
        for _ in 0..n {
            program.push_str(" pop");
        }
        program.push_str(" }");
        let mut dict = Dict::default();
        dict.insert(Name::new("FunctionType"), Object::Int(4));
        dict.insert(Name::new("Domain"), unit_ranges(n));
        dict.insert(Name::new("Range"), unit_ranges(PROCESS.len()));
        Some(Put::Stream {
            dict,
            data: StreamData::Plain(Bytes::from(program.into_bytes())),
        })
    }

    /// Изображение растра: 8 бит, Flate с `/Predictor 15`, без `/Interpolate` и `/Decode`
    /// (Т6).
    pub(crate) fn image(&mut self, space: Object) -> Put {
        let colors = i64::try_from(self.names.len()).unwrap_or(i64::MAX);
        let mut parms = Dict::default();
        parms.insert(Name::new("Predictor"), Object::Int(15));
        parms.insert(Name::new("Colors"), Object::Int(colors));
        parms.insert(Name::new("BitsPerComponent"), Object::Int(8));
        parms.insert(Name::new("Columns"), Object::Int(i64::from(self.width)));
        let mut dict = Dict::default();
        dict.insert(Name::new("Type"), Object::Name(Name::new("XObject")));
        dict.insert(Name::new("Subtype"), Object::Name(Name::new("Image")));
        dict.insert(Name::new("Width"), Object::Int(i64::from(self.width)));
        dict.insert(Name::new("Height"), Object::Int(i64::from(self.height)));
        dict.insert(Name::new("BitsPerComponent"), Object::Int(8));
        dict.insert(Name::new("ColorSpace"), space);
        dict.insert(Name::new("Filter"), Object::Name(Name::new("FlateDecode")));
        dict.insert(Name::new("DecodeParms"), Object::Dict(parms));
        let data = Bytes::from(std::mem::take(&mut self.data));
        let all = data.slice(0..data.len());
        Put::Stream {
            dict,
            data: StreamData::Encoded(all),
        }
    }

    /// Содержимое страницы: `q a 0 0 d e f cm /<name> Do Q` (Т18).
    pub(crate) fn content(&self, name: &Name) -> Put {
        let [a, b, c, d, e, f] = self.matrix;
        let text = format!(
            "q {a} {b} {c} {d} {e} {f} cm /{} Do Q",
            String::from_utf8_lossy(name.as_bytes())
        );
        Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(text.into_bytes())),
        }
    }
}

/// `[0 1 0 1 …]` из `n` пар.
fn unit_ranges(n: usize) -> Object {
    Object::Array(
        (0..n)
            .flat_map(|_| [Object::Int(0), Object::Int(1)])
            .collect(),
    )
}

/// Доля frac 0…32760 с 5 знаками, без хвостовых нулей.
fn fraction(value: u16) -> String {
    let text = format!("{:.5}", f64::from(value) / 32760.0);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// Растр страницы `number` (с 0): перепись красок, рендер, сжатие. `spent` — байтов
/// сжатых растров документа до этой страницы (предел `Limits::bytes`, Т16).
pub(crate) fn render(
    doc: &Document,
    page: &Page<'_>,
    number: u32,
    flatten: &Flatten,
    limits: &Limits,
    spent: u64,
) -> Result<Raster, Error> {
    render_in_passes(doc, page, (number, None), flatten, limits, spent)
}

/// [`render`]; `rows` — строк в проходе рендера вместо расчёта от предела памяти (тест
/// равенства выхода при разном числе проходов, постановление координатора по шагу 0 П1б).
fn render_in_passes(
    doc: &Document,
    page: &Page<'_>,
    (number, rows): (u32, Option<u32>),
    flatten: &Flatten,
    limits: &Limits,
    spent: u64,
) -> Result<Raster, Error> {
    let fail = |text: String| Error::new(RENDER, text).on_page(number);
    let mut options = ifpdf_render::Options::new(flatten.dpi);
    options.page_space = true;
    options.bits = Bits::Eight;
    // П2, Р1: при `Render` нарисованные аннотации впечатываются; перепись — с ними же.
    options.annotations = flatten.annotations == crate::Annotations::Render;
    // П2, Р5: плашки плана — через запасное (эталон S1-43, Р10).
    options.unavailable = crate::unavailable(flatten);
    // Т8: CMYK источников — сам P, DeviceCMYK уходит в пластины без перевода.
    options.profiles = ifpdf_render::Profiles::new(
        flatten.color.gray.clone(),
        flatten.color.rgb.clone(),
        flatten.color.output.clone(),
        flatten.color.output.clone(),
    );
    let geometry = ifpdf_render::geometry(page, &options)
        .map_err(|error| fail(error.to_string()))?
        .value;
    let (width, height) = (geometry.width, geometry.height);
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > limits.pixels {
        return Err(Error::new(
            LIMIT,
            format!(
                "raster {width} × {height}: {pixels} pixels, limit {} (T16)",
                limits.pixels
            ),
        )
        .on_page(number));
    }

    // Шаг 2: перепись красок с теми же аннотациями и пределами, что у рендера — плашка
    // сверх ёмкости (`InkDrop`) отказывает до рендера (Т13).
    let interpreter = Interpreter::new(
        doc,
        ifpdf_content::Options {
            limits: ifpdf_content::Limits {
                tiles: options.limits.tiles,
                ..options.content
            },
            annotations: options.annotations,
            device: geometry.device,
        },
    )?
    .value;
    let census = interpreter.inks(page)?;
    if census.features.contains(&Feature::InkDrop) {
        return Err(Error::new(
            SPOTS,
            format!(
                "spot colourants beyond the render capacity: {} (T13)",
                names(&census.inks.dropped)
            ),
        )
        .on_page(number));
    }
    // П2, Р5: плоскостей красок `unavailable` у растра нет — в счёт каналов не идут.
    let (unavailable, spots): (Vec<Name>, Vec<Name>) = census
        .inks
        .spots
        .iter()
        .cloned()
        .partition(|name| options.unavailable.iter().any(|u| u == name.as_bytes()));
    let channels = PROCESS.len().saturating_add(spots.len());
    if channels > usize::from(flatten.max_channels) {
        return Err(spots_over(&spots, channels, flatten).on_page(number));
    }
    let unavailable: Vec<Name> = unavailable
        .into_iter()
        .collect::<BTreeSet<Name>>()
        .into_iter()
        .collect();

    // Постановление координатора по шагу 0 П1б: строк в проходе — чтобы растр прохода
    // (W × max_channels байт на строку) был не больше `limits.memory / PASS_SHARE`.
    options.pass_rows = rows.unwrap_or_else(|| per_pass(options.limits.memory, width, flatten));

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut head: Option<Head> = None;
    let mut previous: Vec<u8> = Vec::new();
    let mut stop: Option<Error> = None;
    let room = limits.bytes.saturating_sub(spent);
    let rendered = ifpdf_render::render_rows(doc, page, &options, &mut |_, plates| match pass(
        &plates,
        (&mut head, &mut previous, &mut encoder),
        flatten,
        room,
    ) {
        Ok(()) => Ok(()),
        Err(error) => {
            stop = Some(error);
            Err(ifpdf_render::Error::Limit {
                what: "flatten",
                need: 0,
                limit: 0,
            })
        }
    });
    if let Some(error) = stop {
        return Err(error.on_page(number));
    }
    let rendered = rendered.map_err(|error| fail(error.to_string()))?;
    let data = encoder
        .finish()
        .map_err(|error| fail(format!("compression: {error}")))?;
    if (data.len() as u64) > room {
        return Err(bytes_over(data.len() as u64, spent, limits).on_page(number));
    }
    let (names, equivalents) = match head {
        Some(head) => head,
        // Страница без строк (рендер не звал приёмник): имена — из итога.
        None => heads(&rendered.plates, flatten)?,
    };
    if rendered.plates.width != width || rendered.plates.height != height {
        return Err(fail(format!(
            "raster size {} × {} is not equal to the geometry {width} × {height}",
            rendered.plates.width, rendered.plates.height
        )));
    }
    let unit = page.user_unit();
    let media = page.media_box();
    let scale = 72.0 / (f64::from(flatten.dpi) * unit);
    Ok(Raster {
        page: number,
        width,
        height,
        names,
        equivalents,
        data,
        matrix: [
            f64::from(width) * scale,
            0.0,
            0.0,
            f64::from(height) * scale,
            media.left,
            media.bottom,
        ],
        unavailable,
    })
}

/// Один проход рендера: имена и эквиваленты — при первом (шаг 3), строки — в поток
/// (шаг 4).
fn pass(
    plates: &Plates,
    (head, previous, encoder): (&mut Option<Head>, &mut Vec<u8>, &mut ZlibEncoder<Vec<u8>>),
    flatten: &Flatten,
    room: u64,
) -> Result<(), Error> {
    if head.is_none() {
        *head = Some(heads(plates, flatten)?);
    }
    let n = plates.planes.len();
    let width = plates.width as usize;
    let stride = width.saturating_mul(n);
    if previous.len() != stride {
        *previous = vec![0; stride];
    }
    let mut planes: Vec<&[u8]> = Vec::with_capacity(n);
    for plane in &plates.planes {
        match &plane.samples {
            Samples::U8(values) => planes.push(values),
            Samples::U16(_) => return Err(Error::new(RENDER, "plates are not 8 bits")),
        }
    }
    let rows = planes.first().map_or(0, |plane| plane.len()) / width.max(1);
    let mut line = vec![0u8; stride.saturating_add(1)];
    for y in 0..rows {
        // Байт фильтра PNG 2 (Up), затем разности со строкой выше (первая — с нулевой;
        // предыдущая переходит через границу прохода).
        if let Some(first) = line.first_mut() {
            *first = 2;
        }
        let start = y.saturating_mul(width);
        for (c, plane) in planes.iter().enumerate() {
            let Some(values) = plane.get(start..start.saturating_add(width)) else {
                return Err(Error::new(RENDER, "plate is shorter than a row"));
            };
            for (x, value) in values.iter().enumerate() {
                let i = x * n + c;
                if let (Some(out), Some(above)) = (line.get_mut(i + 1), previous.get_mut(i)) {
                    *out = value.wrapping_sub(*above);
                    *above = *value;
                }
            }
        }
        encoder
            .write_all(&line)
            .map_err(|error| Error::new(RENDER, format!("compression: {error}")))?;
    }
    // Предел сжатого растра (Т16) — по ходу, не дожидаясь конца страницы.
    if (encoder.get_ref().len() as u64) > room {
        return Err(Error::new(
            LIMIT,
            format!("compressed raster exceeds the rest of the bytes limit {room} (T16)"),
        ));
    }
    Ok(())
}

/// Имена и эквиваленты каналов (шаг 3): все плоскости, нулевые тоже; сверх
/// `max_channels` — `flatten.spots`; эквивалента нет — `flatten.render`.
fn heads(plates: &Plates, flatten: &Flatten) -> Result<Head, Error> {
    let names: Vec<Name> = plates.planes.iter().map(|p| p.name.clone()).collect();
    if names.len() > usize::from(flatten.max_channels) {
        let spots: Vec<Name> = names.iter().skip(PROCESS.len()).cloned().collect();
        return Err(spots_over(&spots, names.len(), flatten));
    }
    let process_first = names
        .iter()
        .take(PROCESS.len())
        .map(Name::as_bytes)
        .eq(PROCESS.iter().map(|name| name.as_bytes()));
    if !process_first {
        return Err(Error::new(
            RENDER,
            "render planes do not start with Cyan, Magenta, Yellow, Black",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut equivalents = Vec::with_capacity(names.len());
    for plane in &plates.planes {
        if !seen.insert(plane.name.clone()) {
            return Err(Error::new(RENDER, "plane name is repeated"));
        }
        let Some(equivalent) = plane.equivalent else {
            return Err(Error::new(
                RENDER,
                format!(
                    "equivalent of plane {} is not computed",
                    String::from_utf8_lossy(plane.name.as_bytes())
                ),
            ));
        };
        equivalents.push(equivalent);
    }
    Ok((names, equivalents))
}

fn spots_over(spots: &[Name], channels: usize, flatten: &Flatten) -> Error {
    Error::new(
        SPOTS,
        format!(
            "raster channels {channels} exceed max_channels {}: spot colourants {} (T13)",
            flatten.max_channels,
            names(spots)
        ),
    )
}

fn bytes_over(size: u64, spent: u64, limits: &Limits) -> Error {
    Error::new(
        LIMIT,
        format!(
            "compressed rasters {} bytes exceed the bytes limit {} (T16)",
            spent.saturating_add(size),
            limits.bytes
        ),
    )
}

fn names(list: &[Name]) -> String {
    list.iter()
        .map(|name| String::from_utf8_lossy(name.as_bytes()).into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ifpdf_cos::testing::{document, stream_object};
    use ifpdf_model::{Bytes, Document};

    use super::*;
    use crate::{Annotations, Color};

    fn params() -> Flatten {
        Flatten {
            dpi: 72,
            color: Color {
                gray: Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
                rgb: Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
                output: Arc::from(
                    &include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC")[..],
                ),
            },
            annotations: Annotations::Keep,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 8,
        }
    }

    fn limits() -> Limits {
        Limits {
            content: ifpdf_content::Limits::default(),
            walk: 1 << 20,
            bytes: u64::MAX,
            pixels: u64::MAX,
        }
    }

    /// Сжатый растр одной страницы при `rows` строк в проходе и при расчёте.
    fn raster(doc: &Document, number: usize, flatten: &Flatten, rows: Option<u32>) -> Raster {
        let page = doc.page(number).expect("страница").expect("читается");
        render_in_passes(doc, &page, (0, rows), flatten, &limits(), 0).expect("растр")
    }

    fn same(a: &Raster, b: &Raster) {
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert_eq!(a.names, b.names);
        assert_eq!(a.equivalents, b.equivalents);
        assert!(a.data == b.data, "сжатый растр побайтно тот же");
    }

    #[test]
    fn output_does_not_depend_on_passes() {
        // Постановление координатора по шагу 0 П1б, проверка (а): один проход (все строки)
        // и не меньше трёх проходов дают те же байты; синтетика с плашками.
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100.3 70.7] /Contents 4 0 R \
              /Resources << /ExtGState << /G << /ca 0.5 >> >> /ColorSpace << /S [/Separation \
              /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0 0.6 1 0] /N 1 >>] >> >> >>"
                .to_vec(),
            stream_object(
                b"0.2 0 0 0 k 0 0 100 70 re f /G gs /S cs 1 scn 10 5 60 60 re f \
                  0 0 0 1 k 40 20 50 40 re f",
                "",
            ),
        ];
        let doc = Document::open(
            Bytes::from(document(&objects)),
            &ifpdf_model::Limits::default(),
        )
        .expect("синтетика");
        let flatten = params();
        let all = raster(&doc, 1, &flatten, Some(u32::MAX));
        let third = all.height.div_ceil(3);
        same(&all, &raster(&doc, 1, &flatten, Some(third)));
        same(&all, &raster(&doc, 1, &flatten, Some(7)));
        same(&all, &raster(&doc, 1, &flatten, None));
        assert_eq!(all.spots().len(), 1);
    }

    #[test]
    #[ignore = "боевой файл: S159_PAGE=<файл>:<страница с 1>:<dpi>"]
    fn corpus_page_does_not_depend_on_passes() {
        let spec = std::env::var("S159_PAGE").expect("S159_PAGE");
        let parts: Vec<&str> = spec.rsplitn(3, ':').collect();
        let (dpi, number, path) = (parts[0], parts[1], parts[2]);
        let bytes = std::fs::read(path).expect("файл");
        let doc =
            Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("открытие");
        let mut flatten = params();
        flatten.dpi = dpi.parse().expect("dpi");
        flatten.max_channels = 32;
        let number: usize = number.parse().expect("страница");
        let all = raster(&doc, number, &flatten, Some(u32::MAX));
        let third = all.height.div_ceil(3);
        same(&all, &raster(&doc, number, &flatten, Some(third)));
    }

    #[test]
    fn rows_per_pass_follow_memory_share() {
        let flatten = params();
        // Растр прохода ≤ memory / 4: 4 ГиБ, W 22 485, 8 компонент — 5 969 строк.
        let rows = per_pass(4 << 30, 22_485, &flatten);
        assert!(u64::from(rows) * 22_485 * 8 <= (4u64 << 30) / PASS_SHARE);
        assert!(u64::from(rows + 1) * 22_485 * 8 > (4u64 << 30) / PASS_SHARE);
        assert_eq!(
            per_pass(10, 1_000_000, &flatten),
            1,
            "не меньше одной строки"
        );
    }
}
