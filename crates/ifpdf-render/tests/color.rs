//! A3: синтетика цвета с gs (бриф S1-15). Хеши пластин лежат в `tests/color.tsv`:
//! строка на случай × режим × устройство × разрешение × набор профилей — имя, режим
//! (`normal`, `draft`), устройство, dpi, набор (`gsref`, `foreign`), sha256 входа, размер,
//! хеш набора пластин (как у `tests/synthetic.rs`; у `psdcmyk16` — со свободными местами,
//! если в общем буфере краска) или ожидание (`not_ready`, `error:<код>`).
//!
//! - `hashes` — везде, без gs: свой рендер против файла.
//! - `with_gs` — на macOS: эталон gs (рецепт с `--profiles` набора, кеш основной копии
//!   или `PDFE_GSREF_CACHE`) против файла и своего рендера; флаг жалобы `gsref` — как
//!   у случая. Вне macOS — пропуск; `PDFE_GSREF_SKIP=1` — явный пропуск.
//! - Пересчёт файла — только из эталонов gs: `PDFE_RENDER_REGEN=1 cargo test --release
//!   -p ifpdf-render --test color`. У строк «вне эталона» и «черновика», где gs рисует
//!   иначе по брифу, в файле — свой хеш.
//!
//! Случаи: все случаи `research/23` §10 (страницы по семействам; исключения A3 — своими
//! страницами) и свои семейства КП, Ф, И, П, О, Р (бриф A3; числа — `cases::own`).
//!
//! Catches: a colour conversion of the own render ≠ gs (spaces of `research/23` §10, own
//! families); axes: `tiffsep`/`psdcmyk16` — 8- and 16-bit conversion; `normal`/`draft` — the
//! draft colour path; profile sets `gsref`/`foreign` — the profile choice; 72 dpi — colour
//! reads no scale (S1-81-P6).

#[path = "color/cases.rs"]
mod cases;
#[path = "../../ifpdf-color/tests/common/mod.rs"]
mod colorkit;
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::*;
use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, render};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/color.tsv");
const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test color";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
    const ALL: [Device; 2] = [Device::Tiffsep, Device::Psd16];

    fn name(self) -> &'static str {
        match self {
            Device::Tiffsep => "tiffsep",
            Device::Psd16 => "psdcmyk16",
        }
    }

    fn bits(self) -> Bits {
        match self {
            Device::Tiffsep => Bits::Eight,
            Device::Psd16 => Bits::Sixteen,
        }
    }

    fn gsref(self) -> gsref::Device {
        match self {
            Device::Tiffsep => gsref::Device::Tiffsep,
            Device::Psd16 => gsref::Device::Psdcmyk16,
        }
    }
}

const DPI: u32 = 72;

/// Работа: случай × режим × устройство.
struct Job<'a> {
    case: &'a Case,
    draft: bool,
    device: Device,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!(
            "{}\t{}\t{}\t{DPI}\t{}",
            self.case.name,
            if self.draft { "draft" } else { "normal" },
            self.device.name(),
            self.case.set.name()
        )
    }

    fn options(&self) -> Options {
        let mut o = common::gs_options(DPI);
        o.bits = self.device.bits();
        o.draft = self.draft;
        o.profiles = self.case.set.render();
        // Имена (а) в наборе — только средство (S1-50 Ц5а; строки, где они предмет, ушли).
        o.unavailable = common::names_means();
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), DPI);
        r.profiles = Some(self.case.set.recipe());
        r
    }

    /// Истина строки — эталон gs.
    fn by_gs(&self) -> bool {
        if self.draft {
            self.case.draft == Draft::Match
        } else {
            matches!(self.case.expect, Expect::Match | Expect::MatchKind(..))
        }
    }
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
            jobs.push(Job {
                case,
                draft: false,
                device,
            });
            if case.draft != Draft::No {
                jobs.push(Job {
                    case,
                    draft: true,
                    device,
                });
            }
        }
    }
    jobs
}

/// Свой рендер: растр `gsref` (у `psdcmyk16` — со свободными местами) или ошибка.
fn ours(
    pdf: &[u8],
    options: &Options,
    device: Device,
) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_spent(pdf, options, device).map(|(r, codes, _)| (r, codes))
}

/// The raster of [`ours_spent`] as the checks take it: plate hash, size, plate names.
#[derive(Clone)]
struct Hashed {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
}

/// What [`ours_spent`] gives, the raster reduced to [`Hashed`].
type Seen = (Hashed, Vec<&'static str>, ifpdf_render::Spent);

fn hashed(
    result: Result<(gsref::Rendered, Vec<&'static str>, ifpdf_render::Spent), Error>,
) -> Result<Seen, Error> {
    result.map(|(r, codes, spent)| {
        let hashed = Hashed {
            hash: plates_hash(&r),
            width: r.width,
            height: r.height,
            names: r.plates.iter().map(|p| p.name.clone()).collect(),
        };
        (hashed, codes, spent)
    })
}

/// [`ours_spent`] reduced to [`Seen`], once per process for an input, options and device
/// (S1-81-P6, pattern 1: `hashes` and `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options, device: Device) -> Result<Seen, Error> {
    match device {
        Device::Tiffsep => common::shared::memo(pdf, options, |pdf, options| {
            hashed(ours_spent(pdf, options, Device::Tiffsep))
        }),
        Device::Psd16 => common::shared::memo(pdf, options, |pdf, options| {
            hashed(ours_spent(pdf, options, Device::Psd16))
        }),
    }
}

/// Plate names of the own render, for [`in_order_of`]; none on a refusal.
fn own_names(pdf: &[u8], options: &Options, device: Device) -> Vec<Vec<u8>> {
    own_seen(pdf, options, device)
        .map(|(r, ..)| r.names)
        .unwrap_or_default()
}

/// [`ours`] и работа рендера (счёт видов S1-50).
fn ours_spent(
    pdf: &[u8],
    options: &Options,
    device: Device,
) -> Result<(gsref::Rendered, Vec<&'static str>, ifpdf_render::Spent), Error> {
    // P02: байт 0 в имени — отказ разбора (Вопрос 1), это ошибка модели, а не паника.
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("страница 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let rendered = match device {
            Device::Tiffsep => to_gsref(&r.plates),
            Device::Psd16 => to_gsref_psd(&r.plates),
        };
        (rendered, codes, r.spent)
    })
}

/// Строки, ушедшие из «совпал» по виду S1-50 (бриф S1-50, «Наборы с эталонами gs»;
/// вариант по строке, [`common::KindRow`]; режим `normal`): в файле — хеш gs; свой ≠ ему,
/// счёт вида > 0, рендер с видом в наборе = ему.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "§10-G",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[ColorKind::Cal],
        why: "§10, семейство G: DeviceGray — K = 1 − g без намерения, ICCBased sGrey — своим профилем (ISO 32000-2 §10.3.2 → §10.4.2.3, §8.6.5.5); gs — кривая K по намерению, sGrey как DeviceGray",
    },
    KindRow {
        case: "§10-G",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[ColorKind::Cal],
        why: "§10, семейство G: DeviceGray — K = 1 − g без намерения, ICCBased sGrey — своим профилем (ISO 32000-2 §10.3.2 → §10.4.2.3, §8.6.5.5); gs — кривая K по намерению, sGrey как DeviceGray",
    },
    KindRow {
        case: "§10-I",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "§10, база Indexed DeviceGray — K = 1 − g; gs — кривая K (расходится в 16 битах)",
    },
    KindRow {
        case: "§10-G18",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "неизвестное намерение → R, тон 0,0625: K = 1 − g; gs — кривая K",
    },
    KindRow {
        case: "§10-G18",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "неизвестное намерение → R, тон 0,0625: K = 1 − g; gs — кривая K",
    },
    KindRow {
        case: "КП-CG-Perceptual",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-CG-Perceptual",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-CG-RelativeColorimetric",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-CG-RelativeColorimetric",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-CG-Saturation",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-CG-Saturation",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-CG-AbsoluteColorimetric",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-CG-AbsoluteColorimetric",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "рампа Separation с запасным DeviceGray — K = 1 − g без намерения; gs — кривая K по намерению (тона рампы расходятся и при R)",
    },
    KindRow {
        case: "КП-indexed",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "база Indexed DeviceGray — K = 1 − g; gs — кривая K (расходится в 16 битах)",
    },
    KindRow {
        case: "И-icc-gray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased с байтами sGrey — своим профилем (ISO 32000-2 §8.6.5.5, §10.3.1); gs — как DeviceGray (кривая K)",
    },
    KindRow {
        case: "И-icc-gray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased с байтами sGrey — своим профилем (ISO 32000-2 §8.6.5.5, §10.3.1); gs — как DeviceGray (кривая K)",
    },
    KindRow {
        case: "И-icc-gray-ramp-RelativeColorimetric",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased с байтами sGrey при R — своим профилем; gs — кривая K",
    },
    KindRow {
        case: "И-icc-gray-ramp-RelativeColorimetric",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased с байтами sGrey при R — своим профилем; gs — кривая K",
    },
    KindRow {
        case: "И-gray-icc-first",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-icc-first",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-dev-first",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-dev-first",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-alt-first",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-alt-first",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-idx-icc",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-idx-icc",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-icc-abs",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-icc-abs",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "«первое событие» серого при намерении не R: по стандарту порядка нет — DeviceGray K = 1 − g, ICCBased своим профилем; gs — связь sGrey или кривая по первому событию",
    },
    KindRow {
        case: "И-gray-cs",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "И-gray-cs",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "И-gray-cs-after",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "И-gray-cs-after",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "И-gray-cs-other",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "И-gray-cs-other",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "И-gray-cs-fill",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "И-gray-cs-fill",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "регистрация плашки с запасным DeviceGray при P: по стандарту связи не строит, DeviceGray — K = 1 − g; gs — связь sGrey → выход",
    },
    KindRow {
        case: "О-gray-OP0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "DeviceGray под оверпринтом — K = 1 − g; gs — кривая K (расходится в 16 битах)",
    },
    KindRow {
        case: "О-gray-OP1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "DeviceGray под оверпринтом — K = 1 − g; gs — кривая K (расходится в 16 битах)",
    },
    KindRow {
        case: "О-cache-intent",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "серое при P — K = 1 − g без намерения; gs — кривая K по намерению",
    },
    KindRow {
        case: "О-cache-intent",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "серое при P — K = 1 − g без намерения; gs — кривая K по намерению",
    },
    KindRow {
        case: "§10-R",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "§10-R",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[ColorKind::Cal],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "И-calrgb-0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calrgb-0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calrgb-1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calrgb-1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "О-lab-OP0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "О-lab-OP0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "О-lab-OP1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "О-lab-OP1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "И-icc-pso-saturation",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::BpcIso,
        also: &[],
        why: BPC_ISO_WHY,
    },
    KindRow {
        case: "И-icc-pso-saturation",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::BpcIso,
        also: &[],
        why: BPC_ISO_WHY,
    },
];

/// S1-50 landing 8: PSO → output at Saturation is an ISO 18619 link (ISO 32000-2 §8.6.5.9;
/// PSO black point L* 0.53 by ISO 18619 §4.2.3 against 0 of lcms); gs uses the lcms one.
const BPC_ISO_WHY: &str = "C12: ISO 18619 black point compensation at Saturation";

/// Строка работы в [`KIND_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    (!job.draft)
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), DPI))
        .flatten()
}

/// Рендер с видом строки в наборе: хеш.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    own_seen(&job.case.pdf, &with_kind(&job.options(), row), job.device)
        .map(|(r, ..)| r.hash)
        .map_err(|e| format!("рендер с видом: {e}"))
}

/// Проверка строки варианта против хеша gs `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, _, spent) =
        own_seen(&job.case.pdf, &job.options(), job.device).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash.clone(), &spent, &kind_hash(job, row)?, file)
}

/// Свой итог работы: хеш или ожидание, размер.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let options = job.options();
    let result = match own_seen(&job.case.pdf, &options, job.device) {
        Err(Error::Pdf(error)) if job.case.expect == Expect::Error && !job.draft => {
            return Ok((format!("error:{}", error.kind.code()), "-".into()));
        }
        other => other,
    };
    // By the standard with a kind without a gs rule, or "matched" with it (S1-50 C5c): the
    // kind is counted.
    if let (Expect::StandardKind(kind, clause) | Expect::MatchKind(kind, clause), Ok((_, _, spent))) =
        (job.case.expect, &result)
        && !job.draft
        && spent.color_gs_differs[kind.index()] == 0
    {
        return Err(format!(
            "by the standard ({clause}) without a {} count: {:?}",
            kind.name(),
            spent.color_gs_differs
        ));
    }
    // «Совпал» — без счёта видов S1-50, кроме «первого события» Ц1 (бриф S1-50). The check
    // runs before the hash comparison: its message names the row's expectation, not a hash
    // match (S1-50 C5c analysis, `measurements.md`).
    if let (Expect::Match, Ok((_, _, spent)), None) = (job.case.expect, &result, kind_of(job))
        && !job.draft
        && let Some(e) = kinds_on_match(spent)
    {
        return Err(e);
    }
    let result = result.map(|(r, codes, _)| (r, codes));
    match (job.draft, job.case.expect, result) {
        (false, Expect::NotReady(label), Err(Error::NotReady(missing))) => {
            if missing.iter().any(|m| m.task == label) {
                Ok(("not_ready".into(), "-".into()))
            } else {
                Err(format!("ждали NotReady «{label}», вышло {missing:?}"))
            }
        }
        (false, Expect::NotReady(label), other) => Err(format!(
            "ждали NotReady «{label}», вышло {:?}",
            other.map(|_| "Ok")
        )),
        (false, Expect::Own, Ok((r, codes))) => {
            if codes.contains(&"pdf.gs_limit") {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!("вне эталона без pdf.gs_limit: {codes:?}"))
            }
        }
        (false, Expect::StandardAs(_), Ok((r, codes))) => {
            if codes.contains(&ifpdf_color::BY_STANDARD) {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!("по стандарту без pdf.by_standard: {codes:?}"))
            }
        }
        (false, Expect::Error, other) => Err(format!(
            "ждали ошибку модели, вышло {:?}",
            other.map(|_| "Ok")
        )),
        (_, _, Ok((r, _))) => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
        (_, _, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// Каналы `psdcmyk16` идут у gs по плашкам `/Resources` страницы (S1-13, З3), а хеш
/// A3 — в порядке `tiffsep` (регистрации): пластины эталона — в порядке имён своего
/// рендера (его порядок регистрации сверяет `tiffsep`); незнакомые имена — за ними,
/// безымянные — в конце, порядок внутри групп сохраняется.
fn in_order_of(reference: &gsref::Rendered, own: &[Vec<u8>]) -> gsref::Rendered {
    let names: Vec<&[u8]> = own
        .iter()
        .map(Vec::as_slice)
        .filter(|n| !n.is_empty())
        .collect();
    let rank = |plane: &gsref::Plane| {
        if plane.name.is_empty() {
            return usize::MAX;
        }
        names
            .iter()
            .position(|n| *n == plane.name.as_slice())
            .unwrap_or(usize::MAX - 1)
    };
    let mut ordered = reference.clone();
    ordered.plates.sort_by_key(rank);
    ordered
}

fn read_file() -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, mode, device, dpi, set, sha, size, value] = cols[..] else {
            panic!("строка color.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{mode}\t{device}\t{dpi}\t{set}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

/// Эталон gs строится одним процессом разом: промах кеша не запускает пул gs.
static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // Не больше 4 потоков; gs — по одному процессу разом ([`GS`]), решение Ильи о
    // нагрузке 2026-11-29 (`docs/DECISIONS.md`).
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(4);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(k) else { break };
                    let value = f(job);
                    out.lock().unwrap()[k] = Some(value);
                }
            });
        }
    });
    out.into_inner()
        .unwrap()
        .into_iter()
        .map(Option::unwrap)
        .collect()
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: пропуск — идёт пересчёт файла");
        return;
    }
    let cases = all();
    let jobs = jobs(&cases);
    let file = read_file();
    let errors: Vec<String> = parallel(&jobs, |job| {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let Some((file_sha, size, value)) = file.get(&key) else {
            return Some(format!("{key}: нет строки в файле; {HINT}"));
        };
        if *file_sha != sha {
            return Some(format!("{key}: вход изменился; {HINT}"));
        }
        if let Some(row) = kind_of(job) {
            return kind_result(job, row, value)
                .err()
                .map(|e| format!("{key}: {e}"));
        }
        match own_result(job) {
            Ok((hash, own_size)) if hash == *value && (own_size == "-" || own_size == *size) => {
                None
            }
            Ok((hash, own_size)) => Some(format!(
                "{key}: свой {hash} {own_size}, файл {value} {size}"
            )),
            Err(e) => Some(format!("{key}: {e}")),
        }
    })
    .into_iter()
    .flatten()
    .collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "синтетика цвета: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика цвета: {total} из {total} по файлу");
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    let cases = all();
    let jobs = jobs(&cases);
    let cache = cache();
    let inputs = Temp::new("color-inputs");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let results = parallel(&jobs, |job| -> (String, Option<String>) {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let own = own_result(job);
        let mut errors = Vec::new();
        // Эталон — у всего, что gs рисует по рецепту (вне эталона и P02 — без него).
        let gs = if matches!(job.case.expect, Expect::Own | Expect::Error) {
            None
        } else {
            let input = input(&inputs.0, &job.case.name, &job.case.pdf);
            let reference = common::shared::reference(&cache, &input, &job.recipe(), &GS);
            match reference {
                Ok((reference, complaint)) => {
                    let want = job.case.complaint[usize::from(job.device == Device::Psd16)];
                    if complaint != want {
                        errors.push(format!("флаг жалобы gs {complaint}, ждали {want}"));
                    }
                    Some(reference)
                }
                Err(e) => {
                    errors.push(format!("нет эталона gs: {e:?}"));
                    None
                }
            }
        };
        // Эталон в порядке плоскостей своего рендера (`psdcmyk16`) и его хеш.
        let gs = gs.map(|reference| {
            let reference = if job.device == Device::Psd16 {
                in_order_of(
                    &reference,
                    &own_names(&job.case.pdf, &job.options(), job.device),
                )
            } else {
                reference
            };
            let hash = plates_hash(&reference);
            (reference, hash)
        });
        if let (false, Expect::StandardAs(clause), Some((_, hash)), Ok((own_hash, _))) =
            (job.draft, job.case.expect, &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match &job.case.twin {
                Some(twin) => {
                    let input = input(&inputs.0, &format!("{}-двойник", job.case.name), twin);
                    let reference = common::shared::reference(&cache, &input, &job.recipe(), &GS);
                    match reference {
                        Ok((reference, _)) => {
                            let reference = if job.device == Device::Psd16 {
                                in_order_of(
                                    &reference,
                                    &own_names(&job.case.pdf, &job.options(), job.device),
                                )
                            } else {
                                reference
                            };
                            let twin_hash = plates_hash(&reference);
                            if *own_hash != twin_hash {
                                // Свой хеш двойника: где расхождение — в чтении gs или в
                                // своём по стандарту.
                                let own_twin = ours(twin, &job.options(), job.device)
                                    .map(|(r, _)| plates_hash(&r));
                                errors.push(format!(
                                    "по стандарту ({clause}): свой {own_hash} ≠ gs двойника \
                                     {twin_hash} (свой двойника {own_twin:?})"
                                ));
                            }
                        }
                        Err(e) => errors.push(format!("нет эталона gs двойника: {e:?}")),
                    }
                }
                None => errors.push(format!("по стандарту ({clause}) без двойника")),
            }
        }
        // By the standard with a kind without a gs rule (S1-50 C5c): own ≠ gs.
        if let (false, Expect::StandardKind(kind, clause), Some((_, hash)), Ok((own_hash, _))) =
            (job.draft, job.case.expect, &gs, &own)
            && own_hash == hash
        {
            errors.push(format!(
                "by the standard ({clause}, kind {}), but own equals gs: the row is stale",
                kind.name()
            ));
        }
        // Строка варианта (бриф S1-50): с gs сверяется рендер с видом в наборе, а свой
        // обязан отличаться.
        let kind = kind_of(job);
        let options = match kind {
            Some(row) => with_kind(&job.options(), row),
            None => job.options(),
        };
        let compared = match kind {
            Some(row) => {
                if let (Ok((own_hash, _)), Some((_, hash))) = (&own, &gs)
                    && own_hash == hash
                {
                    errors.push("по стандарту = gs, а строка в KIND_ROWS".into());
                }
                kind_hash(job, row).map(|hash| (hash, String::new()))
            }
            None => own.clone(),
        };
        let line_value = if job.by_gs() {
            match &gs {
                Some((reference, hash)) => {
                    let hash = hash.clone();
                    let size = format!("{}x{}", reference.width, reference.height);
                    match &compared {
                        Ok((own_hash, _)) if *own_hash == hash => {}
                        Ok(_) => {
                            let ours = ours(&job.case.pdf, &options, job.device).ok();
                            let diff = ours.map_or(String::new(), |(side, _)| {
                                let results = gsref::compare(&side, reference, &thresholds);
                                let units: Vec<String> = results
                                    .units
                                    .iter()
                                    .filter(|u| u.diff > 0)
                                    .map(|u| {
                                        format!(
                                            "{} diff {} real {}",
                                            String::from_utf8_lossy(&u.name),
                                            u.diff,
                                            u.real
                                        )
                                    })
                                    .collect();
                                format!(
                                    "{:?}; плоскостей {} / {}; {}",
                                    results.verdict(),
                                    side.plates.len(),
                                    reference.plates.len(),
                                    units.join(", ")
                                )
                            });
                            errors.push(format!("свой ≠ gs: {diff}"));
                        }
                        Err(e) => errors.push(e.clone()),
                    }
                    Some((hash, size))
                }
                None => None,
            }
        } else {
            match &own {
                Ok(value) => Some(value.clone()),
                Err(e) => {
                    errors.push(e.clone());
                    None
                }
            }
        };
        let line = match &line_value {
            Some((value, size)) => format!("{key}\t{sha}\t{size}\t{value}"),
            None => format!("{key}\t{sha}\t-\tошибка"),
        };
        if !regen {
            match (file.get(&key), &line_value) {
                (Some((file_sha, _, _)), _) if *file_sha != sha => {
                    errors.push(format!("вход изменился; {HINT}"))
                }
                (Some((_, _, value)), Some((want, _))) if value != want => {
                    errors.push(format!("файл {value} ≠ {want}; {HINT}"))
                }
                (None, _) => errors.push(format!("нет строки в файле; {HINT}")),
                _ => {}
            }
        }
        let error = (!errors.is_empty()).then(|| format!("{key}: {}", errors.join("; ")));
        (line, error)
    });
    if regen {
        let mut text = String::from(
            "# Синтетика цвета S1-15 (бриф A3): имя\tрежим\tустройство\tdpi\tнабор\tsha256 \
             входа\tразмер\tхеш пластин или ожидание. Пересчёт — только из эталонов gs.\n",
        );
        for (line, _) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("color.tsv пересчитан");
    }
    let errors: Vec<String> = results.into_iter().filter_map(|(_, e)| e).collect();
    let total = jobs.len();
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    assert!(
        errors.is_empty(),
        "синтетика цвета с gs{kept}: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика цвета с gs: {total} из {total}");
}

/// С7, ISO 32000-1 §8.6.6.3 и Annex C: индекс Indexed — к ближайшему целому от числа,
/// как записано, а не от float разбора gs: 2,4999999 во float — ровно 2,5 (gs и
/// округление float дают 3), по стандарту — 2, с `pdf.by_standard`. Цвет, вернувшийся
/// после `Q`, тоже берёт точное число (по `set_by`).
#[test]
fn indexed_index_from_lexeme() {
    let run = |cell: &str| {
        let pdf = pdf10("0 0 2 2", &format!("q {cell} 0 0 1 1 re f Q"), "");
        let case = case("index", pdf.clone());
        let job = Job {
            case: &case,
            draft: false,
            device: Device::Psd16,
        };
        let (rendered, codes) = ours(&pdf, &job.options(), Device::Psd16).expect("рендер");
        (plates_hash(&rendered), codes)
    };
    let (two, _) = run("/IC cs 2 sc");
    let (three, _) = run("/IC cs 3 sc");
    assert_ne!(two, three);
    for cell in ["/IC cs 2.4999999 sc", "/IC cs 2.4999999 sc q /IC cs 1 sc Q"] {
        let (got, codes) = run(cell);
        assert_eq!(got, two, "{cell}");
        assert!(
            codes.contains(&ifpdf_color::BY_STANDARD),
            "{cell}: {codes:?}"
        );
    }
    let (half, codes) = run("/IC cs 2.5 sc");
    assert_eq!(half, three);
    assert!(!codes.contains(&ifpdf_color::BY_STANDARD), "{codes:?}");
}

/// Число случаев по семействам (бриф A3: §10 — все; свои — не меньше 100).
#[test]
fn families_are_complete() {
    let cases = all();
    let count = |prefix: &str| cases.iter().filter(|c| c.name.starts_with(prefix)).count();
    // §10: 146 случаев из таблицы (без P02, N05, P01) и P02 — на страницах.
    let in_pages: usize = section10()
        .iter()
        .map(|(_, ids, _)| ids.len())
        .sum::<usize>();
    // N05 и P01 ушли из набора с эталонами gs (S1-50 Ц5а).
    assert_eq!(
        in_pages,
        colorkit::table::CASES.len() + 1 - cases::NAMES_A.len()
    );
    for (family, least) in [
        ("КП-", 8),
        ("Ф-", 30),
        ("И-", 20),
        // П-none-prefix ушла в `color_standard.rs` (S1-50 Ц5а, К3).
        ("П-", 19),
        ("О-", 25),
        ("Р-", 8),
    ] {
        assert!(count(family) >= least, "{family}: {}", count(family));
    }
    let own: usize = ["КП-", "Ф-", "И-", "П-", "О-", "Р-"]
        .iter()
        .map(|f| count(f))
        .sum();
    assert!(own >= 100, "своих {own}");
    let mut names: Vec<&str> = cases.iter().map(|c| c.name.as_str()).collect();
    names.sort_unstable();
    let total = names.len();
    names.dedup();
    assert_eq!(names.len(), total, "имена случаев повторяются");
}

/// Пределы Р14 на синтетике: наибольший счёт цвета и плоскостей плашек у случаев
/// «совпал» при 600 dpi (16 бит, набор случая) — таблица в stderr. Запас (ответ
/// координатора в `review.md` S1-15): `function_ops` — не меньше 1000×; `decoded` и
/// `cache` — не меньше 16× (их задаёт один профиль CMYK и его связь); `links` и
/// `spots` — только в таблице. `#[ignore]`, release:
/// `cargo test --release -p ifpdf-render --test color -- --ignored color_spent_at_600 --nocapture`.
#[test]
#[ignore]
fn color_spent_at_600() {
    let limits = ifpdf_render::ColorLimits::default();
    let mut max: [(u64, String); 5] = Default::default();
    for case in all() {
        if case.expect != Expect::Match {
            continue;
        }
        let mut options = common::gs_options(600);
        options.bits = Bits::Sixteen;
        options.profiles = case.set.render();
        options.unavailable = common::names_means();
        let doc = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(case.pdf.clone()),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let r = render(&doc, &page, &options).unwrap();
        let spent = &r.spent.color;
        let spots =
            (r.plates.planes.len() as u64).saturating_sub(4) + r.plates.shared.is_some() as u64;
        let values = [
            spent.function_ops,
            spent.links as u64,
            spent.decoded,
            spent.memory,
            spots,
        ];
        for (slot, v) in max.iter_mut().zip(values) {
            if v > slot.0 {
                *slot = (v, case.name.clone());
            }
        }
    }
    // Наименьший запас: `None` — только в таблице.
    let rows = [
        ("function_ops", limits.function_ops, Some(1000)),
        ("links", limits.links as u64, None),
        ("decoded", limits.decoded as u64, Some(16)),
        ("cache", limits.cache as u64, Some(16)),
        ("spots", limits.spots as u64, None),
    ];
    eprintln!("синтетика цвета: счёт\tнаибольшее\tпредел\tзапас\tгде");
    let mut short = Vec::new();
    for ((what, limit, least), (value, at)) in rows.iter().zip(&max) {
        let margin = limit / (*value).max(1);
        eprintln!("синтетика цвета: {what}\t{value}\t{limit}\t{margin}×\t{at}");
        if let Some(least) = least
            && margin < *least
        {
            short.push(format!("{what} {margin}× < {least}× ({at})"));
        }
    }
    assert!(
        short.is_empty(),
        "запас меньше порога: {}",
        short.join(", ")
    );
}

/// A6 (бриф S1-15): замены байта синтетики A3, как A6 S1-14 — тело файла (содержимое,
/// ресурсы, функции, профили) до таблицы xref; длина файла та же. Рендер обоих режимов
/// без паники: итог `Ok` или `Err`.
#[test]
fn byte_replacements() {
    const REPLACEMENTS: [u8; 8] = [0x00, b'(', b'[', b'<', b'9', b'/', b'{', b'}'];
    let mut rng = Lcg(0x5115_a6b1);
    let cases = all();
    let (mut ok, mut failed) = (0, 0);
    for (k, case) in cases.iter().enumerate() {
        let body = case
            .pdf
            .windows(5)
            .rposition(|w| w == b"xref\n")
            .unwrap_or(case.pdf.len());
        for j in 0..6 {
            let mut pdf = case.pdf.clone();
            let at = 15 + rng.below((body - 15) as u64) as usize;
            pdf[at] = REPLACEMENTS[rng.below(REPLACEMENTS.len() as u64) as usize];
            let mut options = common::gs_options(DPI);
            options.draft = (k + j) % 2 == 1;
            match ours(&pdf, &options, Device::Tiffsep) {
                Ok(_) => ok += 1,
                Err(_) => failed += 1,
            }
        }
    }
    eprintln!("замены байта A3: Ok {ok}, отказов {failed}");
    assert!(ok > 0 && failed > 0);
}

/// `Profiles::bytes` (бриф S1-21, Р5 п. 3): превью переводит композит теми же байтами,
/// что у рендера, — отданными набору или встроенными (`cmyk` и `output` — один файл).
#[test]
fn profile_bytes() {
    let foreign = Set::Foreign.render();
    let b = foreign.bytes();
    assert_eq!(
        (b.gray, b.rgb, b.cmyk, b.output),
        (GREY, SRGB, CGATS, ISOCOATED)
    );
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    assert_eq!(
        (b.gray, b.rgb, b.cmyk, b.output),
        (GREY, SRGB, ISOCOATED, ISOCOATED)
    );
}
