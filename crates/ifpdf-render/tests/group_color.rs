//! Синтетика S1-29 (бриф A3): цвет в группах прозрачности — процессные Separation и
//! DeviceN в группе со своим пространством (П), `/All` в группе (А) и в маске (МА), группа
//! мягкой маски с `/CS` CIE (МС, путь «без `/CS`», как gs — S1-40 Р4), Cal в маске; рендер
//! против хешей `group_color.tsv` и эталона gs (`tiffsep`, рецепт `gsref`: эталонный или с
//! CMYK PSO, `Recipe::Pso`). Пересчёт файла — `PDFE_RENDER_REGEN=1`, только из эталонов gs:
//!
//! ```sh
//! PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test group_color
//! ```
//!
//! Семейства и зёрна заданы коммитом до первой сверки с gs (бриф, шаг 0).
//!
//! Catches: a colour of a transparency group with its own space ≠ gs; axes: 72 and 300 dpi;
//! 600 dpi for families МС and МА; `psdcmyk16` at 72 dpi — 16-bit samples (S1-81-P6).

mod common;
#[path = "group_color/scene.rs"]
mod scene;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_content::{Feature, Interpreter};
use ifpdf_render::{Bits, ColorKind, Error, Options};
use scene::{
    CONTEXTS, Doc, MaskSpec, byte_tone, f2, grid, in_context, mask_page, tiles, width, wrap,
};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/group_color.tsv");
const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test group_color";

/// Ожидание.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Expect {
    /// «Совпал» с gs.
    Match,
    /// `NotReady`, в списке — метка задачи.
    NotReady(&'static str),
    /// По стандарту там, где gs ему противоречит (решение 2026-11-29): свой хеш и
    /// `pdf.by_standard`; эталон gs страницы отличается, эталон gs двойника — совпадает.
    StandardAs(&'static str),
}

struct Case {
    name: String,
    pdf: Vec<u8>,
    expect: Expect,
    /// Флаг жалобы gs.
    complaint: bool,
    twin: Option<Vec<u8>>,
    /// Двойник `psdcmyk16`, если двойник `tiffsep` на 16 битах не равен случаю по построению
    /// ([`non_paint`]); `None` — тот же [`Case::twin`].
    twin16: Option<Vec<u8>>,
    /// Набор профилей рецепта и рендера.
    set: Recipe,
}

fn case(name: impl Into<String>, pdf: Vec<u8>) -> Case {
    Case {
        name: name.into(),
        pdf,
        expect: Expect::Match,
        complaint: false,
        twin: None,
        twin16: None,
        set: Recipe::Gsref,
    }
}

impl Case {
    fn expect(mut self, expect: Expect) -> Case {
        self.expect = expect;
        self
    }

    fn complaint(mut self) -> Case {
        self.complaint = true;
        self
    }

    fn set(mut self, set: Recipe) -> Case {
        self.set = set;
        self
    }

    fn standard_as(mut self, clause: &'static str, twin: Vec<u8>) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    fn twin16(mut self, twin: Vec<u8>) -> Case {
        self.twin16 = Some(twin);
        self
    }

    /// Двойник для устройства `device`.
    fn twin_for(&self, device: Device) -> Option<&Vec<u8>> {
        match device {
            Device::Psd16 => self.twin16.as_ref().or(self.twin.as_ref()),
            Device::Tiffsep => self.twin.as_ref(),
        }
    }
}

/// Набор профилей рецепта и рендера: эталонный (`Set::Gsref`) или CMYK рецепта ≠
/// выходному — PSO Uncoated (набор `m_pso.py`). `Set::Foreign` (CGATS micro) группой
/// `/CS /DeviceCMYK` не годится: gs не рисует в неё DeviceCMYK («error executing PDF
/// token»), связь sRGB → CGATS не строится (`measurements.md` §8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recipe {
    Gsref,
    Pso,
}

impl Recipe {
    fn recipe(self) -> gsref::Profiles {
        match self {
            Recipe::Gsref => Set::Gsref.recipe(),
            Recipe::Pso => {
                let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
                let profile = |path: &str, bytes: &[u8]| gsref::recipe::Profile {
                    path: root.join(path),
                    sha256: gsref::sha256(bytes),
                };
                gsref::Profiles {
                    gray: profile("ifpdf-color/profiles/sGrey-v4.icc", GREY),
                    rgb: profile("ifpdf-color/profiles/sRGB.icc", SRGB),
                    cmyk: profile(
                        "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC",
                        PSO,
                    ),
                    output: profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC", ISOCOATED),
                }
            }
        }
    }

    fn render(self) -> ifpdf_render::Profiles {
        use std::sync::{Arc, OnceLock};
        static PSO_SET: OnceLock<ifpdf_render::Profiles> = OnceLock::new();
        match self {
            Recipe::Gsref => Set::Gsref.render(),
            Recipe::Pso => PSO_SET
                .get_or_init(|| {
                    ifpdf_render::Profiles::new(
                        Arc::from(GREY),
                        Arc::from(SRGB),
                        Arc::from(PSO),
                        Arc::from(ISOCOATED),
                    )
                })
                .clone(),
        }
    }
}

/// §11.7.3: процессная краска в группе со своим пространством — через запасное.
const P_CLAUSE: &str = "ISO 32000-1 §11.7.3";

/// Resolutions: 72 dpi for every case; pages up to 100 × 100 pt also 300 and, in the
/// families of [`ALL_DPIS`], 600 (S1-81-P6, audit A rule: 150 dpi dropped for every case,
/// 600 dpi kept only for these families).
const DPIS: [u32; 3] = [72, 300, 600];

/// Families kept at 600 dpi by the audit A rule: МС and МА.
const ALL_DPIS: [&str; 2] = ["МС", "МА"];

/// Family of a case: its name up to the first `-` (`П-SepCm-page` — П).
fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// Устройство эталона (бриф S1-30, Р8): `tiffsep` — 8 бит при [`DPIS`], `psdcmyk16` —
/// 16 бит только при 72 dpi (как в харнесе `transparency`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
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

struct Job<'a> {
    case: &'a Case,
    dpi: u32,
    device: Device,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!("{}\t{}\t{}", self.case.name, self.device.name(), self.dpi)
    }

    fn options(&self) -> Options {
        let mut o = options(self.case, self.dpi);
        o.bits = self.device.bits();
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.dpi);
        r.profiles = Some(self.case.set.recipe());
        r
    }
}

fn options(case: &Case, dpi: u32) -> Options {
    let mut o = common::gs_options(dpi);
    o.profiles = case.set.render();
    o
}

/// Порядок плашек эталона `psdcmyk16` — как у своего рендера (как в харнесе `transparency`).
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

/// Размер страницы, pt: из `/MediaBox [0 0 w h]` файла построителя.
fn media(pdf: &[u8]) -> (u32, u32) {
    let text = String::from_utf8_lossy(pdf);
    let k = text.find("/MediaBox [0 0 ").expect("MediaBox") + 15;
    let mut it = text[k..].split([' ', ']']);
    let w = it.next().unwrap().parse().unwrap();
    let h = it.next().unwrap().parse().unwrap();
    (w, h)
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        let (w, h) = media(&case.pdf);
        for dpi in DPIS {
            // Рецепт PSO — до 300 dpi: на 600 dpi эталон gs по ключам рецепта `gsref`
            // (`-dMaxBitmap=2000000000` и `-dFirstPage`) даёт DeviceCMYK в группе
            // `/CS /DeviceCMYK` иной цвет, чем gs без любого из этих ключей и чем gs на
            // 72–550 dpi (замер шага 4, `measurements.md` §9; строка очереди).
            if case.set == Recipe::Pso && dpi > 300 {
                continue;
            }
            if dpi == 600 && !ALL_DPIS.contains(&family(&case.name)) {
                continue;
            }
            if dpi == 72 || (w <= 100 && h <= 100) {
                jobs.push(Job {
                    case,
                    dpi,
                    device: Device::Tiffsep,
                });
            }
        }
    }
    // `psdcmyk16` — 72 dpi, строки после всех строк `tiffsep` (прежние строки файла — на
    // своих местах).
    for case in cases {
        jobs.push(Job {
            case,
            dpi: 72,
            device: Device::Psd16,
        });
    }
    jobs
}

fn ours(pdf: &[u8], options: &Options) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_spent(pdf, options).map(|(r, codes, _, _)| (r, codes))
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
type Seen = (Hashed, Vec<&'static str>, ifpdf_render::Spent, bool);

/// [`ours_spent`] reduced to [`Seen`], once per process for an input and options (S1-81-P6,
/// pattern 1: `hashes` and `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    common::shared::memo(pdf, options, |pdf, options| {
        ours_spent(pdf, options).map(|(r, codes, spent, beyond)| {
            let hashed = Hashed {
                hash: plates_hash(&r),
                width: r.width,
                height: r.height,
                names: r.plates.iter().map(|p| p.name.clone()).collect(),
            };
            (hashed, codes, spent, beyond)
        })
    })
}

/// [`ours`], работа рендера (счёт видов S1-50) и есть ли запись `pdf.by_standard` сверх
/// «первого события» Ц1.
fn ours_spent(
    pdf: &[u8],
    options: &Options,
) -> Result<
    (
        gsref::Rendered,
        Vec<&'static str>,
        ifpdf_render::Spent,
        bool,
    ),
    Error,
> {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let beyond = by_standard_beyond_first(&r.warnings);
        let rendered = match options.bits {
            Bits::Eight => to_gsref(&r.plates),
            Bits::Sixteen => to_gsref_psd(&r.plates),
        };
        (rendered, codes, r.spent, beyond)
    })
}

/// Строки, ушедшие из «совпал» по виду S1-50 (бриф S1-50, «Наборы с эталонами gs»;
/// вариант по строке, [`common::KindRow`]): в файле — хеш gs; свой ≠ ему, счёт вида > 0,
/// рендер с видом в наборе = ему.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "А-AllM-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-AllM-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-рампа-k256-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-рампа-k256-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCA-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCA-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCMY-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCMY-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-IdxC-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-IdxC-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepCm-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepCm-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKg-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKg-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKk-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKk-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepMr-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepMr-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-изобр-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-изобр-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-DnCMY-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-DnCMY-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepCm-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepCm-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepKg-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepKg-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-05-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-05-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-06-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-06-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-шейд-fGray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-шейд-fGray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "Cal-CalRGB-fRGB",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-IdxCal-fRGB",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-image-fRGB",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-CalRGB-fRGB",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-CalGray-fRGB",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-IdxCal-fRGB",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-image-fRGB",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "П-SepMr-ficcW",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-SepMr-ficcW",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-01-ficcW",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-01-ficcW",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-07-ficcW",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-07-ficcW",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-12-ficcW",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-12-ficcW",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-21-ficcW",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-21-ficcW",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-23-ficcW",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-23-ficcW",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
];

/// Причина строк форм `/CS /DeviceGray` (вид Ц1): буфер не белый.
/// Kind C10 rows (S1-50 C10, variant V3: no gs code, "by the standard without gs
/// reproduction"): a DeviceRGB paint (a Separation alternate too) in the isolated form group
/// `/CS [/ICCBased WideGamut]` is in the group's space (ISO 32000-2 §11.7.2 (b)); gs links it
/// from its default RGB profile.
const GROUP_CIE_WHY: &str = "DeviceRGB in an ICCBased RGB group: the group's space, identity \
     (ISO 32000-2 §11.7.2 (b)); gs — a link from its default RGB profile";

const GRAY_BUFFER: &str = "буфер изолированной группы формы /CS /DeviceGray — K = 1 − b, \
     C = M = Y = 0 (ISO 32000-2 §11.7.2: результат группы — в её пространстве; DeviceGray → \
     CMYK — §10.3.2 → §10.4.2.3); gs — связь sGrey → выход, четыре краски";

/// Строка работы в [`KIND_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.dpi)
}

/// Рендер с видом строки в наборе: хеш.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    own_seen(&job.case.pdf, &with_kind(&job.options(), row))
        .map(|(r, ..)| r.hash)
        .map_err(|e| format!("рендер с видом: {e}"))
}

/// Проверка строки варианта против хеша gs `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, _, spent, _) =
        own_seen(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash, &spent, &kind_hash(job, row)?, file)
}

fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let result = own_seen(&job.case.pdf, &job.options());
    // «Совпал» — без счёта видов S1-50, кроме «первого события» Ц1 (бриф S1-50).
    if let (Expect::Match, Ok((_, _, spent, _)), None) = (job.case.expect, &result, kind_of(job))
        && !BY_STANDARD_SAME
            .iter()
            .any(|(name, _)| job.case.name == *name)
        && let Some(e) = kinds_on_match(spent)
    {
        return Err(e);
    }
    // Строка «совпал» с записью ([`BY_STANDARD_SAME`]) — без точного под-счёта Ц1, кроме
    // белого буфера DeviceGray ([`WHITE_GRAY`]: событие на `Do` по правилу).
    if let (Expect::Match, Ok((_, _, spent, _)), None) = (job.case.expect, &result, kind_of(job))
        && BY_STANDARD_SAME
            .iter()
            .any(|(name, why)| job.case.name == *name && *why != WHITE_GRAY)
        && spent.color.gray_exact > 0
    {
        return Err(format!(
            "строка BY_STANDARD_SAME, а точный счёт Ц1 {}",
            spent.color.gray_exact
        ));
    }
    let result = result.map(|(r, codes, _, beyond)| {
        // Запись «первого события» Ц1 на строке «совпал» законна (бриф S1-50).
        let codes = if beyond && kind_of(job).is_none() {
            codes
        } else {
            codes
                .into_iter()
                .filter(|c| *c != ifpdf_color::BY_STANDARD)
                .collect()
        };
        (r, codes)
    });
    match (job.case.expect, result) {
        (Expect::NotReady(label), Err(Error::NotReady(missing))) => {
            if missing.iter().any(|m| m.task == label) {
                Ok(("not_ready".into(), "-".into()))
            } else {
                Err(format!("ждали NotReady «{label}», вышло {missing:?}"))
            }
        }
        (Expect::NotReady(label), other) => Err(format!(
            "ждали NotReady «{label}», вышло {:?}",
            other.map(|_| "Ok")
        )),
        (Expect::StandardAs(_), Ok((r, codes))) => {
            if codes.contains(&ifpdf_color::BY_STANDARD) {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!("по стандарту без pdf.by_standard: {codes:?}"))
            }
        }
        (Expect::Match, Ok((_, codes)))
            if codes.contains(&ifpdf_color::BY_STANDARD)
                && !BY_STANDARD_SAME
                    .iter()
                    .any(|(name, _)| job.case.name == *name) =>
        {
            Err(format!(
                "совпадение с gs, а pdf.by_standard (выход не отличается от gs — записи не \
                 нужно): {codes:?}"
            ))
        }
        (_, Ok((r, _))) => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
        (_, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// Форма `/CS /DeviceGray` только с плашками (бриф S1-50, посадка 1): буфер серого белый,
/// связь sGrey → выход и K = 1 − b на нём совпадают; событие Ц1 перевода буфера — одно на
/// `Do` по правилу (фаза А буфера не видит), запись точного под-счёта есть.
const WHITE_GRAY: &str = "буфер группы DeviceGray белый (в форме только плашки): связь sGrey и \
     K = 1 − b совпадают, событие Ц1 на Do — по правилу (бриф S1-50, посадка 1)";

/// Случаи «совпал», у которых запись `pdf.by_standard` всё же есть, и почему (бриф A3:
/// где запасное даёт те же тоны, что прямая запись gs).
const BY_STANDARD_SAME: &[(&str, &str)] = &[
    ("П-SpA-fGray", WHITE_GRAY),
    (
        "П-cmyk-SepKg-fCMYK-pso",
        "серый 1 − t в CMYK-группе — только K по кривой серого: при тонах 1,0 и 0,5 те же \
         значения, что путь T gs (повторное ревью, п. 1)",
    ),
    (
        "П-cmyk-SepKk-fCMYK-pso",
        "запасное DeviceCMYK (0, 0, 0, t) в группе DeviceCMYK — тождество; путь C на 8 битах \
         совпадает с путём T gs (повторное ревью, п. 1)",
    ),
];

fn read_file() -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, device, dpi, sha, size, value] = cols[..] else {
            panic!("строка group_color.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{device}\t{dpi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send, J: Sync>(jobs: &[J], f: impl Fn(&J) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // Не больше 4 потоков, gs — по одному процессу ([`GS`]; решение 2026-11-29).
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
        "синтетика S1-29: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика S1-29: {total} из {total} по файлу");
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    // Отбор по началу имени для отладки (`PDFE_A3_ONLY=П-`): без сверки с файлом.
    let only = std::env::var("PDFE_A3_ONLY").ok();
    assert!(
        !(regen && only.is_some()),
        "пересчёт файла — по всем случаям"
    );
    let mut cases = all();
    if let Some(prefix) = &only {
        cases.retain(|c| c.name.starts_with(prefix.as_str()));
    }
    // Входы отобранных случаев — в папку для разбора (`PDFE_A3_DUMP=<папка>`).
    if let (Some(dir), Some(_)) = (std::env::var_os("PDFE_A3_DUMP"), &only) {
        let dir = std::path::PathBuf::from(dir);
        for c in &cases {
            fs::write(dir.join(format!("{}.pdf", c.name)), &c.pdf).unwrap();
            if let Some(twin) = &c.twin {
                fs::write(dir.join(format!("{}-двойник.pdf", c.name)), twin).unwrap();
            }
            if let Some(twin) = &c.twin16 {
                fs::write(dir.join(format!("{}-двойник16.pdf", c.name)), twin).unwrap();
            }
        }
    }
    let jobs = jobs(&cases);
    let cache = cache();
    let inputs = Temp::new("group-color-inputs");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let reference = |name: &str, pdf: &[u8], job: &Job<'_>| {
        let input = input(&inputs.0, name, pdf);
        let reference = common::shared::reference(&cache, &input, &job.recipe(), &GS);
        if job.device == Device::Tiffsep {
            return reference;
        }
        let own = own_seen(pdf, &job.options())
            .map(|(o, ..)| o.names)
            .unwrap_or_default();
        reference.map(|(r, complaint)| (in_order_of(&r, &own), complaint))
    };
    let results = parallel(&jobs, |job| -> (String, Option<String>) {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let own = own_result(job);
        let mut errors = Vec::new();
        let gs = match reference(&job.case.name, &job.case.pdf, job) {
            Ok((r, complaint)) => {
                if complaint != job.case.complaint {
                    errors.push(format!(
                        "флаг жалобы gs {complaint}, ждали {}",
                        job.case.complaint
                    ));
                }
                let hash = plates_hash(&r);
                Some((r, hash))
            }
            Err(e) => {
                errors.push(format!("нет эталона gs: {e:?}"));
                None
            }
        };
        if let (Expect::StandardAs(clause), Some((_, hash)), Ok((own_hash, _))) =
            (job.case.expect, &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match job.case.twin_for(job.device) {
                Some(twin) => match reference(&format!("{}-двойник", job.case.name), twin, job)
                {
                    Ok((r, _)) => {
                        let twin_hash = plates_hash(&r);
                        if *own_hash != twin_hash {
                            let side = ours(&job.case.pdf, &job.options()).ok();
                            let diff = side.map_or(String::new(), |(side, _)| {
                                units(&gsref::compare(&side, &r, &thresholds))
                            });
                            errors.push(format!(
                                "по стандарту ({clause}): свой {own_hash} ≠ gs двойника \
                                 {twin_hash}: {diff}"
                            ));
                        }
                    }
                    Err(e) => errors.push(format!("нет эталона gs двойника: {e:?}")),
                },
                None => errors.push(format!("по стандарту ({clause}) без двойника")),
            }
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
                match &gs {
                    // A kind without gs code (S1-50 C10, V3): no render reproduces gs; own ≠
                    // gs (above) and the count ([`hashes`]) are the row's check.
                    Some((_, hash)) if !row.kind.has_gs_code() => Ok((hash.clone(), String::new())),
                    _ => kind_hash(job, row).map(|hash| (hash, String::new())),
                }
            }
            None => own.clone(),
        };
        let line_value = if job.case.expect == Expect::Match {
            match &gs {
                Some((reference, hash)) => {
                    match &compared {
                        Ok((own_hash, _)) if own_hash == hash => {}
                        Ok(_) => {
                            let side = ours(&job.case.pdf, &options).ok();
                            let diff = side.map_or(String::new(), |(side, _)| {
                                units(&gsref::compare(&side, reference, &thresholds))
                            });
                            errors.push(format!("свой ≠ gs: {diff}"));
                        }
                        Err(e) => errors.push(e.clone()),
                    }
                    Some((
                        hash.clone(),
                        format!("{}x{}", reference.width, reference.height),
                    ))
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
        if !regen && only.is_none() {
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
            "# Синтетика S1-29 (бриф A3): имя\tустройство\tdpi\tsha256 входа\tразмер\tхеш \
             пластин или ожидание. Пересчёт — только из эталонов gs.\n",
        );
        for (line, _) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("group_color.tsv пересчитан");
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
        "синтетика S1-29 с gs{kept}: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика S1-29 с gs: {total} из {total}");
}

/// Пластины с разницей: имя, наибольшая разница, число точек.
fn units(results: &gsref::UnitResults) -> String {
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
    format!("{:?}; {}", results.verdict(), units.join(", "))
}

// ---------------------------------------------------------------- перепись ⇔ рендер

/// Неготовое переписи страницы — как у рендера: признаки `inks` и компоновщик по
/// ресурсам (`ifpdf_render::compositor_enabled`).
pub fn census_missing(pdf: &[u8]) -> Vec<ifpdf_render::Missing> {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("интерпретатор")
        .value;
    let outcome = interpreter.inks(&page).expect("перепись");
    let mut features: BTreeSet<Feature> = outcome.features.clone();
    if ifpdf_render::compositor_enabled(&doc, &page, true, &features).expect("компоновщик")
    {
        features.insert(Feature::GsCompositor);
    }
    ifpdf_render::missing(&features)
}

/// A3 «перепись ⇔ рендер» (бриф): перепись готова ⇔ рендер без «черновика» (`tiffsep`,
/// 8 бит, 72 dpi) не `NotReady`. Без gs.
#[test]
fn census_matches_render() {
    // Неготовое после прохода, которого перепись не видит, — вид S1-20, не S1-29: запасное
    // CMYK во вложенной группе маски со служебным RGB (`mask_prepared_described`; бриф Р2,
    // подслучай; строка очереди).
    const KNOWN: &[(&str, &str)] = &[
        (
            "МА-вложенная-AllM-RGB",
            "вид S1-20, не S1-29: цвет CMYK во вложенной группе маски со служебным RGB \
             (`mask_prepared_described`, R5+) — отказ после прохода, перепись его не видит, \
             как у `ШМ-5-rgb-cmyk` в `transparency.rs`; строка очереди",
        ),
        (
            "МА-вложенная-AllKi-RGB",
            "то же, что у МА-вложенная-AllM-RGB",
        ),
    ];
    let cases = all();
    for (name, _) in KNOWN {
        assert!(
            cases.iter().any(|c| c.name == *name),
            "исключение {name}: случая нет"
        );
    }
    let errors: Vec<String> = parallel(&cases, |case| {
        let ready = census_missing(&case.pdf).is_empty();
        let rendered = ours(&case.pdf, &options(case, 72));
        let not_ready = matches!(rendered, Err(Error::NotReady(_)));
        let known = KNOWN.iter().any(|(name, _)| *name == case.name);
        // Ревью диффа, Ж3: исключение без расхождения — тоже ошибка.
        let differ = ready == not_ready;
        if known && !differ {
            return Some(format!(
                "{}: расхождения нет — исключение больше не нужно",
                case.name
            ));
        }
        (differ && !known).then(|| {
            format!(
                "{}: перепись {}, рендер {:?}",
                case.name,
                if ready {
                    "готова"
                } else {
                    "не готова"
                },
                rendered.map(|_| "Ok")
            )
        })
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        errors.is_empty(),
        "перепись ⇔ рендер: {} из {}:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
}

// ---------------------------------------------------------------- случаи

fn all() -> Vec<Case> {
    let mut cases = Vec::new();
    cases.extend(process());
    cases.extend(process_paths());
    cases.extend(process_ramps());
    cases.extend(process_state());
    cases.extend(process_random());
    cases.extend(process_cmyk());
    cases.extend(one_object());
    cases.extend(all_group());
    cases.extend(all_mask());
    cases.extend(all_nested_mask());
    cases.extend(mask_cie());
    cases.extend(cal_mask());
    cases
}

/// Тоны строки операндов.
fn tones(text: &str) -> Vec<f64> {
    text.split(' ').map(|t| t.parse().unwrap()).collect()
}

/// Объект видов П и А: пространство ресурса, два набора тонов, двойник «запасное» (цвет
/// запасного пространства = выход функции оттенка; `None` — двойника нет).
struct Obj {
    space: &'static str,
    tones: [&'static str; 2],
    twin: Option<fn(&[f64]) -> String>,
}

/// Объекты вида П (`m_brief.py`, `OBJECTS`).
fn process_objects() -> Vec<Obj> {
    vec![
        Obj {
            space: "SepCm",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("0 {} 0 0 k", fmt(t[0]))),
        },
        Obj {
            space: "SepKg",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("{} g", fmt(1.0 - t[0]))),
        },
        Obj {
            space: "SepKk",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("0 0 0 {} k", fmt(t[0]))),
        },
        Obj {
            space: "SepMr",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("1 {} 1 rg", fmt(1.0 - t[0]))),
        },
        Obj {
            space: "DnCMY",
            tones: ["1 0.5 0", "0.2 0.4 0.6"],
            twin: Some(|t| format!("{} {} {} 0 k", fmt(t[2]), fmt(t[0]), fmt(t[1]))),
        },
        Obj {
            space: "DnCA",
            tones: ["1 0.5", "0.3 1"],
            twin: Some(|t| format!("{} {} 0 0 k", fmt(t[1]), fmt(t[0]))),
        },
        Obj {
            space: "IdxC",
            tones: ["1", "0"],
            twin: Some(|t| format!("0 {} 0 0 k", fmt(t[0]))),
        },
        Obj {
            space: "SpA",
            tones: ["1", "0.5"],
            twin: None,
        },
    ]
}

/// Две плитки объекта (тоны 1 и 2) или его двойника.
fn obj_paints(doc: &mut Doc, obj: &Obj, twin: bool) -> Vec<String> {
    obj.tones
        .iter()
        .map(|t| match (twin, obj.twin) {
            (true, Some(f)) => f(&tones(t)),
            _ => format!("{} {t} scn", doc.cs(obj.space)),
        })
        .collect()
}

/// Закраска двойника `psdcmyk16`: тот же цвет запасного через Separation `/Non`.
///
/// Двойник `tiffsep` пишет цвет запасного напрямую (`k`, `rg`, `g` — путь K), а случай идёт
/// через запасное (путь C, `research/23` §2.3 п. 4, §5.3). На 8 битах у тонов случаев пути
/// совпадают после `≫ 8`, на 16 — нет (`research/23` §5.6: 732 из 2 268 тонов). Имя-префикс
/// `None` gs рисует через запасное в любом контексте, и в CMYK-группе (`research/23` §1.3,
/// §2.1) — путём C, как случай по стандарту. Separation — то же запасное и та же функция
/// с теми же тонами; DeviceN (функции `DnCMY`, `DnCA` только переставляют тоны и дописывают
/// нули) — постоянная функция с теми же числами выхода, тон 1.
fn non_paint(doc: &mut Doc, space: &'static str, tones: &str) -> String {
    let t: Vec<&str> = tones.split(' ').collect();
    let (name, array) = match space {
        "DnCMY" | "DnCA" => {
            let out = if space == "DnCMY" {
                [t[2], t[0], t[1], "0"]
            } else {
                [t[1], t[0], "0", "0"]
            }
            .join(" ");
            let array = format!("[/Separation /Non /DeviceCMYK {}]", f2(&out, &out));
            return format!(
                "{} 1 scn",
                doc.custom(&format!("Non{}", out.replace(' ', "_")), array)
            );
        }
        _ => {
            let array = doc.array(space);
            let rest = array
                .strip_prefix("[/Separation /")
                .unwrap_or_else(|| panic!("{space}: не Separation"));
            let k = rest.find(' ').expect("имя краски");
            (
                format!("Non{space}"),
                format!("[/Separation /Non{}", &rest[k..]),
            )
        }
    };
    format!("{} {tones} scn", doc.custom(&name, array))
}

/// Страница двойника `psdcmyk16` ([`non_paint`]): плитки объекта в контексте.
fn obj_page_non(obj: &Obj, ctx: &str) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = obj
        .tones
        .iter()
        .map(|t| non_paint(&mut doc, obj.space, t))
        .collect();
    let w = width(paints.len());
    in_context(doc, ctx, &tiles(&paints), w, 30)
}

/// Страница: плитки объекта в контексте.
fn obj_page(obj: &Obj, ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints = obj_paints(&mut doc, obj, twin);
    let w = width(paints.len());
    in_context(doc, ctx, &tiles(&paints), w, 30)
}

/// П: объекты × контексты (рецепт `gsref`; `ficcP` — своим семейством).
fn process() -> Vec<Case> {
    let mut cases = Vec::new();
    for obj in process_objects() {
        for ctx in CONTEXTS {
            cases.push(case(
                format!("П-{}-{ctx}", obj.space),
                obj_page(&obj, ctx, false),
            ));
        }
    }
    cases
}

/// П у изображения 2 × 1 (тоны 1,0 и 0,5) и осевого шейдинга (`m_paths.py`): Separation
/// `/Cyan` с запасным DeviceCMYK (0, t, 0, 0); двойник — то же запасным. Двойник
/// изображения — Indexed с базой DeviceCMYK (одна компонента, как у Separation): у
/// изображения DeviceCMYK gs закрашивает на 300 dpi лишний столбец правого края (замер
/// шага 4, `measurements.md` §9); цвет записей — выход функции оттенка.
fn image_page(ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let image = if twin {
        doc.image("[/Indexed /DeviceCMYK 1 <00FF000000800000>]", 2, 1, &[0, 1])
    } else {
        let space = doc.array("SepCm");
        doc.image(&space, 2, 1, &[255, 128])
    };
    in_context(
        doc,
        ctx,
        &format!("q 40 0 0 20 5 5 cm /{image} Do Q"),
        70,
        30,
    )
}

fn shading_page(ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let (space, function) = if twin {
        ("/DeviceCMYK".to_string(), f2("0 0 0 0", "0 1 0 0"))
    } else {
        (doc.array("SepCm"), f2("0", "1"))
    };
    let shading = doc.shading(&format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [5 0 65 0] /Function {function} >>"
    ));
    in_context(
        doc,
        ctx,
        &format!("q 5 5 60 20 re W n /{shading} sh Q"),
        70,
        30,
    )
}

/// Шейдинг ровного тона (1,0 и 0,5 — две полосы) для не родной CMYK-группы: градиент тона
/// Separation через запасное gs интерполирует иначе, чем четыре компоненты двойника
/// DeviceCMYK (±1–3 на 72–300 dpi; свой двойник = gs двойника, свой градиент = gs в группах
/// RGB — замер шага 4, `measurements.md` §9), поэтому двойником проверяется путь «шейдинг
/// через запасное», не интерполяция.
fn flat_shading_page(ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let space = if twin {
        "/DeviceCMYK".to_string()
    } else {
        doc.array("SepCm")
    };
    let mut body = String::new();
    for (i, t) in ["1", "0.5"].iter().enumerate() {
        let function = if twin {
            f2(&format!("0 {t} 0 0"), &format!("0 {t} 0 0"))
        } else {
            f2(t, t)
        };
        let shading = doc.shading(&format!(
            "<< /ShadingType 2 /ColorSpace {space} /Coords [5 0 65 0] /Function {function} >>"
        ));
        let x = 5 + 30 * i;
        body.push_str(&format!("q {x} 5 25 20 re W n /{shading} sh Q\n"));
    }
    in_context(doc, ctx, &body, 70, 30)
}

fn process_paths() -> Vec<Case> {
    let mut cases = Vec::new();
    for (kind, page, standard) in [
        (
            "изобр",
            image_page as fn(&str, bool) -> Vec<u8>,
            image_page as fn(&str, bool) -> Vec<u8>,
        ),
        ("шейд", shading_page, flat_shading_page),
    ] {
        for ctx in ["page", "pgRGB", "fRGB", "fGray", "ficcS"] {
            cases.push(case(format!("П-{kind}-{ctx}"), page(ctx, false)));
        }
        let page = standard;
        let kind = if kind == "шейд" {
            "шейд-ровный"
        } else {
            kind
        };
        // ICCBased CMYK group: Cyan…Black are its components (ISO 32000-2 §11.7.2 (a), S1-50
        // C10), as gs paints them — a "match" row.
        cases.push(case(format!("П-{kind}-ficcP"), page("ficcP", false)));
        cases.push(
            case(format!("П-{kind}-fCMYK-pso"), page("fCMYK", false))
                .set(Recipe::Pso)
                .standard_as(P_CLAUSE, page("fCMYK", true)),
        );
    }
    cases
}

/// Закраска ячейки рампы тона i/255.
type Paint = fn(&mut Doc, u32) -> String;

/// Рампа 256 тонов (`m_ramp.py`): сетка 16 × 16 ячеек 5 pt; `paint(i)` — закраска тона
/// i/255.
fn ramp_page(ctx: &str, paint: impl Fn(&mut Doc, u32) -> String) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = (0..256).map(|i| paint(&mut doc, i)).collect();
    in_context(doc, ctx, &grid(&paints), 80, 80)
}

/// Рампы шага 1: П (`SepKg`, `SepCm`, `DnCMY`) в группах RGB, Gray, ICCBased sRGB,
/// WideGamut, sGrey; П (`SepCm`, `DnCMY`, `DnCA`) в `/CS /DeviceCMYK` на `Recipe::Pso`
/// (по стандарту — запасное, двойник — запасным цветом).
fn process_ramps() -> Vec<Case> {
    let t = byte_tone;
    let u = |i: u32| byte_tone(255 - i);
    let mut cases = Vec::new();
    for ctx in ["fRGB", "fGray", "ficcS", "ficcW", "ficcG"] {
        cases.push(case(
            format!("П-рампа-SepKg-{ctx}"),
            ramp_page(ctx, |d, i| format!("{} {} scn", d.cs("SepKg"), t(i))),
        ));
        cases.push(case(
            format!("П-рампа-SepCm-{ctx}"),
            ramp_page(ctx, |d, i| format!("{} {} scn", d.cs("SepCm"), t(i))),
        ));
        cases.push(case(
            format!("П-рампа-DnCMY-{ctx}"),
            ramp_page(ctx, |d, i| {
                format!("{} {} {} 0.5 scn", d.cs("DnCMY"), t(i), u(i))
            }),
        ));
    }
    let foreign: [(&str, Paint, Paint, Paint); 3] = [
        (
            "SepCm",
            |d, i| format!("{} {} scn", d.cs("SepCm"), byte_tone(i)),
            |_, i| format!("0 {} 0 0 k", byte_tone(i)),
            |d, i| non_paint(d, "SepCm", &byte_tone(i)),
        ),
        (
            "DnCMY",
            |d, i| {
                format!(
                    "{} {} {} 0.5 scn",
                    d.cs("DnCMY"),
                    byte_tone(i),
                    byte_tone(255 - i)
                )
            },
            |_, i| format!("0.5 {} {} 0 k", byte_tone(i), byte_tone(255 - i)),
            |d, i| {
                let tones = format!("{} {} 0.5", byte_tone(i), byte_tone(255 - i));
                non_paint(d, "DnCMY", &tones)
            },
        ),
        (
            "DnCA",
            |d, i| {
                format!(
                    "{} {} {} scn",
                    d.cs("DnCA"),
                    byte_tone(i),
                    byte_tone(255 - i)
                )
            },
            |_, i| format!("{} {} 0 0 k", byte_tone(255 - i), byte_tone(i)),
            |d, i| {
                non_paint(
                    d,
                    "DnCA",
                    &format!("{} {}", byte_tone(i), byte_tone(255 - i)),
                )
            },
        ),
    ];
    for (name, page, twin, twin16) in foreign {
        cases.push(
            case(
                format!("П-рампа-{name}-fCMYK-pso"),
                ramp_page("fCMYK", page),
            )
            .set(Recipe::Pso)
            .standard_as(P_CLAUSE, ramp_page("fCMYK", twin))
            .twin16(ramp_page("fCMYK", twin16)),
        );
    }
    cases
}

/// П с `ca 0.5`, режимами Multiply и Difference поверх фона, с `op`/`OPM 1` поверх плашки,
/// в выбивающей группе RGB и в неизолированной группе внутри изолированной RGB.
fn process_state() -> Vec<Case> {
    let background = "q 0.3 0.6 0.9 rg 0 0 70 30 re f Q\n";
    let mut cases = Vec::new();
    for obj in process_objects()
        .into_iter()
        .filter(|o| matches!(o.space, "SepCm" | "SepKg" | "DnCMY" | "DnCA"))
    {
        for (variant, ctx, prefix, under) in [
            ("ca", "fRGB", "/Half gs ", ""),
            ("mul", "fRGB", "/Mul gs ", background),
            ("dif", "fRGB", "/Dif gs ", background),
            ("op", "fRGB", "/Op gs ", "spot"),
            ("ko", "koRGB", "/Half gs ", background),
            ("ni", "niRGB", "/Half gs ", background),
        ] {
            let mut doc = Doc::new();
            let paints: Vec<String> = obj_paints(&mut doc, &obj, false)
                .into_iter()
                .map(|p| format!("{prefix}{p}"))
                .collect();
            let under = if under == "spot" {
                let spa = doc.cs("SpA");
                tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")])
            } else {
                under.to_string()
            };
            let body = format!("{under}{}", tiles(&paints));
            let name = format!("П-{variant}-{}", obj.space);
            let page = in_context(doc, ctx, &body, 70, 30);
            cases.push(if variant == "op" {
                case(name, page)
                    .standard_as(OP_CLAUSE, op_twin(&obj, ctx))
                    .twin16(op_twin_non(&obj, ctx))
            } else {
                case(name, page)
            });
        }
    }
    cases
}

/// С10 (S1-15): Separation и DeviceN через запасное под OP — рисуются процессные краски
/// запасного, плашки сохранены (§8.6.7; в группе — CompatibleOverprint, §11.7.4.3); gs
/// выбивает все плоскости, в группе RGB — и у DeviceCMYK (замер шага 1, `state`).
const OP_CLAUSE: &str = "ISO 32000-1 §8.6.7, С10";

/// Двойник `op`: плитки — запасным цветом в режиме Multiply над той же подложкой SpotA.
/// Подложка SpotA стирает процессные каналы группы RGB до белого (§11.7.4.2), поэтому
/// процессные каналы плитки — цвет запасного (B = cₛ), а несказанная плашка (cₛ = 1,0) —
/// подложка (B = c_b): то, что даёт С10.
fn op_twin(obj: &Obj, ctx: &str) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = obj_paints(&mut doc, obj, true)
        .into_iter()
        .map(|p| format!("/Mul gs {p}"))
        .collect();
    let spa = doc.cs("SpA");
    let under = tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")]);
    let body = format!("{under}{}", tiles(&paints));
    in_context(doc, ctx, &body, 70, 30)
}

/// Двойник `op` для `psdcmyk16`: как [`op_twin`], плитки — [`non_paint`].
fn op_twin_non(obj: &Obj, ctx: &str) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = obj
        .tones
        .iter()
        .map(|t| format!("/Mul gs {}", non_paint(&mut doc, obj.space, t)))
        .collect();
    let spa = doc.cs("SpA");
    let under = tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")]);
    let body = format!("{under}{}", tiles(&paints));
    in_context(doc, ctx, &body, 70, 30)
}

/// П и А, случайные сцены (≥ 20): контекст, объекты, тоны, `ca` и режимы — зерно здесь.
fn process_random() -> Vec<Case> {
    const SEED: u64 = 0x5129_0001;
    const CTX: [&str; 13] = [
        "page", "pgRGB", "fRGB", "fGray", "ficcS", "ficcW", "ficcG", "ficcI", "fCMYK", "fRGBni",
        "fnone", "nest", "niRGB",
    ];
    const SPACES: [(&str, usize); 9] = [
        ("SepCm", 1),
        ("SepKg", 1),
        ("SepKk", 1),
        ("SepMr", 1),
        ("DnCMY", 3),
        ("DnCA", 2),
        ("IdxC", 1),
        ("SpA", 1),
        ("AllM", 1),
    ];
    const PREFIX: [&str; 4] = ["", "/Half gs ", "/Mul gs ", "/Dif gs "];
    let mut rng = Lcg(SEED);
    let mut cases = Vec::new();
    for k in 0..24 {
        let ctx = CTX[rng.below(CTX.len() as u64) as usize];
        let mut doc = Doc::new();
        let mut paints = vec!["0.8 0.5 0.2 rg".to_string()];
        for _ in 0..3 {
            let (space, n) = SPACES[rng.below(SPACES.len() as u64) as usize];
            let prefix = PREFIX[rng.below(PREFIX.len() as u64) as usize];
            let values: Vec<String> = (0..n)
                .map(|_| {
                    if space == "IdxC" {
                        rng.below(2).to_string()
                    } else {
                        rng.grid(0.0, 1.0)
                    }
                })
                .collect();
            paints.push(format!(
                "{prefix}{} {} scn",
                doc.cs(space),
                values.join(" ")
            ));
        }
        let w = width(paints.len());
        cases.push(case(
            format!("П-случай-{k:02}-{ctx}"),
            in_context(doc, ctx, &tiles(&paints), w, 30),
        ));
    }
    cases
}

/// П in a CMYK group that is not the output: ICCBased PSO (`ficcP`, the `gsref` recipe) gives the
/// group's components (ISO 32000-2 §11.7.2 (a), S1-50 C10), as gs: "match"; `/CS /DeviceCMYK`
/// with the recipe's CMYK not equal to the output (`fCMYK`, `Recipe::Pso`) goes through the
/// alternate by the standard.
fn process_cmyk() -> Vec<Case> {
    let mut cases = Vec::new();
    for obj in process_objects() {
        for (ctx, set, suffix) in [("ficcP", Recipe::Gsref, ""), ("fCMYK", Recipe::Pso, "-pso")] {
            let name = format!("П-cmyk-{}-{ctx}{suffix}", obj.space);
            let c = case(&name, obj_page(&obj, ctx, false)).set(set);
            let same = BY_STANDARD_SAME.iter().any(|(n, _)| *n == name);
            cases.push(match obj.twin {
                _ if ctx == "ficcP" => c,
                Some(_) if !same && obj.space.starts_with(['S', 'D']) => c
                    .standard_as(P_CLAUSE, obj_page(&obj, ctx, true))
                    .twin16(obj_page_non(&obj, ctx)),
                Some(_) if !same => c.standard_as(P_CLAUSE, obj_page(&obj, ctx, true)),
                _ => c,
            });
        }
    }
    cases
}

/// Один объект Separation `/Cyan` (`SepCm`, одна запись ресурсов) на странице, в родной и
/// в не родной группе одной страницы; двойник — объект только в не родной группе заменён
/// запасным (бриф Р1, «Кеш»). `parts` — какие из трёх частей (страница, родная, не
/// родная) рисуют плитки; группы есть всегда.
fn one_object_parts(native: &str, foreign: &str, twin: bool, parts: [bool; 3]) -> Vec<u8> {
    let mut doc = Doc::new();
    doc.cs("SpA");
    let cyan = doc.cs("SepCm");
    let paints = [format!("{cyan} 1 scn"), format!("{cyan} 0.5 scn")];
    let alternate = ["0 1 0 0 k".to_string(), "0 0.5 0 0 k".to_string()];
    let part = |on: bool, paints: &[String]| if on { tiles(paints) } else { String::new() };
    let a = wrap(&mut doc, native, &part(parts[1], &paints), 70, 30);
    let b = wrap(
        &mut doc,
        foreign,
        &part(parts[2], if twin { &alternate } else { &paints }),
        70,
        30,
    );
    let content = format!(
        "{}\n{}q 1 0 0 1 70 0 cm /{a} Do Q\nq 1 0 0 1 140 0 cm /{b} Do Q",
        scene::SPOT_REG,
        part(parts[0], &paints)
    );
    doc.finish("", &content, 210, 30)
}

fn one_object_page(native: &str, foreign: &str, twin: bool) -> Vec<u8> {
    one_object_parts(native, foreign, twin, [true; 3])
}

/// С gs — только на рецепте `gsref` (страница, родная `/CS /DeviceCMYK`, не родная
/// ICCBased PSO). На CMYK рецепта ≠ выходному (`Recipe::Pso`: родная ICCBased выходного,
/// не родная `/CS /DeviceCMYK`) страница и родная группа упираются в правило §2.4 под
/// компоновщиком — вне S1-29 (замер шага 4, `measurements.md` §9; строка очереди); там
/// закреплено отношение без gs — [`one_object_parts_as_single_pages`].
fn one_object() -> Vec<Case> {
    vec![
        // The ICCBased PSO part paints Cyan into its component (S1-50 C10), as gs: "match".
        case(
            "П-один-объект-fCMYK-ficcP",
            one_object_page("fCMYK", "ficcP", false),
        ),
    ]
}

/// Бриф Р1, «Кеш»: один объект `/Cyan` одной ссылкой на странице, в родной и в не родной
/// группе — каждая часть как у страницы, где плитки рисует только она (решение готовится
/// на цель, общая запись кеша верна). Оба рецепта; без gs.
#[test]
fn one_object_parts_as_single_pages() {
    for (native, foreign, set) in [
        ("fCMYK", "ficcP", Recipe::Gsref),
        ("ficcI", "fCMYK", Recipe::Pso),
    ] {
        let mut c = case("один объект", one_object_page(native, foreign, false)).set(set);
        let (all, _) = ours(&c.pdf, &options(&c, 72)).unwrap();
        for part in 0..3 {
            let mut parts = [false; 3];
            parts[part] = true;
            c.pdf = one_object_parts(native, foreign, false, parts);
            let (single, _) = ours(&c.pdf, &options(&c, 72)).unwrap();
            assert_eq!(all.width, 210);
            let columns = part * 70..(part + 1) * 70;
            for (a, b) in all.plates.iter().zip(&single.plates) {
                assert_eq!(a.name, b.name);
                let (gsref::Samples::U8(x), gsref::Samples::U8(y)) = (&a.ink, &b.ink) else {
                    panic!("8 бит")
                };
                let differ = x
                    .iter()
                    .zip(y)
                    .enumerate()
                    .filter(|(i, (p, q))| columns.contains(&(i % 210)) && p != q)
                    .count();
                assert_eq!(
                    differ,
                    0,
                    "{native}+{foreign}: часть {part}, {}",
                    String::from_utf8_lossy(&a.name)
                );
            }
        }
    }
}

/// А: `AllM` и `DnAll` × контексты П (DeviceN `[/All]` — Г, как сейчас); `ca 0.5`; плашка,
/// зарегистрированная после `/All`; рампы шага 1 в группе RGB, ICCBased PSO и `/CS
/// /DeviceCMYK` на `Recipe::Pso`; CMYK не выходной — как gs.
fn all_group() -> Vec<Case> {
    let all_m = Obj {
        space: "AllM",
        tones: ["1", "0.5"],
        twin: None,
    };
    let dn_all = Obj {
        space: "DnAll",
        tones: ["1", "0.5"],
        twin: None,
    };
    let mut cases = Vec::new();
    for ctx in CONTEXTS {
        cases.push(case(format!("А-AllM-{ctx}"), obj_page(&all_m, ctx, false)));
        cases.push(
            case(format!("А-DnAll-{ctx}"), obj_page(&dn_all, ctx, false))
                .expect(Expect::NotReady("Ilya"))
                .complaint(),
        );
    }
    for ctx in ["fRGB", "pgRGB"] {
        let mut doc = Doc::new();
        let paints: Vec<String> = obj_paints(&mut doc, &all_m, false)
            .into_iter()
            .map(|p| format!("/Half gs {p}"))
            .collect();
        let body = format!("q 0.3 0.6 0.9 rg 0 0 70 30 re f Q\n{}", tiles(&paints));
        cases.push(case(
            format!("А-ca-{ctx}"),
            in_context(doc, ctx, &body, 70, 30),
        ));
    }
    // Плашка после `/All`: регистрация `SpotA` — после рисования `/All` в группе RGB.
    {
        let mut doc = Doc::new();
        let paints = obj_paints(&mut doc, &all_m, false);
        let form = wrap(&mut doc, "fRGB", &tiles(&paints), 70, 30);
        let spa = doc.cs("SpA");
        let content = format!("/{form} Do\nq {spa} 0.3 scn 0 0 2 2 re f Q");
        cases.push(case("А-плашка-после", doc.finish("", &content, 70, 30)));
    }
    for (ctx, set, suffix) in [
        ("fRGB", Recipe::Gsref, ""),
        ("ficcP", Recipe::Gsref, ""),
        ("fCMYK", Recipe::Pso, "-pso"),
    ] {
        cases.push(
            case(
                format!("А-рампа-{ctx}{suffix}"),
                ramp_page(ctx, |d, i| format!("{} {} scn", d.cs("AllM"), byte_tone(i))),
            )
            .set(set),
        );
    }
    for (ctx, set, suffix) in [("ficcP", Recipe::Gsref, ""), ("fCMYK", Recipe::Pso, "-pso")] {
        cases.push(
            case(
                format!("А-cmyk-{ctx}{suffix}"),
                obj_page(&all_m, ctx, false),
            )
            .set(set),
        );
    }
    // Путь T значения `/All` (ревью диффа, Ж1; замер `allpath`, `measurements.md` §9):
    // тоны k/256 различают путь T и путь K от 1 − t (на i/255 они совпадают).
    for ctx in ["fRGB", "fGray", "ficcP"] {
        cases.push(case(
            format!("А-рампа-k256-{ctx}"),
            ramp_page(ctx, |d, k| format!("{} {} scn", d.cs("AllM"), k256(k))),
        ));
    }
    // `/All` под `op true /OPM 1` над подложкой SpotA в группе RGB (ревью диффа, Ж2).
    {
        let mut doc = Doc::new();
        let paints: Vec<String> = obj_paints(&mut doc, &all_m, false)
            .into_iter()
            .map(|p| format!("/Op gs {p}"))
            .collect();
        let spa = doc.cs("SpA");
        let under = tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")]);
        let body = format!("{under}{}", tiles(&paints));
        cases.push(case("А-op-fRGB", in_context(doc, "fRGB", &body, 70, 30)));
    }
    cases
}

/// Тон k/256 (замер `allpath`).
fn k256(k: u32) -> String {
    format!("{}", f64::from(k) / 256.0)
}

/// Три плитки `/All` (тоны 0; 0,5; 1) пространства `space` в маске.
fn mask_tiles(doc: &mut Doc, space: &'static str) -> String {
    let cs = doc.cs(space);
    tiles(&[
        format!("{cs} 0 scn"),
        format!("{cs} 0.5 scn"),
        format!("{cs} 1 scn"),
    ])
}

/// МА: `/All` (`AllM`, `AllKi`, `AllG`) в маске `/CS /DeviceGray` с `/BC [0]` и `[1]`, без
/// `/CS`; рампа `AllM` в маске без `/CS` и `/CS /DeviceGray`.
fn all_mask() -> Vec<Case> {
    let mut cases = Vec::new();
    for space in ["AllM", "AllKi", "AllG"] {
        for (name, mask) in [
            ("g0", MaskSpec::luminosity(Some("/DeviceGray"), Some("[0]"))),
            ("g1", MaskSpec::luminosity(Some("/DeviceGray"), Some("[1]"))),
            ("нет", MaskSpec::luminosity(None, None)),
        ] {
            let mut doc = Doc::new();
            let body = mask_tiles(&mut doc, space);
            cases.push(case(
                format!("МА-{space}-{name}"),
                mask_page(doc, &mask, &body, width(3), 40),
            ));
        }
    }
    for (name, cs) in [("нет", None), ("g", Some("/DeviceGray"))] {
        let mut doc = Doc::new();
        let paints: Vec<String> = (0..256)
            .map(|i| format!("{} {} scn", doc.cs("AllM"), byte_tone(i)))
            .collect();
        cases.push(case(
            format!("МА-рампа-{name}"),
            mask_page(doc, &MaskSpec::luminosity(cs, None), &grid(&paints), 80, 80),
        ));
    }
    // Путь T в маске (ревью диффа, Ж1): тоны k/256, маска `/CS /DeviceGray`.
    let mut doc = Doc::new();
    let paints: Vec<String> = (0..256)
        .map(|k| format!("{} {} scn", doc.cs("AllM"), k256(k)))
        .collect();
    let mask = MaskSpec::luminosity(Some("/DeviceGray"), None);
    cases.push(case(
        "МА-рампа-k256",
        mask_page(doc, &mask, &grid(&paints), 80, 80),
    ));
    cases
}

/// А во вложенной изолированной группе `/CS /DeviceGray`, `/DeviceRGB`, `/DeviceCMYK`
/// внутри маски `/CS /DeviceGray` (Р2, подслучай шага 6 S1-20). Ожидание — по замеру
/// шага 1.
fn all_nested_mask() -> Vec<Case> {
    let mut cases = Vec::new();
    for space in ["AllM", "AllKi", "AllG"] {
        for (name, cs) in [
            ("Gray", "/DeviceGray"),
            ("RGB", "/DeviceRGB"),
            ("CMYK", "/DeviceCMYK"),
        ] {
            let mut doc = Doc::new();
            let body = mask_tiles(&mut doc, space);
            let group = doc.group(Some(cs), true, false);
            let inner = doc.form(&body, width(3), 40, Some(&group));
            let mask = MaskSpec::luminosity(Some("/DeviceGray"), None);
            let c = case(
                format!("МА-вложенная-{space}-{name}"),
                mask_page(doc, &mask, &format!("/{inner} Do"), width(3), 40),
            );
            // Запасное CMYK (`AllM`, `AllKi`) во вложенной группе со служебным RGB:
            // `mask_prepared_described` S1-20 (бриф A3, «А во вложенной группе маски»).
            cases.push(if name == "RGB" && space != "AllG" {
                c.expect(Expect::NotReady("R5+"))
            } else {
                c
            });
        }
    }
    cases
}

/// МС: `/CS` маски ICCBased, CalRGB, CalGray, Lab × `/S` маски Luminosity, Alpha; словарь
/// `/Group` маски с `/S /Foo` и без `/S`; `/ColorSpace` вместо `/CS`. Маска с `/CS` CIE
/// строится путём «без `/CS`», как gs (S1-40 Р4, решение 2026-12-01): ждём совпадения с gs.
fn mask_cie() -> Vec<Case> {
    let body = |_: &mut Doc| tiles(&["0.5 g".to_string(), "0.2 0.4 0.6 rg".to_string()]);
    let mut cases = Vec::new();
    for cs in ["iccS", "CalRGB", "CalGray", "Lab"] {
        for subtype in ["Luminosity", "Alpha"] {
            let mut doc = Doc::new();
            let b = body(&mut doc);
            let mask = MaskSpec {
                subtype,
                ..MaskSpec::luminosity(Some(cs), None)
            };
            cases.push(case(
                format!("МС-{cs}-{subtype}"),
                mask_page(doc, &mask, &b, 70, 30),
            ));
        }
    }
    for (name, group_s, key) in [
        ("Foo", Some("Foo"), "CS"),
        ("без-S", None, "CS"),
        ("ColorSpace", Some("Transparency"), "ColorSpace"),
    ] {
        let mut doc = Doc::new();
        let b = body(&mut doc);
        let mask = MaskSpec {
            group_s,
            key,
            ..MaskSpec::luminosity(Some("iccS"), None)
        };
        cases.push(case(
            format!("МС-iccS-{name}"),
            mask_page(doc, &mask, &b, 70, 30),
        ));
    }
    cases
}

/// Cal в маске: CalRGB, CalGray — заливкой, базой Indexed, запасным Separation, запасным
/// Separation `/All`, изображением — в маске `/CS /DeviceGray` (`R5+`) и вне маски в
/// группе RGB («совпал»).
fn cal_mask() -> Vec<Case> {
    let mut cases = Vec::new();
    for kind in ["CalRGB", "CalGray", "IdxCal", "SepCal", "AllCal", "image"] {
        for inside in [true, false] {
            let mut doc = Doc::new();
            let body = match kind {
                "image" => {
                    let space = doc.array("CalRGB");
                    let image = doc.image(&space, 2, 1, &[40, 120, 200, 220, 60, 10]);
                    format!("q 40 0 0 20 5 5 cm /{image} Do Q\n")
                }
                _ => {
                    let values = match kind {
                        "CalRGB" => "0.2 0.5 0.8",
                        "CalGray" => "0.4",
                        "IdxCal" => "1",
                        "SepCal" => "0.7",
                        _ => "0.6",
                    };
                    let space: &'static str = match kind {
                        "CalRGB" => "CalRGB",
                        "CalGray" => "CalGray",
                        "IdxCal" => "IdxCal",
                        "SepCal" => "SepCal",
                        _ => "AllCal",
                    };
                    tiles(&[format!("{} {values} scn", doc.cs(space))])
                }
            };
            let name = format!("Cal-{kind}-{}", if inside { "маска" } else { "fRGB" });
            let pdf = if inside {
                let mask = MaskSpec::luminosity(Some("/DeviceGray"), None);
                mask_page(doc, &mask, &body, 70, 30)
            } else {
                in_context(doc, "fRGB", &body, 70, 30)
            };
            let c = case(name, pdf);
            cases.push(if inside {
                c.expect(Expect::NotReady("R5+"))
            } else {
                c
            });
        }
    }
    cases
}
