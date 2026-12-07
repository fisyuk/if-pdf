//! Изображения и Indexed (бриф S1-43, Р13; ответ Ильи (Б), решения координатора
//! 2026-12-02): Separation X → Indexed над запасным (`/Decode` свёрнут, данные байт в
//! байт); Indexed над X — таблица переведена; DeviceN/NChannel — отсчёты переведены и
//! записаны заново (8 бит, без фильтра). Под наложением — база DeviceN из процессных, не
//! равных нулю тождественно (по переведённой таблице или отсчётам). Каждое вычисление
//! функции — `Values::get` (бюджет `function_ops` и кеш правки); распаковка и новые
//! данные — в пределах, проверенных до выделения. DeviceN с DCT (решение координатора по
//! шагу 2.4, п. 2) распаковывает `ifpdf-image` по событию рисования интерпретатора: выход
//! фильтра DCTDecode (с `/ColorTransform`, табл. 13), без перевода цвета.
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use ifpdf_model::{Body, Name, ObjId, Object};

use super::{Conv, Converter, Error, Out};

/// Пространство выхода для таблицы или отсчётов: значение и диапазоны компонент (§8.6.6.3).
#[derive(Clone, Debug)]
pub(crate) struct Base {
    pub(crate) space: Object,
    ranges: Vec<(f32, f32)>,
    /// Обрезка значений до нормирования (Lab — по `/Range` исходного, ревьюер Ж7).
    clip: Vec<(f32, f32)>,
    pub(crate) cmyk: bool,
}

impl Base {
    pub(crate) fn cmyk() -> Base {
        Base {
            space: Object::Name(Name::new("DeviceCMYK")),
            ranges: vec![(0.0, 1.0); 4],
            clip: vec![(0.0, 1.0); 4],
            cmyk: true,
        }
    }

    pub(crate) fn n(&self) -> usize {
        self.ranges.len()
    }

    /// Диапазоны компонент выхода (у Lab — `/Range` исходного).
    pub(crate) fn clip_ranges(&self) -> &[(f32, f32)] {
        &self.clip
    }

    /// Байты компонент: обрезка, нормирование на диапазон, round(255 · …).
    pub(crate) fn quantize(&self, values: &[f32], out: &mut Vec<u8>) {
        for (k, (lo, hi)) in self.ranges.iter().enumerate() {
            let (clo, chi) = self.clip.get(k).copied().unwrap_or((*lo, *hi));
            let v = values.get(k).copied().unwrap_or(0.0);
            let v = if v.is_finite() {
                v.clamp(clo, chi)
            } else {
                clo
            };
            let unit = if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
            out.push((unit.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
}

/// Перевод изображения до решения о наложении.
pub(crate) struct Translated {
    pub(crate) base: Base,
    /// Indexed: `hival`; `None` — `values` — новые отсчёты потока.
    pub(crate) hival: Option<i64>,
    /// Таблица или отсчёты: `base.n()` байт на элемент.
    pub(crate) values: Vec<u8>,
    /// Прочие ключи словаря: значение или удалить.
    pub(crate) keys: Vec<(Name, Option<Object>)>,
    /// DeviceN с DCT: отсчёты — после прогона интерпретатора (`Converter::dct`).
    pub(crate) dct: Option<Dct>,
    /// След перевода пространства (у Indexed — базы) по вычислению, если в документе есть
    /// наложение: под наложением изображение красит весь след, нулём тоже (ревью диффа
    /// посадки 2, ч. 7, решение 2).
    pub(crate) trace: Option<u8>,
    /// Indexed над DeviceN следа (ч. 7, решение 3): таблица уже в каналах маски.
    pub(crate) process: Option<u8>,
}

/// DeviceN-изображение с DCT, ждущее распаковки: пределы уже проверены.
pub(crate) struct Dct {
    conv: Rc<Conv>,
    decode: Vec<f32>,
    width: u64,
    height: u64,
}

impl Translated {
    /// Процессные каналы, не равные нулю тождественно (маска C, M, Y, K — биты 0..3).
    pub(crate) fn nonzero(&self) -> u8 {
        let mut mask = 0u8;
        for chunk in self.values.chunks(4) {
            for (k, v) in chunk.iter().enumerate() {
                if *v != 0 {
                    mask |= 1 << k;
                }
            }
            if mask == 0xF {
                break;
            }
        }
        mask
    }

    /// Маска под наложением: след (значение вне следа — отказ с объектом `at`; ч. 7,
    /// решение 4) или, без следа, ненулевые каналы.
    pub(crate) fn overprint_mask(&self, at: ObjId) -> Result<u8, Error> {
        let Some(trace) = self.trace else {
            return Ok(self.nonzero());
        };
        if self.nonzero() & !trace != 0 {
            return Err(Error::new(
                "inks.convert_unsupported",
                format!(
                    "image {}: the spot ink conversion gives an ink outside the trace found by probing the tint function",
                    at.num
                ),
            )
            .at(at));
        }
        Ok(trace)
    }

    /// Есть запись (отсчёт или запись таблицы), где канал маски `mask` нулевой: под
    /// наложением такой отсчёт стирает канал (повторное ревью диффа посадки 2, М1; по всей
    /// таблице, не по отсчётам — строка очереди).
    pub(crate) fn zero_in(&self, mask: u8) -> bool {
        self.values.chunks(4).any(|chunk| {
            chunk
                .iter()
                .enumerate()
                .any(|(k, v)| mask & (1 << k) != 0 && *v == 0)
        })
    }

    /// Только каналы маски (DeviceN из ненулевых процессных).
    pub(crate) fn keep(&mut self, mask: u8) {
        let mut out = Vec::with_capacity(self.values.len());
        for chunk in self.values.chunks(4) {
            for (k, v) in chunk.iter().enumerate() {
                if mask & (1 << k) != 0 {
                    out.push(*v);
                }
            }
        }
        self.values = out;
    }
}

/// Программа типа 4: компоненты маски → C, M, Y, K (нули на месте прочих).
pub(crate) fn process_program(mask: u8) -> Vec<u8> {
    let channels: Vec<usize> = (0..4).filter(|k| mask & (1 << k) != 0).collect();
    let n = channels.len();
    let mut program = String::from("{");
    for k in 0..4 {
        match channels.iter().position(|c| *c == k) {
            Some(j) => program.push_str(&format!(" {} index", n - 1 - j + k)),
            None => program.push_str(" 0"),
        }
    }
    program.push_str(&format!(" {} 4 roll", n + 4));
    for _ in 0..n {
        program.push_str(" pop");
    }
    program.push_str(" }");
    program.into_bytes()
}

/// Имена процессных красок маски.
pub(crate) fn process_names(mask: u8) -> Vec<Object> {
    (0..4)
        .filter(|k| mask & (1 << k) != 0)
        .filter_map(|k| super::PROCESS.get(k))
        .map(|name| Object::Name(Name::new(*name)))
        .collect()
}

const STREAM_FILTERS: [&[u8]; 5] = [
    b"FlateDecode",
    b"LZWDecode",
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"RunLengthDecode",
];

impl Converter<'_> {
    /// База таблицы или отсчётов по запасному (Р13): Device* и ICCBased — само запасное,
    /// Lab — новый массив Lab с `/Range [-128 127 -128 127]`.
    pub(super) fn base(&mut self, out: &Out) -> Result<Base, Error> {
        let unit = |n: usize, space: Object| Base {
            space,
            ranges: vec![(0.0, 1.0); n],
            clip: vec![(0.0, 1.0); n],
            cmyk: false,
        };
        let resolved = self.deref(&out.space)?;
        match &resolved {
            Object::Name(name) => match name.as_bytes() {
                b"DeviceCMYK" => Ok(Base::cmyk()),
                b"DeviceRGB" => Ok(unit(3, out.space.clone())),
                b"DeviceGray" => Ok(unit(1, out.space.clone())),
                _ => Err(unsupported("alternate colour space")),
            },
            Object::Array(items) => {
                let family = items.first().and_then(Object::as_name).unwrap_or_default();
                match family {
                    b"Lab" => {
                        let dict = match items.get(1) {
                            Some(o) => self.deref(o)?.as_dict().cloned().unwrap_or_default(),
                            None => Default::default(),
                        };
                        let range = match dict.get(b"Range").map(|o| self.deref(o)).transpose()? {
                            Some(Object::Array(r)) => match r.as_slice() {
                                [a0, a1, b0, b1] => [a0, a1, b0, b1].map(super::number),
                                _ => [-100.0, 100.0, -100.0, 100.0],
                            },
                            _ => [-100.0, 100.0, -100.0, 100.0],
                        };
                        let [a0, a1, b0, b1] = range;
                        let mut new = dict.clone();
                        new.insert(
                            Name::new("Range"),
                            Object::Array(
                                [-128, 127, -128, 127]
                                    .into_iter()
                                    .map(Object::Int)
                                    .collect(),
                            ),
                        );
                        Ok(Base {
                            space: Object::Array(vec![
                                Object::Name(Name::new("Lab")),
                                Object::Dict(new),
                            ]),
                            ranges: vec![(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)],
                            clip: vec![(0.0, 100.0), (a0, a1), (b0, b1)],
                            cmyk: false,
                        })
                    }
                    b"CalRGB" => Ok(unit(3, out.space.clone())),
                    b"CalGray" => Ok(unit(1, out.space.clone())),
                    b"ICCBased" => {
                        let dict = match items.get(1) {
                            Some(Object::Ref(id)) => {
                                self.doc.value(*id)?.and_then(|v| v.dict().cloned())
                            }
                            _ => None,
                        }
                        .unwrap_or_default();
                        let n = match dict.get(b"N") {
                            Some(Object::Int(n)) if (1..=4).contains(n) => *n as usize,
                            _ => return Err(unsupported("ICCBased without /N")),
                        };
                        let mut ranges = vec![(0.0, 1.0); n];
                        if let Some(Object::Array(r)) = dict.get(b"Range")
                            && r.len() == 2 * n
                        {
                            for (slot, pair) in ranges.iter_mut().zip(r.chunks(2)) {
                                if let [lo, hi] = pair {
                                    *slot = (super::number(lo), super::number(hi));
                                }
                            }
                        }
                        Ok(Base {
                            space: out.space.clone(),
                            clip: ranges.clone(),
                            ranges,
                            cmyk: false,
                        })
                    }
                    _ => Err(unsupported("alternate colour space")),
                }
            }
            _ => Err(unsupported("alternate colour space")),
        }
    }

    /// Изображение-XObject с переводимым пространством; `None` — не переводится.
    pub(crate) fn image(&mut self, id: ObjId) -> Result<Option<Translated>, Error> {
        let Some(parsed) = self.doc.get(id)? else {
            return Ok(None);
        };
        let Body::Stream(stream) = &parsed.body else {
            return Ok(None);
        };
        let dict = &stream.dict;
        let Some(cs) = dict.get(b"ColorSpace") else {
            return Ok(None);
        };
        self.holder = Some(id);
        let found = self.space(cs, 0);
        self.holder = None;
        let Some((conv, object)) = found? else {
            return Ok(None);
        };
        // След — у Indexed по базе (ревью диффа посадки 2, ч. 7, решение 2).
        let trace = match &*conv {
            Conv::Indexed(_) => match self.deref(cs)? {
                Object::Array(items) => match items.get(1) {
                    Some(base) => self
                        .space(base, 1)?
                        .and_then(|(base, _)| self.traces.get(&base.key()).map(|t| t.1)),
                    None => None,
                },
                _ => None,
            },
            _ => self.traces.get(&conv.key()).map(|t| t.1),
        };
        let refuse = |why: &str| unsupported(&format!("image {}: {why}", id.num)).at(id);
        let int = |key: &[u8]| -> Result<Option<i64>, Error> {
            Ok(match dict.get(key).map(|o| self.deref(o)).transpose()? {
                Some(Object::Int(v)) => Some(v),
                _ => None,
            })
        };
        let bpc = int(b"BitsPerComponent")?.unwrap_or(8);
        let width = int(b"Width")?.unwrap_or(0);
        let height = int(b"Height")?.unwrap_or(0);
        let filters: Vec<Vec<u8>> = match dict.get(b"Filter").map(|o| self.deref(o)).transpose()? {
            Some(Object::Name(n)) => vec![n.as_bytes().to_vec()],
            Some(Object::Array(list)) => list
                .iter()
                .filter_map(|o| o.as_name().map(<[u8]>::to_vec))
                .collect(),
            _ => Vec::new(),
        };
        if filters.iter().any(|f| f == b"JPXDecode") {
            return Err(refuse("JPX"));
        }
        if !matches!(bpc, 1 | 2 | 4 | 8) {
            return Err(refuse("depth is not 1, 2, 4, 8"));
        }
        // Цветовой ключ `/Mask` сравнивается с отсчётами до `/Decode` (ISO 32000-1 §8.9.6.4):
        // у Separation → Indexed и Indexed над X данные прежние — ключ верен; у DeviceN
        // отсчёты переписываются — отказ (ревью диффа посадки 2, Б-М1).
        let color_key = matches!(
            dict.get(b"Mask").map(|o| self.deref(o)).transpose()?,
            Some(Object::Array(_))
        );
        let decode: Vec<f32> = match dict.get(b"Decode").map(|o| self.deref(o)).transpose()? {
            Some(Object::Array(list)) => list.iter().map(super::number).collect(),
            _ => Vec::new(),
        };
        let matte = match dict.get(b"SMask") {
            Some(Object::Ref(mask)) => match self.doc.value(*mask)?.and_then(|v| v.dict().cloned())
            {
                Some(mask_dict) => mask_dict
                    .get(b"Matte")
                    .map(|o| self.deref(o))
                    .transpose()?
                    .map(|m| (*mask, m)),
                None => None,
            },
            _ => None,
        };
        match &*conv {
            Conv::Indexed(process) => {
                // Запись `[/Indexed база hival таблица]` уже переведена `indexed`.
                let Object::Array(items) = object else {
                    return Ok(None);
                };
                let base_space = items.get(1).cloned().unwrap_or(Object::Null);
                let cmyk = matches!(&base_space, Object::Name(n) if n.as_bytes() == b"DeviceCMYK");
                let hival = match items.get(2) {
                    Some(Object::Int(h)) => *h,
                    _ => return Ok(None),
                };
                let table = match items.get(3) {
                    Some(Object::Str(t)) => t.clone(),
                    _ => Vec::new(),
                };
                let mut base = Base::cmyk();
                base.space = base_space;
                // База — DeviceN следа: таблица уже в каналах маски, повторно не маскируется.
                base.cmyk = cmyk && process.is_none();
                Ok(Some(Translated {
                    base,
                    hival: Some(hival),
                    values: table,
                    keys: Vec::new(),
                    dct: None,
                    trace,
                    process: *process,
                }))
            }
            Conv::Pattern(_) => Ok(None),
            _ if conv.inputs() == 1 => {
                let out = self.out_of(&conv);
                let base = self.base(&out)?;
                let (d0, d1) = match decode.as_slice() {
                    [a, b, ..] => (*a, *b),
                    _ => (0.0, 1.0),
                };
                let hival = (1i64 << bpc) - 1;
                // Таблица — новые данные изображения (Р15): в счёте до выделения.
                let need = (hival as u64 + 1).saturating_mul(base.n() as u64);
                self.new_bytes = self.new_bytes.saturating_add(need);
                if self.new_bytes > self.file_bytes {
                    return Err(Error::new(
                        "pdf.limit",
                        format!("image {}: new data exceeds the limit", id.num),
                    )
                    .at(id));
                }
                let mut table = Vec::with_capacity(usize::try_from(need).unwrap_or(0));
                for i in 0..=hival {
                    let t = d0 + i as f32 * (d1 - d0) / hival as f32;
                    let values = self.values.get(&conv, &[t])?;
                    base.quantize(&values, &mut table);
                }
                if matte.is_some() {
                    // Решение координатора по шагу 2.4, п. 4: gs(выход) с `/Matte′` — индексом
                    // не равен gs(двойника в запасном), неверный выход недопустим.
                    return Err(refuse("/Matte of a Separation image"));
                }
                Ok(Some(Translated {
                    base,
                    hival: Some(hival),
                    values: table,
                    keys: vec![(Name::new("Decode"), None)],
                    dct: None,
                    trace,
                    process: None,
                }))
            }
            _ => {
                if color_key {
                    return Err(refuse("colour key /Mask of a DeviceN image"));
                }
                if matte.is_some() {
                    return Err(refuse("/Matte of a DeviceN image"));
                }
                // DCT — последним звеном, до него — только фильтры без кодека.
                let chain: &[Vec<u8>] = match filters.split_last() {
                    Some((last, rest)) if matches!(last.as_slice(), b"DCTDecode" | b"DCT") => rest,
                    _ => &filters,
                };
                let dct = chain.len() < filters.len();
                if let Some(other) = chain
                    .iter()
                    .find(|f| !STREAM_FILTERS.contains(&f.as_slice()))
                {
                    return Err(refuse(&format!(
                        "filter {} of a DeviceN image",
                        String::from_utf8_lossy(other)
                    )));
                }
                if dct && bpc != 8 {
                    return Err(refuse("DCT is not 8 bit"));
                }
                let out = self.out_of(&conv);
                let base = self.base(&out)?;
                let n_in = conv.inputs();
                let (w, h) = (width.max(0) as u64, height.max(0) as u64);
                // Размеры — насыщающим умножением (ревью диффа посадки 2, Б-Ж3): строка
                // шире предела распаковки — `pdf.limit` и при нулевой высоте.
                let row_in = row_bytes(w, n_in, bpc as usize);
                let need_in = row_in.saturating_mul(h);
                let need_out = w.saturating_mul(h).saturating_mul(base.n() as u64);
                self.new_bytes = self.new_bytes.saturating_add(need_out);
                let decoded = self.limits.decoded as u64;
                if row_in > decoded || need_in > decoded || self.new_bytes > self.file_bytes {
                    return Err(Error::new(
                        "pdf.limit",
                        format!(
                            "image {}: {need_in} bytes decompressed, {} bytes of new data in all, over the limit",
                            id.num, self.new_bytes
                        ),
                    )
                    .at(id));
                }
                let keys = vec![
                    (Name::new("Filter"), None),
                    (Name::new("DecodeParms"), None),
                    (Name::new("Decode"), None),
                    (Name::new("BitsPerComponent"), Some(Object::Int(8))),
                ];
                if dct {
                    return Ok(Some(Translated {
                        base,
                        hival: None,
                        values: Vec::new(),
                        keys,
                        dct: Some(Dct {
                            conv,
                            decode,
                            width: w,
                            height: h,
                        }),
                        trace,
                        process: None,
                    }));
                }
                let mut data = Vec::with_capacity(need_in as usize);
                self.doc
                    .decode(stream, self.limits.decoded, &mut self.work, |block| {
                        data.extend_from_slice(block)
                    })
                    .map_err(super::malformed)?;
                data.resize(need_in as usize, 0);
                let samples = self.samples(&conv, &base, &decode, &data, (w, h), bpc as usize)?;
                Ok(Some(Translated {
                    base,
                    hival: None,
                    values: samples,
                    keys,
                    dct: None,
                    trace,
                    process: None,
                }))
            }
        }
    }

    /// Отсчёты DeviceN (`n_in` компонент глубины `bpc`, строки по байту) → отсчёты базы,
    /// 8 бит; каждое значение — `Values::get`, повторы — из кеша изображения.
    fn samples(
        &mut self,
        conv: &Conv,
        base: &Base,
        decode: &[f32],
        data: &[u8],
        (w, h): (u64, u64),
        bpc: usize,
    ) -> Result<Vec<u8>, Error> {
        let n_in = conv.inputs();
        let row_in = row_bytes(w, n_in, bpc);
        let max = ((1u32 << bpc) - 1) as f32;
        let range = |k: usize| match (decode.get(2 * k), decode.get(2 * k + 1)) {
            (Some(a), Some(b)) => (*a, *b),
            _ => (0.0, 1.0),
        };
        // Кеш отсчёт → место первого перевода в выходе: до 8 компонент — байты отсчёта
        // ключом u64, длиннее — байтами (дерево). Хеш — `RandomState` (ключ процесса: отсчёты
        // задаёт автор файла, подбор одной корзины не выйдет); из таблицы берётся только
        // значение по ключу, порядок записи — порядок отсчётов (принцип 5). Перевод — без
        // общего кеша `Values` (свой кеш на изображение; бюджет `function_ops` тот же).
        let packable = n_in <= 8;
        // Ёмкость таблицы сразу (ревью диффа посадки 2, Б-М6): без перехеширования на
        // первых ростах; не больше `START` — у большого изображения с немногими цветами
        // таблица не занимает память под предел `PIXELS` заранее.
        let pixels = usize::try_from(w.saturating_mul(h)).unwrap_or(usize::MAX);
        let mut packed: HashMap<u64, usize> = if packable {
            HashMap::with_capacity(pixels.min(START))
        } else {
            HashMap::new()
        };
        let mut cache: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
        let need = w.saturating_mul(h).saturating_mul(base.n() as u64);
        let mut samples = Vec::with_capacity(usize::try_from(need).unwrap_or(0));
        let mut raw = vec![0u8; n_in];
        let mut inputs = vec![0f32; n_in];
        // Предыдущий пиксель: отсчёт и место его перевода — повтор подряд без таблицы (Б-М6).
        let mut last: Option<usize> = None;
        let mut last_raw = vec![0u8; n_in];
        for row in data.chunks(row_in.max(1) as usize).take(h as usize) {
            for x in 0..w as usize {
                let mut key = 0u64;
                for (k, slot) in raw.iter_mut().enumerate() {
                    *slot = sample(row, x * n_in + k, bpc);
                    key = (key << 8) | u64::from(*slot);
                }
                charge(&self.values.ops)?;
                if let Some(at) = last
                    && raw == last_raw
                {
                    samples.extend_from_within(at..at + base.n());
                    continue;
                }
                let found = if packable {
                    packed.get(&key).copied()
                } else {
                    cache.get(&raw).copied()
                };
                let at = match found {
                    Some(at) => {
                        samples.extend_from_within(at..at + base.n());
                        at
                    }
                    None => {
                        for (k, (slot, value)) in inputs.iter_mut().zip(&raw).enumerate() {
                            let (a, b) = range(k);
                            *slot = a + f32::from(*value) * (b - a) / max;
                        }
                        let values = conv.translate(&inputs, &self.values.ops)?;
                        let at = samples.len();
                        base.quantize(&values, &mut samples);
                        if packable {
                            if packed.len() < PIXELS {
                                packed.insert(key, at);
                            }
                        } else if cache.len() < super::CACHE {
                            cache.insert(raw.clone(), at);
                        }
                        at
                    }
                };
                last = Some(at);
                last_raw.copy_from_slice(&raw);
            }
        }
        Ok(samples)
    }

    /// DeviceN с DCT (решение координатора по шагу 2.4, п. 2): распаковка `ifpdf-image` по
    /// событию рисования `image` — пределы `Limits::decoded` и счётчик распаковки правки
    /// проверяются до разжатия (`ifpdf-image`: выход × сканы по заголовку), затем перевод
    /// отсчётов; `None` у `image` — изображение не рисуется ни разу: распаковать нечем,
    /// `inks.convert_unsupported`.
    pub(crate) fn dct(
        &mut self,
        id: ObjId,
        found: &mut Translated,
        image: Option<&ifpdf_content::Image>,
    ) -> Result<(), Error> {
        let Some(pending) = found.dct.take() else {
            return Ok(());
        };
        let refuse = |why: &str| unsupported(&format!("image {}: {why}", id.num)).at(id);
        let Some(image) = image else {
            return Err(refuse("DCT of a DeviceN image that is not drawn"));
        };
        let failed = |error: ifpdf_image::Error| match error {
            ifpdf_image::Error::Limit { what, need, limit } => Error::new(
                "pdf.limit",
                format!("image {}: {what} limit: need {need}, limit {limit}", id.num),
            )
            .at(id),
            ifpdf_image::Error::NotReady(text) => refuse(&format!("DCT: {text}")),
            other => super::malformed(format!("image {}: {other}", id.num)).at(id),
        };
        let (cap, work) = (self.limits.decoded as u64, &mut self.work);
        let limits = ifpdf_image::Limits {
            image_bytes: cap,
            codec_memory: cap,
        };
        let mut opened = ifpdf_image::open(self.doc, image, None, &limits, work).map_err(failed)?;
        let layout = opened.layout();
        let n_in = pending.conv.inputs();
        if usize::from(layout.components) != n_in || layout.bits != 8 {
            return Err(refuse(
                "DCT: the components or the depth do not match the space",
            ));
        }
        let row_in = row_bytes(pending.width, n_in, 8);
        let need = row_in.saturating_mul(pending.height);
        if need > cap {
            return Err(failed(ifpdf_image::Error::Limit {
                what: "decompressed samples",
                need,
                limit: cap,
            }));
        }
        let need = need as usize;
        let mut data = Vec::with_capacity(need);
        let notes = opened
            .rows(work, |_, row| {
                data.extend_from_slice(row);
                ifpdf_content::Flow::Continue
            })
            .map_err(failed)?;
        if let Some(text) = notes.not_ready.first() {
            return Err(refuse(&format!("DCT: {text}")));
        }
        if let Some(text) = notes.repairs.first() {
            return Err(super::malformed(format!("image {}: {text}", id.num)).at(id));
        }
        data.resize(need, 0);
        found.values = self.samples(
            &pending.conv,
            &found.base,
            &pending.decode,
            &data,
            (pending.width, pending.height),
            8,
        )?;
        Ok(())
    }

    /// Запасное перевода (у NChannel — DeviceCMYK).
    pub(super) fn out_of(&self, conv: &Conv) -> Out {
        match conv {
            Conv::Tint { out, .. } => out.clone(),
            _ => Out {
                space: Object::Name(Name::new("DeviceCMYK")),
                device: true,
            },
        }
    }
}

/// Отсчёт `index` строки глубины `bpc` (старшие биты первыми, §8.9.5.2) — 8 бит.
/// Предел кеша отсчётов изображения: у фотографий DeviceN различных отсчётов — миллионы,
/// повторный перевод дороже записи.
const PIXELS: usize = 1 << 22;

/// Начальная ёмкость таблицы отсчётов изображения (Б-М6): 2^16 записей — около 1 МиБ.
const START: usize = 1 << 16;

/// Обращение к кешу отсчётов — единица работы правки из бюджета `function_ops` (как
/// вычисление функции): и худший случай кеша упирается в `pdf.limit`.
fn charge(ops: &Cell<u64>) -> Result<(), Error> {
    let left = ops.get();
    if left == 0 {
        return Err(Error::new(
            "pdf.limit",
            "spot ink replacement: sample conversion work exceeds the function_ops limit",
        ));
    }
    ops.set(left - 1);
    Ok(())
}

/// Байт строки: ⌈w · n · bpc / 8⌉, насыщающе (Б-Ж3).
fn row_bytes(w: u64, n: usize, bpc: usize) -> u64 {
    w.saturating_mul(n as u64)
        .saturating_mul(bpc as u64)
        .div_ceil(8)
}

fn sample(row: &[u8], index: usize, bpc: usize) -> u8 {
    if bpc == 8 {
        return row.get(index).copied().unwrap_or(0);
    }
    let bit = index * bpc;
    let byte = row.get(bit / 8).copied().unwrap_or(0);
    let shift = 8 - bpc - bit % 8;
    (byte >> shift) & ((1u8 << bpc) - 1)
}

fn unsupported(why: &str) -> Error {
    Error::new("inks.convert_unsupported", why.to_string())
}
