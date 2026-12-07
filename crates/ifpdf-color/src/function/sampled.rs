//! Тип 0 — выборка (§3.1, Ф5).
use super::{Broken, Function, Kind, MAX_DIMENSION, Node, Quirks, Reader, clamp, product};
use crate::Error;
use std::sync::OnceLock;

/// Допустимые `/BitsPerSample` (§3.1).
const BITS: [u8; 8] = [1, 2, 4, 8, 12, 16, 24, 32];

/// Входов, при которых рабочие массивы вычисления — на стеке (все: входов не больше
/// `MAX_DIMENSION`).
const SMALL: usize = MAX_DIMENSION;

#[derive(Debug)]
pub(super) struct Sampled {
    size: Vec<u32>,
    bits: u8,
    /// Чтений на отсчёт ([`Sampled::sample`]): байтов при ширине, кратной 8, иначе битов.
    /// Один множитель для `cost` вычисления, работы проверки узлов `Order 3` и работы
    /// вопроса монотонности ([`Sampled::monotonic_work`]).
    reads: u8,
    cubic: bool,
    /// `/Encode`: 2·m чисел (по умолчанию [0, Size − 1]).
    encode: Vec<f32>,
    /// `/Encode` задан и не равен умолчанию.
    encode_given: bool,
    /// `/Decode`: 2·n чисел (по умолчанию `/Range`).
    decode: Vec<f32>,
    /// `/Range`: 2·n чисел.
    range: Vec<f32>,
    outputs: usize,
    /// Отсчёты, упакованные старшими битами вперёд; первое измерение меняется
    /// быстрее всех.
    data: Vec<u8>,
    /// Разметка для монотонности ([`Marks`]) — лениво, при первом запросе (повторное ревью
    /// диффа части 2 S1-19, пп. 1–2); `None` — разметка не поместилась в остаток общего на
    /// страницу предела (ревью дельты, п. 2; [`crate::Converter::monotonic`]): ответ
    /// «неизвестно». В оценку памяти функции не входит; путь цвета её не строит.
    marks: OnceLock<Option<Marks>>,
}

/// Разметка табличной функции с одним входом для монотонности (`research/26` §6.8):
/// запрос — двоичным поиском, без обхода отсчётов.
#[derive(Debug)]
enum Marks {
    /// `/Order 1`, не больше 8 выходов: изломы каждого выхода — пары `(k, p)`, где шаг k
    /// (от узла k − 1 к узлу k) идёт в другую сторону, чем предыдущий ненулевой шаг p.
    /// По возрастанию k; p тоже растёт (p ≥ k предыдущей пары).
    Turns(Vec<Vec<(u32, u32)>>),
    /// «Решётка»: ячейки, где направление неизвестно хоть у одного выхода (по
    /// возрастанию), и блоки каждого выхода.
    Lattice {
        unknown: Vec<u32>,
        blocks: Vec<Vec<Block>>,
    },
}

/// Блок «решётки» по выходу: ячейки `first…=last` подряд, все растут (`up`) или все
/// убывают; `other` — номер первого следующего блока другого направления (или число
/// блоков).
#[derive(Clone, Copy, Debug)]
struct Block {
    first: u32,
    last: u32,
    other: u32,
    up: bool,
}

/// Направление ячейки по выходу (`research/26` §6.8, ветка «иначе»).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Way {
    Flat,
    Up,
    Down,
    Unknown,
}

pub(super) fn parse(
    reader: &mut Reader<'_>,
    node: &Node,
    mut base: Function,
) -> Result<Result<Function, Broken>, Error> {
    let Some(range) = base.range.clone() else {
        return Ok(Err(Broken("type 0 function has no /Range")));
    };
    let outputs = range.len() / 2;
    let inputs = base.inputs;
    let Some(size_node) = reader.key(node, b"Size")? else {
        return Ok(Err(Broken("no /Size")));
    };
    if Reader::len(&size_node) != inputs {
        return Ok(Err(Broken(
            "length of /Size does not match the number of inputs",
        )));
    }
    let mut size = Vec::with_capacity(inputs);
    for index in 0..inputs {
        match reader
            .item(&size_node, index)?
            .as_ref()
            .and_then(Node::object)
        {
            Some(ifpdf_model::Object::Int(value))
                if *value > 0 && *value <= i64::from(u32::MAX) =>
            {
                size.push(*value as u32)
            }
            _ => return Ok(Err(Broken("/Size is not positive integers"))),
        }
    }
    let bits = match reader.integer(node, b"BitsPerSample")? {
        Some(Some(bits)) if BITS.iter().any(|&b| i64::from(b) == bits) => bits as u8,
        _ => return Ok(Err(Broken("invalid /BitsPerSample"))),
    };
    let declared_cubic = match reader.integer(node, b"Order")? {
        None | Some(Some(1)) => false,
        Some(Some(3)) => true,
        _ => return Ok(Err(Broken("/Order is neither 1 nor 3"))),
    };
    // ISO 32000-1 §7.10.2: при `/Size` меньше 4 `/Order 3` не действует (повторное ревью
    // диффа части 2 S1-19, п. 4). Однозначно — когда меньше 4 у всех входов: линейно; gs
    // считает кубику, и где она отличается от прямой (есть вход с `/Size` 3) — странность
    // `ORDER3_SMALL`. Меньше 4 только у части входов — два чтения (не действует совсем или
    // только по этим входам): как gs, кубика по всем входам, странность `ORDER3_MIXED`
    // (ревью дельты части 2, п. 3).
    let small = size.iter().filter(|&&s| s < 4).count();
    let cubic = declared_cubic && small < size.len();
    if declared_cubic && !cubic && size.iter().any(|&s| s >= 3) {
        base.quirks |= Quirks::ORDER3_SMALL;
    }
    if cubic && small > 0 {
        base.quirks |= Quirks::ORDER3_MIXED;
    }
    let default_encode: Vec<f32> = size.iter().flat_map(|&s| [0.0, (s - 1) as f32]).collect();
    let (encode, encode_given) = match reader.numbers(node, b"Encode")? {
        None => (default_encode.clone(), false),
        Some(Some(encode)) if encode.len() == 2 * inputs => {
            let given = encode != default_encode;
            (encode, given)
        }
        Some(_) => return Ok(Err(Broken("invalid /Encode"))),
    };
    let decode = match reader.numbers(node, b"Decode")? {
        None => range.clone(),
        Some(Some(decode)) if decode.len() == 2 * outputs => decode,
        Some(_) => return Ok(Err(Broken("invalid /Decode"))),
    };
    if outputs > MAX_DIMENSION {
        return Ok(Err(Broken("more than 64 outputs")));
    }
    // Нужно байтов: ⌊n·bps·∏Size / 8⌋ — проверка gs (§3.1); читается ⌈…⌉.
    let bits_total = product(
        size.iter()
            .map(|&s| u64::from(s))
            .chain([outputs as u64, u64::from(bits)]),
    );
    let Some(bits_total) = bits_total else {
        return Err(Error::Limit {
            what: "function_bytes",
            need: u64::MAX,
            limit: reader.limits.function_bytes as u64,
        });
    };
    let floor = bits_total / 8;
    let ceil = bits_total.div_ceil(8);
    if ceil > reader.limits.function_bytes as u64 {
        return Err(Error::Limit {
            what: "function_bytes",
            need: ceil,
            limit: reader.limits.function_bytes as u64,
        });
    }
    let data = reader.decode(node, ceil as usize, "function_bytes")?;
    if (data.len() as u64) < floor {
        return Ok(Err(Broken("type 0 data is less than needed")));
    }
    if cubic && encode_given {
        base.quirks |= Quirks::ORDER3_ENCODE;
    }
    // Работа вычисления (ревью безопасности S1-15, находка 2): на каждый выход свой обход
    // 2^m узлов (4^m у `/Order 3`), в каждом — чтение отсчёта: по байту при ширине,
    // кратной 8, иначе по биту ([`Sampled::sample`]).
    // Оценка — по объявленному `/Order` (с запасом при `/Size` < 4; оценки S1-15 те же).
    let shift = if declared_cubic { 2 * inputs } else { inputs };
    let nodes = if shift >= 64 { u64::MAX } else { 1u64 << shift };
    let reads = reads_per_sample(bits);
    base.cost = nodes
        .saturating_mul(outputs as u64)
        .saturating_mul(u64::from(reads));
    base.outputs = outputs;
    let sampled = Sampled {
        size,
        bits,
        reads,
        cubic,
        encode,
        encode_given,
        decode,
        range,
        outputs,
        data,
        marks: OnceLock::new(),
    };
    // Р1 S1-28: узел после `/Decode` вне `/Range` у кубической — по стандарту, gs иначе
    // (`ORDER3_DECODE`). Перебор отсчётов — при первом вычислении, его работа (чтения
    // отсчётов у выходов, где интервал `/Decode` шире `/Range`) — в `cost` до него (ревью
    // диффа, п. 5).
    if cubic {
        let nodes = product(sampled.size.iter().map(|&s| u64::from(s))).unwrap_or(u64::MAX);
        let wide = (0..outputs).filter(|&j| sampled.decode_wider(j)).count() as u64;
        base.scan = nodes.saturating_mul(wide).saturating_mul(u64::from(reads));
    }
    base.memory = sampled.data.capacity()
        + 4 * (sampled.size.len()
            + sampled.encode.len()
            + sampled.decode.len()
            + sampled.range.len());
    base.kind = Kind::Sampled(sampled);
    Ok(Ok(base))
}

/// Чтений на отсчёт [`Sampled::sample`]: по байту при ширине, кратной 8, иначе по биту.
fn reads_per_sample(bits: u8) -> u8 {
    if bits.is_multiple_of(8) {
        bits / 8
    } else {
        bits
    }
}

impl Sampled {
    /// Сырой отсчёт j в узле `node` (линейный номер узла) как float: целые как
    /// float (§3.1 п. 5); чтений — [`reads_per_sample`]. Байты за концом данных — нули.
    fn sample(&self, node: u64, j: usize) -> f32 {
        let bits = u64::from(self.bits);
        let position = (node * self.outputs as u64 + j as u64) * bits;
        let byte = |at: u64| -> u64 {
            usize::try_from(at)
                .ok()
                .and_then(|at| self.data.get(at))
                .copied()
                .map_or(0, u64::from)
        };
        let value = if bits % 8 == 0 {
            (0..bits / 8).fold(0u64, |acc, k| (acc << 8) | byte(position / 8 + k))
        } else {
            (0..bits).fold(0u64, |acc, bit| {
                let at = position + bit;
                (acc << 1) | ((byte(at / 8) >> (7 - at % 8)) & 1)
            })
        };
        value as f32
    }

    /// Интервал `/Decode` выхода `j` выходит за `/Range`: только у таких выходов узлы
    /// проверяются на `ORDER3_DECODE`.
    fn decode_wider(&self, j: usize) -> bool {
        let d0 = self.decode.get(2 * j).copied().unwrap_or(0.0);
        let d1 = self.decode.get(2 * j + 1).copied().unwrap_or(0.0);
        let r0 = self.range.get(2 * j).copied().unwrap_or(0.0);
        let r1 = self.range.get(2 * j + 1).copied().unwrap_or(0.0);
        !(d0.min(d1) >= r0 && d0.max(d1) <= r1)
    }

    /// Есть узел, значение которого после `/Decode` (как [`Self::decoded`], до зажима) вне
    /// `/Range` (странность `ORDER3_DECODE`): перебор отсчётов — только у выходов, где
    /// интервал `/Decode` выходит за `/Range` ([`Self::decode_wider`]). Вызывается при
    /// первом вычислении функции; работа — в `cost` (`Function::cost`).
    pub(super) fn node_outside_range(&self) -> bool {
        let nodes = self
            .size
            .iter()
            .fold(1u64, |acc, &s| acc.saturating_mul(u64::from(s)));
        let max = ((1u64 << self.bits) - 1) as f64;
        (0..self.outputs).any(|j| {
            if !self.decode_wider(j) {
                return false;
            }
            let d0 = self.decode.get(2 * j).copied().unwrap_or(0.0);
            let d1 = self.decode.get(2 * j + 1).copied().unwrap_or(0.0);
            let r0 = f64::from(self.range.get(2 * j).copied().unwrap_or(0.0));
            let r1 = f64::from(self.range.get(2 * j + 1).copied().unwrap_or(0.0));
            (0..nodes).any(|node| {
                let v = f64::from(self.sample(node, j)) * f64::from(d1 - d0) / max + f64::from(d0);
                v < r0 || v > r1
            })
        })
    }

    /// Декодирование (§3.1 п. 6): v = s·f32(D₁ − D₀)/(2^bps − 1) + D₀ в double, зажим в
    /// `/Range` — тоже в double.
    fn decoded(&self, s: f32, j: usize) -> f64 {
        let d0 = self.decode.get(2 * j).copied().unwrap_or(0.0);
        let d1 = self.decode.get(2 * j + 1).copied().unwrap_or(0.0);
        let max = ((1u64 << self.bits) - 1) as f64;
        let v = f64::from(s) * f64::from(d1 - d0) / max + f64::from(d0);
        let r0 = f64::from(self.range.get(2 * j).copied().unwrap_or(0.0));
        let r1 = f64::from(self.range.get(2 * j + 1).copied().unwrap_or(0.0));
        if v < r0 {
            r0
        } else if v > r1 {
            r1
        } else {
            v
        }
    }

    pub(super) fn eval(
        &self,
        domain: &[f32],
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), super::Fault> {
        let m = self.size.len();
        // Рабочие массивы на стеке до `SMALL` входов, иначе в куче: без выделений на
        // вычисление обычной функции (бриф Р2).
        let mut small = ([0f32; SMALL], [0u64; SMALL], [0f32; SMALL]);
        let mut large: (Vec<f32>, Vec<u64>, Vec<f32>);
        let (position, index, phase): (&mut [f32], &mut [u64], &mut [f32]) = if m <= SMALL {
            (
                small.0.get_mut(..m).unwrap_or_default(),
                small.1.get_mut(..m).unwrap_or_default(),
                small.2.get_mut(..m).unwrap_or_default(),
            )
        } else {
            large = (vec![0.0; m], vec![0; m], vec![0.0; m]);
            (&mut large.0, &mut large.1, &mut large.2)
        };
        // Положение по каждому входу во float (§3.1 пп. 1–4). `/Encode` действует и при
        // `/Order 3` (С1, ISO 32000-1 §7.10.2: eᵢ = Interpolate(xᵢ′, Domain, Encode) при
        // любом `/Order`); gs его там не учитывает (§10 F07) — странность `ORDER3_ENCODE`.
        for (d, &size) in self.size.iter().enumerate() {
            let x = clamp(input.get(d).copied().unwrap_or(f32::NAN), domain, d);
            let d0 = domain.get(2 * d).copied().unwrap_or(0.0);
            let d1 = domain.get(2 * d + 1).copied().unwrap_or(0.0);
            let top = (size - 1) as f32;
            let e = if self.encode_given || !self.cubic {
                let a0 = self.encode.get(2 * d).copied().unwrap_or(0.0);
                let a1 = self.encode.get(2 * d + 1).copied().unwrap_or(0.0);
                let e = (x - d0) * (a1 - a0) / (d1 - d0) + a0;
                if e < 0.0 {
                    0.0
                } else if e >= top {
                    top
                } else {
                    e
                }
            } else {
                (x - d0) * top / (d1 - d0)
            };
            if let Some(slot) = position.get_mut(d) {
                *slot = e;
            }
        }
        if self.cubic {
            // `research/26` §21.7 п. 1: интерполяция по сырым отсчётам, `Decode` и зажим в
            // `/Range` — после неё.
            for j in 0..self.outputs {
                let s = self.cubic_node(position, 0, 0, j);
                let value = self.decoded(s, j);
                if let Some(out) = output.get_mut(j) {
                    *out = value as f32;
                }
            }
        } else {
            for ((&e, i), phi) in position.iter().zip(index.iter_mut()).zip(phase.iter_mut()) {
                *i = e.floor() as u64;
                *phi = e - *i as f32;
            }
            for j in 0..self.outputs {
                let s = self.linear(index, phase, 0, 0, j);
                let value = self.decoded(s, j);
                if let Some(out) = output.get_mut(j) {
                    *out = value as f32;
                }
            }
        }
        Ok(())
    }

    /// Шаг узла вдоль измерения d: произведение `/Size` младших измерений.
    fn stride(&self, d: usize) -> u64 {
        self.size
            .iter()
            .take(d)
            .fold(1u64, |acc, &s| acc.saturating_mul(u64::from(s)))
    }

    /// `/Order 1` (§3.1 п. 5): сначала вдоль последнего входа, первый — последним;
    /// измерение с φ = 0 пропускается; s₀ + (s₁ − s₀)·φ — одно округление (FMA эталона,
    /// бриф Р15).
    fn linear(&self, index: &[u64], phase: &[f32], d: usize, base: u64, j: usize) -> f32 {
        if d == index.len() {
            return self.sample(base, j);
        }
        let i = index.get(d).copied().unwrap_or(0);
        let stride = self.stride(d);
        let s0 = self.linear(index, phase, d + 1, base + i * stride, j);
        let phi = phase.get(d).copied().unwrap_or(0.0);
        if phi == 0.0 {
            return s0;
        }
        let s1 = self.linear(index, phase, d + 1, base + (i + 1) * stride, j);
        (s1 - s0).mul_add(phi, s0)
    }

    /// `/Order 3` (`research/26` §21.7 п. 1): измерения с первого (внешнего); на каждом
    /// уровне — сырые отсчёты как `f32`, итог уровня — `f32`; `φ = 0` — без интерполяции;
    /// `/Size 2` (бывает только у части входов, [`Quirks::ORDER3_MIXED`]) — прямая в `f32`;
    /// иначе кубика Кейса `a = −0,5` ([`keys`]) в точке `φ + 1`
    /// по (s₋₁, s₀, s₁, s₂), у первой ячейки — (s₀, s₀, s₁, s₂), у последней — в точке
    /// `2 − φ` по (s₁, s₁, s₀, s₋₁).
    fn cubic_node(&self, position: &[f32], d: usize, base: u64, j: usize) -> f32 {
        if d == position.len() {
            return self.sample(base, j);
        }
        let size = i64::from(self.size.get(d).copied().unwrap_or(1));
        let e = position.get(d).copied().unwrap_or(0.0);
        let i = e.floor() as i64;
        let phi = e - i as f32;
        let stride = self.stride(d);
        let at = |k: i64| -> f32 {
            let k = k.clamp(0, size - 1) as u64;
            self.cubic_node(position, d + 1, base + k * stride, j)
        };
        if phi == 0.0 {
            return at(i);
        }
        if size == 2 {
            let (s0, s1) = (at(0), at(1));
            // Одно округление, как у `/Order 1` (FMA эталона; здесь — замерить).
            return (s1 - s0).mul_add(phi, s0);
        }
        let (f, x) = if i == 0 {
            ([at(0), at(0), at(1), at(2)], phi + 1.0)
        } else if i == size - 2 {
            ([at(i + 1), at(i + 1), at(i), at(i - 1)], 2.0 - phi)
        } else {
            ([at(i - 1), at(i), at(i + 1), at(i + 2)], phi + 1.0)
        };
        keys(f.map(f64::from), f64::from(x)) as f32
    }
}

impl Sampled {
    /// Правило «решётки» (`research/26` §6.8): `/Order 3`, несколько входов или больше
    /// 8 выходов.
    pub(super) fn lattice(&self) -> bool {
        self.cubic || self.size.len() != 1 || self.outputs > 8
    }

    /// Монотонность на отрезке `a` → `b` (`research/26` §6.8): один вход — по разметке
    /// ([`Marks`]; нет её — неизвестно), `/Order 1` и не больше 8 выходов — по отсчётам
    /// целых ячеек, «решётка» — по ячейкам (§21.7 п. 3); два входа `/Order 1` (вид Ф1,
    /// бриф S1-28, Р3) — §22.1 пп. 2–6 ([`Self::two_inputs`]); прочие с несколькими
    /// входами — неизвестно по всем.
    pub(super) fn monotonic(
        &self,
        domain: &[f32],
        a: &[f32],
        b: &[f32],
        budget: &mut usize,
    ) -> Result<super::Monotonic, super::Fault> {
        let m = self.size.len();
        let cells = self.windows(domain, a, b);
        if let ([x, y], false) = (&cells[..], self.cubic) {
            return Ok(self.two_inputs(*x, *y));
        }
        let [(w0, w1)] = cells[..] else {
            // Несколько входов — «решётка» (типы 1, 4–7, часть 3): «неизвестно» по всем.
            return Ok(if m >= 32 { u32::MAX } else { (1u32 << m) - 1 });
        };
        let Some(marks) = self.marks(budget) else {
            return Ok(1);
        };
        Ok(u32::from(match marks {
            Marks::Turns(turns) => Self::turns_between(turns, w0, w1),
            Marks::Lattice { unknown, blocks } => self.lattice_between(unknown, blocks, w0, w1),
        }))
    }

    /// Окна входов (`research/26` §6.8; §22.1 п. 2): w0 ≤ w1 по `/Encode`, зажим в
    /// [0, Size − 1], подтяжка шума.
    fn windows(&self, domain: &[f32], a: &[f32], b: &[f32]) -> Vec<(f32, f32)> {
        let m = self.size.len();
        let mut cells = Vec::with_capacity(m);
        for (j, &size) in self.size.iter().enumerate() {
            let d0 = domain.get(2 * j).copied().unwrap_or(0.0);
            let d1 = domain.get(2 * j + 1).copied().unwrap_or(0.0);
            let (lo, hi) = (d0.min(d1), d1.max(d0));
            let x0 = a.get(j).copied().unwrap_or(d0).clamp(lo, hi);
            let x1 = b.get(j).copied().unwrap_or(d0).clamp(lo, hi);
            let e0 = self.encode.get(2 * j).copied().unwrap_or(0.0);
            let e1 = self.encode.get(2 * j + 1).copied().unwrap_or(0.0);
            let top = (size - 1) as f32;
            let w = |x: f32| -> f32 { ((x - d0) * (e1 - e0) / (d1 - d0) + e0).clamp(0.0, top) };
            let (mut w0, mut w1) = (w(x0), w(x1));
            if w0 > w1 {
                std::mem::swap(&mut w0, &mut w1);
            }
            let eps = (1e-6 * f64::from((e1 - e0).abs())) as f32;
            if (w0 + 1.0).floor() - w0 < eps {
                w0 = w0.floor() + 1.0;
            }
            if w1 - w1.floor() < eps {
                w1 = w1.floor();
            }
            if w0 > w1 {
                w0 = w1;
            }
            cells.push((w0, w1));
        }
        cells
    }

    /// Вид табличной для готовности шейдинга (бриф S1-28, Р2).
    pub(super) fn tables(&self) -> super::Tables {
        super::Tables {
            cubic: self.cubic,
            cubic_encode: self.cubic && self.encode_given,
            wide: self.outputs > 8,
        }
    }

    /// Работа вопроса монотонности (бриф S1-28, Р7): у двух входов `/Order 1` — по
    /// спрашиваемым входам ряды × ячейки × направляющие × выходы × 4 узла ячейки × чтений
    /// отсчёта (`reads`, как `cost` вычисления; находка ревью безопасности); иначе 0 (один
    /// вход отвечает по разметке, её память — под пределом `cache`).
    pub(super) fn monotonic_work(&self, domain: &[f32], a: &[f32], b: &[f32]) -> u64 {
        if self.cubic {
            return 0;
        }
        let [x, y] = self.windows(domain, a, b)[..] else {
            return 0;
        };
        let spans = Spans::of(x, y);
        let mut work = 0u64;
        for d in [Input::X, Input::Y] {
            let (span, cross) = spans.along(d);
            if span.zero {
                continue;
            }
            let guides = if cross.zero { 1 } else { 2 };
            work = work.saturating_add(
                cross
                    .count()
                    .saturating_mul(span.count())
                    .saturating_mul(guides)
                    .saturating_mul(self.outputs as u64)
                    .saturating_mul(4)
                    .saturating_mul(u64::from(self.reads)),
            );
        }
        work
    }

    /// Два входа, `/Order 1` (вид Ф1; `research/26` §22.1 пп. 2–6): выходы по порядку, в
    /// каждом — входы 0 и 1; спрашиваются входы ненулевой длины; бит входа — если
    /// немонотонен хоть один ряд ([`Self::row_monotonic`]). Перебор кончается, когда стоят
    /// биты обоих входов.
    fn two_inputs(&self, x: (f32, f32), y: (f32, f32)) -> super::Monotonic {
        let spans = Spans::of(x, y);
        let mut mask = 0u32;
        for k in 0..self.outputs {
            for d in [Input::X, Input::Y] {
                let bit = d.bit();
                let (span, cross) = spans.along(d);
                if mask & bit != 0 || span.zero {
                    continue;
                }
                // Рядов нет (поперечный вход нулевой длины на узле) — монотонен.
                if cross.empty() {
                    continue;
                }
                if (cross.first..=cross.last).any(|row| !self.row_monotonic(k, d, &spans, row)) {
                    mask |= bit;
                }
            }
            if mask == 3 {
                break;
            }
        }
        mask
    }

    /// Ряд `row` (ячейка поперечного входа) по входу `d` и выходу `k` (§22.1 п. 5):
    /// ячейки вдоль `d` по возрастанию, у каждой — код каждой направляющей (до первого
    /// кода 3), коды направляющих — ИЛИ по ячейкам. Ранний выход — когда у двух
    /// направляющих ровно «растёт» (у одной — не бывает; для «убывает» — нет). Немонотонен,
    /// если у какой-то направляющей есть и 1, и 2 или есть 3.
    fn row_monotonic(&self, k: usize, d: Input, spans: &Spans, row: u64) -> bool {
        let (span, cross) = spans.along(d);
        let two = !cross.zero;
        let (mut first, mut second) = (0u8, 0u8);
        for cell in span.first..=span.last {
            let (xc, yc) = match d {
                Input::X => (cell, row),
                Input::Y => (row, cell),
            };
            let (a, b) = self.cell_codes(k, d, spans, xc, yc);
            first |= a;
            if two && a != 3 {
                second |= b;
            }
            if two && first == 1 && second == 1 {
                return true;
            }
        }
        first != 3 && !(two && second == 3)
    }

    /// Коды направляющих вдоль входа `d` в ячейке (`xc`, `yc`) по выходу `k` (§22.1 п. 6,
    /// `Order 1`): полюса — узлы после `/Decode` и зажима (п. 3); сужение на часть ячейки —
    /// по входу, чья часть ненулевая и не вся ячейка, сначала по входу 1, затем по 0;
    /// направляющие — линии полюсов вдоль `d` (при нулевой длине поперечного входа одна —
    /// первая, линия его узла ⌊w⌋, без интерполяции). Код: 1 — растёт, 2 — убывает
    /// (разность больше 10⁻¹³), иначе 0.
    fn cell_codes(&self, k: usize, d: Input, spans: &Spans, xc: u64, yc: u64) -> (u8, u8) {
        let width = u64::from(self.size.first().copied().unwrap_or(1));
        let node = |x: u64, y: u64| self.decoded(self.sample(y * width + x, k), k);
        // q_ab: a — узел по x, b — по y.
        let (mut q00, mut q01) = (node(xc, yc), node(xc, yc + 1));
        let (mut q10, mut q11) = (node(xc + 1, yc), node(xc + 1, yc + 1));
        let lerp = |q0: f64, q1: f64, s: f64| (1.0 - s).mul_add(q0, s * q1);
        let narrow = |(s0, s1): (f64, f64)| s0 != s1 && (s0, s1) != (0.0, 1.0);
        let py = spans.y.part(yc);
        if narrow(py) {
            (q00, q01) = (lerp(q00, q01, py.0), lerp(q00, q01, py.1));
            (q10, q11) = (lerp(q10, q11, py.0), lerp(q10, q11, py.1));
        }
        let px = spans.x.part(xc);
        if narrow(px) {
            (q00, q10) = (lerp(q00, q10, px.0), lerp(q00, q10, px.1));
            (q01, q11) = (lerp(q01, q11, px.0), lerp(q01, q11, px.1));
        }
        let code = |p0: f64, p1: f64| -> u8 {
            if p1 - p0 > 1e-13 {
                1
            } else if p0 - p1 > 1e-13 {
                2
            } else {
                0
            }
        };
        match d {
            Input::X => (code(q00, q10), code(q01, q11)),
            Input::Y => (code(q00, q01), code(q10, q11)),
        }
    }

    /// Разметка — при первом запросе: первый проход считает байты (векторы с их
    /// заголовками), и если они больше остатка `budget` — `None` навсегда; иначе
    /// вычитаются из остатка, второй проход заполняет векторы нужной ёмкости.
    fn marks(&self, budget: &mut usize) -> Option<&Marks> {
        let heads = (self.outputs + 2).saturating_mul(std::mem::size_of::<Vec<u32>>());
        let mut take = |bytes: usize| -> bool {
            let bytes = bytes.saturating_add(heads);
            if bytes > *budget {
                return false;
            }
            *budget -= bytes;
            true
        };
        self.marks
            .get_or_init(|| {
                if self.lattice() {
                    let (unknown, blocks) = self.lattice_marks(None);
                    let bytes = unknown.saturating_mul(4).saturating_add(
                        blocks
                            .iter()
                            .sum::<usize>()
                            .saturating_mul(std::mem::size_of::<Block>()),
                    );
                    if !take(bytes) {
                        return None;
                    }
                    let mut out = (
                        Vec::with_capacity(unknown),
                        blocks.iter().map(|&n| Vec::with_capacity(n)).collect(),
                    );
                    self.lattice_marks(Some(&mut out));
                    let (unknown, blocks) = out;
                    Some(Marks::Lattice { unknown, blocks })
                } else {
                    let counts = self.find_turns(None);
                    let bytes = counts
                        .iter()
                        .sum::<usize>()
                        .saturating_mul(std::mem::size_of::<(u32, u32)>());
                    if !take(bytes) {
                        return None;
                    }
                    let mut turns: Vec<Vec<(u32, u32)>> =
                        counts.iter().map(|&n| Vec::with_capacity(n)).collect();
                    self.find_turns(Some(&mut turns));
                    Some(Marks::Turns(turns))
                }
            })
            .as_ref()
    }

    /// `/Order 1`, один вход: узлы `⌊w0⌋…⌈w1⌉` целиком; немонотонна, если у выхода есть
    /// излом (k, p) с p > i0 и k ≤ i1 — первый такой по двоичному поиску (p растёт).
    fn turns_between(turns: &[Vec<(u32, u32)>], w0: f32, w1: f32) -> bool {
        let i0 = w0.floor() as u64;
        let i1 = w1.ceil() as u64;
        if i1.saturating_sub(i0) <= 1 {
            return false;
        }
        turns.iter().any(|list| {
            let at = list.partition_point(|&(_, p)| u64::from(p) <= i0);
            list.get(at).is_some_and(|&(k, _)| u64::from(k) <= i1)
        })
    }

    /// Направление ячейки `[k, k + 1]` по выходу `j` на её части `[s0, s1]`
    /// (`research/26` §6.8, ветка «иначе»; §21.7 п. 3): полюса Безье по сырым отсчётам —
    /// у `/Order 3` (один вход — значит, `/Size` не меньше 4) касательные кубики Кейса `a = −0,5`,
    /// `p1 = (a·n₋₁ + 3n₀ − a·n₁)/3`, `p2 = (−a·n₀ + 3n₁ + a·n₂)/3` (у края узел повторён),
    /// иначе трети отрезка; сужение — делением де Кастельжо. Постоянна — полюса равны с
    /// допуском 1e-13; растёт или убывает — полюса упорядочены нестрого; иначе — неизвестно.
    fn cell_way(&self, k: i64, j: usize, s0: f64, s1: f64) -> Way {
        let [q0, q1, q2, q3] = narrow(self.cell_poles(k, j), s0, s1);
        if [q1, q2, q3].iter().all(|v| (v - q0).abs() <= 1e-13) {
            Way::Flat
        } else if q0 <= q1 && q1 <= q2 && q2 <= q3 {
            Way::Up
        } else if q0 >= q1 && q1 >= q2 && q2 >= q3 {
            Way::Down
        } else {
            Way::Unknown
        }
    }

    /// Полюса Безье ячейки `[k, k + 1]` по выходу `j` в сырых отсчётах ([`Self::cell_way`]).
    fn cell_poles(&self, k: i64, j: usize) -> [f64; 4] {
        let size = i64::from(self.size.first().copied().unwrap_or(1));
        let node = |k: i64| f64::from(self.sample(k.clamp(0, size - 1) as u64, j));
        let (p0, p3) = (node(k), node(k + 1));
        let (p1, p2) = if self.cubic {
            let a = -0.5;
            (
                (a * node(k - 1) + 3.0 * p0 - a * p3) / 3.0,
                (-a * p0 + 3.0 * p3 + a * node(k + 2)) / 3.0,
            )
        } else {
            (p0 + (p3 - p0) / 3.0, p0 + 2.0 * (p3 - p0) / 3.0)
        };
        [p0, p1, p2, p3]
    }

    /// Разметка «решётки» с одним входом по целым ячейкам; со `out` — заполнить. Число
    /// ячеек «неизвестно» и число блоков каждого выхода.
    fn lattice_marks(
        &self,
        mut out: Option<&mut (Vec<u32>, Vec<Vec<Block>>)>,
    ) -> (usize, Vec<usize>) {
        let size = i64::from(self.size.first().copied().unwrap_or(1));
        let mut unknown = 0usize;
        let mut blocks = vec![0usize; self.outputs];
        let mut open: Vec<Option<Block>> = vec![None; self.outputs];
        for k in 0..(size - 1).max(0) {
            let cell = k as u32;
            let mut any_unknown = false;
            for (j, (slot, count)) in open.iter_mut().zip(blocks.iter_mut()).enumerate() {
                let way = self.cell_way(k, j, 0.0, 1.0);
                any_unknown |= way == Way::Unknown;
                let up = match way {
                    Way::Up => Some(true),
                    Way::Down => Some(false),
                    Way::Flat | Way::Unknown => None,
                };
                if let Some(block) = slot.as_mut()
                    && Some(block.up) == up
                {
                    block.last = cell;
                    continue;
                }
                if let Some(done) = slot.take() {
                    *count += 1;
                    if let Some(list) = out.as_deref_mut().and_then(|o| o.1.get_mut(j)) {
                        list.push(done);
                    }
                }
                *slot = up.map(|up| Block {
                    first: cell,
                    last: cell,
                    other: 0,
                    up,
                });
            }
            if any_unknown {
                unknown += 1;
                if let Some(o) = out.as_deref_mut() {
                    o.0.push(cell);
                }
            }
        }
        for (j, (slot, count)) in open.into_iter().zip(blocks.iter_mut()).enumerate() {
            if let Some(done) = slot {
                *count += 1;
                if let Some(list) = out.as_deref_mut().and_then(|o| o.1.get_mut(j)) {
                    list.push(done);
                }
            }
        }
        if let Some(o) = out {
            for list in &mut o.1 {
                let len = list.len() as u32;
                // Следующий блок: направление, номер, его `other`.
                let mut next: Option<(bool, u32, u32)> = None;
                for (i, block) in list.iter_mut().enumerate().rev() {
                    block.other = match next {
                        None => len,
                        Some((up, at, _)) if up != block.up => at,
                        Some((_, _, other)) => other,
                    };
                    next = Some((block.up, i as u32, block.other));
                }
            }
        }
        (unknown, blocks)
    }

    /// «Решётка» с одним входом на отрезке `w0…w1` (`research/26` §6.8, ветка «иначе»;
    /// §21.7 п. 3): две крайние ячейки сужаются на свою часть ([`Self::cell_way`]),
    /// ячейки между ними — по разметке двоичным поиском. `true` — немонотонна:
    /// неизвестно или у выхода есть и рост, и спад.
    fn lattice_between(&self, unknown: &[u32], blocks: &[Vec<Block>], w0: f32, w1: f32) -> bool {
        if w0 >= w1 {
            return false;
        }
        let size = i64::from(self.size.first().copied().unwrap_or(1));
        let first = w0.floor() as i64;
        let last = (w1.ceil() as i64).min(size - 1) - 1;
        if last < first {
            return false;
        }
        let (w0, w1) = (f64::from(w0), f64::from(w1));
        // Ячейки между крайними — целиком.
        let middle = (last - first >= 2).then(|| ((first + 1) as u32, (last - 1) as u32));
        if let Some((a, b)) = middle {
            let at = unknown.partition_point(|&k| k < a);
            if unknown.get(at).is_some_and(|&k| k <= b) {
                return true;
            }
        }
        let mut ends = vec![(first, w0 - first as f64, w1 - first as f64)];
        if last > first {
            ends.push((last, w0 - last as f64, w1 - last as f64));
        }
        for j in 0..self.outputs {
            let (mut up, mut down) = (false, false);
            for &(k, s0, s1) in &ends {
                let (s0, s1) = (s0.max(0.0), s1.min(1.0));
                if s1 <= s0 {
                    continue;
                }
                match self.cell_way(k, j, s0, s1) {
                    Way::Flat => {}
                    Way::Up => up = true,
                    Way::Down => down = true,
                    Way::Unknown => return true,
                }
            }
            if let (Some((a, b)), Some(list)) = (middle, blocks.get(j)) {
                let at = list.partition_point(|block| block.last < a);
                if let Some(block) = list.get(at).filter(|block| block.first <= b) {
                    if block.up {
                        up = true;
                    } else {
                        down = true;
                    }
                    if list.get(block.other as usize).is_some_and(|o| o.first <= b) {
                        return true;
                    }
                }
            }
            if up && down {
                return true;
            }
        }
        false
    }

    /// Изломы выходов по декодированным отсчётам узлов: число пар каждого выхода; с `out`
    /// — и сами пары по выходам.
    fn find_turns(&self, mut out: Option<&mut Vec<Vec<(u32, u32)>>>) -> Vec<usize> {
        let nodes = self.size.first().copied().unwrap_or(0);
        let mut counts = vec![0usize; self.outputs];
        for (j, count) in counts.iter_mut().enumerate() {
            let mut previous = self.decoded(self.sample(0, j), j);
            // Направление и узел последнего ненулевого шага.
            let mut last: Option<(bool, u32)> = None;
            for node in 1..nodes {
                let value = self.decoded(self.sample(u64::from(node), j), j);
                let up = if value > previous {
                    true
                } else if value < previous {
                    false
                } else {
                    previous = value;
                    continue;
                };
                previous = value;
                if let Some((was, p)) = last
                    && was != up
                {
                    *count += 1;
                    if let Some(list) = out.as_deref_mut().and_then(|o| o.get_mut(j)) {
                        list.push((node, p));
                    }
                }
                last = Some((up, node));
            }
        }
        counts
    }
}

/// Вход табличной с двумя входами (вид Ф1): x — вход 0, y — вход 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Input {
    X,
    Y,
}

impl Input {
    /// Бит маски монотонности.
    fn bit(self) -> u32 {
        match self {
            Input::X => 1,
            Input::Y => 2,
        }
    }
}

/// Ячейки обоих входов.
struct Spans {
    x: Span,
    y: Span,
}

impl Spans {
    fn of(x: (f32, f32), y: (f32, f32)) -> Spans {
        Spans {
            x: Span::of(x),
            y: Span::of(y),
        }
    }

    /// Вход `d` и поперечный ему.
    fn along(&self, d: Input) -> (&Span, &Span) {
        match d {
            Input::X => (&self.x, &self.y),
            Input::Y => (&self.y, &self.x),
        }
    }
}

/// Ячейки одного входа на окне `[w0, w1]` (`research/26` §22.1 п. 4): j = ⌊w0⌋ …
/// ⌈w1⌉ − 1, часть [max(w0 − j, 0), min(w1 − j, 1)]; нулевая длина: на узле — ячеек нет,
/// иначе одна ⌊w⌋ с S0 = S1.
struct Span {
    first: u64,
    last: u64,
    w0: f64,
    w1: f64,
    /// Нулевая длина (w0 = w1).
    zero: bool,
}

impl Span {
    fn of((w0, w1): (f32, f32)) -> Span {
        let zero = w0 == w1;
        let first = w0.floor() as u64;
        let last = if zero {
            first
        } else {
            (w1.ceil() as u64).saturating_sub(1).max(first)
        };
        Span {
            first,
            last,
            w0: f64::from(w0),
            w1: f64::from(w1),
            zero,
        }
    }

    /// Ячеек нет: нулевая длина на целом w.
    fn empty(&self) -> bool {
        self.zero && self.w0 == self.w0.floor()
    }

    fn count(&self) -> u64 {
        if self.empty() {
            0
        } else {
            self.last - self.first + 1
        }
    }

    /// Часть ячейки `j`.
    fn part(&self, j: u64) -> (f64, f64) {
        let j = j as f64;
        ((self.w0 - j).max(0.0), (self.w1 - j).min(1.0))
    }
}

/// Кубика Кейса с `a = −0,5` в точке `x` ∈ [1, 2] по значениям в узлах 0, 1, 2, 3
/// (`research/26` §21.7 п. 1), в `f64`.
fn keys(f: [f64; 4], x: f64) -> f64 {
    let a = -0.5;
    let near = |d: f64| (a + 2.0) * d * d * d - (a + 3.0) * d * d + 1.0;
    let far = |d: f64| a * d * d * d - 5.0 * a * d * d + 8.0 * a * d - 4.0 * a;
    let w = [far(x), near(x - 1.0), near(2.0 - x), far(3.0 - x)];
    w[0] * f[0] + w[1] * f[1] + w[2] * f[2] + w[3] * f[3]
}

/// Полюса части `[s0, s1]` кривой Безье с полюсами `p` (деление де Кастельжо).
fn narrow(p: [f64; 4], s0: f64, s1: f64) -> [f64; 4] {
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    // Полюса частей [0, t] и [t, 1].
    let split = |p: [f64; 4], t: f64| -> ([f64; 4], [f64; 4]) {
        let [a, b, c, d] = p;
        let (ab, bc, cd) = (lerp(a, b, t), lerp(b, c, t), lerp(c, d, t));
        let (abc, bcd) = (lerp(ab, bc, t), lerp(bc, cd, t));
        let m = lerp(abc, bcd, t);
        ([a, ab, abc, m], [m, bcd, cd, d])
    };
    let head = split(p, s1).0;
    if s1 > 0.0 {
        split(head, s0 / s1).1
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::{OnceLock, Sampled, Way};

    /// Таблица с одним входом, 8 бит, `Range` и `Decode` [0 1] у каждого выхода.
    fn table(samples: &[u8], outputs: usize, cubic: bool) -> Sampled {
        let n = samples.len() / outputs;
        Sampled {
            size: vec![n as u32],
            bits: 8,
            reads: 1,
            cubic,
            encode: vec![0.0, (n - 1) as f32],
            encode_given: false,
            decode: [0.0, 1.0].repeat(outputs),
            range: [0.0, 1.0].repeat(outputs),
            outputs,
            data: samples.to_vec(),
            marks: OnceLock::new(),
        }
    }

    /// Обход всех ячеек, задетых отрезком, — каждая сужена на свою часть.
    fn scan(f: &Sampled, w0: f32, w1: f32) -> bool {
        if w0 >= w1 {
            return false;
        }
        let size = i64::from(f.size[0]);
        let (k0, k1) = (w0.floor() as i64, (w1.ceil() as i64).min(size - 1));
        (0..f.outputs).any(|j| {
            let (mut up, mut down) = (false, false);
            for k in k0..k1 {
                let s0 = (f64::from(w0) - k as f64).max(0.0);
                let s1 = (f64::from(w1) - k as f64).min(1.0);
                if s1 <= s0 {
                    continue;
                }
                match f.cell_way(k, j, s0, s1) {
                    Way::Flat => {}
                    Way::Up => up = true,
                    Way::Down => down = true,
                    Way::Unknown => return true,
                }
            }
            up && down
        })
    }

    /// `research/26` §22.1 п. 13, «один вход, `Order 3`» (бриф S1-28, A2): полюса ячеек
    /// 0–3 по п. 7 (в сырых отсчётах — числа описания × 255) и ответы «черновика» — все
    /// ячейки посчитаны (кеша полюсов с заглушками нет, Р2).
    #[test]
    fn order3_example_poles_and_answers() {
        let f = table(&[0, 200, 100, 50, 255], 1, true);
        let want = [
            [0.0, 0.130719, 0.718954, 0.784314],
            [0.784314, 0.849673, 0.490196, 0.392157],
            [0.392157, 0.294118, 0.094771, 0.196078],
            [0.196078, 0.297386, 0.866013, 1.0],
        ];
        for (k, w) in want.iter().enumerate() {
            let p = f.cell_poles(k as i64, 0);
            for (a, b) in p.iter().zip(w) {
                assert!((a / 255.0 - b).abs() < 1e-6, "ячейка {k}: {p:?}");
            }
        }
        let mut budget = usize::MAX;
        let mut ask = |x0: f32, x1: f32| f.monotonic(&[0.0, 1.0], &[x0], &[x1], &mut budget);
        // [0, 1]: ячейка 1 — полюса не упорядочены (код 3).
        assert_eq!(ask(0.0, 1.0), Ok(1));
        // [0,3; 0,6] и [0,3; 0,7]: ячейка 1 на [0,2; 1] и ячейка 2 на [0; 0,4] или [0; 0,8]
        // убывают — монотонна (у gs с пустым кешем — немонотонна, п. 13).
        assert_eq!(ask(0.3, 0.6), Ok(0));
        assert_eq!(ask(0.3, 0.7), Ok(0));
    }

    /// «Решётка» с одним входом (повторное ревью диффа части 2 S1-19, п. 1): ответ по
    /// разметке — крайние ячейки сужением, середина двоичным поиском — тот же, что обход
    /// всех ячеек. Отсчёты 0…3 дают постоянные ячейки внутри блоков и выбросы кубики.
    #[test]
    fn lattice_marks_match_scan() {
        let mut state = 0x5119_0031u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };
        let mut checked = [0usize; 2];
        for round in 0..200 {
            let (outputs, cubic) = if round % 2 == 0 {
                (1, true)
            } else {
                (9, false)
            };
            let n = 2 + (next() % 40) as usize;
            let samples: Vec<u8> = (0..n * outputs).map(|_| (next() % 4) as u8).collect();
            let f = table(&samples, outputs, cubic);
            assert!(f.lattice());
            let Some(super::Marks::Lattice { unknown, blocks }) = f.marks(&mut { usize::MAX })
            else {
                panic!("разметка «решётки»");
            };
            let top = (n - 1) as f32;
            for _ in 0..200 {
                let pick = |r: u32| {
                    if r.is_multiple_of(3) {
                        (r / 3 % n as u32) as f32
                    } else {
                        (r % 10_000) as f32 / 10_000.0 * top
                    }
                };
                let (a, b) = (pick(next()), pick(next()));
                let (w0, w1) = (a.min(b), a.max(b));
                let want = scan(&f, w0, w1);
                assert_eq!(
                    f.lattice_between(unknown, blocks, w0, w1),
                    want,
                    "отсчёты {samples:?}, выходов {outputs}, {w0}…{w1}"
                );
                checked[usize::from(want)] += 1;
            }
        }
        assert!(checked.iter().all(|&c| c > 1000), "{checked:?}");
    }
}
