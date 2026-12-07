//! JPX (`research/24` §6.2; бриф S1-17, Р11; замер М4): пространство, разрядность и
//! выбор компонент по своему разбору коробок, разжатие `ifpdf-jpx` в строгом режиме.

use ifpdf_jpx::{Colr, Header};

use crate::{Error, JpxColor, Limits, Notes, not_ready, repair};

/// План разжатия: что отдаётся изображению.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    /// Пространство без `/ColorSpace`.
    pub color: Option<JpxColor>,
    /// Номера выходных компонент OpenJPEG, по порядку.
    pub keep: Vec<usize>,
    /// Бит на отсчёт в потоке: 1, 2, 4, 8, 16.
    pub bits: u8,
    /// Точность каждой из `keep`; отсчёт к `bits` — [`sample`].
    pub precisions: Vec<u8>,
    /// Без `pclr`, `cmap`, `cdef` (`Indexed` в словаре).
    pub raw_palette: bool,
    /// Виды, найденные по заголовку: Г, но изображение рисуется (М4).
    pub notes: Notes,
}

/// Компонент пространства профиля ICC по полю пространства заголовка (ICC.1, 7.2.6).
fn icc_components(profile: &[u8]) -> Option<usize> {
    match profile.get(16..20)? {
        b"GRAY" => Some(1),
        b"RGB " => Some(3),
        b"CMYK" => Some(4),
        _ => None,
    }
}

/// Отсчёт JPX `v` точности `p` — в отсчёт изображения `bits` бит ([`Plan::bits`]). Индекс
/// Indexed (`raw`) — как есть (ISO 32000-1 §8.6.6.3: «treat each sample value as an
/// index»); при `bits` = p — как есть. К 16 битам: p = 12 — v << 4, как у gs (K10); прочие
/// p — полная шкала round(v·65 535/(2^p − 1)): gs такие не рисует («recoverable image
/// error», `method/m_jpx_prec.py`), §7.4.9 оставляет отображение читателю — по смыслу
/// §8.9.5.2 NOTE 4 (решение координатора по повторному ревью, п. 2).
pub(crate) fn sample(v: u32, p: u8, bits: u8, raw: bool) -> u32 {
    if raw || bits != 16 || p == 16 {
        return v;
    }
    if p == 12 {
        return v << 4;
    }
    let max = (1u128 << p.min(38)) - 1;
    ((u128::from(v) * 65_535 + max / 2) / max).min(65_535) as u32
}

/// Цветовой ключ JPX (ISO 32000-1 §8.9.6.4: числа — в единицах отсчёта до `/Decode`).
/// Пара каждой компоненты готовится как у родного ключа той же разрядности p
/// ([`crate::key::pair_of`]: правило 1 бита, `& (2^p − 1)`, у Indexed — тоже), затем
/// переводится тем же отображением, что отсчёты ([`sample`]): при p ≤ 16 оно строго
/// возрастает, и «отсчёт в [min, max]» сохраняется. gs эти точности не рисует — эталон
/// битого ключа — родной путь той же разрядности. `Ok(None)` — ключ отменён; длину, знак и
/// NaN проверяет [`crate::ColorKey::new`] (числа — как есть). p > 16 вне Indexed — R7+.
pub(crate) fn key_numbers(numbers: &[f64], plan: &Plan) -> Result<Option<Vec<f64>>, Error> {
    if numbers.len() != 2 * plan.precisions.len() || numbers.iter().any(|v| v.is_nan() || *v < 0.0)
    {
        return Ok(Some(numbers.to_vec()));
    }
    let mut out = Vec::with_capacity(numbers.len());
    for (pair, &p) in numbers.chunks(2).zip(&plan.precisions) {
        let identity = plan.raw_palette || plan.bits != 16 || p == 16;
        if !identity && p > 16 {
            return Err(not_ready("JPX: colour key with a precision above 16 bits"));
        }
        let (Some(&lo), Some(&hi)) = (pair.first(), pair.get(1)) else {
            return Ok(Some(numbers.to_vec()));
        };
        let Some((lo, hi)) = crate::key::pair_of(lo, hi, p.min(16), plan.raw_palette) else {
            return Ok(None);
        };
        for v in [lo, hi] {
            out.push(if identity {
                v as f64
            } else {
                f64::from(sample(v as u32, p, plan.bits, false))
            });
        }
    }
    Ok(Some(out))
}

/// Компоненты после `cdef` в порядке выхода OpenJPEG 2.5.4 (`opj_jp2_apply_cdef`,
/// `vendor/openjpeg-2.5.4/src/lib/openjp2/jp2.c`:1329–1385): строки по порядку; цветовой
/// канал (тип 0) со связью не 0 и не 65 535 меняется местами с каналом «связь − 1»
/// (номера следующих строк — вслед). Номера альфы — места каналов, которые `cdef`
/// называет непрозрачностью (типы 1, 2): по стандарту (ISO 32000-1 §7.4.9, канал
/// непрозрачности — не цвет; решение 2026-11-29 «стандарт сильнее gs»), а не по флагам
/// OpenJPEG — у `cdef` с альфой первой OpenJPEG флаг стирает, и gs видит лишнюю
/// компоненту («Ignoring extra components», замер шага 7, М4).
fn after_cdef(mut comps: Vec<Comp>, cdef: &[ifpdf_jpx::ChannelDef]) -> (Vec<Comp>, Vec<usize>) {
    let n = comps.len();
    let mut origin: Vec<usize> = (0..n).collect();
    let mut rows: Vec<(usize, u16, u16)> = cdef
        .iter()
        .map(|d| (usize::from(d.index), d.kind, d.assoc))
        .collect();
    for i in 0..rows.len() {
        let Some(&(cn, typ, asoc)) = rows.get(i) else {
            break;
        };
        if cn >= n {
            continue;
        }
        if asoc != 0 && asoc != u16::MAX {
            let acn = usize::from(asoc - 1);
            if acn >= n {
                continue;
            }
            if cn != acn && typ == 0 {
                comps.swap(cn, acn);
                origin.swap(cn, acn);
                for row in rows.iter_mut().skip(i + 1) {
                    if row.0 == cn {
                        row.0 = acn;
                    } else if row.0 == acn {
                        row.0 = cn;
                    }
                }
            }
        }
    }
    let opacity = |channel: usize| {
        cdef.iter()
            .any(|d| usize::from(d.index) == channel && (d.kind == 1 || d.kind == 2))
    };
    let alpha = origin
        .iter()
        .enumerate()
        .filter(|(_, o)| opacity(**o))
        .map(|(i, _)| i)
        .collect();
    (comps, alpha)
}

/// Выходная компонента OpenJPEG: точность, знак, dx, dy.
type Comp = (u8, bool, u32, u32);

/// План по заголовку. `space` — компонент `/ColorSpace` словаря, если он есть.
pub(crate) fn plan(header: &Header, space: Option<usize>, indexed: bool) -> Result<Plan, Error> {
    let mut notes = Notes::default();
    if header.codestream_only {
        // Без /ColorSpace gs не рисует («error in image colour»). С /ColorSpace — по-разному
        // (М4, шаг 7): 8 × 4 — K FF везде и «invalid JPX header», `gray8_raw.j2k` 37 × 23 —
        // как тот же поток в JP2, только «unspec CS»; правило не найдено.
        return Err(match space {
            None => repair("JPX: raw J2K codestream, not drawn (M4, 'invalid JPX header')"),
            Some(_) => {
                not_ready("JPX: raw J2K codestream with /ColorSpace (M4, gs rule not found)")
            }
        });
    }
    if let Some(ihdr) = header.boxes.ihdr
        && (ihdr.width != header.width || ihdr.height != header.height)
    {
        return Err(repair("JPX: ihdr size is not equal to the codestream (M2)"));
    }
    let raw_palette = indexed && space.is_some();
    // Выходные компоненты OpenJPEG: (точность, знак, dx, dy).
    let comps: Vec<Comp> = match &header.boxes.pclr {
        Some(palette) if !raw_palette && !palette.cmap.is_empty() => palette
            .cmap
            .iter()
            .map(|&(component, kind, column)| {
                let base = header.components.get(usize::from(component));
                let (dx, dy) = base.map_or((1, 1), |c| (c.dx, c.dy));
                if kind == 1 {
                    let (bits, signed) = palette
                        .columns
                        .get(usize::from(column))
                        .copied()
                        .unwrap_or((0, false));
                    (bits, signed, dx, dy)
                } else {
                    base.map_or((0, false, dx, dy), |c| (c.precision, c.signed, dx, dy))
                }
            })
            .collect(),
        _ => header
            .components
            .iter()
            .map(|c| (c.precision, c.signed, c.dx, c.dy))
            .collect(),
    };
    let (comps, alpha) = if raw_palette {
        (comps, Vec::new())
    } else {
        after_cdef(comps, &header.boxes.cdef)
    };
    let (color, keep) = match space {
        // С `/ColorSpace` `colr` файла не действует, каналы непрозрачности — не цвет (ISO
        // 32000-1 §7.4.9; gs у 4 компонент с `colr` 16 и DeviceCMYK — мусор и «recoverable
        // image error», М4: известное расхождение).
        Some(_) => (
            None,
            (0..comps.len())
                .filter(|i| !alpha.contains(i))
                .collect::<Vec<_>>(),
        ),
        None => {
            let (color, need) = match header.boxes.colr.first() {
                None => return Err(repair("JPX without colr, not drawn (M4)")),
                Some(Colr::Enumerated(12)) => (JpxColor::Cmyk, 4),
                Some(Colr::Enumerated(16)) => (JpxColor::SRgb, 3),
                Some(Colr::Enumerated(17)) => (JpxColor::SGray, 1),
                // sYCC (IEC 61966-2-1, прил. G): YCbCr → sRGB не сделан; gs переводит
                // (`method/m_std_jpx.py`: Y 128, Cb 128, Cr 255 — как DeviceRGB (255, 37, 128)).
                Some(Colr::Enumerated(18)) => {
                    return Err(not_ready("JPX colr 18 (sYCC): YCbCr → sRGB conversion"));
                }
                // CIEJab — разрешён в PDF (ISO 32000-1 §7.4.9), не сделан; gs не рисует.
                Some(Colr::Enumerated(19)) => {
                    return Err(not_ready("JPX colr 19 (CIEJab)"));
                }
                Some(Colr::Enumerated(e @ (14 | 20 | 21 | 24))) => {
                    return Err(not_ready(format!("JPX colr {e}")));
                }
                Some(Colr::Enumerated(e)) => {
                    return Err(repair(format!("JPX: enumerated colr {e}, not drawn (M4)")));
                }
                Some(Colr::Icc(profile)) => match icc_components(profile) {
                    Some(n) => (JpxColor::Icc(profile.clone()), n),
                    None => return Err(not_ready("JPX: ICC with another colour space")),
                },
                Some(Colr::Other { method }) => {
                    return Err(not_ready(format!("JPX colr method {method}")));
                }
            };
            let channels: Vec<usize> = (0..comps.len()).filter(|i| !alpha.contains(i)).collect();
            if channels.len() < need {
                return Err(repair(
                    "JPX: fewer components than the colr space, not drawn (M4)",
                ));
            }
            if channels.len() > need {
                notes.repair("JPX: extra components without cdef: the first ones are taken (M4)");
            }
            (Some(color), channels.into_iter().take(need).collect())
        }
    };
    let mut precisions = Vec::with_capacity(keep.len());
    for &i in &keep {
        let Some(&(p, signed, dx, dy)) = comps.get(i) else {
            return Err(not_ready("JPX: component outside the header"));
        };
        if signed {
            return Err(repair("JPX: signed components, not drawn (M4)"));
        }
        if dx != 1 || dy != 1 {
            return Err(not_ready("JPX: component subsampling"));
        }
        if !(1..=38).contains(&p) {
            return Err(repair(format!(
                "JPX: precision {p} outside 1…38 (ISO 32000-1 §7.4.9), not drawn"
            )));
        }
        precisions.push(p);
    }
    let uniform = precisions
        .first()
        .copied()
        .filter(|&p| precisions.iter().all(|&q| q == p));
    // Индекс Indexed — как есть (§8.6.6.3): в 8 бит, если влезает.
    let bits = match uniform {
        Some(p @ (1 | 2 | 4 | 8 | 16)) => p,
        Some(p) if raw_palette && p < 8 => 8,
        _ => 16,
    };
    // Точность, которую gs не рисует, — по стандарту (ISO 32000-1 §7.4.9: 1…38, у
    // компонент — разная), известное расхождение (решение 2026-11-29): 12 бит с
    // `/ColorSpace` (K11), иная, чем 1, 2, 4, 8, 12, 16, и разная — «recoverable image
    // error» (М4, `method/m_jpx_prec.py`: p = 3, 5 и (1, 8, 8, 8)).
    let gs_draws = match uniform {
        Some(1 | 2 | 4 | 8 | 16) => true,
        Some(12) => space.is_none(),
        _ => false,
    };
    if !gs_draws {
        notes.by_standard(format!(
            "JPX: precision {precisions:?} is by the standard (ISO 32000-1 §7.4.9), gs does not draw it (a known discrepancy)"
        ));
    }
    Ok(Plan {
        color,
        keep,
        bits,
        precisions,
        raw_palette,
        notes,
    })
}

/// Разжатие по плану: строки кодового потока по ⌈W·n·bits/8⌉ байт одним потоком.
pub(crate) fn decode(
    data: &[u8],
    plan: &Plan,
    limits: &Limits,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    let jpx_limits = ifpdf_jpx::Limits {
        max_output_bytes: limits.image_bytes,
        max_memory: limits.codec_memory,
        max_components: 32,
    };
    let options = ifpdf_jpx::Options {
        raw_palette: plan.raw_palette,
        strict: true,
    };
    let decoded =
        ifpdf_jpx::decode(data, &jpx_limits, &options).map_err(|error| match error.kind {
            ifpdf_jpx::ErrorKind::Limit => {
                let what = if error.message.contains("codec_memory") {
                    "codec_memory"
                } else {
                    "image_bytes"
                };
                let limit = if what == "codec_memory" {
                    limits.codec_memory
                } else {
                    limits.image_bytes
                };
                crate::limit(what, limit.saturating_add(1), limit)
            }
            ifpdf_jpx::ErrorKind::Malformed => repair(format!(
                "JPX: stream did not decompress, not drawn (M4): {}",
                error.message
            )),
            ifpdf_jpx::ErrorKind::Unsupported | ifpdf_jpx::ErrorKind::Usage => {
                not_ready(format!("JPX: {}", error.message))
            }
        })?;
    // Предупреждения OpenJPEG — класс 2: gs на них молчит (TPsot==TNsot, «misplaced
    // 'cmap' box»; ревью диффа части 1, п. 2). Г у JPX — только виды М4 из `plan`.
    if decoded.warning_count > 0 {
        let first = decoded.warnings.first().cloned().unwrap_or_default();
        notes.warn(format!("JPX: OpenJPEG warning: {first}"));
    }
    let (w, h) = (
        decoded.header.width as usize,
        decoded.header.height as usize,
    );
    let planes: Vec<&Vec<i32>> = plan
        .keep
        .iter()
        .map(|&i| decoded.planes.get(i))
        .collect::<Option<_>>()
        .ok_or_else(|| not_ready("JPX: output does not match the header"))?;
    if planes.iter().any(|p| p.len() != w * h) {
        return Err(not_ready("JPX: plane is not W·H"));
    }
    let n = planes.len();
    let bits = usize::from(plan.bits);
    let row_bytes = (w * n * bits).div_ceil(8);
    let mut out = vec![0u8; row_bytes * h];
    for y in 0..h {
        let row = out
            .get_mut(y * row_bytes..(y + 1) * row_bytes)
            .unwrap_or_default();
        for x in 0..w {
            for (c, plane) in planes.iter().enumerate() {
                let v = plane.get(y * w + x).copied().unwrap_or(0).max(0) as u32;
                let p = plan.precisions.get(c).copied().unwrap_or(plan.bits);
                // Значение больше точности компоненты (запись `pclr`, T.800 I.5.3.4) — битый
                // вход; gs на таком файле жалуется (замер `m_std_jpx.py`): Г.
                if p < 32 && v >> p != 0 {
                    return Err(repair(format!(
                        "JPX: value {v} is greater than the precision of {p} bits, not drawn"
                    )));
                }
                let v = sample(v, p, plan.bits, plan.raw_palette);
                let s = x * n + c;
                match bits {
                    16 => {
                        let [hi, lo] = (v.min(65535) as u16).to_be_bytes();
                        if let Some(b) = row.get_mut(2 * s) {
                            *b = hi;
                        }
                        if let Some(b) = row.get_mut(2 * s + 1) {
                            *b = lo;
                        }
                    }
                    8 => {
                        if let Some(b) = row.get_mut(s) {
                            *b = v.min(255) as u8;
                        }
                    }
                    _ => {
                        let bit = s * bits;
                        let shift = 8 - bits - bit % 8;
                        if let Some(b) = row.get_mut(bit / 8) {
                            *b |= ((v & ((1 << bits) - 1)) << shift) as u8;
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{Notes, Plan, after_cdef, key_numbers, sample};
    use ifpdf_jpx::ChannelDef;

    fn plan(precisions: Vec<u8>, bits: u8, raw_palette: bool) -> Plan {
        Plan {
            color: None,
            keep: (0..precisions.len()).collect(),
            bits,
            precisions,
            raw_palette,
            notes: Notes::default(),
        }
    }

    /// Индекс Indexed (§8.6.6.3) — сам отсчёт при любой точности: p = 3 и 12 дают те же
    /// номера, а не сдвинутые (иначе все ненулевые — последний цвет).
    #[test]
    fn indexed_sample_is_the_index() {
        for (p, bits) in [(3u8, 8u8), (12, 16)] {
            for v in [0u32, 1, 2, 5, (1 << p) - 1] {
                assert_eq!(sample(v, p, bits, true), v, "p = {p}");
            }
        }
    }

    /// Шкала: p = 12 — v << 4 (K10); прочие — полная шкала, края 0 и 2^p − 1 → 0 и 65 535,
    /// строго возрастает.
    #[test]
    fn precision_scale() {
        assert_eq!(sample(4095, 12, 16, false), 65_520);
        // Внутренняя точка: round(4·65 535/7) = 37 449 (floor дал бы 37 448).
        assert_eq!(sample(4, 3, 16, false), 37_449);
        for p in [1u8, 3, 5, 10, 17] {
            let max = (1u32 << p) - 1;
            assert_eq!(
                (sample(0, p, 16, false), sample(max, p, 16, false)),
                (0, 65_535)
            );
            let values: Vec<u32> = (0..=max.min(4096))
                .map(|v| sample(v, p, 16, false))
                .collect();
            assert!(values.windows(2).all(|w| w[0] < w[1]) || p > 16, "p = {p}");
        }
        assert_eq!(sample(7, 3, 8, false), 7);
    }

    /// Ключ при p = 5 (§8.9.6.4): отсчёт v в [a, b] ⇔ отображённый в отображённом.
    #[test]
    fn key_at_five_bits_is_in_sample_units() {
        let five = plan(vec![5], 16, false);
        for (a, b) in [(0u32, 0u32), (3, 9), (17, 31), (31, 31)] {
            let key = key_numbers(&[f64::from(a), f64::from(b)], &five)
                .unwrap()
                .unwrap();
            for v in 0..32u32 {
                let u = f64::from(sample(v, 5, 16, false));
                assert_eq!(
                    (a..=b).contains(&v),
                    key[0] <= u && u <= key[1],
                    "[{a} {b}] v = {v}"
                );
            }
        }
        // Индекс Indexed и 8 бит — числа как есть.
        let same = |numbers: &[f64], plan: &Plan| key_numbers(numbers, plan).unwrap().unwrap();
        assert_eq!(same(&[3.0, 9.0], &plan(vec![5], 8, true)), [3.0, 9.0]);
        assert_eq!(same(&[3.0, 9.0], &plan(vec![8], 8, false)), [3.0, 9.0]);
    }

    /// Битый ключ JPX — как родной ключ той же разрядности p (короткое ревью, п. 2): JPX
    /// ключ отменён ⇔ отменён родной; иначе совпадают пары (после перевода — у JPX).
    #[test]
    fn broken_key_as_native_of_same_precision() {
        use crate::ColorKey;
        // 1-битная компонента смешанной точности (1, 8): [2 3] и [300 400] — различные вне
        // диапазона, ключ отменён (M19); [3 3] — [1 1] (M20).
        let mixed = plan(vec![1, 8], 16, false);
        for pair in [[2.0, 3.0], [300.0, 400.0], [3.0, 3.0], [0.0, 1.0]] {
            let native = ColorKey::new(&pair, 1, 1, false, false).unwrap();
            let jpx = key_numbers(&[pair[0], pair[1], 0.0, 255.0], &mixed).unwrap();
            assert_eq!(native.is_none(), jpx.is_none(), "{pair:?}");
            if let Some(jpx) = jpx {
                let native = crate::key::pair_of(pair[0], pair[1], 1, false).unwrap();
                let back = |v: u64| f64::from(sample(v as u32, 1, 16, false));
                assert_eq!(jpx[..2], [back(native.0), back(native.1)], "{pair:?}");
            }
        }
        // Indexed p = 3: [5 200] → 200 & 7 = 0, min > max — ключа нет, как у родного 3 бит
        // (прежде & 255 прятал индексы 5…200).
        let indexed = plan(vec![3], 8, true);
        let jpx = key_numbers(&[5.0, 200.0], &indexed).unwrap().unwrap();
        assert_eq!(
            ColorKey::new(&jpx, 8, 1, true, false).unwrap(),
            None,
            "{jpx:?}"
        );
        assert_eq!(
            ColorKey::new(&[5.0, 200.0], 3, 1, true, false).unwrap(),
            None
        );
    }

    fn def(index: u16, kind: u16, assoc: u16) -> ChannelDef {
        ChannelDef { index, kind, assoc }
    }

    /// Порядок компонент — как у OpenJPEG (обмен цветового канала с «связь − 1»), номера
    /// непрозрачности — по типу канала `cdef` (T.800 I.5.3.6), где бы он ни стоял:
    /// серое + альфа и альфа + серое дают один цвет и одну непрозрачность.
    #[test]
    fn opacity_by_channel_type() {
        let comps = vec![(8u8, false, 1u32, 1u32), (7, false, 1, 1)];
        let (order, alpha) = after_cdef(comps.clone(), &[def(0, 0, 1), def(1, 1, 0)]);
        assert_eq!((order, alpha), (comps.clone(), vec![1]));
        // Альфа первой: OpenJPEG меняет местами 0 и 1 — цвет (точность 7) на месте 0.
        let (order, alpha) = after_cdef(comps.clone(), &[def(0, 1, 0), def(1, 0, 1)]);
        assert_eq!(order, vec![comps[1], comps[0]]);
        assert_eq!(alpha, vec![1]);
        // Непрозрачность «с предумножением» (тип 2) — тоже не цвет.
        let (_, alpha) = after_cdef(comps.clone(), &[def(0, 0, 1), def(1, 2, 0)]);
        assert_eq!(alpha, vec![1]);
        // Без непрозрачности — пусто.
        let (_, alpha) = after_cdef(comps, &[def(0, 0, 1), def(1, 0, 2)]);
        assert!(alpha.is_empty());
    }
}
