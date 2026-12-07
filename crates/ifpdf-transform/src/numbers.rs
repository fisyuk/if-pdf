//! Числа записи (Т15): пластина 16 бит → компонента DeviceCMYK, которая читается
//! `ifpdf_color::quant::cmyk` в ту же пластину; у серого и RGB (S1-72 Р5) — значение группы
//! цели 16 бит → компонента, которая читается `ifpdf_color::quant::unit` в то же значение;
//! байт таблицы Indexed и отсчёт выборки запасного DeviceCMYK — ближайшие по чтению
//! рендера путём C (бриф П1б, пп. 2, 4).
use ifpdf_color::quant::{path_c, path_k};

use crate::plan::Model;

/// Вход пути K для пластины `cv`: середина прообраза по `path_k` (не убывает); прообраза
/// нет — ближайший вход.
fn input(cv: u16) -> u16 {
    // Первый u с path_k(u) ≥ cv.
    let (mut lo, mut hi) = (0u32, 65536u32);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if u32::from(path_k(mid as u16)) >= u32::from(cv) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let first = lo.min(65535) as u16;
    if path_k(first) != cv {
        // Прообраза нет: ближайший из соседей.
        let below = first.saturating_sub(1);
        let up = path_k(first).abs_diff(cv);
        let down = path_k(below).abs_diff(cv);
        return if down < up { below } else { first };
    }
    let mut last = first;
    while last < 65535 && path_k(last + 1) == cv {
        last += 1;
    }
    ((u32::from(first) + u32::from(last)) / 2) as u16
}

/// Запись пластины: 0 — `0`, 65535 — `1`, иначе (u + ½)/65535 с 5 знаками после точки
/// без хвостовых нулей.
pub(crate) fn plate(cv: u16) -> String {
    match cv {
        0 => "0".to_string(),
        65535 => "1".to_string(),
        _ => {
            let u = f64::from(input(cv));
            let text = format!("{:.5}", (u + 0.5) / 65535.0);
            let text = text.trim_end_matches('0').trim_end_matches('.');
            text.to_string()
        }
    }
}

/// Запись значения v группы цели (S1-72 Р5): 0 — `0`, 65535 — `1`, иначе (v + ½)/65535 с
/// 5 знаками после точки без хвостовых нулей: ошибка ≤ 0,33 шага, `quant::unit` даёт v.
pub(crate) fn unit(v: u16) -> String {
    match v {
        0 => "0".to_string(),
        65535 => "1".to_string(),
        _ => {
            let text = format!("{:.5}", (f64::from(v) + 0.5) / 65535.0);
            let text = text.trim_end_matches('0').trim_end_matches('.');
            text.to_string()
        }
    }
}

/// Запись компонент модели `model` через пробел: CMYK — пластины, серый и RGB — значения
/// группы цели.
pub(crate) fn values(model: Model, values: &[u16; 4]) -> String {
    match model {
        Model::Cmyk => cmyk(values),
        Model::Gray | Model::Rgb => values
            .iter()
            .take(model.components())
            .map(|v| unit(*v))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Чтение рендером значения `x` из `0..=max` компоненты DeviceCMYK базы Indexed или
/// запасного (путь C): c = f32(x/max), u = ⌊c·65535⌋, пластина `path_c(u)`.
fn read_c(x: u32, max: u32) -> u16 {
    path_c(ifpdf_color::quant::unit(
        (f64::from(x) / f64::from(max)) as f32,
    ))
}

/// Первый x из `0..=max` с `read_c(x) ≥ cv`; `max + 1`, если такого нет.
fn first_at_least(cv: u16, max: u32, read: fn(u32, u32) -> u16) -> u32 {
    let (mut lo, mut hi) = (0u32, max + 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if read(mid, max) >= cv {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// Наименьшее x из `0..=max`, чьё чтение путём C ближе всех к пластине `cv`. `read_c` не
/// убывает по x, поэтому ближайшие — первый x с чтением ≥ cv и плато под ним; при ничьей —
/// меньший.
fn nearest_c(cv: u16, max: u32) -> u32 {
    nearest(cv, max, read_c)
}

/// Smallest x of `0..=max` whose reading `read` is nearest to `cv` (`read` does not
/// decrease in x); on a tie the smaller.
fn nearest(cv: u16, max: u32, read: fn(u32, u32) -> u16) -> u32 {
    let up = first_at_least(cv, max, read);
    if up == 0 {
        return 0;
    }
    let below = read(up - 1, max);
    // Начало плато `below`: первый x с чтением ≥ below.
    let down = first_at_least(below, max, read);
    if up > max {
        return down;
    }
    if cv.abs_diff(below) <= read(up, max).abs_diff(cv) {
        down
    } else {
        up
    }
}

/// Байт таблицы Indexed с базой DeviceCMYK для пластины `cv` (бриф П1б, п. 2).
pub(crate) fn table_byte(cv: u16) -> u8 {
    nearest_c(cv, 255) as u8
}

/// Отсчёт 16 бит выборки с запасным DeviceCMYK для пластины `cv` (бриф П1б, п. 4): таблица
/// на все 65 536 пластин строится один раз (выборка n = 2 — до 4·2²⁰ отсчётов).
pub(crate) fn sample(cv: u16) -> u16 {
    static TABLE: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..=65535u32)
            .map(|v| nearest_c(v as u16, 65535) as u16)
            .collect()
    });
    table.get(usize::from(cv)).copied().unwrap_or(0)
}

/// Reading by the renderer of value `x` of `0..=max` of a Gray or RGB target-model image
/// component (П2): c = f32(x/max), v = ⌊c·65535⌋ (`quant::unit`, as the vector value of
/// [`unit`] is read).
fn read_unit(x: u32, max: u32) -> u16 {
    ifpdf_color::quant::unit((f64::from(x) / f64::from(max)) as f32)
}

/// 8-bit image sample of a Gray or RGB target for group value `v` (П2): the smallest of
/// the nearest by the renderer's reading.
pub(crate) fn unit_byte(v: u16) -> u8 {
    nearest(v, 255, read_unit) as u8
}

/// 16-bit image sample of a Gray or RGB target for group value `v` (П2).
pub(crate) fn unit_sample(v: u16) -> u16 {
    nearest(v, 65535, read_unit) as u16
}

/// Чтение рендером компоненты DeviceCMYK запасного `c` из [0, 1] (путь C, f32).
pub(crate) fn read_plate(c: f32) -> u16 {
    path_c(ifpdf_color::quant::unit(c))
}

/// Запись `c m y k` через пробел.
pub(crate) fn cmyk(plates: &[u16; 4]) -> String {
    plates
        .iter()
        .map(|cv| plate(*cv))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Запись числа операнда как есть (тождество Т3): целое — без точки, прочее — кратчайшая
/// запись `f64`.
pub(crate) fn operand(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_color::quant;

    /// Т15: на всех 65 536 входах u запись пластины path_k(u) читается в ту же пластину,
    /// все числа в [0, 1], пластины 0 и 65535 — `0` и `1`.
    #[test]
    fn every_plate_reads_back() {
        for u in 0..=65535u16 {
            let cv = path_k(u);
            let text = plate(cv);
            let value: f32 = text.parse().unwrap();
            assert!((0.0..=1.0).contains(&value), "{text}");
            assert_eq!(quant::cmyk(value), cv, "u {u} cv {cv} text {text}");
        }
        assert_eq!(plate(0), "0");
        assert_eq!(plate(65535), "1");
    }

    /// S1-72 Р5: на всех 65 536 v запись значения читается `quant::unit` в то же v, все
    /// числа в [0, 1], v = 0 и 65535 — `0` и `1`.
    #[test]
    fn every_unit_reads_back() {
        for v in 0..=65535u16 {
            let text = unit(v);
            let value: f32 = text.parse().unwrap();
            assert!((0.0..=1.0).contains(&value), "{text}");
            assert_eq!(quant::unit(value), v, "v {v} text {text}");
        }
        assert_eq!(unit(0), "0");
        assert_eq!(unit(65535), "1");
    }

    /// Чтение рендером путём C (`ifpdf-color`, база Indexed: c = f32(b/255), §4.7, Л2) —
    /// отдельной записью, а не через `read_c`.
    fn render_reads(x: u32, max: u32) -> u16 {
        quant::path_c(quant::unit((f64::from(x) * (1.0 / f64::from(max))) as f32))
    }

    /// Бриф П1б, «Числа»: на всех 65 536 пластинах байт таблицы — наименьший из ближайших по
    /// чтению рендера (перебор всех 256 байт).
    #[test]
    fn table_byte_is_nearest_by_path_c() {
        let reads: Vec<u16> = (0..=255).map(|b| render_reads(b, 255)).collect();
        for cv in 0..=65535u16 {
            let mut best = 0usize;
            for (b, read) in reads.iter().enumerate() {
                if read.abs_diff(cv) < reads[best].abs_diff(cv) {
                    best = b;
                }
            }
            assert_eq!(usize::from(table_byte(cv)), best, "cv {cv}");
        }
    }

    /// Бриф П1б, «Числа»: на всех 65 536 пластинах отсчёт — наименьший из ближайших по чтению
    /// рендера; ответ — проходом по отсортированным чтениям всех отсчётов (другой путь, чем
    /// двоичный поиск `sample`).
    #[test]
    fn sample_is_nearest_by_path_c() {
        let reads: Vec<u16> = (0..=65535).map(|s| render_reads(s, 65535)).collect();
        assert!(reads.windows(2).all(|w| w[0] <= w[1]), "чтение не убывает");
        let mut at = 0usize;
        for cv in 0..=65535u16 {
            // `at` — наименьший отсчёт с чтением ≥ cv (или последний).
            while at + 1 < reads.len() && reads[at] < cv {
                at += 1;
            }
            let mut best = at;
            if reads[at] >= cv && at > 0 {
                let below = reads[at - 1];
                if below.abs_diff(cv) <= reads[at].abs_diff(cv) {
                    best = reads.iter().position(|r| *r == below).unwrap();
                }
            }
            assert_eq!(usize::from(sample(cv)), best, "cv {cv}");
        }
    }
}
