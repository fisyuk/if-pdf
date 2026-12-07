//! Перепись возможностей страницы (`research/20` §7, «Учёт задачи»): признак — задача,
//! которая его умеет. Страница готова к рендеру, когда готовы все её признаки.

macro_rules! features {
    ($($variant:ident = $name:literal, $task:literal;)*) => {
        /// A census feature. The name is stable, for CSV.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
        pub enum Feature {
            $($variant,)*
        }

        impl Feature {
            pub const ALL: &'static [Feature] = &[$(Feature::$variant,)*];

            /// The stable name.
            pub fn name(self) -> &'static str {
                match self {
                    $(Feature::$variant => $name,)*
                }
            }

            /// The task that handles the feature.
            pub fn task(self) -> &'static str {
                match self {
                    $(Feature::$variant => $task,)*
                }
            }
        }
    };
}

features! {
    Path = "path", "R4";
    ClipPath = "clip_path", "R4";
    DeviceGray = "device_gray", "R4";
    DeviceCmyk = "device_cmyk", "R4";
    DeviceRgb = "device_rgb", "R5";
    CalGray = "cal_gray", "R5";
    CalRgb = "cal_rgb", "R5";
    CalCmyk = "cal_cmyk", "R5";
    Lab = "lab", "R5";
    IccBased = "icc", "R5";
    Indexed = "indexed", "R5";
    Separation = "separation", "R5";
    DeviceN = "device_n", "R5";
    NChannel = "nchannel", "R5";
    SeparationAll = "all", "R5";
    SeparationNone = "none", "R5";
    Overprint = "overprint", "R5";
    // `/DefaultGray`, `/DefaultCMYK` текущих ресурсов при выборе DeviceGray, DeviceCMYK —
    // замена по ISO 32000-2 §8.6.5.6 (бриф S1-49, посадка 2; решение Ильи 2026-12-03:
    // ICCBased не выходного профиля переводит и чистый K — заметка `render.default_applied`).
    // `/DefaultRGB` — признак `default_rgb`.
    DefaultSpace = "default_space", "R5";
    DeviceParams = "device_params", "R5";
    Image = "image", "R7";
    InlineImage = "inline_image", "R7";
    ImageRaw = "image_raw", "R7";
    ImageFlate = "image_flate", "R7";
    ImageLzw = "image_lzw", "R7";
    ImageDct = "image_dct", "R7";
    ImageJpx = "image_jpx", "R7";
    ImageJbig2 = "image_jbig2", "R7";
    ImageCcitt = "image_ccitt", "R7";
    ImageRunLength = "image_run_length", "R7";
    ImageAscii = "image_ascii", "R7";
    ImageBits1 = "image_bits_1", "R7";
    ImageBits2 = "image_bits_2", "R7";
    ImageBits4 = "image_bits_4", "R7";
    ImageBits8 = "image_bits_8", "R7";
    ImageBits16 = "image_bits_16", "R7";
    ImageStencil = "image_stencil", "R7";
    ImageColorKey = "image_color_key", "R7";
    ImageExplicitMask = "image_explicit_mask", "R7";
    ImageSoftMask = "image_soft_mask", "R10";
    ImageDecode = "image_decode", "R7";
    ImageInterpolate = "image_interpolate", "R7";
    TextType1 = "text_type1", "R8";
    // Бриф S1-18, Р11: `MMType1` — задача «R8+» (очередь); предопределённые CMap и
    // CMap-потоки — S1-41, посадка 2.
    TextMMType1 = "text_mmtype1", "R8+";
    TextTrueType = "text_truetype", "R8";
    TextType0Identity = "text_type0_identity", "R8";
    TextType0Vertical = "text_type0_vertical", "R8";
    TextType0Predefined = "text_type0_predefined", "R8";
    TextType0Stream = "text_type0_stream", "R8";
    TextType3 = "text_type3", "R8";
    FontProgramMetrics = "font_program_metrics", "R8";
    TextClip = "text_clip", "R8";
    TextClipEmpty = "text_clip_empty", "R8";
    // Бриф S1-18, Р11: новые — в конце блока R8. Видимый глиф не Type 3 в режиме `Tr`
    // 1, 2, 5, 6 — обводка пути глифа (шаг 5, после S1-24).
    TextStroke = "text_stroke", "R8";
    // Нет программы у простого шрифта (кроме Type 3) или у потомка Type0 (ISO
    // 32000-1 §9.5): подстановка по своей карте (Р5).
    TextUnembedded = "text_unembedded", "R8";
    ShadingFunction = "shading_1", "R9";
    ShadingAxial = "shading_2", "R9";
    ShadingRadial = "shading_3", "R9";
    ShadingFreeForm = "shading_4", "R9";
    ShadingLattice = "shading_5", "R9";
    ShadingCoons = "shading_6", "R9";
    ShadingTensor = "shading_7", "R9";
    ShadingPattern = "shading_pattern", "R9";
    // Бриф S1-19, Р9: плиточные паттерны в S1-19 не входят — S1-49, посадка 3 (рендер
    // готов; в компоновщике — «R10 (S1-20, шаг 5)», пока его нет).
    TilingColored = "tiling_colored", "R9";
    TilingUncolored = "tiling_uncolored", "R9";
    FormGroup = "form_group", "R10";
    PageGroup = "page_group", "R10";
    GroupIsolated = "group_isolated", "R10";
    GroupKnockout = "group_knockout", "R10";
    SoftMaskLuminosity = "soft_mask_luminosity", "R10";
    SoftMaskAlpha = "soft_mask_alpha", "R10";
    BlendMode = "blend_mode", "R10";
    ConstantAlpha = "constant_alpha", "R10";
    AlphaIsShape = "alpha_is_shape", "R10";
    TextKnockout = "text_knockout", "R10";
    // Бриф S1-21, Р9: вид аннотаций готов с частью 2, слои — с частью 1; `ifpdf-render`
    // метки «R11» и «R11 слои» не держит. Аннотация без `/AP` — «пусто», починка или
    // `annotation_synth` (Р3).
    Annotation = "annotation", "R11";
    OptionalContent = "optional_content", "R11 layers";
    XObjectOc = "xobject_oc", "R11 layers";
    // Бриф S1-21, Р2, Р3, Р9: свой рисунок gs (рамка `Link` с видом без `/BS`, окно
    // `Popup`, вид без `/AP`), `/FixedPrint`, PDF 2.0 `/CA`, `/ca`, `/BM` и `NoRotate`
    // на повёрнутой странице — «R11+», вне задачи.
    AnnotationSynth = "annotation_synth", "R11+";
    AnnotationFixedPrint = "annotation_fixed_print", "R11+";
    AnnotationOpacity = "annotation_opacity", "R11+";
    AnnotationNoRotate = "annotation_no_rotate", "R11+";
    // Бриф S1-20, Р3 п. 8 и Р13. Не в конце перечисления: последние три держит тест
    // S1-14 (`tests/s114.rs`, `new_features_come_last`); порядок прежних не меняется.
    // Задача — «R10+» (виды без модели; метка «R10+ (S1-20)» в `ifpdf-render`, шаг 4).
    // `image_smask_in_mask` — «R10» с шага 5а: рисуется по стандарту (ISO 32000-1,
    // табл. 89, `SMask`), где gs иначе — `pdf.by_standard`. `soft_light` — «R10» с
    // посадки 1 S1-49: рисуется по ISO 32000-1 §11.3.5 (16 бит — со счётом О13).
    SoftLight = "soft_light", "R10";
    ImageSmaskInMask = "image_smask_in_mask", "R10";
    GroupSubtype = "group_subtype", "R10+";
    GroupSpace = "group_space", "R10+";
    // Бриф S1-20, Р2: компоновщик gs включён по ресурсам страницы (`research/27` §1).
    // Ставит его `ifpdf-render` (модуль `gs_compositor`), интерпретатор — никогда.
    GsCompositor = "gs_compositor", "R10";
    // Бриф S1-29, Р5: неготовое рендера в группах, видимое переписи. Группа мягкой маски с
    // `/CS` (или `/ColorSpace`) ICCBased, CalGray, CalRGB, Lab — то же условие, что у
    // `open_mask` рендера; готов с S1-40 (бриф Р4, Р6: маска без управления цветом, как gs,
    // решение Ильи 2026-12-01 — «R10»), признак остаётся: видно, где маска CIE. CalRGB и
    // CalGray в дереве пространства рисования мягкой маски (само, база Indexed и узора,
    // запасное Separation и DeviceN) — у рендера модели нет («R5+»). Не в конце
    // перечисления: как у S1-20, последние четыре держит `tests/s114.rs`.
    SoftMaskCie = "soft_mask_cie", "R10";
    CalInSoftMask = "cal_in_soft_mask", "R5+";
    // Бриф S1-34, Р10: `/DefaultRGB` текущих ресурсов при выборе DeviceRGB — замена по
    // ISO 32000-2 §8.6.5.6. Не в конце перечисления: последние четыре держит
    // `tests/s114.rs`, новые — до `Transfer` (`tests/s129.rs`).
    DefaultRgb = "default_rgb", "R5";
    // Бриф S1-41, Р5; ревью диффа посадки 2, М3: отказ шрифта Type0 по CMap (имя не из
    // 141 и не `Identity-*`, битый поток) виден переписи без рендера (принцип 2). Класс —
    // «gs рисует, мы нет», как отказ `GsOnly`: Type0 простым шрифтом не подменяем, задачи
    // «на потом» нет (решение координатора, `review.md`, ревью диффа посадки 2, п. 6). Не
    // в конце перечисления: как у S1-20, последние четыре держит `tests/s114.rs`.
    TextType0CMapRefused = "text_type0_cmap_refused", "gs draws, we do not";
    // Бриф S1-15, Р10 п. 10, замер П1: `/TR`, `/TR2` функцией или массивом меняют
    // пластины gs; модель переноса не замерена. Не в конце перечисления: последние три
    // держит тест S1-14 (`tests/s114.rs`, `new_features_come_last`), как у S1-20.
    Transfer = "transfer", "R5+";
    GsRepair = "gs_repair", "Ilya";
    InkDrop = "ink_drop", "Ilya";
    // Бриф S1-14, Р2: новые — в конце, порядок признаков в CSV S1-12 не сдвигается.
    // Видимая обводка `S`, `s`, `B`, `B*`, `b`, `b*` — R4: рисует S1-24 (бриф S1-24, Р10
    // п. 7, Р12). Обводка узором, под текстовой обтравкой, в группе или в цвете не R4
    // остаётся неготовой через свои признаки.
    Stroke = "stroke", "R4";
    // `ri` или `/RI`, в том числе с неизвестным именем: R4 рисует все четыре намерения.
    Intent = "intent", "R4";
    // Бриф S1-24, Р10 п. 8: видимая обводка цветом-паттерном (плиточным или шейдингом)
    // держится до S1-19 — она красит узором область `stroke_area`.
    StrokePattern = "stroke_pattern", "S1-19";
}
