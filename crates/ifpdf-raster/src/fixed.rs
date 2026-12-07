//! Точка в устройство и в `fixed` (§1.5).

/// The bound of the working range of `fixed` in pixels: |X| < 2²³ (§1.5 item 2).
pub const FIXED_LIMIT: f64 = 8_388_608.0;

/// The point `(x, y)` of user space in device pixels by §1.5 item 1: X = f32(f32(x·xx) + tx) — the
/// product in `f64`, rounding to `f32`, the addition in `f32`; if yx ≠ 0, f32(y·yx) is added to X
/// already in `f64`. Y likewise. The matrix is `[xx xy yx yy tx ty]` in `f32`.
pub fn device_point(m: &[f32; 6], x: f64, y: f64) -> (f64, f64) {
    let [xx, xy, yx, yy, tx, ty] = *m;
    let mut dx = f64::from((x * f64::from(xx)) as f32 + tx);
    if yx != 0.0 {
        dx += f64::from((y * f64::from(yx)) as f32);
    }
    let mut dy = f64::from((y * f64::from(yy)) as f32 + ty);
    if xy != 0.0 {
        dy += f64::from((x * f64::from(xy)) as f32);
    }
    (dx, dy)
}

/// Координата в рабочем диапазоне `fixed`: −2²³ ≤ v < 2²³ (§1.5 п. 2).
pub(crate) fn in_range(v: f64) -> bool {
    (-FIXED_LIMIT..FIXED_LIMIT).contains(&v)
}

/// A pixel coordinate in `fixed`: ⌊256·v + 0.5⌋ (§1.5 item 2). Outside the working range — a clamp
/// to ±(2³¹ − 1); such points do not come here: the guard box cuts them off.
pub fn to_fixed(v: f64) -> i32 {
    let f = (v * 256.0 + 0.5).floor();
    if f.is_nan() {
        0
    } else {
        f.clamp(f64::from(i32::MIN + 1), f64::from(i32::MAX)) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Примеры §1.5 и §9.3: B01–B07 — край на 1/512 пикселя округляется вверх.
    #[test]
    fn fixed_rounds_half_up() {
        assert_eq!(to_fixed(10.0 + 1.0 / 512.0), 2561);
        assert_eq!(to_fixed(10.0 + 1.0 / 1024.0), 2560);
        assert_eq!(to_fixed(10.0 - 1.0 / 512.0), 2560);
        assert_eq!(to_fixed(10.0 - 3.0 / 512.0), 2559);
        assert_eq!(to_fixed(-0.5 / 256.0), 0);
        assert_eq!(to_fixed(-1.5 / 256.0), -1);
        assert!(in_range(-FIXED_LIMIT) && !in_range(FIXED_LIMIT));
    }

    /// §1.5 п. 1: B08 — 36 pt при 150 dpi во `f32` дают ровно 75 пикселей; поворот
    /// (xx = yy = 0) — X = tx + f32(y·yx) в `f64`.
    #[test]
    fn device_point_rounds_like_gs() {
        let r = (150.0f64 / 72.0) as f32;
        let m = [r, 0.0, 0.0, -r, 0.0, 208.0];
        let (x, _) = device_point(&m, 36.0, 0.0);
        assert_eq!(x, 75.0);
        // Сумма во f32 и прибавка в f64: tx большой, f32(y·yx) мелкий.
        let m = [0.0, -1.0, 0.1, 0.0, 1_000_000.0, 50.0];
        let (x, y) = device_point(&m, 3.0, 1.0);
        assert_eq!(x, 1_000_000.0 + f64::from(0.1f32));
        assert_eq!(y, 50.0 - 3.0);
    }
}
