//! Запись профилей ICC v4.2 для профилей, построенных в коде (бриф S1-20, Р8;
//! `research/27` §8.3). Только то, что нужно им: заголовок, `XYZ `, `curv` с одной
//! гаммой и `mft2` (lut16) с линейными кривыми. Формат — ICC.1:2010 (v4), §7 и §10.
//!
//! Поля заголовка, которые lcms2 при переводе не читает (дата, создатель, ID), —
//! нули: байты профиля детерминированы.

/// Число s15Fixed16: ⌊v·65536 + ½⌋, старшим байтом вперёд.
///
/// Округление, а не отбрасывание `icc::s15`: то правило (`research/23` §4.6) — как gs
/// строит профиль CalRGB и CalGray из параметров файла, а профили маски gs готовые
/// (`research/27` §8.3), их числа — данные профиля. Y-строка RGB маски округлением даёт
/// 20388, 41003, 4143 (из 65536), отбрасыванием — на 1 меньше каждое и 9 из 2 304
/// сломанных заливок RGB З1; сосед ±1/65536 любого из трёх — 3–6 (`measurements.md`,
/// «Шаг 3»).
pub(crate) fn s15(v: f64) -> [u8; 4] {
    ((v * 65536.0 + 0.5).floor() as i32).to_be_bytes()
}

/// Освещение и белая точка D50 профилей маски: (0,9642; 1; 0,8249).
pub(crate) const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// Тег: подпись и данные (тип с заголовком).
pub(crate) struct Tag {
    pub sig: [u8; 4],
    pub data: Vec<u8>,
}

/// `XYZType` с одним значением.
pub(crate) fn xyz(v: [f64; 3]) -> Vec<u8> {
    let mut d = b"XYZ \0\0\0\0".to_vec();
    for c in v {
        d.extend_from_slice(&s15(c));
    }
    d
}

/// `curveType` с одним значением — гамма в u8Fixed8 (1,0 → 0x0100).
pub(crate) fn curv_gamma(gamma: f64) -> Vec<u8> {
    let mut d = b"curv\0\0\0\0".to_vec();
    d.extend_from_slice(&1u32.to_be_bytes());
    d.extend_from_slice(&((gamma * 256.0 + 0.5).floor() as u16).to_be_bytes());
    d.extend_from_slice(&[0, 0]);
    d
}

/// `lut16Type` (`mft2`): единичная матрица, входные и выходные кривые линейные из двух
/// точек (0 и 65535), сетка `grid` узлов на вход; `clut` — узлы, первый вход меняется
/// медленнее всех, по `outputs` значений на узел.
pub(crate) fn mft2(inputs: u8, outputs: u8, grid: u8, clut: &[u16]) -> Vec<u8> {
    let mut d = b"mft2\0\0\0\0".to_vec();
    d.extend_from_slice(&[inputs, outputs, grid, 0]);
    for e in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
        d.extend_from_slice(&s15(e));
    }
    d.extend_from_slice(&2u16.to_be_bytes());
    d.extend_from_slice(&2u16.to_be_bytes());
    let linear = |d: &mut Vec<u8>, n: u8| {
        for _ in 0..n {
            d.extend_from_slice(&0u16.to_be_bytes());
            d.extend_from_slice(&u16::MAX.to_be_bytes());
        }
    };
    linear(&mut d, inputs);
    for v in clut {
        d.extend_from_slice(&v.to_be_bytes());
    }
    linear(&mut d, outputs);
    d
}

/// `parametricCurveType` (`para`) функция 0: Y = X^γ (ICC.1:2022 §10.18), γ — s15Fixed16
/// с округлением.
pub(crate) fn para_gamma(gamma: f64) -> Vec<u8> {
    let mut d = b"para\0\0\0\0".to_vec();
    d.extend_from_slice(&[0; 4]); // функция 0 и запас
    d.extend_from_slice(&s15(gamma));
    d
}

/// `s15Fixed16ArrayType` (`sf32`) матрицы 3×3 по строкам (ICC.1:2022 §10.22; `chad` —
/// §9.2.15).
pub(crate) fn sf32(m: &[[f64; 3]; 3]) -> Vec<u8> {
    let mut d = b"sf32\0\0\0\0".to_vec();
    for v in m.iter().flatten() {
        d.extend_from_slice(&s15(*v));
    }
    d
}

/// `multiLocalizedUnicodeType` (`mluc`) с одной записью en-US (ICC.1:2022 §10.15).
pub(crate) fn mluc(text: &str) -> Vec<u8> {
    let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut d = b"mluc\0\0\0\0".to_vec();
    d.extend_from_slice(&1u32.to_be_bytes());
    d.extend_from_slice(&12u32.to_be_bytes());
    d.extend_from_slice(b"enUS");
    d.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
    d.extend_from_slice(&28u32.to_be_bytes());
    d.extend_from_slice(&utf16);
    d
}

/// Профиль v4.2: класс, пространство данных, PCS и теги по порядку.
pub(crate) fn profile(class: &[u8; 4], space: &[u8; 4], pcs: &[u8; 4], tags: &[Tag]) -> Vec<u8> {
    profile_version(0x0420_0000, class, space, pcs, tags)
}

/// Профиль версии `version` (поле заголовка, ICC.1:2022 §7.2.4): класс, пространство
/// данных, PCS и теги по порядку.
pub(crate) fn profile_version(
    version: u32,
    class: &[u8; 4],
    space: &[u8; 4],
    pcs: &[u8; 4],
    tags: &[Tag],
) -> Vec<u8> {
    let table = 4 + 12 * tags.len();
    let mut offsets = Vec::with_capacity(tags.len());
    let mut at = 128 + table;
    for t in tags {
        offsets.push(at);
        at += t.data.len().div_ceil(4) * 4;
    }
    let size = at;
    let mut p = Vec::with_capacity(size);
    p.extend_from_slice(&(size as u32).to_be_bytes());
    p.extend_from_slice(&[0; 4]); // CMM
    p.extend_from_slice(&version.to_be_bytes()); // версия
    p.extend_from_slice(class);
    p.extend_from_slice(space);
    p.extend_from_slice(pcs);
    p.extend_from_slice(&[0; 12]); // дата и время
    p.extend_from_slice(b"acsp");
    p.extend_from_slice(&[0; 4]); // платформа
    p.extend_from_slice(&[0; 4]); // флаги
    p.extend_from_slice(&[0; 4]); // производитель устройства
    p.extend_from_slice(&[0; 4]); // модель устройства
    p.extend_from_slice(&[0; 8]); // атрибуты
    p.extend_from_slice(&[0; 4]); // намерение
    for c in D50 {
        p.extend_from_slice(&s15(c));
    }
    p.extend_from_slice(&[0; 4]); // создатель
    p.extend_from_slice(&[0; 16]); // ID
    p.extend_from_slice(&[0; 28]); // запас
    p.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    for (t, off) in tags.iter().zip(&offsets) {
        p.extend_from_slice(&t.sig);
        p.extend_from_slice(&(*off as u32).to_be_bytes());
        p.extend_from_slice(&(t.data.len() as u32).to_be_bytes());
    }
    for t in tags {
        p.extend_from_slice(&t.data);
        p.resize(p.len().div_ceil(4) * 4, 0);
    }
    p
}
