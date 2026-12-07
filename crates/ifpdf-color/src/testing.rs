//! Общее для модульных тестов S1-20: чтение чисел как gs, профили рецепта, разбор TSV
//! замеров.

use std::path::Path;
use std::sync::Arc;

use crate::link::Space;

/// Вещественное из потока по `research/23` §5.1 (как его читает gs): целая часть —
/// 32 бита, дробная — накоплением в `f32` с одним округлением, итог `f32(I) + n/d`.
pub(crate) fn gs_f32(token: &str) -> f32 {
    let (neg, body) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let whole = int.bytes().fold(0i32, |n, d| {
        n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
    });
    let (mut n, mut d) = (0f32, 1f32);
    for digit in frac.bytes() {
        if n > (f32::MAX - 9.0) / 10.0 {
            break;
        }
        n = 10f32.mul_add(n, f32::from(digit - b'0'));
        d *= 10.0;
    }
    let v = whole as f32 + n / d;
    if neg { -v } else { v }
}

/// Профиль рецепта из фикстур `ifpdf-icc` (те же файлы и суммы, что в `gsref.txt` S1-15).
pub(crate) fn recipe(name: &str) -> Space {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-icc/tests/fixtures/icc")
        .join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Space::from_bytes(Arc::from(bytes)).unwrap()
}

pub(crate) const SRGB: &str = "sRGB.icc";
pub(crate) const SGREY: &str = "sGrey-v4.icc";
pub(crate) const ISO: &str = "ISOcoated_v2_bas.ICC";
pub(crate) const PSO: &str = "PSO_Uncoated_ISO12647_bas.ICC";

/// `WideGamutCompat-v4.icc` — фикстура рядом с тестами `group`: архив Debian
/// `icc-profiles-free_2.4.tar.xz` (SHA-256 334241ba…156da, тот же, что у профилей
/// рецепта), файл `Compact-ICC-Profiles/profiles/WideGamutCompat-v4.icc`, 464 байта,
/// SHA-256 e55573dbdc70e88e1b308f2b69700b198b61328c290dad94e55fa5a85030a1f0, без правок;
/// лицензия CC0 (`Compact-ICC-Profiles/license`, SHA-256 469d87b5…04d9). Тот же файл —
/// у описателя (`research/27` §6.7, CS10).
pub(crate) fn wide() -> Space {
    Space::from_bytes(Arc::from(
        &include_bytes!("group/WideGamutCompat-v4.icc")[..],
    ))
    .unwrap()
}

/// Строки TSV без комментариев, по столбцам.
pub(crate) fn rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').collect())
        .collect()
}
