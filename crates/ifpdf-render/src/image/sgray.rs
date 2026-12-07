//! JPX `colr` 17 (серое) без `/ColorSpace` (бриф S1-17, Р11): gs переводит серое своим
//! профилем, а не рецептом, поэтому перевод — таблица чёрного ящика «серое → 4 пластины»
//! `data/jpx-sgray.tsv`, снятая с gs 10.08.0 под рецептом S1-15 (`method/m4_colr.py`,
//! замер М4). Таблица верна только при профиле вывода рецепта (`ISOcoated_v2_bas.ICC`):
//! выбор — по равенству байтов профиля вывода [`Options::profiles`](crate::Options).
//!
//! Замер М4: вход таблицы — число после `/Decode` (у `[1 0]` выход отражён); 8 бит — 256
//! входов; `tiffsep` = `psdcmyk16` >> 8 у всех строк; `/Intent` словаря и `ri` состояния
//! меняют выход — по таблице на намерение. 16 бит gs различает 32 359 выходов, и вход —
//! не старший байт: R7+.

use std::sync::OnceLock;

use ifpdf_color::Intent;

const TABLE: &str = include_str!("../../data/jpx-sgray.tsv");

/// Профиль вывода рецепта S1-15 (`crates/ifpdf-color/profiles/gsref.txt`).
pub(crate) const RECIPE_OUTPUT: &[u8] =
    include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// RGB рецепта: `colr` 16 — ICCBased с ним (Р11), у gs равно `DeviceRGB` при нём (М4).
pub(crate) const RECIPE_RGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");

/// Значения C, M, Y, K (16 бит) на вход 0…255.
pub(crate) type Table = [[u16; 4]; 256];

const INTENTS: [Intent; 4] = [
    Intent::Perceptual,
    Intent::RelativeColorimetric,
    Intent::Saturation,
    Intent::AbsoluteColorimetric,
];

fn name(intent: Intent) -> &'static str {
    match intent {
        Intent::Perceptual => "Perceptual",
        Intent::RelativeColorimetric => "RelativeColorimetric",
        Intent::Saturation => "Saturation",
        Intent::AbsoluteColorimetric => "AbsoluteColorimetric",
    }
}

/// Таблица намерения `intent`.
pub(crate) fn table(intent: Intent) -> &'static Table {
    static TABLES: OnceLock<Box<[Table; 4]>> = OnceLock::new();
    let tables = TABLES.get_or_init(|| Box::new(parse(TABLE)));
    let [perceptual, relative, saturation, absolute] = &**tables;
    match intent {
        Intent::Perceptual => perceptual,
        Intent::RelativeColorimetric => relative,
        Intent::Saturation => saturation,
        Intent::AbsoluteColorimetric => absolute,
    }
}

/// Разбор файла: строки «намерение, вход, C M Y K»; неполный файл — ошибка сборки
/// теста (`tests` ниже), а не рендера.
fn parse(text: &str) -> [Table; 4] {
    let mut out = [[[0u16; 4]; 256]; 4];
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let mut fields = line.split('\t');
        let (Some(intent), Some(input), Some(values)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(i) = INTENTS.iter().position(|&k| name(k) == intent) else {
            continue;
        };
        let Ok(input) = input.parse::<usize>() else {
            continue;
        };
        let Some(slot) = out.get_mut(i).and_then(|t| t.get_mut(input)) else {
            continue;
        };
        for (v, text) in slot.iter_mut().zip(values.split(' ')) {
            *v = text.parse().unwrap_or(0);
        }
    }
    out
}

/// Вход таблицы для числа `f` 8-битного отсчёта после `/Decode` («тождество» или
/// «инверсия», §3.2: f = байт · f32(1/255)).
pub(crate) fn input(f: f32) -> usize {
    (f64::from(f) * 255.0).round().clamp(0.0, 255.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Файл полон: 4 намерения × 256 входов, у каждого — 4 числа; крайние строки — как
    /// в выводе замера (вход 0 — C M Y K, отличные от 0; вход 255 — белое, 0).
    #[test]
    fn table_is_complete() {
        let mut seen = [[false; 256]; 4];
        for line in TABLE
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let f: Vec<&str> = line.split('\t').collect();
            assert_eq!(f.len(), 3, "{line}");
            let i = INTENTS
                .iter()
                .position(|&k| name(k) == f[0])
                .expect("намерение");
            let input: usize = f[1].parse().unwrap();
            assert_eq!(f[2].split(' ').count(), 4, "{line}");
            assert!(!seen[i][input], "повтор {line}");
            seen[i][input] = true;
        }
        assert!(seen.iter().all(|s| s.iter().all(|&b| b)));
        let relative = table(Intent::RelativeColorimetric);
        assert!(relative[0].iter().all(|&v| v > 0));
        assert_eq!(relative[255], [0; 4]);
    }

    /// Вход — байт отсчёта и после «инверсии»: f = b·f32(1/255) даёт b у всех 256.
    #[test]
    fn input_round_trips_bytes() {
        for b in 0..=255u8 {
            let f = f32::from(b) * (1.0f32 / 255.0);
            assert_eq!(input(f), usize::from(b));
            assert_eq!(input(1.0 - f), 255 - usize::from(b));
        }
    }
}
