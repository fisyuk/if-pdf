//! Цвет шейдинга (бриф S1-19, Р5; `research/26` §4.1, §6.2–6.3, §6.8–6.9): функция по
//! параметру, ограничение пространством, перевод `ifpdf-color` и проверки деления.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::function::{Function, Tables};
use ifpdf_color::{Converter, Intent, Linearity, Painted, ShadeSpace};
use ifpdf_content::ColorSpace;

use super::Limits;
use crate::Error;

/// Функция шейдинга: одна на все компоненты или по одной на компоненту; у сеток 4–7 её
/// может не быть — цвет вершин в данных (§4.1 п. 1).
#[derive(Clone, Debug)]
pub(crate) enum Funcs {
    One(Arc<Function>),
    Many(Vec<Arc<Function>>),
    /// Без `/Function`: компоненты из данных, интерполяция по компонентам (§6.3).
    None,
}

impl Funcs {
    /// Вид решётки, который не готов (бриф S1-28, Р2): любая кубическая табличная
    /// (после правила `/Size` < 4) — ей нужен кеш полюсов gs (`research/26` §22.1 п. 8),
    /// его нет. Вид — по порядку: `/Encode` не по умолчанию, паттерн, больше 8 выходов,
    /// тип шейдинга `kind`. Ц9 (`Order 1`, больше 8 выходов) и Ф1 (два входа `Order 1`)
    /// готовы.
    pub(crate) fn not_ready(&self, kind: u8, pattern: bool) -> Option<&'static str> {
        let list: &[Arc<Function>] = match self {
            Funcs::One(f) => std::slice::from_ref(f),
            Funcs::Many(list) => list,
            Funcs::None => &[],
        };
        let t = list
            .iter()
            .fold(Tables::default(), |acc, f| acc.join(f.tables()));
        if !t.cubic {
            return None;
        }
        Some(if t.cubic_encode {
            "Order 3 with Encode"
        } else if pattern {
            "pattern with Order 3"
        } else if t.wide {
            "Ts9-3"
        } else {
            match kind {
                1 => "F3",
                2 | 3 => "Os3",
                _ => "C3",
            }
        })
    }

    /// Есть функция: исходно «монотонно» снято (§18.3: в начале М — «функции нет»).
    pub(crate) fn some(&self) -> bool {
        !matches!(self, Funcs::None)
    }

    /// Область первой функции по входу 0 (§11.2: у сеток `t` зажимается в неё).
    pub(crate) fn domain(&self) -> Option<(f32, f32)> {
        let f = match self {
            Funcs::One(f) => f,
            Funcs::Many(list) => list.first()?,
            Funcs::None => return None,
        };
        match f.domain() {
            [d0, d1, ..] => Some((*d0, *d1)),
            _ => None,
        }
    }
}

/// Цвет точки патча: параметр `t` (у типа 1 — пара `t`, `s`, §9) и компоненты после
/// ограничения пространством. Без функции `t` и `s` не действуют.
#[derive(Clone, Debug)]
pub(crate) struct Col {
    pub(crate) t: f32,
    /// Второй аргумент функции типа 1; у прочих — 0.
    pub(crate) s: f32,
    pub(crate) c: Vec<f32>,
}

impl Col {
    /// Цвет без параметра: компоненты как есть (без функции, `Background`).
    pub(crate) fn direct(c: Vec<f32>) -> Col {
        Col {
            t: f32::NAN,
            s: 0.0,
            c,
        }
    }
}

/// Сколько аргументов у функции шейдинга.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Args {
    /// Один `t` (типы 2–7 с функцией).
    One,
    /// Пара `(t, s)` — тип 1 (§9).
    Two,
    /// Функции нет (сетки 4–7): компоненты.
    None,
}

/// Предел записей кеша цвета устройства по `t` (запись — несколько чисел на пластину).
const CACHE: usize = 1 << 14;

/// Цвет шейдинга: перевод, проверки, кеш цвета устройства.
pub(crate) struct Colors<'a, 'd> {
    pub(crate) conv: &'a mut Converter<'d>,
    pub(crate) space: Arc<ColorSpace>,
    pub(crate) shade: ShadeSpace,
    pub(crate) funcs: Funcs,
    pub(crate) n: usize,
    /// Область компоненты после ограничения (§4.1 п. 1, §22.2 п. 1).
    pub(crate) ranges: Vec<(f32, f32)>,
    /// Область по стандарту (`Range` пространства): таблица Indexed; ограничение уже
    /// неё — `pdf.gs_limit` (бриф S1-28 Р4).
    pub(crate) standard: Vec<(f32, f32)>,
    /// Ограничение разошлось со стандартом: текст `pdf.gs_limit`.
    pub(crate) limited: Option<&'static str>,
    /// Последнее ограничение изменило значение (цвет вершины сетки, `mesh::vertex_col`).
    pub(crate) changed: bool,
    /// gs не ограничивает значение функции в вершине сетки: тип 5 и массив функций
    /// (`research/26` §22.2 п. 1; замер S1-28, `measurements.md` §9).
    pub(crate) free_vertices: bool,
    limit_text: &'static str,
    /// Ширина области цвета для нормировки, не меньше 1 (§6.2, §22.2 п. 1).
    pub(crate) domain: Vec<f64>,
    /// S = max(smoothness, 1/255) (§6.2).
    pub(crate) s: f64,
    pub(crate) intent: Intent,
    /// Сдвиг маски монотонности: бит 0 — u, бит 1 — v (§6.6 п. 2).
    pub(crate) mono_shift: u32,
    /// Наибольший уровень пластины устройства: 255 или 65535 (§6.9, §18.4).
    pub(crate) full_level: f64,
    /// Ошибка вычисления функции (вид для отказа Р8).
    pub(crate) fault: Option<&'static str>,
    /// Перевод цвета отказал (жалоба gs, неготовый вид, «ничего»).
    pub(crate) painted: Option<Painted>,
    pub(crate) error: Option<Error>,
    /// Аргументы функции.
    pub(crate) args: Args,
    cache: BTreeMap<Vec<u32>, Vec<i64>>,
    out: Vec<u16>,
    work: Vec<f32>,
}

impl<'a, 'd> Colors<'a, 'd> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        conv: &'a mut Converter<'d>,
        space: Arc<ColorSpace>,
        shade: ShadeSpace,
        funcs: Funcs,
        limits: Limits,
        s: f64,
        intent: Intent,
        planes: usize,
        mono_shift: u32,
        full_level: f64,
    ) -> Colors<'a, 'd> {
        let n = limits.clamp.len();
        let args = match &funcs {
            Funcs::None => Args::None,
            Funcs::One(f) if f.inputs() == 2 => Args::Two,
            Funcs::Many(list) if list.first().is_some_and(|f| f.inputs() == 2) => Args::Two,
            _ => Args::One,
        };
        let domain = limits
            .norm
            .iter()
            .map(|&(lo, hi)| f64::from(hi - lo).max(1.0))
            .collect();
        Colors {
            conv,
            space,
            shade,
            funcs,
            n,
            ranges: limits.clamp,
            standard: limits.standard,
            limited: None,
            changed: false,
            free_vertices: false,
            limit_text: limits.text,
            domain,
            s,
            intent,
            mono_shift,
            full_level,
            fault: None,
            painted: None,
            error: None,
            args,
            cache: BTreeMap::new(),
            out: vec![0; planes],
            work: Vec::new(),
        }
    }

    /// Остановиться: ошибка, отказ функции или перевода.
    pub(crate) fn stopped(&self) -> bool {
        self.error.is_some() || self.fault.is_some() || self.painted.is_some()
    }

    /// Цвет по параметру `t` (§4.1 п. 1): функция в `f32`, затем ограничение.
    pub(crate) fn at(&mut self, t: f32) -> Col {
        self.at2(t, 0.0)
    }

    /// Цвет по паре `(t, s)` (тип 1, §9) или по `t` (`s` не действует).
    pub(crate) fn at2(&mut self, t: f32, s: f32) -> Col {
        let mut c = vec![0f32; self.n];
        if self.stopped() {
            return Col { t, s, c };
        }
        let pair = [t, s];
        let args: &[f32] = if self.args == Args::Two {
            &pair
        } else {
            &pair[..1]
        };
        let result = match &self.funcs {
            Funcs::None => Ok(Ok(())),
            Funcs::One(f) => {
                let f = Arc::clone(f);
                self.conv.shading_eval(&f, args, &mut c)
            }
            Funcs::Many(list) => {
                let list = list.clone();
                let mut result = Ok(Ok(()));
                for (k, f) in list.iter().enumerate() {
                    self.work.clear();
                    self.work.push(0.0);
                    let mut one = [0f32];
                    match self.conv.shading_eval(f, args, &mut one) {
                        Ok(Ok(())) => {
                            if let Some(slot) = c.get_mut(k) {
                                *slot = one[0];
                            }
                        }
                        other => {
                            result = other;
                            break;
                        }
                    }
                }
                result
            }
        };
        match result {
            Ok(Ok(())) => {}
            Ok(Err(fault)) => self.fault = Some(fault.name()),
            Err(error) => self.error = Some(error.into()),
        }
        self.restrict(&mut c);
        Col { t, s, c }
    }

    /// Ограничение пространством (§4.1 п. 1, §22.2 п. 1): в область компоненты. Где она
    /// уже `Range` по стандарту и значение это заметило — `pdf.gs_limit` (бриф S1-28 Р4).
    pub(crate) fn restrict(&mut self, c: &mut [f32]) {
        let clamp = |x: f32, (lo, hi): (f32, f32)| {
            if x.is_nan() || x < lo {
                lo
            } else if x > hi {
                hi
            } else {
                x
            }
        };
        for ((v, &range), &standard) in c.iter_mut().zip(&self.ranges).zip(&self.standard) {
            let x = *v;
            *v = clamp(x, range);
            if x.is_nan() || *v != x {
                self.changed = true;
            }
            if self.limited.is_none() && !x.is_nan() && *v != clamp(x, standard) {
                self.limited = Some(self.limit_text);
            }
        }
    }

    /// Те же параметр и цвет (без функции — те же компоненты).
    fn same(&self, a: &Col, b: &Col) -> bool {
        match self.args {
            Args::One => a.t.to_bits() == b.t.to_bits(),
            Args::Two => a.t.to_bits() == b.t.to_bits() && a.s.to_bits() == b.s.to_bits(),
            Args::None => {
                a.c.len() == b.c.len()
                    && a.c
                        .iter()
                        .zip(&b.c)
                        .all(|(x, y)| x.to_bits() == y.to_bits())
            }
        }
    }

    /// Цвет в середине отрезка (§6.3): t = f32(t_a·0,5 + 0,5·t_b) в `f64` (у типа 1 —
    /// так же второй аргумент); без функции — компоненты так же в `f32`.
    pub(crate) fn mid(&mut self, a: &Col, b: &Col) -> Col {
        let half = |x: f32, y: f32| (f64::from(x) * 0.5 + 0.5 * f64::from(y)) as f32;
        match self.args {
            Args::None => {
                let c =
                    a.c.iter()
                        .zip(&b.c)
                        .map(|(&x, &y)| x * 0.5 + 0.5 * y)
                        .collect();
                Col { c, ..a.clone() }
            }
            args => {
                let t = half(a.t, b.t);
                let s = if args == Args::Two {
                    half(a.s, b.s)
                } else {
                    0.0
                };
                let mid = Col {
                    t,
                    s,
                    c: Vec::new(),
                };
                if self.same(&mid, a) {
                    return a.clone();
                }
                if self.same(&mid, b) {
                    return b.clone();
                }
                self.at2(t, s)
            }
        }
    }

    /// Разброс цвета (§6.2): max |a_k − b_k| / n_k.
    pub(crate) fn span(&self, a: &Col, b: &Col) -> f64 {
        a.c.iter()
            .zip(&b.c)
            .zip(&self.domain)
            .map(|((x, y), d)| f64::from((x - y).abs()) / d)
            .fold(0.0, f64::max)
    }

    /// Линейность функции на отрезке (§6.3): `Some(s)` — наибольшее отклонение, если
    /// оно не больше S; `None` — нелинейно.
    pub(crate) fn func_linear(&mut self, a: &Col, b: &Col) -> Option<f64> {
        // Только при `Function` (§6.3).
        if self.args == Args::None || self.same(a, b) {
            return Some(0.0);
        }
        let mut worst = 0f64;
        for q in [0.3f32, 0.7f32] {
            let p = 1.0 - q;
            // §6.3 [2026-11-29]: произведение с (1 − q) слито со сложением (§18.5); у типа
            // 1 так же второй аргумент.
            let t = a.t.mul_add(p, b.t * q);
            let s = if self.args == Args::Two {
                a.s.mul_add(p, b.s * q)
            } else {
                0.0
            };
            let c = self.at2(t, s);
            for (((&x, &y), &z), &d) in a.c.iter().zip(&b.c).zip(&c.c).zip(&self.domain) {
                let v = x.mul_add(p, y * q);
                let s = f64::from((v - z).abs()) / d;
                if s > self.s {
                    return None;
                }
                worst = worst.max(s);
            }
        }
        Some(worst)
    }

    /// Линейность отрезка (§6.9): функция, затем пространство с допуском S − s.
    pub(crate) fn linear(&mut self, a: &Col, b: &Col) -> bool {
        let Some(s) = self.func_linear(a, b) else {
            return false;
        };
        self.space_linear(&[a, b], s)
    }

    /// Линейность треугольника (§6.6 п. 7, §6.9).
    pub(crate) fn linear3(&mut self, a: &Col, b: &Col, c: &Col) -> bool {
        let mut worst = 0f64;
        for (x, y) in [(a, b), (b, c), (c, a)] {
            match self.func_linear(x, y) {
                Some(s) => worst = worst.max(s),
                None => return false,
            }
        }
        self.space_linear(&[a, b, c], worst)
    }

    fn space_linear(&mut self, cols: &[&Col], s: f64) -> bool {
        if self.shade.linearity() == Linearity::Always {
            return true;
        }
        let colors: Vec<&[f32]> = cols.iter().map(|c| c.c.as_slice()).collect();
        match self.conv.shade_linear(
            &mut self.shade,
            &self.space,
            &colors,
            self.s - s,
            self.intent,
            self.full_level,
        ) {
            Ok(linear) => linear,
            Err(error) => {
                self.error = Some(error.into());
                true
            }
        }
    }

    /// Маска немонотонности на отрезке (§6.8): бит 0 — u, бит 1 — v.
    pub(crate) fn monotonic(&mut self, a: &Col, b: &Col) -> u32 {
        // Без функции цвет монотонен всегда (§6.8). Вырожденный отрезок решает функция:
        // тип 4 немонотонен и на нём (§21.12 п. 5), прочие — монотонны.
        if self.args == Args::None {
            return 0;
        }
        // Тип 1 (§6.8): концы — `(t, s)` углов, по входам не упорядочиваются (функция
        // упорядочивает их сама); вход x — бит 0 (по u), y — бит 1 (по v), сдвига нет.
        let (lo, hi) = if self.args == Args::Two {
            ([a.t, a.s], [b.t, b.s])
        } else if a.t <= b.t {
            ([a.t, 0.0], [b.t, 0.0])
        } else {
            ([b.t, 0.0], [a.t, 0.0])
        };
        let width = if self.args == Args::Two { 2 } else { 1 };
        let (lo, hi) = (
            lo.get(..width).unwrap_or_default(),
            hi.get(..width).unwrap_or_default(),
        );
        // Разметка табличных функций — под общим на страницу пределом перевода цвета;
        // работа решётки с двумя входами — в `function_ops` до перебора (S1-28, Р7).
        // Массив функций (§6.8): по порядку, ответ — у первой немонотонной или ошибочной
        // (у функций с одним входом это то же, что ИЛИ масок; у типа 1 — нет).
        let conv = &mut *self.conv;
        let list: &[Arc<Function>] = match &self.funcs {
            Funcs::None => &[],
            Funcs::One(f) => std::slice::from_ref(f),
            Funcs::Many(list) => list,
        };
        let mut mask = 0;
        for f in list {
            if let Err(error) = conv.monotonic_ops(f, lo, hi) {
                self.error = Some(error.into());
                return 3;
            }
            mask = conv.monotonic(f, lo, hi).unwrap_or(3);
            if mask != 0 {
                break;
            }
        }
        if self.args == Args::Two {
            mask & 3
        } else if mask & 1 != 0 {
            1 << self.mono_shift
        } else {
            0
        }
    }

    /// Цвет устройства: c31 = c16 << 15 по пластинам (§4.1 п. 4).
    pub(crate) fn device(&mut self, col: &Col) -> Vec<i64> {
        // Ключ кеша — то, что задаёт цвет: параметр (пара у типа 1) или компоненты.
        let key: Vec<u32> = match self.args {
            Args::One if !col.t.is_nan() => vec![col.t.to_bits()],
            Args::Two if !col.t.is_nan() => vec![col.t.to_bits(), col.s.to_bits()],
            _ => std::iter::once(u32::MAX)
                .chain(col.c.iter().map(|v| v.to_bits()))
                .collect(),
        };
        if let Some(found) = self.cache.get(&key) {
            return found.clone();
        }
        let mut out = std::mem::take(&mut self.out);
        out.iter_mut().for_each(|v| *v = 0);
        if !self.stopped() {
            match self
                .conv
                .convert_shade(&self.space, &col.c, self.intent, &mut out)
            {
                Ok(Painted::Ink) => {}
                Ok(other) => self.painted = Some(other),
                Err(error) => self.error = Some(error.into()),
            }
        }
        let device: Vec<i64> = out.iter().map(|&v| i64::from(v) << 15).collect();
        self.out = out;
        if self.cache.len() >= CACHE {
            self.cache.clear();
        }
        self.cache.insert(key, device.clone());
        device
    }

    /// Сплошной цвет устройства (16 бит): c16 по пластинам.
    pub(crate) fn solid(&mut self, col: &Col) -> Vec<u16> {
        self.device(col)
            .iter()
            .map(|&c| (c >> 15).clamp(0, 65535) as u16)
            .collect()
    }
}
