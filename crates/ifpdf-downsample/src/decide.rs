//! Решение по изображению и новые байты (бриф S1-56, П2, шаг 3; Т2, Т4–Т9, Т16, Т17).
//!
//! Всё — на `&Document`, до записи: распаковка (`ifpdf_image::open`) → понижение
//! (`Resampler`) → сжатие (`encode`); отказы изображения — в `Report::kept`, отказ всего
//! документа — только предел (`transform.limit`).
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_color::{Converter, Intent};
use ifpdf_content::{ColorSpace, Flow, Image, Inks, Src};
use ifpdf_image::encode::{self, Dct, Encode, Encoded, Estimator, Shape};
use ifpdf_image::resample::{self, Method, Resampler, Size};
use ifpdf_image::{Codec, JpxColor, Layout, Opened};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Version};

use crate::inline::{self, InlineChange, InlineSrc};
use crate::scan::{Painted, Scan};
use crate::{
    ClassEncode, ClassReport, Error, ImagePlan, Kind, Limits, MonoEncode, Place, Reason,
    Recompress, Reencode, Report, Target, codes,
};

/// Класс изображения (Т4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Color,
    Gray,
    Mono,
}

/// Новые словарь и данные изображения-XObject (пишутся на тот же номер).
pub(crate) struct Change {
    pub id: ObjId,
    pub dict: Dict,
    pub data: Vec<u8>,
}

/// Что делать с изображением.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Resample(Size),
    Reencode,
    Below,
}

/// Сведения об открытом изображении.
struct Facts {
    layout: Layout,
    class: Class,
    indexed: bool,
    color_key: bool,
    rgb: bool,
    /// Пространство выхода (перевода цвета задача не делает): класс DCT у 3 компонент.
    space: Option<Arc<ColorSpace>>,
    smask: bool,
}

fn facts(image: &Image, opened: &Opened<'_>, dict: &Dict, soft: bool) -> Facts {
    let layout = opened.layout();
    let space = image.space.as_deref();
    let indexed = matches!(space, Some(ColorSpace::Indexed { .. }));
    // `/SMask` — класс G при любой битности (Т4, `research/24` §10.2); выбор отсчёта у
    // 1 бита — как у прочих (`action`).
    let class = if soft && layout.components == 1 {
        Class::Gray
    } else if layout.stencil || (layout.components == 1 && layout.bits == 1 && !indexed) {
        Class::Mono
    } else if layout.components == 1 && !indexed {
        Class::Gray
    } else {
        Class::Color
    };
    let rgb = match space {
        Some(ColorSpace::DeviceRGB | ColorSpace::CalRGB(_)) => true,
        Some(ColorSpace::IccBased {
            n: 3, alternate, ..
        }) => !matches!(alternate.as_deref(), Some(ColorSpace::Lab(_))),
        None => layout.jpx == Some(JpxColor::Rgb),
        _ => false,
    };
    Facts {
        class,
        indexed,
        color_key: opened.color_key().is_some(),
        rgb,
        space: image.space.clone(),
        smask: dict.get(b"SMask").is_some(),
        layout,
    }
}

fn class_report(report: &mut Report, class: Class) -> &mut ClassReport {
    match class {
        Class::Color => &mut report.color,
        Class::Gray => &mut report.gray,
        Class::Mono => &mut report.mono,
    }
}

fn limit_error(target: Target, e: impl std::fmt::Display) -> Error {
    Error::at(codes::LIMIT, e.to_string(), Place::Image(target))
}

/// Счёт байт против предела; `what` — что считается (для текста ошибки).
fn charge(sum: &mut u64, n: usize, limit: u64, what: &str, target: Target) -> Result<(), Error> {
    match sum.checked_add(n as u64).filter(|s| *s <= limit) {
        Some(s) => {
            *sum = s;
            Ok(())
        }
        None => Err(limit_error(
            target,
            format!("{what}: {} + {n} bytes, limit {limit}", *sum),
        )),
    }
}

/// Новые данные документа, которые держатся в памяти до записи (`Limits::document`):
/// каждая подготовленная правка — XObject, маска, встроенное — в счёт до транзакции.
pub(crate) struct Held {
    sum: u64,
    limit: u64,
}

impl Held {
    pub(crate) fn new(limits: &Limits) -> Held {
        Held {
            sum: 0,
            limit: limits.document,
        }
    }
}

/// Отказ изображения: предел — ошибка документа, прочее — «оставлено» (Т17).
fn refused(target: Target, e: ifpdf_image::Error) -> Result<Reason, Error> {
    match e {
        ifpdf_image::Error::Limit { .. } => Err(limit_error(target, format!("{e:?}"))),
        other => Ok(Reason::Damaged(format!("{other:?}"))),
    }
}

/// Решение без распаковки: понижать, пересжать или оставить (Т2, Т4, Т8, Т9).
fn action(
    plan: &ImagePlan,
    f: &Facts,
    dict: &Dict,
    matrices: &[[f64; 4]],
) -> Result<Action, Reason> {
    let l = &f.layout;
    if l.codec == Codec::Jpx {
        let in_data = dict
            .get(b"SMaskInData")
            .and_then(Object::as_int)
            .is_some_and(|v| v != 0);
        if in_data {
            return Err(Reason::SMaskInData);
        }
        if !matches!(l.jpx, None | Some(JpxColor::Cmyk | JpxColor::Rgb)) {
            return Err(Reason::Jpx);
        }
    }
    let pick = f.indexed || f.color_key || l.bits == 1;
    let rule = match f.class {
        Class::Mono => plan
            .mono
            .downsample
            .map(|d| (d.target, d.threshold, resample::Kind::Pick)),
        Class::Color | Class::Gray => {
            let r = if f.class == Class::Color {
                &plan.color
            } else {
                &plan.gray
            };
            r.downsample.map(|d| {
                let kind = match (pick, d.kind) {
                    (true, _) => resample::Kind::Pick,
                    (false, Kind::Subsample) => resample::Kind::Subsample,
                    (false, Kind::Average) => resample::Kind::Average,
                    (false, Kind::Bicubic) => resample::Kind::Bicubic,
                };
                (d.target, d.threshold, kind)
            })
        }
    };
    if let (Some((target, threshold, kind)), Some(ppi)) =
        (rule, Painted::ppi(matrices, l.width, l.height))
        && let Some(size) = resample::plan(l.width, l.height, ppi, target, threshold, kind)
    {
        return Ok(Action::Resample(size));
    }
    if f.class == Class::Mono {
        return Ok(Action::Below);
    }
    let rule = if f.class == Class::Color {
        &plan.color
    } else {
        &plan.gray
    };
    let reencode = match l.codec {
        Codec::Dct => match plan.reencode_dct {
            Reencode::All => true,
            Reencode::Masked => f.smask || f.color_key,
            Reencode::Off => false,
        },
        Codec::Jpx => plan.reencode_jpx,
        Codec::None => {
            let lossless = matches!(l.bits, 8 | 16) && !f.indexed && !f.color_key;
            lossless
                && matches!(
                    (rule.recompress, rule.encode),
                    (Recompress::Lossy, ClassEncode::Dct(_))
                        | (Recompress::Auto, ClassEncode::Dct(_) | ClassEncode::Auto(_))
                )
        }
        Codec::Ccitt | Codec::Jbig2 => false,
    };
    Ok(if reencode {
        Action::Reencode
    } else {
        Action::Below
    })
}

/// Отсчёты выхода: распаковка всех строк и понижение; `Err(Reason)` — повреждено (Т17).
fn samples(
    opened: &mut Opened<'_>,
    f: &Facts,
    action: Action,
    depth: Option<u8>,
    limits: &Limits,
    target: Target,
) -> Result<Result<(Shape, Vec<u8>), Reason>, Error> {
    let l = &f.layout;
    let mut work = Work::new(usize::MAX);
    let mut out = Vec::new();
    let mut failure: Option<ifpdf_image::Error> = None;
    let shape;
    let notes = match action {
        Action::Resample(size) => {
            let mut r = match Resampler::new(
                l.width,
                l.height,
                l.components,
                l.bits,
                &size,
                depth,
                &limits.image,
            ) {
                Ok(r) => r,
                Err(e) => return refused(target, e).map(Err),
            };
            let (w, h, bits) = r.output();
            shape = Shape {
                width: w,
                height: h,
                components: l.components,
                bits,
                rgb: f.rgb,
            };
            let notes = opened.rows(&mut work, |_, row| {
                match r.push(row, &mut |_, o| out.extend_from_slice(o)) {
                    Ok(()) => Flow::Continue,
                    Err(e) => {
                        failure = Some(e);
                        Flow::Stop
                    }
                }
            });
            if failure.is_none()
                && notes.is_ok()
                && let Err(e) = r.finish()
            {
                failure = Some(e);
            }
            notes
        }
        _ => {
            shape = Shape {
                width: l.width,
                height: l.height,
                components: l.components,
                bits: l.bits,
                rgb: f.rgb,
            };
            let cap = limits.image.image_bytes;
            opened.rows(&mut work, |_, row| {
                if (out.len() + row.len()) as u64 > cap {
                    failure = Some(ifpdf_image::Error::Limit {
                        what: "output image",
                        need: (out.len() + row.len()) as u64,
                        limit: cap,
                    });
                    return Flow::Stop;
                }
                out.extend_from_slice(row);
                Flow::Continue
            })
        }
    };
    if let Some(e) = failure {
        return refused(target, e).map(Err);
    }
    let notes = match notes {
        Ok(n) => n,
        Err(e) => return refused(target, e).map(Err),
    };
    if !notes.repairs.is_empty() || !notes.not_ready.is_empty() {
        let mut text = notes.repairs.clone();
        text.extend(notes.not_ready.iter().cloned());
        return Ok(Err(Reason::Damaged(text.join("; "))));
    }
    if out.len() != shape.row_bytes() * shape.height as usize {
        return Ok(Err(Reason::Damaged(format!(
            "rows fewer than the height: {} bytes of {}",
            out.len(),
            shape.row_bytes() * shape.height as usize
        ))));
    }
    Ok(Ok((shape, out)))
}

/// Класс трёхкомпонентного пространства выхода для DCT (`research/24` §10.10.2): от него
/// выборка и байт Adobe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tri {
    /// Основные цвета в RGB «чистые»: выборка по плану, YCbCr при любом `transform`.
    Rgb,
    /// Первая компонента — светлота: выборка по плану, без преобразования при любом
    /// `transform`.
    Lab,
    /// Прочие: 1×1 у всех компонент (выборка плана не действует); `transform` плана, без
    /// него — YCbCr.
    Other,
}

/// Параметры DCT изображения (`research/24` §10.10.2): у 3 компонент — по классу
/// пространства выхода ([`Tri`]); у 1 и 4 — план как есть (у 1 `transform` не действует, у 4
/// `Some(true)` — YCCK).
fn dct_for(doc: &Document, f: &Facts, shape: &Shape, d: Dct) -> Dct {
    if shape.components != 3 {
        return d;
    }
    match tri(doc, f.space.as_ref()) {
        Tri::Rgb => Dct {
            transform: Some(true),
            ..d
        },
        Tri::Lab => Dct {
            transform: Some(false),
            ..d
        },
        Tri::Other => Dct {
            sampling: crate::Subsampling::S444,
            transform: Some(d.transform.unwrap_or(true)),
            ..d
        },
    }
}

/// Класс пространства (`research/24` §10.10.2). JPX без `/ColorSpace` пишется
/// `/DeviceRGB` (Т9) — «RGB»; перевод цвета не удался — «иное».
fn tri(doc: &Document, space: Option<&Arc<ColorSpace>>) -> Tri {
    match space {
        None => Tri::Rgb,
        Some(space) if matches!(**space, ColorSpace::DeviceRGB) => Tri::Rgb,
        Some(space) => classify(doc, space).unwrap_or(Tri::Other),
    }
}

/// Семь цветов пространства — в 8-битный RGB рецепта (намерение Relative): K — все
/// компоненты на нижней границе, P_j — компонента j на верхней, прочие на нижней; d_j —
/// модули разностей RGB(P_j) − RGB(K). «RGB» — у каждого j канал j в d_j больше
/// учетверённого каждого из двух других (строго); иначе «Lab» — первая компонента на верхней
/// границе, на её половине и на четверти при двух других, равных 0, даёт почти серое
/// (¼·R > |G − R| и ¼·R > |B − R|, строго); иначе «иное».
fn classify(doc: &Document, space: &Arc<ColorSpace>) -> Option<Tri> {
    let planes = ifpdf_color::planes(&Inks::default(), &ifpdf_color::Limits::default()).ok()?;
    let mut conv = Converter::new(doc, &planes, &ifpdf_color::Options::default()).ok()?;
    let group = conv.group_space(&ColorSpace::DeviceRGB).ok()?.ok()?;
    conv.set_target(ifpdf_color::Target::Process(group));
    let mut out = vec![0u16; planes.count()];
    let mut rgb = |c: [f32; 3]| -> Option<[i32; 3]> {
        match conv.convert(space, &c, Intent::RelativeColorimetric, &mut out) {
            Ok(ifpdf_color::Painted::Ink) => {}
            _ => return None,
        }
        match out.get(..3)? {
            &[r, g, b] => Some([r, g, b].map(|v| i32::from(v >> 8))),
            _ => None,
        }
    };
    let bounds = bounds(space);
    let low = bounds.map(|(lo, _)| lo);
    let k = rgb(low)?;
    let mut pure = true;
    for (j, &(_, high)) in bounds.iter().enumerate() {
        let mut c = low;
        if let Some(x) = c.get_mut(j) {
            *x = high;
        }
        let p = rgb(c)?;
        let d: Vec<i32> = p.iter().zip(&k).map(|(a, b)| (a - b).abs()).collect();
        let main = d.get(j).copied().unwrap_or(0);
        pure &= d
            .iter()
            .enumerate()
            .all(|(i, &other)| i == j || main > 4 * other);
    }
    if pure {
        return Some(Tri::Rgb);
    }
    let top = bounds[0].1;
    for l in [top, top / 2.0, top / 4.0] {
        let [r, g, b] = rgb([l, 0.0, 0.0])?;
        if r <= 4 * (g - r).abs() || r <= 4 * (b - r).abs() {
            return Some(Tri::Other);
        }
    }
    Some(Tri::Lab)
}

/// Границы компонент: Lab — L [0, 100], a и b по `/Range` (умолчание [−100, 100]);
/// ICCBased — `/Range` потока (умолчание [0, 1]); прочие — [0, 1].
fn bounds(space: &ColorSpace) -> [(f32, f32); 3] {
    let range = |src: &Src| -> Option<Vec<f32>> {
        let dict = match src.value() {
            Some(value) => value.dict()?,
            None => src.object()?.as_dict()?,
        };
        let Object::Array(items) = dict.get(b"Range")? else {
            return None;
        };
        items
            .iter()
            .map(|o| match o {
                Object::Int(i) => Some(*i as f32),
                Object::Real(r) => Some(r.value() as f32),
                _ => None,
            })
            .collect()
    };
    let unit = [(0.0, 1.0); 3];
    match space {
        ColorSpace::Lab(src) => match range(src).as_deref() {
            Some(&[a0, a1, b0, b1]) => [(0.0, 100.0), (a0, a1), (b0, b1)],
            _ => [(0.0, 100.0), (-100.0, 100.0), (-100.0, 100.0)],
        },
        ColorSpace::IccBased { profile, .. } => match range(profile).as_deref() {
            Some(&[a0, a1, b0, b1, c0, c1, ..]) => [(a0, a1), (b0, b1), (c0, c1)],
            _ => unit,
        },
        _ => unit,
    }
}

/// Старшие байты 16-битных отсчётов (длина Flate для `Auto` — по ним; П1, «Итог»);
/// 8-битные данные — заимствованием, без копии.
fn high_bytes<'a>(shape: &Shape, data: &'a [u8]) -> (Shape, Cow<'a, [u8]>) {
    if shape.bits != 16 {
        return (*shape, Cow::Borrowed(data));
    }
    let mut s = *shape;
    s.bits = 8;
    (s, Cow::Owned(data.iter().step_by(2).copied().collect()))
}

/// Фильтр и сжатие (Т7). `auto_size` — стороны входа до понижения (правило `Auto`);
/// `only_dct` — пересжатие `recompress: Auto`: решило Flate — `None` (не трогать).
#[allow(clippy::too_many_arguments)]
fn compress(
    doc: &Document,
    plan: &ImagePlan,
    f: &Facts,
    shape: &Shape,
    data: &[u8],
    aborted: bool,
    only_dct: bool,
    limits: &Limits,
    target: Target,
    report: &mut Report,
) -> Result<Option<Encoded>, Error> {
    let run = |e: &Encode| -> Result<Result<Encoded, String>, Error> {
        match encode::encode(e, shape, data, &limits.image) {
            Ok(x) => Ok(Ok(x)),
            Err(encode::Error::Unfit(t)) => Ok(Err(t)),
            Err(encode::Error::Limit { need, limit }) => Err(limit_error(
                target,
                format!("compression: need {need}, limit {limit}"),
            )),
            Err(e) => Err(Error::at(
                codes::IMAGE_PLAN,
                format!("compression: {e:?}"),
                Place::Image(target),
            )),
        }
    };
    let flate = |report: &mut Report, why: Option<String>| -> Result<Option<Encoded>, Error> {
        if let Some(why) = why {
            class_report(report, f.class).flate_instead += 1;
            report.replaced.push((target, Reason::Unfit(why)));
        }
        match run(&Encode::Flate)? {
            Ok(x) => Ok(Some(x)),
            Err(t) => Err(Error::at(codes::IMAGE_PLAN, t, Place::Image(target))),
        }
    };
    if aborted || encode::unfiltered(shape) {
        return Ok(run(&Encode::Plain)?.ok());
    }
    let dct = match f.class {
        Class::Mono => {
            return match plan.mono.encode {
                MonoEncode::Plain => Ok(run(&Encode::Plain)?.ok()),
                MonoEncode::Flate => flate(report, None),
                MonoEncode::Ccitt => match run(&Encode::Ccitt)? {
                    Ok(x) => Ok(Some(x)),
                    Err(why) => flate(report, Some(why)),
                },
            };
        }
        Class::Color => plan.color.encode,
        Class::Gray => plan.gray.encode,
    };
    if f.indexed || f.color_key {
        return match dct {
            ClassEncode::Plain => Ok(run(&Encode::Plain)?.ok()),
            ClassEncode::Flate => flate(report, None),
            ClassEncode::Dct(_) | ClassEncode::Auto(_) => {
                class_report(report, f.class).flate_instead += 1;
                flate(report, None)
            }
        };
    }
    match dct {
        ClassEncode::Plain => Ok(run(&Encode::Plain)?.ok()),
        ClassEncode::Flate => flate(report, None),
        ClassEncode::Dct(d) if !only_dct => match run(&Encode::Dct(dct_for(doc, f, shape, d)))? {
            Ok(x) => Ok(Some(x)),
            Err(why) => flate(report, Some(why)),
        },
        ClassEncode::Dct(d) | ClassEncode::Auto(d) => {
            if !encode::choosable(f.layout.width, f.layout.height, f.indexed) {
                return if only_dct {
                    Ok(None)
                } else {
                    flate(report, None)
                };
            }
            let (s8, d8) = high_bytes(shape, data);
            // Копия старших байт и пробные выходы Flate и DCT — в счёт предела изображения.
            let cap = limits.image.image_bytes;
            let mut trial = 0u64;
            if let Cow::Owned(v) = &d8 {
                charge(&mut trial, v.len(), cap, "Auto probes", target)?;
            }
            let mut est = Estimator::new(s8.width, s8.components);
            for row in d8.chunks(s8.row_bytes().max(1)) {
                est.push(row, s8.bits);
            }
            let flate_len = match encode::encode(&Encode::Flate, &s8, &d8, &limits.image) {
                Ok(x) => {
                    charge(&mut trial, x.data.len(), cap, "Auto probes", target)?;
                    x.data.len() as u64
                }
                Err(_) => u64::MAX,
            };
            drop(d8);
            let dct_out = run(&Encode::Dct(dct_for(doc, f, shape, d)))?.ok();
            if let Some(x) = &dct_out {
                charge(&mut trial, x.data.len(), cap, "Auto probes", target)?;
            }
            let pick = encode::auto(
                est.verdict(),
                flate_len,
                dct_out.as_ref().map(|x| x.data.len() as u64),
            );
            match (pick, dct_out) {
                (true, Some(x)) => Ok(Some(x)),
                _ if only_dct => Ok(None),
                _ => flate(report, None),
            }
        }
    }
}

/// Новый словарь (П2, шаг 4): размеры, битность выхода, фильтр; `/DL` снят; JPX — Т9.
fn new_dict(dict: &Dict, f: &Facts, shape: &Shape, enc: &Encoded, report: &mut Report) -> Dict {
    let mut d = dict.clone();
    d.insert(Name::new("Width"), Object::Int(i64::from(shape.width)));
    d.insert(Name::new("Height"), Object::Int(i64::from(shape.height)));
    d.insert(
        Name::new("BitsPerComponent"),
        Object::Int(i64::from(enc.bits)),
    );
    match &enc.filter {
        Some(n) => d.insert(Name::new("Filter"), Object::Name(n.clone())),
        None => d.remove(b"Filter"),
    };
    match &enc.parms {
        Some(p) => d.insert(Name::new("DecodeParms"), Object::Dict(p.clone())),
        None => d.remove(b"DecodeParms"),
    };
    d.insert(Name::new("Length"), Object::Int(enc.data.len() as i64));
    d.remove(b"DL");
    if f.layout.codec == Codec::Jpx && dict.get(b"ColorSpace").is_none() {
        let space = match f.layout.jpx {
            Some(JpxColor::Cmyk) => "DeviceCMYK",
            _ => "DeviceRGB",
        };
        d.insert(Name::new("ColorSpace"), Object::Name(Name::new(space)));
        if !f.layout.stencil {
            d.remove(b"Decode");
        }
        report.jpx_new_space += 1;
    }
    d
}

fn stream_dict(doc: &Document, id: ObjId) -> Option<(Dict, u64)> {
    match &doc.get(id).ok()??.body {
        Body::Stream(s) => Some((s.dict.clone(), s.data.range().len() as u64)),
        Body::Object(_) => None,
    }
}

/// Итог одного изображения: изменение с действием, «не менять» или причина оставить.
type Prepared = Result<Option<(Action, Change)>, Reason>;

/// Одно изображение: открыть, решить, подготовить. `forced` — размер маски с `/Matte`
/// (Т5): действие задано родителем; `soft` — изображение — `/SMask` (класс G, Т4).
#[allow(clippy::too_many_arguments)]
fn one(
    doc: &Document,
    plan: &ImagePlan,
    limits: &Limits,
    target: Target,
    id: ObjId,
    opened: &mut Opened<'_>,
    image: &Image,
    matrices: &[[f64; 4]],
    forced: Option<Option<Size>>,
    inline: Option<&InlineSrc>,
    soft: bool,
    held: &mut Held,
    report: &mut Report,
) -> Result<Prepared, Error> {
    let source = match inline {
        Some(src) => Some((src.dict.clone(), src.before)),
        None => stream_dict(doc, id),
    };
    let Some((dict, before)) = source else {
        return Ok(Err(Reason::Damaged("not a stream".into())));
    };
    let f = facts(image, opened, &dict, soft);
    let act = match forced {
        Some(Some(size)) => Action::Resample(size),
        Some(None) => return Ok(Ok(None)),
        None => match action(plan, &f, &dict, matrices) {
            Ok(a) => a,
            Err(reason) => return Ok(Err(reason)),
        },
    };
    let rule = match f.class {
        Class::Color => Some(&plan.color),
        Class::Gray => Some(&plan.gray),
        Class::Mono => None,
    };
    if act == Action::Below {
        if Painted::ppi(matrices, f.layout.width, f.layout.height).is_some() || forced.is_some() {
            class_report(report, f.class).below += 1;
        } else {
            class_report(report, f.class).unpainted += 1;
        }
        return Ok(Ok(None));
    }
    let resampled = matches!(act, Action::Resample(_));
    let (aborted, pick) = match act {
        Action::Resample(s) => (
            s.method == Method::Aborted,
            matches!(s.method, Method::Pick(_)),
        ),
        _ => (false, false),
    };
    let mut depth = rule.and_then(|r| r.depth).filter(|_| resampled);
    if depth.is_some() && (f.indexed || f.color_key || pick || aborted) {
        if f.indexed || f.color_key {
            class_report(report, f.class).depth_skipped += 1;
        }
        depth = None;
    }
    let (shape, data) = match samples(opened, &f, act, depth, limits, target)? {
        Ok(x) => x,
        Err(reason) => return Ok(Err(reason)),
    };
    let only_dct = !resampled
        && f.layout.codec == Codec::None
        && rule.is_some_and(|r| r.recompress == Recompress::Auto);
    let marks = (
        report.replaced.len(),
        class_report(report, f.class).flate_instead,
    );
    let Some(enc) = compress(
        doc, plan, &f, &shape, &data, aborted, only_dct, limits, target, report,
    )?
    else {
        class_report(report, f.class).below += 1;
        return Ok(Ok(None));
    };
    let dict = match inline {
        Some(src) => {
            if inline::false_ei(&enc.data, enc.filter.is_some()) {
                // Изображение не меняется: счёт замены фильтра — тоже (Т10).
                report.replaced.truncate(marks.0);
                class_report(report, f.class).flate_instead = marks.1;
                return Ok(Err(Reason::FalseEi));
            }
            inline::inline_dict(&dict, &shape, &enc, src.v20)
        }
        None => new_dict(&dict, &f, &shape, &enc, report),
    };
    charge(
        &mut held.sum,
        enc.data.len(),
        held.limit,
        "new document data",
        target,
    )?;
    let c = class_report(report, f.class);
    if resampled {
        c.downsampled += 1;
    } else {
        c.reencoded += 1;
    }
    report.bytes_before += before;
    report.bytes_after += enc.data.len() as u64;
    Ok(Ok(Some((
        act,
        Change {
            id,
            dict,
            data: enc.data,
        },
    ))))
}

/// Маска родителей: матрицы их рисований, события родителей, `/Matte`.
struct MaskUse {
    soft: bool,
    matte: bool,
    matrices: Vec<[f64; 4]>,
    parents: Vec<(ObjId, Src)>,
    kept: Option<Reason>,
}

/// Изменение родителя, ждущее маски с `/Matte` (номер маски и размер родителя), и его
/// счёт до и после `one`.
type Pending = (Target, Change, Option<(ObjId, Size)>, Option<Undo>);

/// Счёт до и после `one` и прирост `jpx_new_space`: откат, если родитель оставлен (Т5).
type Undo = ((Counts, u64, u64), (Counts, u64, u64), u64);

/// Родитель маски с `/Matte` всё же оставлен (Т5): его счёт, байты, замена фильтра и
/// новые данные — назад, как у встроенных.
fn undo(report: &mut Report, held: &mut Held, target: Target, change: &Change, u: Option<&Undo>) {
    if let Some(((b, bb, ba), (a, ab, aa), jpx)) = u {
        back(&mut report.color, &b[0], &a[0]);
        back(&mut report.gray, &b[1], &a[1]);
        back(&mut report.mono, &b[2], &a[2]);
        report.bytes_before -= ab - bb;
        report.bytes_after -= aa - ba;
        report.jpx_new_space -= jpx;
    }
    report.replaced.retain(|(t, _)| *t != target);
    held.sum -= change.data.len() as u64;
}

/// Счёт классов и байт до одного изображения: откат, если его запись не принята.
type Counts = [ClassReport; 3];

fn counts(r: &Report) -> (Counts, u64, u64) {
    (
        [r.color.clone(), r.gray.clone(), r.mono.clone()],
        r.bytes_before,
        r.bytes_after,
    )
}

fn back(c: &mut ClassReport, before: &ClassReport, after: &ClassReport) {
    c.downsampled -= after.downsampled - before.downsampled;
    c.reencoded -= after.reencoded - before.reencoded;
    c.flate_instead -= after.flate_instead - before.flate_instead;
    c.depth_skipped -= after.depth_skipped - before.depth_skipped;
}

/// Встроенные (Т10): решение по своим рисованиям, ключ — (поток, место `BI`).
fn inline_images(
    doc: &Document,
    plan: &ImagePlan,
    limits: &Limits,
    scan: &Scan,
    kept: &mut BTreeMap<Target, Reason>,
    held: &mut Held,
    report: &mut Report,
) -> Result<Option<inline::Batch>, Error> {
    let v20 = doc.version() >= Version { major: 2, minor: 0 };
    let mut changes = Vec::new();
    let mut deltas = BTreeMap::new();
    for (target, painted) in &scan.painted {
        let Target::Inline { stream, .. } = *target else {
            continue;
        };
        let (Some(image), Some((span, page))) = (&painted.image, painted.inline) else {
            continue;
        };
        if let Some(r) = scan
            .kept(target)
            .or_else(|| plan.skip.contains(&stream).then_some(Reason::Skip))
        {
            kept.insert(*target, r);
            continue;
        }
        let (Src::Inline(Object::Dict(dict)), Some(data)) = (&image.dict, image.inline_data())
        else {
            continue;
        };
        let src = InlineSrc {
            dict: dict.clone(),
            before: data.len() as u64,
            v20,
        };
        let mut work = Work::new(usize::MAX);
        let mut opened = match ifpdf_image::open(doc, image, Some(data), &limits.image, &mut work) {
            Ok(o) => o,
            Err(e) => {
                kept.insert(*target, refused(*target, e)?);
                continue;
            }
        };
        let before = counts(report);
        match one(
            doc,
            plan,
            limits,
            *target,
            stream,
            &mut opened,
            image,
            &painted.matrices,
            None,
            Some(&src),
            false,
            held,
            report,
        )? {
            Err(reason) => {
                kept.insert(*target, reason);
            }
            Ok(None) => {}
            Ok(Some((_, c))) => {
                let (bytes, tail) = inline::inline_bytes(&c.dict, &c.data);
                deltas.insert(*target, (before, counts(report)));
                changes.push(InlineChange {
                    target: *target,
                    span,
                    page,
                    bytes,
                    tail,
                });
            }
        }
    }
    if changes.is_empty() {
        return Ok(None);
    }
    let mut refused_list = Vec::new();
    let batch = inline::prepare(doc, changes, &mut refused_list);
    for (target, reason) in refused_list {
        if let Some(((b, bb, ba), (a, ab, aa))) = deltas.remove(&target) {
            back(&mut report.color, &b[0], &a[0]);
            back(&mut report.gray, &b[1], &a[1]);
            back(&mut report.mono, &b[2], &a[2]);
            report.bytes_before -= ab - bb;
            report.bytes_after -= aa - ba;
        }
        report.replaced.retain(|(t, _)| *t != target);
        kept.insert(target, reason);
    }
    report.inline += deltas.len() as u64;
    Ok(batch)
}

/// Класс нерисуемого изображения по словарю (Т4, Т13): без события интерпретатора
/// пространство не разбирается; `/ImageMask` или 1 бит не Indexed — M, пространство из
/// одной компоненты (имя или `/ICCBased` с `/N 1`) — G, прочее — C.
fn dict_class(doc: &Document, d: &Dict) -> Class {
    let deref = |o: &Object| match o {
        Object::Ref(r) => doc.get(*r).ok().flatten().map(|p| match &p.body {
            Body::Object(x) => x.clone(),
            Body::Stream(s) => Object::Dict(s.dict.clone()),
        }),
        x => Some(x.clone()),
    };
    if matches!(d.get(b"ImageMask"), Some(Object::Bool(true))) {
        return Class::Mono;
    }
    let space = d.get(b"ColorSpace").and_then(deref);
    let family = match &space {
        Some(Object::Name(n)) => Some(n.as_bytes().to_vec()),
        Some(Object::Array(a)) => a.first().and_then(Object::as_name).map(<[u8]>::to_vec),
        _ => None,
    };
    let indexed = matches!(family.as_deref(), Some(b"Indexed" | b"I"));
    if d.get(b"BitsPerComponent").and_then(Object::as_int) == Some(1) && !indexed {
        return Class::Mono;
    }
    let one_component = match family.as_deref() {
        Some(b"DeviceGray" | b"CalGray" | b"G") => true,
        Some(b"ICCBased") => match &space {
            Some(Object::Array(a)) => {
                a.get(1).and_then(deref).and_then(|o| {
                    o.as_dict()
                        .and_then(|x| x.get(b"N"))
                        .and_then(Object::as_int)
                }) == Some(1)
            }
            _ => false,
        },
        _ => false,
    };
    if one_component {
        Class::Gray
    } else {
        Class::Color
    }
}

/// Нерисуемые (Т13): изображения-XObject, достижимые от трейлера, без рисований и не
/// маски рисуемых. Такие же в «скрытом слое» и «неполном прогоне» (их рисований нет: форма
/// за скрытым `Do`, аннотация с выключенным `/OC`) — в `kept` с причиной прохода (Т1).
fn unpainted(
    doc: &Document,
    scan: &Scan,
    masks: &BTreeSet<ObjId>,
    reached: &BTreeSet<ObjId>,
    kept: &mut BTreeMap<Target, Reason>,
    report: &mut Report,
) -> Result<(), Error> {
    for &id in reached {
        let target = Target::Object(id);
        if scan.painted.contains_key(&target) || masks.contains(&id) {
            continue;
        }
        let Some((d, _)) = stream_dict(doc, id) else {
            continue;
        };
        if d.get(b"Subtype").and_then(Object::as_name) != Some(b"Image") {
            continue;
        }
        match scan.kept(&target) {
            Some(reason) => {
                kept.entry(target).or_insert(reason);
            }
            None => class_report(report, dict_class(doc, &d)).unpainted += 1,
        }
    }
    Ok(())
}

/// Все решения: изображения-XObject (Т1: одно на объект) и встроенные (Т10).
pub(crate) fn decide(
    doc: &Document,
    plan: &ImagePlan,
    limits: &Limits,
    scan: &Scan,
    report: &mut Report,
) -> Result<(Vec<Change>, Option<inline::Batch>), Error> {
    let mut changes = Vec::new();
    let mut held = Held::new(limits);
    let mut masks: BTreeMap<ObjId, MaskUse> = BTreeMap::new();
    // Родители с маской `/Matte`: решение маски ждёт решения родителя.
    let mut matte_parents: BTreeMap<ObjId, ObjId> = BTreeMap::new();
    let mut kept: BTreeMap<Target, Reason> = BTreeMap::new();
    for (target, painted) in &scan.painted {
        let Target::Object(id) = *target else {
            continue;
        };
        let Some(image) = &painted.image else {
            // Только скрытый `Do`: события изображения нет — открыть нечем (Т1).
            kept.insert(*target, Reason::HiddenLayer);
            continue;
        };
        let Src::Value(v) = &image.dict else { continue };
        let reason = scan
            .kept(target)
            .or_else(|| plan.skip.contains(&id).then_some(Reason::Skip));
        for (key, soft) in [(&b"SMask"[..], true), (b"Mask", false)] {
            let Some(mid) = v
                .stream()
                .and_then(|s| s.dict.get(key))
                .and_then(Object::as_ref_id)
            else {
                continue;
            };
            let Ok(Some(mv)) = doc.value(mid) else {
                continue;
            };
            let matte =
                soft && stream_dict(doc, mid).is_some_and(|(d, _)| d.get(b"Matte").is_some());
            let u = masks.entry(mid).or_insert_with(|| MaskUse {
                soft,
                matte,
                matrices: Vec::new(),
                parents: Vec::new(),
                kept: None,
            });
            u.matrices.extend(painted.matrices.iter().copied());
            u.parents.push((id, Src::Value(mv)));
            if u.kept.is_none() {
                u.kept = reason.clone();
            }
            if matte {
                matte_parents.insert(id, mid);
            }
        }
        if let Some(r) = reason {
            kept.insert(*target, r);
        }
    }
    for (mid, u) in &mut masks {
        if plan.skip.contains(mid) {
            u.kept = Some(Reason::Skip);
        }
        if let Some(r) = scan.kept(&Target::Object(*mid)) {
            u.kept = Some(r);
        }
    }
    // Держатели маски с `/Matte` вне родителей (скрытый `Do`, не рисуются): их размер не
    // меняется — маска и все родители остаются (табл. 143, Т5).
    let reached = crate::write::reachable(doc.store(), limits.reachable)
        .map_err(crate::write::limit_error)?;
    if masks.values().any(|u| u.matte) {
        for id in &reached {
            let Some((d, _)) = stream_dict(doc, *id) else {
                continue;
            };
            if d.get(b"Subtype").and_then(Object::as_name) != Some(b"Image") {
                continue;
            }
            let Some(u) = d
                .get(b"SMask")
                .and_then(Object::as_ref_id)
                .and_then(|mid| masks.get_mut(&mid))
            else {
                continue;
            };
            if !u.matte || u.parents.iter().any(|(p, _)| p == id) || u.kept.is_some() {
                continue;
            }
            u.kept = Some(if scan.painted.contains_key(&Target::Object(*id)) {
                Reason::HiddenLayer
            } else {
                Reason::Matte
            });
        }
    }
    // Родители по порядку номеров; маска с `/Matte` — вместе с родителем.
    let mut matte_sizes: BTreeMap<ObjId, BTreeSet<String>> = BTreeMap::new();
    let mut pending: Vec<Pending> = Vec::new();
    for (target, painted) in &scan.painted {
        let Target::Object(id) = *target else {
            continue;
        };
        if kept.contains_key(target) {
            continue;
        }
        let Some(image) = &painted.image else {
            continue;
        };
        let matte = matte_parents.get(&id).copied();
        if let Some(mid) = matte
            && masks.get(&mid).is_some_and(|u| u.kept.is_some())
        {
            kept.insert(*target, Reason::Matte);
            continue;
        }
        let mut work = Work::new(usize::MAX);
        let mut opened = match ifpdf_image::open(doc, image, None, &limits.image, &mut work) {
            Ok(o) => o,
            Err(e) => {
                kept.insert(*target, refused(*target, e)?);
                if let Some(mid) = matte {
                    matte_sizes.entry(mid).or_default().insert("kept".into());
                }
                continue;
            }
        };
        let before = (counts(report), report.jpx_new_space);
        match one(
            doc,
            plan,
            limits,
            *target,
            id,
            &mut opened,
            image,
            &painted.matrices,
            None,
            None,
            false,
            &mut held,
            report,
        )? {
            Err(reason) => {
                kept.insert(*target, reason);
                if let Some(mid) = matte {
                    matte_sizes.entry(mid).or_default().insert("kept".into());
                }
            }
            Ok(None) => {
                if let Some(mid) = matte {
                    matte_sizes.entry(mid).or_default().insert("none".into());
                }
            }
            Ok(Some((act, change))) => {
                let size = match act {
                    Action::Resample(s) => Some(s),
                    _ => None,
                };
                if let Some(mid) = matte {
                    matte_sizes
                        .entry(mid)
                        .or_default()
                        .insert(format!("{size:?}"));
                }
                let undo =
                    matte.map(|_| (before.0, counts(report), report.jpx_new_space - before.1));
                pending.push((*target, change, matte.zip(size), undo));
            }
        }
    }
    // Маски с `/Matte`: тем же размером, что родитель; разные f у родителей — все
    // оставлены (Т5).
    let mut matte_done: BTreeMap<ObjId, bool> = BTreeMap::new();
    for (target, change, pair, counted) in pending {
        let Some((mid, size)) = pair else {
            changes.push(change);
            continue;
        };
        if matte_sizes.get(&mid).is_some_and(|s| s.len() > 1) {
            undo(report, &mut held, target, &change, counted.as_ref());
            kept.insert(target, Reason::Matte);
            kept.insert(Target::Object(mid), Reason::Matte);
            continue;
        }
        if let Some(ok) = matte_done.get(&mid) {
            if *ok {
                changes.push(change);
            } else {
                undo(report, &mut held, target, &change, counted.as_ref());
                kept.insert(target, Reason::Matte);
            }
            continue;
        }
        let u = &masks[&mid];
        let (pid, src) = &u.parents[0];
        let parent_image = scan.painted[&Target::Object(*pid)].image.as_ref();
        let done = match parent_image.map(|p| ifpdf_image::smask::soft_mask(doc, p, src)) {
            Some(Ok(sm)) => {
                let mut work = Work::new(usize::MAX);
                match ifpdf_image::smask::open_smask(doc, &sm, &limits.image, &mut work) {
                    Ok(mut opened) => {
                        let l = opened.layout();
                        let parent = stream_dict(doc, *pid);
                        let same = parent.is_some_and(|(d, _)| {
                            d.get(b"Width").and_then(Object::as_int) == Some(i64::from(l.width))
                                && d.get(b"Height").and_then(Object::as_int)
                                    == Some(i64::from(l.height))
                        });
                        if same {
                            one(
                                doc,
                                plan,
                                limits,
                                Target::Object(mid),
                                mid,
                                &mut opened,
                                sm.image(),
                                &u.matrices,
                                Some(Some(size)),
                                None,
                                true,
                                &mut held,
                                report,
                            )?
                        } else {
                            Err(Reason::Matte)
                        }
                    }
                    Err(e) => Err(refused(Target::Object(mid), e)?),
                }
            }
            Some(Err(e)) => Err(refused(Target::Object(mid), e)?),
            None => Err(Reason::Damaged("/SMask: no parent event".into())),
        };
        match done {
            Ok(Some((_, mc))) => {
                report.matte_pairs += 1;
                changes.push(mc);
                changes.push(change);
                matte_done.insert(mid, true);
            }
            Ok(None) => {
                changes.push(change);
                matte_done.insert(mid, true);
            }
            Err(r) => {
                undo(report, &mut held, target, &change, counted.as_ref());
                kept.insert(Target::Object(mid), r);
                kept.insert(target, Reason::Matte);
                matte_done.insert(mid, false);
            }
        }
    }
    // Маски без `/Matte` и `/Mask`-потоки: своё решение по своему ppi на рисованиях
    // родителей (Т5).
    for (mid, u) in &masks {
        let target = Target::Object(*mid);
        if u.matte {
            if let Some(r) = &u.kept {
                kept.entry(target).or_insert_with(|| r.clone());
            }
            continue;
        }
        if let Some(r) = &u.kept {
            kept.insert(target, r.clone());
            continue;
        }
        let (pid, src) = &u.parents[0];
        let mut work = Work::new(usize::MAX);
        let result = if u.soft {
            let Some(parent) = scan.painted[&Target::Object(*pid)].image.as_ref() else {
                continue;
            };
            match ifpdf_image::smask::soft_mask(doc, parent, src) {
                Ok(sm) => {
                    match ifpdf_image::smask::open_smask(doc, &sm, &limits.image, &mut work) {
                        Ok(mut opened) => one(
                            doc,
                            plan,
                            limits,
                            target,
                            *mid,
                            &mut opened,
                            sm.image(),
                            &u.matrices,
                            None,
                            None,
                            true,
                            &mut held,
                            report,
                        )?,
                        Err(e) => Err(refused(target, e)?),
                    }
                }
                Err(e) => Err(refused(target, e)?),
            }
        } else {
            let parent = scan.painted[&Target::Object(*pid)].image.as_ref();
            match (
                parent,
                ifpdf_image::open_mask(doc, src, &limits.image, &mut work),
            ) {
                (Some(parent), Ok(mut opened)) => {
                    // Поток `/Mask` — класс M (Т4): маска трафарета, событие — родителя.
                    let f_image = parent.clone();
                    one(
                        doc,
                        plan,
                        limits,
                        target,
                        *mid,
                        &mut opened,
                        &f_image,
                        &u.matrices,
                        None,
                        None,
                        false,
                        &mut held,
                        report,
                    )?
                }
                (_, Err(e)) => Err(refused(target, e)?),
                (None, _) => continue,
            }
        };
        match result {
            Ok(Some((_, c))) => changes.push(c),
            Ok(None) => {}
            Err(r) => {
                kept.insert(target, r);
            }
        }
    }
    let mask_ids: BTreeSet<ObjId> = masks.keys().copied().collect();
    unpainted(doc, scan, &mask_ids, &reached, &mut kept, report)?;
    let batch = inline_images(doc, plan, limits, scan, &mut kept, &mut held, report)?;
    report.kept.extend(kept);
    report.kept.sort();
    changes.sort_by_key(|c| c.id);
    Ok((changes, batch))
}
