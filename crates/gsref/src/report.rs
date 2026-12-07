//! Отчёт прогона (бриф, Р10): `report.json` (полный и детерминированный), `report.md`
//! (сводка) и вырезки настоящих областей.
//!
//! Стенд не читает `/Info` и не пишет текст вывода gs; входы с меткой называются меткой.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::arbiter::Decision;
use crate::classes::{COMPOSITE, Presence, UnitResult, UnitResults, Verdict};
use crate::run::{DpiResult, Outcome, PageResult};
use crate::side::RefusalKind;
use crate::{Bits, Error, Recipe, Rendered, Samples, Thresholds, hex, inks};

/// Формат `report.json`.
pub const FORMAT: &str = "gsref-report-1";

/// Код итога «gs полосами» в отчёте (Н5).
const BANDS: &str = "gs.bands";
/// Вырезок на прогон не больше.
pub const MAX_CROPS: usize = 200;
/// Окно вырезки, пикселей по стороне.
pub(crate) const WINDOW: u32 = 64;
/// Увеличение вырезки.
const ZOOM: u32 = 8;

/// Окно вокруг настоящей области: отсчёты стороны и эталона по каналам единицы.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// Номер единицы в `UnitResults::units`.
    pub unit: usize,
    /// Номер области среди крупнейших (с 0).
    pub k: usize,
    pub width: u32,
    pub height: u32,
    pub bits: Bits,
    pub rgb: bool,
    /// Каналы — C, M, Y, K композита (бриф S1-16, Р14).
    pub cmyk: bool,
    pub side: Vec<Vec<u16>>,
    pub reference: Vec<Vec<u16>>,
}

/// Окна вырезок для крупнейших настоящих областей (до 8 на единицу).
pub fn windows(side: &Rendered, reference: &Rendered, results: &UnitResults) -> Vec<Window> {
    let mut out = Vec::new();
    for (u, unit) in results.units.iter().enumerate() {
        if unit.regions.is_empty() {
            continue;
        }
        let rgb = unit.presence == Presence::Both && unit.name == b"RGB" && side.rgb.is_some();
        // Композит — всегда последняя единица и только при композите у обеих сторон.
        let cmyk = u + 1 == results.units.len()
            && unit.name == COMPOSITE
            && side.composite.is_some()
            && reference.composite.is_some();
        let channels = |r: &Rendered| -> Vec<Option<(Samples, u32)>> {
            if cmyk {
                let cmyk = r.composite.as_ref().map_or(&[][..], |c| c.cmyk.as_slice());
                (0..4)
                    .map(|k| {
                        let plane = cmyk.iter().skip(k).step_by(4).copied().collect();
                        Some((Samples::U8(plane), r.width))
                    })
                    .collect()
            } else if rgb {
                r.rgb
                    .iter()
                    .flatten()
                    .map(|p| Some((p.ink.clone(), r.width)))
                    .collect()
            } else {
                vec![
                    r.plates
                        .iter()
                        .find(|p| p.name == unit.name)
                        .map(|p| (p.ink.clone(), r.width)),
                ]
            }
        };
        let (own, theirs) = (channels(side), channels(reference));
        for (k, region) in unit.regions.iter().enumerate() {
            let [x0, y0, x1, y1] = region.bbox;
            let cx = (x0 + x1) / 2;
            let cy = (y0 + y1) / 2;
            let w = WINDOW.min(results.width);
            let h = WINDOW.min(results.height);
            let left = cx.saturating_sub(w / 2).min(results.width - w);
            let top = cy.saturating_sub(h / 2).min(results.height - h);
            let cut = |planes: &[Option<(Samples, u32)>]| -> Vec<Vec<u16>> {
                planes
                    .iter()
                    .map(|plane| {
                        let mut values = Vec::with_capacity((w * h) as usize);
                        for y in top..top + h {
                            for x in left..left + w {
                                let v = plane.as_ref().map_or(0, |(ink, stride)| {
                                    let i = (y * stride + x) as usize;
                                    match ink {
                                        Samples::U8(v) => v.get(i).map_or(0, |&s| u16::from(s)),
                                        Samples::U16(v) => v.get(i).copied().unwrap_or(0),
                                    }
                                });
                                values.push(v);
                            }
                        }
                        values
                    })
                    .collect()
            };
            out.push(Window {
                unit: u,
                k,
                width: w,
                height: h,
                bits: if cmyk { Bits::Eight } else { side.bits },
                rgb,
                cmyk,
                side: cut(&own),
                reference: cut(&theirs),
            });
        }
    }
    out
}

/// Сведения о прогоне для отчёта.
pub struct Meta<'a> {
    /// `ref` или `run`.
    pub command: &'a str,
    pub side: Option<String>,
    pub manifest: [u8; 32],
    pub warnings: Vec<String>,
    pub recipes: &'a [Recipe],
    pub thresholds: &'a Thresholds,
    /// Пределы и настройки прогона не по умолчанию (ревью диффа посадки 1 S1-36, Ж2): в
    /// `report.json` — ключом `settings`, только если не пусто, чтобы прежние отчёты
    /// остались побайтно.
    pub settings: serde_json::Map<String, Value>,
}

/// Время прогона: в `report.md`, не в `report.json`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub total: Duration,
    pub gs: Duration,
    pub gs_runs: u64,
    pub cache_hits: u64,
}

/// Число с 6 знаками после точки.
fn fixed(value: f64) -> Value {
    let rounded = (value * 1e6).round() / 1e6;
    serde_json::Number::from_f64(rounded).map_or(Value::Null, Value::Number)
}

fn unit_json(unit: &UnitResult) -> Value {
    let hashes = |list: &[[u8; 32]]| list.iter().map(|h| hex(h)).collect::<Vec<_>>();
    let mut value = json!({
        "name": inks::encode(&unit.name),
        "presence": match unit.presence {
            Presence::Both => "both",
            Presence::SideOnly => "side_only",
            Presence::ReferenceOnly => "reference_only",
        },
        "n": unit.n,
        "diff": unit.diff,
        "rounding": unit.rounding,
        "shift": unit.shift,
        "shift_plus": unit.shift_plus,
        "shift_minus": unit.shift_minus,
        "page_bias": u8::from(unit.page_bias),
        "biased_groups": unit.biased_groups.len(),
        "biased_group_list": unit.biased_groups.iter().map(|g| [g.size, g.plus, g.minus]).collect::<Vec<_>>(),
        "real": unit.real,
        "real_comps": unit.real_comps,
        "real_big": unit.real_big,
        "real_maxd": unit.real_maxd,
        "ink_ours": unit.ink_ours,
        "ink_ref": unit.ink_ref,
        "ink_rel": fixed(unit.ink_ours.abs_diff(unit.ink_ref) as f64 / (unit.ink_ref.max(1)) as f64),
        "marks": {
            "systematic_rounding": unit.marks.systematic_rounding,
            "scattered_bias": unit.marks.scattered_bias,
            "ink": unit.marks.ink,
            "wide16": unit.marks.wide16,
        },
        "regions": unit.regions.iter().map(|r| json!({
            "bbox": r.bbox,
            "area": r.area,
            "max_delta": r.max_delta,
            "ink_delta": r.ink_delta,
        })).collect::<Vec<_>>(),
        "hash_side": hashes(&unit.hash_side),
        "hash_ref": hashes(&unit.hash_ref),
    });
    // «Плавный цвет» (Р12 S1-19) — только при маске: без неё отчёт прежний.
    if !unit.smooth.is_empty()
        && let Some(map) = value.as_object_mut()
    {
        map.insert(
            "smooth".into(),
            unit.smooth
                .iter()
                .map(|s| {
                    json!({
                        "source": s.source.code(),
                        "threshold": s.threshold,
                        "mask": s.mask,
                        "smooth": s.smooth,
                        "above": s.above,
                        "over": s.over,
                        "spots": s.spots,
                        "spot_max": s.spot_max,
                        "edge_shift": s.edge_shift,
                        "edge_smooth": s.edge_smooth,
                        "edge_crack": s.edge_crack,
                        "max_delta": s.max_delta,
                        "at_max": s.at_max,
                        "histogram": s.histogram.iter().map(|(d, n)| [u64::from(*d), *n]).collect::<Vec<_>>(),
                    })
                })
                .collect(),
        );
    }
    // Знаковый тест класса «край сглаживания» (S1-21, Р13) — только при сглаживании:
    // без него отчёт прежний; на итог не влияет (DECISIONS 2026-11-30).
    if let Some(sign) = &unit.marks.aa_sign
        && let Some(map) = value.as_object_mut()
    {
        map.insert(
            "aa_sign".into(),
            json!({
                "plus": sign.plus,
                "minus": sign.minus,
                "whole_fails": sign.whole_fails,
                "groups": sign.groups,
                "failed": sign.failed,
            }),
        );
    }
    value
}

fn dpi_json(result: &DpiResult) -> Value {
    let mut entry = json!({
        "dpi": result.dpi,
        "recipe_key": result.key,
        "verdict": result.verdict().map(Verdict::code),
        "gs_complaint": result.complaint,
    });
    let Some(object) = entry.as_object_mut() else {
        return entry;
    };
    // Кадр эталона и арбитр (S1-36, Р8) — только у кадра `single`: отчёт прежнего рецепта
    // прежний.
    if let Some(note) = result.frame {
        object.insert(
            "frame".into(),
            json!({
                "reference": note.reference.name(),
                "over_budget": note.over_budget,
                "arbiter": note.arbiter.map(Decision::code),
                "single_incomplete": note.single_incomplete,
            }),
        );
        // Эталон по пластинам (вопрос 2) — только не 0.
        if note.plates_single > 0
            && let Some(Value::Object(frame)) = object.get_mut("frame")
        {
            frame.insert("plates_single".into(), json!(note.plates_single));
        }
    }
    match &result.outcome {
        Outcome::Built { size, bits, planes } => {
            object.insert("status".into(), json!("reference"));
            object.insert("ref_size".into(), json!([size.0, size.1]));
            object.insert("bits".into(), json!(bits.depth()));
            object.insert(
                "planes".into(),
                json!(
                    planes
                        .iter()
                        .map(|(name, hash)| json!({"name": inks::encode(name), "hash": hex(hash)}))
                        .collect::<Vec<_>>()
                ),
            );
        }
        Outcome::NoReference(code) => {
            object.insert("status".into(), json!("no_reference"));
            object.insert("code".into(), json!(code));
        }
        Outcome::Banded => {
            object.insert("status".into(), json!("banded"));
            object.insert("code".into(), json!(BANDS));
        }
        Outcome::Refused(refusal) => {
            object.insert(
                "status".into(),
                json!(match refusal.kind {
                    RefusalKind::NotReady => "not_ready",
                    RefusalKind::Failed => "side_refusal",
                }),
            );
            object.insert("code".into(), json!(refusal.reason));
        }
        Outcome::Compared(results) => {
            object.insert("status".into(), json!("compared"));
            object.insert("refusal".into(), json!(results.refusal));
            object.insert(
                "ref_size".into(),
                json!([results.ref_size.0, results.ref_size.1]),
            );
            object.insert(
                "side_size".into(),
                json!([results.side_size.0, results.side_size.1]),
            );
            object.insert("dims_equal".into(), json!(u8::from(results.size_equal)));
            object.insert("plates_equal".into(), json!(u8::from(results.plates_equal)));
            // Счёт «по стандарту» стороны (S1-24) — только если он есть: отчёт без него
            // прежний.
            if result.by_standard > 0 {
                object.insert("by_standard".into(), json!(result.by_standard));
            }
            // Подстановка невстроенных простых шрифтов вне карты (бриф S1-41, Р6) — только
            // если она была: отчёт без неё прежний.
            if result.substituted > 0 {
                object.insert("substituted".into(), json!(result.substituted));
            }
            // Итог рендера в режиме gs — только если он сверялся.
            if let Some(gs) = result.gs_mode {
                object.insert("gs_mode".into(), json!(gs.code()));
            }
            // Итог сверки с эталоном-двойником (`research/25` §24) — только если она была.
            if let Some(twin) = result.twin {
                object.insert("twin".into(), json!(twin.code()));
            }
            // Подстановка невстроенных CID-шрифтов (бриф S1-41, Р8): имена, двойник с её
            // TTF и причина, по которой двойник не принят, — только если они есть.
            if !result.cid_fonts.is_empty() {
                object.insert("cid_fonts".into(), json!(result.cid_fonts));
            }
            if result.twin_cid {
                object.insert("twin_cid".into(), json!(true));
            }
            // Символьная подстановка `Symbol` и `ZapfDingbats` (бриф S1-74, П2, Р2): имена
            // карты и двойник с её программами — только если они есть.
            if !result.symbol_fonts.is_empty() {
                object.insert("symbol_fonts".into(), json!(result.symbol_fonts));
            }
            if result.twin_symbol {
                object.insert("twin_symbol".into(), json!(true));
            }
            if let Some(code) = result.twin_refusal {
                object.insert("twin_refusal".into(), json!(code));
            }
            // Итог «по стандарту» (бриф S1-39, Р6): итог сравнения рендера режима стандарта
            // (до режима gs и двойника) и `diff` — сумма отличий по единицам (пластины и
            // композит), как в `report.md`, — и виды, открывшие ворота режима gs, — только
            // у него и только непустые: отчёт прочих разрешений прежний.
            if result.verdict() == Some(Verdict::Standard) {
                object.insert(
                    "standard_side".into(),
                    json!({
                        "verdict": results.verdict().code(),
                        "diff": totals(results).diff,
                    }),
                );
                if !result.gate.is_empty() {
                    object.insert("gate".into(), json!(result.gate));
                }
            }
            object.insert(
                "units".into(),
                json!(results.units.iter().map(unit_json).collect::<Vec<_>>()),
            );
        }
    }
    entry
}

/// Задач с однопроходным эталоном «неполон» (`gs.single_incomplete`, S1-36, Р8 (б)).
pub fn single_incomplete(pages: &[PageResult]) -> usize {
    pages
        .iter()
        .flat_map(|p| &p.dpis)
        .filter(|d| d.frame.is_some_and(|f| f.single_incomplete))
        .count()
}

/// Раздел «Сверка с gs на 600 dpi и выше» (S1-36, Р8): эталон, арбитр, время и пик RSS
/// gs и стороны — только в `report.md`.
fn frame_section(out: &mut String, pages: &[PageResult]) {
    let rows: Vec<(&PageResult, &DpiResult)> = pages
        .iter()
        .flat_map(|p| p.dpis.iter().map(move |d| (p, d)))
        .filter(|(_, d)| d.frame.is_some())
        .collect();
    if rows.is_empty() {
        return;
    }
    let mb = |b: u64| (b as f64 / 1e6).round() as u64;
    out.push_str(&format!(
        "## Сверка с gs на 600 dpi и выше

`gs.single_incomplete`: {}.

",
        single_incomplete(pages)
    ));
    out.push_str(
        "| Вход | Стр. | dpi | Итог | Эталон | За бюджетом | Арбитр | Сторона против полос | Неполон | Эталон, с | gs RSS, МБ | Сторона, с | RSS стороны, МБ |
",
    );
    out.push_str(
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|
",
    );
    for (page, d) in rows {
        let Some(note) = d.frame else { continue };
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |
",
            page.name.replace('|', "\\|"),
            page.page,
            d.dpi,
            d.verdict().map_or("эталон есть", Verdict::russian),
            match note.plates_single {
                0 => note.reference.name().to_string(),
                n => format!("{} ({n} пл. single)", note.reference.name()),
            },
            if note.over_budget { "да" } else { "—" },
            note.arbiter.map_or("—", Decision::code),
            note.side_bands.map_or("—", Verdict::russian),
            if note.single_incomplete {
                "да"
            } else {
                "—"
            },
            seconds(d.times.reference),
            mb(d.times.gs_rss),
            seconds(d.times.side),
            mb(d.times.side_rss),
        ));
    }
    out.push('\n');
}

/// Раздел «По стандарту» (S1-24): разрешения с итогом «по стандарту» — сторона нарисовала
/// по стандарту там, где gs иначе, и разница с эталоном этим объяснена; без них — «Нет».
fn standard_section(out: &mut String, pages: &[PageResult]) {
    out.push_str(
        "## По стандарту

",
    );
    let rows: Vec<(&PageResult, &DpiResult, PageTotals)> = pages
        .iter()
        .flat_map(|p| p.dpis.iter().map(move |d| (p, d)))
        .filter(|(_, d)| d.verdict() == Some(Verdict::Standard))
        .filter_map(|(p, d)| match &d.outcome {
            Outcome::Compared(r) => Some((p, d, totals(r))),
            _ => None,
        })
        .collect();
    if rows.is_empty() {
        out.push_str(
            "Нет.

",
        );
        return;
    }
    out.push_str(
        "Сторона нарисовала по стандарту там, где gs иначе (счёт стороны больше 0), а её \
         рендер в режиме gs побайтно равен эталону, или gs подгоняет страницу под формат, а \
         рендер стороны побайтно равен эталону-двойнику без подгонки (`twin`): разница с \
         эталоном объяснена, не «расхождение».\n\n",
    );
    out.push_str("| Вход | Стр. | dpi | Объектов по стандарту | Отличий | Настоящих |\n");
    out.push_str("|---|---|---|---|---|---|\n");
    for (page, d, t) in rows {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            page.name.replace('|', "\\|"),
            page.page,
            d.dpi,
            d.by_standard,
            t.diff,
            t.real
        ));
    }
    out.push('\n');
}

/// Раздел «По решению» (бриф S1-41, Р8; бриф S1-74, П2, Р2): разрешения с итогом «по
/// решению» — страница, dpi, подставленные CID-шрифты и символьные шрифты (`Symbol`,
/// `ZapfDingbats`); затем разрешения с такой подстановкой и другим итогом — итог двойника,
/// причина, по которой он не принят, или «—», если двойник не строился (в том числе
/// символьный двойник у рецепта без карты шрифтов).
fn decision_section(out: &mut String, pages: &[PageResult]) {
    out.push_str("## По решению\n\n");
    let rows: Vec<(&PageResult, &DpiResult)> = pages
        .iter()
        .flat_map(|p| p.dpis.iter().map(move |d| (p, d)))
        .filter(|(_, d)| {
            (!d.cid_fonts.is_empty() || !d.symbol_fonts.is_empty())
                && matches!(d.outcome, Outcome::Compared(_))
        })
        .collect();
    if rows.is_empty() {
        out.push_str("Нет.\n\n");
        return;
    }
    let fonts = |d: &DpiResult| {
        d.cid_fonts
            .iter()
            .chain(&d.symbol_fonts)
            .map(|n| format!("/{n}"))
            .collect::<Vec<_>>()
            .join(", ")
            .replace('|', "\\|")
    };
    let (decided, other): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|(_, d)| d.verdict() == Some(Verdict::Decision));
    if !decided.is_empty() {
        out.push_str(
            "Сторона подставила невстроенный CID-шрифт своим TTF (решение Ильи 2026-12-01), а \
             её рендер побайтно равен эталону-двойнику — gs с тем же TTF \
             (`-sCIDFSubstFont`), или подставила невстроенные Symbol или ZapfDingbats своей \
             программой Type 1, а её рендер побайтно равен двойнику — gs с той же программой \
             в карте: разница с эталоном — выбор шрифта, не «расхождение».\n\n",
        );
        out.push_str("| Вход | Стр. | dpi | Подставлены | Отличий от эталона |\n");
        out.push_str("|---|---|---|---|---|\n");
        for (page, d) in &decided {
            let diff = match &d.outcome {
                Outcome::Compared(r) => totals(r).diff,
                _ => 0,
            };
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                page.name.replace('|', "\\|"),
                page.page,
                d.dpi,
                fonts(d),
                diff
            ));
        }
        out.push('\n');
    }
    if !other.is_empty() {
        out.push_str(
            "Подстановка (CID или Symbol/ZapfDingbats) с другим итогом: рендер равен эталону, \
             двойник не равен (итог двойника), не принят (причина; итог прежний) или не \
             строился (рецепт без карты шрифтов, `png16m`).\n\n",
        );
        out.push_str("| Вход | Стр. | dpi | Подставлены | Итог | Двойник |\n");
        out.push_str("|---|---|---|---|---|---|\n");
        for (page, d) in &other {
            let twin = match (d.twin, d.twin_refusal) {
                (Some(twin), _) => twin.russian().to_string(),
                (None, Some(code)) => format!("не принят: `{code}`"),
                (None, None) => "—".to_string(),
            };
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                page.name.replace('|', "\\|"),
                page.page,
                d.dpi,
                fonts(d),
                d.verdict().map_or("—", Verdict::russian),
                twin
            ));
        }
        out.push('\n');
    }
}

/// `report.json`: порядок входа, без времени, числа целые или с 6 знаками.
pub fn json(meta: &Meta<'_>, pages: &[PageResult]) -> String {
    let first = meta.recipes.first();
    let t = meta.thresholds;
    let value = json!({
        "format": FORMAT,
        "command": meta.command,
        "side": meta.side,
        "manifest": hex(&meta.manifest),
        "manifest_warnings": meta.warnings,
        "recipe": {
            "device": first.map(|r| r.device.name()),
            "box": first.map(|r| r.page_box.name()),
            "annots": first.map(|r| r.annots.name()),
            "aa": first.map(|r| r.aa),
            "dpi": meta.recipes.iter().map(|r| r.dpi).collect::<Vec<_>>(),
            "keys": meta.recipes.iter().map(|r| json!({"dpi": r.dpi, "key": r.key(), "canonical": r.canonical()})).collect::<Vec<_>>(),
        },
        "thresholds": {
            "size": t.size,
            "rounding": t.rounding,
            "shift_radius": t.shift_radius,
            "sign_group": t.sign_group,
            "sign_k": fixed(t.sign_k),
            "sign_c": fixed(t.sign_c),
            "rounding_region": t.rounding_region,
            "ink": fixed(t.ink),
            "scatter_radius": t.scatter_radius,
            "wide16": t.wide16,
        },
        "pages": pages.iter().map(|page| json!({
            "input": page.name,
            "line": page.line,
            "sha256": page.sha256.map(|s| hex(&s)),
            "page": page.page,
            "tags": page.tags,
            "verdict": page.verdict().map(Verdict::code),
            "only_72dpi": page.only_72(),
            "dpi": page.dpis.iter().map(dpi_json).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    // Счёт `gs.single_incomplete` (S1-36, Р8 (б)) — только не 0: отчёт прежних стендов
    // прежний.
    let incomplete = single_incomplete(pages);
    let mut value = value;
    if incomplete > 0
        && let Some(map) = value.as_object_mut()
    {
        map.insert("gs_single_incomplete".into(), json!(incomplete));
    }
    if !meta.settings.is_empty()
        && let Some(map) = value.as_object_mut()
    {
        map.insert("settings".into(), Value::Object(meta.settings.clone()));
    }
    let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
    text.push('\n');
    text
}

// ---------- report.md ----------

/// Целое с пробелами между тысячами: `22 472 832`.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (k, c) in digits.chars().enumerate() {
        if k > 0 && (digits.len() - k).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Число с `places` знаками и запятой.
fn decimal(value: f64, places: usize) -> String {
    format!("{value:.places$}").replace('.', ",")
}

fn percent(part: u64, whole: u64) -> String {
    decimal(100.0 * part as f64 / whole.max(1) as f64, 1)
}

/// Медиана как `statistics.median`: среднее двух средних при чётном числе.
fn median(sorted: &[f64]) -> Option<f64> {
    let n = sorted.len();
    if n == 0 {
        return None;
    }
    let mid = sorted.get(n / 2).copied()?;
    if n % 2 == 1 {
        Some(mid)
    } else {
        Some((sorted.get(n / 2 - 1).copied()? + mid) / 2.0)
    }
}

/// 75-й процентиль — элемент `x[⌊3n/4⌋]` отсортированного ряда.
fn p75(sorted: &[f64]) -> Option<f64> {
    sorted.get(3 * sorted.len() / 4).copied()
}

fn sorted(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    values
}

/// Сумма по единицам страницы при одном разрешении.
#[derive(Default)]
struct PageTotals {
    n: u64,
    diff: u64,
    rounding: u64,
    shift: u64,
    shift_plus: u64,
    shift_minus: u64,
    real: u64,
    real_maxd: u32,
    page_bias: bool,
    biased_groups: usize,
    ink_ours: u64,
    ink_ref: u64,
    systematic_rounding: usize,
    scattered_bias: usize,
    ink_marks: usize,
    wide16: u64,
    /// Единиц с маской «плавного цвета».
    smooth_units: usize,
    smooth_mask: u64,
    smooth: u64,
    /// Выше порога: в допуске и сверх него; «сдвиг на краю» M патчей.
    smooth_above: u64,
    smooth_over: u64,
    smooth_edge: u64,
    smooth_edge_smooth: u64,
    smooth_edge_crack: u64,
    /// Пятен кандидатов допуска и пикселей в наибольшем.
    smooth_spots: u64,
    smooth_spot_max: u64,
    /// Наибольшая |Δ| в M и пикселей на ней.
    smooth_max: u32,
    smooth_at_max: u64,
}

fn totals(results: &UnitResults) -> PageTotals {
    let mut t = PageTotals::default();
    for unit in &results.units {
        t.n += unit.n;
        t.diff += unit.diff;
        t.rounding += unit.rounding;
        t.shift += unit.shift;
        t.shift_plus += unit.shift_plus;
        t.shift_minus += unit.shift_minus;
        t.real += unit.real;
        t.real_maxd = t.real_maxd.max(unit.real_maxd);
        t.page_bias |= unit.page_bias;
        t.biased_groups += unit.biased_groups.len();
        t.ink_ours += unit.ink_ours;
        t.ink_ref += unit.ink_ref;
        t.systematic_rounding += unit.marks.systematic_rounding;
        t.scattered_bias += unit.marks.scattered_bias;
        t.ink_marks += usize::from(unit.marks.ink);
        t.wide16 += unit.marks.wide16.unwrap_or(0);
        t.smooth_units += usize::from(!unit.smooth.is_empty());
        for s in &unit.smooth {
            t.smooth_mask += s.mask;
            t.smooth += s.smooth;
            if s.over {
                t.smooth_over += s.above;
            } else {
                t.smooth_above += s.above;
            }
            t.smooth_edge += s.edge_shift;
            t.smooth_edge_smooth += s.edge_smooth;
            t.smooth_edge_crack += s.edge_crack;
            t.smooth_spots += s.spots;
            t.smooth_spot_max = t.smooth_spot_max.max(s.spot_max);
            if s.max_delta > t.smooth_max || t.smooth_at_max == 0 {
                (t.smooth_max, t.smooth_at_max) = (s.max_delta, s.at_max);
            } else if s.max_delta == t.smooth_max {
                t.smooth_at_max += s.at_max;
            }
        }
    }
    t
}

fn summary_table(out: &mut String, dpi: u32, compared: &[(&PageResult, &UnitResults)]) {
    let all: Vec<PageTotals> = compared.iter().map(|(_, r)| totals(r)).collect();
    let sum = |f: fn(&PageTotals) -> u64| all.iter().map(f).sum::<u64>();
    let n = sum(|t| t.n);
    let diff = sum(|t| t.diff);
    let rounding = sum(|t| t.rounding);
    let shift = sum(|t| t.shift);
    let real = sum(|t| t.real);
    // Итог разрешения — с учётом счёта «по стандарту» (S1-24), если страница его знает.
    let verdict = |page: &PageResult, r: &UnitResults| {
        page.dpis
            .iter()
            .find(|d| d.dpi == dpi)
            .and_then(DpiResult::verdict)
            .unwrap_or_else(|| r.verdict())
    };
    let count = |v: Verdict| compared.iter().filter(|(p, r)| verdict(p, r) == v).count();
    let fractions = sorted(
        all.iter()
            .map(|t| t.real as f64 / t.n.max(1) as f64)
            .collect(),
    );
    let inks = sorted(
        all.iter()
            .map(|t| t.ink_ours.abs_diff(t.ink_ref) as f64 / t.ink_ref.max(1) as f64)
            .collect(),
    );
    let maxd = sorted(
        all.iter()
            .filter(|t| t.real > 0)
            .map(|t| f64::from(t.real_maxd))
            .collect(),
    );
    let pair = |values: &[f64], places: usize| match (median(values), p75(values)) {
        (Some(m), Some(p)) => format!("{} / {}", decimal(m, places), decimal(p, places)),
        _ => "—".into(),
    };
    out.push_str(&format!("### {dpi} dpi\n\n| | {dpi} dpi |\n|---|---|\n"));
    let rows = [
        ("Страниц сравнено", compared.len().to_string()),
        ("Пикселей общей части", grouped(n)),
        (
            "Отличается",
            format!("{} ({} %)", grouped(diff), percent(diff, n)),
        ),
        (
            "— округление",
            format!(
                "{} ({} % отличий)",
                grouped(rounding),
                percent(rounding, diff)
            ),
        ),
        (
            "— сдвиг (+ / −)",
            format!(
                "{} ({} / {})",
                grouped(shift),
                grouped(sum(|t| t.shift_plus)),
                grouped(sum(|t| t.shift_minus))
            ),
        ),
        (
            "— настоящее",
            format!(
                "{} ({} %; {} % всех)",
                grouped(real),
                percent(real, diff),
                decimal(100.0 * real as f64 / n.max(1) as f64, 2)
            ),
        ),
        (
            "Совпал / с допуском / по стандарту / расхождение",
            format!(
                "{} / {} / {} / {}",
                count(Verdict::Match),
                count(Verdict::Tolerance),
                count(Verdict::Standard),
                count(Verdict::Divergence)
            ),
        ),
        (
            "Размер не совпал",
            compared
                .iter()
                .filter(|(_, r)| !r.size_equal)
                .count()
                .to_string(),
        ),
        (
            "Состав пластин не совпал",
            compared
                .iter()
                .filter(|(_, r)| !r.plates_equal)
                .count()
                .to_string(),
        ),
        (
            "Доля настоящих на странице, медиана / 75-й процентиль",
            pair(&fractions, 4),
        ),
        (
            "Перекос сдвигов по странице",
            format!("{} страниц", all.iter().filter(|t| t.page_bias).count()),
        ),
        (
            "Страниц с группой с перекосом (групп)",
            format!(
                "{} ({})",
                all.iter().filter(|t| t.biased_groups > 0).count(),
                all.iter().map(|t| t.biased_groups).sum::<usize>()
            ),
        ),
        ("Разница краски, медиана / 75-й процентиль", pair(&inks, 4)),
        (
            &*format!("Наибольшая |Δ| настоящих, медиана ({} страниц)", maxd.len()),
            median(&maxd).map_or("—".into(), |m| decimal(m, 1)),
        ),
        (
            "Пометка «систематическое округление»: страниц (областей)",
            format!(
                "{} ({})",
                all.iter().filter(|t| t.systematic_rounding > 0).count(),
                all.iter().map(|t| t.systematic_rounding).sum::<usize>()
            ),
        ),
        (
            "Пометка «рассеянный перекос»: страниц (групп)",
            format!(
                "{} ({})",
                all.iter().filter(|t| t.scattered_bias > 0).count(),
                all.iter().map(|t| t.scattered_bias).sum::<usize>()
            ),
        ),
        (
            "Пометка «краска»: страниц (единиц)",
            format!(
                "{} ({})",
                all.iter().filter(|t| t.ink_marks > 0).count(),
                all.iter().map(|t| t.ink_marks).sum::<usize>()
            ),
        ),
        (
            "16 бит: пикселей с 1 < |Δ| ≤ 257",
            if compared
                .iter()
                .any(|(_, r)| r.units.iter().any(|u| u.marks.wide16.is_some()))
            {
                grouped(sum(|t| t.wide16))
            } else {
                "—".into()
            },
        ),
    ];
    for (name, value) in rows {
        out.push_str(&format!("| {} | {value} |\n", name.replace('|', "\\|")));
    }
    // «Плавный цвет» (Р12 S1-19) — только если у какой-то страницы есть маска.
    let masked: Vec<&PageTotals> = all.iter().filter(|t| t.smooth_units > 0).collect();
    if !masked.is_empty() {
        let smooth = sum(|t| t.smooth);
        let mut top = (0u32, 0u64);
        for t in &masked {
            if t.smooth_max > top.0 {
                top = (t.smooth_max, t.smooth_at_max);
            } else if t.smooth_max == top.0 {
                top.1 += t.smooth_at_max;
            }
        }
        let rows = [
            (
                "Страниц с маской «плавного цвета» (пикселей M)",
                format!("{} ({})", masked.len(), grouped(sum(|t| t.smooth_mask))),
            ),
            (
                "— плавный цвет",
                format!("{} ({} % отличий)", grouped(smooth), percent(smooth, diff)),
            ),
            (
                "— выше порога: в допуске / сверх (настоящие)",
                format!(
                    "{} / {}",
                    grouped(sum(|t| t.smooth_above)),
                    grouped(sum(|t| t.smooth_over))
                ),
            ),
            (
                "— сдвиг на краю M патчей, точный / плавный (без знакового теста)",
                format!(
                    "{} / {}",
                    grouped(sum(|t| t.smooth_edge)),
                    grouped(sum(|t| t.smooth_edge_smooth))
                ),
            ),
            (
                "— трещина 1 px у патчей (без знакового теста)",
                grouped(sum(|t| t.smooth_edge_crack)),
            ),
            (
                "— пятна выше порога и трещин (пикселей в наибольшем)",
                format!(
                    "{} ({})",
                    grouped(sum(|t| t.smooth_spots)),
                    grouped(masked.iter().map(|t| t.smooth_spot_max).max().unwrap_or(0))
                ),
            ),
            (
                "Наибольшая |Δ| в M (пикселей на ней)",
                format!("{} ({})", top.0, grouped(top.1)),
            ),
        ];
        for (name, value) in rows {
            out.push_str(&format!("| {} | {value} |\n", name.replace('|', "\\|")));
        }
    }
    out.push('\n');
}

fn seconds(d: Duration) -> String {
    decimal(d.as_secs_f64(), 1)
}

/// `report.md`: сводка.
pub fn markdown(meta: &Meta<'_>, pages: &[PageResult], timing: &Timing) -> String {
    let mut out = String::new();
    let first = meta.recipes.first();
    out.push_str(&format!(
        "# Сверка с Ghostscript: {} {}\n\n",
        meta.command,
        meta.side.as_deref().unwrap_or("")
    ));
    out.push_str(&format!(
        "- Манифест gs: `{}`.\n",
        hex(&meta.manifest).chars().take(12).collect::<String>()
    ));
    for warning in &meta.warnings {
        out.push_str(&format!("- Предупреждение манифеста: {warning}\n"));
    }
    if let Some(r) = first {
        out.push_str(&format!(
            "- Рецепт: `{}`, box `{}`, annots `{}`, aa {}, профили {}.\n",
            r.device.name(),
            r.page_box.name(),
            r.annots.name(),
            r.aa,
            if r.profiles.is_some() {
                "свои"
            } else {
                "gs"
            }
        ));
    }
    for r in meta.recipes {
        out.push_str(&format!("- {} dpi — ключ рецепта `{}`.\n", r.dpi, r.key()));
    }
    out.push_str(&format!("- Страниц: {}.\n\n", pages.len()));

    out.push_str("## Итоги страниц\n\n| Итог | Страниц |\n|---|---|\n");
    if meta.command == "ref" {
        let count = |v: Option<Verdict>| pages.iter().filter(|p| p.verdict() == v).count();
        out.push_str(&format!("| эталон есть | {} |\n", count(None)));
        out.push_str(&format!(
            "| {} | {} |\n",
            Verdict::Banded.russian(),
            count(Some(Verdict::Banded))
        ));
        out.push_str(&format!(
            "| нет эталона | {} |\n",
            count(Some(Verdict::NoReference))
        ));
    } else {
        for verdict in Verdict::ALL {
            let n = pages
                .iter()
                .filter(|p| p.verdict() == Some(verdict))
                .count();
            out.push_str(&format!("| {} | {n} |\n", verdict.russian()));
        }
        let substituted = pages.iter().filter(|p| p.substituted()).count();
        if substituted > 0 {
            out.push_str(&format!(
                "\nТекст подстановкой (невстроенный простой шрифт вне карты нарисован \
                 подставленным файлом карты, бриф S1-41, Р6) — страниц: {substituted}; итог \
                 страниц он не меняет.\n"
            ));
        }
        let only = pages.iter().filter(|p| p.only_72()).count();
        if only > 0 {
            out.push_str(&format!(
                "\n«Совпал с допуском» у {only} страниц — только 72 dpi: при 72 dpi неверная \
                 цифра мелкого текста проходит сдвигами.\n"
            ));
        }
    }
    out.push('\n');

    if meta.command == "run" {
        out.push_str("## Классы по разрешениям\n\n");
        for (k, recipe) in meta.recipes.iter().enumerate() {
            let compared: Vec<(&PageResult, &UnitResults)> = pages
                .iter()
                .filter_map(|p| match p.dpis.get(k).map(|d| &d.outcome) {
                    Some(Outcome::Compared(r)) if r.refusal.is_none() => Some((p, r)),
                    _ => None,
                })
                .collect();
            summary_table(&mut out, recipe.dpi, &compared);
        }
    }

    out.push_str("## Нет эталона, gs полосами, отказы стороны, «не умеем» — по кодам\n\n");
    let mut codes: BTreeMap<(String, String), usize> = BTreeMap::new();
    for page in pages {
        for d in &page.dpis {
            let (kind, code) = match &d.outcome {
                Outcome::NoReference(code) => ("нет эталона", code.to_string()),
                Outcome::Banded => ("gs полосами", BANDS.to_string()),
                Outcome::Refused(r) => (
                    match r.kind {
                        RefusalKind::NotReady => "не умеем",
                        RefusalKind::Failed => "отказ стороны",
                    },
                    r.reason.clone(),
                ),
                Outcome::Compared(r) if r.refusal.is_some() => {
                    ("отказ стороны", r.refusal.unwrap_or_default().to_string())
                }
                _ => continue,
            };
            *codes
                .entry((kind.to_string(), format!("{code} @ {} dpi", d.dpi)))
                .or_default() += 1;
        }
    }
    if codes.is_empty() {
        out.push_str("Нет.\n\n");
    } else {
        out.push_str("| Итог | Код | Страниц |\n|---|---|---|\n");
        for ((kind, code), n) in &codes {
            out.push_str(&format!("| {kind} | `{code}` | {n} |\n"));
        }
        out.push('\n');
    }

    standard_section(&mut out, pages);
    decision_section(&mut out, pages);

    let complaints = pages
        .iter()
        .filter(|p| p.dpis.iter().any(|d| d.complaint == Some(true)))
        .count();
    out.push_str(&format!(
        "## Жалобы gs\n\nСтраниц с жалобой gs (`gs_complaint`): {complaints}. Текст вывода gs не \
         сохраняется.\n\n"
    ));

    out.push_str("## По тегам\n\n");
    let mut tags: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for page in pages {
        let verdict = page.verdict().map_or("эталон есть", Verdict::russian);
        for tag in &page.tags {
            *tags.entry(tag).or_default().entry(verdict).or_default() += 1;
        }
    }
    if tags.is_empty() {
        out.push_str("Тегов нет.\n\n");
    } else {
        for (tag, verdicts) in &tags {
            let parts: Vec<String> = verdicts.iter().map(|(v, n)| format!("{v} {n}")).collect();
            out.push_str(&format!("- `{tag}`: {}\n", parts.join(", ")));
        }
        out.push('\n');
    }

    out.push_str("## Нерешённые страницы\n\n");
    let open: Vec<&PageResult> = pages
        .iter()
        .filter(|p| {
            matches!(
                p.verdict(),
                Some(
                    Verdict::Divergence
                        | Verdict::Review
                        | Verdict::SideRefusal
                        | Verdict::NoReference
                        | Verdict::Banded
                        | Verdict::NotReady
                )
            )
        })
        .collect();
    if open.is_empty() {
        out.push_str("Нет.\n\n");
    } else {
        out.push_str("| Вход | Стр. | dpi | Итог | Код | Отличий | Настоящих | Областей | Перекос | Групп |\n");
        out.push_str("|---|---|---|---|---|---|---|---|---|---|\n");
        for page in open {
            for d in &page.dpis {
                let verdict = d.verdict().map_or("эталон есть", Verdict::russian);
                let (code, numbers) = match &d.outcome {
                    Outcome::Compared(r) => {
                        let t = totals(r);
                        let mut code = Vec::new();
                        if !r.size_equal {
                            code.push("размер".to_string());
                        }
                        if !r.plates_equal {
                            code.push("состав".to_string());
                        }
                        if let Some(refusal) = r.refusal {
                            code.push(refusal.to_string());
                        }
                        (
                            code.join(", "),
                            format!(
                                "{} | {} | {} | {} | {}",
                                t.diff,
                                t.real,
                                r.units.iter().map(|u| u.real_comps).sum::<u64>(),
                                u8::from(t.page_bias),
                                t.biased_groups
                            ),
                        )
                    }
                    Outcome::NoReference(code) => (code.to_string(), "| | | |".into()),
                    Outcome::Banded => (BANDS.to_string(), "| | | |".into()),
                    Outcome::Refused(r) => (r.reason.clone(), "| | | |".into()),
                    Outcome::Built { .. } => (String::new(), "| | | |".into()),
                };
                out.push_str(&format!(
                    "| {} | {} | {} | {verdict} | {} | {numbers} |\n",
                    page.name.replace('|', "\\|"),
                    page.page,
                    d.dpi,
                    code.replace('|', "\\|")
                ));
            }
        }
        out.push('\n');
    }

    frame_section(&mut out, pages);
    let sum =
        |f: fn(&DpiResult) -> Duration| pages.iter().flat_map(|p| &p.dpis).map(f).sum::<Duration>();
    out.push_str(&format!(
        "## Время\n\n- Всего: {} с.\n- gs: {} с, запусков {}; из кеша {} записей.\n\
         - Эталон (gs или кеш), сумма по задачам: {} с.\n- Сторона, сумма: {} с.\n\
         - Сравнение, сумма: {} с.\n",
        seconds(timing.total),
        seconds(timing.gs),
        timing.gs_runs,
        timing.cache_hits,
        seconds(sum(|d| d.times.reference)),
        seconds(sum(|d| d.times.side)),
        seconds(sum(|d| d.times.compare)),
    ));
    out
}

// ---------- вырезки ----------

/// Отсчёт → 8 бит.
fn eight(value: u16, bits: Bits) -> u8 {
    match bits {
        Bits::Eight => value.min(255) as u8,
        Bits::Sixteen => (value >> 8) as u8,
    }
}

/// Вырезка: сторона | эталон | Δ, ×8. Пластина — оттенками серого (чёрное — краска);
/// в Δ красный — у стороны больше краски, синий — у эталона.
fn crop_png(window: &Window) -> Result<Vec<u8>, Error> {
    const GAP: u32 = 8;
    let panel = window.width * ZOOM;
    let width = panel * 3 + GAP * 2;
    let height = window.height * ZOOM;
    let mut pixels = vec![255u8; (width * height * 3) as usize];
    let color = |planes: &[Vec<u16>], i: usize| -> [u8; 3] {
        let value = |c: usize| {
            planes
                .get(c)
                .and_then(|p| p.get(i))
                .map_or(0, |&v| eight(v, window.bits))
        };
        if window.rgb {
            [255 - value(0), 255 - value(1), 255 - value(2)]
        } else if window.cmyk {
            // Грубый перевод для глаза: R = 255 − min(255, C + K) и т. д.
            let k = u16::from(value(3));
            [0, 1, 2].map(|c| 255 - (u16::from(value(c)) + k).min(255) as u8)
        } else {
            let g = 255 - value(0);
            [g, g, g]
        }
    };
    for y in 0..window.height {
        for x in 0..window.width {
            let i = (y * window.width + x) as usize;
            let a = color(&window.side, i);
            let b = color(&window.reference, i);
            let ink = |rgb: [u8; 3]| rgb.iter().map(|&c| 255 - i32::from(c)).sum::<i32>();
            let delta = a
                .iter()
                .zip(&b)
                .map(|(p, q)| p.abs_diff(*q))
                .max()
                .unwrap_or(0);
            let d = match ink(a).cmp(&ink(b)) {
                std::cmp::Ordering::Greater => [255, 255 - delta, 255 - delta],
                std::cmp::Ordering::Less => [255 - delta, 255 - delta, 255],
                std::cmp::Ordering::Equal if delta > 0 => [255 - delta / 2; 3],
                std::cmp::Ordering::Equal => [255, 255, 255],
            };
            for (k, rgb) in [a, b, d].into_iter().enumerate() {
                let x0 = k as u32 * (panel + GAP) + x * ZOOM;
                for dy in 0..ZOOM {
                    for dx in 0..ZOOM {
                        let at = (((y * ZOOM + dy) * width + x0 + dx) * 3) as usize;
                        if let Some(slot) = pixels.get_mut(at..at + 3) {
                            slot.copy_from_slice(&rgb);
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| Error::new("report", e.to_string()))?;
        writer
            .write_image_data(&pixels)
            .map_err(|e| Error::new("report", e.to_string()))?;
        writer
            .finish()
            .map_err(|e| Error::new("report", e.to_string()))?;
    }
    Ok(out)
}

/// Каталог отчёта: `--out`, иначе `<корень кеша>/reports/<side>-<device>-<ГГГГММДД-ччммсс>`
/// (UTC); если он есть — суффикс `-2`, `-3`…
pub fn report_dir(
    out: Option<&Path>,
    cache_root: &Path,
    side: &str,
    device: &str,
) -> Result<PathBuf, Error> {
    let fail =
        |path: &Path, e: std::io::Error| Error::new("report", format!("{}: {e}", path.display()));
    let base = match out {
        Some(path) => path.to_path_buf(),
        None => cache_root
            .join("reports")
            .join(format!("{side}-{device}-{}", timestamp(SystemTime::now()))),
    };
    if let Some(parent) = base.parent() {
        fs::create_dir_all(parent).map_err(|e| fail(parent, e))?;
    }
    let mut candidate = base.clone();
    for n in 2.. {
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = PathBuf::from(format!("{}-{n}", base.display()));
            }
            Err(e) => return Err(fail(&candidate, e)),
        }
    }
    Err(Error::new("report", "нет свободного имени каталога отчёта"))
}

/// `ГГГГММДД-ччммсс` по UTC.
fn timestamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Дата по дням от 1970-01-01 (алгоритм civil_from_days Х. Хиннанта).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Записать `report.json`, `report.md` и вырезки (не больше 200 по порядку входа).
/// Имя вырезки начинается с метки входа, иначе с 12 знаков sha256: полный путь в
/// `%XX` длиннее предела имени файла.
pub fn write(
    dir: &Path,
    meta: &Meta<'_>,
    pages: &[PageResult],
    timing: &Timing,
) -> Result<(), Error> {
    let fail =
        |path: &Path, e: std::io::Error| Error::new("report", format!("{}: {e}", path.display()));
    let path = dir.join("report.json");
    fs::write(&path, json(meta, pages)).map_err(|e| fail(&path, e))?;
    let path = dir.join("report.md");
    fs::write(&path, markdown(meta, pages, timing)).map_err(|e| fail(&path, e))?;
    let crops = dir.join("crops");
    let mut written = 0;
    'pages: for page in pages {
        for d in &page.dpis {
            for window in &d.windows {
                if written >= MAX_CROPS {
                    break 'pages;
                }
                if written == 0 {
                    fs::create_dir_all(&crops).map_err(|e| fail(&crops, e))?;
                }
                let name = format!(
                    "{}-p{}-r{}-{}-{}.png",
                    inks::encode(page.short.as_bytes())
                        .chars()
                        .take(100)
                        .collect::<String>(),
                    page.page,
                    d.dpi,
                    window.unit,
                    window.k
                );
                let path = crops.join(name);
                fs::write(&path, crop_png(window)?).map_err(|e| fail(&path, e))?;
                written += 1;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_formats() {
        assert_eq!(grouped(22_472_832), "22 472 832");
        assert_eq!(grouped(93), "93");
        assert_eq!(grouped(1000), "1 000");
        assert_eq!(decimal(0.08795, 4), "0,0880");
        assert_eq!(percent(3_114_060, 22_472_832), "13,9");
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), Some(2.5));
        assert_eq!(median(&[1.0, 3.0, 5.0]), Some(3.0));
        assert_eq!(p75(&[1.0, 2.0, 3.0, 4.0, 5.0]), Some(4.0));
        assert_eq!(fixed(0.123_456_789), json!(0.123457));
    }

    /// Поля «плавного цвета» (Р12 S1-19): при маске — в `report.json` и сводке, без маски —
    /// ни ключа, ни строки, отчёт прежний.
    #[test]
    fn smooth_fields_only_with_mask() {
        use crate::smooth::{Levels, Smooth, Source, compare_smooth};
        use crate::{Plane, Thresholds};
        let plate = |values: Vec<u8>| Rendered {
            width: 4,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(values),
            }],
            rgb: None,
            composite: None,
        };
        let (side, reference) = (plate(vec![12, 13, 10, 40]), plate(vec![10, 10, 10, 10]));
        let t = Thresholds {
            smooth_shade: Levels::of_eight(3),
            ..Thresholds::default()
        };
        let mut mask = Smooth::new(4, 1);
        for x in 0..4 {
            mask.set(x, 0, Some(Source::Shade));
        }
        let plain = compare_smooth(&side, &reference, None, &t);
        let masked = compare_smooth(&side, &reference, Some(&mask), &t);
        let unit = |r: &UnitResults| unit_json(&r.units[0]);
        assert!(unit(&plain).get("smooth").is_none());
        assert_eq!(
            unit(&masked)["smooth"],
            json!([{
                "source": "shade",
                "threshold": 3,
                "mask": 4,
                "smooth": 2,
                "above": 1,
                "over": true,
                "spots": 0,
                "spot_max": 0,
                "edge_shift": 0,
                "edge_smooth": 0,
                "edge_crack": 0,
                "max_delta": 30,
                "at_max": 1,
                "histogram": [[2, 1], [3, 1]],
            }])
        );
        let page = PageResult {
            line: 1,
            name: "a".into(),
            short: "a".into(),
            sha256: None,
            page: 1,
            tags: Vec::new(),
            dpis: Vec::new(),
        };
        let table = |r: &UnitResults| {
            let mut out = String::new();
            summary_table(&mut out, 72, &[(&page, r)]);
            out
        };
        assert!(!table(&plain).contains("плавн"));
        let text = table(&masked);
        assert!(text.contains("| Страниц с маской «плавного цвета» (пикселей M) | 1 (4) |"));
        assert!(text.contains("| — плавный цвет | 2 (66,7 % отличий) |"));
        assert!(text.contains("| — пятна выше порога и трещин (пикселей в наибольшем) | 0 (0) |"));
        assert!(text.contains("| Наибольшая \\|Δ\\| в M (пикселей на ней) | 30 (1) |"));
    }

    /// Поля пятен (решения Ильи 2026-11-29, (А) и (1)): у двух страниц с разными пятнами —
    /// свои `spots` и `spot_max` в `report.json`; в сводке — сумма пятен и наибольшее.
    #[test]
    fn smooth_spot_fields_two_pages() {
        use crate::smooth::{Levels, Smooth, Source, compare_smooth};
        use crate::{Plane, Thresholds};
        let plate = |values: &[u8]| Rendered {
            width: values.len() as u32,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(values.to_vec()),
            }],
            rgb: None,
            composite: None,
        };
        // Порог 3, допуск — один кандидат на пиксель M, пятна до 5 пикселей: доля и граница
        // не мешают счёту.
        let t = Thresholds {
            smooth_shade: Levels::of_eight(3),
            smooth_shade_per: 1,
            smooth_shade_spot: 5,
            ..Thresholds::default()
        };
        let reference = plate(&[10; 8]);
        let mut mask = Smooth::new(8, 1);
        for x in 0..8 {
            mask.set(x, 0, Some(Source::Shade));
        }
        // Страница A: пара и одиночный; страница B: тройка и пара.
        let a = compare_smooth(
            &plate(&[10, 40, 40, 10, 40, 10, 10, 10]),
            &reference,
            Some(&mask),
            &t,
        );
        let b = compare_smooth(
            &plate(&[40, 40, 40, 10, 40, 40, 10, 10]),
            &reference,
            Some(&mask),
            &t,
        );
        let spots = |r: &UnitResults| {
            let s = &unit_json(&r.units[0])["smooth"][0];
            (s["spots"].clone(), s["spot_max"].clone())
        };
        assert_eq!(spots(&a), (json!(1), json!(2)));
        assert_eq!(spots(&b), (json!(2), json!(3)));
        let page = |name: &str| PageResult {
            line: 1,
            name: name.into(),
            short: name.into(),
            sha256: None,
            page: 1,
            tags: Vec::new(),
            dpis: Vec::new(),
        };
        let (pa, pb) = (page("a"), page("b"));
        let mut out = String::new();
        summary_table(&mut out, 72, &[(&pa, &a), (&pb, &b)]);
        assert!(
            out.contains("| — пятна выше порога и трещин (пикселей в наибольшем) | 3 (3) |"),
            "{out}"
        );
    }

    /// Итог «по стандарту» (S1-24) в отчёте: в `report.json` — код `standard` и
    /// `by_standard` только у разрешения со счётом; в `report.md` — своя строка итогов,
    /// раздел «По стандарту» и счёт в сводке разрешения; «расхождение» без счёта —
    /// прежнее, в «Нерешённых».
    #[test]
    fn standard_verdict_in_report() {
        use crate::run::Times;
        use crate::{Device, Plane, Recipe, Thresholds};
        let plate = |values: &[u8]| Rendered {
            width: values.len() as u32,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(values.to_vec()),
            }],
            rgb: None,
            composite: None,
        };
        let t = Thresholds::default();
        let compared = crate::classes::compare(
            &plate(&[0, 255, 255, 255, 255, 0, 0, 0]),
            &plate(&[0; 8]),
            &t,
        );
        let page = |name: &str, by_standard: u64| PageResult {
            line: 1,
            name: name.into(),
            short: name.into(),
            sha256: None,
            page: 1,
            tags: Vec::new(),
            dpis: vec![DpiResult {
                dpi: 72,
                key: "k".into(),
                outcome: Outcome::Compared(compared.clone()),
                complaint: Some(false),
                windows: Vec::new(),
                times: Times::default(),
                by_standard,
                gs_mode: (by_standard > 0).then_some(Verdict::Match),
                gate: Vec::new(),
                twin: None,
                twin_cid: false,
                twin_refusal: None,
                substituted: 0,
                cid_fonts: Vec::new(),
                symbol_fonts: Vec::new(),
                twin_symbol: false,
                frame: None,
            }],
        };
        let pages = [page("std", 4), page("div", 0)];
        let recipes = [Recipe::new(Device::Tiffsep, 72)];
        let meta = Meta {
            command: "run",
            side: Some("s".into()),
            manifest: [0; 32],
            warnings: Vec::new(),
            recipes: &recipes,
            thresholds: &t,
            settings: serde_json::Map::new(),
        };
        let value: Value = serde_json::from_str(&json(&meta, &pages)).unwrap();
        let (a, b) = (&value["pages"][0], &value["pages"][1]);
        assert_eq!(a["verdict"], json!("standard"));
        assert_eq!(a["dpi"][0]["verdict"], json!("standard"));
        assert_eq!(a["dpi"][0]["by_standard"], json!(4));
        assert_eq!(a["dpi"][0]["gs_mode"], json!("match"));
        assert_eq!(b["verdict"], json!("divergence"));
        assert!(b["dpi"][0].get("by_standard").is_none());
        assert!(b["dpi"][0].get("gs_mode").is_none());
        let text = markdown(&meta, &pages, &Timing::default());
        assert!(text.contains("| по стандарту | 1 |"), "{text}");
        assert!(text.contains("| расхождение | 1 |"), "{text}");
        assert!(
            text.contains("| Совпал / с допуском / по стандарту / расхождение | 0 / 0 / 1 / 1 |"),
            "{text}"
        );
        let section = text.split("## По стандарту").nth(1).unwrap();
        let section = section.split("\n## ").next().unwrap();
        assert!(section.contains("| std | 1 | 72 | 4 | 4 | "), "{section}");
        assert!(!section.contains("| div |"), "{section}");
        let open = text.split("## Нерешённые страницы").nth(1).unwrap();
        assert!(
            open.contains("| div |") && !open.contains("| std |"),
            "{open}"
        );
    }

    /// Подстановка вне карты (бриф S1-41, Р6): `substituted` в `report.json` — только у
    /// разрешения со счётом; в `report.md` — строка «Текст подстановкой» со счётчиком
    /// страниц; итог страницы — прежний («совпал»).
    #[test]
    fn substituted_line_keeps_verdict() {
        use crate::run::Times;
        use crate::{Device, Plane, Recipe, Thresholds};
        let plate = Rendered {
            width: 4,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(vec![0, 255, 0, 0]),
            }],
            rgb: None,
            composite: None,
        };
        let t = Thresholds::default();
        let same = crate::classes::compare(&plate, &plate, &t);
        let page = |name: &str, substituted: u64| PageResult {
            line: 1,
            name: name.into(),
            short: name.into(),
            sha256: None,
            page: 1,
            tags: Vec::new(),
            dpis: vec![DpiResult {
                dpi: 72,
                key: "k".into(),
                outcome: Outcome::Compared(same.clone()),
                complaint: Some(false),
                windows: Vec::new(),
                times: Times::default(),
                by_standard: 0,
                gs_mode: None,
                gate: Vec::new(),
                twin: None,
                twin_cid: false,
                twin_refusal: None,
                substituted,
                cid_fonts: Vec::new(),
                symbol_fonts: Vec::new(),
                twin_symbol: false,
                frame: None,
            }],
        };
        let pages = [page("sub", 2), page("plain", 0)];
        let recipes = [Recipe::new(Device::Tiffsep, 72)];
        let meta = Meta {
            command: "run",
            side: Some("s".into()),
            manifest: [0; 32],
            warnings: Vec::new(),
            recipes: &recipes,
            thresholds: &t,
            settings: serde_json::Map::new(),
        };
        let value: Value = serde_json::from_str(&json(&meta, &pages)).unwrap();
        let (a, b) = (&value["pages"][0], &value["pages"][1]);
        assert_eq!(a["verdict"], json!("match"));
        assert_eq!(a["dpi"][0]["substituted"], json!(2));
        assert!(b["dpi"][0].get("substituted").is_none());
        let text = markdown(&meta, &pages, &Timing::default());
        assert!(text.contains("| совпал | 2 |"), "{text}");
        assert!(
            text.contains("Текст подстановкой (") && text.contains(") — страниц: 1;"),
            "{text}"
        );
    }

    /// Поля итога «по стандарту» (бриф S1-39, Р6): `standard_side` (итог режима стандарта и
    /// сумма отличий по единицам — пластины и композит, как в `report.md`) и `gate` (виды
    /// ворот) — только у разрешения с этим итогом, `gate` — только
    /// непустой; у прочих разрешений виды ворот в отчёт не попадают, и он побайтно тот же,
    /// что без них.
    #[test]
    fn standard_fields_only_at_standard() {
        use crate::run::Times;
        use crate::{Plane, Thresholds};
        let plate = |values: &[u8]| Rendered {
            width: values.len() as u32,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(values.to_vec()),
            }],
            rgb: None,
            composite: None,
        };
        let t = Thresholds::default();
        let reference = plate(&[0; 8]);
        let compared = |values: &[u8]| crate::classes::compare(&plate(values), &reference, &t);
        let thick = compared(&[0, 255, 255, 255, 255, 0, 0, 0]);
        let dpi = |results: &UnitResults, by_standard: u64, gs: Option<Verdict>, gate: &[&str]| {
            DpiResult {
                dpi: 72,
                key: "k".into(),
                outcome: Outcome::Compared(results.clone()),
                complaint: Some(false),
                windows: Vec::new(),
                times: Times::default(),
                by_standard,
                gs_mode: gs,
                gate: gate.iter().map(|g| g.to_string()).collect(),
                twin: None,
                twin_cid: false,
                twin_refusal: None,
                substituted: 0,
                cid_fonts: Vec::new(),
                symbol_fonts: Vec::new(),
                twin_symbol: false,
                frame: None,
            }
        };
        let entry = |d: &DpiResult| serde_json::to_string(&dpi_json(d)).unwrap();
        let value = |d: &DpiResult| -> Value { serde_json::from_str(&entry(d)).unwrap() };
        // «По стандарту»: оба поля; итог режима стандарта — его сравнение с эталоном.
        let standard = dpi(&thick, 3, Some(Verdict::Match), &["stroke", "kind"]);
        assert_eq!(standard.verdict(), Some(Verdict::Standard));
        let v = value(&standard);
        assert_eq!(v["verdict"], json!("standard"));
        assert_eq!(
            v["standard_side"],
            json!({"verdict": "divergence", "diff": 4})
        );
        assert_eq!(v["gate"], json!(["stroke", "kind"]));
        // «По стандарту» двойником без ворот: итог режима стандарта есть, видов нет.
        let twin = DpiResult {
            twin: Some(Verdict::Match),
            ..dpi(&thick, 0, None, &[])
        };
        assert_eq!(twin.verdict(), Some(Verdict::Standard));
        let v = value(&twin);
        assert_eq!(v["standard_side"]["verdict"], json!("divergence"));
        assert!(v.get("gate").is_none());
        // Ворота открыты, режим gs ≠ эталону; «совпал» со счётом; без счёта: полей нет, и
        // запись побайтно та же, что без видов.
        let near = compared(&[0, 0, 0, 1, 0, 0, 0, 0]);
        let same = compared(&[0; 8]);
        for (results, by_standard, gs) in [
            (&thick, 3, Some(Verdict::Divergence)),
            (&thick, 3, Some(Verdict::Tolerance)),
            (&thick, 3, Some(Verdict::SideRefusal)),
            (&same, 3, None),
            (&near, 0, None),
            (&thick, 0, None),
        ] {
            let with = dpi(results, by_standard, gs, &["stroke"]);
            assert_ne!(with.verdict(), Some(Verdict::Standard));
            let v = value(&with);
            assert!(
                v.get("standard_side").is_none() && v.get("gate").is_none(),
                "{v}"
            );
            assert_eq!(entry(&with), entry(&dpi(results, by_standard, gs, &[])));
        }
    }

    /// Поля символьной подстановки (бриф S1-74, П2, Р2): `symbol_fonts` — только непустой,
    /// `twin_symbol` — только `true`; у разрешения без подстановки запись побайтно та же,
    /// что до них.
    #[test]
    fn symbol_fields_only_with_substitution() {
        use crate::run::Times;
        use crate::{Plane, Thresholds};
        let plate = Rendered {
            width: 2,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(vec![0, 255]),
            }],
            rgb: None,
            composite: None,
        };
        let same = crate::classes::compare(&plate, &plate, &Thresholds::default());
        let plain = DpiResult {
            dpi: 72,
            key: "k".into(),
            outcome: Outcome::Compared(same),
            complaint: Some(false),
            windows: Vec::new(),
            times: Times::default(),
            by_standard: 0,
            gs_mode: None,
            gate: Vec::new(),
            twin: None,
            twin_cid: false,
            twin_symbol: false,
            twin_refusal: None,
            substituted: 0,
            cid_fonts: Vec::new(),
            symbol_fonts: Vec::new(),
            frame: None,
        };
        let value = dpi_json(&plain);
        assert!(
            value.get("symbol_fonts").is_none() && value.get("twin_symbol").is_none(),
            "{value}"
        );
        let substituted = DpiResult {
            symbol_fonts: vec!["Symbol".into(), "ZapfDingbats".into()],
            twin_symbol: true,
            ..plain.clone()
        };
        let value = dpi_json(&substituted);
        assert_eq!(value["symbol_fonts"], json!(["Symbol", "ZapfDingbats"]));
        assert_eq!(value["twin_symbol"], json!(true));
        // Имена без двойника (рецепт без карты): имена есть, признака нет.
        let names = DpiResult {
            twin_symbol: false,
            ..substituted
        };
        let value = dpi_json(&names);
        assert!(value.get("twin_symbol").is_none(), "{value}");
        assert_eq!(value["symbol_fonts"], json!(["Symbol", "ZapfDingbats"]));
    }

    #[test]
    fn utc_timestamp() {
        // 2026-11-27 12:34:56 UTC = 1 795 782 896 с от начала эпохи (`date -u -r 1795782896`).
        let t = UNIX_EPOCH + Duration::from_secs(1_795_782_896);
        assert_eq!(timestamp(t), "20261127-123456");
        assert_eq!(timestamp(UNIX_EPOCH), "19700101-000000");
    }
}
