//! A3: синтетика изображений с gs (бриф S1-17). Хеши пластин лежат в
//! `tests/images.tsv`: строка на случай × режим × устройство × разрешение — имя, режим
//! (`normal`, `draft`), устройство, dpi, sha256 входа, размер, хеш набора пластин (как у
//! `tests/synthetic.rs`; у `psdcmyk16` — со свободными местами общего буфера, как у
//! `tests/color.rs`) или ожидание (`not_ready`). Хеш с приставкой `smooth:` — свой: у
//! случая с `/Interpolate` свой растр не равен gs побайтно, но «совпал с допуском»
//! классом «плавный цвет» S1-19 с источником «интерполяция» (бриф Р14, A3: DeviceGray
//! на `psdcmyk16` — |Δ| ≤ 2).
//!
//! - `hashes` — везде, без gs: свой рендер против файла.
//! - `with_gs` — на macOS: эталон gs (рецепт с профилями `gsref.txt`, кеш
//!   `PDFE_GSREF_CACHE` или `target/tmp/gsref-images`, по одному gs разом) против
//!   файла и своего рендера. Вне macOS — пропуск; `PDFE_GSREF_SKIP=1` — явный пропуск.
//! - Пересчёт файла — только из эталонов gs: `PDFE_RENDER_REGEN=1 cargo test --release
//!   -p ifpdf-render --test images`.
//!
//! Случаи — `images/cases.rs`: таблица `research/24` §9 и семейства Г, З, М, И, Д с
//! зерном (бриф A3). Случай `Expect::StandardAs` рисуется по стандарту там, где gs ему
//! противоречит: строка файла — хеш эталона gs двойника (равен своему), а `with_gs`
//! сверх того требует, чтобы эталон gs самой страницы от своего отличался.
//!
//! Catches: an image raster of the own render ≠ gs (decode, masks, `/Matte`, colour key,
//! interpolation); axes: 72/150/300/600 dpi — image resampling and interpolation read the
//! scale; `psdcmyk16` — 16-bit samples of the image colour path (S1-81-P6).

#[path = "images/cases.rs"]
mod cases;
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Expect};
use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, Rendered};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/images.tsv");
const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test images";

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

/// Работа: случай × режим × устройство × разрешение.
struct Job<'a> {
    case: &'a Case,
    draft: bool,
    device: Device,
    dpi: u32,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.case.name,
            if self.draft { "draft" } else { "normal" },
            self.device.name(),
            self.dpi
        )
    }

    fn options(&self) -> Options {
        let mut o = common::gs_options(self.dpi);
        o.bits = self.device.bits();
        o.draft = self.draft;
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.dpi);
        r.profiles = Some(Set::Gsref.recipe());
        r
    }

    /// Истина строки — эталон gs: «совпал» обычного режима и «черновик» видов Г.
    fn by_gs(&self) -> bool {
        match self.case.expect {
            Expect::Match | Expect::StandardAs(_) => true,
            Expect::Repair => self.draft,
            Expect::NotReady(_) => false,
        }
    }
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
            for &dpi in &case.dpis {
                jobs.push(Job {
                    case,
                    draft: false,
                    device,
                    dpi,
                });
                if case.expect == Expect::Repair {
                    jobs.push(Job {
                        case,
                        draft: true,
                        device,
                        dpi,
                    });
                }
            }
        }
    }
    jobs
}

/// Свой рендер: итог `render` и растр `gsref` (у `psdcmyk16` — со свободными местами), с
/// параметрами `options` (строка варианта — с видом в наборе).
fn ours_with(
    job: &Job<'_>,
    smooth: bool,
    mut options: Options,
) -> Result<(gsref::Rendered, Rendered), Error> {
    options.smooth_mask = smooth;
    rendered(&job.case.pdf, &options).map(|r| {
        let rendered = match job.device {
            Device::Tiffsep => to_gsref(&r.plates),
            Device::Psd16 => to_gsref_psd(&r.plates),
        };
        (rendered, r)
    })
}

/// Page 1 of `pdf` rendered with `options`.
fn rendered(pdf: &[u8], options: &Options) -> Result<Rendered, Error> {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("страница 1").map_err(Error::Pdf)?;
    render(&doc, &page, options)
}

/// The own render of a job as the checks take it (S1-81-P6, pattern 1): plate hash, size,
/// plate names, warning codes and counts. `hashes` and `with_gs` share one render per input
/// and options ([`common::shared::memo`]); a difference renders again for its dump.
#[derive(Clone)]
struct Seen {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
    codes: Vec<&'static str>,
    spent: ifpdf_render::Spent,
}

impl Seen {
    fn of(g: &gsref::Rendered, r: &Rendered) -> Seen {
        Seen {
            hash: plates_hash(g),
            width: g.width,
            height: g.height,
            names: g.plates.iter().map(|p| p.name.clone()).collect(),
            codes: r.warnings.iter().map(|w| w.code).collect(),
            spent: r.spent,
        }
    }
}

fn seen_tiffsep(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    rendered(pdf, options).map(|r| Seen::of(&to_gsref(&r.plates), &r))
}

fn seen_psd(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    rendered(pdf, options).map(|r| Seen::of(&to_gsref_psd(&r.plates), &r))
}

/// [`Seen`] of the job with `options` and the smooth mask flag `smooth`.
fn seen(job: &Job<'_>, smooth: bool, mut options: Options) -> Result<Seen, Error> {
    options.smooth_mask = smooth;
    let own = match job.device {
        Device::Tiffsep => seen_tiffsep,
        Device::Psd16 => seen_psd,
    };
    common::shared::memo(&job.case.pdf, &options, own)
}

/// Строки, ушедшие из «совпал» по виду S1-50 (бриф S1-50, «Наборы с эталонами gs»;
/// вариант по строке, [`common::KindRow`]; строки с эталоном gs — `normal`, у видов Г —
/// `draft`): в файле — хеш gs; свой ≠ ему, счёт вида > 0, рендер с видом в наборе = ему.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "§9-A20",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A22",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A26",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A27",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A7",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-E6",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-E9",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I1",
        device: "tiffsep",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I1",
        device: "tiffsep",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I10",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I11",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I12",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I12",
        device: "tiffsep",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I12",
        device: "tiffsep",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I13",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I13",
        device: "tiffsep",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I13",
        device: "tiffsep",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I14",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I15",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I16",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I17",
        device: "psdcmyk16",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I17",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I17",
        device: "psdcmyk16",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I18",
        device: "psdcmyk16",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I18",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I18",
        device: "psdcmyk16",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I19",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I19",
        device: "tiffsep",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I19",
        device: "tiffsep",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I2",
        device: "psdcmyk16",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I2",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I2",
        device: "psdcmyk16",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I2",
        device: "tiffsep",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I22",
        device: "psdcmyk16",
        dpi: 72,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I22",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I22",
        device: "psdcmyk16",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I9",
        device: "psdcmyk16",
        dpi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I9",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I9",
        device: "psdcmyk16",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K27",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K28",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K29",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K31",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M13",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M14",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M15",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M16",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R11",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R12",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R4",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R5",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R6",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R8",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-V26",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г007",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г020",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г042",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г054",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г060",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г065",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г068",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г069",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г076",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г087",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г088",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г091",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г111",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г112",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г116",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г124",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г125",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г155",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г167",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г171",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г175",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г178",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г193",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г198",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г200",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г205",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г209",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г214",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г227",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г237",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г241",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г245",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г247",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г249",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г252",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г264",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г266",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г274",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г283",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г285",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г296",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г300",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г316",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г322",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г326",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г331",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г332",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г353",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г361",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г363",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г372",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г377",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г378",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г379",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г386",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г387",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г390",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г391",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г401",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г411",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г413",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г414",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г416",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г417",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г426",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г433",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г438",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г440",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г455",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г480",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г502",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г505",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г507",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г516",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г525",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г527",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г559",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г560",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г565",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г568",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г569",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г571",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г576",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г580",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г596",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г601",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г613",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г615",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г617",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г619",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г622",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г624",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г627",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г628",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г632",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct-серый-decode",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct-серый0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct-серый1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct_gray_arith",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct_gray_progressive",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct_gray_restart",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx-gray12-cs-std",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx-gray12-cs-std",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-jpx00-gray8_53",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx02-gray8_97_1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx04-gray8_tiles",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx08-gray16_97",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx08-gray16_97",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-lzw-0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-lzw-1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-lzw-сброс",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое16-0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое16-0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-png-серое16-4",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое16-4",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-png-серое8-0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое8-4",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-tiff2-серое8",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode01",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode09",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode13",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode17",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode18",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode26",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode29",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode31",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode35",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode36",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode38",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-indexed09",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-aG",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-aG",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "З-рампа16-bG",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-cG",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-cG",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "З-рампа8-серое",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья4",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья5",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-пространство1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-пространство1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "И-пространство4",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И00",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И01",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И10",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И10",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "И14",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И24",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И29",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И29",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "И30",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И30",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "М-ключ0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-ключ2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-ключ4",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-ключ6",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-оп30",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-оп31",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-dn1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-dn2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-dn3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-ix1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-ix2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-ix3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-sep1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-sep2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-sep3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-цвет1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет4",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет4",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет7",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет7",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
];

/// Причина строк `tiffsep` (вид Ц1; бриф S1-50, посадка 1).
const WHY8: &str = "DeviceGray изображения (отсчёты, база Indexed, запасное) — K = 1 − g \
     (ISO 32000-2 §10.3.2 → §10.4.2.3); gs — кривая K: в 8 битах расходятся на отсчётах 16 \
     бит, интерполяции и при намерении не Relative";
/// Причина строк `psdcmyk16` (вид Ц1).
const WHY16: &str = "DeviceGray изображения (отсчёты, база Indexed, запасное) — K = 1 − g \
     (ISO 32000-2 §10.3.2 → §10.4.2.3); gs — кривая K, в 16 битах расходится со светлого \
     края и при намерении не Relative";

/// Строки «совпал» с точным под-счётом Ц1 (бриф S1-50; решение координатора 4 третьей
/// остановки посадки 1): изображение DeviceGray 8 бит — событие по таблице 2^bpc тонов, а
/// видимые отсчёты по кривой gs и по K = 1 − g равны.
const GRAY_SAME: &[SameRow] = &[
    SameRow {
        case: "Г051",
        device: "psdcmyk16",
        dpi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г108",
        device: "psdcmyk16",
        dpi: 600,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г128",
        device: "psdcmyk16",
        dpi: 300,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г132",
        device: "psdcmyk16",
        dpi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г250",
        device: "psdcmyk16",
        dpi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г275",
        device: "psdcmyk16",
        dpi: 300,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г376",
        device: "psdcmyk16",
        dpi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г599",
        device: "psdcmyk16",
        dpi: 300,
        why: TABLE_SAME,
    },
];

/// Причина строк [`GRAY_SAME`].
const TABLE_SAME: &str = "изображение DeviceGray 8 бит под /Mask: счёт Ц1 — по таблице 2^bpc \
     тонов (бриф S1-50, «Счёт Ц1»), а видимые отсчёты по кривой gs и по K = 1 − g равны";

/// Строка работы в [`GRAY_SAME`].
fn same_of(job: &Job<'_>) -> Option<&'static SameRow> {
    job.by_gs()
        .then(|| same_row(GRAY_SAME, &job.case.name, job.device.name(), job.dpi))
        .flatten()
}

/// Строка работы в [`KIND_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    job.by_gs()
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.dpi))
        .flatten()
}

/// Рендер с видом строки в наборе: хеш.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    seen(job, false, with_kind(&job.options(), row))
        .map(|s| s.hash)
        .map_err(|e| format!("рендер с видом: {e}"))
}

/// Проверка строки варианта против хеша gs `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let own = seen(job, false, job.options()).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash, &own.spent, &kind_hash(job, row)?, file)
}

/// Свой итог работы: хеш или ожидание, размер.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let label = match (job.draft, job.case.expect) {
        (false, Expect::NotReady(label)) => Some(label),
        (false, Expect::Repair) => Some("Ilya"),
        _ => None,
    };
    match (label, seen(job, false, job.options())) {
        (Some(label), Err(Error::NotReady(missing))) if missing.iter().any(|m| m.task == label) => {
            Ok(("not_ready".into(), "-".into()))
        }
        (Some(label), Err(e)) => Err(format!("ждали NotReady «{label}», вышло {e}")),
        (Some(label), Ok(_)) => Err(format!("ждали NotReady «{label}», вышло Ok")),
        (None, Ok(r))
            if matches!(job.case.expect, Expect::StandardAs(_))
                && !r.codes.contains(&"pdf.by_standard") =>
        {
            Err(format!("по стандарту без pdf.by_standard: {:?}", r.codes))
        }
        // «Совпал» — без счёта видов S1-50, кроме «первого события» Ц1 (бриф S1-50); у
        // строк [`GRAY_SAME`] точный под-счёт Ц1 обязателен.
        (None, Ok(r))
            if job.case.expect == Expect::Match && !job.draft && kind_of(job).is_none() =>
        {
            let wrong = if same_of(job).is_some() {
                kinds_on_same(&r.spent)
            } else {
                kinds_on_match(&r.spent)
            };
            match wrong {
                Some(e) => Err(e),
                None => Ok((r.hash, format!("{}x{}", r.width, r.height))),
            }
        }
        (None, Ok(r)) => Ok((r.hash, format!("{}x{}", r.width, r.height))),
        (None, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// Каналы `psdcmyk16` у gs идут по плашкам `/Resources` страницы, хеш A3 — в порядке
/// `tiffsep` (как `tests/color.rs`): пластины эталона — в порядке имён своего рендера.
fn in_order_of(reference: &gsref::Rendered, own: Option<&[Vec<u8>]>) -> gsref::Rendered {
    let names: Vec<&[u8]> = own.map_or(Vec::new(), |names| {
        names
            .iter()
            .map(Vec::as_slice)
            .filter(|n| !n.is_empty())
            .collect()
    });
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

/// Маска «плавного цвета» стороны в виде `gsref`.
fn smooth_of(rendered: &Rendered) -> Option<gsref::Smooth> {
    let mask = rendered.smooth.as_ref()?;
    let mut out = gsref::Smooth::new(mask.width, mask.height);
    for (i, source) in mask.sources.iter().enumerate() {
        if source.is_some() {
            let (x, y) = (i as u32 % mask.width, i as u32 / mask.width);
            out.set(x, y, Some(gsref::Source::Interpolate));
        }
    }
    Some(out)
}

fn read_file() -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, mode, device, dpi, sha, size, value] = cols[..] else {
            panic!("строка images.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{mode}\t{device}\t{dpi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    parallel_indexed(jobs, f)
}

/// Параллельно в 4 потока (правила нагрузки), итоги по порядку.
fn parallel_indexed<J: Sync, T: Send>(jobs: &[J], f: impl Fn(&J) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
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

/// Кеш эталонов: `PDFE_GSREF_CACHE` или `target/tmp/gsref-images` — не `corpus-private`
/// основной копии (её эталоны `tests/synthetic.rs` и `tests/color.rs` эти не трогают).
fn images_cache() -> gsref::Cache {
    let root = std::env::var_os("PDFE_GSREF_CACHE")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("gsref-images"));
    fs::create_dir_all(&root).expect("папка кеша эталонов");
    gsref::Cache::open(&root, std::path::Path::new(GS), gsref::Options::default())
        .expect("кеш gsref")
}

/// Случаи прогона: все или с именем, начинающимся с `PDFE_RENDER_ONLY`.
fn selected() -> Vec<Case> {
    let only = std::env::var("PDFE_RENDER_ONLY").ok();
    cases::all()
        .into_iter()
        .filter(|c| only.as_ref().is_none_or(|o| c.name.starts_with(o.as_str())))
        .collect()
}

/// Семейства не меньше брифа A3: Г ≥ 600, З ≥ 80, М ≥ 40, И ≥ 60, Д ≥ 80; имена различны.
#[test]
fn families_have_brief_sizes() {
    let all = cases::all();
    let count = |prefix: &str| all.iter().filter(|c| c.name.starts_with(prefix)).count();
    for (prefix, min) in [("Г", 600), ("З", 80), ("М", 40), ("И", 60), ("Д", 80)] {
        assert!(count(prefix) >= min, "{prefix}: {} < {min}", count(prefix));
    }
    let names: std::collections::BTreeSet<&str> = all.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), all.len(), "повтор имени случая");
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: пропуск — идёт пересчёт файла");
        return;
    }
    // Случаи зерна «Г-seed…» — только сверка с gs (`with_gs`).
    let cases: Vec<Case> = selected().into_iter().filter(|c| !c.gs_only).collect();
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
        let value = value
            .strip_prefix("smooth:")
            .or_else(|| value.strip_prefix("close:"))
            .or_else(|| value.strip_prefix("std:"))
            .unwrap_or(value);
        if let Some(row) = kind_of(job) {
            return kind_result(job, row, value)
                .err()
                .map(|e| format!("{key}: {e}"));
        }
        match own_result(job) {
            Ok((hash, own_size)) if hash == value && (own_size == "-" || own_size == *size) => None,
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
        "синтетика изображений: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика изображений: {total} из {total} по файлу");
}

/// Сверка своего растра с эталоном: `Ok(None)` — побайтно, `Ok(Some(hash))` — «совпал с
/// допуском» «плавным цветом» (свой хеш), `Err` — расхождение.
fn against(job: &Job<'_>, reference: &gsref::Rendered) -> Result<Option<String>, String> {
    let thresholds = gsref::Thresholds::default();
    // Строка варианта (бриф S1-50): с gs сверяется рендер с видом в наборе.
    let options = match kind_of(job) {
        Some(row) => with_kind(&job.options(), row),
        None => job.options(),
    };
    let own = seen(job, job.case.smooth, options.clone()).map_err(|e| format!("рендер: {e}"))?;
    let reference = if job.device == Device::Psd16 {
        in_order_of(reference, Some(&own.names))
    } else {
        reference.clone()
    };
    if own.hash == plates_hash(&reference) {
        return Ok(None);
    }
    let own = own.hash;
    let (side, rendered) =
        ours_with(job, job.case.smooth, options).map_err(|e| format!("рендер: {e}"))?;
    let mask = smooth_of(&rendered);
    let results = gsref::compare_smooth(&side, &reference, mask.as_ref(), &thresholds);
    if job.case.smooth && results.verdict() == gsref::Verdict::Tolerance {
        return Ok(Some(own));
    }
    // JPX `colr` 16 (бриф Р11): «округление» на `tiffsep`, на `psdcmyk16` — расхождение
    // не больше 257 (замер М4 шага 7: 1 и 20).
    let close = match job.device {
        Device::Tiffsep => results.verdict() == gsref::Verdict::Tolerance,
        Device::Psd16 => results.units.iter().all(|u| u.real_maxd <= 257),
    };
    if job.case.close && close {
        return Ok(Some(own));
    }
    let units: Vec<String> = results
        .units
        .iter()
        .filter(|u| u.diff > 0)
        .map(|u| {
            let first = first_diff(&side, &reference, &u.name);
            format!(
                "{} diff {} real {} {first}",
                String::from_utf8_lossy(&u.name),
                u.diff,
                u.real
            )
        })
        .collect();
    Err(format!(
        "свой ≠ gs: {:?}; {}x{} / {}x{}; плоскостей {} / {}; {}",
        results.verdict(),
        side.width,
        side.height,
        reference.width,
        reference.height,
        side.plates.len(),
        reference.plates.len(),
        units.join(", ")
    ))
}

/// Первые различия пластины `name`: «(x, y) свой/gs».
fn first_diff(side: &gsref::Rendered, reference: &gsref::Rendered, name: &[u8]) -> String {
    let find = |r: &gsref::Rendered| r.plates.iter().find(|p| p.name == name).cloned();
    let (Some(a), Some(b)) = (find(side), find(reference)) else {
        return String::new();
    };
    let values = |p: &gsref::Plane| -> Vec<u32> {
        match &p.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
        }
    };
    let (a, b) = (values(&a), values(&b));
    let w = side.width.max(1) as usize;
    let diffs: Vec<String> = a
        .iter()
        .zip(&b)
        .enumerate()
        .filter(|(_, (x, y))| x != y)
        .take(6)
        .map(|(i, (x, y))| format!("({},{}) {x}/{y}", i % w, i / w))
        .collect();
    format!("[{}]", diffs.join(" "))
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    let cases = selected();
    let jobs = jobs(&cases);
    let cache = images_cache();
    let inputs = Temp::new("images-inputs");
    let file = read_file();
    // Эталоны — по одному процессу gs разом (правила нагрузки, решение Ильи 2026-11-29):
    // сначала все по порядку, затем сверка своего рендера в 4 потока.
    let references: Vec<Option<Result<gsref::Rendered, String>>> = jobs
        .iter()
        .map(|job| {
            job.by_gs().then(|| {
                // Равносильный вход, если стандарт и gs расходятся на исходном.
                let pdf = job.case.gs_pdf.as_deref().unwrap_or(&job.case.pdf);
                let input = input(&inputs.0, &job.case.name, pdf);
                gsref::reference(&cache, &input, 1, &job.recipe())
                    .map(|(reference, _)| reference)
                    .map_err(|e| format!("{e:?}"))
            })
        })
        .collect();
    // `Expect::StandardAs`: эталон gs самой страницы — от своего обязан отличаться.
    let pages: Vec<Option<Result<gsref::Rendered, String>>> = jobs
        .iter()
        .map(|job| {
            matches!(job.case.expect, Expect::StandardAs(_)).then(|| {
                let input = input(
                    &inputs.0,
                    &format!("{}-страница", job.case.name),
                    &job.case.pdf,
                );
                gsref::reference(&cache, &input, 1, &job.recipe())
                    .map(|(reference, _)| reference)
                    .map_err(|e| format!("{e:?}"))
            })
        })
        .collect();
    let indexed: Vec<usize> = (0..jobs.len()).collect();
    let results = parallel_indexed(&indexed, |&k| -> (Option<String>, Option<String>) {
        let job = &jobs[k];
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let mut errors = Vec::new();
        if let Expect::StandardAs(clause) = job.case.expect {
            if job.case.gs_pdf.is_none() {
                errors.push(format!("по стандарту ({clause}) без двойника"));
            }
            match (&pages[k], own_result(job)) {
                (Some(Ok(page)), Ok((own, _))) => {
                    let page = if job.device == Device::Psd16 {
                        let side = seen(job, false, job.options()).ok();
                        in_order_of(page, side.as_ref().map(|s| s.names.as_slice()))
                    } else {
                        page.clone()
                    };
                    if plates_hash(&page) == own {
                        errors.push(format!(
                            "по стандарту ({clause}), а эталон gs страницы совпал со своим"
                        ));
                    }
                }
                (Some(Err(e)), _) => errors.push(format!("нет эталона gs страницы: {e}")),
                (_, Err(e)) => errors.push(e),
                (None, _) => {}
            }
        }
        let line_value = if let Some(reference) = &references[k] {
            match reference {
                Ok(reference) => {
                    let ordered = if job.device == Device::Psd16 {
                        let own = seen(job, false, job.options()).ok();
                        in_order_of(reference, own.as_ref().map(|s| s.names.as_slice()))
                    } else {
                        reference.clone()
                    };
                    let hash = plates_hash(&ordered);
                    let size = format!("{}x{}", ordered.width, ordered.height);
                    // Строка варианта: свой по стандарту обязан отличаться от gs.
                    if kind_of(job).is_some()
                        && seen(job, false, job.options()).is_ok_and(|own| own.hash == hash)
                    {
                        errors.push("по стандарту = gs, а строка в KIND_ROWS".into());
                    }
                    match against(job, reference) {
                        Ok(None) => Some((hash, size)),
                        Ok(Some(own)) => {
                            let prefix = if job.case.close { "close" } else { "smooth" };
                            Some((format!("{prefix}:{own}"), size))
                        }
                        // По стандарту, равносильного входа нет: известное расхождение.
                        // Строка варианта (бриф S1-50): в файле — свой хеш с видом в наборе.
                        Err(_) if job.case.standard.is_some() => match kind_of(job) {
                            Some(row) => match kind_hash(job, row) {
                                Ok(own) => Some((format!("std:{own}"), size)),
                                Err(e) => {
                                    errors.push(e);
                                    None
                                }
                            },
                            None => match own_result(job) {
                                Ok((own, _)) => Some((format!("std:{own}"), size)),
                                Err(e) => {
                                    errors.push(e);
                                    None
                                }
                            },
                        },
                        Err(e) => {
                            errors.push(e);
                            Some((hash, size))
                        }
                    }
                }
                Err(e) => {
                    errors.push(format!("нет эталона gs: {e}"));
                    None
                }
            }
        } else {
            match own_result(job) {
                Ok(value) => Some(value),
                Err(e) => {
                    errors.push(e);
                    None
                }
            }
        };
        let line = match &line_value {
            Some((value, size)) => format!("{key}\t{sha}\t{size}\t{value}"),
            None => format!("{key}\t{sha}\t-\tошибка"),
        };
        if !regen && !job.case.gs_only {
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
        // Строки файла — без случаев зерна.
        (if job.case.gs_only { None } else { Some(line) }, error)
    });
    if regen && std::env::var_os("PDFE_RENDER_ONLY").is_none() {
        let mut text = String::from(
            "# Синтетика изображений S1-17 (бриф A3): имя\tрежим\tустройство\tdpi\tsha256 \
             входа\tразмер\tхеш пластин gs, smooth:<свой хеш> или ожидание. Пересчёт — \
             только из эталонов gs.\n",
        );
        for line in results.iter().filter_map(|(line, _)| line.as_ref()) {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("images.tsv пересчитан");
    }
    let errors: Vec<String> = results.into_iter().filter_map(|(_, e)| e).collect();
    let total = jobs.len();
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    let shown: Vec<String> = errors.iter().take(200).cloned().collect();
    assert!(
        errors.is_empty(),
        "синтетика изображений с gs{kept}: {} из {total} не так:\n{}",
        errors.len(),
        shown.join("\n")
    );
    eprintln!("синтетика изображений с gs: {total} из {total}");
}
