//! Вид матрицы и толщина в устройстве (`research/22` §3), порог тонкой линии (§4.1),
//! арифметика эталона (§0.1): точки — `fixed` в `i64` (бриф S1-24, Р3, Р13).

/// Точка или вектор в `fixed` (1/256 пикселя). Внутри рабочего диапазона gs значения —
/// 32-битные, как у gs; за ним — своё правило Р13 (до ~2⁴⁹).
pub(crate) type P = (i64, i64);

/// `fma32(a, b, c)` §0.1: `a·b + c` с одним округлением до f32.
pub(crate) fn fma32(a: f32, b: f32, c: f32) -> f32 {
    a.mul_add(b, c)
}

/// `fma(a, b, c)` §0.1: `a·b + c` с одним округлением в `double`.
pub(crate) fn fma(a: f64, b: f64, c: f64) -> f64 {
    a.mul_add(b, c)
}

/// Длина вектора §0.1: `sqrt(fma(x, x, y·y))` — `y·y` округляется, `x·x` нет.
pub(crate) fn len(x: f64, y: f64) -> f64 {
    fma(x, x, y * y).sqrt()
}

/// trunc: `double` → целое с отбрасыванием к нулю; NaN — 0, за пределом — насыщение
/// (`as` в Rust; у gs внутри рабочего диапазона итог тот же — бриф Р3).
pub(crate) fn trunc(v: f64) -> i64 {
    v as i64
}

/// round½↑ в `fixed`: `(v + 128) & ~255`.
pub(crate) fn rhu(v: i64) -> i64 {
    v.saturating_add(128) & !255
}

pub(crate) fn add(a: P, b: P) -> P {
    (a.0.saturating_add(b.0), a.1.saturating_add(b.1))
}

pub(crate) fn sub(a: P, b: P) -> P {
    (a.0.saturating_sub(b.0), a.1.saturating_sub(b.1))
}

pub(crate) fn neg(a: P) -> P {
    (a.0.saturating_neg(), a.1.saturating_neg())
}

/// Вид матрицы §3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// `xy = yx = 0`.
    Portrait,
    /// `xx = yy = 0`.
    Landscape,
    Other,
}

/// CTM обводки во f32 с видом, флагом отражения и определителем §0.1.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Matrix {
    pub(crate) xx: f32,
    pub(crate) xy: f32,
    pub(crate) yx: f32,
    pub(crate) yy: f32,
    pub(crate) kind: Kind,
    pub(crate) uniform: bool,
    /// Флаг отражения CTM (§3).
    pub(crate) reflected: bool,
    /// `det = fma32(xx, yy, −f32(xy·yx))` (§0.1, §3 п. 1, §10.2).
    pub(crate) det: f32,
}

impl Matrix {
    pub(crate) fn new(m: &[f32; 6]) -> Matrix {
        let [xx, xy, yx, yy, ..] = *m;
        let (kind, uniform, sign) = if xy == 0.0 && yx == 0.0 {
            if xx == yy {
                (Kind::Portrait, true, 1)
            } else if xx == -yy {
                (Kind::Portrait, true, -1)
            } else {
                (Kind::Portrait, false, 0)
            }
        } else if xx == 0.0 && yy == 0.0 {
            if xy == yx {
                (Kind::Landscape, true, -1)
            } else if xy == -yx {
                (Kind::Landscape, true, 1)
            } else {
                (Kind::Landscape, false, 0)
            }
        } else {
            (Kind::Other, false, 0)
        };
        let reflected = if uniform {
            sign < 0
        } else {
            match kind {
                Kind::Portrait => (xx < 0.0) != (yy < 0.0),
                Kind::Landscape => (xy < 0.0) == (yx < 0.0),
                // Произведения f32: точное произведение двух f32, округлённое один раз.
                Kind::Other => xy * yx > xx * yy,
            }
        };
        Matrix {
            xx,
            xy,
            yx,
            yy,
            kind,
            uniform,
            reflected,
            det: fma32(xx, yy, -(xy * yx)),
        }
    }

    /// Обратный перенос вектора без сдвига (§3 п. 1, §10.3 п. 2): книжная —
    /// `(x/xx, y/yy)`, альбомная — `(y/xy, x/yx)`, прочая — числители со слиянием и
    /// `det` §0.1. Нулевой делитель — `(0, 0)`.
    pub(crate) fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let (xx, xy, yx, yy) = (
            f64::from(self.xx),
            f64::from(self.xy),
            f64::from(self.yx),
            f64::from(self.yy),
        );
        match self.kind {
            Kind::Portrait => {
                if xx == 0.0 || yy == 0.0 {
                    (0.0, 0.0)
                } else {
                    (x / xx, y / yy)
                }
            }
            Kind::Landscape => {
                if xy == 0.0 || yx == 0.0 {
                    (0.0, 0.0)
                } else {
                    (y / xy, x / yx)
                }
            }
            Kind::Other => {
                if self.det == 0.0 {
                    return (0.0, 0.0);
                }
                let det = f64::from(self.det);
                (fma(x, yy, -(y * yx)) / det, fma(y, xx, -(x * xy)) / det)
            }
        }
    }

    /// Вся обводка тонкая (§4.1).
    pub(crate) fn thin_everywhere(&self, hw: f32) -> bool {
        if hw == 0.0 {
            return true;
        }
        let (xx, xy, yx, yy) = (self.xx, self.xy, self.yx, self.yy);
        match self.kind {
            Kind::Portrait => xx.abs().max(yy.abs()) * hw < 0.5,
            Kind::Landscape => xy.abs().max(yx.abs()) * hw < 0.5,
            Kind::Other => {
                let s = fma32(yy, yy, fma32(yx, yx, fma32(xx, xx, xy * xy)));
                let (s1, d1) = (xy + yx, xx - yy);
                let a = fma32(s1, s1, d1 * d1);
                let (s2, d2) = (xy - yx, xx + yy);
                let b = fma32(s2, s2, d2 * d2);
                let q = (f64::from(s) + (f64::from(a) * f64::from(b)).sqrt()) / 2.0;
                q * f64::from(hw) * f64::from(hw) < 0.25
            }
        }
    }

    /// Наибольший растяг матрицы (корень из `Q` §4.1 в `double`, без правил эталона) —
    /// только для оценки R (бриф Р13).
    pub(crate) fn stretch(&self) -> f64 {
        let (xx, xy, yx, yy) = (
            f64::from(self.xx),
            f64::from(self.xy),
            f64::from(self.yx),
            f64::from(self.yy),
        );
        let s = xx * xx + xy * xy + yx * yx + yy * yy;
        let a = (xy + yx) * (xy + yx) + (xx - yy) * (xx - yy);
        let b = (xy - yx) * (xy - yx) + (xx + yy) * (xx + yy);
        ((s + (a * b).sqrt()) / 2.0).sqrt()
    }

    /// Векторы толщины отрезка с вектором `u` (§3): `c` — вдоль, `p` — поперёк, и
    /// «тонкий» по осевому правилу неравномерной матрицы (§3 п. 6).
    pub(crate) fn vectors(&self, hw: f32, u: P, r0: bool) -> (P, P, bool) {
        let (ux, uy) = (u.0 as f64, u.1 as f64);
        if self.uniform {
            let a = match self.kind {
                Kind::Landscape => self.xy.abs(),
                _ => self.xx.abs(),
            };
            let big = f64::from(hw) * 256.0 * f64::from(a);
            let h = len(uy, ux);
            let c = if h == 0.0 {
                (0, 0)
            } else {
                let s = big / h;
                (trunc(ux * s), trunc(uy * s))
            };
            let p = if r0 { (c.1, -c.0) } else { (-c.1, c.0) };
            return (c, p, false);
        }
        let (xx, xy, yx, yy) = (
            f64::from(self.xx),
            f64::from(self.xy),
            f64::from(self.yx),
            f64::from(self.yy),
        );
        let v = self.inverse(f64::from(u.0 as f32), f64::from(u.1 as f32));
        let hv = len(v.0, v.1);
        let l = if hv == 0.0 {
            f32::INFINITY
        } else {
            (f64::from(hw) * 256.0 / hv) as f32
        };
        let (mut qx, mut qy) = (v.0 * f64::from(l), v.1 * f64::from(l));
        let portrait = self.kind == Kind::Portrait;
        let second = |a: f64, b: f64| if portrait { 0 } else { trunc(a * b) };
        let c = (
            trunc(qx * xx).saturating_add(second(qy, yx)),
            trunc(qy * yy).saturating_add(second(qx, xy)),
        );
        if !self.reflected != r0 {
            qx = -qx;
            qy = -qy;
        }
        let p = (
            trunc(qy * xx).saturating_sub(second(qx, yx)),
            trunc(qx * yy)
                .saturating_neg()
                .saturating_add(second(qy, xy)),
        );
        let thin = (u.1 == 0 && p.1.abs() < 128) || (u.0 == 0 && p.0.abs() < 128);
        (c, p, thin)
    }
}

/// `check` предела среза (§7.4), f32: `M`² в (1,9999; 2,0001) — 10⁶, иначе
/// `2·sqrt(M² − 1)/(M² − 2)`. Точность — по замеру З5 (`measurements.md` §5): `M` — f32,
/// квадрат, разности, корень и частное — в `double`, итог округляется до f32 один раз;
/// толкование модели (`M²` во f32) gs опроверг. `M` меньше 1 — 1 (§1).
///
/// Полоса около √2 — как у gs: точность сравнения с пределом среза ISO 32000-1 не задаёт
/// (прил. C, табл. C.1 — около пяти знаков), стандарт здесь молчит (решение координатора
/// по ревью диффа шагов 4–5 S1-24, п. 3).
pub(crate) fn miter_bound(miter: f32) -> f32 {
    let m = f64::from(if miter >= 1.0 { miter } else { 1.0 });
    let m2 = m * m;
    if 1.9999 < m2 && m2 < 2.0001 {
        return 1e6;
    }
    (2.0 * (m2 - 1.0).sqrt() / (m2 - 2.0)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(dpi: f64) -> [f32; 6] {
        let r = (dpi / 72.0) as f32;
        [r, 0.0, 0.0, -r, 0.0, 100.0]
    }

    /// Пороги §4.1: при 300 dpi `0.24 w` тонкая (0,12 · 4,1666665 во f32 = 0,49999997),
    /// `0.2400001 w` — нет; при 72 dpi `1 w` толстая, `0.999 w` тонкая.
    #[test]
    fn thin_thresholds_in_f32() {
        let m = Matrix::new(&device(300.0));
        let hw = |w: f64| (w.abs() / 2.0) as f32;
        assert_eq!(0.12f32 * (300.0f64 / 72.0) as f32, 0.499_999_97);
        assert!(m.thin_everywhere(hw(0.24)));
        assert!(!m.thin_everywhere(hw(0.240_000_1)));
        let m = Matrix::new(&device(72.0));
        assert!(m.thin_everywhere(hw(0.999)));
        assert!(!m.thin_everywhere(hw(1.0)));
    }

    /// §4.1: у `0.96 0.28 -0.28 0.96 cm` при 72 dpi `Q` = 0,99999994 со слиянием — `1 w`
    /// тонкая (И16); с отдельным округлением квадратов `Q` = 1 — толстая.
    #[test]
    fn thin_threshold_rotation_uses_fma() {
        let (a, b) = (0.96f32, 0.28f32);
        // CTM = cm · [1 0 0 −1 0 H] во f32.
        let m = Matrix::new(&[a, -b, -b, -a, 0.0, 40.0]);
        assert_eq!(m.kind, Kind::Other);
        assert!(m.thin_everywhere(0.5));
        let s = a * a + b * b + b * b + a * a;
        let (s1, d1) = (-b - b, a + a);
        let (s2, d2) = (-b + b, a - a);
        let sep = (f64::from(s)
            + (f64::from(s1 * s1 + d1 * d1) * f64::from(s2 * s2 + d2 * d2)).sqrt())
            / 2.0;
        assert!(sep * 0.25 >= 0.25, "отдельное округление: толстая");
    }

    /// `det` §0.1 со слиянием: у `0.96 0.28 -0.28 0.96` — 0,99999994 (Ж49), у
    /// `0.936 0.352 -0.352 0.936` — 1 (Ж50); раздельно — наоборот.
    #[test]
    fn det_uses_fma() {
        let m = Matrix::new(&[0.96, 0.28, -0.28, 0.96, 0.0, 0.0]);
        assert_eq!(m.det, 0.999_999_94);
        assert_eq!(0.96f32 * 0.96 - (0.28f32 * -0.28), 1.0);
        let m = Matrix::new(&[0.936, 0.352, -0.352, 0.936, 0.0, 0.0]);
        assert_eq!(m.det, 1.0);
        assert_ne!(0.936f32 * 0.936 - (0.352f32 * -0.352), 1.0);
    }

    /// §3: равномерная матрица — `c` вдоль отрезка длиной `hw·256·a`, `p` — поворот `c`.
    #[test]
    fn uniform_vectors() {
        let m = Matrix::new(&device(72.0));
        assert!(m.uniform && m.reflected);
        let (c, p, thin) = m.vectors(1.0, (2560, 0), true);
        assert_eq!((c, p, thin), ((256, 0), (0, -256), false));
        // Неравномерная `[2 0 0 1]`: вертикаль 2 px, горизонталь 1 px (§3, следствия).
        let m = Matrix::new(&[2.0, 0.0, 0.0, -1.0, 0.0, 40.0]);
        assert!(!m.uniform);
        let (_, p, _) = m.vectors(0.5, (0, 2560), true);
        assert_eq!(p.0.abs(), 256);
        let (_, p, thin) = m.vectors(0.5, (2560, 0), true);
        assert_eq!((p.1.abs(), thin), (128, false));
    }
}
