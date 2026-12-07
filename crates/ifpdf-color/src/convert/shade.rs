//! Шейдинги (бриф S1-19, Р5; `docs/research/26_gs_shading_rules.md`): функция шейдинга
//! тем же разбором и счётом работы, что у перевода цвета, и линейность пространства на
//! отрезке и в треугольнике (§6.9). Поведение S1-15 не меняется.

use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_model::Value;

use super::{
    Converter, GrayWay, Input, Leaf, Prepared, Way, device_direct, leaf_from, mask_model,
    same_space,
};
use crate::Error;
use crate::Target;
use crate::function::{Broken, Fault, Function};
use crate::quant::{self, Intent};

/// Проверка §6.9 ICC: середина в 16 битах, её концы, вид (0 — отрезок, 1 — точка
/// треугольника).
type Check = ([u16; 4], Vec<[u16; 4]>, u8);

/// How to check the linearity of a shading space (`research/26` §6.9).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Linearity {
    /// 'Always linear': the ICC link is the identity, or colourants directly, without an alternate.
    Always,
    /// Through the same link (or the gray curve) as the vertex colour, in 16 bits (including Lab
    /// and ICC with `Range` outside [0, 1], §22.2 item 2).
    Icc,
    /// Separation and DeviceN through the alternate: in plate levels 0…255.
    Alternate,
}

/// The prepared shading space for the §6.9 checks.
pub struct ShadeSpace {
    prepared: Prepared,
    linearity: Linearity,
}

impl ShadeSpace {
    pub fn linearity(&self) -> Linearity {
        self.linearity
    }

    /// The link input is a profile on Lab (`research/26` §22.2 item 1: the component ranges are [0,
    /// 100], [−128, 127], [−128, 127], the dictionary `Range` does not apply).
    pub fn lab_profile(&self) -> bool {
        matches!(&self.prepared, Prepared::Leaf(leaf) if matches!(leaf.input, Input::LabProfile))
    }
}

/// X = T(f32(v·65535)) (`research/26` §22.2 п. 2): произведение в f32, усечение к нулю
/// в 32-битное целое со знаком, за ±2³¹ — насыщение (NaN — 0). Вход связи — lo(X).
fn wide(v: f32) -> i32 {
    (v * 65535.0) as i32
}

/// lo(n) — младшие 16 бит (n mod 65536 в дополнительном коде, §22.2 п. 2).
fn lo(x: i32) -> u16 {
    x as u16
}

/// Середина двух X (§22.2 п. 2): сумма 32-битных X по модулю 2³², сдвиг беззнаковый.
fn half(a: i32, b: i32) -> i32 {
    ((a as u32).wrapping_add(b as u32) >> 1) as i32
}

/// Порог M = T(max(1, f32(65535·S′))) (§22.2 п. 2): сравнение без отбрасывания старших
/// бит, при S′ > 1 больше 65535.
fn threshold(tolerance: f64) -> i64 {
    i64::from(((65535.0 * tolerance) as f32).max(1.0) as i32)
}

/// Проверки §6.9 по X вершин (§22.2 п. 2): у отрезка — середина; у треугольника — три
/// середины сторон и точка lo(half(X0, half(X1, X2))).
fn checks(xs: &[[i32; 4]]) -> Vec<Check> {
    let src = |x: &[i32; 4]| x.map(lo);
    let mid = |a: &[i32; 4], b: &[i32; 4]| -> [i32; 4] {
        let mut out = [0i32; 4];
        for ((slot, x), y) in out.iter_mut().zip(a).zip(b) {
            *slot = half(*x, *y);
        }
        out
    };
    match xs {
        [x0, x1] => vec![(src(&mid(x0, x1)), vec![src(x0), src(x1)], 0)],
        [x0, x1, x2] => {
            let x12 = mid(x1, x2);
            vec![
                (src(&mid(x0, x1)), vec![src(x0), src(x1)], 0),
                (src(&mid(x0, x2)), vec![src(x0), src(x2)], 0),
                (src(&x12), vec![src(x1), src(x2)], 0),
                (src(&mid(x0, &x12)), vec![src(x0), src(x1), src(x2)], 1),
            ]
        }
        _ => Vec::new(),
    }
}

fn leaf_linearity(leaf: &Leaf) -> Linearity {
    match &leaf.way {
        Way::Identity => Linearity::Always,
        _ => Linearity::Icc,
    }
}

fn prepared_linearity(prepared: &Prepared) -> Linearity {
    match prepared {
        Prepared::Leaf(leaf) => leaf_linearity(leaf),
        Prepared::Alternate(_) => Linearity::Alternate,
        // NChannel с краской, которой нет на устройстве (бриф S1-43, Р9, Р10): смешение по
        // компонентам нелинейно — проверка в уровнях пластин, как у запасного.
        Prepared::Direct(direct) if direct.mix.is_some() => Linearity::Alternate,
        Prepared::Indexed(indexed) => prepared_linearity(&indexed.base),
        Prepared::Nothing
        | Prepared::All
        | Prepared::Dropped
        | Prepared::Direct(_)
        | Prepared::Refused { .. }
        | Prepared::Unready(_) => Linearity::Always,
    }
}

/// Линейность под группой со своим пространством (`research/27` §18.2): тождество — только
/// когда профиль источника равен профилю группы (DeviceCMYK и DeviceGray в группе RGB,
/// DeviceCMYK в группе Gray проверяются связью); иначе — проверка, как у ICC.
fn group_linearity(
    prepared: &Prepared,
    group: &crate::GroupSpace,
    profiles: &crate::Profiles,
) -> Linearity {
    match prepared {
        Prepared::Leaf(leaf) => {
            if same_space(&leaf_from(leaf), group) || device_direct(leaf, group, profiles) {
                return Linearity::Always;
            }
            // Lab и ICC с `Range` вне [0, 1] — та же проверка по 32-битным X (S1-28 Р4).
            Linearity::Icc
        }
        Prepared::Indexed(indexed) => group_linearity(&indexed.base, group, profiles),
        _ => prepared_linearity(prepared),
    }
}

/// Линейность в мягкой маске (`research/27` §18.3 пп. 1–4): цель — служебный серый маски,
/// источник — служебный профиль по модели листа (ICCBased — по числу компонент). Серый —
/// тождество («линейно всегда»); RGB и CMYK — проверка связью в серый маски по одному
/// каналу; Lab и ICC с `Range` вне [0, 1] — та же проверка связью по 32-битным X (S1-28
/// Р4, §22.2 п. 2). Separation и DeviceN в маске — всегда через запасное (`prepare`),
/// проверка — в уровнях серого маски.
fn mask_linearity(prepared: &Prepared) -> Linearity {
    match prepared {
        Prepared::Leaf(leaf) => match mask_model(&leaf_from(leaf)) {
            crate::link::Model::Gray => Linearity::Always,
            _ => Linearity::Icc,
        },
        Prepared::Indexed(indexed) => mask_linearity(&indexed.base),
        _ => prepared_linearity(prepared),
    }
}

impl Converter<'_> {
    /// A shading function (`/Function` of the dictionary or an element of the array): the same
    /// parse and cache as for the colour conversion functions (quirks go to warnings).
    pub fn shading_function(
        &mut self,
        value: &Value,
    ) -> Result<Result<Arc<Function>, Broken>, Error> {
        self.function(&ifpdf_content::Src::Value(value.clone()))
    }

    /// Evaluation of a shading function with the `function_ops` count (the limit is an error) and
    /// warnings about quirks; an evaluation error is `Ok(Err)`.
    pub fn shading_eval(
        &mut self,
        function: &Function,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<Result<(), Fault>, Error> {
        self.eval_function(function, input, output)
    }

    /// The shading space for the §6.9 checks; under a group with its own space, by the group
    /// profile (`research/27` §18.2).
    pub fn shade_space(&mut self, space: &ColorSpace) -> Result<ShadeSpace, Error> {
        let before = self.enter();
        let result = self.shade_space_set(space);
        self.leave(before);
        result
    }

    fn shade_space_set(&mut self, space: &ColorSpace) -> Result<ShadeSpace, Error> {
        let prepared = self.prepare(space)?;
        let linearity = match &self.target {
            Target::Process(group) if !group.is_plates() => {
                group_linearity(&prepared, group, &self.profiles)
            }
            Target::MaskGray => mask_linearity(&prepared),
            _ => prepared_linearity(&prepared),
        };
        Ok(ShadeSpace {
            prepared,
            linearity,
        })
    }

    /// The output of the ICC leaf link for the input `u` (16 bits, without plate quantisation).
    fn shade_device(
        &mut self,
        leaf: &mut Leaf,
        u: &[u16; 4],
        intent: Intent,
    ) -> Result<Option<[u16; 4]>, Error> {
        // Под группой со своим пространством цвета шейдинга идут связью в пространство
        // группы (бриф S1-20, Р9; `research/27` §6.7) — ею же и проверка: «та же связь, что
        // у цвета» (`research/26` §6.9; `research/27` §18.2): у любого источника, тождество
        // — только у равных профилей; серый в CMYK-группе — кривая K, как у цвета.
        // В мягкой маске — связь служебного профиля источника в служебный серый маски, тем
        // же путём, что цвет (`research/27` §18.3 п. 3): один канал, 16 бит.
        if matches!(self.target, Target::MaskGray) {
            let model = mask_model(&leaf_from(leaf));
            if model == crate::link::Model::Gray {
                return Ok(Some(*u));
            }
            let Ok(profiles) = crate::mask::profiles() else {
                return Ok(None);
            };
            let Ok(link) = profiles.device(model, intent) else {
                return Ok(None);
            };
            let channels = leaf.channels.min(4);
            let mut v = [0u16; 1];
            let Some(input) = u.get(..channels) else {
                return Ok(None);
            };
            if link.apply(input, &mut v).is_err() {
                return Ok(None);
            }
            return Ok(Some([v[0], 0, 0, 0]));
        }
        if let Target::Process(group) = &self.target
            && !group.is_plates()
        {
            let group = group.clone();
            // Device-пространство устройства RGB или серого (бриф S1-71, Р2) сюда не
            // доходит: его линейность — «всегда» (`group_linearity`).
            let gray = matches!(leaf.way, Way::Gray | Way::GrayProfile | Way::Curve)
                || (group.is_mask() && mask_model(&leaf_from(leaf)) == crate::link::Model::Gray);
            if gray && group.model() == crate::link::Model::Cmyk {
                if matches!(leaf.way, Way::Gray) && !self.gray_curve && !group.is_mask() {
                    return Ok(Some(gray_standard_u(u[0])));
                }
                return Ok(Some([0, 0, 0, quant::gray_v(u[0], intent)]));
            }
            let from = leaf_from(leaf);
            if same_space(&from, &group) {
                return Ok(Some(*u));
            }
            let link = match self.target_link(&from, &group, intent, self.keep)? {
                Ok(link) => link,
                Err(_) => return Ok(None),
            };
            let channels = leaf.channels.min(4);
            let mut out = [0u16; 4];
            let n = group.channels().min(4);
            let (Some(input), Some(output)) = (u.get(..channels), out.get_mut(..n)) else {
                return Ok(None);
            };
            if link.apply(input, output).is_err() {
                return Ok(None);
            }
            return Ok(Some(out));
        }
        match leaf.way {
            Way::Gray if !self.gray_curve => Ok(Some(gray_standard_u(u[0]))),
            Way::Gray | Way::GrayProfile | Way::Curve => {
                let way = match leaf.way {
                    Way::Gray => self.gray_way(intent, GrayWay::Curve),
                    Way::GrayProfile => self.gray_way(intent, GrayWay::Link),
                    _ => GrayWay::Curve,
                };
                Ok(match way {
                    GrayWay::Curve => Some([0, 0, 0, quant::gray_v(u[0], intent)]),
                    GrayWay::Link => self.gray_link(u[0], intent).ok(),
                })
            }
            Way::Identity => Ok(Some(*u)),
            Way::Link { .. } => Ok(self.link_apply(leaf, u, intent)?.ok()),
        }
    }

    /// Monotonicity of a shading function on the segment `a` → `b` (`research/26` §6.8; brief
    /// S1-19, R5): [`Function::monotonic_within`] under the marking limit shared by the page (delta
    /// review of part 2, item 2): the marking bytes of all table functions of the page together
    /// with the occupied cache are not more than `Limits::cache`; if it does not fit, 'unknown'.
    /// The marking is counted by [`Converter::spent`] in `memory`.
    pub fn monotonic(
        &mut self,
        function: &Function,
        a: &[f32],
        b: &[f32],
    ) -> Result<crate::function::Monotonic, Fault> {
        let left = self
            .limits
            .cache
            .saturating_sub(self.cache.total())
            .saturating_sub(self.marks);
        let mut budget = left;
        let result = function.monotonic_within(a, b, &mut budget);
        self.marks = self.marks.saturating_add(left - budget);
        result
    }

    /// The work count of the monotonicity question of a two-input grid before the scan (brief
    /// S1-28, R7): into `function_ops`, beyond the limit a `Limit` error.
    pub fn monotonic_ops(
        &mut self,
        function: &Function,
        a: &[f32],
        b: &[f32],
    ) -> Result<(), Error> {
        let work = function.monotonic_work(a, b);
        if work > self.ops_left {
            return Err(Error::Limit {
                what: "function_ops",
                need: self.spent.function_ops.saturating_add(work),
                limit: self.limits.function_ops,
            });
        }
        self.ops_left -= work;
        self.spent.function_ops += work;
        Ok(())
    }

    /// Linearity of the space (§6.9) on a segment (two colours) or in a triangle (three) with the
    /// tolerance `tolerance` (S′ = S − s): 'always linear' is yes; ICC is the midpoints in 16 bits
    /// through the same link, the threshold M = max(1, ⌊65535·S′⌋); an alternate is the points 0.3
    /// and 0.7 (for a triangle, the midpoints and the point ⅔ toward the third vertex) in device
    /// plate levels 0…`max_level` (255 for 8 bits, 65535 for 16), the threshold max(1,
    /// max_level·S′) (`research/26` §6.9, §18.4). The ICC link input is the low 16 bits X =
    /// T(f32(v·65535)), the midpoints are by the 32-bit X (§22.2 item 2; for Lab and ICC with
    /// `Range` outside [0, 1] they are 'garbage' codes, as in gs).
    pub fn shade_linear(
        &mut self,
        shade: &mut ShadeSpace,
        space: &Arc<ColorSpace>,
        colors: &[&[f32]],
        tolerance: f64,
        intent: Intent,
        max_level: f64,
    ) -> Result<bool, Error> {
        let intent = self.object_intent(intent);
        let before = self.enter();
        let result = self.shade_linear_set(shade, space, colors, tolerance, intent, max_level);
        self.leave(before);
        result
    }

    fn shade_linear_set(
        &mut self,
        shade: &mut ShadeSpace,
        space: &Arc<ColorSpace>,
        colors: &[&[f32]],
        tolerance: f64,
        intent: Intent,
        max_level: f64,
    ) -> Result<bool, Error> {
        match shade.linearity {
            Linearity::Always => Ok(true),
            Linearity::Icc => {
                let Prepared::Leaf(leaf) = &mut shade.prepared else {
                    return Ok(true);
                };
                let mut leaf = leaf.clone();
                let xs: Vec<[i32; 4]> = colors
                    .iter()
                    .map(|c| {
                        let mut x = [0i32; 4];
                        for (slot, v) in x.iter_mut().zip(c.iter()) {
                            *slot = wide(*v);
                        }
                        x
                    })
                    .collect();
                let pairs = checks(&xs);
                if pairs.is_empty() {
                    return Ok(true);
                }
                self.check_icc(&mut leaf, &pairs, threshold(tolerance), intent)
            }
            Linearity::Alternate => {
                let threshold = (max_level * tolerance).max(1.0);
                let count = self.planes.count();
                let n = colors.first().map_or(0, |c| c.len());
                let convert = |this: &mut Self, c: &[f32]| -> Result<Option<Vec<f64>>, Error> {
                    let mut out = vec![0u16; count];
                    match this.convert(space, c, intent, &mut out)? {
                        crate::Painted::Ink => Ok(Some(
                            out.iter()
                                .map(|&v| f64::from(v) * max_level / 65535.0)
                                .collect(),
                        )),
                        _ => Ok(None),
                    }
                };
                let mix = |a: &[f32], b: &[f32], q: f64| -> Vec<f32> {
                    (0..n)
                        .map(|k| {
                            (f64::from(a.get(k).copied().unwrap_or(0.0)) * q
                                + f64::from(b.get(k).copied().unwrap_or(0.0)) * (1.0 - q))
                                as f32
                        })
                        .collect()
                };
                let near = |b: &[f64], a: &[f64], c: &[f64], q: f64| -> bool {
                    b.iter()
                        .zip(a.iter().zip(c))
                        .all(|(&v, (&x, &y))| (v - (x * q + y * (1.0 - q))).abs() <= threshold)
                };
                match colors {
                    [c0, c1] => {
                        let (Some(b0), Some(b1)) = (convert(self, c0)?, convert(self, c1)?) else {
                            return Ok(true);
                        };
                        for q in [0.3, 0.7] {
                            let Some(b) = convert(self, &mix(c0, c1, q))? else {
                                return Ok(true);
                            };
                            if !near(&b, &b0, &b1, q) {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    [c0, c1, c2] => {
                        let (Some(b0), Some(b1), Some(b2)) =
                            (convert(self, c0)?, convert(self, c1)?, convert(self, c2)?)
                        else {
                            return Ok(true);
                        };
                        let c01 = mix(c0, c1, 0.5);
                        let Some(b01) = convert(self, &c01)? else {
                            return Ok(true);
                        };
                        if !near(&b01, &b0, &b1, 0.5) {
                            return Ok(false);
                        }
                        let Some(b) = convert(self, &mix(c2, &c01, 2.0 / 3.0))? else {
                            return Ok(true);
                        };
                        if !near(&b, &b2, &b01, 2.0 / 3.0) {
                            return Ok(false);
                        }
                        for (a, c, ba, bc) in [(c1, c2, &b1, &b2), (c2, c0, &b2, &b0)] {
                            let Some(b) = convert(self, &mix(a, c, 0.5))? else {
                                return Ok(true);
                            };
                            if !near(&b, ba, bc, 0.5) {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    _ => Ok(true),
                }
            }
        }
    }

    /// The §6.9 ICC checks: each is a midpoint and its ends (for a triangle point, a triple: d012
    /// against (d0 + ((d1 + d2) >> 1)) >> 1).
    fn check_icc(
        &mut self,
        leaf: &mut Leaf,
        checks: &[Check],
        m: i64,
        intent: Intent,
    ) -> Result<bool, Error> {
        for (middle, ends, kind) in checks {
            let Some(dm) = self.shade_device(leaf, middle, intent)? else {
                return Ok(true);
            };
            let mut device = Vec::with_capacity(ends.len());
            for end in ends {
                let Some(d) = self.shade_device(leaf, end, intent)? else {
                    return Ok(true);
                };
                device.push(d);
            }
            for (k, &got) in dm.iter().enumerate() {
                let at = |d: &[u16; 4]| i64::from(d.get(k).copied().unwrap_or(0));
                let want = match (kind, device.as_slice()) {
                    (0, [a, b]) => (at(a) + at(b)) >> 1,
                    (_, [a, b, c]) => (at(a) + ((at(b) + at(c)) >> 1)) >> 1,
                    _ => continue,
                };
                if (want - i64::from(got)).abs() > m {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// DeviceGray по стандарту (бриф S1-50, посадка 1) для проверки линейности: u′ от
/// f32(1 − u/65535), C = M = Y = 0.
fn gray_standard_u(u: u16) -> [u16; 4] {
    [0, 0, 0, quant::unit(1.0 - f32::from(u) / 65535.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `research/26` §22.2 п. 3 (случай 132): X вершин, их младшие 16 бит и середина по
    /// 32-битной сумме; у a и b, переходящих через 0, она 0, а не 32 768 («сначала 16
    /// бит»); при одном знаке правила совпадают.
    #[test]
    fn wide_codes_case_132() {
        let x0 = [90.0f32, -60.0, 40.0].map(wide);
        let x1 = [30.0f32, 60.0, -40.0].map(wide);
        assert_eq!(x0, [5_898_150, -3_932_100, 2_621_400]);
        assert_eq!(x1, [1_966_050, 3_932_100, -2_621_400]);
        assert_eq!(x0.map(lo), [65_446, 60, 65_496]);
        assert_eq!(x1.map(lo), [65_506, 65_476, 40]);
        let pad = |[l, a, b]: [i32; 3]| [l, a, b, 0];
        let pairs = checks(&[pad(x0), pad(x1)]);
        let [(middle, ends, 0)] = pairs.as_slice() else {
            panic!("{pairs:?}");
        };
        assert_eq!(*middle, [65_476, 0, 0, 0]);
        assert_eq!(
            ends,
            &vec![[65_446, 60, 65_496, 0], [65_506, 65_476, 40, 0]]
        );
        // Один знак: a от 10 до 60 — 65 526 и 65 476 → 65 501 по обоим правилам.
        let (a, b) = (wide(10.0), wide(60.0));
        assert_eq!((lo(a), lo(b), lo(half(a, b))), (65_526, 65_476, 65_501));
        assert_eq!((u32::from(lo(a)) + u32::from(lo(b))) >> 1, 65_501);
    }

    /// §22.2 п. 2: T — усечение к нулю (c = −0,5 → −32 767, младшие 16 бит — 32 769), за
    /// ±2³¹ — насыщение; внутренняя середина треугольника — тоже 32-битная; порог M при
    /// S′ > 1 больше 65 535.
    #[test]
    fn wide_codes_rules() {
        assert_eq!((wide(-0.5), lo(wide(-0.5))), (-32_767, 32_769));
        assert_eq!(wide(1.0e6), i32::MAX);
        assert_eq!(wide(-1.0e6), i32::MIN);
        assert_eq!(wide(f32::NAN), 0);
        let x = |v: i32| [v, 0, 0, 0];
        let pairs = checks(&[x(-3_932_100), x(3_932_100), x(3_932_100)]);
        let Some((middle, _, 1)) = pairs.last() else {
            panic!("{pairs:?}");
        };
        // X0 + half(X1, X2) = 0 → 0; по 16-битной середине s12 было бы (60 + 65 476) >> 1.
        assert_eq!(*middle, [0; 4]);
        assert_eq!(threshold(0.0), 1);
        assert_eq!(threshold(2.0), 131_070);
        assert_eq!(threshold(0.02), 1_310);
    }
}
