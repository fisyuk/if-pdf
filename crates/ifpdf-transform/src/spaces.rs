//! Объекты пространств П1б (бриф П1б, пп. 2, 4): правила — отдельными функциями (их зовёт
//! S1-54 Ч3). Цвет — тем же путём, что рендер: запись Indexed переводит `Converter` через
//! само пространство Indexed (лист базы — в режиме базы Indexed: байт записи в диапазон
//! базы, путь C), а не через базу как цвет пространства — иначе база Lab читала бы байт/255
//! как L в [0, 1].
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Intent, Reading};
use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::filter::Work;
use ifpdf_model::{Dict, Document, Name, ObjId, Object, Value};

use crate::numbers;
use crate::pass::{Colors, FunctionUse, Kind, TableUse, contains_ref};
use crate::plan::Model;

/// Таблица Indexed `space` (база переводится, бриф П1б, п. 2) над DeviceCMYK при намерении
/// `intent`: запись i — пластины рендера исходника для индекса i, байт — ближайший к пластине
/// по чтению рендера путём C ([`numbers::table_byte`]); итог — (hival + 1)·4 байт. `Ok(Err(вид))` — отказ
/// `transform.not_ready` с этим видом (короткая таблица; ICC-серое базы при
/// `override_embedded`).
pub(crate) fn indexed_cmyk(
    colors: &mut Colors<'_>,
    space: &Arc<ColorSpace>,
    intent: Intent,
) -> Result<Result<Vec<u8>, &'static str>, String> {
    let ColorSpace::Indexed {
        base,
        hival,
        lookup,
    } = space.as_ref()
    else {
        return Ok(Err("not an Indexed space"));
    };
    let short = colors
        .converter
        .indexed_table(base, *hival, lookup)
        .map_err(|e| format!("{e:?}"))?
        .is_none();
    if short {
        return Ok(Err("short Indexed table"));
    }
    let space = match overridden(colors, base, *hival, lookup) {
        Ok(Some(replaced)) => replaced,
        Ok(None) => space.clone(),
        Err(kind) => return Ok(Err(kind)),
    };
    let mut table = Vec::with_capacity((usize::from(*hival) + 1) * 4);
    for index in 0..=*hival {
        let mut plates = [0u16; 4];
        colors
            .converter
            .convert(&space, &[f32::from(index)], intent, &mut plates)
            .map_err(|e| format!("{e:?}"))?;
        table.extend(plates.map(numbers::table_byte));
    }
    Ok(Ok(table))
}

/// Новая выборка запасного DeviceCMYK (бриф П1б, п. 4, §7.10.2): `/Size` — `m` на каждый из
/// `inputs` входов, отсчёты 16 бит big-endian по 4 выхода, первый вход быстрее.
#[derive(Clone, Debug)]
pub(crate) struct Sampled {
    pub inputs: usize,
    /// Outputs: 4 for a DeviceCMYK alternate; the model's components for a shading (П3).
    pub outputs: usize,
    /// `/Domain` (2 numbers per input); empty: `[0 1]` per input.
    pub domain: Vec<f64>,
    pub m: u32,
    /// Отсчёты — общим `Arc`: итог из кэша прохода не копируется при каждой покраске.
    pub data: Arc<[u8]>,
    /// Порог середин не пройден и на потолке.
    pub ceiling: bool,
    /// Потолок меньше 8 (n ≥ 7): `transform.sampled`.
    pub coarse: bool,
}

/// Порядок — по полям (входы, m, отсчёты, флаги); общий `Arc` отсчётов равен себе без
/// сравнения байт (итог из кэша прохода — тот же `Arc`).
impl Ord for Sampled {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.inputs
            .cmp(&other.inputs)
            .then(self.outputs.cmp(&other.outputs))
            .then_with(|| {
                self.domain.len().cmp(&other.domain.len()).then_with(|| {
                    self.domain
                        .iter()
                        .zip(&other.domain)
                        .map(|(a, b)| a.total_cmp(b))
                        .find(|o| o.is_ne())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            })
            .then(self.m.cmp(&other.m))
            .then_with(|| {
                if Arc::ptr_eq(&self.data, &other.data) {
                    std::cmp::Ordering::Equal
                } else {
                    self.data.cmp(&other.data)
                }
            })
            .then(self.ceiling.cmp(&other.ceiling))
            .then(self.coarse.cmp(&other.coarse))
    }
}

impl PartialOrd for Sampled {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Sampled {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl Eq for Sampled {}

impl Sampled {
    /// Словарь потока функции типа 0.
    pub(crate) fn dict(&self) -> Dict {
        let int = |v: i64| Object::Int(v);
        let unit =
            |count: usize| Object::Array((0..count).flat_map(|_| [int(0), int(1)]).collect());
        let mut dict = Dict::default();
        dict.insert(Name::new(&b"FunctionType"[..]), int(0));
        let domain = if self.domain.is_empty() {
            unit(self.inputs)
        } else {
            Object::Array(
                self.domain
                    .iter()
                    .map(|v| match ifpdf_model::Real::new(*v) {
                        _ if v.fract() == 0.0 => int(*v as i64),
                        Ok(real) => Object::Real(real),
                        Err(_) => int(0),
                    })
                    .collect(),
            )
        };
        dict.insert(Name::new(&b"Domain"[..]), domain);
        dict.insert(Name::new(&b"Range"[..]), unit(self.outputs));
        dict.insert(
            Name::new(&b"Size"[..]),
            Object::Array(vec![int(i64::from(self.m)); self.inputs]),
        );
        dict.insert(Name::new(&b"BitsPerSample"[..]), int(16));
        dict.insert(Name::new(&b"Order"[..]), int(1));
        dict
    }

    /// Поток функции для записи: словарь с `/Filter /FlateDecode` (§7.4.4) и сжатые
    /// отсчёты — Flate новым компрессором на поток, уровень 6, как прочие новые потоки
    /// движка (решение координатора по ревью диффа П1б, рд4). При [`PREDICTOR`] — строки
    /// PNG (§7.4.4.4) по `m` отсчётов первого входа, 4 выхода по 16 бит. В `/DecodeParms` —
    /// `/Colors 8 /BitsPerComponent 8`: те же 8 байт на отсчёт и те же байты строки, что
    /// `/Colors 4 /BitsPerComponent 16`, но 16 бит предиктора — с PDF 1.5, а `Colors` больше 4 —
    /// с PDF 1.3 (ISO 32000-2, табл. 8); заголовок transform не меняет (ревью диффа, рд9).
    pub(crate) fn stream(&self) -> std::io::Result<(Dict, Vec<u8>)> {
        use std::io::Write as _;
        let mut dict = self.dict();
        let row = self.m as usize * 2 * self.outputs;
        let filtered;
        let data: &[u8] = match PREDICTOR {
            Some(kind) if row > 0 && self.data.len().is_multiple_of(row) => {
                filtered = png_rows(&self.data, row, kind, 2 * self.outputs);
                let int = |v: i64| Object::Int(v);
                let mut parms = Dict::default();
                parms.insert(Name::new(&b"Predictor"[..]), int(10 + i64::from(kind)));
                parms.insert(Name::new(&b"Colors"[..]), int(2 * self.outputs as i64));
                parms.insert(Name::new(&b"BitsPerComponent"[..]), int(8));
                parms.insert(Name::new(&b"Columns"[..]), int(i64::from(self.m)));
                dict.insert(Name::new(&b"DecodeParms"[..]), Object::Dict(parms));
                &filtered
            }
            _ => &self.data,
        };
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        encoder.write_all(data)?;
        let packed = encoder.finish()?;
        dict.insert(
            Name::new(&b"Filter"[..]),
            Object::Name(Name::new(&b"FlateDecode"[..])),
        );
        Ok((dict, packed))
    }
}

/// Предиктор PNG новых функций (§7.4.4.4, тип фильтра строки PNG: 1 Sub, 2 Up, 4 Paeth;
/// `None` — без предиктора): Paeth — на 78 страницах корпуса байты новых функций меньше на
/// 57,5 % (Sub — так же, Up — без выигрыша), на синтетике n = 2…4 — меньше всех
/// (`measurements.md`, «Рд4»; решение координатора — включить при выигрыше ≥ 10 %).
const PREDICTOR: Option<u8> = Some(4);

/// Строки PNG фильтра `kind` (1 Sub, 2 Up, 4 Paeth) по `row` байт, `bpp` байт на отсчёт
/// (8 у запасного DeviceCMYK; 2 на выход модели у шейдинга, П3).
fn png_rows(data: &[u8], row: usize, kind: u8, bpp: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / row);
    let zero = vec![0u8; row];
    let mut above: &[u8] = &zero;
    for line in data.chunks(row) {
        out.push(kind);
        // Байты: x, a (левее на отсчёт), b (выше), c (выше и левее); вне строки — 0.
        let left = std::iter::repeat_n(0u8, bpp).chain(line.iter().copied());
        let up_left = std::iter::repeat_n(0u8, bpp).chain(above.iter().copied());
        for (((x, a), b), c) in line.iter().zip(left).zip(above.iter()).zip(up_left) {
            let predicted = match kind {
                1 => a,
                2 => *b,
                _ => paeth(a, *b, c),
            };
            out.push(x.wrapping_sub(predicted));
        }
        above = line;
    }
    out
}

/// Предсказатель Paeth (PNG, ISO/IEC 15948 §9.4).
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Отказ выборки: `transform.not_ready` с видом или предел работы.
#[derive(Debug)]
pub(crate) enum Refused {
    NotReady(&'static str),
    Limit,
}

/// Наибольшее m с mⁿ ≤ 2²⁰ (⌊2^(20/n)⌋).
pub(crate) fn ceiling(n: usize) -> u32 {
    let fits = |m: u64| {
        (0..n)
            .try_fold(1u64, |acc, _| acc.checked_mul(m))
            .is_some_and(|p| p <= 1 << 20)
    };
    let mut m = 1u64;
    while fits(m + 1) {
        m += 1;
    }
    m as u32
}

/// Ряд m (бриф П1б, п. 4): 1 вход — 1 024; n ≥ 2 — 8, 16, 32, … ниже потолка, затем потолок;
/// потолок < 8 — он один.
pub(crate) fn series(n: usize) -> Vec<u32> {
    if n == 1 {
        return vec![1024];
    }
    let top = ceiling(n);
    let mut out = Vec::new();
    let mut m = 8;
    while m < top {
        out.push(m);
        m *= 2;
    }
    out.push(top);
    out
}

/// Узлы сетки m по n входам (первый вход быстрее): точка `index` — координаты
/// `(digit + shift) / (m - 1)`.
fn point(index: u64, n: usize, m: u32, cells: u64, shift: f64, out: &mut [f32]) {
    let mut rest = index;
    for slot in out.iter_mut().take(n) {
        let digit = rest % cells;
        rest /= cells;
        *slot = ((digit as f64 + shift) / f64::from(m - 1)) as f32;
    }
}

/// Выборка Separation или DeviceN `space` над переводимым запасным при намерении `intent`
/// (бриф П1б, п. 4): узел — прежняя функция (`ifpdf_color::function`, как рендер) → запасное →
/// пластины (`Colors::plates`) → отсчёт [`numbers::sample`]; m — наименьшее из [`series`], при
/// котором в серединах всех ячеек чтение рендера новой выборки (среднее 2ⁿ углов, путь C)
/// отличается от прямого перевода ≤ 128 на каждой пластине. `work` — остаток работы; итог —
/// выборка и израсходованная работа (узлы и середины).
pub(crate) fn sampled(
    colors: &mut Colors<'_>,
    space: &ColorSpace,
    intent: Intent,
    work: u64,
) -> Result<Result<(Sampled, u64), Refused>, String> {
    let (alternate, tint, n) = match space {
        ColorSpace::Separation {
            alternate, tint, ..
        } => (alternate, tint, 1),
        ColorSpace::DeviceN {
            alternate,
            tint,
            names,
            ..
        } => (alternate, tint, names.len()),
        _ => return Ok(Err(Refused::NotReady("not a Separation or DeviceN space"))),
    };
    sampled_parts(colors, alternate, tint, n, intent, work)
}

/// [`sampled`] by the parts of a definition: the alternate, the tint function and the number
/// of its inputs (a definition the pass did not parse: `crate::inks`, an entry it does not
/// reach).
pub(crate) fn sampled_parts(
    colors: &mut Colors<'_>,
    alternate: &ColorSpace,
    tint: &Src,
    n: usize,
    intent: Intent,
    work: u64,
) -> Result<Result<(Sampled, u64), Refused>, String> {
    if n > 20 {
        return Ok(Err(Refused::NotReady(
            "DeviceN with more than 20 components",
        )));
    }
    if is_lab_icc(colors, alternate) {
        return Ok(Err(Refused::NotReady(
            "alternate ICCBased with Lab profile",
        )));
    }
    let node = match tint {
        Src::Value(value) => Node::Value(value.clone()),
        Src::Inline(object) => Node::Object(object.clone()),
    };
    let limits = colors.color_limits;
    let mut decoded = Work::new(limits.decoded);
    let function = match Function::parse(
        &mut Reader {
            doc: colors.doc,
            limits: &limits,
            work: &mut decoded,
            reading: Reading::Gs,
        },
        node,
    )
    .map_err(|e| format!("{e:?}"))?
    {
        Ok(function) => function,
        Err(_) => return Ok(Err(Refused::NotReady("tint function not readable"))),
    };
    let outputs = alternate.components();
    if function.inputs() != n || function.outputs() != outputs {
        return Ok(Err(Refused::NotReady("tint function inputs or outputs")));
    }
    let alternate = Arc::new(alternate.clone());
    let direct =
        |colors: &mut Colors<'_>, input: &[f32]| -> Result<Result<[u16; 4], Refused>, String> {
            let mut out = vec![0f32; outputs];
            if function.eval(input, &mut out, Reading::Gs).is_err() {
                return Ok(Err(Refused::NotReady("tint function evaluation fault")));
            }
            let components: Vec<f64> = out.iter().map(|v| f64::from(*v)).collect();
            colors.plates(&alternate, &components, intent).map(Ok)
        };
    // The written outputs: DeviceCMYK plates, at gray and RGB (the inks step's
    // compositions, S1-52 decision 5) the target group's values of the model.
    let model = colors.target.model;
    let written = model.components();
    let sample = |plates: [u16; 4]| match model {
        Model::Cmyk => plates.map(numbers::sample),
        _ => plates.map(numbers::unit_sample),
    };
    let series = series(n);
    let last = series.len() - 1;
    let mut spent = 0u64;
    let mut input = vec![0f32; n];
    for (step, &m) in series.iter().enumerate() {
        let nodes = u64::from(m).pow(n as u32);
        let cells = u64::from(m - 1).pow(n as u32);
        let check = n > 1 && m >= 8;
        let cost = nodes + if check { cells } else { 0 };
        spent += cost;
        if spent > work {
            return Ok(Err(Refused::Limit));
        }
        let mut samples: Vec<[u16; 4]> = Vec::with_capacity(nodes as usize);
        for index in 0..nodes {
            point(index, n, m, u64::from(m), 0.0, &mut input);
            match direct(colors, &input)? {
                Ok(plates) => samples.push(sample(plates)),
                Err(refused) => return Ok(Err(refused)),
            }
        }
        let mut pass = true;
        if check {
            'cells: for cell in 0..cells {
                point(cell, n, m, u64::from(m - 1), 0.5, &mut input);
                let want = match direct(colors, &input)? {
                    Ok(plates) => plates,
                    Err(refused) => return Ok(Err(refused)),
                };
                let read = midpoint(&samples, cell, n, m, model);
                if read
                    .iter()
                    .zip(&want)
                    .take(written)
                    .any(|(a, b)| a.abs_diff(*b) > 128)
                {
                    pass = false;
                    break 'cells;
                }
            }
        }
        if pass || step == last {
            let data: Vec<u8> = samples
                .iter()
                .flat_map(|plates| plates.iter().take(written).flat_map(|s| s.to_be_bytes()))
                .collect();
            return Ok(Ok((
                Sampled {
                    inputs: n,
                    outputs: written,
                    domain: Vec::new(),
                    m,
                    data: data.into(),
                    ceiling: !pass,
                    coarse: m < 8 && n > 1,
                },
                spent,
            )));
        }
    }
    Ok(Err(Refused::NotReady("empty sampling series")))
}

/// Чтение рендером новой выборки в середине ячейки `cell`: полилинейная интерполяция
/// (§7.10.2, `/Order 1`) в середине — среднее 2ⁿ углов; компонента DeviceCMYK → путь C.
fn midpoint(samples: &[[u16; 4]], cell: u64, n: usize, m: u32, model: Model) -> [u16; 4] {
    let m = u64::from(m);
    let mut base = 0u64;
    let (mut rest, mut stride) = (cell, 1u64);
    let mut strides = Vec::with_capacity(n);
    for _ in 0..n {
        base += (rest % (m - 1)) * stride;
        rest /= m - 1;
        strides.push(stride);
        stride *= m;
    }
    let mut sum = [0f64; 4];
    for corner in 0..(1u64 << n) {
        let offset: u64 = strides
            .iter()
            .enumerate()
            .filter(|(bit, _)| corner >> bit & 1 == 1)
            .map(|(_, s)| s)
            .sum();
        if let Some(plates) = samples.get((base + offset) as usize) {
            for (acc, s) in sum.iter_mut().zip(plates) {
                *acc += f64::from(*s);
            }
        }
    }
    let corners = (1u64 << n) as f64;
    sum.map(|acc| {
        let c = (acc / corners / 65535.0) as f32;
        match model {
            Model::Cmyk => numbers::read_plate(c),
            // A gray or RGB component is read as the target group's value (S1-72 Р5).
            _ => ifpdf_color::quant::unit(c),
        }
    })
}

/// Запасное ICCBased с профилем пространства Lab (рендер его не готов, бриф П1б, п. 4).
fn is_lab_icc(colors: &Colors<'_>, alternate: &ColorSpace) -> bool {
    let ColorSpace::IccBased { profile, .. } = alternate else {
        return false;
    };
    let id = match profile {
        Src::Value(value) => value.id(),
        Src::Inline(object) => object.as_ref_id(),
    };
    id.and_then(|id| crate::pass::decoded(colors.doc, id))
        .is_some_and(|bytes| bytes.get(16..20) == Some(&b"Lab "[..]))
}

/// `override_embedded` у цели CMYK (как `Colors::plates`; другая модель — отказ
/// `object_kind`): база ICCBased N = 3, 4 — DeviceRGB, DeviceCMYK
/// (профили `sources`); N = 1 — отказ (связь `sources.gray` в четыре краски у базы Indexed не
/// готова). `Ok(None)` — база не меняется.
fn overridden(
    colors: &Colors<'_>,
    base: &ColorSpace,
    hival: u8,
    lookup: &Src,
) -> Result<Option<Arc<ColorSpace>>, &'static str> {
    if !colors.target.override_embedded {
        return Ok(None);
    }
    let ColorSpace::IccBased { n, .. } = base else {
        return Ok(None);
    };
    let device = match n {
        1 => return Err("Indexed over ICC gray with override_embedded"),
        3 => ColorSpace::DeviceRGB,
        _ => ColorSpace::DeviceCMYK,
    };
    Ok(Some(Arc::new(ColorSpace::Indexed {
        base: Box::new(device),
        hival,
        lookup: lookup.clone(),
    })))
}

/// Новые значения объектов пространств П1б (бриф П1б, пп. 1–4): Indexed — база
/// `/DeviceCMYK` и записанная таблица строкой (база ICC = P — таблица прежняя, Т3; база
/// Separation или DeviceN — по п. 4, таблица та же); `[/Pattern база]` — база по тому же
/// правилу; Separation и DeviceN — запасное `/DeviceCMYK`, функция — ссылка на новую выборку
/// (запасное ICC = P — функция прежняя). Косвенный массив правится на месте тем же номером
/// (`objects`), прямой — новым значением записи. Новые функции — номерами с `next` в порядке
/// обхода, одинаковая выборка — одна функция (принцип 3).
pub(crate) struct Rewrite<'a> {
    pub doc: &'a Document,
    pub tables: &'a [TableUse],
    pub functions: &'a [FunctionUse],
    /// Косвенные объекты пространств → новое значение.
    pub objects: BTreeMap<ObjId, Object>,
    /// Номер следующей новой функции.
    pub next: u32,
    /// Новые функции по номерам.
    pub added: Vec<(ObjId, Sampled)>,
    shared: BTreeMap<Sampled, ObjId>,
    /// Снятые ссылки: прежние потоки таблиц, функции, базы и запасные.
    pub removed_refs: usize,
    pub indexed: usize,
    pub patterns: usize,
    pub separations: usize,
    pub device_n: usize,
    /// Записи `/Colorants`, переписанные как Separation.
    pub colorants: usize,
}

impl<'a> Rewrite<'a> {
    pub(crate) fn new(
        doc: &'a Document,
        tables: &'a [TableUse],
        functions: &'a [FunctionUse],
        next: u32,
    ) -> Rewrite<'a> {
        Rewrite {
            doc,
            tables,
            functions,
            objects: BTreeMap::new(),
            next,
            added: Vec::new(),
            shared: BTreeMap::new(),
            removed_refs: 0,
            indexed: 0,
            patterns: 0,
            separations: 0,
            device_n: 0,
            colorants: 0,
        }
    }
}

impl Rewrite<'_> {
    /// Значение `object` (прямое или ссылка) пространства `space`: ссылка — правка на месте,
    /// значение то же; прямое — новое. `Err` — вид отказа `transform.not_ready`.
    pub(crate) fn value(
        &mut self,
        colors: &mut Colors<'_>,
        object: &Object,
        space: &ColorSpace,
    ) -> Result<Object, String> {
        let Object::Ref(id) = object else {
            return self.node(colors, object, space);
        };
        if !self.objects.contains_key(id) {
            let resolved = ifpdf_content::edit::resolve(self.doc, object)
                .map_err(|e| format!("{e:?}"))?
                .ok_or("color space object not found")?;
            let new = self.node(colors, &resolved, space)?;
            self.objects.insert(*id, new);
        }
        Ok(object.clone())
    }

    fn node(
        &mut self,
        colors: &mut Colors<'_>,
        object: &Object,
        space: &ColorSpace,
    ) -> Result<Object, String> {
        // The Device name of a base or alternate of the kind `kind`: `/DeviceGray` for a
        // grey replaced under `gray: KOnly`, else `/DeviceCMYK` (objects only at CMYK).
        let device = |kind: Kind| Object::Name(Name::new(kind.device_name(b"DeviceCMYK")));
        let Object::Array(items) = object else {
            return Err("color space object not an array".into());
        };
        let mut new = items.clone();
        let mismatch = || "color space object does not match its space".to_string();
        match (space, new.as_mut_slice()) {
            (ColorSpace::Indexed { base, lookup, .. }, [_, base_slot, _, table_slot]) => {
                match colors.kind(base) {
                    Kind::Object => {
                        let old = base_slot.clone();
                        *base_slot = self.value(colors, &old, base)?;
                    }
                    kind => {
                        if !kind.as_is() {
                            let table = self.table(lookup)?;
                            self.replace(table_slot, Object::Str(table));
                        }
                        self.replace(base_slot, device(kind));
                    }
                }
                self.indexed += 1;
            }
            (ColorSpace::Pattern { base: Some(base) }, [_, base_slot]) => {
                if matches!(
                    base.as_ref(),
                    ColorSpace::Indexed { .. }
                        | ColorSpace::Separation { .. }
                        | ColorSpace::DeviceN { .. }
                ) {
                    let old = base_slot.clone();
                    *base_slot = self.value(colors, &old, base)?;
                } else {
                    let kind = colors.kind(base);
                    self.replace(base_slot, device(kind));
                }
                self.patterns += 1;
            }
            (
                ColorSpace::Separation {
                    alternate, tint, ..
                },
                [_, _, alternate_slot, tint_slot],
            ) => {
                self.alternate(colors, alternate, tint, alternate_slot, tint_slot)?;
                self.separations += 1;
            }
            (
                ColorSpace::DeviceN {
                    alternate,
                    tint,
                    attributes,
                    ..
                },
                [_, _, alternate_slot, tint_slot, rest @ ..],
            ) => {
                if matches!(
                    colors.kind(alternate),
                    Kind::Translate | Kind::Identity | Kind::GrayDevice
                ) {
                    self.alternate(colors, alternate, tint, alternate_slot, tint_slot)?;
                }
                if let (Some(Src::Value(value)), Some(slot)) = (attributes, rest.first_mut()) {
                    self.in_place(colors, value, slot, Self::attributes)?;
                }
                self.device_n += 1;
            }
            _ => return Err(mismatch()),
        }
        Ok(Object::Array(new))
    }

    /// Запасное → `/DeviceCMYK`, функция → ссылка на новую выборку (запасное ICC = P —
    /// функция прежняя, Т3).
    fn alternate(
        &mut self,
        colors: &mut Colors<'_>,
        alternate: &ColorSpace,
        tint: &Src,
        alternate_slot: &mut Object,
        tint_slot: &mut Object,
    ) -> Result<(), String> {
        let result = self
            .functions
            .iter()
            .find(|used| used.src.same(tint))
            .map(|used| used.results().iter().next().cloned().flatten());
        let kind = colors.kind(alternate);
        if result.is_none() && !kind.as_is() {
            return Err("tint function without a converted use".into());
        }
        // `Some(None)` — запасное ICC = P (Т3): функция прежняя.
        if let Some(Some(sampled)) = result {
            let id = match self.shared.get(&sampled) {
                Some(id) => *id,
                None => {
                    let id = ObjId::new(self.next, 0);
                    self.next += 1;
                    self.shared.insert(sampled.clone(), id);
                    self.added.push((id, sampled));
                    id
                }
            };
            self.replace(tint_slot, Object::Ref(id));
        }
        self.replace(
            alternate_slot,
            Object::Name(Name::new(kind.device_name(b"DeviceCMYK"))),
        );
        Ok(())
    }

    /// Правка значения `value` в `slot` правилом `edit`: ссылка — объект на месте тем же
    /// номером (один раз), прямое — в `slot`. Итог — `slot` изменён.
    fn in_place(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        slot: &mut Object,
        edit: fn(&mut Self, &mut Colors<'_>, &Value, &mut Object) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let Some(target) = crate::attributes::resolved(self.doc, value.clone()) else {
            return Ok(false);
        };
        let Object::Ref(id) = slot else {
            return edit(self, colors, &target, slot);
        };
        if self.objects.contains_key(id) {
            return Ok(false);
        }
        let Some(mut object) = target.object().cloned() else {
            return Ok(false);
        };
        if edit(self, colors, &target, &mut object)? {
            self.objects.insert(*id, object);
        }
        Ok(false)
    }

    /// Атрибуты DeviceN (бриф П1б, п. 4): `/Colorants` и `/Process`.
    fn attributes(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        object: &mut Object,
    ) -> Result<bool, String> {
        let Object::Dict(dict) = object else {
            return Ok(false);
        };
        let mut changed = false;
        for (key, edit) in [
            (
                &b"Colorants"[..],
                Self::colorants
                    as fn(&mut Self, &mut Colors<'_>, &Value, &mut Object) -> Result<bool, String>,
            ),
            (&b"Process"[..], Self::process),
        ] {
            let (Some(inner), Some(mut slot)) = (value.key(key), dict.get(key).cloned()) else {
                continue;
            };
            if self.in_place(colors, &inner, &mut slot, edit)? {
                dict.insert(Name::new(key), slot);
                changed = true;
            }
        }
        Ok(changed)
    }

    /// `/Colorants`: запись, функцию которой перевёл проход (`FunctionUse` по `Src`
    /// функции), — как Separation (ссылка — на месте); прочие не трогаются.
    fn colorants(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        object: &mut Object,
    ) -> Result<bool, String> {
        let Object::Dict(dict) = object else {
            return Ok(false);
        };
        let names: Vec<Name> = dict.iter().map(|(name, _)| name.clone()).collect();
        let mut changed = false;
        for name in names {
            let Some(entry) = value
                .key(name.as_bytes())
                .and_then(|v| crate::attributes::resolved(self.doc, v))
            else {
                continue;
            };
            let Ok(colorant) = crate::attributes::separation(self.doc, &entry, name.clone()) else {
                continue;
            };
            let ColorSpace::Separation {
                tint, alternate, ..
            } = colorant.space.as_ref()
            else {
                continue;
            };
            // Запасное записи не переводится (DeviceCMYK, особое) — запись как есть (Т4), даже
            // если её функцию проход видел у другого пространства (ревью диффа П1б, рд3).
            if !matches!(
                colors.kind(alternate),
                Kind::Translate | Kind::Identity | Kind::GrayDevice
            ) {
                continue;
            }
            if !self.functions.iter().any(|used| used.src.same(tint)) {
                continue;
            }
            let Some(slot) = dict.get(name.as_bytes()).cloned() else {
                continue;
            };
            let separations = self.separations;
            let new = self.value(colors, &slot, &colorant.space)?;
            self.separations = separations;
            self.colorants += 1;
            if !matches!(slot, Object::Ref(_)) {
                dict.insert(name, new);
                changed = true;
            }
        }
        Ok(changed)
    }

    /// `/Process`: `/ColorSpace` ICC = P → `/DeviceCMYK` (Т3); DeviceCMYK — как есть (иное
    /// проход отказал).
    fn process(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        object: &mut Object,
    ) -> Result<bool, String> {
        let Object::Dict(dict) = object else {
            return Ok(false);
        };
        let Some(space) = value
            .key(b"ColorSpace")
            .and_then(|v| crate::attributes::resolved(self.doc, v))
        else {
            return Ok(false);
        };
        let Ok((space, _)) = crate::attributes::simple(self.doc, &space) else {
            return Ok(false);
        };
        if matches!(space, ColorSpace::DeviceCMYK) || colors.kind(&space) != Kind::Identity {
            return Ok(false);
        }
        let Some(mut slot) = dict.get(b"ColorSpace").cloned() else {
            return Ok(false);
        };
        self.replace(&mut slot, Object::Name(Name::new(&b"DeviceCMYK"[..])));
        dict.insert(Name::new(&b"ColorSpace"[..]), slot);
        Ok(true)
    }

    /// Записанная таблица объекта Indexed (`Src` таблицы, Т9): один результат — его байты.
    fn table(&self, lookup: &Src) -> Result<Vec<u8>, String> {
        self.tables
            .iter()
            .find(|used| used.src.same(lookup))
            .and_then(|used| used.results().iter().next().cloned().flatten())
            .ok_or_else(|| "Indexed table without a converted use".into())
    }

    fn replace(&mut self, slot: &mut Object, new: Object) {
        if contains_ref(slot) {
            self.removed_refs += 1;
        }
        *slot = new;
    }
}
