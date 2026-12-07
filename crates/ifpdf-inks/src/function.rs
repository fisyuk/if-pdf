//! Функции замены у шейдингов (бриф S1-43, Р14): вид функции по записи файла (типы 0, 2,
//! 3, 4), «тождественно ноль» по виду, композиция функции шейдинга f и функции оттенка g
//! одной программой типа 4. Стыковки сводятся в один список кусков (вход каждого — цепочка
//! «обрезка по `/Domain`, `/Encode`» тех же чисел, что у вычислителя), кусок выбирается
//! сбалансированным деревом `ifelse`; вход на границе — правый кусок (§7.10.4, как
//! `ifpdf-color`). Глубина скобок больше 10 или число, которое не записать не длиннее 16
//! знаков, — путь выборки ([`Fail::Sample`]); программа больше 1 МБ (оценка до развёртки
//! или запись) или звеньев развёртки больше 2^20 — `pdf.limit` ([`Fail::Limit`]).
//!
//! Общий узел (одна функция частью многих стыковок) обходится один раз: «есть выборка»,
//! «тождественно ноль» и число выходов считаются при построении ([`Shape::stitch`]);
//! развёртка делит путь куска звеньями `Rc`, без копий, и тратит оценку длины программы
//! до записи (ревью безопасности шага 2.5, пп. 1 и 2).
use std::rc::Rc;

/// Вид функции по записи файла.
#[derive(Debug)]
pub(crate) enum Shape {
    Exp {
        domain: [f32; 2],
        range: Option<Vec<f32>>,
        c0: Vec<f32>,
        c1: Vec<f32>,
        n: f32,
    },
    Stitch {
        domain: [f32; 2],
        range: Option<Vec<f32>>,
        parts: Vec<Rc<Shape>>,
        bounds: Vec<f32>,
        encode: Vec<f32>,
        /// Сведения по частям — при построении, один раз на узел.
        facts: Facts,
    },
    Calc {
        domain: Vec<f32>,
        range: Vec<f32>,
        /// Лексемы между внешними скобками.
        body: Vec<Vec<u8>>,
    },
    /// Тип 0: только домен (ревью диффа посадки 2, Б-С3).
    Sampled { domain: [f32; 2] },
}

/// Сведения стыковки по частям, посчитанные при построении (части — уже построенные узлы,
/// их сведения готовы): обход общего узла не повторяется.
#[derive(Debug)]
pub(crate) struct Facts {
    sampled: bool,
    /// «Тождественно ноль» выходов `0..OUTPUTS`.
    zeros: Vec<Zero>,
    /// Выходов у первой части; `None` — не известно (табличная).
    outputs: Option<usize>,
}

/// Выходов функции не больше (как у вычислителя `ifpdf-color`, `MAX_DIMENSION`).
pub(crate) const OUTPUTS: usize = 64;

/// Канал тождественно нулевой: да, нет, недоказуемо (тип 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Zero {
    Yes,
    No,
    Unknown,
}

impl Zero {
    /// Оба нулевые (смешение, композиция частей).
    pub(crate) fn and(self, other: Zero) -> Zero {
        match (self, other) {
            (Zero::No, _) | (_, Zero::No) => Zero::No,
            (Zero::Unknown, _) | (_, Zero::Unknown) => Zero::Unknown,
            _ => Zero::Yes,
        }
    }
}

fn permits_zero(range: Option<&Vec<f32>>, j: usize) -> bool {
    match range {
        Some(range) => match (range.get(2 * j), range.get(2 * j + 1)) {
            (Some(lo), Some(hi)) => *lo <= 0.0 && 0.0 <= *hi,
            _ => true,
        },
        None => true,
    }
}

impl Shape {
    /// Выход `j` тождественно нулевой — по виду (Р14): тип 2 — `C0`, `C1`; тип 3 — у всех
    /// частей; тип 4 — недоказуемо; тип 0 — путь выборки, решает таблица выхода.
    pub(crate) fn zero(&self, j: usize) -> Zero {
        match self {
            Shape::Exp { range, c0, c1, .. } => {
                let zero = c0.get(j).copied().unwrap_or(0.0) == 0.0
                    && c1.get(j).copied().unwrap_or(0.0) == 0.0
                    && permits_zero(range.as_ref(), j);
                if zero { Zero::Yes } else { Zero::No }
            }
            // Выход сверх `OUTPUTS` — «нет»: ошибиться можно только в сторону «оставить канал».
            Shape::Stitch { facts, .. } => facts.zeros.get(j).copied().unwrap_or(Zero::No),
            Shape::Calc { .. } => Zero::Unknown,
            Shape::Sampled { .. } => Zero::No,
        }
    }

    pub(crate) fn domain(&self) -> [f32; 2] {
        match self {
            Shape::Exp { domain, .. } | Shape::Stitch { domain, .. } => *domain,
            Shape::Calc { domain, .. } => [
                domain.first().copied().unwrap_or(0.0),
                domain.get(1).copied().unwrap_or(1.0),
            ],
            Shape::Sampled { domain } => *domain,
        }
    }

    /// Есть табличная функция (путь выборки).
    pub(crate) fn sampled(&self) -> bool {
        match self {
            Shape::Sampled { .. } => true,
            Shape::Stitch { facts, .. } => facts.sampled,
            _ => false,
        }
    }

    /// Число выходов по записи; `None` — табличная (решает вычислитель).
    pub(crate) fn outputs(&self) -> Option<usize> {
        match self {
            Shape::Exp { c0, .. } => Some(c0.len()),
            Shape::Stitch { facts, .. } => facts.outputs,
            Shape::Calc { range, .. } => Some(range.len() / 2),
            Shape::Sampled { .. } => None,
        }
    }

    /// Стыковка: сведения по частям — один раз, части уже построены (у каждой свои
    /// сведения готовы), так что общий узел не обходится заново.
    pub(crate) fn stitch(
        domain: [f32; 2],
        range: Option<Vec<f32>>,
        parts: Vec<Rc<Shape>>,
        bounds: Vec<f32>,
        encode: Vec<f32>,
    ) -> Shape {
        let zeros = (0..OUTPUTS)
            .map(|j| {
                let mut all = Zero::Yes;
                for part in &parts {
                    all = all.and(part.zero(j));
                    if all == Zero::No {
                        return Zero::No;
                    }
                }
                if permits_zero(range.as_ref(), j) {
                    all
                } else {
                    Zero::No
                }
            })
            .collect();
        let facts = Facts {
            sampled: parts.iter().any(|p| p.sampled()),
            zeros,
            outputs: parts.first().and_then(|p| p.outputs()),
        };
        Shape::Stitch {
            domain,
            range,
            parts,
            bounds,
            encode,
            facts,
        }
    }
}

/// Лексемы программы типа 4: скобки, прочее — до разделителя; комментарии `%` — мимо.
pub(crate) fn tokens(program: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut current = Vec::new();
    let mut comment = false;
    for &byte in program {
        if comment {
            comment = !matches!(byte, b'\n' | b'\r');
            continue;
        }
        let space = matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'\0');
        if space || matches!(byte, b'{' | b'}' | b'%') {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            if matches!(byte, b'{' | b'}') {
                out.push(vec![byte]);
            }
            comment = byte == b'%';
        } else {
            current.push(byte);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Почему композиция не записана.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fail {
    /// Путь выборки: тип 0, глубина скобок больше 10, число не записать.
    Sample,
    /// `pdf.limit`: причина — программа больше 1 МБ (запись или оценка до развёртки),
    /// звеньев развёртки больше 2^20.
    Limit(&'static str),
}

/// Предел глубины скобок gs 10.08.0 (FACTS, повторное ревью С3).
pub(crate) const DEPTH: usize = 10;
/// Предел длины программы (Р15).
pub(crate) const PROGRAM: usize = 1 << 20;
/// Звеньев развёртки стыковки (Р15): память пути — звено на часть, без копий.
const LINKS: usize = 1 << 20;
/// Нижняя оценка записи одного уровня пути куска, байт: обрезка по `/Domain` — 16 лексем
/// `dup a lt { pop a } if dup b gt { pop b } if`, не короче 43 байт, и `/Encode`.
const LEVEL_BYTES: usize = 40;

/// Запись программы: лексемы через пробел, глубина скобок, предел длины.
#[derive(Default)]
pub(crate) struct Writer {
    pub(crate) out: Vec<u8>,
    level: usize,
    pub(crate) depth: usize,
}

impl Writer {
    pub(crate) fn tok(&mut self, token: &[u8]) -> Result<(), Fail> {
        if !self.out.is_empty() {
            self.out.push(b' ');
        }
        self.out.extend_from_slice(token);
        if self.out.len() > PROGRAM {
            return Err(Fail::Limit(WRITTEN));
        }
        Ok(())
    }

    pub(crate) fn open(&mut self) -> Result<(), Fail> {
        self.level += 1;
        self.depth = self.depth.max(self.level);
        self.tok(b"{")
    }

    pub(crate) fn close(&mut self) -> Result<(), Fail> {
        self.level = self.level.saturating_sub(1);
        self.tok(b"}")
    }

    pub(crate) fn num(&mut self, value: f32) -> Result<(), Fail> {
        let text = number(value).ok_or(Fail::Sample)?;
        self.tok(text.as_bytes())
    }

    fn int(&mut self, value: usize) -> Result<(), Fail> {
        self.tok(value.to_string().as_bytes())
    }

    /// Значение на вершине — в [lo, hi].
    fn clip(&mut self, lo: f32, hi: f32) -> Result<(), Fail> {
        for (bound, op) in [(lo, b"lt"), (hi, b"gt")] {
            self.tok(b"dup")?;
            self.num(bound)?;
            self.tok(op)?;
            self.open()?;
            self.tok(b"pop")?;
            self.num(bound)?;
            self.close()?;
            self.tok(b"if")?;
        }
        Ok(())
    }

    /// Верхние `pairs.len() / 2` значений — каждое в свою пару (по порядку снизу).
    fn clip_all(&mut self, pairs: &[f32]) -> Result<(), Fail> {
        let count = pairs.len() / 2;
        for pair in pairs.chunks(2).take(count) {
            if count > 1 {
                self.int(count)?;
                self.tok(b"-1")?;
                self.tok(b"roll")?;
            }
            if let [lo, hi] = pair {
                self.clip(*lo, *hi)?;
            }
        }
        Ok(())
    }

    /// Убрать значение на глубине `depth` от вершины.
    fn remove(&mut self, depth: usize) -> Result<(), Fail> {
        if depth > 0 {
            self.int(depth + 1)?;
            self.tok(b"-1")?;
            self.tok(b"roll")?;
        }
        self.tok(b"pop")
    }
}

/// Число программы: целое (|v| < 2^31) — без точки, прочее — кратчайшая запись f32 или
/// фиксированная точка; не длиннее 16 знаков (FACTS 443, повторное ревью М1), иначе `None`.
pub(crate) fn number(value: f32) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let text = if value.fract() == 0.0 && value.abs() < 2_147_483_647.0 {
        (value as i64).to_string()
    } else {
        let short = format!("{value}");
        let short = if short.contains('.') {
            short
        } else {
            format!("{short}.0")
        };
        if short.len() <= 16 {
            short
        } else {
            let whole =
                (value.trunc() as i64).to_string().len() + usize::from(value < 0.0 && value > -1.0);
            let decimals = 16usize.checked_sub(whole + 1)?;
            let fixed = format!("{value:.decimals$}");
            let fixed = fixed.trim_end_matches('0');
            if fixed.ends_with('.') {
                format!("{fixed}0")
            } else {
                fixed.to_string()
            }
        }
    };
    (text.len() <= 16).then_some(text)
}

/// Функция шейдинга f: одна (n выходов), массив n функций 1 → 1, нет (сетка без
/// `/Function`: значение t — вход g).
pub(crate) enum FSpec {
    Single(Rc<Shape>),
    Array(Vec<Rc<Shape>>),
    Identity,
}

impl FSpec {
    pub(crate) fn sampled(&self) -> bool {
        match self {
            FSpec::Single(shape) => shape.sampled(),
            FSpec::Array(list) => list.iter().any(|s| s.sampled()),
            FSpec::Identity => false,
        }
    }
}

/// Функция оттенка g: Separation/DeviceN — одна; NChannel — смешение Р9.
pub(crate) enum GSpec {
    Tint(Rc<Shape>),
    Mix(Vec<MixPart>),
}

pub(crate) enum MixPart {
    Process(usize),
    Spot(Rc<Shape>),
    Skip,
}

impl GSpec {
    /// Канал k (0..4 у CMYK) тождественно нулевой — по разбору, для следа перевода
    /// ([`crate::convert`], `trace_of`): процессная часть смешения — компонента входа, не нуль.
    pub(crate) fn zero(&self, k: usize) -> Zero {
        match self {
            GSpec::Tint(g) => g.zero(k),
            GSpec::Mix(parts) => {
                let mut all = Zero::Yes;
                for part in parts {
                    let part = match part {
                        MixPart::Process(kk) if *kk == k => Zero::No,
                        MixPart::Spot(g) => g.zero(k),
                        _ => Zero::Yes,
                    };
                    all = all.and(part);
                }
                all
            }
        }
    }

    pub(crate) fn sampled(&self) -> bool {
        match self {
            GSpec::Tint(g) => g.sampled(),
            GSpec::Mix(parts) => parts
                .iter()
                .any(|p| matches!(p, MixPart::Spot(g) if g.sampled())),
        }
    }
}

/// Звено пути куска: стыковка (её `/Range`), обрезка по её `/Domain` и `/Encode` выбранной
/// части; `up` — внешнее звено. Звенья общие у кусков: путь не копируется на кусок.
struct Link {
    up: Option<Rc<Link>>,
    stitch: Rc<Shape>,
    clip: (f32, f32),
    /// `b0 b1 e0 e1`.
    encode: [f32; 4],
    levels: usize,
}

/// Кусок стыковки: начало по входу x, путь (внутреннее звено), лист.
struct Piece {
    start: f64,
    link: Option<Rc<Link>>,
    leaf: Rc<Shape>,
}

/// Развёртка: куски, остаток оценки программы, число звеньев.
struct Flat {
    pieces: Vec<Piece>,
    /// Остаток оценки длины программы, байт: кусок пишет свой путь целиком, уровень пути —
    /// не меньше `LEVEL_BYTES`.
    left: usize,
    links: usize,
}

/// Причина `pdf.limit` при записи.
const WRITTEN: &str = "type 4 composition program exceeds 1 MB";
/// Причина `pdf.limit` по оценке до развёртки.
const ESTIMATED: &str =
    "the estimate of the type 4 composition program before expansion exceeds 1 MB";

/// x' = clamp(a + b·x, lo, hi) — вход текущего уровня как функция x.
#[derive(Clone, Copy)]
struct Map {
    a: f64,
    b: f64,
    lo: f64,
    hi: f64,
}

impl Map {
    fn at(&self, x: f64) -> f64 {
        (self.a + self.b * x).clamp(self.lo, self.hi)
    }
}

/// Куски стыковки `shape` на [lo, hi) по x.
fn flatten(
    shape: &Rc<Shape>,
    span: (f64, f64),
    map: Map,
    link: Option<&Rc<Link>>,
    flat: &mut Flat,
) -> Result<(), Fail> {
    let Shape::Stitch {
        domain: [d0, d1],
        parts,
        bounds,
        encode,
        ..
    } = &**shape
    else {
        let levels = link.map_or(0, |l| l.levels);
        let cost = levels.saturating_mul(LEVEL_BYTES);
        if cost > flat.left {
            return Err(Fail::Limit(ESTIMATED));
        }
        flat.left -= cost;
        flat.pieces.push(Piece {
            start: span.0,
            link: link.cloned(),
            leaf: Rc::clone(shape),
        });
        return Ok(());
    };
    let (d0, d1) = (f64::from(*d0), f64::from(*d1));
    // Вход после обрезки по `/Domain`.
    let (mut lo, mut hi) = (map.lo.max(d0), map.hi.min(d1));
    if lo > hi {
        let v = if map.hi < d0 { d0 } else { d1 };
        lo = v;
        hi = v;
    }
    let clipped = Map { lo, hi, ..map };
    let k = parts.len();
    if k == 0 {
        // Построение отказывает раньше (`inks.malformed`); здесь — без кусков.
        return Ok(());
    }
    let bound = |j: usize| -> f64 {
        if j == 0 {
            d0
        } else if j >= k {
            d1
        } else {
            bounds.get(j - 1).map_or(d1, |b| f64::from(*b))
        }
    };
    // Перебор частей — работа развёртки (ревью диффа посадки 2, Б-С2): все k частей
    // в счёт звеньев до цикла; звенья рекурсии — в нём же (их не больше k).
    flat.links = flat.links.saturating_add(k);
    if flat.links > LINKS {
        return Err(Fail::Limit(
            "more than 2^20 links of the stitching expansion",
        ));
    }
    // Куски по x: (начало, конец, номер части).
    let mut list: Vec<(f64, f64, usize)> = Vec::new();
    if clipped.b == 0.0 || lo == hi {
        let v = clipped.at(0.0);
        let j = (1..k).find(|&j| v < bound(j)).map_or(k - 1, |j| j - 1);
        list.push((span.0, span.1, j));
    } else {
        let pre = |c: f64| -> f64 {
            if c <= lo {
                if clipped.b > 0.0 {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                }
            } else if c > hi {
                if clipped.b > 0.0 {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }
            } else {
                (c - clipped.a) / clipped.b
            }
        };
        for j in 0..k {
            let from = if j == 0 {
                f64::NEG_INFINITY
            } else {
                pre(bound(j))
            };
            let to = if j + 1 == k {
                f64::INFINITY
            } else {
                pre(bound(j + 1))
            };
            let (from, to) = if clipped.b > 0.0 {
                (from, to)
            } else {
                (to, from)
            };
            let (from, to) = (from.max(span.0), to.min(span.1));
            // Пустой кусок в конце — только у конечного конца (ревью диффа посадки 2, Б-М2:
            // кусок (+∞, +∞) уводил функцию в выборку).
            if from < to
                || (from == to
                    && to == span.1
                    && span.1.is_finite()
                    && j + 1 == k
                    && clipped.b > 0.0)
            {
                list.push((from, to, j));
            }
        }
        if clipped.b < 0.0 {
            list.reverse();
        }
    }
    for (from, to, j) in list {
        let (b0, b1) = (bound(j), bound(j + 1));
        let e0 = f64::from(encode.get(2 * j).copied().unwrap_or(0.0));
        let e1 = f64::from(encode.get(2 * j + 1).copied().unwrap_or(0.0));
        let child = if b1 == b0 {
            Map {
                a: e0,
                b: 0.0,
                lo: e0,
                hi: e0,
            }
        } else {
            let s = (e1 - e0) / (b1 - b0);
            let (p, q) = (e0 + (lo - b0) * s, e0 + (hi - b0) * s);
            Map {
                a: e0 + (clipped.a - b0) * s,
                b: clipped.b * s,
                lo: p.min(q),
                hi: p.max(q),
            }
        };
        let Some(part) = parts.get(j) else {
            continue;
        };
        let next = Rc::new(Link {
            up: link.cloned(),
            stitch: Rc::clone(shape),
            clip: (d0 as f32, d1 as f32),
            encode: [b0 as f32, b1 as f32, e0 as f32, e1 as f32],
            levels: link.map_or(0, |l| l.levels) + 1,
        });
        flatten(part, (from, to), child, Some(&next), flat)?;
    }
    Ok(())
}

/// Лист (тип 2 или 4): входы на вершине, выходы вместо них.
fn leaf(w: &mut Writer, shape: &Rc<Shape>) -> Result<(), Fail> {
    match &**shape {
        Shape::Exp {
            domain,
            range,
            c0,
            c1,
            n,
        } => {
            w.clip(domain[0], domain[1])?;
            if *n != 1.0 {
                w.num(*n)?;
                w.tok(b"exp")?;
            }
            let m = c0.len();
            for j in 0..m {
                if m > 1 {
                    if j == 0 {
                        w.tok(b"dup")?;
                    } else {
                        w.int(j)?;
                        w.tok(b"index")?;
                    }
                }
                let a = c0.get(j).copied().unwrap_or(0.0);
                let d = c1.get(j).copied().unwrap_or(0.0) - a;
                if d == 0.0 {
                    w.tok(b"pop")?;
                    w.num(a)?;
                } else {
                    w.num(d)?;
                    w.tok(b"mul")?;
                    w.num(a)?;
                    w.tok(b"add")?;
                }
                if let Some(range) = range
                    && let (Some(lo), Some(hi)) = (range.get(2 * j), range.get(2 * j + 1))
                {
                    w.clip(*lo, *hi)?;
                }
            }
            if m > 1 {
                w.remove(m)?;
            }
            Ok(())
        }
        Shape::Calc {
            domain,
            range,
            body,
        } => {
            w.clip_all(domain)?;
            for token in body {
                match token.as_slice() {
                    b"{" => w.open()?,
                    b"}" => w.close()?,
                    other => w.tok(other)?,
                }
            }
            w.clip_all(range)
        }
        Shape::Stitch { .. } => one(w, shape),
        Shape::Sampled { .. } => Err(Fail::Sample),
    }
}

/// Функция с одним входом: стыковка — список кусков и дерево `ifelse`, прочее — лист.
/// Оценка развёртки — остаток предела программы после уже записанного.
fn one(w: &mut Writer, shape: &Rc<Shape>) -> Result<(), Fail> {
    let Shape::Stitch { .. } = &**shape else {
        return leaf(w, shape);
    };
    let all = Map {
        a: 0.0,
        b: 1.0,
        lo: f64::NEG_INFINITY,
        hi: f64::INFINITY,
    };
    let mut flat = Flat {
        pieces: Vec::new(),
        left: PROGRAM.saturating_sub(w.out.len()),
        links: 0,
    };
    flatten(
        shape,
        (f64::NEG_INFINITY, f64::INFINITY),
        all,
        None,
        &mut flat,
    )?;
    tree(w, &flat.pieces)
}

fn tree(w: &mut Writer, pieces: &[Piece]) -> Result<(), Fail> {
    match pieces {
        [] => Err(Fail::Sample),
        [piece] => {
            // Путь — от внутреннего звена к внешнему; шаги пишутся внешними первыми.
            let mut path: Vec<&Link> = Vec::new();
            let mut at = piece.link.as_deref();
            while let Some(link) = at {
                path.push(link);
                at = link.up.as_deref();
            }
            for link in path.iter().rev() {
                w.clip(link.clip.0, link.clip.1)?;
                let [b0, b1, e0, e1] = link.encode;
                if b1 == b0 {
                    w.tok(b"pop")?;
                    w.num(e0)?;
                } else {
                    w.num(b0)?;
                    w.tok(b"sub")?;
                    w.num(e1 - e0)?;
                    w.tok(b"mul")?;
                    w.num(b1 - b0)?;
                    w.tok(b"div")?;
                    w.num(e0)?;
                    w.tok(b"add")?;
                }
            }
            leaf(w, &piece.leaf)?;
            // `/Range` стыковок — внутренние первыми.
            for link in &path {
                if let Shape::Stitch {
                    range: Some(range), ..
                } = &*link.stitch
                {
                    w.clip_all(range)?;
                }
            }
            Ok(())
        }
        _ => {
            let mid = pieces.len() / 2;
            let (left, right) = pieces.split_at(mid);
            let start = right.first().map_or(0.0, |p| p.start);
            w.tok(b"dup")?;
            w.num(start as f32)?;
            w.tok(b"lt")?;
            w.open()?;
            tree(w, left)?;
            w.close()?;
            w.open()?;
            tree(w, right)?;
            w.close()?;
            w.tok(b"ifelse")
        }
    }
}

/// Тело композиции (без внешних скобок): t обрезан по `domain`, f, g. Выход — компоненты
/// запасного (у NChannel — C, M, Y, K).
pub(crate) fn compose(f: &FSpec, g: &GSpec, domain: [f32; 2]) -> Result<Writer, Fail> {
    if f.sampled() || g.sampled() {
        return Err(Fail::Sample);
    }
    // Внешние скобки — уровень 1 (их пишет `finish`).
    let mut w = Writer {
        level: 1,
        depth: 1,
        ..Writer::default()
    };
    w.clip(domain[0], domain[1])?;
    match f {
        FSpec::Single(shape) => one(&mut w, shape)?,
        FSpec::Array(list) => {
            let n = list.len();
            for (j, shape) in list.iter().enumerate() {
                if j == 0 {
                    w.tok(b"dup")?;
                } else {
                    w.int(j)?;
                    w.tok(b"index")?;
                }
                one(&mut w, shape)?;
            }
            w.remove(n)?;
        }
        FSpec::Identity => {}
    }
    match g {
        GSpec::Tint(shape) => match &**shape {
            Shape::Calc { .. } => leaf(&mut w, shape)?,
            _ => one(&mut w, shape)?,
        },
        GSpec::Mix(parts) => mix(&mut w, parts)?,
    }
    if w.depth > DEPTH {
        return Err(Fail::Sample);
    }
    Ok(w)
}

/// Смешение Р9 по компонентам: c_k = 1 − Π(1 − вклад), вклады обрезаны по [0, 1].
fn mix(w: &mut Writer, parts: &[MixPart]) -> Result<(), Fail> {
    let n = parts.len();
    for k in 0..4 {
        w.tok(b"1")?;
        for (i, part) in parts.iter().enumerate() {
            let at = (n - 1 - i) + 1 + k;
            match part {
                MixPart::Process(kk) if *kk == k => {
                    w.int(at)?;
                    w.tok(b"index")?;
                }
                MixPart::Spot(g) => {
                    w.int(at)?;
                    w.tok(b"index")?;
                    one(w, g)?;
                    if k != 0 {
                        w.tok(b"4")?;
                        w.int(4 - k)?;
                        w.tok(b"roll")?;
                    }
                    for _ in 0..3 {
                        w.tok(b"pop")?;
                    }
                }
                _ => continue,
            }
            w.clip(0.0, 1.0)?;
            for token in [&b"1"[..], b"exch", b"sub", b"mul"] {
                w.tok(token)?;
            }
        }
        for token in [&b"1"[..], b"exch", b"sub"] {
            w.tok(token)?;
        }
    }
    w.int(n + 4)?;
    w.tok(b"4")?;
    w.tok(b"roll")?;
    for _ in 0..n {
        w.tok(b"pop")?;
    }
    Ok(())
}

/// Программа целиком: `{ тело [проекция на каналы маски] }`; маска `None` — все выходы.
pub(crate) fn finish(body: &Writer, mask: Option<u8>) -> Result<Vec<u8>, Fail> {
    let mut w = Writer::default();
    w.tok(b"{")?;
    w.out.push(b' ');
    w.out.extend_from_slice(&body.out);
    if let Some(mask) = mask {
        for k in (0..4).rev() {
            if mask & (1 << k) == 0 {
                let above = (k + 1..4).filter(|j| mask & (1 << j) != 0).count();
                w.remove(above)?;
            }
        }
    }
    w.tok(b"}")?;
    if w.out.len() > PROGRAM {
        return Err(Fail::Limit(WRITTEN));
    }
    Ok(w.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_fit_sixteen() {
        assert_eq!(number(0.5).as_deref(), Some("0.5"));
        assert_eq!(number(-3.0).as_deref(), Some("-3"));
        assert_eq!(number(3e9).as_deref(), Some("3000000000.0"));
        let tiny = number(1.234_567_8e-10).expect("запись");
        assert!(tiny.len() <= 16 && tiny.contains('.'), "{tiny}");
        assert_eq!(number(f32::NAN), None);
        assert_eq!(number(1e20), None);
    }

    #[test]
    fn tokens_skip_comments() {
        let list = tokens(b"{ 1 add % comment {\n dup{pop}if }");
        let text: Vec<&[u8]> = list.iter().map(Vec::as_slice).collect();
        assert_eq!(
            text,
            vec![
                &b"{"[..],
                b"1",
                b"add",
                b"dup",
                b"{",
                b"pop",
                b"}",
                b"if",
                b"}"
            ]
        );
    }
}
