//! Неготовое по задачам (бриф S1-14, Р2, Р10; S1-15, Р11; S1-18, Р11; S1-24, Р12):
//! признаки переписи, чья задача не готова (R4 с обводкой, R5, R7 и R8 готовы),
//! неготовые виды перевода цвета (`R5+`), жалобы gs перевода цвета («Илья») и отказы
//! рисования шрифтов — с видами.

use std::collections::BTreeSet;

use ifpdf_content::Feature;

/// The unfinished work of one task: the label, the page features and the kinds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Missing {
    /// 'R5+', 'R6 (S1-16)', …, 'Ilya'.
    pub task: &'static str,
    pub features: Vec<Feature>,
    /// The kinds after the pass (brief S1-15, R11): the unfinished colour conversion kinds of
    /// `R5+`,
    /// gs colour conversion complaints of 'Ilya'; the text has no file lines. For census features
    /// it is
    /// empty. At most 16 kinds, then 'N more' (diff review of S1-18 step 4, N6).
    pub kinds: Vec<String>,
}

/// Метка задачи и её место в списке: `R5+` (виды R5, не замеренные шагом 0 S1-15),
/// R6…R11 и `R11+` (номера S — `research/19` §7 и доска), затем «Илья», затем задачи,
/// которых здесь нет: их метка — строка задачи (свою метку добавит исполнитель задачи).
/// `None` — признак готов (R4 с обводкой S1-24, R5, R7, R8; R11 — слои с части 1 S1-21,
/// вид аннотаций — с части 2).
fn label(task: &'static str) -> Option<(u8, &'static str)> {
    Some(match task {
        "R4" | "R5" | "R7" | "R8" | "R11" | "R11 layers" => return None,
        "R5+" => (5, "R5+"),
        "R6" => (6, "R6 (S1-16)"),
        "R7+" => (7, "R7+ (S1-17)"),
        "R9" => (9, "R9 (S1-19)"),
        // R10 готов (бриф S1-20, шаг 4; 16 бит — S1-30); виды без модели и шаг 5 — свои
        // метки.
        "R9 approximate" => (9, "R9 approximate"),
        "R9 tiling" => (9, "R9 tiling"),
        "R10" => return None,
        "R10+" => (10, "R10+ (S1-20)"),
        "R11+" => (12, "R11+ (S1-21)"),
        "Ilya" => (20, "Ilya"),
        other => (25, other),
    })
}

/// Признаки R9, готовые после части 3 S1-19 (бриф S1-19, Р9): шейдинги всех семи
/// типов и паттерн-шейдинг (тип его шейдинга — своим признаком). В компоновщике шейдинг
/// рисуется с шага 5г S1-20: отрезки рисовальщика (`shading::fill::Canvas`) всех типов
/// идут в компоновщик — новый тип, нарисованный через него, готов и там.
const READY_R9: [Feature; 10] = [
    Feature::ShadingFunction,
    Feature::ShadingAxial,
    Feature::ShadingRadial,
    Feature::ShadingFreeForm,
    Feature::ShadingLattice,
    Feature::ShadingCoons,
    Feature::ShadingTensor,
    Feature::ShadingPattern,
    // Узоры-плитки (бриф S1-49, посадка 3).
    Feature::TilingColored,
    Feature::TilingUncolored,
];

/// The unfinished work of a page by task; empty means the page is ready to render. Under the
/// compositor
/// there is no unfinished work of its own: it composes images, text, path strokes and shadings
/// (steps 5a–5d of S1-20), tiling patterns since part 3 of S1-49, and the stroke with a shading
/// pattern since P2 of S1-73 (brief, T4); its kinds without a model come after the pass.
pub fn missing(features: &BTreeSet<Feature>) -> Vec<Missing> {
    group(features.iter().map(|&feature| (feature.task(), feature)))
}

/// Виды «Илья» из жалоб интерпретатора о `/Default*` (бриф S1-34, Р10: «Илья:
/// default_space (<вид>)»): тексты `pdf.gs_repair`, начатые с `default_space (`.
pub(crate) fn default_space_kinds(missing: &mut [Missing], repairs: &[ifpdf_model::Warning]) {
    for m in missing.iter_mut().filter(|m| m.task == "Ilya") {
        for w in repairs
            .iter()
            .filter(|w| w.text.starts_with("default_space ("))
        {
            if m.kinds.len() < KINDS && !m.kinds.contains(&w.text) {
                m.kinds.push(w.text.clone());
            }
        }
    }
}

/// Признаки по задачам: группа на метку, группы — по месту задачи, затем по метке;
/// признаки в группе — в порядке входа.
fn group(items: impl IntoIterator<Item = (&'static str, Feature)>) -> Vec<Missing> {
    let mut groups: Vec<(u8, Missing)> = Vec::new();
    for (task, feature) in items {
        if task == "R9" && READY_R9.contains(&feature) {
            continue;
        }
        // Обводка паттерном (бриф S1-24, Р10 п. 8) — S1-19 красит шейдингом область
        // обводки; плиточный паттерн остаётся «R9 плитки» через свой признак.
        if task == "S1-19" && feature == Feature::StrokePattern {
            continue;
        }
        let Some((rank, task)) = label(task) else {
            continue;
        };
        match groups.iter_mut().find(|(_, group)| group.task == task) {
            Some((_, group)) if group.features.contains(&feature) => {}
            Some((_, group)) => group.features.push(feature),
            None => groups.push((
                rank,
                Missing {
                    task,
                    features: vec![feature],
                    kinds: Vec::new(),
                },
            )),
        }
    }
    groups.sort_by_key(|(rank, group)| (*rank, group.task));
    groups.into_iter().map(|(_, group)| group).collect()
}

/// Отказ рисования (бриф S1-18, Р11): метка задачи («Илья», «R8+», «gs рисует, мы
/// нет»), признак и вид без строк файла. Рисование пропускается, проход идёт до конца.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Refused {
    pub(crate) task: &'static str,
    pub(crate) feature: Feature,
    pub(crate) kind: String,
}

/// Видов у задачи в списке: остальные — счётом «ещё N» (на странице с 10⁵ шрифтов вне
/// карты вид у каждого свой).
pub(crate) const KINDS: usize = 16;

/// Неготовое после прохода (бриф S1-15, Р11; S1-18, Р11): признаки, встреченные
/// устройством; неготовые виды перевода цвета — `R5+` с признаком пространства и видами
/// `unready`; жалобы gs перевода цвета `repairs` — «Илья», `gs_repair`, с видами;
/// неготовые виды изображений `images` (бриф S1-17, Р3, Р16) — «R7+ (S1-17)» с
/// признаком `image`; отказы рисования `refused` — своей меткой с видом.
pub(crate) fn after_pass(
    features: &BTreeSet<Feature>,
    unready: &BTreeSet<Feature>,
    unready_kinds: &[String],
    repairs: &[String],
    images: &[String],
    refused: &[Refused],
) -> Vec<Missing> {
    let mut items: Vec<(&'static str, Feature)> = features
        .iter()
        .map(|&feature| (feature.task(), feature))
        .collect();
    items.extend(unready.iter().map(|&feature| ("R5+", feature)));
    if !repairs.is_empty() {
        items.push(("Ilya", Feature::GsRepair));
    }
    if !images.is_empty() {
        items.push(("R7+", Feature::Image));
    }
    items.extend(refused.iter().map(|r| (r.task, r.feature)));
    let mut missing = group(items);
    for m in &mut missing {
        let kinds = match m.task {
            "R5+" => unready_kinds,
            "Ilya" => repairs,
            "R7+ (S1-17)" => images,
            _ => &[],
        };
        let own = refused
            .iter()
            .filter(|r| label(r.task).is_some_and(|(_, task)| task == m.task))
            .map(|r| &r.kind);
        let mut seen = BTreeSet::new();
        let mut more = 0usize;
        for kind in kinds.iter().chain(own) {
            if !seen.insert(kind) {
                continue;
            }
            if m.kinds.len() < KINDS {
                m.kinds.push(kind.clone());
            } else {
                more += 1;
            }
        }
        if more > 0 {
            m.kinds.push(format!("{more} more"));
        }
    }
    missing
}

/// Список строкой: `R5+: icc (вид); R10 (S1-20): page_group; Илья: gs_repair`.
pub(crate) fn list(missing: &[Missing]) -> String {
    missing
        .iter()
        .map(|m| {
            let names: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
            if m.kinds.is_empty() {
                format!("{}: {}", m.task, names.join(", "))
            } else if names.is_empty() {
                format!("{}: ({})", m.task, m.kinds.join("; "))
            } else {
                format!("{}: {} ({})", m.task, names.join(", "), m.kinds.join("; "))
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Порядок известных задач — `R5+`, R6…R11, «Илья»; признаки R4 и R5 не входят
    /// (S1-15 их рисует; ожидание S1-14 сменено по A1 брифа S1-15), обводка — тоже
    /// (S1-24 её рисует; ожидание сменено по Р12 брифа S1-24).
    #[test]
    fn order_and_labels() {
        let features: BTreeSet<Feature> = [
            Feature::GsRepair,
            Feature::TextTrueType,
            Feature::Path,
            Feature::Overprint,
            Feature::DeviceRgb,
            Feature::Transfer,
            Feature::Stroke,
            Feature::Intent,
            Feature::DeviceCmyk,
        ]
        .into();
        let missing = missing(&features);
        assert_eq!(list(&missing), "R5+: transfer; Ilya: gs_repair");
        let ready: BTreeSet<Feature> = [
            Feature::Path,
            Feature::ClipPath,
            Feature::DeviceGray,
            Feature::DeviceCmyk,
            Feature::Intent,
            Feature::DeviceRgb,
            Feature::IccBased,
            Feature::Separation,
            Feature::DeviceN,
            Feature::Overprint,
            Feature::DeviceParams,
            Feature::Stroke,
        ]
        .into();
        assert!(super::missing(&ready).is_empty());
    }

    /// Компоновщик включён: текст, изображения, обводка путей и текста, шейдинги всех
    /// типов готовы (шаги 5а–5г), узоры-плитки — с посадки 3 S1-49, обводка узором-шейдингом
    /// — с П2 S1-73 (Т4); без компоновщика — только своя задача.
    #[test]
    fn compositor_holds_tiling() {
        let plain: BTreeSet<Feature> = [
            Feature::Path,
            Feature::Image,
            Feature::TextType1,
            Feature::TextType3,
            Feature::TextClip,
            Feature::ConstantAlpha,
        ]
        .into();
        assert!(missing(&plain).is_empty());
        let mut composing = plain.clone();
        composing.insert(Feature::GsCompositor);
        assert!(missing(&composing).is_empty());
        // Шейдинги всех семи типов и узор-шейдинг готовы с части 3 S1-19, в
        // компоновщике — с шага 5г.
        let shadings = [
            Feature::ShadingFunction,
            Feature::ShadingAxial,
            Feature::ShadingRadial,
            Feature::ShadingFreeForm,
            Feature::ShadingLattice,
            Feature::ShadingCoons,
            Feature::ShadingTensor,
            Feature::ShadingPattern,
        ];
        let mut alone = plain.clone();
        alone.extend(shadings);
        assert!(missing(&alone).is_empty());
        composing.extend(shadings);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        // Узоры-плитки в компоновщике готовы (бриф S1-49, посадка 3), обводка узором-
        // шейдингом — с П2 S1-73 (Т4).
        composing.insert(Feature::TilingColored);
        composing.insert(Feature::TilingUncolored);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        composing.insert(Feature::StrokePattern);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        // Обводка путей (S1-24) в компоновщике готова (шаг 5в), обводка текста — шаг 5г.
        let mut stroked = plain.clone();
        stroked.insert(Feature::Stroke);
        stroked.insert(Feature::TextStroke);
        assert!(missing(&stroked).is_empty());
        stroked.insert(Feature::GsCompositor);
        assert!(missing(&stroked).is_empty(), "{}", list(&missing(&stroked)));
    }

    /// An item with kinds and no feature (the proof refusal of S1-78-P3) prints one space
    /// before the bracket; an item with features prints as before.
    #[test]
    fn item_without_features_has_one_space() {
        let item = |features: Vec<Feature>| Missing {
            task: crate::PROOF_TASK,
            features,
            kinds: vec![crate::PROOF_WITH_TRANSPARENCY.to_string()],
        };
        assert_eq!(
            list(&[item(Vec::new())]),
            "S1-78: (proof profile with transparency)"
        );
        assert_eq!(
            list(&[item(vec![Feature::GsRepair])]),
            "S1-78: gs_repair (proof profile with transparency)"
        );
    }

    /// После прохода: неготовые виды перевода цвета — `R5+` с признаком пространства и
    /// видами, жалобы gs — «Илья» с видами; признак `gs_repair` переписи не двоится.
    #[test]
    fn after_pass_keeps_kinds() {
        let features: BTreeSet<Feature> = [Feature::Stroke, Feature::GsRepair].into();
        let unready: BTreeSet<Feature> = [Feature::IccBased].into();
        let missing = after_pass(
            &features,
            &unready,
            &["ICCBased: профиль не Gray, RGB, CMYK, Lab".into()],
            &["ошибка вычисления функции оттенка: деление на 0".into()],
            &[],
            &[],
        );
        assert_eq!(
            list(&missing),
            "R5+: icc (ICCBased: профиль не Gray, RGB, CMYK, Lab); Ilya: gs_repair \
             (ошибка вычисления функции оттенка: деление на 0)"
        );
        assert!(after_pass(&BTreeSet::new(), &BTreeSet::new(), &[], &[], &[], &[]).is_empty());
    }

    /// Отказы рисования шрифтов (бриф S1-18, Р11): своя метка, признак и вид; «Илья»
    /// делит группу с жалобами gs, виды не двоятся.
    #[test]
    fn refused_fonts_keep_kinds() {
        let refused = |task, feature, kind: &str| Refused {
            task,
            feature,
            kind: kind.into(),
        };
        let all = [
            refused("Ilya", Feature::TextUnembedded, "шрифт вне карты /FooBar"),
            refused("R8+", Feature::TextTrueType, "CFF2"),
            refused("gs draws, we do not", Feature::TextTrueType, "нет hmtx"),
            refused("Ilya", Feature::TextTrueType, "битая программа шрифта (x)"),
        ];
        let missing = after_pass(
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[],
            &["жалоба".into()],
            &[],
            &all,
        );
        assert_eq!(
            list(&missing),
            "Ilya: gs_repair, text_unembedded, text_truetype (жалоба; шрифт вне карты \
             /FooBar; битая программа шрифта (x)); R8+: text_truetype (CFF2); gs draws, \
             we do not: text_truetype (нет hmtx)"
        );
    }

    /// 10⁵ шрифтов вне карты — 10⁵ разных видов (ревью диффа S1-18 шага 4, Н6): в
    /// списке первые [`KINDS`] по порядку отказов и «ещё N»; повтор вида не считается.
    #[test]
    fn many_kinds_are_counted() {
        let n = 100_000;
        let mut all: Vec<Refused> = (0..n)
            .map(|k| Refused {
                task: "Ilya",
                feature: Feature::TextUnembedded,
                kind: format!("шрифт вне карты /F{k:06}"),
            })
            .collect();
        all.push(all[0].clone());
        let missing = after_pass(&BTreeSet::new(), &BTreeSet::new(), &[], &[], &[], &all);
        let kinds = &missing[0].kinds;
        assert_eq!(kinds.len(), KINDS + 1);
        assert_eq!(
            kinds[..KINDS],
            all[..KINDS]
                .iter()
                .map(|r| r.kind.clone())
                .collect::<Vec<_>>()[..]
        );
        assert_eq!(kinds[KINDS], format!("{} more", n - KINDS));
    }

    /// Задача, которой нет в списке меток (признак соседа, например `"R9+"`): метка —
    /// строка задачи, место — после «Илья»; две такие задачи — две группы (ревью диффа
    /// шагов 4–5 S1-14, п. 2; `R5+` S1-15 и `R7+` S1-17 теперь известны — пример сменён
    /// по A1 брифов S1-15 и S1-17).
    #[test]
    fn unknown_task_keeps_its_name() {
        assert_eq!(label("R9+"), Some((25, "R9+")));
        assert_eq!(label("R5+"), Some((5, "R5+")));
        assert_eq!(label("R7+"), Some((7, "R7+ (S1-17)")));
        let missing = group([
            ("R8+", Feature::TextTrueType),
            ("R9+", Feature::Overprint),
            ("Ilya", Feature::GsRepair),
            ("R6", Feature::DeviceRgb),
            ("R9+", Feature::DeviceN),
        ]);
        assert_eq!(
            list(&missing),
            "R6 (S1-16): device_rgb; Ilya: gs_repair; R8+: text_truetype; \
             R9+: overprint, device_n"
        );
    }
}
