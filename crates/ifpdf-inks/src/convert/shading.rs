//! Шейдинги (бриф S1-43, Р14; ответ Ильи (Б), решения координатора 2026-12-02):
//! `/ColorSpace` → запасное, `/Function` → композиция f и g одной программой типа 4 или
//! выборка (g или f типа 0, глубина скобок больше 10) — по кускам стыковки f функции
//! типа 0 на 1 024 отсчёта 16 бит, собранные стыковкой с прежними `/Bounds`;
//! `/Background` — переведённый. Под наложением — DeviceN из процессных, не равных нулю
//! тождественно (по виду функций; у выборки — по таблице выхода). Сетка без `/Function`
//! в Separation — `/Function` = g. Каждое вычисление функции — бюджет `function_ops` и
//! кеш правки ([`super::Values`]).
use std::rc::Rc;

use ifpdf_color::function::Function;
use ifpdf_model::{Body, Dict, Name, ObjId, Object};

use super::{Conv, Converter, Error, ImageSpace, OverprintZero, Part};
use crate::function::{self, FSpec, Fail, GSpec, MixPart, Shape};
use crate::walk::Step;

/// Шейдинг для событий интерпретатора: объект или запись прямого словаря.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ShadingKey {
    Id(ObjId),
    Direct(Vec<u8>),
}

/// Ключ прямого словаря — его запись.
pub(crate) fn direct_key(object: &Object) -> Option<ShadingKey> {
    let mut out = Vec::new();
    ifpdf_cos::write::object(&mut out, object).ok()?;
    Some(ShadingKey::Direct(out))
}

/// Шейдинг с переводимым пространством до решения о наложении.
pub(crate) struct ShadingTr {
    pub(crate) key: ShadingKey,
    holder: ObjId,
    path: Vec<Step>,
    /// Выход — DeviceCMYK (наложение решает интерпретатор).
    pub(crate) cmyk: bool,
    indexed: bool,
    space: Object,
    ranges: Vec<(f32, f32)>,
    domain: [f32; 2],
    conv: Rc<Conv>,
    /// Запись `/Function` шейдинга (ссылка или прямое значение): ключ композиции.
    f_key: Vec<u8>,
    f: FSpec,
    fns: Vec<Rc<Function>>,
    g: Option<GSpec>,
    /// Сетка без `/Function` (Separation): запись g.
    mesh_g: Option<Object>,
    background: Option<Vec<f32>>,
    /// Indexed над DeviceN следа (ч. 7, решение 3): маска базы.
    wrap: Option<u8>,
}

/// Новая функция шейдинга. `slot` — номер новой функции: шейдинги с общими f, g,
/// доменом и маской делят один объект (ревью диффа посадки 2, Б-С1; принцип 3).
#[derive(Clone, Debug)]
pub(crate) enum NewFunction {
    Keep,
    Object(Object),
    Calc {
        slot: usize,
        domain: [f32; 2],
        range: Vec<(f32, f32)>,
        program: Rc<Vec<u8>>,
    },
    Sampled {
        slot: usize,
        domain: [f32; 2],
        range: Vec<(f32, f32)>,
        bounds: Vec<f32>,
        pieces: Rc<Vec<Piece>>,
    },
}

/// Ключ композиции: запись f, перевод g ([`Conv::key`]), домен.
pub(crate) type ComposeKey = (Vec<u8>, u64, [u32; 2]);

/// Композиция f и g одного ключа: программа или выборка, процессные, не равные нулю
/// тождественно (по виду функций или по отсчётам), и есть ли «неизвестно».
pub(crate) struct Composed {
    result: Result<function::Writer, (Vec<f32>, Vec<Piece>)>,
}

impl NewFunction {
    /// Номер новой функции.
    pub(crate) fn slot(&self) -> Option<usize> {
        match self {
            NewFunction::Calc { slot, .. } | NewFunction::Sampled { slot, .. } => Some(*slot),
            _ => None,
        }
    }
}

/// Кусок выборки: таблица 1 024 отсчётов на [lo, hi] или константа (пустой кусок).
#[derive(Clone, Debug)]
pub(crate) struct Piece {
    lo: f32,
    hi: f32,
    /// Отсчёты по компонентам, 16 бит; у константы — одна точка.
    values: Vec<u16>,
    constant: bool,
}

/// Правка шейдинга: держатель, путь до словаря, новые `/ColorSpace`, `/Function`,
/// `/Background`.
#[derive(Clone, Debug)]
pub(crate) struct ShadingEdit {
    pub(crate) holder: ObjId,
    pub(crate) path: Vec<Step>,
    pub(crate) space: ImageSpace,
    pub(crate) function: NewFunction,
    pub(crate) background: Option<Object>,
}

const SAMPLES: usize = 1024;

fn pairs(ranges: &[(f32, f32)]) -> Object {
    Object::Array(
        ranges
            .iter()
            .flat_map(|(lo, hi)| [super::real(*lo), super::real(*hi)])
            .collect(),
    )
}

fn reals(values: impl IntoIterator<Item = f32>) -> Object {
    Object::Array(values.into_iter().map(super::real).collect())
}

impl NewFunction {
    /// Запись: новые потоки — через `add`; значение `/Function` или `None` (прежняя).
    pub(crate) fn write<E>(
        &self,
        add: &mut dyn FnMut(Dict, Vec<u8>) -> Result<ObjId, E>,
    ) -> Result<Option<Object>, E> {
        let dict = |ty: i64, domain: [f32; 2], range: &[(f32, f32)]| {
            let mut dict = Dict::default();
            dict.insert(Name::new("FunctionType"), Object::Int(ty));
            dict.insert(Name::new("Domain"), reals(domain));
            dict.insert(Name::new("Range"), pairs(range));
            dict
        };
        match self {
            NewFunction::Keep => Ok(None),
            NewFunction::Object(object) => Ok(Some(object.clone())),
            NewFunction::Calc {
                domain,
                range,
                program,
                ..
            } => {
                let id = add(dict(4, *domain, range), program.to_vec())?;
                Ok(Some(Object::Ref(id)))
            }
            NewFunction::Sampled {
                domain,
                range,
                bounds,
                pieces,
                ..
            } => {
                let mut functions = Vec::new();
                let mut encode = Vec::new();
                for piece in pieces.iter() {
                    if piece.constant {
                        let values: Vec<f32> = piece
                            .values
                            .iter()
                            .zip(range)
                            .map(|(q, (lo, hi))| lo + f32::from(*q) * (hi - lo) / 65535.0)
                            .collect();
                        let mut d = dict(2, [0.0, 1.0], range);
                        d.insert(Name::new("C0"), reals(values.iter().copied()));
                        d.insert(Name::new("C1"), reals(values));
                        d.insert(Name::new("N"), Object::Int(1));
                        functions.push(Object::Dict(d));
                        encode.extend([0.0, 0.0]);
                        continue;
                    }
                    let mut d = dict(0, [piece.lo, piece.hi], range);
                    d.insert(
                        Name::new("Size"),
                        Object::Array(vec![Object::Int(SAMPLES as i64)]),
                    );
                    d.insert(Name::new("BitsPerSample"), Object::Int(16));
                    d.insert(
                        Name::new("Encode"),
                        Object::Array(vec![Object::Int(0), Object::Int(SAMPLES as i64 - 1)]),
                    );
                    d.insert(Name::new("Decode"), pairs(range));
                    let mut data = Vec::with_capacity(piece.values.len() * 2);
                    for value in &piece.values {
                        data.extend_from_slice(&value.to_be_bytes());
                    }
                    functions.push(Object::Ref(add(d, data)?));
                    encode.extend([piece.lo, piece.hi]);
                }
                if let ([only], false) = (functions.as_slice(), pieces.len() > 1) {
                    return Ok(Some(only.clone()));
                }
                let mut d = Dict::default();
                d.insert(Name::new("FunctionType"), Object::Int(3));
                d.insert(Name::new("Domain"), reals(*domain));
                d.insert(Name::new("Functions"), Object::Array(functions));
                d.insert(Name::new("Bounds"), reals(bounds.iter().copied()));
                d.insert(Name::new("Encode"), reals(encode));
                Ok(Some(Object::Dict(d)))
            }
        }
    }
}

fn unsupported(holder: ObjId, why: &str) -> Error {
    Error::new(
        "inks.convert_unsupported",
        format!("shading {}: {why}", holder.num),
    )
    .at(holder)
}

fn limit(holder: ObjId, why: &str) -> Error {
    Error::new("pdf.limit", format!("shading {}: {why}", holder.num)).at(holder)
}

/// Нормированный 16-битный отсчёт компоненты.
fn quantize(value: f32, (lo, hi): (f32, f32)) -> u16 {
    let v = if value.is_finite() {
        value.clamp(lo, hi)
    } else {
        lo
    };
    let unit = if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
    (unit.clamp(0.0, 1.0) * 65535.0).round() as u16
}

impl Converter<'_> {
    /// Вид функции по записи файла (memo по объекту; узлов — до 2^20, вложенность — по
    /// `function_depth`).
    fn shape(&mut self, object: &Object, depth: usize) -> Result<Rc<Shape>, Error> {
        self.shape_of(object, None, depth)
    }

    /// [`Self::shape`] of a tint function; `g`: the caller's composed function its
    /// definition is mapped to (decision 5).
    fn shape_of(
        &mut self,
        object: &Object,
        g: Option<ObjId>,
        depth: usize,
    ) -> Result<Rc<Shape>, Error> {
        if depth > self.limits.function_depth {
            return Err(Error::new("pdf.limit", "nesting of shading functions"));
        }
        self.shape_nodes += 1;
        if self.shape_nodes > 1 << 20 {
            return Err(Error::new("pdf.limit", "more than 2^20 shading functions"));
        }
        let id = match object {
            Object::Ref(id) => Some(*id),
            _ => None,
        };
        if let Some(id) = id
            && g.is_none()
            && let Some(found) = self.shapes.get(&id)
        {
            return Ok(Rc::clone(found));
        }
        let malformed = |why: &str| Error::new("inks.malformed", format!("function: {why}"));
        let mut program = None;
        // A mapped tint function is g from the caller's document (decision 5).
        let mapped = g.and_then(|g| Some((self.compose.alternates?, (), g)));
        let (doc, id) = match &mapped {
            Some((alternates, _, g)) => (&alternates.functions, Some(*g)),
            None => (self.doc, id),
        };
        let dict = match id {
            Some(id) => match doc.get(id)? {
                Some(parsed) => match &parsed.body {
                    Body::Object(Object::Dict(dict)) => dict.clone(),
                    Body::Stream(stream) => {
                        if matches!(stream.dict.get(b"FunctionType"), Some(Object::Int(4))) {
                            let mut data = Vec::new();
                            doc.decode(
                                stream,
                                self.limits.function_bytes,
                                &mut self.work,
                                |block| data.extend_from_slice(block),
                            )
                            .map_err(super::malformed)?;
                            program = Some(data);
                        }
                        stream.dict.clone()
                    }
                    _ => return Err(malformed("not a dictionary")),
                },
                None => return Err(malformed("no object")),
            },
            None => match object {
                Object::Dict(dict) => dict.clone(),
                _ => return Err(malformed("not a dictionary")),
            },
        };
        let nums = |key: &[u8]| -> Result<Option<Vec<f32>>, Error> {
            Ok(match dict.get(key).map(|o| self.deref(o)).transpose()? {
                Some(Object::Array(list)) => Some(list.iter().map(super::number).collect()),
                _ => None,
            })
        };
        let domain = nums(b"Domain")?.unwrap_or_else(|| vec![0.0, 1.0]);
        let range = nums(b"Range")?;
        let pair = [
            domain.first().copied().unwrap_or(0.0),
            domain.get(1).copied().unwrap_or(1.0),
        ];
        // `/Range` — 2 × выходов (табл. 38), выходов не больше `OUTPUTS`: длина пути
        // развёртки ограничена числом выходов (ревью безопасности шага 2.5, п. 1).
        let check_range = |range: Option<&Vec<f32>>, outputs: Option<usize>| match range {
            Some(range) if range.is_empty() || range.len() % 2 != 0 => {
                Err(malformed("invalid /Range"))
            }
            Some(range) if range.len() / 2 > function::OUTPUTS => Err(Error::new(
                "pdf.limit",
                "shading function: more than 64 outputs",
            )),
            Some(range) if outputs.is_some_and(|n| range.len() != 2 * n) => Err(malformed(
                "length of /Range does not match the number of outputs",
            )),
            _ => Ok(()),
        };
        let shape = match dict.get(b"FunctionType") {
            Some(Object::Int(0)) => Shape::Sampled { domain: pair },
            Some(Object::Int(2)) => {
                let c0 = nums(b"C0")?.unwrap_or_else(|| vec![0.0]);
                if c0.len() > function::OUTPUTS {
                    return Err(Error::new(
                        "pdf.limit",
                        "shading function: more than 64 outputs",
                    ));
                }
                check_range(range.as_ref(), Some(c0.len()))?;
                Shape::Exp {
                    domain: pair,
                    range,
                    c0,
                    c1: nums(b"C1")?.unwrap_or_else(|| vec![1.0]),
                    n: dict.get(b"N").map_or(1.0, super::number),
                }
            }
            Some(Object::Int(3)) => {
                let bounds = nums(b"Bounds")?.unwrap_or_default();
                let encode = nums(b"Encode")?.unwrap_or_default();
                let list = match dict.get(b"Functions").map(|o| self.deref(o)).transpose()? {
                    Some(Object::Array(list)) => list,
                    _ => return Err(malformed("type 3 without /Functions")),
                };
                if list.is_empty() {
                    return Err(malformed("type 3 with an empty /Functions"));
                }
                let mut parts = Vec::with_capacity(list.len());
                for item in &list {
                    parts.push(self.shape(item, depth + 1)?);
                }
                check_range(range.as_ref(), parts.first().and_then(|p| p.outputs()))?;
                Shape::stitch(pair, range, parts, bounds, encode)
            }
            Some(Object::Int(4)) => {
                let tokens = function::tokens(&program.unwrap_or_default());
                let body = match tokens.as_slice() {
                    [first, body @ .., last] if first == b"{" && last == b"}" => body.to_vec(),
                    _ => return Err(malformed("type 4 program without braces")),
                };
                check_range(range.as_ref(), None)?;
                Shape::Calc {
                    domain,
                    range: range.unwrap_or_default(),
                    body,
                }
            }
            _ => return Err(malformed("function type")),
        };
        let shape = Rc::new(shape);
        // Cached by the file's number; g's number is in the caller's document.
        if let (Some(id), None) = (id, &mapped) {
            self.shapes.insert(id, Rc::clone(&shape));
        }
        Ok(shape)
    }

    pub(super) fn g_spec(&mut self, conv: &Conv) -> Result<GSpec, Error> {
        match conv {
            Conv::Tint { tint, g, .. } => Ok(GSpec::Tint(self.shape_of(tint, *g, 0)?)),
            Conv::Mix { parts, .. } => {
                let mut out = Vec::with_capacity(parts.len());
                for part in parts {
                    out.push(match part {
                        Part::Process(k) => MixPart::Process(*k),
                        Part::Spot(_, tint) => {
                            let g = self.mapped_colorant(tint)?;
                            MixPart::Spot(self.shape_of(tint, g, 0)?)
                        }
                        Part::Skip => MixPart::Skip,
                    });
                }
                Ok(GSpec::Mix(out))
            }
            _ => Ok(GSpec::Mix(Vec::new())),
        }
    }

    /// Шейдинг по месту `(holder, path)` со словарём `dict`; `None` — не переводится.
    pub(crate) fn shading(
        &mut self,
        holder: ObjId,
        path: Vec<Step>,
        key: ShadingKey,
        dict: &Dict,
    ) -> Result<Option<ShadingTr>, Error> {
        let Some(cs) = dict.get(b"ColorSpace") else {
            return Ok(None);
        };
        self.holder = Some(holder);
        let found = self.space(cs, 0);
        self.holder = None;
        let Some((conv, object)) = found? else {
            return Ok(None);
        };
        let kind = match dict
            .get(b"ShadingType")
            .map(|o| self.deref(o))
            .transpose()?
        {
            Some(Object::Int(kind)) if (1..=7).contains(&kind) => kind,
            _ => return Err(unsupported(holder, "shading type")),
        };
        if kind == 1 {
            return Err(unsupported(holder, "type 1 (a function of two inputs)"));
        }
        let function = dict.get(b"Function").cloned();
        let mut tr = ShadingTr {
            key,
            holder,
            path,
            cmyk: false,
            indexed: false,
            space: object.clone(),
            ranges: Vec::new(),
            domain: [0.0, 1.0],
            conv: Rc::clone(&conv),
            f_key: Vec::new(),
            f: FSpec::Identity,
            fns: Vec::new(),
            g: None,
            mesh_g: None,
            background: None,
            wrap: None,
        };
        match &*conv {
            Conv::Pattern(_) => return Err(unsupported(holder, "Pattern space")),
            Conv::Indexed(wrap) => {
                if function.is_some() || kind < 4 {
                    return Err(unsupported(holder, "Indexed with /Function"));
                }
                tr.indexed = true;
                tr.wrap = *wrap;
                tr.cmyk = matches!(
                    &object,
                    Object::Array(items) if matches!(items.get(1), Some(Object::Name(n)) if n.as_bytes() == b"DeviceCMYK")
                );
                return Ok(Some(tr));
            }
            _ => {}
        }
        let out = self.out_of(&conv);
        let base = self.base(&out)?;
        tr.ranges = base.clip_ranges().to_vec();
        tr.cmyk = base.cmyk;
        tr.space = out.space.clone();
        tr.g = Some(self.g_spec(&conv)?);
        match function {
            Some(object) => {
                ifpdf_cos::write::object(&mut tr.f_key, &object)
                    .map_err(|e| Error::new("inks.malformed", e.message))?;
                let resolved = self.deref(&object)?;
                let list = match &resolved {
                    Object::Array(list) => list.clone(),
                    _ => vec![object.clone()],
                };
                let mut shapes = Vec::with_capacity(list.len());
                for item in &list {
                    tr.fns.push(self.shared_function(item)?);
                    shapes.push(self.shape(item, 0)?);
                }
                // Домен новой функции — t шейдинга (ревью диффа посадки 2, Б-С3, Б-М3):
                // `/Domain` у типов 2–3, диапазон t из `/Decode` у сеток; каждая f
                // обрезает t по своему домену сама (лист программы, выборка).
                let pair = |list: &[f32]| match list {
                    [a, b, ..] if a.is_finite() && b.is_finite() => Some([*a, *b]),
                    _ => None,
                };
                let own = match kind {
                    2 | 3 => match dict.get(b"Domain").map(|o| self.deref(o)).transpose()? {
                        Some(Object::Array(list)) => {
                            pair(&list.iter().map(super::number).collect::<Vec<f32>>())
                                .or(Some([0.0, 1.0]))
                        }
                        _ => Some([0.0, 1.0]),
                    },
                    _ => match dict.get(b"Decode").map(|o| self.deref(o)).transpose()? {
                        Some(Object::Array(list)) => {
                            pair(&list.iter().skip(4).map(super::number).collect::<Vec<f32>>())
                        }
                        _ => None,
                    },
                };
                // Область каждой f накрывает `/Domain` шейдинга (ISO 32000-1 §8.7.4.5.3,
                // табл. 80–81: «Each function's domain shall be a superset of that of the
                // shading dictionary»); иначе вход битый — его не рисуют ни наш рендер, ни
                // gs, и перевод его не «чинит» (решения координатора, ревью диффа посадки 2,
                // часть 3, п. 1). Сравнение — как у рендера (`Function::covers`).
                if let (2 | 3, Some([t0, t1])) = (kind, own)
                    && shapes.iter().any(|s| {
                        let [d0, d1] = s.domain();
                        !(d0 <= t0 && d1 >= t1)
                    })
                {
                    return Err(Error::new(
                        "inks.malformed",
                        "the domain of the shading function does not cover its /Domain (ISO 32000-1 §8.7.4.5.3)",
                    )
                    .at(holder));
                }
                // Сетки: рендер зажимает t вершины в область первой f (ISO 32000-1 табл.
                // 84 требует, чтобы она накрывала интервал t `/Decode`); где не накрывает
                // (вход битый, строка очереди), новая функция берёт интервал, зажатый в ту
                // же область, — перевод рисуется как рендер (ревью диффа посадки 2, ч. 4,
                // решение 3). У годного входа — сам интервал.
                let own = match (kind, own, shapes.first().map(|s| s.domain())) {
                    (4.., Some([t0, t1]), Some([d0, d1]))
                        if !(d0 <= t0.min(t1) && d1 >= t0.max(t1)) =>
                    {
                        let clip = |t: f32| t.max(d0).min(d1);
                        Some([clip(t0.min(t1)), clip(t0.max(t1))])
                    }
                    _ => own,
                };
                tr.domain = own
                    .or_else(|| shapes.first().map(|s| s.domain()))
                    .unwrap_or([0.0, 1.0]);
                tr.f = match (&resolved, shapes.len()) {
                    (Object::Array(_), _) => FSpec::Array(shapes),
                    (_, 1) => FSpec::Single(shapes.remove(0)),
                    _ => return Err(unsupported(holder, "/Function")),
                };
            }
            None if kind >= 4 && conv.inputs() == 1 => {
                let Conv::Tint { tint, .. } = &*conv else {
                    return Err(unsupported(holder, "NChannel mesh without /Function"));
                };
                tr.mesh_g = Some(tint.clone());
                tr.domain = match &tr.g {
                    Some(GSpec::Tint(g)) => g.domain(),
                    _ => [0.0, 1.0],
                };
            }
            None if kind >= 4 => {
                return Err(unsupported(holder, "DeviceN without /Function"));
            }
            None => {
                return Err(Error::new("inks.malformed", "shading without /Function").at(holder));
            }
        }
        if let Some(Object::Array(list)) =
            dict.get(b"Background").map(|o| self.deref(o)).transpose()?
        {
            let inputs: Vec<f32> = list.iter().map(super::number).collect();
            tr.background = Some(self.values.get(&conv, &inputs)?);
        }
        Ok(Some(tr))
    }

    /// f(t) и g(f(t)) — из бюджета и кеша правки.
    fn gf(&mut self, tr: &ShadingTr, t: f32) -> Result<Vec<f32>, Error> {
        let inputs = match &tr.f {
            FSpec::Identity => vec![t],
            _ => {
                let mut out = Vec::new();
                for function in &tr.fns {
                    out.extend(self.values.eval(function, &[t])?);
                }
                out
            }
        };
        self.values.get(&tr.conv, &inputs)
    }

    /// Выборка по кускам стыковки f (Р14): 1 024 отсчёта 16 бит на кусок.
    fn sample(&mut self, tr: &ShadingTr) -> Result<(Vec<f32>, Vec<Piece>), Error> {
        let [d0, d1] = tr.domain;
        let bounds: Vec<f32> = match &tr.f {
            FSpec::Single(shape) => match &**shape {
                Shape::Stitch { bounds, parts, .. } => bounds
                    .iter()
                    .copied()
                    .take(parts.len().saturating_sub(1))
                    .collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        // Границы f — в домене шейдинга, по возрастанию (домен t может быть уже или шире
        // домена f, Б-С3).
        let (low, high) = (d0.min(d1), d0.max(d1));
        let mut floor = low;
        let bounds: Vec<f32> = bounds
            .into_iter()
            .map(|b| {
                floor = b.clamp(low, high).max(floor);
                floor
            })
            .collect();
        let m = tr.ranges.len();
        let count = bounds.len() + 1;
        let need = (count as u64)
            .saturating_mul(SAMPLES as u64)
            .saturating_mul(m as u64)
            .saturating_mul(2);
        self.new_bytes = self.new_bytes.saturating_add(need);
        if self.new_bytes > self.file_bytes {
            return Err(limit(
                tr.holder,
                "new sampling data exceeds the file_bytes of the document",
            ));
        }
        let mut pieces = Vec::with_capacity(count);
        for i in 0..count {
            let lo = if i == 0 {
                d0
            } else {
                bounds.get(i - 1).copied().unwrap_or(d0)
            };
            let hi = if i + 1 == count {
                d1
            } else {
                bounds.get(i).copied().unwrap_or(d1)
            };
            let mut values = Vec::new();
            if lo == hi {
                let v = self.gf(tr, lo)?;
                values.extend(
                    tr.ranges
                        .iter()
                        .enumerate()
                        .map(|(k, r)| quantize(v.get(k).copied().unwrap_or(0.0), *r)),
                );
                pieces.push(Piece {
                    lo,
                    hi,
                    values,
                    constant: true,
                });
                continue;
            }
            values.reserve(SAMPLES * m);
            for s in 0..SAMPLES {
                let t = if s + 1 == SAMPLES {
                    // Правый край не последнего куска — ещё этот кусок (вход на границе —
                    // правый кусок, §7.10.4).
                    if i + 1 == count {
                        hi
                    } else {
                        hi.next_down().max(lo)
                    }
                } else {
                    lo + (hi - lo) * s as f32 / (SAMPLES - 1) as f32
                };
                let v = self.gf(tr, t)?;
                values.extend(
                    tr.ranges
                        .iter()
                        .enumerate()
                        .map(|(k, r)| quantize(v.get(k).copied().unwrap_or(0.0), *r)),
                );
            }
            pieces.push(Piece {
                lo,
                hi,
                values,
                constant: false,
            });
        }
        Ok((bounds, pieces))
    }

    /// Правка шейдинга после решения о наложении; `None` — под наложением не красит
    /// ничего (место `sh` убрать).
    pub(crate) fn finish_shading(
        &mut self,
        tr: &ShadingTr,
        under_op: usize,
    ) -> Result<Option<ShadingEdit>, Error> {
        let want = under_op > 0 && tr.cmyk;
        let edit =
            |space: ImageSpace, function: NewFunction, background: Option<Object>| ShadingEdit {
                holder: tr.holder,
                path: tr.path.clone(),
                space,
                function,
                background,
            };
        if tr.indexed {
            // Indexed над DeviceN следа красит весь след и под наложением (ч. 7, решение 3);
            // над DeviceCMYK под наложением — отказ, как прежде.
            if want && tr.wrap.is_none() {
                return Err(unsupported(tr.holder, "Indexed under overprint"));
            }
            let space = match tr.wrap {
                Some(mask) => ImageSpace::Wrapped(mask, tr.space.clone()),
                None => ImageSpace::Object(tr.space.clone()),
            };
            return Ok(Some(edit(space, NewFunction::Keep, None)));
        }
        let background = |mask: Option<u8>| {
            tr.background.as_ref().map(|values| {
                reals(
                    values
                        .iter()
                        .enumerate()
                        .filter(|(k, _)| mask.is_none_or(|m| m & (1 << k) != 0))
                        .map(|(_, v)| *v),
                )
            })
        };
        if let (Some(g), false) = (&tr.mesh_g, want) {
            return Ok(Some(edit(
                ImageSpace::Object(tr.space.clone()),
                NewFunction::Object(g.clone()),
                background(None),
            )));
        }
        let Some(g) = &tr.g else {
            return Ok(None);
        };
        // Композиция — одна на (f, g, домен): общие функции разбираются, сводятся и
        // выбираются один раз (ревью диффа посадки 2, Б-С1, Б-С2).
        let key: ComposeKey = (
            tr.f_key.clone(),
            tr.conv.key(),
            [tr.domain[0].to_bits(), tr.domain[1].to_bits()],
        );
        let composed = match self.composed.get(&key) {
            Some(found) => Rc::clone(found),
            None => {
                let result = match function::compose(&tr.f, g, tr.domain) {
                    Ok(body) => Ok(body),
                    Err(Fail::Sample) => Err(self.sample(tr)?),
                    Err(Fail::Limit(why)) => return Err(limit(tr.holder, why)),
                };
                let made = Rc::new(Composed { result });
                self.composed.insert(key.clone(), Rc::clone(&made));
                made
            }
        };
        let mut mask = 0xFu8;
        if want {
            // След есть у каждого перевода с запасным DeviceCMYK, когда в документе есть
            // наложение (`decide`; повторное ревью диффа посадки 2, Ж2): прежний запасной путь
            // «по разбору f и g» недостижим и удалён. Нет следа — отказ, не догадка.
            let Some(trace) = self.traces.get(&tr.conv.key()).map(|t| t.1) else {
                return Err(unsupported(
                    tr.holder,
                    "shading under overprint without a conversion trace",
                ));
            };
            // Под наложением при `erase` — весь след перевода, нулём тоже (ревью диффа посадки
            // 2, ч. 7, решение 2; ч. 8, решение 2), при `keep` и `erase_vector` — каналы, не
            // нулевые хоть в одной точке сетки области, куске или фоне (разбор вида типа 4 не
            // докажет нуль пустой краски). Вычисленное значение вне следа — отказ при любом
            // значении (ч. 7, решение 4).
            {
                let mut seen = 0u8;
                if let Some(values) = &tr.background {
                    seen |= nonzero(values.iter().copied());
                }
                match &composed.result {
                    Err((_, pieces)) => {
                        for piece in pieces {
                            for chunk in piece.values.chunks(4) {
                                seen |= nonzero(chunk.iter().map(|v| f32::from(*v)));
                            }
                        }
                    }
                    Ok(_) => {
                        let [lo, hi] = tr.domain;
                        for probe in super::probe_grid(1) {
                            let t = probe.first().map_or(lo, |u| lo + (hi - lo) * u);
                            seen |= nonzero(self.gf(tr, t)?.into_iter());
                            if seen & !trace != 0 {
                                break;
                            }
                        }
                    }
                }
                if seen & !trace != 0 {
                    return Err(unsupported(
                        tr.holder,
                        "the spot ink conversion gives an ink outside the trace found by probing the tint function",
                    ));
                }
                if trace & !seen != 0 {
                    self.zero_paints(super::SHADING, under_op, tr.holder);
                }
                mask = match self.mode {
                    OverprintZero::Erase => trace,
                    OverprintZero::Keep | OverprintZero::EraseVector => seen,
                };
            }
            if mask == 0 {
                return Ok(None);
            }
        }
        let process = want && mask != 0xF;
        let ranges: Vec<(f32, f32)> = if process {
            vec![(0.0, 1.0); mask.count_ones() as usize]
        } else {
            tr.ranges.clone()
        };
        let made_key = (key, process.then_some(mask));
        let function = match self.made.get(&made_key) {
            Some(found) => found.clone(),
            None => {
                let slot = self.made.len();
                let function = match &composed.result {
                    Ok(body) => {
                        let program =
                            function::finish(body, process.then_some(mask)).map_err(|fail| {
                                let why = match fail {
                                    Fail::Limit(why) => why,
                                    Fail::Sample => "the type 4 composition program is not written",
                                };
                                limit(tr.holder, why)
                            })?;
                        // Новые потоки всего — не больше `file_bytes` (Р15), программы
                        // тоже (Б-С1): проверка на плане.
                        self.new_bytes = self.new_bytes.saturating_add(program.len() as u64);
                        if self.new_bytes > self.file_bytes {
                            return Err(limit(
                                tr.holder,
                                "new composition programs exceed the file_bytes of the document",
                            ));
                        }
                        NewFunction::Calc {
                            slot,
                            domain: tr.domain,
                            range: ranges,
                            program: Rc::new(program),
                        }
                    }
                    Err((bounds, pieces)) => {
                        // Отсчёты записанного объекта (после маски, 2 байта на значение) —
                        // в новых потоках до копии, как программа выше (Р15; ревью
                        // безопасности Б-С1). Отсчёты выборки в кеше композиции — в счёте
                        // `sample`.
                        let kept = if process { mask.count_ones() as u64 } else { 4 };
                        let need: u64 = pieces
                            .iter()
                            .map(|piece| match process {
                                true => {
                                    (piece.values.len() as u64).div_ceil(4).saturating_mul(kept)
                                }
                                false => piece.values.len() as u64,
                            })
                            .fold(0u64, u64::saturating_add)
                            .saturating_mul(2);
                        self.new_bytes = self.new_bytes.saturating_add(need);
                        if self.new_bytes > self.file_bytes {
                            return Err(limit(
                                tr.holder,
                                "new samples of the sampling exceed the file_bytes of the document",
                            ));
                        }
                        let mut pieces = pieces.clone();
                        if process {
                            for piece in &mut pieces {
                                piece.values = piece
                                    .values
                                    .chunks(4)
                                    .flat_map(|chunk| {
                                        chunk
                                            .iter()
                                            .enumerate()
                                            .filter(|(k, _)| mask & (1 << k) != 0)
                                            .map(|(_, v)| *v)
                                    })
                                    .collect();
                            }
                        }
                        NewFunction::Sampled {
                            slot,
                            domain: tr.domain,
                            range: ranges,
                            bounds: bounds.clone(),
                            pieces: Rc::new(pieces),
                        }
                    }
                };
                self.made.insert(made_key, function.clone());
                function
            }
        };
        if let NewFunction::Sampled { .. } = function {
            self.sampled += 1;
        }
        let space = if process {
            ImageSpace::Process(mask)
        } else {
            ImageSpace::Object(tr.space.clone())
        };
        Ok(Some(edit(
            space,
            function,
            background(process.then_some(mask)),
        )))
    }
}

/// Ненулевые компоненты (биты C, M, Y, K) значения.
fn nonzero(values: impl Iterator<Item = f32>) -> u8 {
    values
        .take(4)
        .enumerate()
        .filter(|(_, v)| *v != 0.0)
        .fold(0, |m, (k, _)| m | (1 << k))
}
