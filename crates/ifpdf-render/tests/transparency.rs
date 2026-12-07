//! Синтетика прозрачности S1-20 (бриф A3): случаи §15 `research/27` (S, O, MK, KN, KS,
//! Q, Z, F, H — в нотации Р15, `crates/ifpdf-blend/tests/scenes.tsv`), V, P, G, L и свои
//! семейства ВК, Р, Гр, М, ОП, ВГ — пути и заливки; рендер против хешей
//! `transparency.tsv` и эталона gs (`tiffsep`, рецепт `gsref` с профилями S1-15).
//! Пересчёт файла — `PDFE_RENDER_REGEN=1`, только из эталонов gs.
//!
//! 16 бит (бриф S1-30, шаг 6, A5): те же случаи на `psdcmyk16` при 72 dpi (охват от
//! разрядности не зависит, §19.15) с ожиданием по устройству ([`Case::on_psd`]) и новые
//! случаи шага 0 (`sixteen`).
//!
//! Зёрна и число случаев семейств заданы здесь коммитом до первой сверки с gs.
//!
//! Catches: a blend, group or soft-mask raster of the own render ≠ gs; axes: 72 and 300 dpi
//! for every case; 150/300/600 for families Ш, ШМ, Из and the `TIFFSEP_WITHIN`/`KIND_ROWS`
//! rows — mask scale and image interpolation; `psdcmyk16` — 16-bit samples (S1-81-P6).

mod common;
#[path = "transparency/scene.rs"]
mod scene;
#[path = "transparency/t5.rs"]
mod t5;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, Samples};
use scene::{
    Col, Face, Fill, Group, Img, ImgSpace, Item, Mask, Page, Scene, Shade, Shading, Smask, Stroke,
    Text, Tr,
};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/transparency.tsv");
const SCENES: &str = include_str!("../../ifpdf-blend/tests/scenes.tsv");
const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test transparency";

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
    /// По стандарту без двойника (бриф S1-30, Р11): прежний случай, который на `psdcmyk16`
    /// попал в ошибку gs вида О(k + 1), а двойник преобразованием не строится. Свой ≠ gs,
    /// режим gs = gs, счёт вида > 0 и не меньше числа отличных пикселей пластин;
    /// `pdf.by_standard` есть. Второе — причина.
    StandardBy(usize, &'static str),
    /// По стандарту записью вида режима gs (бриф S1-40, Р7: [`ifpdf_render::GS_MODE_RECORDS`],
    /// код — здесь): свой ≠ gs, режим gs = gs, `pdf.by_standard` есть; текст записи
    /// сверяет [`case1_rules`].
    StandardRec(&'static str),
    /// Совпадение с допуском (бриф S1-30, решение 4 по итогу описателя): свой ≠ gs, но
    /// отличие каждого отсчёта пластин не больше первого числа; правила нет — второе
    /// (причина, строка очереди). Режим gs не сверяется.
    Within(u32, &'static str),
}

struct Case {
    name: String,
    pdf: Vec<u8>,
    expect: Expect,
    /// Флаг жалобы gs.
    complaint: bool,
    twin: Option<Vec<u8>>,
    /// Двойник на `psdcmyk16`, если двойник `tiffsep` там не годится (бриф S1-30, шаг 6:
    /// выбивающая группа на 16 битах округляет иначе, чем одно нанесение).
    twin16: Option<Vec<u8>>,
    /// Печатные аннотации (`Options::annotations`, `-dShowAnnots`).
    annotations: bool,
    /// «Черновик» (`Options::draft`): неготовое пропускается, итог сверяется с gs.
    draft: bool,
    /// Случай «по стандарту», у которого режим gs (`Options::gs_mode`) повторяет gs: его
    /// итог сверяется с эталоном самой страницы.
    gs_mode: bool,
    /// Ожидание у `psdcmyk16`, если отличается от `tiffsep` (бриф S1-30, шаг 6).
    psd: Option<Expect>,
    /// Без строк `psdcmyk16` (случаи, которые 16 бит не касаются: `sixteen` уже даёт их
    /// 16-битный двойник).
    eight_only: bool,
    /// Без строк `tiffsep` (бриф S1-30, шаг 6: изображения RGB, CMYK и DeviceN 16 бит в
    /// маске — на 8 битах расходятся с gs, это пробел 8-битного движка, строка очереди).
    sixteen_only: bool,
    /// Только 72 dpi (бриф S1-40, А1: строки синтетики шага 0 — `tiffsep` и `psdcmyk16`
    /// при 72).
    only72: bool,
}

fn case(name: impl Into<String>, sc: &Scene) -> Case {
    case_pdf(name, scene::pdf(sc))
}

/// Случай готовым PDF (бриф S1-40: синтетика шага 0 — не сцена).
fn case_pdf(name: impl Into<String>, pdf: Vec<u8>) -> Case {
    Case {
        name: name.into(),
        pdf,
        expect: Expect::Match,
        complaint: false,
        twin: None,
        twin16: None,
        annotations: true,
        draft: false,
        gs_mode: false,
        psd: None,
        eight_only: false,
        sixteen_only: false,
        only72: false,
    }
}

impl Case {
    fn gs_mode_as_gs(mut self) -> Case {
        self.gs_mode = true;
        self
    }

    fn expect(mut self, expect: Expect) -> Case {
        self.expect = expect;
        self
    }

    fn draft(mut self) -> Case {
        self.draft = true;
        self
    }

    fn without_annotations(mut self) -> Case {
        self.annotations = false;
        self
    }

    fn complaint(mut self) -> Case {
        self.complaint = true;
        self
    }

    fn standard_as(mut self, clause: &'static str, twin: &Scene) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(scene::pdf(twin));
        self
    }

    /// [`Case::standard_as`] with a ready PDF as the twin (brief S1-73-P3: the t5 scenes).
    fn standard_as_pdf(mut self, clause: &'static str, twin: Vec<u8>) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    /// Двойник на `psdcmyk16` ([`Case::twin16`]).
    fn twin_psd(mut self, twin: &Scene) -> Case {
        self.twin16 = Some(scene::pdf(twin));
        self
    }

    /// Ожидание у `psdcmyk16` (бриф S1-30, шаг 6; как `on_psd` харнеса `r11`).
    fn on_psd(mut self, expect: Expect) -> Case {
        self.psd = Some(expect);
        self
    }

    /// По стандарту только на `psdcmyk16` (ошибки gs 16 бит О1–О4, Р4): двойник и режим gs
    /// = gs; на `tiffsep` — «совпал».
    fn standard_psd(mut self, clause: &'static str, twin: &Scene) -> Case {
        self.psd = Some(Expect::StandardAs(clause));
        self.twin = Some(scene::pdf(twin));
        self.gs_mode = true;
        self
    }
}

/// Устройство эталона (бриф S1-30, шаг 6): `tiffsep` — 8 бит при всех [`DPIS`];
/// `psdcmyk16` — 16 бит только при 72 dpi (решение 17, §19.15).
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

/// Разрешения: 72 dpi у всех; страницы 10 × 20 pt — ещё 150, 300, 600 (A3).
const DPIS: [u32; 4] = [72, 150, 300, 600];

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
        let mut o = common::gs_options(self.dpi);
        o.bits = self.device.bits();
        o.annotations = self.case.annotations;
        o.draft = self.case.draft;
        o
    }

    fn psd(&self) -> bool {
        self.device == Device::Psd16
    }

    /// Двойник этой работы: на `psdcmyk16` — [`Case::twin16`], если он есть.
    fn twin(&self) -> Option<&Vec<u8>> {
        match (self.psd(), &self.case.twin16) {
            (true, Some(twin)) => Some(twin),
            _ => self.case.twin.as_ref(),
        }
    }

    /// Ожидание этой работы.
    fn expect(&self) -> Expect {
        if self.device == Device::Tiffsep
            && let Some((.., most, why)) = TIFFSEP_WITHIN
                .iter()
                .find(|(name, dpi, ..)| self.case.name == *name && self.dpi == *dpi)
        {
            return Expect::Within(*most, why);
        }
        match (self.device, self.case.psd) {
            (Device::Psd16, Some(expect)) => expect,
            _ => self.case.expect,
        }
    }

    /// Сверять ли режим gs с эталоном страницы: случаи [`Case::gs_mode_as_gs`], а на
    /// `psdcmyk16` — и всякий «совпал» и [`Expect::StandardBy`] (бриф S1-30: режим gs
    /// отличается от работы только ошибками gs О1–О11).
    fn gs_mode(&self) -> bool {
        self.case.gs_mode
            || (self.psd() && matches!(self.expect(), Expect::Match | Expect::StandardBy(..)))
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.dpi);
        r.profiles = Some(Set::Gsref.recipe());
        if !self.case.annotations {
            r.annots = gsref::Annots::None;
        }
        r
    }
}

/// Families at every resolution of [`DPIS`] (S1-81-P6, audit A): shadings in masks (Ш, ШМ)
/// and images (Из, interpolation and resampling read the scale).
const ALL_DPIS: [&str; 3] = ["Ш", "ШМ", "Из"];

/// Whether a case runs at every resolution of [`DPIS`] (S1-81-P6, audit A; a job's cost is
/// mostly fixed, so the cut drops whole jobs): the families of [`ALL_DPIS`] and the cases of
/// [`TIFFSEP_WITHIN`] and [`KIND_ROWS`], and the cases of [`pattern_b_parts`] (prefix
/// `Б-узор-`: `pattern_b_rollback` reads their file rows at every dpi); the others at 72 and
/// 300 dpi — their compositing reads no scale beyond the matrix.
fn all_dpis(case: &Case) -> bool {
    ALL_DPIS.contains(&case.name.split('-').next().unwrap_or(""))
        || case.name.starts_with("Б-узор-")
        || TIFFSEP_WITHIN.iter().any(|(name, ..)| *name == case.name)
        || KIND_ROWS.iter().any(|row| row.case == case.name)
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        let all = all_dpis(case);
        for dpi in DPIS.iter().copied().filter(|&dpi| {
            !case.sixteen_only && (!case.only72 || dpi == 72) && (all || dpi == 72 || dpi == 300)
        }) {
            jobs.push(Job {
                case,
                dpi,
                device: Device::Tiffsep,
            });
        }
        if !case.eight_only {
            jobs.push(Job {
                case,
                dpi: 72,
                device: Device::Psd16,
            });
        }
    }
    jobs
}

fn ours(pdf: &[u8], options: &Options) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_spent(pdf, options).map(|(r, codes, _)| (r, codes))
}

/// Счёт ошибок gs О1–О13 (`Spent::compose_gs_differs`).
type Counts = [u64; ifpdf_blend::GS_ERRORS];

/// Plate names of a raster, in its order.
fn names_of(r: &gsref::Rendered) -> Vec<Vec<u8>> {
    r.plates.iter().map(|p| p.name.clone()).collect()
}

/// The raster of [`ours_full`] as the checks take it: plate hash, size, plate names.
#[derive(Clone)]
struct Hashed {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
}

/// What [`ours_full`] gives, the raster reduced to [`Hashed`].
type Seen = (
    Hashed,
    Vec<&'static str>,
    Counts,
    ifpdf_render::Spent,
    (bool, bool),
);

/// [`ours_full`] reduced to [`Seen`], once per process for an input and options (S1-81-P6,
/// pattern 1: `hashes` and `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    common::shared::memo(pdf, options, |pdf, options| {
        ours_full(pdf, options).map(|(r, codes, counts, spent, beyond)| {
            let hashed = Hashed {
                hash: plates_hash(&r),
                width: r.width,
                height: r.height,
                names: names_of(&r),
            };
            (hashed, codes, counts, spent, beyond)
        })
    })
}

/// Свой рендер: растр `gsref` (при 16 битах — как сторона `pdfe` у `psdcmyk16`, со
/// свободными местами общего буфера), коды предупреждений и счёт ошибок gs 16 бит.
fn ours_spent(
    pdf: &[u8],
    options: &Options,
) -> Result<(gsref::Rendered, Vec<&'static str>, Counts), Error> {
    ours_full(pdf, options).map(|(r, codes, counts, _, _)| (r, codes, counts))
}

/// [`ours_spent`], работа рендера (счёт видов S1-50) и есть ли запись `pdf.by_standard`
/// сверх «первого события» Ц1 и сверх обеих записей Ц1.
#[allow(clippy::type_complexity)]
fn ours_full(
    pdf: &[u8],
    options: &Options,
) -> Result<
    (
        gsref::Rendered,
        Vec<&'static str>,
        Counts,
        ifpdf_render::Spent,
        (bool, bool),
    ),
    Error,
> {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let beyond = (
            by_standard_beyond_first(&r.warnings),
            by_standard_beyond_gray(&r.warnings),
        );
        let rendered = match options.bits {
            Bits::Eight => to_gsref(&r.plates),
            Bits::Sixteen => to_gsref_psd(&r.plates),
        };
        (rendered, codes, r.spent.compose_gs_differs, r.spent, beyond)
    })
}

/// Строки, ушедшие из «совпал» по виду S1-50 (бриф S1-50, «Наборы с эталонами gs»;
/// вариант по строке, [`common::KindRow`]): в файле — хеш gs; свой ≠ ему, счёт вида > 0,
/// рендер с видом в наборе = ему.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "ОП-calrgb-плашка",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "ОП-calrgb-плашка",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-nomask-CR-op",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-nomask-CR-op",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-own-CR-op",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-own-CR-op",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "16-М1-gray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Darken-0.25",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Darken-0.25",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Darken-0.7",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Darken-0.7",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Multiply-0.2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Multiply-0.2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Multiply-0.5",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Multiply-0.5",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Screen-0.3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Screen-0.3",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "G3",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "G3",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-C",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-C",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K50",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K50",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-X",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-X",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "ВК-page-gray-knockout",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "ВК-page-gray-knockout",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-0",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-0",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-1",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-1",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-2",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-2",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Из-isolated",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-mask-ключ",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-matte-gray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-matte-gray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Из-multiply",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-op-multiply",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-smask-decode",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-smask-тонкая",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-интерполяция",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-интерполяция",
        device: "tiffsep",
        dpi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Из-интерполяция",
        device: "tiffsep",
        dpi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Из-маска-состояния-ca",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-р-19",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-р-29",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-03",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-07",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-11",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-27",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "С1-spaces-nomask-IG-op",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-nomask-IG-op",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-noop-mul",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-noop-mul",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op-mul",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op-mul",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-noop",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-noop",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-op",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-op",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "Т-изобр-в-глифе",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Т-изобр-в-глифе-tk-false",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Ш-CMYK-в-группе-Gray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-CMYK-в-группе-Gray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-Gray-в-группе-Gray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-Gray-в-группе-Gray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-RGB-в-группе-Gray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-RGB-в-группе-Gray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-sRGB-в-группе-Gray",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-sRGB-в-группе-Gray",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
];

/// Причина строк `tiffsep` (вид Ц1): DeviceGray — лист, изображение, шейдинг, запасное.
const WHY8: &str = "DeviceGray (лист, изображение, шейдинг) — K = 1 − g без кривой и без \
     намерения (ISO 32000-2 §10.3.2 → §10.4.2.3; намерение — только для CIE, §8.6.5.8); gs — \
     кривая K по намерению: в 8 битах расходится при намерении не Relative и на отдельных \
     тонах при Relative";
/// Причина строк `psdcmyk16` (вид Ц1).
const WHY16: &str = "DeviceGray (лист, изображение, шейдинг) — K = 1 − g без кривой и без \
     намерения (ISO 32000-2 §10.3.2 → §10.4.2.3; намерение — только для CIE, §8.6.5.8); gs — \
     кривая K по намерению: в 16 битах расходится со светлого края и при намерении не \
     Relative";
/// Причина строк с группой `/CS /DeviceGray` (вид Ц1).
const WHY_GROUP: &str = "группа /CS /DeviceGray (страницы или формы): буфер в CMYK — K = 1 − b, \
     C = M = Y = 0 (ISO 32000-2 §11.7.2, §10.3.2 → §10.4.2.3), DeviceCMYK в группе — серое по \
     §10.4.2.3 (толкование 10 брифа S1-50); gs — связь sGrey → выход и выход → sGrey";
/// Причина строк с ICCBased, побайтно равным профилю серого набора (вид Ц1).
const WHY_ICC: &str = "ICCBased с байтами профиля серого набора — своим профилем (ISO 32000-2 \
     §8.6.5.5, §10.3.1), без Device-вида по байтам; gs — как DeviceGray (кривая K)";

/// S1-50 C8b: rows that leave "match" by kind `luminosity` (C8 §3, step 4.3 (i) of the part
/// brief): the non-separable modes by ISO 32000-2 §11.3.5.3 in real numbers; gs takes the
/// integer rule of `research/27` §5.3 and §16.4. Every resolution of the set (`dpi` 0).
const C8_ROWS: &[KindRow] = &[
    c8("§15-S112", "psdcmyk16"),
    c8("§15-S114", "psdcmyk16"),
    c8("§15-S116", "psdcmyk16"),
    c8("§15-S121", "psdcmyk16"),
    c8("§15-S124", "psdcmyk16"),
    c8("§15-S127", "psdcmyk16"),
    c8("§15-S130", "psdcmyk16"),
    c8("§15-S71", "psdcmyk16"),
    c8("§15-S71", "tiffsep"),
    c8("§15-S72", "psdcmyk16"),
    c8("§15-S73", "psdcmyk16"),
    c8("§15-S73", "tiffsep"),
    c8("§15-S75", "psdcmyk16"),
    c8("§15-S76", "psdcmyk16"),
    c8("§15-S79", "psdcmyk16"),
    c8("§15-S80", "psdcmyk16"),
    c8("§15-S81", "psdcmyk16"),
    c8("§15-S83", "psdcmyk16"),
    c8("§15-S84", "psdcmyk16"),
    c8("§15-S85", "psdcmyk16"),
    c8("§15-S85", "tiffsep"),
    c8("§15-S86", "psdcmyk16"),
    c8("ВГ-05", "psdcmyk16"),
    c8("ВГ-15", "psdcmyk16"),
    c8("Гр-01", "psdcmyk16"),
    c8("Гр-02", "psdcmyk16"),
    c8("Гр-11", "psdcmyk16"),
    c8("Гр-17", "psdcmyk16"),
    c8("Гр-17", "tiffsep"),
    c8("Гр-23", "psdcmyk16"),
    c8("Гр-р-03", "psdcmyk16"),
    c8("Гр-р-07", "psdcmyk16"),
    c8("Гр-р-08", "psdcmyk16"),
    c8("Гр-р-12", "psdcmyk16"),
    c8("Гр-р-12", "tiffsep"),
    c8("Гр-р-13", "psdcmyk16"),
    c8("Гр-р-14", "psdcmyk16"),
    c8("Из-luminosity", "psdcmyk16"),
    c8("Из-luminosity", "tiffsep"),
    c8("Из-оп-режим-cmyk-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-lab-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-rgb-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-cmyk-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-cmyk-Luminosity", "tiffsep"),
    c8("Из-оп-режим-изобр-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-rgb-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-плашка-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-плашка-icc-Luminosity", "tiffsep"),
    c8("Из-оп-режим-изобр-плашка-rgb-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-плашка-rgb-Luminosity", "tiffsep"),
    c8("Из-оп-режим-плашка-cmyk-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-плашка-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-плашка-lab-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-плашка-rgb-Luminosity", "psdcmyk16"),
    c8("Из-р-18", "psdcmyk16"),
    c8("Из-р-31", "psdcmyk16"),
    c8("Из-р-31", "tiffsep"),
    c8("Из-р-39", "psdcmyk16"),
    c8("О-luminosity", "psdcmyk16"),
    c8("О-luminosity", "tiffsep"),
    c8("ОП-15", "psdcmyk16"),
    c8("Р-11-0", "psdcmyk16"),
    c8("Р-11-0", "tiffsep"),
    c8("Р-12-0", "psdcmyk16"),
    c8("Р-12-0", "tiffsep"),
    c8("Р-13-0", "psdcmyk16"),
    c8("Р-14-0", "psdcmyk16"),
    c8("Р-14-1", "psdcmyk16"),
    c8("Р-sep-0-0", "psdcmyk16"),
    c8("Р-sep-1-0", "psdcmyk16"),
    c8("Р-sep-1-1", "psdcmyk16"),
    c8("Р-sep-2-0", "psdcmyk16"),
    c8("Р-sep-2-1", "psdcmyk16"),
    c8("Р-sep-3-0", "psdcmyk16"),
    c8("Р-sep-3-1", "psdcmyk16"),
    c8("С1-main-own-K-op-lum", "psdcmyk16"),
    c8("Ш-радиальный-M-luminosity-ca", "psdcmyk16"),
    c8("Ш-радиальный-M-luminosity-ca", "tiffsep"),
];

/// A [`C8_ROWS`] row.
const fn c8(case: &'static str, device: &'static str) -> KindRow {
    KindRow {
        case,
        device,
        dpi: 0,
        kind: ColorKind::Luminosity,
        also: &[],
        why: "non-separable modes by ISO 32000-2 §11.3.5.3 (Table 135) in real numbers, rounded \
              once; gs — integer arithmetic with weights 77/151/28 of 256 (`research/27` §5.3, \
              §16.4)",
    }
}

/// The work row in [`KIND_ROWS`] or [`C8_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.dpi)
        .or_else(|| kind_row(C8_ROWS, &job.case.name, job.device.name(), job.dpi))
        .or_else(|| C9_CASES.contains(&&*job.case.name).then_some(&C9_ROW))
}

/// S1-50 C9: cases whose page group colour space now acts without transparency in the
/// resources (ISO 32000-2 §11.4.7, Table 145) — every device and resolution leaves "match"
/// by kind `page_cs` ([`C9_ROW`]); the gs rule (`page_cs` in the set) gives the gs hash.
const C9_CASES: &[&str] = &[
    "V1",
    "V4",
    "V6a",
    "V6b",
    "V8",
    "V9",
    "V11a",
    "V11b",
    "V11c",
    "V13b",
    "V17",
    "V19",
    "P6-C",
    "P6-K",
    "З7-broken-alone",
    "З7-broken-then-sign",
];

/// The [`KindRow`] of every [`C9_CASES`] row (case and device are not read for it).
const C9_ROW: KindRow = KindRow {
    case: "C9_CASES",
    device: "any",
    dpi: 0,
    kind: ColorKind::PageCs,
    also: &[],
    why: "page group colour space without transparency in the resources: by the standard \
          the page is composed in it (S1-50 C9); gs uses it only with transparency",
};

/// Строки «совпал» с точным под-счётом Ц1 (бриф S1-50, «Наборы с эталонами gs»: счёт — по
/// событию цвета, не по пикселю; решение координатора 4 третьей остановки посадки 1):
/// значения события по стандарту и по кривой gs различны на глубине рендера, а пиксели
/// строки равны gs.
const GRAY_SAME: &[SameRow] = &[
    SameRow {
        case: "Из-интерполяция",
        device: "tiffsep",
        dpi: 72,
        why: "изображение DeviceGray 8 бит с /Interpolate: событие Ц1 — по значениям, которые \
              переводит рендер (отсчёты и промежуточные значения интерполяции); на 72 dpi \
              расходящиеся значения в видимые пиксели 8 бит не попали",
    },
    SameRow {
        case: "Из-р-20",
        device: "psdcmyk16",
        dpi: 72,
        why: "изображение DeviceGray 8 бит: счёт Ц1 — по таблице 2^bpc тонов (бриф S1-50, «Счёт \
              Ц1»), а 16 видимых отсчётов по кривой gs и по K = 1 − g равны",
    },
    SameRow {
        case: "ОП-15",
        device: "psdcmyk16",
        dpi: 72,
        why: "заливка `0.956863 g` с op под своим ExtGState: K по кривой gs и по 1 − g различны в \
              16 битах (светлый край), а после составления с фоном пиксели равны",
    },
];

/// Строка работы в [`GRAY_SAME`].
fn same_of(job: &Job<'_>) -> Option<&'static SameRow> {
    same_row(GRAY_SAME, &job.case.name, job.device.name(), job.dpi)
}

/// Рендер с видом строки в наборе: хеш.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    own_seen(&job.case.pdf, &with_kind(&job.options(), row))
        .map(|(r, ..)| r.hash)
        .map_err(|e| format!("рендер с видом: {e}"))
}

/// Проверка строки варианта против хеша gs `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, _, _, spent, _) =
        own_seen(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash, &spent, &kind_hash(job, row)?, file)
}

/// Порядок плашек эталона `psdcmyk16` — как у своего рендера (как в харнесе `r11`).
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

/// Пиксели, где хоть одна пластина отличается (`None` — разный состав пластин).
fn pixels_differ(a: &gsref::Rendered, b: &gsref::Rendered) -> Option<u64> {
    if (a.width, a.height) != (b.width, b.height) || a.plates.len() != b.plates.len() {
        return None;
    }
    let n = a.width as usize * a.height as usize;
    let mut differ = vec![false; n];
    for (p, q) in a.plates.iter().zip(&b.plates) {
        if p.name != q.name {
            return None;
        }
        let value = |s: &gsref::Samples, i: usize| match s {
            gsref::Samples::U8(v) => v.get(i).map(|&x| u32::from(x)),
            gsref::Samples::U16(v) => v.get(i).map(|&x| u32::from(x)),
        };
        for (i, d) in differ.iter_mut().enumerate() {
            if value(&p.ink, i) != value(&q.ink, i) {
                *d = true;
            }
        }
    }
    Some(differ.iter().filter(|&&d| d).count() as u64)
}

/// S1-50 C8b: rows equal to gs with a C8 count > 0 (the [`GRAY_SAME`] rule for C8): the
/// count is per blend point where ISO 32000-2 §11.3.5.3 and the gs integer rule differ
/// (`ifpdf_blend::Work::luminosity_differs`), and the composited device pixels are equal.
const C8_SAME: &[SameRow] = &[
    SameRow {
        case: "§15-S72",
        device: "tiffsep",
        dpi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Гр-р-14",
        device: "tiffsep",
        dpi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Гр-р-29",
        device: "psdcmyk16",
        dpi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "ВГ-05",
        device: "tiffsep",
        dpi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "ВГ-15",
        device: "tiffsep",
        dpi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Из-оп-режим-изобр-icc-Luminosity",
        device: "tiffsep",
        dpi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Из-оп-режим-изобр-rgb-Luminosity",
        device: "tiffsep",
        dpi: 0,
        why: C8_SAME_WHY,
    },
];

const C8_SAME_WHY: &str = "the blend results differ by the rounding of one rule against the \
     other; after compositing (alpha below 1, a group, a mask) the device pixels are equal";

/// The work row in [`C8_SAME`].
fn c8_same_of(job: &Job<'_>) -> Option<&'static SameRow> {
    same_row(C8_SAME, &job.case.name, job.device.name(), job.dpi)
}

/// A [`C8_SAME`] row: C8 count > 0 with its record, no other S1-50 count; the hash goes
/// to the "match" comparison.
fn c8_same_result(job: &Job<'_>) -> Result<(String, String), String> {
    kind_same_result(job, ColorKind::Luminosity)
}

/// A row "match" with a count of `kind` ([`C8_SAME`]): the count > 0 with its
/// record, no other S1-50 count; the hash goes to the "match" comparison.
fn kind_same_result(job: &Job<'_>, kind: ColorKind) -> Result<(String, String), String> {
    let (r, codes, _, mut spent, _) =
        ours_full(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    let c8 = std::mem::take(&mut spent.color_gs_differs[kind.index()]);
    if c8 == 0 {
        return Err(format!("row of {} without its count", kind.name()));
    }
    if let Some(e) = kinds_on_match(&spent) {
        return Err(e);
    }
    if !codes.contains(&ifpdf_color::BY_STANDARD) {
        return Err(format!(
            "{} count {c8} without pdf.by_standard",
            kind.name()
        ));
    }
    Ok((plates_hash(&r), format!("{}x{}", r.width, r.height)))
}

fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    if c8_same_of(job).is_some() {
        return c8_same_result(job);
    }
    let result = own_seen(&job.case.pdf, &job.options());
    if let (Expect::StandardBy(kind, _), Ok((_, _, counts, _, _))) = (job.expect(), &result)
        && counts[kind] == 0
    {
        return Err(format!("по стандарту О{} без счёта: {counts:?}", kind + 1));
    }
    // «Совпал» — без счёта видов S1-50, кроме «первого события» Ц1 (бриф S1-50).
    let same = BY_STANDARD_SAME
        .iter()
        .any(|(name, _)| job.case.name == *name)
        || (job.psd()
            && BY_STANDARD_SAME16
                .iter()
                .any(|(name, _)| job.case.name == *name));
    // У строки [`GRAY_SAME`] точный под-счёт Ц1 обязателен, запись его законна.
    let gray_same = same_of(job).is_some();
    // Строка «совпал» с записью ([`BY_STANDARD_SAME`], [`BY_STANDARD_SAME16`]) — без
    // точного под-счёта Ц1, кроме строк [`GRAY_SAME`].
    if let (Expect::Match | Expect::Within(..), Ok((_, _, _, spent, _)), None, true, false) =
        (job.expect(), &result, kind_of(job), same, gray_same)
        && spent.color.gray_exact > 0
    {
        return Err(format!(
            "строка BY_STANDARD_SAME, а точный счёт Ц1 {}",
            spent.color.gray_exact
        ));
    }
    if let (Expect::Match | Expect::Within(..), Ok((_, _, _, spent, _)), None, false) =
        (job.expect(), &result, kind_of(job), same)
        && let Some(e) = if gray_same {
            kinds_on_same(spent)
        } else {
            kinds_on_match(spent)
        }
    {
        return Err(e);
    }
    let result = result.map(|(r, codes, _, _, (beyond_first, beyond_gray))| {
        // Запись «первого события» Ц1 на строке «совпал» законна (бриф S1-50).
        let beyond = if gray_same { beyond_gray } else { beyond_first };
        let codes = if (beyond && kind_of(job).is_none()) || job.expect() != Expect::Match {
            codes
        } else {
            codes
                .into_iter()
                .filter(|c| *c != ifpdf_color::BY_STANDARD)
                .collect()
        };
        (r, codes)
    });
    match (job.expect(), result) {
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
        (
            Expect::StandardAs(_) | Expect::StandardBy(..) | Expect::StandardRec(_),
            Ok((r, codes)),
        ) => {
            if codes.contains(&ifpdf_color::BY_STANDARD) {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!("по стандарту без pdf.by_standard: {codes:?}"))
            }
        }
        (Expect::Match | Expect::Within(..), Ok((_, codes)))
            if codes.contains(&ifpdf_color::BY_STANDARD)
                && !BY_STANDARD_SAME
                    .iter()
                    .any(|(name, _)| job.case.name == *name)
                && !(job.psd()
                    && BY_STANDARD_SAME16
                        .iter()
                        .any(|(name, _)| job.case.name == *name)) =>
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

/// Случаи «совпал», у которых запись `pdf.by_standard` всё же есть, и почему (ревью
/// диффа шагов 5а и 5б, п. 6: у остальных «совпал» записи быть не должно).
const BY_STANDARD_SAME: &[(&str, &str)] = &[
    (
        "Из-р-22",
        "Р3 S1-40: изображение с op под маской состояния при плашках — запись \
         image_state_mask_op (gs теряет op; запись — по объекту), а на этом входе выход по \
         стандарту совпал с gs",
    ),
    (
        "С1-nospot-own-K-op-lum",
        "Р2 S1-40: изображение K с op, своей /SMask и Luminosity без плашек — запись \
         image_smask_op_mode (режим gs не применяет режим), а выход по стандарту совпал с gs",
    ),
    (
        "С1-main-own-K-op-lum",
        "Р2 S1-40: изображение K с op, своей /SMask и Luminosity над плашками — запись \
         image_smask_op_mode (режим gs не применяет режим), а на 8 битах выход по стандарту \
         совпал с gs (на 16 битах — нет)",
    ),
    (
        "З7-highlight-hidden",
        "запись S1-21: выключенный слой /OC прячет аннотацию по стандарту (§8.11.3.3), а она \
         скрыта и флагом — выход как у gs (строка очереди S1-21)",
    ),
    (
        "Из-оп-режим-плашка-icc-Luminosity",
        "М4 при плашках, неразделимый режим: путь стандарта (временная группа) расходится с \
         путём gs только округлением; на этом входе оно совпало (у Lab и изображений — нет)",
    ),
    (
        "Из-оп-режим-плашка-rgb-Luminosity",
        "то же, что у Из-оп-режим-плашка-icc-Luminosity",
    ),
    (
        "21-О9-tk-07",
        "О9 считается площадью пути (оценка сверху); на 8 битах на этом входе вложенная \
         группа глифа даёт то же, что прямое нанесение",
    ),
    (
        "О-глиф-текст-d0-1-op",
        "О9 считается площадью пути (оценка сверху); при ca 1 над непрозрачным фоном \
         вложенная группа глифа даёт то же, что прямое нанесение",
    ),
    (
        "Т-t3-признак-d0-op",
        "О9 считается площадью пути (оценка сверху); при ca 1 над непрозрачным фоном \
         вложенная группа глифа даёт то же, что прямое нанесение",
    ),
    (
        "21-О10-op-OP-false",
        "О10 считается площадью обводки (оценка сверху); на 8 битах на этом входе \
         оверпринт по op дал те же пластины",
    ),
    (
        "Ш-узор-B-ca",
        "S1-85 R2: the shading fill part of the implicit group keeps the record of its single \
         pattern object (SHADING_PATTERN_GROUP: at 150 dpi and above the shading paints outside \
         the gs §18.5 frame); on this input those pixels leave the plates equal to gs",
    ),
];

/// То же на `psdcmyk16` (бриф S1-30, Р4 «Счёт», A5): запись ошибки gs О1–О13 есть,
/// а пластины совпали с gs.
const BY_STANDARD_SAME16: &[(&str, &str)] = &[
    (
        "Из-оп-режим-плашка-lab-Luminosity",
        "М4 при плашках, Luminosity (как Из-оп-режим-плашка-icc-Luminosity на 8 битах): путь \
         стандарта и путь gs на 16 битах расходятся только округлением; на этом входе оно \
         совпало",
    ),
    (
        "Из-оп-режим-изобр-плашка-icc-Luminosity",
        "то же, что у Из-оп-режим-плашка-lab-Luminosity",
    ),
    (
        "Из-оп-режим-изобр-плашка-rgb-Luminosity",
        "то же, что у Из-оп-режим-плашка-lab-Luminosity",
    ),
    (
        "М-02",
        "запись S1-20 (вход на границе /Bounds функции типа 3): на 16 битах отсчёт маски \
         попал на границу, а пластины совпали с gs — подфункции слева и справа дают там \
         одно значение",
    ),
    ("М-17", "то же, что у М-02"),
    ("М-36", "то же, что у М-02"),
    (
        "16-после-маска-normal",
        "О6: после маски a_g выбивающей группы копится (счёт > 0), но до пластин отличие \
         не доходит — выход совпал с gs",
    ),
    (
        "SL-О13-равен-gs",
        "счёт О13 — оценка сверху (по β, решение 4 по остановке посадки 1 S1-49): β по ISO и по \
         §16.4 различаются в каждом пикселе, но при ca 0.01 итог тот же — выход совпал с gs",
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
            panic!("строка transparency.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{device}\t{dpi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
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
    // Р1–Р5 (ревью диффа шага 6, Ж1): свой рендер рамки группы шейдинга — по файлу хешей.
    let mut errors = errors;
    errors.extend(frame_errors());
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "синтетика прозрачности: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика прозрачности: {total} из {total} по файлу");
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    // Отбор по началу имени для отладки (`PDFE_A3_ONLY=Из-`): без сверки с файлом.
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
        }
    }
    let jobs = jobs(&cases);
    let cache = cache();
    let inputs = Temp::new("transparency-inputs");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let reference = |name: &str, pdf: &[u8], job: &Job<'_>| {
        let input = input(&inputs.0, name, pdf);
        let found = common::shared::reference(&cache, &input, &job.recipe(), &GS);
        // Плашки `psdcmyk16` — в порядке своего рендера страницы.
        found.map(|(r, complaint)| {
            if job.psd() {
                let own = own_seen(&job.case.pdf, &job.options())
                    .map(|(o, ..)| o.names)
                    .unwrap_or_default();
                (in_order_of(&r, &own), complaint)
            } else {
                (r, complaint)
            }
        })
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
            // A case by standard whose page gs refuses with a complaint (brief S1-73-P3,
            // t5_mid: gs ends with an error): no gs reference of the page; the twin is
            // still compared below.
            Err(gsref::RefError::NoReference {
                complaint: true, ..
            }) if job.case.complaint && matches!(job.expect(), Expect::StandardAs(_)) => None,
            Err(e) => {
                errors.push(format!("нет эталона gs: {e:?}"));
                None
            }
        };
        if let (true, Some((_, hash))) = (job.gs_mode(), &gs) {
            let mut options = job.options();
            common::gs_rules(&mut options, true);
            match ours(&job.case.pdf, &options) {
                Ok((r, _)) if plates_hash(&r) == *hash => {}
                Ok(_) => errors.push("режим gs ≠ gs".into()),
                Err(e) => errors.push(format!("режим gs: {e}")),
            }
        }
        // Р11: свой ≠ gs, отличных пикселей не больше счёта вида (режим gs и счёт > 0 —
        // выше и в `own_result`).
        if let (Expect::StandardBy(kind, why), Some((reference, hash)), Ok((own_hash, _))) =
            (job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту О{} ({why}), а свой совпал с gs: строка устарела",
                    kind + 1
                ));
            }
            match ours_spent(&job.case.pdf, &job.options()) {
                Ok((side, _, counts)) => match pixels_differ(&side, reference) {
                    Some(n) if n <= counts[kind] => {}
                    other => errors.push(format!(
                        "по стандарту О{}: отличных пикселей {other:?}, счёт {counts:?}",
                        kind + 1
                    )),
                },
                Err(e) => errors.push(format!("рендер: {e}")),
            }
        }
        // Р7 S1-40: свой ≠ gs (режим gs = gs — выше, запись — в `own_result`).
        if let (Expect::StandardRec(code), Some((_, hash)), Ok((own_hash, _))) =
            (job.expect(), &gs, &own)
            && own_hash == hash
        {
            errors.push(format!(
                "по стандарту записью {code}, а свой совпал с gs: строка устарела"
            ));
        }
        // Допуск: свой ≠ gs, отличие отсчёта не больше заданного.
        if let (Expect::Within(most, why), Some((reference, hash)), Ok((own_hash, _))) =
            (job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "с допуском ({why}), а свой совпал с gs: строка устарела"
                ));
            }
            match ours(&job.case.pdf, &job.options()) {
                Ok((side, _)) => match max_differ(&side, reference) {
                    Some(d) if d <= most => {}
                    other => errors.push(format!("с допуском {most}: отличие {other:?}")),
                },
                Err(e) => errors.push(format!("рендер: {e}")),
            }
        }
        if let (Expect::StandardAs(clause), Ok((own_hash, _))) = (job.expect(), &own) {
            if let Some((_, hash)) = &gs
                && own_hash == hash
            {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match job.twin() {
                Some(twin) => match reference(&format!("{}-двойник", job.case.name), twin, job)
                {
                    Ok((r, _)) => {
                        let twin_hash = plates_hash(&r);
                        // Строка варианта (бриф S1-50): с двойником gs сверяется рендер с
                        // видом в наборе.
                        let own_hash = match kind_of(job).map(|row| kind_hash(job, row)) {
                            Some(Ok(hash)) => hash,
                            Some(Err(e)) => e,
                            None => own_hash.clone(),
                        };
                        if own_hash != twin_hash {
                            errors.push(format!(
                                "по стандарту ({clause}): свой {own_hash} ≠ gs двойника {twin_hash}"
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
                kind_hash(job, row).map(|hash| (hash, String::new()))
            }
            None => own.clone(),
        };
        let line_value = if job.expect() == Expect::Match {
            match &gs {
                Some((reference, hash)) => {
                    match &compared {
                        Ok((own_hash, _)) if own_hash == hash => {}
                        Ok(_) => {
                            let side = ours(&job.case.pdf, &options).ok();
                            let diff = side.map_or(String::new(), |(side, _)| {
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
                                format!("{:?}; {}", results.verdict(), units.join(", "))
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
            // Строка варианта (бриф S1-50): в файле — хеш по правилу gs вида (рендер с видом
            // в наборе), не свой.
            match (&own, kind.map(|_| &compared)) {
                (Ok((_, size)), Some(Ok((hash, _)))) => Some((hash.clone(), size.clone())),
                (Ok(_), Some(Err(e))) | (Err(e), _) => {
                    errors.push(e.clone());
                    None
                }
                (Ok(value), None) => Some(value.clone()),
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
            "# Синтетика прозрачности S1-20 (бриф A3): имя\tустройство\tdpi\tsha256 входа\t\
             размер\tхеш пластин или ожидание. Пересчёт — только из эталонов gs.\n",
        );
        for (line, _) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("transparency.tsv пересчитан");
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
        "синтетика прозрачности с gs{kept}: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("синтетика прозрачности с gs: {total} из {total}");
}

/// Сцены §15 при 72 dpi без gs: пиксель отсчёта рендера равен значению gs из замера
/// шага 0 (`scenes.tsv`, столбец 4: gs 10.08.0, рецепт `gsref` `tiffsep`). PDF сцены
/// строится этим тестом, а не `scene.py`, — эквивалентный по содержимому (байты красок
/// — b/255, как у `scene.py`).
///
/// S1-50 C8b: a scene with a C8 count > 0 equals gs with kind `luminosity` in the set, and
/// its own render equals the ISO 32000-2 §11.3.5.3 oracle ([`iso_scene`]); a scene the
/// oracle covers where the oracle and gs differ must have a C8 count.
#[test]
fn scenes_match_measured() {
    let mut bad = Vec::new();
    let (mut n, mut counted) = (0, 0);
    for (id, text, want) in measured() {
        n += 1;
        let pdf = scene::pdf(&scene::parse(&text));
        let options = common::gs_options(72);
        let (got, c8) = match ours_full(&pdf, &options) {
            Ok((r, _, _, spent, _)) => (
                sample(&r),
                spent.color_gs_differs[ColorKind::Luminosity.index()],
            ),
            Err(e) => {
                bad.push(format!("{id} {text}: {e}"));
                continue;
            }
        };
        // Плашки, которых на странице одной сцены нет (у замера страница общая на много
        // сцен, `scene.py`), не сравниваются.
        let same = |got: &[u8]| {
            want.iter()
                .enumerate()
                .all(|(i, w)| got.get(i).is_none_or(|g| g == w))
        };
        let iso = iso_scene(&text);
        if c8 == 0 {
            if !same(&got) {
                bad.push(format!("{id} {text}: gs {want:?}, свой {got:?}"));
            }
            if let Some((iso, tol)) = &iso
                && !iso_near(&want, iso, *tol)
            {
                bad.push(format!(
                    "{id} {text}: ISO {iso:?} ≠ gs {want:?} without a C8 count"
                ));
            }
            continue;
        }
        counted += 1;
        let mut with = options.clone();
        with.color_gs = with.color_gs.with(ColorKind::Luminosity);
        match ours(&pdf, &with) {
            Ok((r, _)) if same(&sample(&r)) => {}
            Ok((r, _)) => bad.push(format!(
                "{id} {text}: with luminosity {:?} ≠ gs {want:?}",
                sample(&r)
            )),
            Err(e) => bad.push(format!("{id} {text}: with luminosity: {e}")),
        }
        match &iso {
            Some((iso, tol)) if iso_near(&got, iso, *tol) => {}
            Some((iso, _)) => bad.push(format!("{id} {text}: own {got:?}, ISO {iso:?}")),
            None => bad.push(format!("{id} {text}: C8 count {c8} without an ISO oracle")),
        }
    }
    assert!(counted > 0, "no scene with a C8 count");
    assert!(bad.is_empty(), "{} из {n}:\n{}", bad.len(), bad.join("\n"));
}

/// S1-50 C8b: ISO 32000-2 §11.3.5.3 in `f64` — own writing of Lum, SetLum, ClipColor, Sat,
/// SetSat and Table 135 by the standard's text (as `ifpdf-blend/tests/nonsep_iso.rs`).
fn iso_lum(c: [f64; 3]) -> f64 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn iso_clip_color(c: [f64; 3]) -> [f64; 3] {
    let l = iso_lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut c = c;
    if n < 0.0 {
        c = c.map(|v| l + (v - l) * l / (l - n));
    }
    if x > 1.0 {
        c = c.map(|v| l + (v - l) * (1.0 - l) / (x - l));
    }
    c
}

fn iso_set_lum(c: [f64; 3], l: f64) -> [f64; 3] {
    let d = l - iso_lum(c);
    iso_clip_color(c.map(|v| v + d))
}

fn iso_sat(c: [f64; 3]) -> f64 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn iso_set_sat(c: [f64; 3], s: f64) -> [f64; 3] {
    let mut i = [0usize, 1, 2];
    i.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let (min, mid, max) = (i[0], i[1], i[2]);
    let mut out = [0.0; 3];
    if c[max] > c[min] {
        out[mid] = (c[mid] - c[min]) * s / (c[max] - c[min]);
        out[max] = s;
    }
    out
}

/// Table 135: `B(Cb, Cs)` of a non-separable mode; `None` for any other mode.
fn iso_table135(mode: &str, cb: [f64; 3], cs: [f64; 3]) -> Option<[f64; 3]> {
    Some(match mode {
        "Hue" => iso_set_lum(iso_set_sat(cs, iso_sat(cb)), iso_lum(cb)),
        "Saturation" => iso_set_lum(iso_set_sat(cb, iso_sat(cs)), iso_lum(cb)),
        "Color" => iso_set_lum(cs, iso_lum(cb)),
        "Luminosity" => iso_set_lum(cb, iso_lum(cs)),
        _ => return None,
    })
}

/// The ISO expectation of a scene `f(P); f(Q, [ca α,] Mode)` with P, Q DeviceCMYK and a
/// non-separable mode (§11.3.5.3: C, M, Y blend as the complementary R, G, B; K of Cb for
/// Hue, Saturation, Color, of Cs for Luminosity), composited over the opaque backdrop by
/// §11.3.6 with αb = 1: `Cr = (1 − α)·Cb + α·B(Cb, Cs)`. The bytes of the inks are those of
/// the scene model (`ifpdf_blend::scene`). Tolerance: ½ for α = 1 (one rounding); 1 for
/// α < 1, where the alpha and the compositing are the gs integer rules outside C8
/// (`research/27` §3.1, §3.2).
fn iso_scene(text: &str) -> Option<(Vec<f64>, f64)> {
    use ifpdf_blend::scene::{ColorKind as Ink, Item};
    let sc = ifpdf_blend::scene::parse(text).ok()?;
    if sc.page.is_some() {
        return None;
    }
    let [Item::Fill(b, pb), Item::Fill(s, ps)] = sc.items.as_slice() else {
        return None;
    };
    if b.kind != Ink::Cmyk || s.kind != Ink::Cmyk || pb.mode.is_some() || pb.ca.is_some() {
        return None;
    }
    if pb.op || ps.op || pb.ais || ps.ais || pb.out || ps.out {
        return None;
    }
    let mode = ps.mode.as_ref()?.0.as_str();
    let unit = |c: &[u8]| -> [f64; 4] { [0, 1, 2, 3].map(|i| f64::from(c[i]) / 255.0) };
    let (cb, cs) = (unit(&b.v), unit(&s.v));
    let rgb = |c: [f64; 4]| [1.0 - c[0], 1.0 - c[1], 1.0 - c[2]];
    let blend = iso_table135(mode, rgb(cb), rgb(cs))?;
    let k = if mode == "Luminosity" { cs[3] } else { cb[3] };
    let mixed = [1.0 - blend[0], 1.0 - blend[1], 1.0 - blend[2], k];
    let alpha = ps.ca.map_or(1.0, f64::from);
    let out = (0..4)
        .map(|i| 255.0 * ((1.0 - alpha) * cb[i] + alpha * mixed[i]))
        .collect();
    Some((out, if alpha < 1.0 { 1.0 } else { 0.5 }))
}

/// Process channels of `got` within `tol` of the ISO values.
fn iso_near(got: &[u8], iso: &[f64], tol: f64) -> bool {
    iso.iter()
        .zip(got)
        .all(|(w, g)| (f64::from(*g) - w).abs() <= tol + 1e-9)
}

/// Пластины в пикселе отсчёта: C, M, Y, K, плашки.
fn sample(r: &gsref::Rendered) -> Vec<u8> {
    let (x, y) = scene::SAMPLE;
    r.plates
        .iter()
        .map(|p| match &p.ink {
            gsref::Samples::U8(v) => v[y * r.width as usize + x],
            gsref::Samples::U16(v) => (v[y * r.width as usize + x] >> 8) as u8,
        })
        .collect()
}

/// Строки замера: id, сцена, значения gs.
fn measured() -> Vec<(String, String, Vec<u8>)> {
    SCENES
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let cols: Vec<&str> = l.split('\t').collect();
            let want = cols[3].split(' ').map(|v| v.parse().unwrap()).collect();
            (cols[0].to_string(), cols[1].to_string(), want)
        })
        .collect()
}

fn softlight(text: &str) -> bool {
    text.contains("SoftLight")
}

/// SoftLight (бриф S1-49, посадка 1): 8 бит — gs (целая арифметика §5.1, «совпал»); 16 бит —
/// ISO 32000-1 §11.3.5 там, где правило gs §16.4 иначе (ошибка gs О13, «по стандарту»).
const SOFTLIGHT16: &str = "SoftLight 16 бит по ISO 32000-1 §11.3.5, gs — §16.4";

/// Сцены §15 с SoftLight, где на 16 битах формулы gs и ISO дают одно (О13 = 0): краска 0 или
/// 100 % (S61), плашка ½ над ½ (S105). Модель — `ifpdf-blend/tests/model16.rs`.
const SOFTLIGHT16_SAME: [&str; 2] = ["S61", "S105"];

/// Новые сцены SoftLight (бриф S1-49, A1; те же записи — `ifpdf-blend/tests/model16.rs`,
/// `SOFTLIGHT_NEW`) и их ожидание на 16 битах: группа изолированная (SoftLight группы и внутри),
/// выбивающая неизолированная и изолированная, плашка с процессными, `ca 0.5` группы.
const SOFTLIGHT_NEW: [(&str, bool); 6] = [
    ("f(X); g[f(Z); I SoftLight]", true),
    ("f(X); g[f(K½); f(Z, SoftLight); I]", true),
    ("f(X); g[f(Z, ca 0.6); f(M, SoftLight); ¬I K]", true),
    // В изолированной выбивающей группе фон каждого объекта прозрачен: смешения нет.
    ("f(X); g[f(Z, ca 0.6); f(M, ca 0.5, SoftLight); I K]", false),
    (
        "f(n[51 102 153 25 128 0]); f(n[230 60 90 30 204 0], SoftLight)",
        true,
    ),
    ("f(X); g[f(Z); I ca 0.5 SoftLight]", true),
];

/// Пары C фона и источника (числа в PDF, DeviceCMYK), где правило gs §16.4 и ISO расходятся
/// (`measurements.md` §8.6, пары (849, 19), (40000, 50000), (1000, 60000) в аддитивных; две
/// первые цепочкой цвета недостижимы — взяты ближайшие (848, 18) и (39999, 50000)).
const PAIRS_O13: [(&str, &str); 3] = [
    ("0.98705", "0.99972"),
    ("0.38966", "0.23704"),
    ("0.98473", "0.08445"),
];

/// Пары, где правило gs §16.4 и ISO дают одно (обе ветки s), — счёт О13 0.
const PAIRS_SAME: [(&str, &str); 3] = [("0.13", "0.15"), ("0.08", "0.39"), ("0.10", "0.60")];

/// Страница 10k × 10 pt: в полосе k — фон C = `pairs[k].0`, поверх — C = `pairs[k].1` в
/// режиме SoftLight (`source`), иначе только фон или только источник (Normal).
fn softlight_pairs_pdf(pairs: &[(&str, &str)], background: bool, source: bool) -> Vec<u8> {
    let mut content = String::new();
    for (k, (b, s)) in pairs.iter().enumerate() {
        let x = 10 * k;
        if background {
            content.push_str(&format!("q {b} 0 0 0 k {x} 0 10 10 re f Q\n"));
        }
        if source {
            let gs = if background { "/SL gs " } else { "" };
            content.push_str(&format!("q {gs}{s} 0 0 0 k {x} 0 10 10 re f Q\n"));
        }
    }
    let mut pdf = Pdf::new(&format!("0 0 {} 10", 10 * pairs.len()), &content);
    pdf.resources = "/ExtGState << /SL << /BM /SoftLight >> >>".into();
    pdf.bytes()
}

/// SoftLight `ca 0.01` поверх плоского фона во всю страницу 10 × 20 pt (ревью диффа посадки 1
/// S1-49, М1; сцена ревьюера `s149r_o13_equal`): на 16 битах β по ISO и по §16.4 различаются в
/// каждом пикселе (счёт О13 > 0, запись `pdf.by_standard`), а при такой альфе итог тот же —
/// выход побайтно равен gs ([`BY_STANDARD_SAME16`]).
fn softlight_small_alpha_pdf() -> Vec<u8> {
    let mut pdf = Pdf::new(
        "0 0 10 20",
        "0.5 0.5 0.5 0.5 k 0 0 10 20 re f q /SL gs 0.3 0.3 0.3 0.3 k 0 0 10 20 re f Q",
    );
    pdf.resources = "/ExtGState << /SL << /BM /SoftLight /ca 0.01 >> >>".into();
    pdf.bytes()
}

/// Семейство SL (бриф S1-49, посадка 1): новые сцены и полосы пар.
fn family_softlight() -> Vec<Case> {
    let mut cases: Vec<Case> = SOFTLIGHT_NEW
        .iter()
        .enumerate()
        .map(|(i, (text, differs))| {
            let c = case(format!("SL-{}", i + 1), &scene::parse(text));
            if *differs {
                c.on_psd(Expect::StandardBy(12, SOFTLIGHT16))
            } else {
                c
            }
        })
        .collect();
    cases.push(
        case_pdf("SL-пары-О13", softlight_pairs_pdf(&PAIRS_O13, true, true))
            .on_psd(Expect::StandardBy(12, SOFTLIGHT16)),
    );
    cases.push(case_pdf(
        "SL-пары-равны",
        softlight_pairs_pdf(&PAIRS_SAME, true, true),
    ));
    cases.push(case_pdf("SL-О13-равен-gs", softlight_small_alpha_pdf()));
    cases
}

/// C (краска 16 бит) в середине полосы k страницы [`softlight_pairs_pdf`] при 72 dpi.
fn c_in_strip(r: &gsref::Rendered, k: usize) -> i64 {
    let (x, y) = (10 * k + 5, 5);
    match &r.plates[0].ink {
        gsref::Samples::U16(v) => i64::from(v[y * r.width as usize + x]),
        gsref::Samples::U8(_) => panic!("ждали 16 бит"),
    }
}

/// B(b, s) ISO 32000-1 §11.3.5, табл. 136 — 65535·B для аддитивных 16 бит.
fn iso_softlight(b: i64, s: i64) -> f64 {
    let (b, s) = (b as f64 / 65535.0, s as f64 / 65535.0);
    let d = if b <= 0.25 {
        ((16.0 * b - 12.0) * b + 4.0) * b
    } else {
        b.sqrt()
    };
    let v = if s <= 0.5 {
        b - (1.0 - 2.0 * s) * b * (1.0 - b)
    } else {
        b + (2.0 * s - 1.0) * (d - b)
    };
    65535.0 * v
}

/// Правило gs (`research/27` §16.4) для аддитивных 16 бит; T(i) = round(255·(D(i/255) −
/// i/255)) — формулой ISO.
fn gs_softlight(b: i64, s: i64) -> i64 {
    let e = |x: i64| x + (x >> 15);
    if s < 32768 {
        b - (((65535 - 2 * s) * e(b - ((b * e(b)) >> 16)) + 32768) >> 16)
    } else {
        let x = (b >> 8) as f64 / 255.0;
        let d = if x <= 0.25 {
            ((16.0 * x - 12.0) * x + 4.0) * x
        } else {
            x.sqrt()
        };
        let t = (255.0 * (d - x)).round() as i64;
        b + (((2 * s - 65535) * 257 * t + 32768) >> 16)
    }
}

/// Запись О13 (бриф S1-49, A1): 16 бит, полосы пар — свой рендер = ⌊65535·B_ISO + ½⌋ от
/// значений, которые получило смешение (фон и источник — отдельными страницами), режим gs =
/// правило §16.4; у пар [`PAIRS_O13`] они разные, счёт О13 > 0 и запись `pdf.by_standard`,
/// у [`PAIRS_SAME`] — одно, счёт 0 и записи нет.
#[test]
fn softlight_o13_pixels() {
    let mut o = common::gs_options(72);
    o.bits = Bits::Sixteen;
    let mut gs = o.clone();
    common::gs_rules(&mut gs, true);
    for (pairs, differs) in [(&PAIRS_O13, true), (&PAIRS_SAME, false)] {
        let only = |background, source| {
            let pdf = softlight_pairs_pdf(pairs, background, source);
            ours(&pdf, &o).expect("рендер").0
        };
        let (bg, src) = (only(true, false), only(false, true));
        let pdf = softlight_pairs_pdf(pairs, true, true);
        let (own, codes, counts) = ours_spent(&pdf, &o).expect("рендер");
        let (gs_side, _, gs_counts) = ours_spent(&pdf, &gs).expect("режим gs");
        assert_eq!(gs_counts, [0; ifpdf_blend::GS_ERRORS]);
        for k in 0..pairs.len() {
            let (b, s) = (65535 - c_in_strip(&bg, k), 65535 - c_in_strip(&src, k));
            let iso = iso_softlight(b, s);
            let (got, got_gs) = (65535 - c_in_strip(&own, k), 65535 - c_in_strip(&gs_side, k));
            assert_eq!(got, (iso + 0.5).floor() as i64, "полоса {k}: b {b}, s {s}");
            assert_eq!(
                got_gs,
                gs_softlight(b, s),
                "режим gs, полоса {k}: b {b}, s {s}"
            );
            assert_eq!(
                got != got_gs,
                differs,
                "полоса {k}: b {b}, s {s}, ISO {iso}"
            );
            if differs {
                assert!((got_gs as f64 - iso).abs() > 0.5, "полоса {k}: ISO {iso}");
            }
        }
        assert_eq!(counts[12] > 0, differs, "счёт {counts:?}");
        assert_eq!(counts.iter().take(12).sum::<u64>(), 0, "счёт {counts:?}");
        assert_eq!(
            codes.contains(&ifpdf_color::BY_STANDARD),
            differs,
            "{codes:?}"
        );
        // Откат `softlight16_iso`: правило §16.4 и в работе — выход режима gs, счёта нет.
        let mut rolled = o.clone();
        rolled.rollback.softlight16_iso = true;
        let (back, _, back_counts) = ours_spent(&pdf, &rolled).expect("откат");
        assert_eq!(plates_hash(&back), plates_hash(&gs_side));
        assert_eq!(back_counts, [0; ifpdf_blend::GS_ERRORS]);
    }
}

// ---------------------------------------------------------------- случаи

/// t5 (brief S1-73-P3, D1 and D2; scenes in `transparency/t5.rs`): `TK` set by `gs` inside a
/// text object is ignored (ISO 32000-2 §9.3.8), gs applies it at once. t5_def and t5_out match
/// gs. t5_in and t5_after render as t5_def, gs mode as gs. t5_mid renders as t5_def; gs leaves
/// the page blank with a complaint, which gs mode does not repeat.
fn tk_in_text() -> Vec<Case> {
    let def = t5::scene("t5_def");
    vec![
        case_pdf("t5_def", def.clone()),
        case_pdf("t5_out", t5::scene("t5_out")),
        case_pdf("t5_in", t5::scene("t5_in"))
            .standard_as_pdf("§9.3.8", def.clone())
            .gs_mode_as_gs(),
        case_pdf("t5_after", t5::scene("t5_after"))
            .standard_as_pdf("§9.3.8", def.clone())
            .gs_mode_as_gs(),
        case_pdf("t5_mid", t5::scene("t5_mid"))
            .standard_as_pdf("§9.3.8", def)
            .complaint(),
    ]
}

fn all() -> Vec<Case> {
    let mut cases = Vec::new();
    cases.extend(section15());
    cases.extend(enabling());
    cases.extend(page_groups());
    cases.extend(luminosity());
    cases.extend(family_modes());
    cases.extend(family_groups());
    cases.extend(family_masks());
    cases.extend(family_overprint());
    cases.extend(family_temp());
    cases.extend(fixed());
    cases.extend(family_softlight());
    cases.extend(review());
    cases.extend(standard());
    cases.extend(images());
    cases.extend(family_images());
    cases.extend(case1());
    cases.extend(case3());
    cases.extend(texts());
    cases.extend(strokes());
    cases.extend(text_strokes());
    cases.extend(shadings());
    cases.extend(mask_shadings());
    cases.extend(pattern_b_parts());
    cases.extend(gs_pattern_op());
    cases.extend(gs_pattern_cut());
    cases.extend(gs_double_paint());
    cases.extend(sixteen());
    cases.extend(section21());
    cases.extend(tk_in_text());
    for case in &mut cases {
        if let Some((_, kind, why)) = PSD_BY.iter().find(|(name, ..)| case.name == *name) {
            case.psd = Some(Expect::StandardBy(*kind, why));
        }
        if let Some((_, most, why)) = PSD_WITHIN.iter().find(|(name, ..)| case.name == *name) {
            case.psd = Some(Expect::Within(*most, why));
        }
    }
    cases
}

/// Ошибки gs О8–О11 (`research/27` §21.2, §21.7; бриф S1-30, решения по итогу
/// описателя): двойник — та же сцена, где gs поступает по стандарту.
/// - О8: группа `TK` текста с `op` — двойник: явная неизолированная выбивающая группа с
///   тем же текстом при `TK` false (gs составляет её Normal, копией).
/// - О9: глиф Type 3 без кэша (`c`, `d0`) с `op` — двойник: тот же квадрат глифом с кэшем
///   (`a`, `d1`); при `TK` true — ещё и в явной выбивающей группе (как О8).
/// - О10: обводка текста в группе `TK` при `op` ≠ `OP` — двойник: явная выбивающая
///   группа с текстом при `TK` false (без группы `TK` оверпринт обводки — по `OP`).
/// - О11: обводка под маской состояния при `ca` ≠ `CA` — двойник: `ca` = `CA`.
fn section21() -> Vec<Case> {
    let mut cases = Vec::new();
    let page_box = || Some("[0 0 10 20]".to_string());
    let explicit = |items: Vec<Item>| {
        Item::Group(
            items,
            Group {
                knockout: true,
                bbox: page_box(),
                ..Group::default()
            },
        )
    };
    let square = |shows: &str, tk: Option<bool>| Text {
        shows: vec![shows.to_string()],
        tk,
        ..Text::default()
    };
    // О8.
    let backs = |k: usize| -> Vec<Item> {
        match k {
            0 => vec![fill(Col::SepA(180))],
            1 => vec![fill_with(C, |p| p.ca = Some("0.5".into()))],
            2 => vec![fill(Col::Cmyk([100, 50, 0, 30]))],
            _ => vec![
                fill(C),
                fill_with(Col::SepA(120), |p| p.ca = Some("0.6".into())),
            ],
        }
    };
    // На `tiffsep`: `Twin` — по стандарту с двойником на обеих разрядностях; `Match` — на
    // этом входе ветки стандарта и gs на 8 битах совпали; `By` — двойник на 8 битах не
    // годится (замер S1-30: явная выбивающая группа с `op` над фоном с альфой < 1 и сама
    // расходится с gs в пределах допуска — Cyan, 48 точек при 72 dpi, real 0; строка
    // очереди), по стандарту без двойника (Р11).
    #[derive(Clone, Copy, PartialEq)]
    enum Eight {
        Match,
        Twin,
        By,
    }
    const BY8: &str = "двойник (явная выбивающая группа с op над фоном с альфой < 1) на 8 \
         битах и сам расходится с gs в пределах допуска (строка очереди)";
    let o8 = [
        (
            "m-opm1-05",
            0,
            Col::Cmyk([0, 255, 0, 0]),
            "0.5",
            "aa",
            Eight::Match,
        ),
        (
            "m-opm1-05-фон-05",
            1,
            Col::Cmyk([0, 255, 0, 0]),
            "0.5",
            "aa",
            Eight::By,
        ),
        (
            "смесь-opm1-03",
            2,
            Col::Cmyk([0, 200, 80, 0]),
            "0.3",
            "aa",
            Eight::Match,
        ),
        (
            "два-цвета",
            1,
            Col::Cmyk([0, 255, 0, 0]),
            "0.6",
            "a) Tj 0 0 1 0 k (a",
            Eight::By,
        ),
        (
            "два-цвета-плашка",
            3,
            Col::Cmyk([0, 255, 0, 0]),
            "0.4",
            "a) Tj 1 0 0 0 k (a",
            Eight::Twin,
        ),
    ];
    let expect =
        |c: Case, clause: &'static str, twin: &Scene, eight: Eight, kind: usize| match eight {
            Eight::Twin => c.standard_as(clause, twin).gs_mode_as_gs(),
            Eight::Match => c.standard_psd(clause, twin),
            Eight::By => c
                .standard_psd(clause, twin)
                .expect(Expect::StandardBy(kind, BY8)),
        };
    for (name, back, col, ca, shows, eight) in o8 {
        let opm = Some(1);
        let ink = |p: &mut Fill| {
            p.op = true;
            p.opm = opm;
            p.ca = Some(ca.into());
        };
        let mut items = backs(back);
        items.push(text(square(shows, None), col.clone(), ink));
        let mut twin = backs(back);
        twin.push(explicit(vec![text(square(shows, Some(false)), col, ink)]));
        cases.push(expect(
            case(format!("21-О8-{name}"), &on(items)),
            "§9.3.8 (О8: группа TK — Normal, альфа 1)",
            &on(twin),
            eight,
            7,
        ));
    }
    // О9.
    for (name, tk, back, ca, eight) in [
        ("tk-false-05", Some(false), 1, "0.5", Eight::Twin),
        ("tk-false-03", Some(false), 1, "0.3", Eight::Twin),
        ("tk-05", None, 1, "0.5", Eight::By),
        ("tk-07", None, 0, "0.7", Eight::Match),
    ] {
        let opm = Some(1);
        let ink = |p: &mut Fill| {
            p.op = true;
            p.opm = opm;
            p.ca = Some(ca.into());
        };
        let m = Col::Cmyk([0, 255, 0, 0]);
        let mut items = backs(back);
        items.push(text(square("cc", tk), m.clone(), ink));
        let mut twin = backs(back);
        if tk == Some(false) {
            twin.push(text(square("aa", tk), m, ink));
        } else {
            twin.push(explicit(vec![text(square("aa", Some(false)), m, ink)]));
        }
        cases.push(expect(
            case(format!("21-О9-{name}"), &on(items)),
            "§11.7.4.3–4 (О9: путь глифа Type 3 — элементарный объект)",
            &on(twin),
            eight,
            8,
        ));
    }
    // О10: обводка текста (`Tr` 1) в группе `TK` (`CA` ≠ 1).
    let bg = || stroke("0 0 200 40 re", "f", K, Some(C), "", "");
    let sans = |tk: Option<bool>| Text {
        face: Face::Sans,
        shows: vec!["HIH".into()],
        size: 30,
        render: 1,
        tk,
        tm: Some("1 0 0 1 4 10 Tm".into()),
        stroke: Some("2 w 0 0 0 1 K".into()),
        ..Text::default()
    };
    let wide = |items: Vec<Item>| {
        let mut sc = on(items);
        sc.size = Some((200, 40));
        sc
    };
    // Двойник — `op` = `OP`: в явной выбивающей группе без группы `TK` gs тоже берёт
    // оверпринт обводки текста по `op` (замер S1-30: двойник с `op` ≠ `OP` разошёлся со
    // стандартом; `measurements.md`, строка очереди).
    for (name, keys, twin_keys, eight) in [
        (
            "OP-op-false",
            "/SA false /OP true /op false /OPM 1 /CA 0.5",
            "/SA false /OP true /op true /OPM 1 /CA 0.5",
            Eight::Twin,
        ),
        (
            "op-OP-false",
            "/SA false /OP false /op true /OPM 1 /CA 0.5",
            "/SA false /OP false /op false /OPM 1 /CA 0.5",
            Eight::Match,
        ),
    ] {
        let ink = |p: &mut Fill| p.extra = Some(keys.into());
        let twin_ink = |p: &mut Fill| p.extra = Some(twin_keys.into());
        let one = wide(vec![bg(), text(sans(None), M.clone(), ink)]);
        let twin = wide(vec![
            bg(),
            Item::Group(
                vec![text(sans(Some(false)), M.clone(), twin_ink)],
                Group {
                    knockout: true,
                    bbox: Some("[0 0 200 40]".into()),
                    ..Group::default()
                },
            ),
        ]);
        cases.push(expect(
            case(format!("21-О10-{name}"), &one),
            "табл. 58 (О10: оверпринт обводки — OP)",
            &twin,
            eight,
            9,
        ));
    }
    // Условия О7 (§21.4; откаты R3, R4 `measurements.md`): группа под маской в выбивающем
    // родителе. Неизолированный родитель, треугольник группы (охват — его описанный квадрат)
    // внутри заливки родителя — gs π в альфу не пишет (О7 нет, «совпал» без записи); изолированный родитель, у группы
    // α_G = 0 (`ca 0`) при форме 1 — пропуск без записи π.
    for (name, isolated, small) in [
        ("неизол-родитель", false, true),
        ("пропуск-ca0", true, false),
    ] {
        let inner = if small {
            Item::Raw("0 0 0 1 k 2 2 m 8 2 l 2 8 l f".into())
        } else {
            fill_with(K, |p| p.ca = Some("0".into()))
        };
        cases.push(case(
            format!("21-О7-{name}"),
            &on(vec![
                fill(C),
                Item::Group(
                    vec![
                        fill_with(M, |p| p.ca = Some("0.6".into())),
                        Item::Mask(vec![fill(Col::Gray(128))], Mask::default()),
                        Item::Group(
                            vec![inner],
                            Group {
                                isolated: true,
                                ..Group::default()
                            },
                        ),
                    ],
                    Group {
                        isolated,
                        knockout: true,
                        ..Group::default()
                    },
                ),
            ]),
        ));
    }
    // О11: обводка под маской состояния (Luminosity 200).
    for (name, keys, twin_keys) in [
        ("CA-05-ca-1", "/CA 0.5 /ca 1", "/CA 0.5 /ca 0.5"),
        ("CA-1-ca-05", "/CA 1 /ca 0.5", "/CA 1 /ca 1"),
        ("CA-03-ca-08", "/CA 0.3 /ca 0.8", "/CA 0.3 /ca 0.3"),
    ] {
        let scene = |keys: &str| {
            on(vec![
                fill(C),
                Item::Mask(vec![fill(Col::Gray(200))], Mask::default()),
                stroke("2 2 6 6 re", "S", K, None, "2 w", keys),
            ])
        };
        cases.push(
            case(format!("21-О11-{name}"), &scene(keys))
                .standard_as(
                    "табл. 58, §11.6.4.4 (О11: альфа обводки — CA)",
                    &scene(twin_keys),
                )
                .gs_mode_as_gs(),
        );
    }
    cases
}

/// Случаи `psdcmyk16` с допуском ([`Expect::Within`]): имя, наибольшее отличие отсчёта,
/// причина.
const PSD_WITHIN: &[(&str, u32, &str)] = &[
    (
        "ШМ-5-rgb-серые-полосы",
        3,
        "серый в группе /CS /DeviceRGB содержимого маски: gs переводит его связью служебных \
         профилей маски не нейтрально — G выше на 1–3 (`research/27` §21.5); описанный путь \
         (§8.3: свои профили маски) даёт нейтраль, таблицы нет — строка очереди",
    ),
    ("L5-31", 2, MASK_CMYK),
    ("L3-64", 2, MASK_CMYK),
    ("L5-64", 2, MASK_CMYK),
    ("L3-100", 2, MASK_CMYK),
    ("L5-100", 2, MASK_CMYK),
    ("L4-127", 2, MASK_CMYK),
    ("L5-127", 2, MASK_CMYK),
    ("L4-128", 2, MASK_CMYK),
    ("L5-128", 2, MASK_CMYK),
    ("L3-170", 2, MASK_CMYK),
    ("L5-170", 2, MASK_CMYK),
    ("L3-200", 2, MASK_CMYK),
    ("L5-200", 2, MASK_CMYK),
    ("L6-200", 2, MASK_CMYK),
    ("L4-230", 2, MASK_CMYK),
    ("L5-230", 2, MASK_CMYK),
    ("L4-255", 2, MASK_CMYK),
    ("L5-255", 2, MASK_CMYK),
    ("М-03", 1, MASK_CMYK),
    ("М-16", 1, MASK_CMYK),
    ("М-38", 1, MASK_CMYK),
    ("Ш-в-маске-ca", 2, MASK_CMYK),
    ("ШМ-5-cmyk-gray", 2, MASK_CMYK),
    ("ШМ-6-цвет-cmyk", 2, MASK_CMYK),
    ("ШМ-6-цвет-cmyk-cs-gray", 2, MASK_CMYK),
    ("ШМ-8-плашка", 2, MASK_CMYK),
    ("ШМ-8-плашка-только-в-маске", 2, MASK_CMYK),
    ("16-М2-в-маске-cmyk16", 2, MASK_CMYK),
    ("16-М2-в-маске-indexed8", 2, MASK_CMYK),
    ("16-М2-в-маске-sep8", 2, MASK_CMYK),
    ("16-М2-в-маске-sep16", 2, MASK_CMYK),
    ("16-М2-в-маске-devicen8", 2, MASK_CMYK),
    ("16-М2-в-маске-devicen16", 2, MASK_CMYK),
];

/// Узлы профиля CMYK маски без поправок (S1-70, бриф Р8): Y узла — формула PostScript, отличие
/// от gs — замеренный наибольший сдвиг строки (`docs/tasks/S1-70/measurements.md`).
const MASK_CMYK: &str = "S1-70: Δ маски убраны — Y узла профиля CMYK маски по формуле \
     PostScript без поправок (бриф Р8); допуск — замер, `docs/tasks/S1-70/measurements.md`";

/// Случаи `tiffsep` с допуском при одном разрешении ([`Expect::Within`]): имя, dpi,
/// наибольшее отличие отсчёта, причина. При остальных dpi — ожидание случая.
const TIFFSEP_WITHIN: &[(&str, u32, u32, &str)] = &[
    ("Ш-в-маске-ca", 300, 1, MASK_CMYK),
    ("Ш-в-маске-ca", 600, 1, MASK_CMYK),
    ("ШМ-8-плашка", 600, 1, MASK_CMYK),
    ("ШМ-8-плашка-только-в-маске", 600, 1, MASK_CMYK),
];

/// Наибольшее отличие отсчёта пластин (`None` — разный состав пластин).
fn max_differ(a: &gsref::Rendered, b: &gsref::Rendered) -> Option<u32> {
    if (a.width, a.height) != (b.width, b.height) || a.plates.len() != b.plates.len() {
        return None;
    }
    let mut most = 0;
    for (p, q) in a.plates.iter().zip(&b.plates) {
        if p.name != q.name {
            return None;
        }
        let values = |s: &gsref::Samples| -> Vec<u32> {
            match s {
                gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
                gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
            }
        };
        for (x, y) in values(&p.ink).into_iter().zip(values(&q.ink)) {
            most = most.max(x.abs_diff(y));
        }
    }
    Some(most)
}

/// Прежние случаи, которые на `psdcmyk16` попали в ошибку gs 16 бит без двойника
/// преобразованием (бриф S1-30, Р11): имя, вид (О1 — 0 … О7 — 6), причина.
const PSD_BY: &[(&str, usize, &str)] = &[
    ("§15-MK10b", 1, MASK_OUTSIDE),
    ("§15-MK16c", 1, MASK_OUTSIDE),
    ("М-14", 1, MASK_OUTSIDE),
    ("М-23", 1, MASK_OUTSIDE),
    ("М-24", 1, MASK_OUTSIDE),
    ("М-25", 1, MASK_OUTSIDE),
    ("М-30", 1, MASK_OUTSIDE),
    ("М-32", 1, MASK_OUTSIDE),
    ("ТО-1-маска", 1, MASK_OUTSIDE),
    ("ТО-2-маска", 1, MASK_OUTSIDE),
    ("Гр-cs-1-0", 0, GRAY_BUFFER),
    ("Гр-cs-1-1", 0, GRAY_BUFFER),
    ("Гр-cs-1-2", 0, GRAY_BUFFER),
    ("Гр-р-cs-1-0", 0, GRAY_BUFFER),
    ("Гр-р-cs-1-1", 0, GRAY_BUFFER),
    ("Гр-р-cs-1-2", 0, GRAY_BUFFER),
    ("Из-matte-cmyk-k", 2, MATTE),
    ("Из-matte-ca", 2, MATTE),
    ("Из-р-28", 6, MASK_SKIP),
    ("Т-оп-ca", 7, TEXT_CO),
    ("Т-tk-оп-цвета", 7, TEXT_CO),
    ("ТО-1-OP-CA", 7, TEXT_CO),
];

const TEXT_CO: &str = "О8: группа TK текста с op — gs составляет её в CompatibleOverprint \
     (`research/27` §21.2); на 8 битах на этом входе ветки совпали, двойники — случаи 21-О8-*";

const MASK_OUTSIDE: &str = "О2: маска с /BC вне рамки группы маски; двойник с фоном маски \
     внутри рамки меняет рамку и содержимое сцены";
const GRAY_BUFFER: &str = "О1: группа /CS /DeviceGray без плашек на странице; двойник с \
     плашкой меняет набор пластин";
const MATTE: &str = "О3: краска изображения меньше /Matte в части каналов; двойник без /Matte \
     меняет и остальные каналы";
const MASK_SKIP: &str = "О7: изображение со своей /SMask и сдвигом в изолированной выбивающей \
     группе — gs пишет π на всём охвате (`research/27` §21.4); двойник без маски или сдвига \
     меняет охват";

/// Ревью диффа шага 4, п. 7: группа маски с `/S /Foo`, без `/S`, с `/ColorSpace`; группа
/// страницы без `/S`; З7 — непечатная и скрытая слоем `/Highlight`, битые записи ресурсов;
/// DeviceRGB, CalRGB и Lab с `op` над плашкой.
fn review() -> Vec<Case> {
    let mut cases = Vec::new();
    let masked = |mask: Mask, content: Col| Scene {
        items: vec![fill(C), Item::Mask(vec![fill(content)], mask), fill(K)],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case(
        "ВК-mask-foo",
        &masked(
            Mask {
                group_subtype: Some("Foo".into()),
                ..Mask::default()
            },
            Col::Gray(127),
        ),
    ));
    cases.push(case(
        "ВК-mask-no-s",
        &masked(
            Mask {
                group_subtype: Some("-".into()),
                ..Mask::default()
            },
            Col::Gray(127),
        ),
    ));
    cases.push(case(
        "ВК-mask-colorspace",
        &masked(
            Mask {
                cs: Some("/DeviceRGB".into()),
                color_space_key: true,
                ..Mask::default()
            },
            Col::Rgb([200, 30, 30]),
        ),
    ));
    let page = |subtype: &str| Scene {
        page: Some(Page {
            cs: Some("/DeviceRGB".into()),
            subtype: Some(subtype.into()),
            ..Page::default()
        }),
        items: vec![fill(K), fill_with(C, |p| p.ca = Some("0.5".into()))],
        enabler: false,
        ..Scene::default()
    };
    cases.push(case("ВК-page-no-s", &page("-")));
    // З7: признак только в аннотации — непечатной (`/F 0`) и скрытой слоем.
    let rgb = Some("/DeviceRGB");
    let highlight = |flags: u8, oc: &str| {
        format!(
            "<< /Type /Annot /Subtype /Highlight /Rect [1 1 9 9] /F {flags} \
             /QuadPoints [1 9 9 9 1 1 9 1] {oc} >>"
        )
        .into_bytes()
    };
    let mut sc = page_scene(rgb, "", vec![fill(K)]);
    sc.extra_objects = vec![highlight(0, "")];
    sc.extra_page = "/Annots [{0} 0 R]".into();
    cases.push(case("З7-highlight-noprint", &sc));
    let mut sc = page_scene(rgb, "", vec![fill(K)]);
    sc.extra_objects = vec![
        highlight(4, "/OC {1} 0 R"),
        b"<< /Type /OCG /Name (L) >>".to_vec(),
    ];
    sc.extra_page = "/Annots [{0} 0 R]".into();
    sc.extra_catalog = "/OCProperties << /OCGs [{1} 0 R] /D << /OFF [{1} 0 R] >> >>".into();
    cases.push(case("З7-highlight-hidden", &sc).draft());
    // З7: битые записи ресурсов при просмотре §1. gs жалуется на отсутствующие объекты, а
    // рисует как без них: битая запись — не признак и просмотр не останавливает.
    cases.push(
        case(
            "З7-broken-alone",
            &page_scene(rgb, "/A 999 0 R", vec![fill(K)]),
        )
        .complaint(),
    );
    cases.push(
        case(
            "З7-broken-then-sign",
            &page_scene(rgb, "/A 999 0 R /B 4 /G << /CA 0.5 >>", vec![fill(K)]),
        )
        .complaint(),
    );
    let mut sc = page_scene(rgb, "/B << /CA 0.5 >>", vec![fill(K)]);
    sc.extra_resources = "/Pattern << /P 999 0 R >> /Font 999 0 R".into();
    cases.push(case("З7-broken-categories", &sc).complaint());
    // DeviceRGB, CalRGB, Lab с `op` над плашкой в компоновщике.
    for (name, col) in [
        ("ОП-rgb-плашка", Col::Rgb([200, 40, 90])),
        ("ОП-calrgb-плашка", Col::CalRgb([200, 40, 90])),
        ("ОП-lab-плашка", Col::Lab([60, 40, -20])),
    ] {
        let sc = Scene {
            items: vec![fill(Col::SepA(255)), fill_with(col, |p| p.op = true)],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(name, &sc));
    }
    cases
}

/// Постоянные случаи вне семейств: Indexed и ICCBased под оверпринтом в компоновщике,
/// маски, которых gs не строит (жалоба gs — «Илья»).
fn fixed() -> Vec<Case> {
    let mut cases = Vec::new();
    // ICCBased с `op` в компоновщике: процессные из источника, плашка сохраняется
    // (табл. 149; gs так же — замер S1-20, «Стандарт против gs», строка 1).
    let icc = Col::Icc([200, 40, 90]);
    let sc = Scene {
        items: vec![
            fill(Col::SepA(255)),
            fill_with(icc.clone(), |p| p.op = true),
        ],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-icc-плашка", &sc));
    let sc = Scene {
        items: vec![fill(C), fill_with(icc, |p| p.op = true)],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-icc-без-плашек", &sc));
    // ICCBased без `op` над плашкой: плашка выбивается (§4).
    let sc = Scene {
        items: vec![fill(Col::SepA(255)), fill(Col::Icc([200, 40, 90]))],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-icc-плашка-без-op", &sc));
    // Indexed над DeviceCMYK с `op` и OPM 0: все процессные краски базы, как у gs.
    let sc = Scene {
        items: vec![
            fill(C),
            fill_with(Col::Indexed(1), |p| {
                p.op = true;
                p.opm = Some(0);
            }),
        ],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-indexed-opm0", &sc));
    for (name, gs, with, _) in skipped_masks() {
        if gs {
            cases.push(
                case(format!("М-{name}"), &with)
                    .expect(Expect::NotReady("Ilya"))
                    .complaint(),
            );
        } else {
            // Маска с `/CS` CIE: до S1-40 — `R10+`; с S1-40 (бриф Р4) строится, как gs.
            cases.push(case(format!("М-{name}"), &with));
        }
    }
    cases
}

/// §15 в нотации Р15: S1–S155, O, MK, KN, KS, Q, Z, F, H (`scenes.tsv`).
fn section15() -> Vec<Case> {
    measured()
        .into_iter()
        .map(|(id, text, _)| {
            let c = case(format!("§15-{id}"), &scene::parse(&text));
            if softlight(&text) && !SOFTLIGHT16_SAME.contains(&id.as_str()) {
                c.on_psd(Expect::StandardBy(12, SOFTLIGHT16))
            } else {
                c
            }
        })
        .collect()
}

fn fill(col: Col) -> Item {
    Item::Fill(col, Fill::default())
}

fn fill_with(col: Col, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Fill(col, p)
}

const K: Col = Col::Cmyk([0, 0, 0, 255]);
const C: Col = Col::Cmyk([255, 0, 0, 0]);
const M: Col = Col::Cmyk([0, 255, 0, 0]);
const X: Col = Col::Cmyk([51, 102, 153, 25]);
const K50: Col = Col::Cmyk([0, 0, 0, 127]);

/// Страница с группой `/CS cs` и признаком `extra` в ресурсах, содержимое — `items`.
fn page_scene(cs: Option<&str>, gstates: &str, items: Vec<Item>) -> Scene {
    Scene {
        page: Some(Page {
            cs: cs.map(str::to_string),
            ..Page::default()
        }),
        items,
        enabler: false,
        extra_gstates: gstates.into(),
        ..Scene::default()
    }
}

/// Поток со словарём `dict` и содержимым `content`.
fn form_like(dict: &str, content: &str) -> Vec<u8> {
    let mut s = format!("<< {dict} /Length {} >>\nstream\n", content.len()).into_bytes();
    s.extend_from_slice(content.as_bytes());
    s.extend_from_slice(b"\nendstream");
    s
}

/// V1–V19 (§1) и семейство ВК: включение по ресурсам.
fn enabling() -> Vec<Case> {
    let rgb = Some("/DeviceRGB");
    let v = |name: &str, gstates: &str| case(name, &page_scene(rgb, gstates, vec![fill(K)]));
    let mut cases = vec![
        v("V1", ""),
        v("V2", "/A << /CA 0.99 >>"),
        v("V3", "/A << /ca 0.999999 >>"),
        v("V4", "/A << /ca 1 >>"),
        v("V5a", "/A << /ca 1.5 >>"),
        v("V5b", "/A << /ca -1 >>"),
        v("V6a", "/A << /BM /Normal >>"),
        v("V6b", "/A << /BM /Compatible >>"),
        v("V7a", "/A << /BM /Multiply >>"),
        v("V7b", "/A << /BM /Foo >>"),
        v("V8", "/A << /BM [/Multiply] >>"),
        v("V9", "/A << /SMask /None >>"),
        v("V10a", "/A << /SMask /Foo >>"),
        v("V11a", "/A << /AIS true >>"),
        v("V11b", "/A << /TK false >>"),
        v("V11c", "/A << /OP true >>"),
        v("V17", "/A << >>"),
    ];
    // V12–V16: изображение с `/SMask`, `/SMaskInData`, формы, узоры, Type 3.
    let with_xobject = |name: &str, body: &[u8]| {
        let mut sc = page_scene(rgb, "", vec![fill(K)]);
        sc.extra_xobjects = vec![("Q".into(), body.to_vec())];
        case(name, &sc)
    };
    let image = |dict: &str| {
        let mut s = format!(
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 {dict} /Length 1 >>\nstream\n"
        )
        .into_bytes();
        s.push(0);
        s.extend_from_slice(b"\nendstream");
        s
    };
    let form = |dict: &str, content: &str| {
        let mut s = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] {dict} /Length {} >>\nstream\n",
            content.len()
        )
        .into_bytes();
        s.extend_from_slice(content.as_bytes());
        s.extend_from_slice(b"\nendstream");
        s
    };
    cases.push(with_xobject("V12", &image("/SMask 4 0 R")));
    cases.push(with_xobject("V13a", &image("/SMaskInData 1")));
    cases.push(with_xobject("V13b", &image("/SMaskInData 0")));
    cases.push(with_xobject(
        "V14a",
        &form("/Group << /S /Transparency >>", ""),
    ));
    cases.push(with_xobject("V14b", &form("/Group << /S /Foo >>", "")));
    cases.push(with_xobject(
        "V15",
        &form("/Resources << /ExtGState << /G << /ca 0.5 >> >> >>", ""),
    ));
    cases.push(v("V10b", "/A << /SMask << /S /Luminosity /G 4 0 R >> >>"));
    // V16: узор с `ca` в ресурсах ячейки; узор-шейдинг с `/ExtGState`; Type 3 с `ca`.
    let with_resources = |name: &str, objects: Vec<Vec<u8>>, resources: &str, page: &str| {
        let mut sc = page_scene(rgb, "", vec![fill(K)]);
        sc.extra_objects = objects;
        sc.extra_resources = resources.into();
        sc.extra_page = page.into();
        case(name, &sc)
    };
    let tiling = form_like(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
         /Resources << /ExtGState << /G << /ca 0.5 >> >> >>",
        "",
    );
    cases.push(with_resources(
        "V16a",
        vec![tiling],
        "/Pattern << /P {0} 0 R >>",
        "",
    ));
    let shading = b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
        /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
        /C1 [1 0 0 0] /N 1 >> >> /ExtGState << /ca 0.5 >> >>"
        .to_vec();
    cases.push(with_resources(
        "V16b",
        vec![shading],
        "/Pattern << /P {0} 0 R >>",
        "",
    ));
    let type3 = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] \
        /FontMatrix [1 0 0 1 0 0] /CharProcs << >> /Encoding << /Differences [] >> \
        /FirstChar 0 /LastChar 0 /Widths [0] \
        /Resources << /ExtGState << /G << /ca 0.5 >> >> >> >>"
        .to_vec();
    cases.push(with_resources(
        "V16c",
        vec![type3],
        "/Font << /T3 {0} 0 R >>",
        "",
    ));
    // V18: аннотация Square с `/CA 0.5`, с `/BM /Multiply`; Highlight. `/CA`, `/BM`
    // словаря к виду не применяются, но включают компоновщик (`research/29` §1.5, §1.9);
    // вид — с части 2 S1-21.
    // V19: V18 без печати аннотаций — признака нет.
    let annotation = |extra: &str| {
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [1 1 9 9] /F 4 {extra} \
             /AP << /N {{1}} 0 R >> >>"
        )
        .into_bytes()
    };
    let appearance = form_like(
        "/Type /XObject /Subtype /Form /BBox [1 1 9 9]",
        "0 0 1 rg 1 1 8 8 re f",
    );
    for (name, extra, subtype) in [
        ("V18a", "/CA 0.5", "Square"),
        ("V18b", "/BM /Multiply", "Square"),
        ("V18c", "", "Highlight"),
    ] {
        let body = String::from_utf8(annotation(extra))
            .unwrap()
            .replace("/Square", &format!("/{subtype}"));
        cases.push(with_resources(
            name,
            vec![body.into_bytes(), appearance.clone()],
            "",
            "/Annots [{0} 0 R]",
        ));
    }
    cases.push(
        with_resources(
            "V19",
            vec![annotation("/CA 0.5"), appearance.clone()],
            "",
            "/Annots [{0} 0 R]",
        )
        .without_annotations(),
    );
    // ВК: группа страницы и маски с `/S /Foo`, без `/S`, `/ColorSpace`; признак глубже.
    let pg = |name: &str, page: Page, gstates: &str| {
        let sc = Scene {
            page: Some(page),
            items: vec![fill(K), fill_with(C, |p| p.ca = Some("0.5".into()))],
            enabler: false,
            extra_gstates: gstates.into(),
            ..Scene::default()
        };
        case(name, &sc)
    };
    cases.push(pg(
        "ВК-page-foo",
        Page {
            cs: Some("/DeviceRGB".into()),
            subtype: Some("Foo".into()),
            ..Page::default()
        },
        "",
    ));
    cases.push(pg(
        "ВК-page-colorspace",
        Page {
            cs: Some("/DeviceRGB".into()),
            color_space_key: true,
            ..Page::default()
        },
        "",
    ));
    cases.push(pg(
        "ВК-page-gray-knockout",
        Page {
            cs: Some("/DeviceGray".into()),
            knockout: true,
            ..Page::default()
        },
        "",
    ));
    cases.push(pg(
        "ВК-page-none-unused",
        Page::default(),
        "/U << /ca 0.3 >>",
    ));
    cases.push(pg(
        "ВК-page-cmyk",
        Page {
            cs: Some("/DeviceCMYK".into()),
            ..Page::default()
        },
        "",
    ));
    // Форма с группой `/S /Foo` — R10+ (`group_subtype`).
    let foreign = Scene {
        items: vec![
            fill(C),
            Item::Group(
                vec![fill(M)],
                Group {
                    isolated: true,
                    ca: Some("0.5".into()),
                    subtype: Some("Foo".into()),
                    ..Group::default()
                },
            ),
        ],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ВК-form-foo", &foreign).expect(Expect::NotReady("R10+ (S1-20)")));
    // Признак в ресурсах формы без группы.
    for (i, gstate) in ["/ca 0.25", "/CA 0.4", "/BM /Screen", "/SMask /X"]
        .iter()
        .enumerate()
    {
        let sc = page_scene(rgb, "", vec![fill(X)]);
        let mut sc = sc;
        sc.extra_xobjects = vec![(
            "Q".into(),
            form(
                &format!("/Resources << /ExtGState << /G << {gstate} >> >> >>"),
                "",
            ),
        )];
        cases.push(case(format!("ВК-deep-{i}"), &sc));
    }
    cases
}

/// P1–P6 (§11, §12), G1–G4 (§2.5).
fn page_groups() -> Vec<Case> {
    let mut cases = Vec::new();
    for (cs, label) in [
        (Some("/DeviceRGB"), "rgb"),
        (Some("/DeviceGray"), "gray"),
        (Some("/DeviceCMYK"), "cmyk"),
        (None, "none"),
    ] {
        for (col, cname) in [(K, "K"), (C, "C"), (K50, "K50"), (X, "X")] {
            cases.push(case(
                format!("P-{label}-{cname}"),
                &page_scene(cs, "/A << /ca 0.99 >>", vec![fill(col)]),
            ));
        }
    }
    for (col, cname) in [(K, "K"), (C, "C")] {
        cases.push(case(
            format!("P6-{cname}"),
            &page_scene(Some("/DeviceRGB"), "", vec![fill(col)]),
        ));
    }
    let g = |isolated: bool, cs: &str, inner: Col, pre: Vec<Item>| {
        let mut items = pre;
        items.push(Item::Group(
            vec![fill(inner)],
            Group {
                isolated,
                cs: Some(cs.into()),
                ..Group::default()
            },
        ));
        Scene {
            items,
            enabler: true,
            ..Scene::default()
        }
    };
    let c50 = || vec![fill_with(C, |p| p.ca = Some("0.5".into()))];
    cases.push(case("G1", &g(true, "/DeviceRGB", K, c50())));
    cases.push(case("G2", &g(false, "/DeviceRGB", K, c50())));
    cases.push(case("G3", &g(true, "/DeviceGray", C, vec![])));
    cases.push(case("G4", &g(true, "/DeviceCMYK", C, vec![])));
    cases
}

/// L1–L8 (§8.3): рампы в маске заливками, объект K 100 %.
fn luminosity() -> Vec<Case> {
    let mut cases = Vec::new();
    let steps = [0u8, 31, 64, 100, 127, 128, 170, 200, 230, 255];
    for &v in &steps {
        let ramps: Vec<(String, Col, Option<&str>)> = vec![
            (format!("L1-{v}"), Col::Gray(v), Some("/DeviceGray")),
            (format!("L2-{v}"), Col::Gray(v), None),
            (
                format!("L3-{v}"),
                Col::Cmyk([v, 0, 0, 0]),
                Some("/DeviceCMYK"),
            ),
            (
                format!("L4-{v}"),
                Col::Cmyk([0, v, 0, 0]),
                Some("/DeviceCMYK"),
            ),
            (
                format!("L5-{v}"),
                Col::Cmyk([0, 0, v, 0]),
                Some("/DeviceCMYK"),
            ),
            (format!("L6-{v}"), Col::Cmyk([0, 0, 0, v]), None),
            (format!("L7r-{v}"), Col::Rgb([v, 0, 0]), Some("/DeviceRGB")),
            (format!("L7g-{v}"), Col::Rgb([0, v, 0]), Some("/DeviceRGB")),
            (format!("L7b-{v}"), Col::Rgb([0, 0, v]), Some("/DeviceRGB")),
            (format!("L8-{v}"), Col::Rgb([v, v, v]), Some("/DeviceRGB")),
        ];
        for (name, col, cs) in ramps {
            let sc = Scene {
                items: vec![
                    Item::Mask(
                        vec![fill(col)],
                        Mask {
                            cs: cs.map(str::to_string),
                            ..Mask::default()
                        },
                    ),
                    fill(K),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(name, &sc));
        }
    }
    cases
}

/// Генератор семейств (зёрна — в именах функций семейств).
struct Lcg2(u64);

impl Lcg2 {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn byte(&mut self) -> u8 {
        self.below(256) as u8
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    fn ca(&mut self) -> String {
        format!("{:.3}", self.below(1001) as f64 / 1000.0)
    }

    fn cmyk(&mut self) -> Col {
        Col::Cmyk([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    fn color(&mut self, spots: bool) -> Col {
        match self.below(if spots { 5 } else { 2 }) {
            0 | 1 => self.cmyk(),
            2 => Col::SepA(self.byte()),
            3 => Col::SepB(self.byte()),
            _ => Col::N([
                self.byte(),
                self.byte(),
                self.byte(),
                self.byte(),
                self.byte(),
                self.byte(),
            ]),
        }
    }
}

const MODES: [&str; 15] = [
    "Normal",
    "Multiply",
    "Screen",
    "Overlay",
    "HardLight",
    "ColorDodge",
    "ColorBurn",
    "Darken",
    "Lighten",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
];

/// Р — режимы: 15 режимов на CMYK и плашках, `ca`, `AIS`; неразделимые у порогов;
/// `/BM` массивом. Зерно 4001.
fn family_modes() -> Vec<Case> {
    let mut rng = Lcg2(4001);
    let mut cases = Vec::new();
    for (i, mode) in MODES.iter().enumerate() {
        for spots in [false, true] {
            let back = rng.color(spots);
            let top = rng.color(spots);
            let ca = if rng.below(2) == 0 {
                None
            } else {
                Some(rng.ca())
            };
            let ais = rng.below(4) == 0;
            let sc = Scene {
                items: vec![
                    fill(back),
                    fill_with(top, |p| {
                        p.mode = Some(mode.to_string());
                        p.ca = ca;
                        p.ais = ais;
                    }),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(format!("Р-{i:02}-{}", u8::from(spots)), &sc));
        }
    }
    // Неразделимые у порогов SetLum/SetSat: серые и почти серые.
    for (i, mode) in ["Hue", "Saturation", "Color", "Luminosity"]
        .iter()
        .enumerate()
    {
        for k in 0..2u8 {
            let v = 120 + k * 7;
            let sc = Scene {
                items: vec![
                    fill(Col::Cmyk([v, v, v.wrapping_add(1), 0])),
                    fill_with(Col::Cmyk([v + 3, v, v, 10]), |p| {
                        p.mode = Some(mode.to_string())
                    }),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(format!("Р-sep-{i}-{k}"), &sc));
        }
    }
    // `/BM` массивом при включённом компоновщике.
    for (i, array) in ["[/Multiply]", "[/Foo /Screen]", "[/Foo]", "[]"]
        .iter()
        .enumerate()
    {
        let sc = Scene {
            items: vec![
                fill(C),
                fill_with(M, |p| p.mode_array = Some(array.to_string())),
            ],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("Р-array-{i}"), &sc));
    }
    cases
}

/// Случайная группа глубины до `depth`.
fn random_group(rng: &mut Lcg2, depth: u32, spots: bool) -> Item {
    let mut items = Vec::new();
    for _ in 0..1 + rng.below(2) {
        if depth > 0 && rng.below(3) == 0 {
            items.push(random_group(rng, depth - 1, spots));
        } else {
            let col = rng.color(spots);
            let ca = if rng.below(2) == 0 {
                None
            } else {
                Some(rng.ca())
            };
            let mode = if rng.below(3) == 0 {
                Some(rng.pick(&MODES).to_string())
            } else {
                None
            };
            items.push(fill_with(col, |p| {
                p.ca = ca;
                p.mode = mode;
            }));
        }
    }
    let ca = if rng.below(2) == 0 {
        None
    } else {
        Some(rng.ca())
    };
    let mode = if rng.below(3) == 0 {
        Some(rng.pick(&MODES).to_string())
    } else {
        None
    };
    Item::Group(
        items,
        Group {
            isolated: rng.below(2) == 0,
            knockout: rng.below(3) == 0,
            ca,
            mode,
            ..Group::default()
        },
    )
}

/// Гр — группы: вложенность до 4, `I`/`K`, `ca`, режимы, плашки, `/CS` по З3, группа
/// страницы с `/K`. Зерно 4002 и зерно ревьюера диффа шага 4 (0x5120_D1FF, «Гр-р»).
fn family_groups() -> Vec<Case> {
    let mut cases = groups_seeded(4002, "Гр");
    cases.extend(groups_seeded(0x5120_D1FF, "Гр-р"));
    cases
}

fn groups_seeded(seed: u64, prefix: &str) -> Vec<Case> {
    let mut rng = Lcg2(seed);
    let mut cases = Vec::new();
    for i in 0..32 {
        let spots = i % 3 == 0;
        let back = rng.color(spots);
        let page = match i % 8 {
            0 => Some(Page {
                knockout: true,
                ..Page::default()
            }),
            1 => Some(Page::default()),
            _ => None,
        };
        let sc = Scene {
            page,
            items: vec![fill(back), random_group(&mut rng, 3, spots)],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("{prefix}-{i:02}"), &sc));
    }
    // `/CS` групп по З3: RGB, Gray, CMYK изолированные с `ca` и режимами.
    for (i, cs) in ["/DeviceRGB", "/DeviceGray", "/DeviceCMYK"]
        .iter()
        .enumerate()
    {
        for k in 0..3 {
            let mode = MODES[(i * 3 + k) % MODES.len()].to_string();
            let sc = Scene {
                items: vec![
                    fill(rng.cmyk()),
                    Item::Group(
                        vec![
                            fill(rng.cmyk()),
                            fill_with(Col::Rgb([rng.byte(), rng.byte(), rng.byte()]), |p| {
                                p.ca = Some("0.6".into());
                                p.mode = Some(mode);
                            }),
                        ],
                        Group {
                            isolated: true,
                            ca: Some("0.7".into()),
                            cs: Some(cs.to_string()),
                            ..Group::default()
                        },
                    ),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(format!("{prefix}-cs-{i}-{k}"), &sc));
        }
    }
    cases
}

/// М — маски: Alpha и Luminosity, `/BC`, `/TR` (типы 0, 2, 3, 4), рамка, маска на группе
/// формы, вложенные, содержимое CMYK, RGB, Gray, Separation. Зерно 4003.
fn family_masks() -> Vec<Case> {
    let mut rng = Lcg2(4003);
    let mut cases = Vec::new();
    let trs = [
        Tr::None,
        Tr::Identity,
        Tr::Square,
        Tr::Invert,
        Tr::Sampled,
        Tr::Stitched,
        Tr::Calculator,
    ];
    for i in 0..40 {
        let content = match i % 5 {
            0 => Col::Gray(rng.byte()),
            1 => rng.cmyk(),
            2 => Col::Rgb([rng.byte(), rng.byte(), rng.byte()]),
            3 => Col::SepA(rng.byte()),
            _ => Col::Gray(rng.byte()),
        };
        let cs = match i % 5 {
            0 | 4 => Some("/DeviceGray"),
            1 | 3 => Some("/DeviceCMYK"),
            _ => Some("/DeviceRGB"),
        };
        let alpha = i % 7 == 0;
        let bc = if !alpha && rng.below(3) == 0 {
            match cs {
                Some("/DeviceGray") => vec![rng.ca()],
                Some("/DeviceRGB") => vec![rng.ca(), rng.ca(), rng.ca()],
                _ => vec![rng.ca(), rng.ca(), rng.ca(), rng.ca()],
            }
        } else {
            Vec::new()
        };
        let mask = Mask {
            alpha,
            bc,
            tr: *rng.pick(&trs),
            out: rng.below(4) == 0,
            cs: cs.map(str::to_string),
            no_group: false,
            group_subtype: None,
            color_space_key: false,
            extra: None,
        };
        let inner_ca = if rng.below(3) == 0 {
            Some(rng.ca())
        } else {
            None
        };
        let mut mask_items = vec![fill_with(content, |p| p.ca = inner_ca)];
        if i % 9 == 0 {
            // Вложенная маска в группе маски.
            mask_items.insert(
                0,
                Item::Mask(vec![fill(Col::Gray(rng.byte()))], Mask::default()),
            );
        }
        let object = if i % 4 == 0 {
            Item::Group(
                vec![
                    fill(rng.cmyk()),
                    fill_with(rng.cmyk(), |p| p.ca = Some("0.5".into())),
                ],
                Group {
                    isolated: rng.below(2) == 0,
                    ca: Some(rng.ca()),
                    ..Group::default()
                },
            )
        } else {
            fill_with(rng.cmyk(), |p| {
                if rng.below(2) == 0 {
                    p.ca = Some(rng.ca());
                }
            })
        };
        let sc = Scene {
            items: vec![fill(rng.cmyk()), Item::Mask(mask_items, mask), object],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("М-{i:02}"), &sc));
    }
    cases
}

/// ОП — оверпринт: §9 × OPM × режимы × плашки (DeviceCMYK, DeviceGray, Separation,
/// DeviceN). Зерно 4004.
fn family_overprint() -> Vec<Case> {
    let mut rng = Lcg2(4004);
    let mut cases = Vec::new();
    for i in 0..28 {
        let spots = i % 2 == 0;
        let back = rng.color(spots);
        let top = match i % 4 {
            0 => rng.color(true),
            1 => rng.cmyk(),
            2 => Col::Cmyk([rng.byte(), 0, rng.byte(), 0]),
            _ => Col::Gray(rng.byte()),
        };
        let mode = if i % 3 == 0 {
            Some(rng.pick(&MODES).to_string())
        } else {
            None
        };
        let ca = if rng.below(2) == 0 {
            None
        } else {
            Some(rng.ca())
        };
        let opm = (rng.below(2)) as u8;
        let sc = Scene {
            items: vec![
                fill(back),
                fill_with(top, |p| {
                    p.op = true;
                    p.opm = Some(opm);
                    p.mode = mode;
                    p.ca = ca;
                }),
            ],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("ОП-{i:02}"), &sc));
    }
    cases
}

/// ВГ — временные группы: объект под маской (пути и заливки; `B`, шейдинг, текст,
/// изображение — шаг 5). Зерно 4005.
fn family_temp() -> Vec<Case> {
    let mut rng = Lcg2(4005);
    let mut cases = Vec::new();
    for i in 0..20 {
        let mode = if i % 2 == 0 {
            None
        } else {
            Some(rng.pick(&MODES).to_string())
        };
        let ca = Some(rng.ca());
        let op = i % 5 == 0;
        let sc = Scene {
            items: vec![
                fill(rng.color(i % 3 == 0)),
                Item::Mask(vec![fill(Col::Gray(rng.byte()))], Mask::default()),
                fill_with(rng.color(i % 3 == 0), |p| {
                    p.ca = ca;
                    p.mode = mode;
                    p.op = op;
                    p.opm = op.then_some(1);
                }),
                // Маска взята глубже уровня `gs`: после `Q` объект без маски (правило 2).
                fill_with(rng.cmyk(), |p| p.ca = Some("0.5".into())),
            ],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("ВГ-{i:02}"), &sc));
    }
    cases
}

/// По стандарту против gs (решение 2026-11-29; `measurements.md`, «Стандарт против
/// gs»): каждому — двойник, который gs рисует по стандарту.
fn standard() -> Vec<Case> {
    let mut cases = Vec::new();
    // 1. Indexed над DeviceCMYK с `op` и OPM 1 в компоновщике: по табл. 148–149 — все
    //    процессные краски базы, OPM 1 не действует (С8 S1-15, его `pdf.by_standard`);
    //    gs 10.08.0 рисует иначе. Двойник — тот же цвет в DeviceCMYK с OPM 0: gs рисует все
    //    процессные (O3). С OPM 0 gs совпадает со стандартом — `ОП-indexed-opm0`.
    for (name, opm, ca) in [
        ("СТ-indexed-opm1", 1, None),
        ("СТ-indexed-opm1-ca", 1, Some("0.5")),
    ] {
        let sc = Scene {
            items: vec![
                fill(C),
                fill_with(Col::Indexed(1), |p| {
                    p.op = true;
                    p.opm = Some(opm);
                    p.ca = ca.map(str::to_string);
                }),
            ],
            enabler: true,
            ..Scene::default()
        };
        let twin = Scene {
            items: vec![
                fill(C),
                fill_with(M, |p| {
                    p.op = true;
                    p.opm = Some(0);
                    p.ca = ca.map(str::to_string);
                }),
            ],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(name, &sc).standard_as("§11.7.4.3, табл. 148–149", &twin));
    }
    // 2. `/BM` массивом без иных признаков: по стандарту — смешение (§11.3.5); gs
    //    компоновщик не включает. Двойник — тот же режим именем.
    let array = Scene {
        items: vec![
            fill(C),
            fill_with(M, |p| p.mode_array = Some("[/Multiply]".into())),
        ],
        enabler: false,
        ..Scene::default()
    };
    let named = Scene {
        items: vec![fill(C), fill_with(M, |p| p.mode = Some("Multiply".into()))],
        enabler: false,
        ..Scene::default()
    };
    cases.push(case("СТ-bm-array", &array).standard_as("§11.3.5", &named));
    cases
}

/// Бриф S1-30, шаг 6 (A5): новые случаи 16 бит — двойники ошибок gs О1–О4 (Р4; шаг 0,
/// `method/s130_twins.py`), порог OPM 1 (Р6), изображения M1, M2 и в сером маски (решение
/// 2 по `stop.md`), `AIS` в выбивающих группах (M3), состояние «после маски» в выбивающей
/// группе с `/SMask /None` и без (решение 2 по ревью диффа `ifpdf-blend`, решение 1 по
/// `stop.md`). Случаи О1–О4 — «совпал» на `tiffsep` (ошибки только 16 бит), на
/// `psdcmyk16` — по стандарту с двойником и режимом gs = gs.
fn sixteen() -> Vec<Case> {
    let mut cases = Vec::new();
    let with = |items: Vec<Item>, f: &dyn Fn(&mut Scene)| {
        let mut sc = on(items);
        f(&mut sc);
        sc
    };
    // О1м: серый буфер маски (`/BC [1]`, без плашек) при режиме не Normal; двойник — Normal.
    for (mode, ca, v) in [
        ("Multiply", "0.5", 115),
        ("Multiply", "0.3", 179),
        ("Multiply", "0.8", 200),
        ("Darken", "0.5", 51),
        ("Darken", "0.8", 115),
    ] {
        let masked = |mode: &str| {
            on(vec![
                Item::Mask(
                    vec![fill_with(Col::Gray(v), |p| {
                        p.mode = Some(mode.into());
                        p.ca = Some(ca.into());
                    })],
                    Mask {
                        bc: vec!["1".into()],
                        ..Mask::default()
                    },
                ),
                fill(K),
            ])
        };
        cases.push(
            case(format!("16-О1м-{mode}-{ca}-{v}"), &masked(mode))
                .standard_psd("§11.3.6 (О1: серый буфер маски)", &masked("Normal")),
        );
    }
    // О1п: неизолированная группа в маске (Normal с плоскостью альфы группы); двойник — та
    // же заливка без обёртки.
    for (ca, v) in [("0.5", 115), ("0.3", 179), ("0.8", 51)] {
        let content = || fill_with(Col::Gray(v), |p| p.ca = Some(ca.into()));
        let masked = |wrap: bool| {
            let inner = if wrap {
                Item::Group(vec![content()], Group::default())
            } else {
                content()
            };
            on(vec![
                Item::Mask(
                    vec![inner],
                    Mask {
                        bc: vec!["1".into()],
                        ..Mask::default()
                    },
                ),
                fill(K),
            ])
        };
        cases.push(
            case(format!("16-О1п-{ca}-{v}"), &masked(true)).standard_psd(
                "§11.3.6 (О1: серый буфер маски, группа в маске)",
                &masked(false),
            ),
        );
    }
    // О1г: изолированная группа `/CS /DeviceGray` на странице без плашек (M5); двойник —
    // неиспользованное `/Separation` в ресурсах страницы.
    for (mode, ca) in [
        ("Multiply", "0.5"),
        ("Screen", "0.3"),
        ("Darken", "0.7"),
        ("Multiply", "0.2"),
        ("Darken", "0.25"),
    ] {
        let items = || {
            vec![Item::Group(
                vec![
                    fill(Col::Gray(128)),
                    fill_with(Col::Gray(77), |p| {
                        p.mode = Some(mode.into());
                        p.ca = Some(ca.into());
                    }),
                ],
                Group {
                    isolated: true,
                    cs: Some("/DeviceGray".into()),
                    ..Group::default()
                },
            )]
        };
        let twin = with(items(), &|sc| {
            sc.extra_spaces = "/CSY [/Separation /SpotX /DeviceCMYK << /FunctionType 2 \
                               /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>]"
                .into();
        });
        cases.push(
            case(format!("16-О1г-{mode}-{ca}"), &on(items()))
                .standard_psd("§11.3.6 (О1: серая группа без плашек)", &twin),
        );
    }
    // О2: маска на левой части плитки, точка отсчёта вне рамки; двойник — рамка на всю
    // плитку с тем же содержимым (GB, при которых ⌊·⌋ = ⌊·+½⌋).
    let trs = [("id", Tr::None), ("x2", Tr::Square), ("inv", Tr::Invert)];
    let mut o2 = Vec::new();
    for gb in [None, Some("0.2"), Some("0.75"), Some("1")] {
        for (tr_name, tr) in trs {
            o2.push((false, gb, tr_name, tr));
        }
    }
    for (tr_name, tr) in trs {
        o2.push((true, None, tr_name, tr));
    }
    for (alpha, gb, tr_name, tr) in o2 {
        let masked = |out: bool| {
            on(vec![
                Item::Mask(
                    vec![Item::Raw("0.6 g 0 0 3 10 re f".into())],
                    Mask {
                        alpha,
                        bc: gb.map(|g| vec![g.to_string()]).unwrap_or_default(),
                        tr,
                        out,
                        cs: Some("/DeviceGray".into()),
                        ..Mask::default()
                    },
                ),
                fill(K),
            ])
        };
        let kind = if alpha { "Alpha" } else { "Lum" };
        cases.push(
            case(
                format!("16-О2-{kind}-bc{}-{tr_name}", gb.unwrap_or("-")),
                &masked(true),
            )
            .standard_psd("§11.6.5.2 (О2: маска вне рамки)", &masked(false)),
        );
    }
    // О3: изображение K 128 с `/SMask` и `/Matte [0 0 0 1]` (c′ < m → по стандарту 0) на
    // странице с группой; двойник — K 0 без `/Matte`.
    let matted = |k: u8, matte: Option<&str>| Scene {
        page: Some(Page::default()),
        items: vec![image(Img {
            space: Some(ImgSpace::Cmyk),
            width: 16,
            height: 1,
            bits: 8,
            data: [0, 0, 0, k].repeat(16),
            smask: Some(Smask {
                width: 16,
                height: 1,
                bits: 8,
                data: (0..16).map(|i| 1 + 7 * i).collect(),
                matte: matte.map(str::to_string),
                ..Smask::default()
            }),
            ..Img::default()
        })],
        enabler: true,
        ..Scene::default()
    };
    cases.push(
        case("16-О3-matte", &matted(128, Some("[0 0 0 1]")))
            .standard_psd("§11.6.5.3 (О3: /Matte при c′ < m)", &matted(0, None)),
    );
    // О4: CMYK OPM 1 (t, 0, 0, 0) над полупрозрачной подложкой; двойник — DeviceN
    // `[/Cyan /SpotX]` (t, 0). `SpotX` на обеих страницах — заливка тоном 0 вне точки.
    let spaces = "/CSY [/Separation /SpotX /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                  /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] \
                  /CSZ [/DeviceN [/Cyan /SpotX] /DeviceCMYK {0} 0 R]";
    let program = "{pop 0.5 mul 0 0 0}";
    let tint = format!(
        "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length {} >>\n\
         stream\n{program}\nendstream",
        program.len()
    );
    for (t, ca, bca) in [
        ("0.5", "0.7", "0.5"),
        ("0.6", "0.3", "0.25"),
        ("1", "0.7", "0.25"),
        ("0.5", "0.3", "0.5"),
    ] {
        let page = |twin: bool| {
            let object = if twin {
                format!("/CSZ cs {t} 0 scn")
            } else {
                format!("{t} 0 0 0 k")
            };
            Scene {
                items: vec![
                    Item::Raw("q /CSY cs 0 scn 9 19 1 1 re f Q".into()),
                    fill_with(Col::Cmyk([77, 153, 102, 51]), |p| p.ca = Some(bca.into())),
                    Item::Raw(format!("q /Eo gs {object} 1 1 8 8 re f Q")),
                ],
                enabler: true,
                extra_gstates: format!("/Eo << /ca {ca} /op true /OP true /OPM 1 >>"),
                extra_spaces: spaces.into(),
                extra_objects: vec![tint.clone().into_bytes()],
                ..Scene::default()
            }
        };
        cases.push(
            case(format!("16-О4-{t}-{ca}-{bca}"), &page(false))
                .standard_psd("§11.7.4.2–3 (О4: нерисуемые каналы)", &page(true)),
        );
    }
    // Порог OPM 1 (Р6): подложка C 100 %, объект OPM 1 C = t под компоновщиком. При
    // t ≤ 0,5/255 gs компоненту не рисует — по стандарту (§8.6.7, §11.7.4.3) рисуется, на
    // обеих разрядностях, без режима gs; двойник — OPM 0. Выше порога — «совпал».
    for t in ["0.001", "0.0019", "0.00196", "0.002", "0.003"] {
        let page = |opm: u8| Scene {
            items: vec![
                fill(C),
                Item::Raw(format!("q /Ep gs {t} 0 0 0 k 1 1 8 8 re f Q")),
            ],
            enabler: true,
            extra_gstates: format!("/Ep << /op true /OP true /OPM {opm} >>"),
            ..Scene::default()
        };
        let c = case(format!("16-OPM1-{t}"), &page(1));
        cases.push(if ["0.002", "0.003"].contains(&t) {
            c
        } else {
            c.standard_as("§8.6.7, §11.7.4.3 (порог OPM 1)", &page(0))
        });
    }
    // M1: 16-битные изображения под компоновщиком (`ca` 0,5).
    for (name, space) in [
        ("gray", ImgSpace::Gray),
        ("rgb", ImgSpace::Rgb),
        ("cmyk", ImgSpace::Cmyk),
    ] {
        let data = pattern(
            8 * 2 * space.components() * 2,
            60 + space.components() as u32,
        );
        cases.push(case(
            format!("16-М1-{name}"),
            &on(vec![
                fill(C),
                image_with(
                    Img {
                        bits: 16,
                        data,
                        ..img(space, 8, 2, 0)
                    },
                    |p| p.ca = Some("0.5".into()),
                ),
            ]),
        ));
    }
    // M2: `/SMask` с 16-битными отсчётами; изображения в группе маски Luminosity — серое 8 и
    // 16 бит (M2), RGB и CMYK 8 и 16 бит (M2г), Indexed, Lab, Separation, DeviceN (решение
    // 2 по `stop.md`: правило — перевод цвета, как у заливки; сверка с gs).
    cases.push(case(
        "16-М2-smask16",
        &on(vec![
            fill(C),
            image(Img {
                smask: Some(Smask {
                    width: 8,
                    height: 2,
                    bits: 16,
                    data: pattern(8 * 2 * 2, 71),
                    ..Smask::default()
                }),
                ..img(ImgSpace::Cmyk, 8, 2, 70)
            }),
        ]),
    ));
    for (name, space, bits) in [
        ("gray8", ImgSpace::Gray, 8),
        ("gray16", ImgSpace::Gray, 16),
        ("rgb8", ImgSpace::Rgb, 8),
        ("rgb16", ImgSpace::Rgb, 16),
        ("cmyk8", ImgSpace::Cmyk, 8),
        ("cmyk16", ImgSpace::Cmyk, 16),
        ("indexed8", ImgSpace::Indexed, 8),
        ("sep8", ImgSpace::SepA, 8),
        ("sep16", ImgSpace::SepA, 16),
        ("devicen8", ImgSpace::SpotsAb, 8),
        ("devicen16", ImgSpace::SpotsAb, 16),
    ] {
        let seed = 80 + cases.len() as u32;
        let n = 8 * 2 * space.components() * usize::from(bits / 8);
        let mut data = pattern(n, seed);
        if space == ImgSpace::Indexed {
            data.iter_mut().for_each(|x| *x %= 4);
        }
        let mut c = case(
            format!("16-М2-в-маске-{name}"),
            &on(vec![
                fill(C),
                Item::Mask(
                    vec![image(Img {
                        bits,
                        data,
                        ..img(space, 8, 2, 0)
                    })],
                    Mask::default(),
                ),
                fill(K),
            ]),
        );
        // RGB, CMYK и DeviceN 16 бит в маске на 8 битах расходятся с gs (пробел 8-битного
        // движка, строка очереди) — только `psdcmyk16`. Lab в маске расходится на обеих
        // разрядностях — случаев нет (`measurements.md`, шаг 6).
        c.sixteen_only = matches!(name, "rgb8" | "rgb16" | "cmyk8" | "cmyk16" | "devicen16");
        cases.push(c);
    }
    // M3: дробная форма (`AIS`) в выбивающих группах.
    for (name, text) in [
        ("стр-K-0.5", "page[K]; f(C); g[g[f(M); I AIS ca 0.5]; I K]"),
        ("стр-K-0.3", "page[K]; f(C); g[g[f(M); I AIS ca 0.3]; ¬I K]"),
        ("стр-0.5", "page[]; f(C); g[g[f(M); I AIS ca 0.5]; I K]"),
        ("стр-0.3", "page[]; f(C); g[g[f(M); I AIS ca 0.3]; ¬I K]"),
        (
            "вложенные-0.5",
            "page[K]; f(C); g[g[f(M); I K AIS ca 0.5]; K]",
        ),
        (
            "вложенные-0.7",
            "page[K]; f(C); g[g[f(M); ¬I K AIS ca 0.7]; K]",
        ),
    ] {
        cases.push(case(format!("16-М3-{name}"), &scene::parse(text)));
    }
    // Состояние «после маски» (Н3, правило `after_mask`): маска, затем объекты в выбивающей
    // группе — без `/SMask /None`, с ним, и маска под `q … Q` с `/SMask /None` после `Q`
    // и без него (gs снимает состояние только `/SMask /None`).
    let mask = || {
        Item::Mask(
            vec![fill_with(Col::Gray(215), |p| p.ca = Some("0.9".into()))],
            Mask::default(),
        )
    };
    let knockout = |inner: Vec<Item>| {
        on(vec![
            fill(M),
            Item::Group(
                inner,
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        ])
    };
    let c_half = || fill_with(C, |p| p.ca = Some("0.5".into()));
    let y_burn = || {
        fill_with(Col::Cmyk([0, 0, 255, 0]), |p| {
            p.mode = Some("ColorBurn".into())
        })
    };
    let y_half = || fill_with(Col::Cmyk([0, 0, 255, 0]), |p| p.ca = Some("0.5".into()));
    let after: [(&str, Vec<Item>); 6] = [
        ("маска", vec![mask(), c_half(), y_burn()]),
        ("маска-none", vec![mask(), c_half(), Item::NoMask, y_burn()]),
        (
            "маска-q",
            vec![
                Item::Raw("q".into()),
                mask(),
                c_half(),
                Item::Raw("Q".into()),
                y_burn(),
            ],
        ),
        (
            "маска-q-none",
            vec![
                Item::Raw("q".into()),
                mask(),
                c_half(),
                Item::Raw("Q".into()),
                Item::NoMask,
                y_burn(),
            ],
        ),
        ("маска-normal", vec![mask(), c_half(), y_half()]),
        (
            "маска-q-none-normal",
            vec![
                Item::Raw("q".into()),
                mask(),
                c_half(),
                Item::Raw("Q".into()),
                Item::NoMask,
                y_half(),
            ],
        ),
    ];
    for (name, inner) in after {
        cases.push(case(format!("16-после-{name}"), &knockout(inner)));
    }
    cases
}

/// A3, отношение: неиспользуемый `/ca 0.99` на странице без группы с CMYK-заливками без
/// оверпринта — те же пластины, что без него (компоновщик в краске = прямой путь).
#[test]
fn unused_alpha_is_invisible() {
    for dpi in [72, 300] {
        let items = || vec![fill(C), fill(X), fill(K50)];
        let with = Scene {
            items: items(),
            enabler: true,
            ..Scene::default()
        };
        let without = Scene {
            items: items(),
            enabler: false,
            ..Scene::default()
        };
        let a = ours(&scene::pdf(&with), &common::gs_options(dpi))
            .unwrap()
            .0;
        let b = ours(&scene::pdf(&without), &common::gs_options(dpi))
            .unwrap()
            .0;
        assert_eq!(plates_hash(&a), plates_hash(&b), "{dpi} dpi");
    }
}

/// A7: два рендера и рендер в четырёх потоках — одни хеши и одна работа.
#[test]
fn deterministic() {
    let cases: Vec<Case> = section15().into_iter().take(40).collect();
    let run = |c: &Case| {
        let doc = open(&c.pdf);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &common::gs_options(150))
            .map(|r| (plates_hash(&to_gsref(&r.plates)), r.spent))
            .map_err(|e| e.to_string())
    };
    let first: Vec<_> = cases.iter().map(run).collect();
    let second: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .chunks(10)
            .map(|chunk| s.spawn(move || chunk.iter().map(run).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    assert_eq!(first, second);
}

/// A10 (бриф S1-30, Р12): 16-битный рендер 20 случаев A5 (семейства шага 6 с масками,
/// выбиванием, оверпринтом, `/Matte`) — три повтора подряд и параллельный прогон в 8
/// потоках дают одни хеши пластин и один `Spent` (со счётом О1–О11).
#[test]
fn deterministic16() {
    let cases: Vec<Case> = sixteen().into_iter().step_by(3).take(20).collect();
    assert_eq!(cases.len(), 20);
    let run = |c: &Case| {
        let doc = open(&c.pdf);
        let page = doc.page(1).unwrap().unwrap();
        let mut options = common::gs_options(72);
        options.bits = Bits::Sixteen;
        render(&doc, &page, &options)
            .map(|r| (plates_hash(&to_gsref(&r.plates)), r.spent))
            .map_err(|e| e.to_string())
    };
    let first: Vec<_> = cases.iter().map(run).collect();
    for _ in 0..2 {
        let again: Vec<_> = cases.iter().map(run).collect();
        assert_eq!(first, again, "повтор");
    }
    let parallel: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .chunks(cases.len().div_ceil(8))
            .map(|chunk| s.spawn(move || chunk.iter().map(run).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    assert_eq!(first, parallel, "параллельный прогон");
    assert!(first.iter().all(Result::is_ok), "{first:?}");
}

/// Пластины выдаются 8-битными плоскостями буфера (вывод на месте, Р4).
#[test]
fn plates_are_eight_bit() {
    let doc = open(&scene::pdf(&scene::parse("f(C); f(M, ca 0.5)")));
    let page = doc.page(1).unwrap().unwrap();
    let r = render(&doc, &page, &common::gs_options(72)).unwrap();
    assert!(
        r.plates
            .planes
            .iter()
            .all(|p| matches!(p.samples, Samples::U8(_)))
    );
}

/// Откат: правило, флаг, случай.
type Row = (&'static str, fn(&mut ifpdf_render::Rollback), &'static str);

/// Откаты рендера (бриф A3): правило выключено — хеш случая при 72 dpi не равен хешу
/// файла (эталону gs или своему по стандарту), без gs.
#[test]
fn rollbacks() {
    let file = read_file();
    let cases = all();
    let rows: [Row; 6] = [
        (
            "включение по ресурсам → по нарисованному",
            |r| r.by_drawn = true,
            "V2",
        ),
        (
            "/BM массивом — не признак → признак",
            |r| r.array_sign = true,
            "V8",
        ),
        (
            "/CS неизолированной игнорируется → действует",
            |r| r.nonisolated_space = true,
            "G2",
        ),
        (
            "под маской — альфа группы → альфа объекта",
            |r| r.mask_object_alpha = true,
            "§15-MK12",
        ),
        (
            "ICCBased с op — плашка сохраняется → выбивается",
            |r| r.process_no_overprint = true,
            "ОП-icc-плашка",
        ),
        (
            "текст TK — выбивающая группа → без неё",
            |r| r.no_text_group = true,
            "Т-tk-перекрытие",
        ),
    ];
    let mut bad = Vec::new();
    for (rule, set, name) in rows {
        let case = cases.iter().find(|c| c.name == name).expect(name);
        let key = format!("{name}\ttiffsep\t72");
        let (_, _, want) = file
            .get(&key)
            .unwrap_or_else(|| panic!("{key}: нет строки; {HINT}"));
        let mut options = common::gs_options(72);
        // S1-50 C9: the gs rule of the page group `/CS` (only with transparency in the
        // resources), else a page group turns the compositor on by itself and hides the
        // rollbacks of the compositor decision (V2).
        options.color_gs = ifpdf_render::ColorGs::NONE.with(ColorKind::PageCs);
        set(&mut options.rollback);
        let got = ours(&case.pdf, &options).map(|(r, _)| plates_hash(&r));
        match got {
            Ok(hash) if hash != *want => {}
            other => bad.push(format!("{rule} ({name}): откат не ловится: {other:?}")),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Откат стенда по именам (бриф S1-39, Р6; `PDFE_STAND_ROLLBACK`): пустая строка и пустые
/// имена — без отката; неизвестное имя — ошибка с ним; имя флага задачи ставит его.
#[test]
fn stand_rollback_names() {
    for empty in ["", " ", ",", " , "] {
        let rollback = ifpdf_render::Rollback::from_stand(empty).unwrap();
        assert_eq!(rollback, ifpdf_render::Rollback::default());
        assert!(rollback.stand_names().is_empty());
    }
    let error = ifpdf_render::Rollback::from_stand("нет_такого").unwrap_err();
    assert!(error.contains("'нет_такого'"), "{error}");
    let error =
        ifpdf_render::Rollback::from_stand("pattern_b_stroke_alone,нет_такого").unwrap_err();
    assert!(error.contains("'нет_такого'"), "{error}");
    // Р1: имя поля ставит его флаг.
    let rollback = ifpdf_render::Rollback::from_stand(" pattern_b_stroke_alone ,").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            pattern_b_stroke_alone: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["pattern_b_stroke_alone"]);
    // Р2: флаг режима gs.
    let rollback = ifpdf_render::Rollback::from_stand("gs_pattern_keeps_op").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            gs_pattern_keeps_op: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["gs_pattern_keeps_op"]);
    // Р3.
    let rollback = ifpdf_render::Rollback::from_stand("gs_pattern_uncut").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            gs_pattern_uncut: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["gs_pattern_uncut"]);
    // Р4.
    let rollback = ifpdf_render::Rollback::from_stand("gs_single_paint").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            gs_single_paint: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["gs_single_paint"]);
}

/// Ворота стенда (бриф S1-39, Р6; ревью диффа посадки 1, Ж1) — [`ifpdf_render::gs_mode_gate`]
/// в режиме стандарта: запись `pdf.by_standard` вида вне [`ifpdf_render::GS_MODE_RECORDS`]
/// ворот не открывает; тонкая обводка по стандарту — вид `stroke`; каждая запись списка
/// выдаётся рендером на своём случае (и список случаев покрывает весь список видов).
#[test]
fn gs_mode_gate_kinds() {
    let cases = all();
    let named = |name: &str| {
        cases
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("{name}"))
            .pdf
            .clone()
    };
    let gate = |pdf: &[u8], dpi: u32| {
        let doc = open(pdf);
        let page = doc.page(1).expect("страница 1").expect("страница");
        let r = render(&doc, &page, &common::gs_options(dpi)).expect("рендер");
        let records = r
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_color::BY_STANDARD)
            .count();
        (ifpdf_render::gs_mode_gate(&r), records)
    };
    // Запись вида без правила режима gs (М4 при плашках) — ворот нет.
    let (open_gate, records) = gate(&named("Из-оп-режим-плашка-icc-Luminosity"), 72);
    assert!(records > 0, "ждали запись pdf.by_standard");
    assert_eq!(open_gate, (0, vec![]));
    // Тонкая обводка по стандарту (S1-24) без записей списка.
    let ((count, kinds), _) = gate(&thin_pattern_b(true), 72);
    assert!(count > 0, "ждали счёт обводок");
    assert_eq!(kinds, ["stroke"]);
    // Каждая запись списка — на своём случае (виды S1-40 — на его случаях
    // `IMAGES_OP_MASK` и `case1`).
    let own: &[(&str, &str)] = &[
        ("image_smask_op_space", "Из-р-31"),
        ("image_smask_op_mode", "С1-main-own-A-op-mul"),
        ("image_state_mask_op", "Из-р-09"),
        ("pattern_group", "Б-op-normal-ca"),
        ("pattern_mask_cut", "Б-срез-маска-multiply"),
        ("double_paint", "Б-двойной-две"),
    ];
    let listed: Vec<&str> = ifpdf_render::GS_MODE_RECORDS
        .iter()
        .map(|r| r.code)
        .collect();
    let mut covered: Vec<&str> = own.iter().map(|(code, _)| *code).collect();
    // Узоры-плитки (бриф S1-49, посадка 3): TT 1 вне режима постоянного шага при дробном
    // шаге (`BBox` 5,3 × 10,3, шаг 10,3, 72 dpi; сцены — `tests/tiling.rs`).
    covered.push("tiling_tt1_spacing");
    let mut tiling = Pdf::new("0 0 200 100", "/Pattern cs /P scn 0 0 200 100 re f");
    tiling.resources = "/Pattern << /P 5 0 R >>".into();
    tiling.objects.push(stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5.3 10.3] \
         /XStep 10.3 /YStep 10.3 /Resources << >>",
        b"1 0 0 0 k 0 0 3 3 re f",
    ));
    let ((count, kinds), _) = gate(&tiling.bytes(), 72);
    assert!(
        count > 0 && kinds.contains(&"tiling_tt1_spacing"),
        "узор-плитка: ждали вид tiling_tt1_spacing, вышло {count} {kinds:?}"
    );
    // Узоры-плитки под компоновщиком (бриф S1-49, посадка 3): перекрытие плиток при `ca
    // 0.5` у заливки, ресурсы узора пусты (`tiling_overlap_alpha`) и с `ca 0.5`
    // (`tiling_inherit_alpha`); сцены — `tests/tiling.rs`, `ALPHA_RECORDS`.
    for (code, res) in [
        ("tiling_overlap_alpha", ""),
        ("tiling_inherit_alpha", "/ExtGState << /U << /ca 0.5 >> >>"),
    ] {
        covered.push(code);
        let mut alpha = Pdf::new("0 0 200 100", "/S gs /Pattern cs /P scn 0 0 200 100 re f");
        alpha.resources = "/Pattern << /P 5 0 R >> /ExtGState << /S << /ca 0.5 >> >>".into();
        alpha.objects.push(stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 30 10] \
                 /XStep 20 /YStep 20 /Resources << {res} >>"
            ),
            b"1 0 0 0 k 0 0 30 10 re f",
        ));
        let ((count, kinds), _) = gate(&alpha.bytes(), 72);
        assert!(
            count > 0 && kinds.contains(&code),
            "узор-плитка: ждали вид {code}, вышло {count} {kinds:?}"
        );
    }
    // Цвет-узор в начале ячейки того же объекта (бриф S1-73 П1, Т6; сцена t6s —
    // `tests/tiling.rs`): вид `pattern_nested` — по счёту `Spent::pattern_nested`, запись с
    // числом в список не входит.
    let mut nested = Pdf::new("0 0 100 100", "1 0 0 0 k /F0 Do");
    nested.resources = "/XObject << /F0 5 0 R >>".into();
    let form = |res: &str, content: &[u8]| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {res} >>"),
            content,
        )
    };
    nested.objects.push(form(
        "/Pattern << /P 7 0 R >> /XObject << /Fm 6 0 R >>",
        b"/Pattern cs /P scn /Fm Do",
    ));
    nested.objects.push(form(
        "/Pattern << /P 7 0 R >>",
        b"/Pattern cs /P scn 0 0 100 100 re f",
    ));
    nested.objects.push(stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources << >>",
        b"0 0 5 5 re f",
    ));
    let doc = open(&nested.bytes());
    let page = doc.page(1).expect("страница 1").expect("страница");
    let r = render(&doc, &page, &common::gs_options(72)).expect("рендер");
    assert!(r.spent.pattern_nested > 0, "ждали счёт Т6");
    assert_eq!(
        ifpdf_render::gs_mode_gate(&r),
        (r.spent.pattern_nested, vec!["pattern_nested"])
    );
    // `TK` set by `gs` inside a text object (brief S1-73-P3, D2; scene t5_in): kind
    // `tk_in_text` by the count `Spent::tk_in_text`, like `pattern_nested`.
    let doc = open(&t5::scene("t5_in"));
    let page = doc.page(1).expect("page 1").expect("page");
    let r = render(&doc, &page, &common::gs_options(72)).expect("render");
    assert!(r.spent.tk_in_text > 0, "expected the T4 count");
    assert_eq!(
        ifpdf_render::gs_mode_gate(&r),
        (r.spent.tk_in_text, vec!["tk_in_text"])
    );
    assert_eq!(listed, covered, "у каждого вида списка — свой случай");
    for (code, name) in own {
        let ((count, kinds), _) = gate(&named(name), 72);
        assert!(
            count > 0 && kinds.contains(code),
            "{name}: ждали вид {code}, вышло {count} {kinds:?}"
        );
    }
}

/// Мягкие маски, которых компоновщик не строит: форма маски без `/Group` (жалоба gs: маска
/// игнорируется); и белая маска с `/CS` группы маски CIE — до S1-40 не строилась (`R10+`),
/// с S1-40 (бриф Р4: профиль `/CS` маски не применяется, как gs) строится и равна двойнику.
/// Каждая — внутри группы с `ca` и `/BM` и внутри группы другой маски; двойник — та же
/// сцена без этой маски.
fn skipped_masks() -> Vec<(String, bool, Scene, Scene)> {
    let white = || vec![fill(Col::Gray(255))];
    let broken = [
        (
            "без-group",
            true,
            Mask {
                no_group: true,
                ..Mask::default()
            },
        ),
        (
            "cie",
            false,
            Mask {
                cs: Some("[/CalGray << /WhitePoint [0.9505 1 1.089] >>]".into()),
                ..Mask::default()
            },
        ),
    ];
    let mut out = Vec::new();
    for (name, gs, mask) in broken {
        let in_group = |with: bool| {
            let mut inner = Vec::new();
            if with {
                inner.push(Item::Mask(white(), mask.clone()));
            }
            inner.push(fill_with(M, |p| p.ca = Some("0.6".into())));
            Scene {
                items: vec![
                    fill(C),
                    Item::Group(
                        inner,
                        Group {
                            ca: Some("0.5".into()),
                            mode: Some("Multiply".into()),
                            ..Group::default()
                        },
                    ),
                    fill_with(K50, |p| p.ca = Some("0.3".into())),
                ],
                enabler: true,
                ..Scene::default()
            }
        };
        out.push((
            format!("группа-{name}"),
            gs,
            in_group(true),
            in_group(false),
        ));
        let in_mask = |with: bool| {
            let mut inner = Vec::new();
            if with {
                inner.push(Item::Mask(white(), mask.clone()));
            }
            inner.push(fill(Col::Gray(128)));
            Scene {
                items: vec![fill(C), Item::Mask(inner, Mask::default()), fill(K)],
                enabler: true,
                ..Scene::default()
            }
        };
        out.push((format!("маска-{name}"), gs, in_mask(true), in_mask(false)));
    }
    out
}

/// Пропущенная маска не трогает внешнюю область: «черновик» сцены с ней равен рендеру
/// двойника без неё (поправка координатора к WIP 8afbf420: выход из пропущенной области
/// маски снимал запись внешней группы или маски).
#[test]
fn skipped_mask_keeps_outer_region() {
    let mut bad = Vec::new();
    for (name, _, with, without) in skipped_masks() {
        for dpi in [72, 150] {
            let mut draft = common::gs_options(dpi);
            draft.draft = true;
            let got = ours(&scene::pdf(&with), &draft).map(|(r, _)| plates_hash(&r));
            let want =
                ours(&scene::pdf(&without), &common::gs_options(dpi)).map(|(r, _)| plates_hash(&r));
            match (got, want) {
                (Ok(got), Ok(want)) if got == want => {}
                (got, want) => {
                    bad.push(format!("{name} {dpi} dpi: с маской {got:?}, без {want:?}"))
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// То же против gs: маску без `/Group` gs игнорирует с жалобой — «черновик» равен эталону.
#[test]
fn skipped_mask_matches_gs() {
    if !gs_ready("skipped_mask_matches_gs") {
        return;
    }
    let cache = cache();
    let inputs = Temp::new("transparency-skipped");
    let mut bad = Vec::new();
    for (name, gs, with, _) in skipped_masks() {
        if !gs {
            continue;
        }
        let pdf = scene::pdf(&with);
        let mut draft = common::gs_options(72);
        draft.draft = true;
        let own = ours(&pdf, &draft).map(|(r, _)| plates_hash(&r));
        let input = input(&inputs.0, &name, &pdf);
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
        recipe.profiles = Some(Set::Gsref.recipe());
        let reference = {
            let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
            gsref::reference(&cache, &input, 1, &recipe)
        };
        match (own, reference) {
            (Ok(own), Ok((r, complaint))) => {
                if !complaint {
                    bad.push(format!("{name}: gs без жалобы"));
                }
                if own != plates_hash(&r) {
                    bad.push(format!("{name}: свой {own}, gs {}", plates_hash(&r)));
                }
            }
            (own, reference) => bad.push(format!(
                "{name}: свой {own:?}, gs {:?}",
                reference.map(|(_, c)| c)
            )),
        }
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    assert!(bad.is_empty(), "{kept}{}", bad.join("\n"));
}

/// Ревью диффа шага 4, п. 5: связь буфера группы не строится (профиль ICC группы без
/// тегов) — группа остаётся в пространстве родителя, вид `R10+`; «черновик» — `Ok`, а не
/// ошибка страницы (без правки — `Limit` `links`: каждая заливка в группе строила связь
/// к битому профилю).
#[test]
fn unlinked_group_space_is_unmodeled() {
    let mut icc = vec![0u8; 132];
    icc[0..4].copy_from_slice(&132u32.to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(b"RGB ");
    icc[20..24].copy_from_slice(b"XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..72].copy_from_slice(&63190u32.to_be_bytes());
    icc[72..76].copy_from_slice(&65536u32.to_be_bytes());
    icc[76..80].copy_from_slice(&54061u32.to_be_bytes());
    let mut pdf = Pdf::new("0 0 10 20", "/F Do");
    pdf.resources = "/XObject << /F 6 0 R >>".into();
    pdf.objects = vec![
        stream("/N 3", &icc),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
             /Group << /S /Transparency /I true /CS [/ICCBased 5 0 R] >>",
            "0 0 0 1 k 1 1 8 8 re f 1 0 0 0 k 2 2 4 4 re f".as_bytes(),
        ),
    ];
    let bytes = pdf.bytes();
    match ours(&bytes, &common::gs_options(72)) {
        Err(Error::NotReady(missing)) => {
            assert!(
                missing.iter().any(|m| m.task == "R10+ (S1-20)"),
                "{missing:?}"
            )
        }
        other => panic!("ждали NotReady R10+, вышло {:?}", other.map(|_| "Ok")),
    }
    let mut draft = common::gs_options(72);
    draft.draft = true;
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    let r = render(&doc, &page, &draft).expect("«черновик» — Ok");
    assert!(
        r.skipped.iter().any(|m| m.task == "R10+ (S1-20)"),
        "{:?}",
        r.skipped
    );
}

/// Бриф S1-30, Р8 (было — ревью диффа шага 4 S1-20, п. 1: при 16 битах `NotReady`): при
/// 16 битах мягкая маска рисуется компоновщиком и без «черновика»; «черновик» ничего не
/// пропускает и даёт тот же рендер; маска действует — рендер не равен сцене без неё.
/// Совпадение с gs — строки `psdcmyk16` в `transparency.tsv`.
#[test]
fn sixteen_bit_soft_mask() {
    let with = scene::pdf(&scene::parse("f(C); s[f(G[0])]; f(M, out)"));
    let without = scene::pdf(&scene::parse("f(C); f(M, out)"));
    for dpi in [72, 150] {
        let mut o = common::gs_options(dpi);
        o.bits = Bits::Sixteen;
        let run = |pdf: &[u8], o: &Options| {
            let doc = open(pdf);
            let page = doc.page(1).unwrap().unwrap();
            render(&doc, &page, o).expect("16 бит — Ok")
        };
        let a = run(&with, &o);
        assert!(a.skipped.is_empty(), "{:?}", a.skipped);
        let hash = plates_hash(&to_gsref(&a.plates));
        let c = run(&without, &o);
        assert_ne!(
            hash,
            plates_hash(&to_gsref(&c.plates)),
            "{dpi} dpi: маска действует"
        );
        o.draft = true;
        let b = run(&with, &o);
        assert!(b.skipped.is_empty(), "{:?}", b.skipped);
        assert_eq!(
            hash,
            plates_hash(&to_gsref(&b.plates)),
            "{dpi} dpi: «черновик»"
        );
    }
}

/// Таблицы `/TR` (бриф S1-30, решение 7 по ревью диффа `ifpdf-blend`): `ifpdf-color` на
/// функциях PDF id, x², 1 − x и без ключа = модель `ifpdf-blend` на тех же функциях в
/// замкнутом виде — 8 бит, 256 узлов (прежняя таблица, `research/27` §8.4), и 16 бит,
/// 257 узлов (§19.9).
#[test]
fn transfer_tables_match_model() {
    use ifpdf_blend::{D8, D16, Depth};
    type Transfer = (&'static str, fn(f32) -> f32);
    let functions: [Transfer; 3] = [
        ("/C0 [0] /C1 [1] /N 1", |x| x),
        ("/C0 [0] /C1 [1] /N 2", |x| x * x),
        ("/C0 [1] /C1 [0] /N 1", |x| 1.0 - x),
    ];
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] >>".to_string(),
    ];
    for (body, _) in &functions {
        objects.push(format!("<< /FunctionType 2 /Domain [0 1] {body} >>"));
    }
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f\r\n", objects.len() + 1).as_bytes(),
    );
    for o in &offsets {
        pdf.extend_from_slice(format!("{o:010} 00000 n\r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    let doc = open(&pdf);
    let planes = ifpdf_color::planes(
        &ifpdf_content::Inks::default(),
        &ifpdf_color::Limits::default(),
    )
    .expect("плоскости");
    let mut converter =
        ifpdf_color::Converter::new(&doc, &planes, &ifpdf_color::Options::default())
            .expect("переводчик");
    assert_eq!(converter.transfer(None).unwrap(), Some(D8::identity()));
    assert_eq!(converter.transfer16(None).unwrap(), Some(D16::identity()));
    for (i, (body, f)) in functions.iter().enumerate() {
        let id = ifpdf_model::ObjId {
            num: 4 + i as u32,
            r#gen: 0,
        };
        let value = doc.value(id).unwrap().expect("функция");
        assert_eq!(
            converter.transfer(Some(&value)).unwrap(),
            Some(D8::transfer_table(f)),
            "8 бит, {body}"
        );
        assert_eq!(
            converter.transfer16(Some(&value)).unwrap(),
            Some(D16::transfer_table(f)),
            "16 бит, {body}"
        );
    }
}

/// Ревью диффа шага 4, п. 6: «черновик» с жалобой gs компоновщика (группа мягкой маски
/// без `/Group`) пишет её в `repairs` кодом `pdf.gs_repair`.
#[test]
fn draft_reports_compositor_repair() {
    for (name, gs, with, _) in skipped_masks() {
        if !gs {
            continue;
        }
        let doc = open(&scene::pdf(&with));
        let page = doc.page(1).unwrap().unwrap();
        let mut o = common::gs_options(72);
        o.draft = true;
        let r = render(&doc, &page, &o).expect("«черновик» — Ok");
        assert!(
            r.repairs.iter().any(|w| w.code == "pdf.gs_repair"
                && w.text
                    .starts_with("compositor: soft mask group without /Group")),
            "{name}: {:?}",
            r.repairs
        );
    }
}

/// Страница 10 × 10 pt: плашка `SpotA` (Separation, запасное DeviceCMYK, тип 2), признаки
/// прозрачности в `ExtGState`, изолированная выбивающая форма `F` и маска `SM`.
fn spot_page(content: &str) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 10 10", content);
    pdf.resources = "/ExtGState << /H << /ca 0.5 >> /M << /ca 0.5 /BM /Multiply >> \
        /D << /BM /Difference >> /SM << /SMask << /S /Luminosity /G 6 0 R >> >> >> \
        /ColorSpace << /A [/Separation /SpotA /DeviceCMYK 5 0 R] >> /XObject << /F 7 0 R >>"
        .into();
    pdf.objects = vec![
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.7 0.3 0.1] /N 1 >>".to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            b"0.2 g 0 0 5 10 re f 0.8 g 5 0 5 10 re f",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
             /Group << /S /Transparency /I true /K true >> \
             /Resources << /ExtGState << /D << /BM /Difference >> /H << /ca 0.5 >> >> \
             /ColorSpace << /A [/Separation /SpotA /DeviceCMYK 5 0 R] >> >>",
            b"/A cs 0.5 scn 1 1 8 8 re f /D gs /A cs 0.5 scn 3 3 4 4 re f \
              /H gs 0 0.5 0 0 k 2 2 6 6 re f",
        ),
    ];
    pdf.bytes()
}

/// Прозрачность и плашка → эквиваленты и композит (поручение координатора при rebase на
/// S1-16): при включённом компоновщике пластины идут из его буфера (вывод на месте, Р4) и
/// доходят до `Plane::equivalent` и композита. На macOS с gs: эквиваленты = числам
/// `%%SeparationColor` `tiffsep`, пластины = эталону, композит — `tiff_composite` от
/// пластин и их `Plane::equivalent`, как в операции `separate` (её файл = этой функции —
/// A4 S1-16, `ifpdf-separate/tests/files.rs`), — = композиту gs побайтно.
#[test]
fn spots_reach_equivalents_and_composite() {
    if !gs_ready("spots_reach_equivalents_and_composite") {
        return;
    }
    let pages = [
        (
            "плашка-difference",
            spot_page("/A cs 0.5 scn 0 0 10 10 re f /D gs /A cs 0.5 scn 2 2 6 6 re f"),
        ),
        (
            "плашка-multiply-над-cmyk",
            spot_page("0.2 0.4 0.6 0.1 k 0 0 10 10 re f /M gs /A cs 1 scn 2 2 6 6 re f"),
        ),
        (
            "плашка-в-выбивающей-группе",
            spot_page("/A cs 1 scn 0 0 10 10 re f /H gs /F Do"),
        ),
        (
            "плашка-под-маской",
            spot_page("0.3 0 0 0 k 0 0 10 10 re f /SM gs /A cs 1 scn 1 1 8 8 re f"),
        ),
    ];
    let cache = cache();
    let inputs = Temp::new("transparency-spots");
    let mut bad = Vec::new();
    for (name, pdf) in pages {
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        let enabled = ifpdf_render::compositor_enabled(&doc, &page, true, &Default::default());
        if !matches!(enabled, Ok(true)) {
            bad.push(format!("{name}: компоновщик не включён: {enabled:?}"));
            continue;
        }
        let rendered = match render(&doc, &page, &common::gs_options(72)) {
            Ok(rendered) => rendered,
            Err(e) => {
                bad.push(format!("{name}: рендер {e}"));
                continue;
            }
        };
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
        recipe.profiles = Some(Set::Gsref.recipe());
        let input = input(&inputs.0, name, &pdf);
        let reference = {
            let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
            gsref::reference_full(&cache, &input, 1, &recipe)
        };
        let (reference, composite) = match reference {
            Ok((reference, _)) => match reference.composite.clone() {
                Some(composite) => (reference, composite),
                None => {
                    bad.push(format!("{name}: у эталона нет композита"));
                    continue;
                }
            },
            Err(e) => {
                bad.push(format!("{name}: нет эталона gs: {e:?}"));
                continue;
            }
        };
        let planes = &rendered.plates.planes;
        let ours: Vec<Option<[u16; 4]>> = planes[4..].iter().map(|p| p.equivalent).collect();
        let theirs: Vec<Option<[u16; 4]>> = composite.colors.iter().map(|c| Some(*c)).collect();
        if ours.is_empty() || ours != theirs {
            bad.push(format!(
                "{name}: эквиваленты {ours:?}, %%SeparationColor {theirs:?}"
            ));
            continue;
        }
        if plates_hash(&to_gsref(&rendered.plates)) != plates_hash(&reference) {
            bad.push(format!("{name}: пластины ≠ gs"));
            continue;
        }
        let mut inks = Vec::new();
        for plane in planes {
            match (&plane.samples, plane.equivalent) {
                (Samples::U8(values), Some(equivalent)) => inks.push((
                    ifpdf_plates::Ink::U8(values),
                    ifpdf_plates::Equivalent(equivalent),
                )),
                _ => bad.push(format!("{name}: пластина {:?} без эквивалента", plane.name)),
            }
        }
        let (w, h) = (rendered.plates.width, rendered.plates.height);
        let tiff = ifpdf_plates::tiff_composite(
            w,
            h,
            &inks,
            72,
            ifpdf_plates::TiffCompression::Lzw,
            1 << 32,
        )
        .expect("композит");
        let (w, h, cmyk) = gsref::read::tiff_composite(&tiff, 1 << 32).expect("TIFF композита");
        if (w, h) != (composite.width, composite.height) || cmyk != composite.cmyk {
            let diff = cmyk
                .iter()
                .zip(&composite.cmyk)
                .filter(|(a, b)| a != b)
                .count();
            bad.push(format!("{name}: композит ≠ gs, байтов {diff}"));
        }
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    assert!(bad.is_empty(), "{kept}{}", bad.join("\n"));
}

// ---------- изображения в компоновщике (шаг 5а) ----------

/// Отсчёты: `n` байт узором зерна `seed`.
fn pattern(n: usize, seed: u32) -> Vec<u8> {
    let mut rng = Lcg2(u64::from(seed) * 7919 + 17);
    (0..n).map(|_| rng.byte()).collect()
}

/// Изображение `w` × `h`, 8 бит, отсчёты узором.
fn img(space: ImgSpace, w: u32, h: u32, seed: u32) -> Img {
    Img {
        space: Some(space),
        width: w,
        height: h,
        bits: 8,
        data: pattern((w * h) as usize * space.components(), seed),
        ..Img::default()
    }
}

/// Рампа маски `w` × `h`, 8 бит: по строкам от 0 до 255.
fn ramp(w: u32, h: u32) -> Smask {
    let n = (w * h) as usize;
    Smask {
        width: w,
        height: h,
        bits: 8,
        data: (0..n).map(|i| (i * 255 / (n - 1).max(1)) as u8).collect(),
        ..Smask::default()
    }
}

fn image(i: Img) -> Item {
    Item::Image(Box::new(i), Fill::default())
}

fn image_with(i: Img, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Image(Box::new(i), p)
}

fn on(items: Vec<Item>) -> Scene {
    Scene {
        items,
        enabler: true,
        ..Scene::default()
    }
}

/// Из — изображения в компоновщике по правилам `research/27` (§7.2, §7.3, §8.6, §9.4) и
/// брифа (Р7, Р8): альфа и режим на каждый пиксель, маска состояния — изолированная
/// группа, своя `/SMask` и `/Matte`, `/Mask` потоком и ключом, трафарет, оверпринт,
/// изображение в группе маски (подгонка мягкой маски), отказы `R10+`.
fn images() -> Vec<Case> {
    let mut cases = Vec::new();
    let half = |p: &mut Fill| p.ca = Some("0.5".into());
    let cmyk = img(ImgSpace::Cmyk, 4, 4, 1);
    let gray = img(ImgSpace::Gray, 4, 4, 2);
    let rgb = img(ImgSpace::Rgb, 4, 4, 3);
    let with_smask = |mut i: Img, sm: Smask| {
        i.smask = Some(sm);
        i
    };
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("Из-{name}"), &sc));
    add("ca", on(vec![fill(C), image_with(cmyk.clone(), half)]));
    add(
        "multiply",
        on(vec![
            fill(C),
            image_with(gray.clone(), |p| p.mode = Some("Multiply".into())),
        ]),
    );
    add(
        "screen-rgb",
        on(vec![
            fill(X),
            image_with(rgb.clone(), |p| {
                p.mode = Some("Screen".into());
                p.ca = Some("0.7".into());
            }),
        ]),
    );
    add(
        "luminosity",
        on(vec![
            fill(X),
            image_with(cmyk.clone(), |p| p.mode = Some("Luminosity".into())),
        ]),
    );
    add(
        "ais",
        on(vec![
            fill(C),
            image_with(cmyk.clone(), |p| {
                p.ca = Some("0.4".into());
                p.ais = true;
            }),
        ]),
    );
    add(
        "icc",
        on(vec![fill(M), image_with(img(ImgSpace::Icc, 3, 5, 4), half)]),
    );
    add(
        "indexed",
        on(vec![
            fill(M),
            image_with(img(ImgSpace::Indexed, 4, 4, 5), |p| {
                p.mode = Some("Darken".into());
            }),
        ]),
    );
    add(
        "sep-op",
        on(vec![
            fill(X),
            image_with(img(ImgSpace::SepA, 4, 4, 6), |p| {
                p.op = true;
                p.ca = Some("0.6".into());
            }),
        ]),
    );
    add(
        "cmyk-op-spot",
        on(vec![
            fill(Col::SepA(200)),
            image_with(cmyk.clone(), |p| {
                p.op = true;
                p.opm = Some(1);
            }),
        ]),
    );
    add(
        "op-multiply",
        on(vec![
            fill(C),
            image_with(gray.clone(), |p| {
                p.op = true;
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    let group = |items: Vec<Item>, f: fn(&mut Group)| {
        let mut g = Group::default();
        f(&mut g);
        Item::Group(items, g)
    };
    add(
        "knockout",
        on(vec![
            fill(C),
            group(
                vec![
                    fill_with(M, half),
                    image_with(cmyk.clone(), |p| p.ca = Some("0.6".into())),
                ],
                |g| g.knockout = true,
            ),
        ]),
    );
    add(
        "isolated",
        on(vec![
            fill(C),
            group(
                vec![image_with(gray.clone(), |p| {
                    p.mode = Some("Multiply".into())
                })],
                |g| {
                    g.isolated = true;
                    g.ca = Some("0.7".into());
                },
            ),
        ]),
    );
    let state_mask = |content: Vec<Item>| Item::Mask(content, Mask::default());
    add(
        "маска-состояния",
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(150))]),
            image_with(cmyk.clone(), |p| p.mode = Some("Multiply".into())),
        ]),
    );
    // Изолированная группа под маской состояния (§7.2): фон во всех каналах, `ca` и
    // Multiply — без изоляции расходится с gs.
    add(
        "маска-состояния-ca-multiply",
        on(vec![
            fill(Col::Cmyk([129, 71, 120, 56])),
            state_mask(vec![fill(Col::Gray(150))]),
            image_with(cmyk.clone(), |p| {
                p.mode = Some("Multiply".into());
                p.ca = Some("0.778".into());
            }),
        ]),
    );
    add(
        "маска-состояния-ca",
        on(vec![
            fill(Col::SepA(120)),
            state_mask(vec![fill(Col::Gray(200))]),
            image_with(gray.clone(), half),
        ]),
    );
    add(
        "smask",
        on(vec![fill(C), image(with_smask(cmyk.clone(), ramp(4, 4)))]),
    );
    add(
        "smask-ca-multiply",
        on(vec![
            fill(C),
            image_with(with_smask(cmyk.clone(), ramp(4, 4)), |p| {
                p.ca = Some("0.5".into());
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    add(
        "smask-грубая",
        on(vec![fill(M), image(with_smask(rgb.clone(), ramp(2, 2)))]),
    );
    add(
        "smask-тонкая",
        on(vec![fill(M), image(with_smask(gray.clone(), ramp(7, 5)))]),
    );
    let bits = |b: u8, data: Vec<u8>| Smask {
        width: 4,
        height: 4,
        bits: b,
        data,
        ..Smask::default()
    };
    add(
        "smask-1бит",
        on(vec![
            fill(C),
            image(with_smask(
                cmyk.clone(),
                bits(1, vec![0xa0, 0x50, 0xf0, 0x30]),
            )),
        ]),
    );
    add(
        "smask-16бит",
        on(vec![
            fill(C),
            image(with_smask(cmyk.clone(), bits(16, pattern(32, 9)))),
        ]),
    );
    add(
        "smask-decode",
        on(vec![
            fill(C),
            image(with_smask(
                gray.clone(),
                Smask {
                    decode: Some("[1 0]".into()),
                    ..ramp(4, 4)
                },
            )),
        ]),
    );
    let k128 = Img {
        space: Some(ImgSpace::Cmyk),
        width: 4,
        height: 4,
        bits: 8,
        data: [0, 0, 0, 128].repeat(16),
        ..Img::default()
    };
    let matte = |m: &str| Smask {
        matte: Some(m.into()),
        ..ramp(4, 4)
    };
    add(
        "matte-cmyk",
        on(vec![image(with_smask(k128.clone(), matte("[0 0 0 0]")))]),
    );
    // Ревью диффа шага 5а, пп. 5–6, 8: `/Matte` в содержимом маски — `R10+`; 16-битное
    // серое в группе маски; `/ImageMask false` в словаре `/SMask`.
    add(
        "smask-imagemask-false",
        on(vec![
            fill(C),
            image(with_smask(
                cmyk.clone(),
                Smask {
                    extra: Some("/ImageMask false".into()),
                    ..ramp(4, 4)
                },
            )),
        ]),
    );
    add(
        "16бит-в-маске",
        on(vec![
            fill(C),
            Item::Mask(
                vec![image(Img {
                    bits: 16,
                    data: pattern(4 * 4 * 2, 41),
                    ..img(ImgSpace::Gray, 4, 4, 41)
                })],
                Mask::default(),
            ),
            fill(K),
        ]),
    );
    add(
        "16бит-ca",
        on(vec![
            fill(C),
            image_with(
                Img {
                    bits: 16,
                    data: pattern(4 * 4 * 4 * 2, 13),
                    ..cmyk.clone()
                },
                half,
            ),
        ]),
    );
    add(
        "matte-icc",
        on(vec![
            fill(C),
            image(with_smask(
                img(ImgSpace::Icc, 4, 4, 14),
                matte("[0.5 0.2 1]"),
            )),
        ]),
    );
    add(
        "matte-cmyk-k",
        on(vec![
            fill(C),
            image(with_smask(cmyk.clone(), matte("[0 0 0 1]"))),
        ]),
    );
    add(
        "matte-ca",
        on(vec![
            fill(C),
            image_with(with_smask(cmyk.clone(), matte("[0.2 0 0.5 0]")), |p| {
                p.ca = Some("0.6".into());
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    add(
        "matte-gray",
        on(vec![fill(C), image(with_smask(gray.clone(), matte("[1]")))]),
    );
    add(
        "matte-rgb",
        on(vec![
            fill(C),
            image(with_smask(rgb.clone(), matte("[1 1 1]"))),
        ]),
    );
    add(
        "mask-поток",
        on(vec![
            fill(C),
            image_with(
                Img {
                    mask: Some((4, 4, vec![0x90, 0x60, 0xf0, 0x00])),
                    ..cmyk.clone()
                },
                half,
            ),
        ]),
    );
    add(
        "mask-ключ",
        on(vec![
            fill(C),
            image_with(
                Img {
                    color_key: Some("[0 120]".into()),
                    ..gray.clone()
                },
                |p| p.mode = Some("Multiply".into()),
            ),
        ]),
    );
    let stencil = |col: Col| Img {
        stencil: Some(col),
        width: 4,
        height: 4,
        bits: 1,
        data: vec![0x50, 0xa0, 0x30, 0xc0],
        ..Img::default()
    };
    add(
        "трафарет-ca",
        on(vec![fill(C), image_with(stencil(K), half)]),
    );
    add(
        "трафарет-плашка-op",
        on(vec![
            fill(X),
            image_with(stencil(Col::SepA(255)), |p| {
                p.op = true;
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    add(
        "трафарет-opm1",
        on(vec![
            fill(C),
            image_with(stencil(Col::Cmyk([0, 200, 0, 0])), |p| {
                p.op = true;
                p.opm = Some(1);
                p.ca = Some("0.5".into());
            }),
        ]),
    );
    add(
        "smask-op",
        on(vec![
            fill(C),
            image_with(with_smask(img(ImgSpace::Cmyk, 4, 4, 11), ramp(4, 4)), |p| {
                p.op = true;
            }),
        ]),
    );
    add(
        "в-маске",
        on(vec![
            fill(C),
            state_mask(vec![image(gray.clone())]),
            fill(K),
        ]),
    );
    add(
        "в-маске-smask",
        on(vec![
            fill(C),
            state_mask(vec![image(with_smask(gray.clone(), ramp(4, 4)))]),
            fill(K),
        ]),
    );
    add(
        "в-маске-тонкое",
        on(vec![
            fill(C),
            state_mask(vec![image(Img {
                cm: Some("0.6 0 0 7.3 3.2 0.4".into()),
                ..gray.clone()
            })]),
            fill(K),
        ]),
    );
    add(
        "трафарет-под-маской",
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(170))]),
            image_with(
                Img {
                    cm: Some("6.3 0 0 7.1 0.4 0.3".into()),
                    ..stencil(M)
                },
                half,
            ),
        ]),
    );
    add(
        "форма-под-маской",
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(220))]),
            group(
                vec![image(Img {
                    cm: Some("7.3 0 0 5.4 0.2 0.7".into()),
                    ..cmyk.clone()
                })],
                |g| g.isolated = true,
            ),
        ]),
    );
    add(
        "smask-тонкая-рамка",
        on(vec![
            fill(C),
            image(Img {
                cm: Some("5.3 0 0 6.7 0.3 0.6".into()),
                ..with_smask(cmyk.clone(), ramp(3, 3))
            }),
        ]),
    );
    add(
        "smask-поворот",
        on(vec![
            fill(C),
            image_with(
                Img {
                    cm: Some("5 3 -3 5 3 0".into()),
                    ..with_smask(cmyk.clone(), ramp(4, 4))
                },
                half,
            ),
        ]),
    );
    add(
        "smask-обтравка",
        on(vec![
            fill(C),
            image(Img {
                clip: Some("0 0 5 6 re".into()),
                ..with_smask(rgb.clone(), ramp(4, 4))
            }),
        ]),
    );
    add(
        "интерполяция",
        on(vec![
            fill(C),
            image_with(
                Img {
                    interpolate: true,
                    ..img(ImgSpace::Gray, 2, 2, 12)
                },
                half,
            ),
        ]),
    );
    add(
        "группа-страницы-rgb",
        Scene {
            page: Some(Page {
                cs: Some("/DeviceRGB".into()),
                ..Page::default()
            }),
            ..on(vec![
                fill(C),
                image_with(with_smask(cmyk.clone(), ramp(4, 4)), half),
            ])
        },
    );
    // Отказы `R10+`: своя маска под маской состояния (Р8), трафарет с покрытием фильтра.
    // Своя `/SMask` отменяет `/Mask` и маску состояния (ISO 32000-1, табл. 89): двойник
    // — то же без `/Mask`; изображение до маски состояния.
    let own = with_smask(cmyk.clone(), ramp(4, 4));
    let with_mask = Img {
        mask: Some((4, 4, vec![0x90, 0x60, 0xf0, 0x00])),
        ..own.clone()
    };
    let with_key = Img {
        color_key: Some("[0 120 0 255 0 255 0 255]".into()),
        ..own.clone()
    };
    for (name, masked) in [("smask-и-mask", with_mask), ("smask-и-ключ", with_key)] {
        cases.push(
            case(format!("Из-{name}"), &on(vec![fill(C), image(masked)])).standard_as(
                "ISO 32000-1, табл. 89, SMask: /Mask не действует",
                &on(vec![fill(C), image(own.clone())]),
            ),
        );
    }
    cases.push(case(
        "Из-smask-под-маской",
        &on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(128))]),
            image(own.clone()),
        ]),
    ));
    cases.push(
        case(
            "Из-smask-под-маской-и-заливка",
            &on(vec![
                fill(C),
                state_mask(vec![fill(Col::Gray(128))]),
                image(own.clone()),
                fill_with(K50, half),
            ]),
        )
        .standard_as(
            "ISO 32000-1, табл. 89, SMask: маска состояния у следующих объектов",
            &on(vec![
                fill(C),
                image(own.clone()),
                state_mask(vec![fill(Col::Gray(128))]),
                fill_with(K50, half),
            ]),
        ),
    );
    cases.push(
        case(
            "Из-matte-в-маске",
            &on(vec![
                fill(C),
                Item::Mask(
                    vec![image(with_smask(
                        img(ImgSpace::Rgb, 4, 4, 9),
                        Smask {
                            matte: Some("[0.9 0.1 0.4]".into()),
                            ..ramp(4, 4)
                        },
                    ))],
                    Mask::default(),
                ),
                fill(K),
            ]),
        )
        .expect(Expect::NotReady("R10+ (S1-20)")),
    );
    // `/Mask` (потоком или ключом) отменяет маску состояния (ISO 32000-1 §11.6.4.3).
    let stream_mask = Img {
        mask: Some((4, 4, vec![0x90, 0x60, 0xf0, 0x00])),
        ..cmyk.clone()
    };
    let key_mask = Img {
        color_key: Some("[0 120 0 255 0 255 0 255]".into()),
        ..cmyk.clone()
    };
    for (name, masked) in [("mask", stream_mask.clone()), ("ключ", key_mask)] {
        cases.push(
            case(
                format!("Из-{name}-под-маской-состояния"),
                &on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(128))]),
                    image(masked.clone()),
                ]),
            )
            .standard_as(
                "ISO 32000-1 §11.6.4.3: /Mask отменяет маску состояния",
                &on(vec![fill(C), image(masked)]),
            ),
        );
    }
    // М1 для `/Mask` и ландшафта (ревью диффа шага 5а, п. 2): `/Mask` в группе под маской
    // с дробной `cm` и поворотом; своя `/SMask` с поворотом.
    let in_masked_group = |inner: Item| {
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(200))]),
            Item::Group(vec![inner], Group::default()),
        ])
    };
    for (name, cm) in [
        ("дробь", "7.3 0 0 6.1 0.35 0.65"),
        ("поворот", "0 7.3 -6.1 0 7 0.4"),
    ] {
        cases.push(case(
            format!("Из-mask-в-группе-под-маской-{name}"),
            &in_masked_group(image(Img {
                cm: Some(cm.into()),
                ..stream_mask.clone()
            })),
        ));
    }
    cases.push(case(
        "Из-smask-ландшафт",
        &on(vec![
            fill(C),
            image(Img {
                cm: Some("0 7.3 -6.1 0 7 0.4".into()),
                ..own.clone()
            }),
        ]),
    ));
    // `op` и режим не Normal вне пространств оверпринта §9.1 — заливки и изображение
    // (М4). Фон во всех четырёх каналах и `ca` 0,778 — откат «без М4» расходится с gs
    // (`measurements.md`, шаг 5а).
    let back = Col::Cmyk([129, 71, 120, 56]);
    for (name, col, space) in [
        ("icc", Col::Icc([200, 40, 90]), Some(ImgSpace::Icc)),
        ("rgb", Col::Rgb([30, 200, 120]), Some(ImgSpace::Rgb)),
        ("lab", Col::Lab([60, 20, -30]), None),
        ("cmyk", Col::Cmyk([20, 200, 0, 30]), Some(ImgSpace::Cmyk)),
    ] {
        for mode in ["Multiply", "Screen", "Luminosity"] {
            let set = |p: &mut Fill| {
                p.op = true;
                p.mode = Some(mode.into());
                p.ca = Some("0.778".into());
            };
            let top = || fill_with(col.clone(), set);
            cases.push(case(
                format!("Из-оп-режим-{name}-{mode}"),
                &on(vec![fill(back.clone()), fill_with(X, half), top()]),
            ));
            if let Some(space) = space {
                cases.push(case(
                    format!("Из-оп-режим-изобр-{name}-{mode}"),
                    &on(vec![
                        fill(back.clone()),
                        image_with(img(space, 5, 6, 38), set),
                    ]),
                ));
            }
            let spots = case(
                format!("Из-оп-режим-плашка-{name}-{mode}"),
                &on(vec![fill(Col::SepA(180)), fill_with(X, half), top()]),
            );
            // При плашках вне пространств оверпринта — по стандарту (§11.7.4.3, табл.
            // 149): временная неизолированная группа; двойник — явная группа формы с тем
            // же `/BM` и `ca`, внутри — объект с `op`.
            let explicit = |inner: Item| {
                Item::Group(
                    vec![inner],
                    Group {
                        ca: Some("0.778".into()),
                        mode: Some(mode.into()),
                        ..Group::default()
                    },
                )
            };
            // Luminosity заливки над этим фоном у gs и по стандарту совпадает; на 16 битах —
            // и у Lab (`BY_STANDARD_SAME16`).
            let luminosity16 = mode == "Luminosity";
            cases.push(
                if name == "cmyk" || (mode == "Luminosity" && name != "lab") {
                    spots
                } else {
                    let spots = spots.standard_as(
                        "ISO 32000-1 §11.7.4.3, табл. 149: временная группа при плашках",
                        &on(vec![
                            fill(Col::SepA(180)),
                            fill_with(X, half),
                            explicit(fill_with(col.clone(), |p| p.op = true)),
                        ]),
                    );
                    if luminosity16 {
                        spots.on_psd(Expect::Match)
                    } else {
                        spots
                    }
                },
            );
            if let Some(space) = space.filter(|_| name != "cmyk") {
                let image_spots = case(
                    format!("Из-оп-режим-изобр-плашка-{name}-{mode}"),
                    &on(vec![
                        fill(Col::SepA(180)),
                        image_with(img(space, 5, 6, 38), set),
                    ]),
                )
                .standard_as(
                    "ISO 32000-1 §11.7.4.3, табл. 149: временная группа при плашках",
                    &on(vec![
                        fill(Col::SepA(180)),
                        explicit(image_with(img(space, 5, 6, 38), |p| p.op = true)),
                    ]),
                );
                cases.push(if luminosity16 {
                    image_spots.on_psd(Expect::Match)
                } else {
                    image_spots
                });
            }
        }
    }
    for (name, space) in [("sep", ImgSpace::SepA), ("indexed", ImgSpace::Indexed)] {
        cases.push(
            case(
                format!("Из-matte-{name}"),
                &on(vec![
                    fill(C),
                    image(with_smask(img(space, 4, 4, 15), matte("[0.5]"))),
                ]),
            )
            .expect(Expect::NotReady("R10+ (S1-20)")),
        );
    }
    cases.push(
        case(
            "Из-трафарет-интерполяция",
            &on(vec![
                fill(C),
                image_with(
                    Img {
                        interpolate: true,
                        ..stencil(K)
                    },
                    half,
                ),
            ]),
        )
        .expect(Expect::NotReady("R10+ (S1-20)")),
    );
    cases
}

/// Из-р — изображения случайно (зерно 4006): пространство, размер, своя маска и
/// `/Matte`, `ca`, режим, оверпринт, группа, маска состояния.
/// А4 брифа S1-40: случаи семейства изображений с `op` под маской, где стандарт
/// расходится с gs, — вид записи режима gs (Р1а, Р3); у прочих с `op` под маской стандарт
/// = gs (замер с gs 10.08.0, `measurements.md`).
const IMAGES_OP_MASK: &[(&str, &str)] = &[
    ("Из-р-09", "image_state_mask_op"),
    ("Из-р-14", "image_state_mask_op"),
    ("Из-р-31", "image_smask_op_space"),
];

fn family_images() -> Vec<Case> {
    let mut rng = Lcg2(4006);
    // Бриф S1-40, А4: `op` у изображения под маской — своим зерном (поток `rng` прежний).
    let mut op_rng = Lcg2(4040);
    let spaces = [
        ImgSpace::Gray,
        ImgSpace::Rgb,
        ImgSpace::Cmyk,
        ImgSpace::SepA,
        ImgSpace::Icc,
        ImgSpace::Indexed,
    ];
    let mut cases = Vec::new();
    for i in 0..40u32 {
        let space = *rng.pick(&spaces);
        let (w, h) = (1 + rng.below(6) as u32, 1 + rng.below(6) as u32);
        let mut im = img(space, w, h, 100 + i);
        let smask = rng.below(3) == 0;
        let state = !smask && rng.below(4) == 0;
        if smask {
            let (sw, sh) = (1 + rng.below(6) as u32, 1 + rng.below(6) as u32);
            let mut sm = Smask {
                width: sw,
                height: sh,
                bits: 8,
                data: pattern((sw * sh) as usize, 200 + i),
                ..Smask::default()
            };
            let matte_space = !matches!(space, ImgSpace::SepA | ImgSpace::Indexed);
            if rng.below(3) == 0 && matte_space {
                let m: Vec<String> = (0..space.components())
                    .map(|_| format!("{:.3}", rng.below(1001) as f64 / 1000.0))
                    .collect();
                sm.matte = Some(format!("[{}]", m.join(" ")));
            }
            im.smask = Some(sm);
        }
        if rng.below(4) == 0 {
            im.cm = Some(format!(
                "{} {} {} {} {} {}",
                3 + rng.below(6),
                rng.below(3),
                rng.below(3),
                3 + rng.below(6),
                rng.below(2),
                rng.below(2)
            ));
        }
        let ca = (rng.below(2) == 0).then(|| rng.ca());
        let mode = (rng.below(2) == 0).then(|| rng.pick(&MODES).to_string());
        // `op` без маски — из прежнего потока `rng`; под своей `/SMask` или маской состояния
        // — своим зерном `op_rng` (бриф S1-40, А4: отказ `R10+` снят).
        let op = !smask && !state && rng.below(4) == 0;
        let back = rng.color(!op || space != ImgSpace::SepA);
        let op = op || ((smask || state) && op_rng.below(2) == 0);
        let mut items = vec![fill(back)];
        if state {
            items.push(Item::Mask(
                vec![fill(Col::Gray(rng.byte()))],
                Mask::default(),
            ));
        }
        let picture = image_with(im, |p| {
            p.ca = ca;
            p.mode = mode;
            p.op = op;
        });
        if rng.below(4) == 0 {
            let mut g = Group {
                isolated: rng.below(2) == 0,
                knockout: rng.below(2) == 0,
                ..Group::default()
            };
            if rng.below(2) == 0 {
                g.ca = Some(rng.ca());
            }
            items.push(Item::Group(
                vec![
                    fill_with(rng.cmyk(), |p| p.ca = Some("0.5".into())),
                    picture,
                ],
                g,
            ));
        } else {
            items.push(picture);
        }
        let mut c = case(format!("Из-р-{i:02}"), &on(items));
        // А4: режим gs = gs и у изображения с `op` под маской.
        if op && (smask || state) {
            c = c.gs_mode_as_gs();
        }
        if let Some((_, code)) = IMAGES_OP_MASK.iter().find(|(name, _)| c.name == *name) {
            c = c.expect(Expect::StandardRec(code));
        }
        cases.push(c);
    }
    cases
}

// ---------- Бриф S1-40: изображение и трафарет с `op` под маской (А1–А3) ----------

/// Строка синтетики S1-40: пространство изображения, маска (`own` — своя `/SMask`,
/// `state` — мягкая маска состояния, `""` — нет), запись `ExtGState`, вид (`img` —
/// изображение, `stencil` — трафарет, `fill` — заливки, `form` — изображение в форме без
/// `/Group`, `formgrp` — с `/Group`).
struct S140Row {
    space: String,
    mask: &'static str,
    gs: String,
    what: &'static str,
}

const S140_GS: &str = "/OP true /op true /OPM 1";
const S140_NOOP: &str = "/OP false /op false";

/// Разбор имени строки, как `ROWS` у `docs/tasks/S1-40/method/case1_syn.py`.
fn s140_row(name: &str) -> S140Row {
    let row = |space: &str, mask, gs: &str, what| S140Row {
        space: space.into(),
        mask,
        gs: gs.into(),
        what,
    };
    let base = name
        .strip_prefix("tr-")
        .or_else(|| name.strip_prefix("trp-"))
        .unwrap_or(name);
    let base = base
        .strip_suffix("-niso")
        .or_else(|| base.strip_suffix("-ko"))
        .or_else(|| base.strip_suffix("-matte"))
        .unwrap_or(base);
    match base {
        "own-K-op-opm0" => return row("K", "own", "/OP true /op true /OPM 0", "img"),
        "sm-stencilA-op" => return row("A", "state", S140_GS, "stencil"),
        "sm-stencilM-op" => return row("M", "state", S140_GS, "stencil"),
        "nomask-stencilM-op" => return row("M", "", S140_GS, "stencil"),
        "own-A-op-ca05" => return row("A", "own", "/OP true /op true /OPM 1 /ca 0.5", "img"),
        "sm-fillA-op" if name.starts_with("tr-") => return row("A", "", S140_GS, "fill"),
        "sm-fillA-op" => return row("A", "state", S140_GS, "fill"),
        "sm-fillK-op" => return row("K", "state", S140_GS, "fill"),
        "sm-form-A-op" => return row("A", "state", S140_GS, "form"),
        "sm-formgrp-A-op" => return row("A", "state", S140_GS, "formgrp"),
        _ => {}
    }
    // own|sm|nomask - пространство - op|noop [- режим]
    let mut parts = base.split('-');
    let mask = match parts.next() {
        Some("own") => "own",
        Some("sm") => "state",
        _ => "",
    };
    let space = parts.next().expect("пространство");
    let op = if parts.next() == Some("op") {
        S140_GS
    } else {
        S140_NOOP
    };
    let mode = match parts.next() {
        Some("mul") => " /BM /Multiply",
        Some("dark") => " /BM /Darken",
        Some("screen") => " /BM /Screen",
        Some("lum") => " /BM /Luminosity",
        _ => "",
    };
    row(space, mask, &format!("{op}{mode}"), "img")
}

const S140_TINT: [u8; 7] = [0, 128, 255, 0, 128, 255, 255];
const S140_MASK: [u8; 7] = [255, 255, 255, 128, 128, 128, 0];

/// Профиль ICC Gray γ 1,0 (как `gray_icc()` замера; не профиль рецепта).
fn s140_gray_icc() -> Vec<u8> {
    let be = |v: u32| v.to_be_bytes();
    let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let desc = {
        let text = b"S1-40 gray gamma 1\0";
        let mut d = b"desc".to_vec();
        d.extend([0; 4]);
        d.extend(be(text.len() as u32));
        d.extend(text);
        d.extend([0; 4 + 4 + 3 + 67]);
        d
    };
    let xyz = |x: f64, y: f64, z: f64| {
        let mut d = b"XYZ ".to_vec();
        d.extend([0; 4]);
        for v in [x, y, z] {
            d.extend(fixed(v));
        }
        d
    };
    let mut trc = b"curv".to_vec();
    trc.extend([0; 4]);
    trc.extend(be(1));
    trc.extend(256u16.to_be_bytes());
    trc.extend([0; 2]);
    let mut cprt = b"text".to_vec();
    cprt.extend([0; 4]);
    cprt.extend(b"PD\0\0");
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc),
        (b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (b"kTRC", trc),
        (b"cprt", cprt),
    ];
    let count = tags.len() as u32;
    let off = 128 + 4 + 12 * tags.len();
    let (mut table, mut body) = (Vec::new(), Vec::new());
    for (sig, mut data) in tags {
        while data.len() % 4 != 0 {
            data.push(0);
        }
        table.extend_from_slice(sig);
        table.extend(be((off + body.len()) as u32));
        table.extend(be(data.len() as u32));
        body.extend(data);
    }
    let size = off + body.len();
    let mut head = be(size as u32).to_vec();
    head.extend([0; 4]);
    head.extend([2, 0x10, 0, 0]);
    head.extend(b"mntrGRAYXYZ ");
    for v in [2026u16, 1, 1, 0, 0, 0] {
        head.extend(v.to_be_bytes());
    }
    head.extend(b"acsp");
    head.extend([0; 24]);
    head.extend([0; 4]);
    for v in [0.9642, 1.0, 0.8249] {
        head.extend(fixed(v));
    }
    head.extend([0; 4 + 16 + 28]);
    assert_eq!(head.len(), 128);
    head.extend(be(count));
    head.extend(table);
    head.extend(body);
    head
}

/// Объекты страницы S1-40 (номер → тело) и запись PDF (как `mk.py`: свободные номера — `f`).
fn s140_write(
    objects: &BTreeMap<u32, Vec<u8>>,
    size: (u32, u32),
    content: &str,
    resources: &str,
) -> Vec<u8> {
    let mut all = objects.clone();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    all.insert(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
    all.insert(
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources {resources} /Contents 4 0 R >>",
            size.0, size.1
        )
        .into_bytes(),
    );
    all.insert(4, stream("", content.as_bytes()));
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = BTreeMap::new();
    for (n, body) in &all {
        offsets.insert(*n, out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let max = *all.keys().last().unwrap_or(&4);
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", max + 1).as_bytes());
    for n in 1..=max {
        match offsets.get(&n) {
            Some(o) => out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            max + 1
        )
        .as_bytes(),
    );
    out
}

/// Пространство изображения строки (`space_objects` замера): ссылка или имя и 7 отсчётов;
/// нужные объекты — в `extra`.
fn s140_space(sp: &str, extra: &mut BTreeMap<u32, Vec<u8>>) -> (String, Vec<u8>) {
    let t1 = S140_TINT.to_vec();
    let cmyk: Vec<u8> = S140_TINT.iter().flat_map(|&t| [0, 0, 0, t]).collect();
    let gray: Vec<u8> = S140_TINT.iter().map(|&t| 255 - t).collect();
    let rgb: Vec<u8> = S140_TINT
        .iter()
        .flat_map(|&t| [255, 255 - t, 255 - t])
        .collect();
    let wide: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
    let icc = |sp: &str| -> Option<(u32, Vec<u8>, u8)> {
        Some(match sp {
            "IR" => (22, SRGB.to_vec(), 3),
            "IW" => (23, wide.to_vec(), 3),
            "IK" => (24, ISOCOATED.to_vec(), 4),
            "IP" => (25, PSO.to_vec(), 4),
            "IG" => (26, GREY.to_vec(), 1),
            "IG1" => (27, s140_gray_icc(), 1),
            _ => return None,
        })
    };
    let put_icc = |extra: &mut BTreeMap<u32, Vec<u8>>, sp: &str| -> (u32, u8) {
        let (num, data, n) = icc(sp).expect("профиль");
        let alt = match n {
            1 => "/DeviceGray",
            3 => "/DeviceRGB",
            _ => "/DeviceCMYK",
        };
        extra.insert(num, stream(&format!("/N {n} /Alternate {alt}"), &data));
        (num, n)
    };
    if icc(sp).is_some() {
        let (num, n) = put_icc(extra, sp);
        let data = match n {
            1 => gray,
            3 => rgb,
            _ => cmyk,
        };
        return (format!("[/ICCBased {num} 0 R]"), data);
    }
    let lut = |f: &dyn Fn(u8) -> Vec<u8>| -> Vec<u8> { (0..=255u8).flat_map(f).collect() };
    match sp {
        "XK" => {
            extra.insert(28, stream("", &lut(&|i| vec![0, 0, 0, i])));
            ("[/Indexed /DeviceCMYK 255 28 0 R]".into(), t1)
        }
        "XR" => {
            extra.insert(29, stream("", &lut(&|i| vec![255, 255 - i, 255 - i])));
            ("[/Indexed /DeviceRGB 255 29 0 R]".into(), t1)
        }
        "XG" => {
            extra.insert(30, stream("", &lut(&|i| vec![255 - i])));
            ("[/Indexed /DeviceGray 255 30 0 R]".into(), t1)
        }
        "XN" => {
            extra.insert(31, stream("", &lut(&|i| vec![i, 255 - i])));
            ("[/Indexed 13 0 R 255 31 0 R]".into(), t1)
        }
        "XIG" | "XIK" => {
            let (num, n) = put_icc(extra, &sp[1..]);
            let (at, data) = if n == 1 {
                (32, lut(&|i| vec![255 - i]))
            } else {
                (33, lut(&|i| vec![0, 0, 0, i]))
            };
            extra.insert(at, stream("", &data));
            (format!("[/Indexed [/ICCBased {num} 0 R] 255 {at} 0 R]"), t1)
        }
        "XA" => {
            extra.insert(19, stream("", &lut(&|i| vec![i])));
            ("[/Indexed 10 0 R 255 19 0 R]".into(), t1)
        }
        "A" => ("10 0 R".into(), t1),
        "B" => ("11 0 R".into(), t1),
        "C" => ("12 0 R".into(), t1),
        "Bk" => ("15 0 R".into(), t1),
        "N" => (
            "13 0 R".into(),
            S140_TINT.iter().flat_map(|&t| [t, 255 - t]).collect(),
        ),
        "NMK" => (
            "16 0 R".into(),
            S140_TINT.iter().flat_map(|&t| [t, t]).collect(),
        ),
        "K" | "M" => ("/DeviceCMYK".into(), cmyk),
        "G" => ("/DeviceGray".into(), gray),
        "R" => ("/DeviceRGB".into(), rgb),
        "CG" => (
            "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 1 >>]".into(),
            gray,
        ),
        "CR" => ("[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]".into(), rgb),
        "L" => (
            "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]".into(),
            S140_TINT
                .iter()
                .flat_map(|&t| [255 - t, 128, 128])
                .collect(),
        ),
        _ => panic!("пространство {sp}"),
    }
}

/// Страница синтетики S1-40 (`build` замера) со строками `names`; `kind` — набор (`main`,
/// `nospot`, `spaces`, `trans`: фон); `matte` — `/Matte` своей маски (`[…]` как есть).
/// Отличие от замера: выбивающая форма строки `-ko` берёт ресурсы без форм (у замера — с
/// собой самой: gs на странице из одной этой строки жалуется на круговую ссылку и
/// изображение не рисует).
fn s140_pdf(kind: &str, names: &[&str], matte: Option<&str>) -> Vec<u8> {
    const H: u32 = 24;
    let n = names.len() as u32;
    let height = 20 + n * H;
    let sep = |name: &str, alt: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [{alt}] /N 1 >>]"
        )
        .into_bytes()
    };
    let mut extra: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    extra.insert(10, sep("SpotA", "0 0.6 1 0"));
    extra.insert(11, sep("SpotB", "1 0.86 0.2 0.1"));
    extra.insert(12, sep("SpotC", "0 0 0 1"));
    extra.insert(
        13,
        b"[/DeviceN [/SpotA /SpotC] /DeviceCMYK 14 0 R]".to_vec(),
    );
    extra.insert(15, sep("Black", "0 0 0 1"));
    extra.insert(
        14,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ add 0 0 0 4 -1 roll }",
        ),
    );
    extra.insert(
        16,
        b"[/DeviceN [/Magenta /Black] /DeviceCMYK 17 0 R]".to_vec(),
    );
    extra.insert(
        17,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 3 1 roll 0 exch }",
        ),
    );
    let matte_key = matte.map_or(String::new(), |m| format!(" /Matte {m}"));
    extra.insert(
        20,
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 7 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray{matte_key}"
            ),
            &S140_MASK,
        ),
    );
    extra.insert(
        21,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /CS \
             /DeviceGray >>",
            b"1 g 0 0 0.428571 1 re f 0.5 g 0.428571 0 0.428571 1 re f 0 g 0.857143 0 \
              0.142857 1 re f",
        ),
    );
    let mut gsd: Vec<(String, String)> = vec![("GOP".into(), "<< /OP true /op true >>".into())];
    let mut xo: Vec<(String, String)> = Vec::new();
    let band = n * H;
    let mut content = match kind {
        "nospot" => format!("q 0.5 0 0 0 k 10 10 180 {band} re f Q\n"),
        "trans" => {
            gsd.push(("GH".into(), "<< /ca 0.5 >>".into()));
            String::new()
        }
        _ => format!(
            "q 0.5 0 0 0 k 10 10 180 {band} re f /GOP gs /CA cs 0.7 scn 10 10 180 {band} re f \
             /CB cs 0.4 scn 10 10 180 {band} re f Q\n"
        ),
    };
    let mut obj = 40u32;
    for (i, name) in names.iter().enumerate() {
        let i = i as u32;
        let S140Row {
            space: sp,
            mask,
            gs: g,
            what,
        } = s140_row(name);
        let sp = sp.as_str();
        let y = 10 + (n - 1 - i) * H;
        let (space, data) = s140_space(sp, &mut extra);
        let gd = if mask == "state" {
            format!("{g} /SMask << /Type /Mask /S /Luminosity /G 21 0 R >>")
        } else {
            g
        };
        gsd.push((format!("G{i}"), format!("<< {gd} >>")));
        let mut row = if what == "fill" {
            let fill: String = S140_TINT
                .iter()
                .enumerate()
                .map(|(k, &t)| {
                    let col = if sp == "A" {
                        format!("/CA cs {} scn", fmt(f64::from(t) / 255.0))
                    } else {
                        format!("0 0 0 {} k", fmt(f64::from(t) / 255.0))
                    };
                    format!("{col} {} 0 {} 1 re f ", fmt(k as f64 / 7.0), fmt(1.0 / 7.0))
                })
                .collect();
            format!("q 140 0 0 16 20 {y} cm /G{i} gs {fill}Q\n")
        } else {
            let (head, data) = if what == "stencil" {
                (
                    "/Type /XObject /Subtype /Image /Width 7 /Height 1 /BitsPerComponent 1 \
                     /ImageMask true"
                        .to_string(),
                    vec![0u8],
                )
            } else {
                (
                    format!(
                        "/Type /XObject /Subtype /Image /Width 7 /Height 1 /BitsPerComponent 8 \
                         /ColorSpace {space}{}",
                        if mask == "own" { " /SMask 20 0 R" } else { "" }
                    ),
                    data,
                )
            };
            extra.insert(obj, stream(&head, &data));
            xo.push((format!("I{i}"), format!("{obj} 0 R")));
            obj += 1;
            let mut draw = format!("/I{i} Do");
            if what == "form" || what == "formgrp" {
                let grp = if what == "formgrp" {
                    " /Group << /S /Transparency >>"
                } else {
                    ""
                };
                extra.insert(
                    obj,
                    stream(
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 1 1]{grp} /Resources 8 0 R"
                        ),
                        format!("/I{i} Do").as_bytes(),
                    ),
                );
                xo.push((format!("F{i}"), format!("{obj} 0 R")));
                obj += 1;
                draw = format!("/F{i} Do");
            }
            let fill = match (what, sp) {
                ("stencil", "M") => "0 1 0 0 k ",
                ("stencil", _) => "/CA cs 1 scn ",
                _ => "",
            };
            format!("q 140 0 0 16 20 {y} cm /G{i} gs {fill}{draw} Q\n")
        };
        if name.ends_with("-ko") {
            extra.insert(
                obj,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [10 {y} 190 {}] /Group << /S \
                         /Transparency /I false /K true >> /Resources 8 0 R",
                        y + 20
                    ),
                    row.as_bytes(),
                ),
            );
            xo.push((format!("F{i}"), format!("{obj} 0 R")));
            obj += 1;
            row = format!("/F{i} Do\n");
        }
        let back_color = if *name == "tr-own-R-op" {
            "/CA cs 0.5 scn"
        } else {
            "0.5 0 0 0 k"
        };
        let back = format!("q /GH gs {back_color} 10 {y} 180 20 re f Q\n");
        if name.starts_with("tr-") {
            let iso = if name.ends_with("-niso") {
                "false"
            } else {
                "true"
            };
            extra.insert(
                obj,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [10 {y} 190 {}] /Group << /S \
                         /Transparency /I {iso} >> /Resources 7 0 R",
                        y + 20
                    ),
                    format!("{back}{row}").as_bytes(),
                ),
            );
            xo.push((format!("T{i}"), format!("{obj} 0 R")));
            obj += 1;
            row = format!("/T{i} Do\n");
        } else if name.starts_with("trp-") {
            row = format!("{back}{row}");
        }
        content.push_str(&row);
    }
    let res = |keep: &str| -> Vec<u8> {
        let g: Vec<String> = gsd.iter().map(|(k, v)| format!("/{k} {v}")).collect();
        let x: Vec<String> = xo
            .iter()
            .filter(|(k, _)| keep.contains(&k[..1]))
            .map(|(k, v)| format!("/{k} {v}"))
            .collect();
        format!(
            "<< /ColorSpace << /CA 10 0 R /CB 11 0 R /CC 12 0 R /CN 13 0 R >> /ExtGState << {} \
             >> /XObject << {} >> >>",
            g.join(" "),
            x.join(" ")
        )
        .into_bytes()
    };
    extra.insert(7, res("IF"));
    extra.insert(8, res("I"));
    extra.insert(9, res("IFT"));
    s140_write(&extra, (200, height), &content, "9 0 R")
}

/// Строки случая 1 по наборам `case1_syn.py`: (набор, имена строк).
type Case1Rows = &'static [(&'static str, &'static [&'static str])];

/// Строки случая 1 (бриф S1-40, А1–А3) по классам итога. Строки Lab (`own-L-*`,
/// `nomask-L-op`) не входят: Lab-изображение и без маски расходится с gs (строка очереди
/// S1-40, `measurements.md`).
const CASE1_MATCH: Case1Rows = &[
    (
        "main",
        &[
            "own-A-op",
            "own-C-op",
            "own-B-op",
            "own-K-op",
            "own-K-op-opm0",
            "own-G-op",
            "own-N-op",
            "own-A-noop",
            "nomask-A-op",
            "own-A-op-ca05",
            "own-A-noop-mul",
            "nomask-A-op-mul",
            "sm-A-noop",
            "sm-fillA-op",
            "sm-fillK-op",
            "own-K-noop-mul",
            "nomask-stencilM-op",
            "own-Bk-op",
            "own-K-op-matte",
        ],
    ),
    (
        "nospot",
        &[
            "own-K-op",
            "own-K-noop-mul",
            "own-G-op",
            "sm-K-op",
            "nomask-stencilM-op",
            "sm-fillK-op",
            "own-Bk-op",
            "own-NMK-op",
            "own-NMK-noop",
        ],
    ),
    (
        "spaces",
        &[
            "own-IK-op",
            "own-IG-op",
            "own-XA-op",
            "own-NMK-op",
            "own-XN-op",
            "nomask-R-op",
            "nomask-IR-op",
            "nomask-IW-op",
            "nomask-IK-op",
            "nomask-IP-op",
            "nomask-IG-op",
            "nomask-IG1-op",
            "nomask-CG-op",
            "nomask-CR-op",
            "nomask-XK-op",
            "nomask-XR-op",
            "nomask-XA-op",
            "own-R-noop",
            "own-XK-noop",
            "own-R-noop-mul",
            "own-XK-noop-mul",
            "own-IK-noop-mul",
            "own-IG-noop-mul",
            "own-IR-noop",
            "own-IP-noop",
            "own-CG-noop",
            "own-XR-noop",
            "own-IR-noop-mul",
            "own-XG-noop",
            "own-XN-noop",
            "own-XIG-noop",
            "own-XIK-noop",
            "sm-formgrp-A-op",
        ],
    ),
    (
        "trans",
        &[
            "tr-nomask-A-op",
            "tr-sm-fillA-op",
            "tr-own-K-op",
            "tr-own-A-op-ko",
            "trp-own-K-op",
            "trp-own-G-op",
        ],
    ),
];

/// Р1а: своя `/SMask` + `op` вне пространства оверпринта gs.
const CASE1_SPACE: Case1Rows = &[
    (
        "spaces",
        &[
            "own-R-op",
            "own-IR-op",
            "own-IW-op",
            "own-IP-op",
            "own-IG1-op",
            "own-CG-op",
            "own-CR-op",
            "own-XK-op",
            "own-XR-op",
            "own-XG-op",
            "own-XIG-op",
            "own-XIK-op",
            "own-R-op-mul",
            "own-XK-op-mul",
            "own-IR-op-mul",
        ],
    ),
    ("trans", &["tr-own-R-op"]),
];

/// Р2: своя `/SMask` + `op` + режим не Normal в пространстве оверпринта gs.
const CASE1_MODE: Case1Rows = &[
    (
        "main",
        &[
            "own-A-op-mul",
            "own-A-op-dark",
            "own-K-op-mul",
            "own-A-op-screen",
            "own-K-op-lum",
        ],
    ),
    ("nospot", &["own-K-op-mul", "own-Bk-op-mul", "own-K-op-lum"]),
    (
        "spaces",
        &[
            "own-IK-op-mul",
            "own-IG-op-mul",
            "own-Bk-op-mul",
            "own-G-op-mul",
            "own-N-op-mul",
        ],
    ),
];

/// Р3: изображение или трафарет с `op` под маской состояния.
const CASE1_STATE: Case1Rows = &[
    (
        "main",
        &[
            "sm-A-op",
            "sm-K-op",
            "sm-stencilA-op",
            "sm-A-op-mul",
            "sm-stencilM-op",
            "sm-Bk-op",
        ],
    ),
    ("nospot", &["sm-stencilM-op"]),
    ("spaces", &["sm-R-op", "sm-form-A-op"]),
    ("trans", &["tr-sm-A-op"]),
];

/// О12: группа изображения с `op` и своей `/SMask` над прозрачным фоном. Строки `trp-`
/// (здесь и в [`CASE1_MATCH`]) — фон и изображение прямо на странице без плашек и без группы
/// страницы: единственное место, где прежний путь (до S1-40) шёл через U′ на 16 битах
/// (ревью диффа посадки 1, М5).
const CASE1_O12: Case1Rows = &[(
    "trans",
    &[
        "tr-own-A-op",
        "tr-own-A-op-niso",
        "tr-own-Bk-op",
        "trp-own-A-op",
        "trp-own-Bk-op",
    ],
)];

const O12_WHY: &str = "О12: группа изображения с op и своей /SMask над прозрачным фоном — gs \
                       не меняет цвет нерисуемых каналов (§11.3.6, §11.7.4.2)";

/// PDF строки случая 1: одна строка на странице; `-matte` — `/Matte` своей маски (S1-20 §5а; у Separation `/Matte` — `R10+`, поэтому DeviceCMYK;
/// нулевой — краска не меньше `/Matte`, без О3 на 16 битах).
fn case1_pdf(set: &str, name: &str) -> Vec<u8> {
    let matte = name.ends_with("-matte").then_some("[0 0 0 0]");
    s140_pdf(set, &[name], matte)
}

/// А1–А3 брифа S1-40: строки синтетики шага 0 (`docs/tasks/S1-40/method/case1_syn.py`),
/// `tiffsep` и `psdcmyk16` при 72 dpi; режим gs = gs у каждой. Классы:
/// стандарт = gs ([`CASE1_MATCH`]); запись вида режима gs ([`CASE1_SPACE`], [`CASE1_MODE`],
/// [`CASE1_STATE`]); О12 ([`CASE1_O12`]). `own-K-op-lum` = gs при записи Р2
/// ([`BY_STANDARD_SAME`]): набора `main` — на 8 битах, `nospot` — на обеих разрядностях.
fn case1() -> Vec<Case> {
    let classes: [(Case1Rows, Expect); 5] = [
        (CASE1_MATCH, Expect::Match),
        (CASE1_SPACE, Expect::StandardRec("image_smask_op_space")),
        (CASE1_MODE, Expect::StandardRec("image_smask_op_mode")),
        (CASE1_STATE, Expect::StandardRec("image_state_mask_op")),
        (CASE1_O12, Expect::StandardBy(11, O12_WHY)),
    ];
    let mut cases = Vec::new();
    for (rows, expect) in classes {
        for (set, names) in rows {
            for name in *names {
                let mut c = case_pdf(format!("С1-{set}-{name}"), case1_pdf(set, name))
                    .expect(expect)
                    .gs_mode_as_gs();
                c.only72 = true;
                match c.name.as_str() {
                    "С1-main-own-K-op-lum" => c = c.expect(Expect::Match).on_psd(expect),
                    "С1-nospot-own-K-op-lum" => c = c.expect(Expect::Match),
                    _ => {}
                }
                cases.push(c);
            }
        }
    }
    cases
}

/// Свой рендер строки случая 1: пластины, коды записей [`ifpdf_render::GS_MODE_RECORDS`],
/// счёт О12 и закрытий группы изображения по набору рисуемых
/// (`Spent::image_drawn_close`, решение 4).
fn case1_run(
    pdf: &[u8],
    bits: Bits,
    gs_mode: bool,
    rollback: ifpdf_render::Rollback,
) -> (gsref::Rendered, Vec<&'static str>, u64, u64) {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница 1").expect("страница 1");
    let mut options = common::gs_options(72);
    options.bits = bits;
    common::gs_rules(&mut options, gs_mode);
    options.rollback = rollback;
    let r = render(&doc, &page, &options).expect("рендер");
    let records = ifpdf_render::GS_MODE_RECORDS
        .iter()
        .filter(|g| {
            r.warnings
                .iter()
                .any(|w| w.code == ifpdf_color::BY_STANDARD && w.text == g.text)
        })
        .map(|g| g.code)
        .collect();
    let plates = match bits {
        Bits::Eight => to_gsref(&r.plates),
        Bits::Sixteen => to_gsref_psd(&r.plates),
    };
    (
        plates,
        records,
        r.spent.compose_gs_differs[11],
        r.spent.image_drawn_close,
    )
}

/// Счёт видов S1-50 своего рендера строки случая 1 и рендер со всеми видами со счётом > 0
/// в наборе (бриф S1-50, посадки 1 и 2).
fn case1_kinds(pdf: &[u8], bits: Bits) -> ([u64; ifpdf_render::COLOR_KINDS], gsref::Rendered) {
    let doc = open(pdf);
    let page = doc.page(1).expect("страница 1").expect("страница 1");
    let mut options = common::gs_options(72);
    options.bits = bits;
    let counts = render(&doc, &page, &options)
        .expect("рендер")
        .spent
        .color_gs_differs;
    for kind in ColorKind::ALL {
        if counts[kind.index()] > 0 {
            options.color_gs = options.color_gs.with(kind);
        }
    }
    let r = render(&doc, &page, &options).expect("рендер с видами");
    let plates = match bits {
        Bits::Eight => to_gsref(&r.plates),
        Bits::Sixteen => to_gsref_psd(&r.plates),
    };
    (counts, plates)
}

/// Отсчёт пластины `plate` в столбце `col` строки случая 1 (72 dpi: столбцы по 20 px с
/// x 20, середина строки — y 26).
fn case1_at(r: &gsref::Rendered, plate: &str, col: u32) -> u32 {
    let p = r
        .plates
        .iter()
        .find(|p| p.name == plate.as_bytes())
        .unwrap_or_else(|| panic!("нет пластины {plate}"));
    let i = (26 * r.width + 30 + 20 * col) as usize;
    match &p.ink {
        gsref::Samples::U8(v) => u32::from(v[i]),
        gsref::Samples::U16(v) => u32::from(v[i]),
    }
}

/// А1–А3, B6 брифа S1-40 без gs: записи и счёт О12 по классам строк [`case1`], значения
/// стандарта из брифа (А1а, А2, А3: расчёт по §11.7.4.3 и замер gs шага 0,
/// `docs/tasks/S1-40/method/case1_*_gs_*.txt`), откаты режима gs, повтор рендера.
#[test]
fn case1_rules() {
    let none = ifpdf_render::Rollback::default;
    let classes: [(Case1Rows, Option<&str>, bool); 5] = [
        (CASE1_MATCH, None, false),
        (CASE1_SPACE, Some("image_smask_op_space"), false),
        (CASE1_MODE, Some("image_smask_op_mode"), false),
        (CASE1_STATE, Some("image_state_mask_op"), false),
        (CASE1_O12, None, true),
    ];
    let mut bad = Vec::new();
    for (rows, code, o12) in classes {
        for (set, names) in rows {
            for name in *names {
                let pdf = case1_pdf(set, name);
                for bits in [Bits::Eight, Bits::Sixteen] {
                    let (r, records, n, _) = case1_run(&pdf, bits, false, none());
                    let want: Vec<&str> = code.into_iter().collect();
                    if records != want || (n > 0) != o12 {
                        bad.push(format!(
                            "{set}/{name} {bits:?}: записи {records:?}, ждали {want:?}; О12 {n}"
                        ));
                    }
                    // B6: повтор — те же пластины; режим gs без счёта.
                    let (again, ..) = case1_run(&pdf, bits, false, none());
                    let (gs, _, gs_n, _) = case1_run(&pdf, bits, true, none());
                    let (gs_again, ..) = case1_run(&pdf, bits, true, none());
                    if plates_hash(&r) != plates_hash(&again)
                        || plates_hash(&gs) != plates_hash(&gs_again)
                        || gs_n != 0
                    {
                        bad.push(format!("{set}/{name} {bits:?}: повтор или счёт режима gs"));
                    }
                    // Виды S1-50 (Ц1 — посадка 1, Ц2 и Ц3 — посадка 2): стандарт ≠ режиму gs
                    // законно, только если счёт вида > 0 и стандарт со всеми видами со
                    // счётом в наборе = режиму gs.
                    if code.is_none() && !o12 && plates_hash(&r) != plates_hash(&gs) {
                        let (counts, with_kinds) = case1_kinds(&pdf, bits);
                        if counts.iter().all(|&n| n == 0)
                            || plates_hash(&with_kinds) != plates_hash(&gs)
                        {
                            bad.push(format!(
                                "{set}/{name} {bits:?}: стандарт ≠ режим gs (счёт видов \
                                 {counts:?})"
                            ));
                        }
                    }
                }
            }
        }
    }
    // Значения стандарта, ст. 0 (непрозрачная маска), 8 бит: (набор, строка, режим gs,
    // [(пластина, отсчёт)]).
    type Value = (
        &'static str,
        &'static str,
        bool,
        &'static [(&'static str, u32)],
    );
    let values: [Value; 7] = [
        // А2: §11.7.4.3, Multiply у SpotA 0,7 под рисуемыми Cyan — C191 A179 B163.
        (
            "main",
            "own-A-op-mul",
            false,
            &[("Cyan", 191), ("SpotA", 179), ("SpotB", 163)],
        ),
        // А1а: плашки сохранены.
        (
            "spaces",
            "own-R-op",
            false,
            &[("Cyan", 0), ("SpotA", 179), ("SpotB", 102)],
        ),
        // А3: = Р1.
        (
            "main",
            "sm-A-op",
            false,
            &[("Cyan", 127), ("SpotA", 0), ("SpotB", 102)],
        ),
        (
            "main",
            "sm-K-op",
            false,
            &[("Cyan", 0), ("Black", 0), ("SpotA", 179), ("SpotB", 102)],
        ),
        // А2 без плашек: стандарт и режим gs.
        ("nospot", "own-K-op-mul", false, &[("Cyan", 127)]),
        ("nospot", "own-Bk-op-mul", false, &[("Cyan", 191)]),
        ("nospot", "own-Bk-op-mul", true, &[("Cyan", 127)]),
    ];
    for (set, name, gs_mode, want) in values {
        let (r, ..) = case1_run(&case1_pdf(set, name), Bits::Eight, gs_mode, none());
        for (plate, v) in want {
            let have = case1_at(&r, plate, 0);
            if have != *v {
                bad.push(format!(
                    "{set}/{name} режим gs {gs_mode}: {plate} {have}, ждали {v}"
                ));
            }
        }
    }
    // А1, набор `trans`: стандарт — формула §11.3.6 при прозрачном фоне (C 0,5 × ½: 64,
    // 16 бит 16384) ± 1 в каждом столбце.
    for (bits, want) in [(Bits::Eight, 64), (Bits::Sixteen, 16384)] {
        for name in ["tr-own-A-op", "tr-own-A-op-niso", "tr-own-A-op-ko"] {
            let (r, ..) = case1_run(&case1_pdf("trans", name), bits, false, none());
            for col in 0..7 {
                let have = case1_at(&r, "Cyan", col);
                if have.abs_diff(want) > 1 {
                    bad.push(format!(
                        "trans/{name} {bits:?} ст. {col}: C {have}, ждали {want} ± 1"
                    ));
                }
            }
        }
    }
    // Откаты: флаг меняет режим gs (иначе он ≠ gs) и не трогает стандарт.
    type Flag = (&'static str, &'static str, fn(&mut ifpdf_render::Rollback));
    let flags: [Flag; 3] = [
        ("spaces", "own-R-op", |r| r.image_smask_op_space_kept = true),
        ("main", "own-A-op-mul", |r| {
            r.image_smask_op_mode_kept = true
        }),
        ("main", "sm-A-op", |r| r.image_state_mask_op_kept = true),
    ];
    for (set, name, set_flag) in flags {
        let pdf = case1_pdf(set, name);
        for bits in [Bits::Eight, Bits::Sixteen] {
            let mut rollback = none();
            set_flag(&mut rollback);
            let hash = |gs, rb| plates_hash(&case1_run(&pdf, bits, gs, rb).0);
            if hash(true, rollback) == hash(true, none()) {
                bad.push(format!("{set}/{name} {bits:?}: откат не меняет режим gs"));
            }
            if hash(false, rollback) != hash(false, none()) {
                bad.push(format!("{set}/{name} {bits:?}: откат меняет стандарт"));
            }
        }
    }
    // А1а: тот же объект на странице без плашек — записи нет.
    let (_, records, ..) = case1_run(&case1_pdf("nospot", "own-R-op"), Bits::Eight, false, none());
    if !records.is_empty() {
        bad.push(format!("nospot/own-R-op: записи {records:?}"));
    }
    // Решение 4 (ревью диффа посадки 1, Ж1): группа изображения закрывается по набору
    // рисуемых (`Spent::image_drawn_close` > 0), только когда он не все каналы слоя; у
    // процессного объекта на странице без плашек рисуются все — закрытий нет.
    let drawn_close: [(&str, &str, bool); 5] = [
        ("nospot", "own-Bk-op", true),
        ("nospot", "own-NMK-op", true),
        ("main", "own-A-op", true),
        ("nospot", "own-K-op", false),
        ("nospot", "own-K-noop-mul", false),
    ];
    for (set, name, closes) in drawn_close {
        let pdf = case1_pdf(set, name);
        for bits in [Bits::Eight, Bits::Sixteen] {
            let (.., n) = case1_run(&pdf, bits, false, none());
            if (n > 0) != closes {
                bad.push(format!(
                    "{set}/{name} {bits:?}: закрытий по набору рисуемых {n}, ждали {}",
                    if closes { "> 0" } else { "0" }
                ));
            }
        }
    }
    // А3 (ревью диффа посадки 1, Ж3): стандарт Р3 = Р1 при той же форме маски — пары
    // (маска состояния, своя `/SMask`), 8 бит, допуск 1: середина маски состояния (форма с
    // `0.5 g`) — 127, своей (`S140_MASK`) — 128, по ревью; на 16 битах разница больше — для
    // сверки не годится.
    let pairs: [(&str, &str, &str); 7] = [
        ("main", "sm-A-op", "own-A-op"),
        ("main", "sm-K-op", "own-K-op"),
        ("main", "sm-Bk-op", "own-Bk-op"),
        ("spaces", "sm-R-op", "own-R-op"),
        ("trans", "tr-sm-A-op", "tr-own-A-op"),
        ("main", "sm-A-op-mul", "own-A-op-mul"),
        ("spaces", "sm-form-A-op", "own-A-op"),
    ];
    for (set, state, own) in pairs {
        let (a, ..) = case1_run(&case1_pdf(set, state), Bits::Eight, false, none());
        let (b, ..) = case1_run(&case1_pdf(set, own), Bits::Eight, false, none());
        match max_differ(&a, &b) {
            Some(d) if d <= 1 => {}
            other => bad.push(format!(
                "{set}: {state} ≠ {own} (Р3 = Р1, допуск 1): отличие {other:?}"
            )),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Отладка: пластины случая `PDFE_A3_DUMP=<имя>` при `PDFE_A3_DPI` (72) — свои и gs,
/// по строкам; различия помечены `*`.
#[test]
#[ignore]
fn dump_case() {
    let Ok(name) = std::env::var("PDFE_A3_DUMP") else {
        return;
    };
    let dpi: u32 = std::env::var("PDFE_A3_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(72);
    let cases = all();
    let case = cases.iter().find(|c| c.name == name).expect("случай");
    // `PDFE_A3_DEVICE=psdcmyk16` — 16 бит (бриф S1-30).
    let device = match std::env::var("PDFE_A3_DEVICE").as_deref() {
        Ok("psdcmyk16") => Device::Psd16,
        _ => Device::Tiffsep,
    };
    let job = Job { case, dpi, device };
    // `PDFE_A3_GS=1` — свой рендер в режиме gs (`Options::gs_mode`).
    let gs_mode = std::env::var_os("PDFE_A3_GS").is_some_and(|v| v == "1");
    if let Ok(path) = std::env::var("PDFE_A3_SAVE") {
        fs::write(path, &case.pdf).expect("PDFE_A3_SAVE");
    }
    for line in String::from_utf8_lossy(&case.pdf).lines() {
        if line.len() < 300 && line.chars().all(|c| !c.is_control() && c != '\u{fffd}') {
            eprintln!("| {line}");
        }
    }
    let mut options = job.options();
    common::gs_rules(&mut options, gs_mode);
    let (own, _) = ours(&case.pdf, &options).expect("свой рендер");
    {
        let doc = open(&case.pdf);
        let page = doc.page(1).expect("страница 1").expect("страница");
        if let Ok(r) = render(&doc, &page, &options) {
            for w in &r.warnings {
                eprintln!("предупреждение {}: {}", w.code, w.text);
            }
            eprintln!("счёт О1–О11: {:?}", r.spent.compose_gs_differs);
        }
    }
    let inputs = Temp::new("transparency-dump");
    let input = input(&inputs.0, &name, &case.pdf);
    let (gs, _) = gsref::reference(&cache(), &input, 1, &job.recipe()).expect("gs");
    let gs = if job.psd() {
        in_order_of(&gs, &names_of(&own))
    } else {
        gs
    };
    let names = |r: &gsref::Rendered| -> Vec<String> {
        r.plates
            .iter()
            .map(|p| String::from_utf8_lossy(&p.name).into_owned())
            .collect()
    };
    eprintln!("пластины: свой {:?}, gs {:?}", names(&own), names(&gs));
    for extra in gs.plates.iter().skip(own.plates.len()) {
        let v: Vec<u32> = match &extra.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
        };
        let mut distinct: Vec<u32> = v.clone();
        distinct.sort_unstable();
        distinct.dedup();
        eprintln!(
            "лишняя пластина gs «{}»: значения {distinct:?}",
            String::from_utf8_lossy(&extra.name)
        );
    }
    let w = own.width as usize;
    let values = |s: &gsref::Samples| -> Vec<u32> {
        match s {
            gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
        }
    };
    for (a, b) in own.plates.iter().zip(&gs.plates) {
        let (x, y) = (values(&a.ink), values(&b.ink));
        let (x, y) = (x.as_slice(), y.as_slice());
        let sum = |v: &[u32]| v.iter().map(|&p| u64::from(p)).sum::<u64>();
        eprintln!(
            "{}: сумма свой {}, gs {}",
            String::from_utf8_lossy(&a.name),
            sum(x),
            sum(y)
        );
        if x == y {
            continue;
        }
        eprintln!("{} (свой / gs):", String::from_utf8_lossy(&a.name));
        for (rx, ry) in x.chunks(w).zip(y.chunks(w)) {
            let line: Vec<String> = rx
                .iter()
                .zip(ry)
                .map(|(p, q)| {
                    if p == q {
                        format!("{p:5}      ")
                    } else {
                        format!("{p:5}*{q:<5}")
                    }
                })
                .collect();
            eprintln!("{}", line.join(""));
        }
    }
}

// ---------------------------------------------------------------- случай 3 (S1-40, посадка 2)

/// Профиль ICC с данными Lab (как `lab_icc()` замера `docs/tasks/S1-40/method/case3_syn.py`):
/// v2.1, класс `spac`, данные и PCS — Lab, `A2B0` и `B2A0` — тождество lut16 (сетка 2).
fn s140_lab_icc() -> Vec<u8> {
    let be = |v: u32| v.to_be_bytes();
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let mut desc = b"desc".to_vec();
    let text = b"S1-40 Lab identity\0";
    desc.extend([0; 4]);
    desc.extend(be(text.len() as u32));
    desc.extend(text);
    desc.extend([0; 4 + 4 + 3 + 67]);
    let mut cprt = b"text".to_vec();
    cprt.extend([0; 4]);
    cprt.extend(b"PD\0");
    let mut wtpt = b"XYZ ".to_vec();
    wtpt.extend([0; 4]);
    for v in [0.9642, 1.0, 0.8249] {
        wtpt.extend(s15(v));
    }
    let mft2 = || {
        let mut d = b"mft2".to_vec();
        d.extend([0; 4]);
        d.extend([3, 3, 2, 0]);
        for i in 0..3 {
            for j in 0..3 {
                d.extend(s15(if i == j { 1.0 } else { 0.0 }));
            }
        }
        d.extend(2u16.to_be_bytes());
        d.extend(2u16.to_be_bytes());
        for _ in 0..3 {
            d.extend([0, 0, 0xff, 0xff]);
        }
        for i in 0..2u16 {
            for j in 0..2u16 {
                for k in 0..2u16 {
                    for v in [i, j, k] {
                        d.extend((v * 65535).to_be_bytes());
                    }
                }
            }
        }
        for _ in 0..3 {
            d.extend([0, 0, 0xff, 0xff]);
        }
        d
    };
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc),
        (b"cprt", cprt),
        (b"wtpt", wtpt),
        (b"A2B0", mft2()),
        (b"B2A0", mft2()),
    ];
    let count = tags.len() as u32;
    let off = 128 + 4 + 12 * tags.len();
    let (mut table, mut body) = (Vec::new(), Vec::new());
    for (sig, mut data) in tags {
        while data.len() % 4 != 0 {
            data.push(0);
        }
        table.extend_from_slice(sig);
        table.extend(be((off + body.len()) as u32));
        table.extend(be(data.len() as u32));
        body.extend(data);
    }
    let mut head = be((off + body.len()) as u32).to_vec();
    head.extend([0; 4]);
    head.extend([2, 0x10, 0, 0]);
    head.extend(b"spacLab Lab ");
    for v in [2026u16, 1, 1, 0, 0, 0] {
        head.extend(v.to_be_bytes());
    }
    head.extend(b"acsp");
    head.extend([0; 24 + 4]);
    for v in [0.9642, 1.0, 0.8249] {
        head.extend(s15(v));
    }
    head.extend([0; 4 + 16 + 28]);
    assert_eq!(head.len(), 128);
    head.extend(be(count));
    head.extend(table);
    head.extend(body);
    head
}

/// Пространство `/CS` группы маски случая 3: значение `/CS` (Device — именем, CIE —
/// объектом страницы) и число компонент; `none` — без `/CS`.
fn case3_space(cs: &str) -> (Option<&'static str>, usize) {
    match cs {
        "none" => (None, 0),
        "gray" => (Some("/DeviceGray"), 1),
        "rgb" => (Some("/DeviceRGB"), 3),
        "cmyk" => (Some("/DeviceCMYK"), 4),
        "iccS" => (Some("10 0 R"), 3),
        "iccW" => (Some("11 0 R"), 3),
        "iccG" => (Some("12 0 R"), 1),
        "iccP" => (Some("13 0 R"), 4),
        "iccL" => (Some("14 0 R"), 3),
        "CalRGB" => (Some("15 0 R"), 3),
        "CalGray" => (Some("16 0 R"), 1),
        "Lab" => (Some("17 0 R"), 3),
        other => panic!("нет пространства {other}"),
    }
}

/// Device-двойник CIE-пространства `/CS` с тем же числом компонент (Р4: профиль `/CS` маски
/// не применяется — маска та же); у Device-пространства и без `/CS` — `None`.
fn case3_twin(cs: &str) -> Option<&'static str> {
    match cs {
        "none" | "gray" | "rgb" | "cmyk" => None,
        _ => Some(match case3_space(cs).1 {
            1 => "gray",
            3 => "rgb",
            _ => "cmyk",
        }),
    }
}

/// `/CS` группы маски — Lab или ICCBased с данными Lab (Р5: предупреждение).
fn case3_lab(cs: &str) -> bool {
    matches!(cs, "Lab" | "iccL")
}

/// Содержимое маски: плитки 20 × 20 pt. `dev` — S1-29 §5 (`m_brief.py`, `cie`); `lab`,
/// `iccl` — `case3_syn.py`; `mk2` — сцена координатора (`case3_mk2.py`: цвет в
/// пространстве `/CS`, ресурс `/C`).
fn case3_content(kind: &str) -> Vec<String> {
    let lab = [
        "50 0 0",
        "100 0 0",
        "0 0 0",
        "50 60 0",
        "70 -40 50",
        "30 20 -60",
        "90 -10 80",
    ];
    match kind {
        "dev" => [
            "0.5 0.5 0.5 rg",
            "1 0 0 rg",
            "0 1 0 rg",
            "0 0 1 rg",
            "0.2 0.4 0.6 rg",
            "0.5 g",
            "0 0 0 0.5 k",
            "/S cs 0.5 0.5 0.5 sc",
            "/S cs 0.2 0.4 0.6 sc",
        ]
        .map(String::from)
        .to_vec(),
        "lab" => lab.iter().map(|v| format!("/L cs {v} sc")).collect(),
        "iccl" => lab.iter().map(|v| format!("/IL cs {v} sc")).collect(),
        "mk2" => [
            "0.5 0.5 0.5",
            "1 0 0",
            "0 1 0",
            "0 0 1",
            "0.2 0.2 0.2",
            "0.8 0.8 0.8",
        ]
        .iter()
        .map(|v| format!("/C cs {v} sc"))
        .collect(),
        other => panic!("нет содержимого {other}"),
    }
}

/// Страница случая 3: K 100 % под маской состояния (`/S /Luminosity`, при `alpha` —
/// `/Alpha` и плитки с `ca` 0,5), группа маски с `/CS cs` и `/BC bc`, содержимое `kind`;
/// последний столбец рамки маски пуст — фон `/BC`. Значение K в центре плитки — маска.
fn case3_pdf(cs: &str, bc: Option<&str>, kind: &str, alpha: bool) -> Vec<u8> {
    const CAL_RGB: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] \
                           /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 \
                           0.9505] >>]";
    const CAL_GRAY: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";
    const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";
    let wide: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
    let paints = case3_content(kind);
    let (space, _) = case3_space(cs);
    let mut objects: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    // Пространства и профили: те, что названы в `/CS` или в содержимом.
    let mut used = Vec::new();
    if let Some(space) = space.filter(|s| s.ends_with(" R")) {
        used.push(space.split(' ').next().unwrap().parse::<u32>().unwrap());
    }
    let text = paints.join(" ");
    for (name, num) in [("/S cs", 10), ("/IL cs", 14), ("/L cs", 17)] {
        if text.contains(name) && !used.contains(&num) {
            used.push(num);
        }
    }
    for num in &used {
        let (array, profile): (String, Option<Vec<u8>>) = match num {
            10 => ("[/ICCBased 20 0 R]".into(), Some(stream("/N 3", SRGB))),
            11 => ("[/ICCBased 21 0 R]".into(), Some(stream("/N 3", wide))),
            12 => ("[/ICCBased 22 0 R]".into(), Some(stream("/N 1", GREY))),
            13 => ("[/ICCBased 23 0 R]".into(), Some(stream("/N 4", PSO))),
            14 => (
                "[/ICCBased 24 0 R]".into(),
                Some(stream(
                    "/N 3 /Range [0 100 -128 127 -128 127]",
                    &s140_lab_icc(),
                )),
            ),
            15 => (CAL_RGB.into(), None),
            16 => (CAL_GRAY.into(), None),
            _ => (LAB.into(), None),
        };
        objects.insert(*num, array.into_bytes());
        if let Some(profile) = profile {
            objects.insert(num + 10, profile);
        }
    }
    let cols = paints.len() as u32 + 1;
    let (x0, y0, width) = (20, 10, 20 * cols);
    let mut tiles = String::new();
    for (k, paint) in paints.iter().enumerate() {
        let pre = if alpha { "/H gs " } else { "" };
        tiles.push_str(&format!(
            "q {pre}{paint} {} {y0} 20 20 re f Q\n",
            x0 + 20 * k as u32
        ));
    }
    let mut spaces = String::new();
    for (name, num) in [("S", 10), ("IL", 14), ("L", 17)] {
        if used.contains(&num) {
            spaces.push_str(&format!("/{name} {num} 0 R "));
        }
    }
    if let Some(space) = space {
        spaces.push_str(&format!("/C {space}"));
    }
    let group = match space {
        Some(space) => format!("/S /Transparency /CS {space}"),
        None => "/S /Transparency".into(),
    };
    objects.insert(
        5,
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{x0} {y0} {} {}] /Group << {group} >> \
                 /Resources << /ColorSpace << {spaces} >> /ExtGState << /H << /ca 0.5 >> >> >>",
                x0 + width,
                y0 + 20
            ),
            tiles.as_bytes(),
        ),
    );
    let mut smask = format!(
        "/Type /Mask /S /{} /G 5 0 R",
        if alpha { "Alpha" } else { "Luminosity" }
    );
    if let Some(bc) = bc {
        smask.push_str(&format!(" /BC {bc}"));
    }
    objects.insert(6, format!("<< /SMask << {smask} >> >>").into_bytes());
    s140_write(
        &objects,
        (x0 + width + 20, 40),
        &format!("q /M gs 0 0 0 1 k {x0} {y0} {width} 20 re f Q"),
        "<< /ExtGState << /M 6 0 R >> >>",
    )
}

/// Случаи А5–А6 брифа S1-40: имя, `/CS` группы маски, `/BC`, содержимое, `/S /Alpha`.
/// S1-29 §5 (`m-…`, `PSO` с `/BC [0 0 0 1]` — «призрак»), сцена координатора (`mk2-…`),
/// Lab и ICCBased Lab (`case3_syn.py`), маски `/Alpha`.
const CASE3: &[(&str, &str, Option<&str>, &str, bool)] = &[
    ("m-none", "none", None, "dev", false),
    ("m-gray-0", "gray", Some("[0]"), "dev", false),
    ("m-gray-1", "gray", Some("[1]"), "dev", false),
    ("m-rgb-0", "rgb", Some("[0 0 0]"), "dev", false),
    ("m-rgb-bc", "rgb", Some("[0.2 0.4 0.6]"), "dev", false),
    ("m-cmyk-k", "cmyk", Some("[0 0 0 1]"), "dev", false),
    ("m-iccS-0", "iccS", Some("[0 0 0]"), "dev", false),
    ("m-iccS-bc", "iccS", Some("[0.2 0.4 0.6]"), "dev", false),
    ("m-iccS", "iccS", None, "dev", false),
    ("m-iccW-0", "iccW", Some("[0 0 0]"), "dev", false),
    ("m-iccG-0", "iccG", Some("[0]"), "dev", false),
    ("m-iccG-1", "iccG", Some("[1]"), "dev", false),
    ("m-iccP-k", "iccP", Some("[0 0 0 1]"), "dev", false),
    ("m-iccP", "iccP", None, "dev", false),
    ("m-CalRGB-0", "CalRGB", Some("[0 0 0]"), "dev", false),
    ("m-CalRGB-bc", "CalRGB", Some("[0.2 0.4 0.6]"), "dev", false),
    ("m-CalGray-0", "CalGray", Some("[0]"), "dev", false),
    ("m-Lab-0", "Lab", Some("[0 0 0]"), "dev", false),
    ("mk2-iccS", "iccS", None, "mk2", false),
    ("mk2-rgb", "rgb", None, "mk2", false),
    ("lab-none", "none", None, "lab", false),
    ("lab-rgb-bc", "rgb", Some("[50 40 -30]"), "lab", false),
    ("lab-Lab", "Lab", None, "lab", false),
    ("lab-Lab-100", "Lab", Some("[100 0 0]"), "lab", false),
    ("lab-Lab-bc", "Lab", Some("[50 40 -30]"), "lab", false),
    ("lab-Lab-half", "Lab", Some("[0.5 0.5 0.5]"), "lab", false),
    ("lab-iccL", "iccL", None, "iccl", false),
    ("lab-iccL-bc", "iccL", Some("[50 40 -30]"), "iccl", false),
    ("lab-rgb-iccl", "rgb", Some("[50 40 -30]"), "iccl", false),
    ("alpha-none", "none", None, "lab", true),
    ("alpha-rgb", "rgb", None, "dev", true),
    ("alpha-iccS", "iccS", None, "dev", true),
    ("alpha-CalRGB", "CalRGB", Some("[0 0 0]"), "dev", true),
    ("alpha-Lab", "Lab", Some("[50 0 0]"), "lab", true),
    ("alpha-iccL", "iccL", None, "iccl", true),
];

/// А5–А6 брифа S1-40 с эталонами gs: маски случая 3 ([`CASE3`]), `tiffsep` и `psdcmyk16`
/// при 72 dpi — свой = gs, режим gs = gs (решение Ильи 2026-12-01: маска без управления
/// цветом, как gs, записи нет).
fn case3() -> Vec<Case> {
    CASE3
        .iter()
        .map(|(name, cs, bc, kind, alpha)| {
            let mut c =
                case_pdf(format!("С3-{name}"), case3_pdf(cs, *bc, kind, *alpha)).gs_mode_as_gs();
            c.only72 = true;
            c
        })
        .collect()
}

/// А5–А6, B6 брифа S1-40 без gs: у маски с CIE-пространством `/CS` (ICCBased, CalRGB,
/// CalGray, Lab) пластины те же, что у Device-двойника с тем же числом компонент (Р4:
/// профиль `/CS` не применяется), на 8 и 16 битах, в обоих режимах; режим gs = режиму
/// стандарта; записи `pdf.by_standard` нет; у Lab и ICCBased Lab — предупреждение
/// `pdf.gs_reading` маски (Р5), у прочих — нет; повтор рендера — те же пластины.
#[test]
fn case3_rules() {
    let run = |pdf: &[u8], bits: Bits, gs_mode: bool| {
        let doc = open(pdf);
        let page = doc.page(1).expect("страница 1").expect("страница 1");
        let mut options = common::gs_options(72);
        options.bits = bits;
        common::gs_rules(&mut options, gs_mode);
        let r = render(&doc, &page, &options).expect("рендер");
        let plates = match bits {
            Bits::Eight => to_gsref(&r.plates),
            Bits::Sixteen => to_gsref_psd(&r.plates),
        };
        (plates_hash(&plates), r.warnings)
    };
    let mut bad = Vec::new();
    for (name, cs, bc, kind, alpha) in CASE3 {
        let pdf = case3_pdf(cs, *bc, kind, *alpha);
        let twin = case3_twin(cs).map(|device| case3_pdf(device, *bc, kind, *alpha));
        for bits in [Bits::Eight, Bits::Sixteen] {
            let (hash, warnings) = run(&pdf, bits, false);
            let (gs_hash, _) = run(&pdf, bits, true);
            let (again, _) = run(&pdf, bits, false);
            if gs_hash != hash {
                bad.push(format!("{name} {bits:?}: режим gs ≠ режиму стандарта"));
            }
            if again != hash {
                bad.push(format!("{name} {bits:?}: повтор рендера — другие пластины"));
            }
            if let Some(twin) = &twin
                && run(twin, bits, false).0 != hash
            {
                bad.push(format!(
                    "{name} {bits:?}: ≠ Device-двойнику ({:?})",
                    case3_twin(cs)
                ));
            }
            if warnings.iter().any(|w| w.code == ifpdf_color::BY_STANDARD) {
                bad.push(format!("{name} {bits:?}: есть pdf.by_standard"));
            }
            let reading = warnings.iter().any(|w| {
                w.code == "pdf.gs_reading"
                    && w.text.starts_with("soft mask: the /CS of the mask group")
            });
            if reading != case3_lab(cs) {
                bad.push(format!(
                    "{name} {bits:?}: предупреждение маски Lab {reading}, ждали {}",
                    case3_lab(cs)
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

fn text(t: Text, col: Col, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Text(Box::new(t), col, p)
}

/// Т — текст в компоновщике (шаг 5б): глиф — объект, как заливка; выбивание `TK` (§10,
/// T1–T5 §15); показ под маской состояния (§7.2, З5); оверпринт; текстовая обтравка;
/// глифы Type 3 с `d1` и `d0` и TrueType.
fn texts() -> Vec<Case> {
    let mut cases = Vec::new();
    let m = Col::Cmyk([0, 255, 0, 0]);
    let half = |p: &mut Fill| p.ca = Some("0.5".into());
    let square = |shows: &[&str], tk: Option<bool>| Text {
        shows: shows.iter().map(|s| s.to_string()).collect(),
        tk,
        ..Text::default()
    };
    let state_mask = |content: Vec<Item>| Item::Mask(content, Mask::default());
    let mut standard = Vec::new();
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("Т-{name}"), &sc));
    // T1–T5 §15: два квадрата с перекрытием на голубом.
    for (name, tk) in [
        ("tk", None),
        ("tk-false", Some(false)),
        ("tk-true", Some(true)),
    ] {
        add(
            &format!("{name}-перекрытие"),
            on(vec![fill(C), text(square(&["aa"], tk), m.clone(), half)]),
        );
        add(
            &format!("{name}-два-показа"),
            on(vec![
                fill(C),
                text(square(&["a", "a"], tk), m.clone(), half),
            ]),
        );
        add(
            &format!("{name}-multiply"),
            on(vec![
                fill(C),
                text(square(&["aa"], tk), m.clone(), |p| {
                    p.ca = Some("0.5".into());
                    p.mode = Some("Multiply".into());
                }),
            ]),
        );
        add(
            &format!("{name}-полосы"),
            on(vec![fill(C), text(square(&["b"], tk), m.clone(), half)]),
        );
        add(
            &format!("{name}-d0"),
            on(vec![fill(C), text(square(&["cc"], tk), m.clone(), half)]),
        );
        if tk == Some(false) {
            add(
                &format!("{name}-под-маской"),
                on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(150))]),
                    text(square(&["a", "a"], tk), m.clone(), half),
                ]),
            );
        }
        let multiply = |p: &mut Fill| p.mode = Some("Multiply".into());
        let masked_multiply = |shows: &[&str]| {
            on(vec![
                fill(X),
                state_mask(vec![fill(Col::Gray(200))]),
                text(square(shows, tk), m.clone(), multiply),
            ])
        };
        if tk == Some(false) {
            // `TK` false под маской: по стандарту (ISO 32000-1 §9.3.8, §11.6.4.3 NOTE)
            // глифы — свои объекты под маской, перекрытие маскируется дважды; gs кладёт
            // показ в одну группу. Двойник — те же глифы отдельными показами.
            standard.push(
                case(
                    format!("Т-{name}-под-маской-multiply"),
                    &masked_multiply(&["aa"]),
                )
                .standard_as(
                    "ISO 32000-1 §9.3.8: TK false — глифы свои объекты под маской",
                    &masked_multiply(&["a", "a"]),
                ),
            );
        } else {
            add(
                &format!("{name}-под-маской-multiply"),
                masked_multiply(&["aa"]),
            );
        }
        add(
            &format!("{name}-sans"),
            on(vec![
                fill(C),
                text(
                    Text {
                        face: Face::Sans,
                        shows: vec!["AV".into()],
                        tk,
                        ..Text::default()
                    },
                    m.clone(),
                    half,
                ),
            ]),
        );
    }
    add(
        "ca1",
        on(vec![
            fill(C),
            text(square(&["aa"], None), m.clone(), |_| {}),
        ]),
    );
    // `TK` true под маской состояния: по стандарту (ISO 32000-1 §9.3.8) глифы маскируются
    // каждый, позднее выбивает раннее; gs у перекрытия показов рисует поздний без маски.
    // Двойник — `TK` false, один показ: глифы одного показа — одна группа (§7.2).
    for tk in [None, Some(true)] {
        let name = if tk.is_some() { "tk-true" } else { "tk" };
        standard.push(
            case(
                format!("Т-{name}-под-маской"),
                &on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(150))]),
                    text(square(&["a", "a"], tk), m.clone(), half),
                ]),
            )
            .standard_as(
                "ISO 32000-1 §9.3.8: TK true — глифы маскируются каждый",
                &on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(150))]),
                    text(square(&["aa"], Some(false)), m.clone(), half),
                ]),
            ),
        );
    }
    // `TK` true, `ca` 1 под маской: по стандарту — группа `TK`, глифы под маской каждый,
    // поздний показ выбивает ранний; gs маскирует поздний показ поверх раннего. Двойник —
    // `TK` false, один показ.
    standard.push(
        case(
            "Т-ca1-под-маской",
            &on(vec![
                fill(C),
                state_mask(vec![fill(Col::Gray(150))]),
                text(square(&["a", "a"], None), m.clone(), |_| {}),
            ]),
        )
        .standard_as(
            "ISO 32000-1 §9.3.8: TK true — группа TK и при ca 1",
            &on(vec![
                fill(C),
                state_mask(vec![fill(Col::Gray(150))]),
                text(square(&["aa"], Some(false)), m.clone(), |_| {}),
            ]),
        ),
    );
    add(
        "sans-ca1",
        on(vec![
            fill(X),
            text(
                Text {
                    face: Face::Sans,
                    shows: vec!["Hg".into()],
                    ..Text::default()
                },
                K.clone(),
                |_| {},
            ),
        ]),
    );
    // Глиф в компоновщике — контур в целом начале с заливкой «центр» (Т1): кегли,
    // поворот, глиф больше порога битмапа (`research/25` §6.2).
    for (name, size, tm) in [
        ("sans-5", 5, None),
        ("sans-13", 13, None),
        ("sans-поворот", 7, Some("0.8 0.6 -0.6 0.8 3 1.5 Tm")),
        ("sans-большой", 400, Some("1 0 0 1 -120 -60 Tm")),
    ] {
        add(
            name,
            on(vec![
                fill(X),
                text(
                    Text {
                        face: Face::Sans,
                        shows: vec!["Hgo".into()],
                        size,
                        tm: tm.map(Into::into),
                        ..Text::default()
                    },
                    K.clone(),
                    |_| {},
                ),
            ]),
        );
    }
    // Признак «прозрачная покраска» у глифа FreeType (`research/27` §17.11 п. 1, §17.1;
    // замер шага 5г, `method/m_text17.py`, `m_text17b.py`): его дают альфы (`ca`, `CA`) и
    // режим вне Normal, Darken, Lighten; `op` — только вместе с Darken или Lighten. Строка
    // из косых краёв, кегль 24, на странице 200 × 40 pt.
    type Set = fn(&mut Fill);
    let flags: [(&str, Set); 6] = [
        ("ca", |p| p.ca = Some("0.9999999".into())),
        ("CA", |p| p.extra = Some("/CA 0.9999999".into())),
        ("op", |p| {
            p.op = true;
            p.opm = Some(1);
        }),
        ("multiply", |p| p.mode = Some("Multiply".into())),
        ("darken", |p| p.mode = Some("Darken".into())),
        ("darken-op", |p| {
            p.mode = Some("Darken".into());
            p.op = true;
            p.opm = Some(1);
        }),
    ];
    for (name, f) in flags {
        let mut sc = on(vec![text(
            Text {
                face: Face::Sans,
                shows: vec!["WAVMNKXZWAVMN".into()],
                size: 24,
                tm: Some("0.99 0.12 -0.12 0.99 3 6 Tm".into()),
                ..Text::default()
            },
            K.clone(),
            f,
        )]);
        sc.size = Some((200, 40));
        add(&format!("sans-признак-{name}"), sc);
    }
    // Type 3 (`research/27` §17.11 пп. 2–3; ревью диффа шага 5в, п. 7): `d0` — процедура
    // рисует прямо на устройство компоновщика, признак у её заливки и обводки (как у пути,
    // с `op`); `d1` с кэшем — без признака; `d1` с отказом кэша (300 pt) — с признаком.
    let ca: Set = |p| p.ca = Some("0.9999999".into());
    let op: Set = |p| {
        p.op = true;
        p.opm = Some(1);
    };
    let tilted = "0.99 0.12 -0.12 0.99 3 4 Tm";
    for (name, shows, size, tm, f) in [
        ("d0-ca", "bbbbbb", 30, tilted, ca),
        ("d0-op", "bbbbbb", 30, tilted, op),
        ("d1-ca", "aaaaaa", 30, "1 0 0 1 3 4 Tm", ca),
        ("d1-op", "aaaaaa", 30, "1 0 0 1 3 4 Tm", op),
        (
            "d1-большой-ca",
            "a",
            300,
            "0.99 0.12 -0.12 0.99 -40 -100 Tm",
            ca,
        ),
    ] {
        let mut sc = on(vec![text(
            Text {
                face: Face::Slanted,
                shows: vec![shows.into()],
                size,
                tm: Some(tm.into()),
                stroke: Some("0 0 0 1 K".into()),
                ..Text::default()
            },
            K.clone(),
            f,
        )]);
        sc.size = Some((200, 40));
        add(&format!("t3-признак-{name}"), sc);
    }
    // Вложенный `BT…ET` (ревью диффа шагов 5а и 5б, п. 2): глиф Type 3 вызывает форму с
    // `/Group`, внутри — свой текст. Записи `BT…ET` — по уровням: `ET` формы группу `TK`
    // внешнего текста не закрывает (ISO 32000-1 §9.3.8: группа — весь внешний текстовый
    // объект). gs жалуется («Text group pushed but no ET found»): `ET` формы снимает его
    // группу текста. Двойник — `TK` false, один глиф: группы `TK` нет, выход по стандарту
    // тот же.
    let nested = |tk: Option<bool>, shows: &[&str], ca: Option<&str>| {
        on(vec![
            fill(C),
            text(
                Text {
                    face: Face::Nested,
                    shows: shows.iter().map(|s| s.to_string()).collect(),
                    size: 9,
                    tk,
                    ..Text::default()
                },
                m.clone(),
                |p| p.ca = ca.map(Into::into),
            ),
        ])
    };
    standard.push(
        case("Т-вложенный-bt", &nested(None, &["d"], Some("0.5")))
            .standard_as(
                "ISO 32000-1 §9.3.8: группа TK — весь внешний текст, вложенный ET её не снимает",
                &nested(Some(false), &["d"], Some("0.5")),
            )
            .complaint(),
    );
    add("вложенный-bt-ca1", nested(None, &["dd"], None));
    // Глиф `d0` с перекрытием заливок и изображение в глифе `d0` (п. 5): без маски и под
    // маской состояния, `TK` true и false.
    let nested_masked = |tk: Option<bool>, shows: &[&str]| {
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(150))]),
            text(
                Text {
                    face: Face::Nested,
                    shows: shows.iter().map(|s| s.to_string()).collect(),
                    size: 9,
                    tk,
                    ..Text::default()
                },
                m.clone(),
                half,
            ),
        ])
    };
    // Замер: глиф `d0` под маской при `TK` true и изображение без маски совпали с gs.
    // Изображение в глифе при показе под маской (gs: группа показа) и перекрытие заливок
    // одного глифа `d0` под маской при `TK` false (по стандарту глиф — один объект) —
    // `R10+`.
    for (name, glyph) in [("d0-полосы", "e"), ("изобр-в-глифе", "i")] {
        add(name, nested(None, &[glyph], Some("0.5")));
        add(
            &format!("{name}-tk-false"),
            nested(Some(false), &[glyph], Some("0.5")),
        );
        let masked = case(
            format!("Т-{name}-под-маской"),
            &nested_masked(None, &[glyph]),
        );
        standard.push(if glyph == "i" {
            masked.expect(Expect::NotReady("R10+ (S1-20)"))
        } else {
            masked
        });
        standard.push(
            case(
                format!("Т-{name}-под-маской-tk-false"),
                &nested_masked(Some(false), &[glyph]),
            )
            .expect(Expect::NotReady("R10+ (S1-20)")),
        );
    }
    // Группа и мягкая маска внутри глифа `d1` с кэшем (п. 9). Замер: свой ≠ gs (форму с
    // `/Group` gs не рисует и жалуется; маска — иначе) — `R10+` до модели. Копятся только
    // заливки уровня `d1`: в «черновике» заливки группы и маски — свои объекты.
    for (name, glyph) in [("группа-в-глифе-d1", "g"), ("маска-в-глифе-d1", "m")]
    {
        for (suffix, ca) in [("", Some("0.5")), ("-ca1", None)] {
            let c = case(format!("Т-{name}{suffix}"), &nested(None, &[glyph], ca))
                .expect(Expect::NotReady("R10+ (S1-20)"));
            standard.push(if glyph == "g" { c.complaint() } else { c });
        }
    }
    // Маска в глифе и одна полоса: `d1` с кэшем — `R10+` (как выше); `d0` — тоже `R10+`:
    // маску, заданную в процедуре глифа, gs рисует цветом, зависящим от устройства (замер
    // ревью диффа шага 6, С1). Тест `glyph_collects_own_level`: в «черновике» оба рисуют
    // одно и то же.
    standard.push(
        case("Т-маска-полоса-d1", &nested(None, &["n"], Some("0.5")))
            .expect(Expect::NotReady("R10+ (S1-20)")),
    );
    add("маска-полоса-d0", nested(None, &["o"], Some("0.5")));
    // Type 1 (`/FontFile`): тот же путь FreeType.
    for (name, size, ca) in [("type1", 9, None), ("type1-ca", 13, Some("0.5"))] {
        add(
            name,
            on(vec![
                fill(X),
                text(
                    Text {
                        face: Face::Type1,
                        shows: vec!["AA".into()],
                        size,
                        ..Text::default()
                    },
                    K.clone(),
                    |p| p.ca = ca.map(Into::into),
                ),
            ]),
        );
    }
    // Оверпринт: над плашкой; с `ca` 0,5 — группа `TK` при оверпринте (§10).
    for (name, ca) in [("оп", None), ("оп-ca", Some("0.5"))] {
        add(
            name,
            on(vec![
                fill(Col::SepA(180)),
                text(square(&["aa"], None), m.clone(), |p| {
                    p.op = true;
                    p.ca = ca.map(Into::into);
                }),
            ]),
        );
    }
    // Ревью диффа шагов 5а и 5б, п. 10–11. Строка показа вставлена в `(…) Tj` как есть:
    // `a) Tj <операторы> (a` — второй показ после операторов.
    // `TK` с `op` и разными цветами показов (над плашкой, `ca` 0,5).
    add(
        "tk-оп-цвета",
        on(vec![
            fill(Col::SepA(180)),
            text(square(&["a) Tj 1 0 0 0 k (a"], None), m.clone(), |p| {
                p.op = true;
                p.ca = Some("0.5".into());
            }),
        ]),
    );
    // Смена `Tr` 4 → 0 внутри `BT…ET` (`ca` 0,5, `TK` true).
    add(
        "tk-tr4-tr0",
        on(vec![
            fill(C),
            text(
                Text {
                    shows: vec!["a) Tj 0 Tr (a".into()],
                    render: 4,
                    ..Text::default()
                },
                m.clone(),
                half,
            ),
        ]),
    );
    // `ca` вне [0, 1] у группы `TK` (`unit()`): gs жалуется и чинит — страница «Илья»,
    // в «черновике» 1,5 — как 1.
    standard.push(
        case(
            "Т-tk-ca-1.5",
            &on(vec![
                fill(C),
                text(square(&["a", "a"], None), m.clone(), |p| {
                    p.ca = Some("1.5".into())
                }),
            ]),
        )
        .expect(Expect::NotReady("Ilya"))
        .complaint(),
    );
    // Текстовая обтравка: `Tr` 7 и 4 с заливкой под ней (TrueType: обтравка Type 3 —
    // строка очереди S1-18).
    for (name, render, ca) in [("tr7", 7, None), ("tr4-ca", 4, Some("0.5"))] {
        add(
            name,
            on(vec![
                fill(C),
                text(
                    Text {
                        face: Face::Sans,
                        shows: vec!["HV".into()],
                        render,
                        clip_fill: Some(Col::Cmyk([0, 0, 255, 0])),
                        ..Text::default()
                    },
                    m.clone(),
                    |p| p.ca = ca.map(Into::into),
                ),
            ]),
        );
    }
    add(
        "tr3",
        on(vec![
            fill(C),
            text(
                Text {
                    shows: vec!["aa".into()],
                    render: 3,
                    ..Text::default()
                },
                m.clone(),
                half,
            ),
        ]),
    );
    // В группах и в маске.
    add(
        "в-выбивающей-группе",
        on(vec![
            fill(C),
            Item::Group(
                vec![
                    fill_with(K50, half),
                    text(square(&["aa"], None), m.clone(), half),
                ],
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        ]),
    );
    add(
        "в-маске",
        on(vec![
            fill(C),
            state_mask(vec![text(square(&["aa"], None), Col::Gray(255), half)]),
            fill(K),
        ]),
    );
    // `Т-маска-полоса-d0` — `R10+` (выше); строки файла — на прежнем месте.
    for c in cases.iter_mut().filter(|c| c.name == "Т-маска-полоса-d0") {
        c.expect = Expect::NotReady("R10+ (S1-20)");
    }
    cases.extend(standard);
    cases
}

/// `pdf.by_standard` о маске состояния у своей `/SMask` — только если после изображения
/// под той же маской что-то рисуется (иначе разницы с gs нет; ревью диффа шага 5а, п. 9).
#[test]
fn glyph_collects_own_level() {
    // Ревью диффа шагов 5а и 5б, п. 9: глиф `d1` с кэшем копит только заливки уровня
    // своего `d1`; заливка содержимого маски, построенной внутри глифа, — объект маски.
    // Одна полоса без перекрытия: объединение `d1` равно заливке `d0`, «черновик» даёт
    // одни пластины.
    let cases = all();
    let plates = |name: &str, dpi: u32| {
        let case = cases.iter().find(|c| c.name == name).expect("случай");
        let mut options = common::gs_options(dpi);
        options.draft = true;
        ours(&case.pdf, &options).expect("рендер").0
    };
    for dpi in [72, 300] {
        let (d1, d0) = (
            plates("Т-маска-полоса-d1", dpi),
            plates("Т-маска-полоса-d0", dpi),
        );
        for (a, b) in d1.plates.iter().zip(&d0.plates) {
            assert!(
                a.ink == b.ink,
                "{dpi} dpi, {}: d1 ≠ d0",
                String::from_utf8_lossy(&a.name)
            );
        }
    }
}

#[test]
fn smask_state_note_only_with_later_object() {
    let cases = all();
    let codes = |name: &str| {
        let case = cases.iter().find(|c| c.name == name).expect("случай");
        ours(&case.pdf, &common::gs_options(72)).expect("рендер").1
    };
    assert!(!codes("Из-smask-под-маской").contains(&ifpdf_color::BY_STANDARD));
    assert!(codes("Из-smask-под-маской-и-заливка").contains(&ifpdf_color::BY_STANDARD));
}

/// Обводка: путь от угла плитки, оператор, цвет обводки, заливки (`B`, `b`), линия,
/// тело `ExtGState`.
/// `/SA` не задан — явный `false`: иначе ниже 150 dpi gs подгоняет сам, а свой рендер — нет
/// (S1-24: запись `pdf.by_standard` счёта обводки, табл. 52).
/// Шейдинг `shade` операцией: `sh` под обтравкой `path` (по умолчанию `1 1 8 8 re`) или
/// заливка пути узором (`pattern`) с состоянием `f`.
fn shade(shade: Shade, pattern: bool, path: Option<&str>, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Shade(
        Box::new(Shading {
            shade,
            pattern,
            path: path.map(str::to_string),
            stroke: None,
        }),
        p,
    )
}

/// Треугольник с дробными вершинами внутри операции: край не на сетке ни при одном dpi.
const TRIANGLE: &str = "1.3 1.2 m 8.7 2.1 l 4.4 8.6 l h";

/// Прямоугольник с краями x = 1,88 и 8,2: при 72, 150, 300 и 600 dpi край задевает
/// столбец меньше чем на половину — у узора в группе шейдинга gs его теряет (замер `pat`:
/// пиксели вне рамки пути, округлённой до ближайших целых).
const QUAD: &str = "1.88 1.2 m 8.2 1.2 l 8.2 8.7 l 1.88 8.7 l h";

/// Ш — шейдинги в компоновщике (шаг 5г; `research/27` §7.2, §7.4, §9.1; `research/26`
/// §10.3; замер `method/m_shade.py`): H1–H5 и SP4 §15, осевой и радиальный с альфой и
/// режимами (идемпотентными и нет), оверпринт (OPM у шейдинга — 0), под мягкой маской, в
/// группах и в содержимом маски; узор-шейдинг — как gs без временной группы шейдинга, в
/// ней — по стандарту (gs урезает край и теряет оверпринт; двойник — `sh` под обтравкой
/// тем же путём); `B` с узором-шейдингом без неявной группы и в ней (`R10+`).
fn shadings() -> Vec<Case> {
    let mut cases = Vec::new();
    let ca = |v: &'static str| move |p: &mut Fill| p.ca = Some(v.into());
    let mode = |m: &'static str| move |p: &mut Fill| p.mode = Some(m.into());
    let mode_ca = |m: &'static str, v: &'static str| {
        move |p: &mut Fill| {
            p.mode = Some(m.into());
            p.ca = Some(v.into());
        }
    };
    let op = |opm: u8, extra: Option<&'static str>| {
        move |p: &mut Fill| {
            p.op = true;
            p.opm = Some(opm);
            if let Some(extra) = extra {
                p.extra = Some(extra.into());
            }
        }
    };
    let none = |_: &mut Fill| {};
    let mut add = |name: &str, items: Vec<Item>| cases.push(case(format!("Ш-{name}"), &on(items)));
    // §15: H1–H3, H5 — `sh` сплошным K; H4 — узором (в группе шейдинга, ниже).
    add(
        "H1",
        vec![fill(C), shade(Shade::FlatK, false, None, ca("0.5"))],
    );
    add(
        "H2",
        vec![
            fill(C),
            shade(Shade::FlatK, false, None, mode_ca("Multiply", "0.5")),
        ],
    );
    add(
        "H3",
        vec![fill(C), shade(Shade::FlatK, false, None, mode("Screen"))],
    );
    add(
        "H3-ca",
        vec![
            fill(C),
            shade(Shade::FlatK, false, None, mode_ca("Screen", "0.5")),
        ],
    );
    for v in ["0.3", "0.1", "0.998"] {
        add(
            &format!("H5-ca{v}"),
            vec![shade(Shade::FlatK, false, None, ca(v))],
        );
    }
    // Осевой и радиальный: альфа, режимы идемпотентные (прямо) и нет (выбивающая группа).
    add("рампа-K", vec![shade(Shade::RampK, false, None, none)]);
    add(
        "рампа-K-ca",
        vec![fill(C), shade(Shade::RampK, false, None, ca("0.5"))],
    );
    add(
        "рампа-C-multiply",
        vec![fill(M), shade(Shade::RampC, false, None, mode("Multiply"))],
    );
    add(
        "рампа-C-darken",
        vec![fill(X), shade(Shade::RampC, false, None, mode("Darken"))],
    );
    add(
        "рампа-C-darken-ca",
        vec![
            fill(X),
            shade(Shade::RampC, false, None, mode_ca("Darken", "0.5")),
        ],
    );
    add(
        "радиальный-M",
        vec![fill(C), shade(Shade::RadialM, false, None, none)],
    );
    add(
        "радиальный-M-luminosity-ca",
        vec![
            fill(C),
            shade(Shade::RadialM, false, None, mode_ca("Luminosity", "0.7")),
        ],
    );
    add(
        "радиальный-M-screen",
        vec![
            fill(K50),
            shade(Shade::RadialM, false, None, mode("Screen")),
        ],
    );
    add(
        "радиальный-M-difference-ca",
        vec![
            fill(X),
            shade(Shade::RadialM, false, None, mode_ca("Difference", "0.6")),
        ],
    );
    add(
        "рампа-K-AIS",
        vec![
            fill(C),
            shade(Shade::RampK, false, None, |p| {
                p.ca = Some("0.5".into());
                p.ais = true;
            }),
        ],
    );
    add(
        "треугольник-ca",
        vec![
            fill(C),
            shade(Shade::RampK, false, Some(TRIANGLE), ca("0.5")),
        ],
    );
    // Оверпринт: плашка сохраняет C; CMYK — OPM 0 и при OPM 1 (все процессные).
    add(
        "рампа-B-op",
        vec![fill(C), shade(Shade::RampB, false, None, op(1, None))],
    );
    add(
        "рампа-B-op-ca",
        vec![
            fill(C),
            shade(Shade::RampB, false, None, op(1, Some("/ca 0.5"))),
        ],
    );
    add(
        "рампа-B-op-multiply",
        vec![
            fill(C),
            shade(Shade::RampB, false, None, op(1, Some("/BM /Multiply"))),
        ],
    );
    // Идемпотентный режим с `op` — временная группа §9.1 (иначе режим потерян).
    add(
        "рампа-B-op-darken",
        vec![
            fill(Col::N([51, 102, 153, 25, 0, 180])),
            shade(Shade::RampB, false, None, op(1, Some("/BM /Darken"))),
        ],
    );
    add(
        "рампа-B-op-screen-ca",
        vec![
            fill(C),
            shade(
                Shade::RampB,
                false,
                None,
                op(1, Some("/BM /Screen /ca 0.5")),
            ),
        ],
    );
    add(
        "рампа-C-op-opm1",
        vec![fill(M), shade(Shade::RampC, false, None, op(1, None))],
    );
    add(
        "рампа-C-op-opm0-ca",
        vec![
            fill(M),
            shade(Shade::RampC, false, None, op(0, Some("/ca 0.5"))),
        ],
    );
    // SP4: плашка B только в шейдинге — пластина B (`sh`).
    add("SP4-sh", vec![shade(Shade::FlatB, false, None, ca("0.5"))]);
    // Под мягкой маской (§7.2): группа маски, внутри альфа 1.
    let half = || {
        Item::Mask(
            vec![
                Item::Fill(Col::Gray(255), Fill::default()),
                fill(Col::Gray(100)),
            ],
            Mask::default(),
        )
    };
    add(
        "маска-рампа-K",
        vec![fill(C), half(), shade(Shade::RampK, false, None, none)],
    );
    add(
        "маска-рампа-K-ca",
        vec![fill(C), half(), shade(Shade::RampK, false, None, ca("0.5"))],
    );
    add(
        "маска-рампа-C-multiply",
        vec![
            fill(M),
            half(),
            shade(Shade::RampC, false, None, mode("Multiply")),
        ],
    );
    add(
        "маска-рампа-C-darken",
        vec![
            fill(X),
            half(),
            shade(Shade::RampC, false, None, mode("Darken")),
        ],
    );
    add(
        "маска-рампа-B-op",
        vec![
            fill(C),
            half(),
            shade(Shade::RampB, false, None, op(1, None)),
        ],
    );
    add(
        "маска-узор-K-ca",
        vec![
            fill(C),
            half(),
            shade(Shade::RampK, true, Some(TRIANGLE), ca("0.5")),
        ],
    );
    // В группах и в содержимом маски.
    let group = |items: Vec<Item>, isolated: bool, knockout: bool, ca: Option<&str>| {
        Item::Group(
            items,
            Group {
                isolated,
                knockout,
                ca: ca.map(str::to_string),
                ..Group::default()
            },
        )
    };
    add(
        "группа-изолированная",
        vec![
            fill(C),
            group(
                vec![fill(M), shade(Shade::RampK, false, None, ca("0.5"))],
                true,
                false,
                Some("0.7"),
            ),
        ],
    );
    add(
        "группа-выбивающая",
        vec![
            fill(C),
            group(
                vec![
                    fill(M),
                    shade(Shade::RadialM, false, None, mode_ca("Multiply", "0.5")),
                ],
                false,
                true,
                None,
            ),
        ],
    );
    add(
        "в-маске",
        vec![
            fill(C),
            Item::Mask(
                vec![shade(Shade::RampK, false, None, none)],
                Mask::default(),
            ),
            fill(K),
        ],
    );
    add(
        "в-маске-ca",
        vec![
            fill(C),
            Item::Mask(
                vec![
                    fill(Col::Gray(200)),
                    shade(Shade::RadialM, false, None, ca("0.5")),
                ],
                Mask::default(),
            ),
            fill(K),
        ],
    );
    // Узор-шейдинг без группы шейдинга — как gs (охват как у заливки, оверпринт есть).
    add(
        "узор-рампа-K",
        vec![fill(C), shade(Shade::RampK, true, Some(TRIANGLE), none)],
    );
    add(
        "узор-радиальный-M",
        vec![fill(C), shade(Shade::RadialM, true, None, none)],
    );
    add(
        "узор-рампа-B-op",
        vec![
            fill(C),
            shade(Shade::RampB, true, Some(TRIANGLE), op(1, None)),
        ],
    );
    add(
        "узор-darken",
        vec![
            fill(X),
            shade(Shade::RampC, true, Some(TRIANGLE), mode("Darken")),
        ],
    );
    // `B` с узором-шейдингом без неявной группы: шейдинг, затем обводка.
    let fill_stroke = |shade: Shade, extra: Option<&'static str>| {
        let p = Fill {
            extra: extra.map(str::to_string),
            ..Fill::default()
        };
        Item::Shade(
            Box::new(Shading {
                shade,
                pattern: true,
                path: Some(TRIANGLE.into()),
                stroke: Some("1.5 w 0 0 0 1 K".into()),
            }),
            p,
        )
    };
    add(
        "узор-B",
        vec![fill(C), fill_stroke(Shade::RampC, Some("/SA false"))],
    );
    // S1-85 step 1: the implicit group of a shading `B` (rule R1) draws.
    cases.push(case(
        "Ш-узор-B-ca",
        &on(vec![
            fill(C),
            fill_stroke(Shade::RampC, Some("/SA false /ca 0.5")),
        ]),
    ));
    // Узор-шейдинг в группе шейдинга (§7.4): по стандарту, двойник — `sh` под обтравкой
    // тем же путём с тем же состоянием (gs рисует его как по стандарту).
    let twin_pair = |name: &str, under: Option<Col>, kind: Shade, f: &dyn Fn(&mut Fill)| {
        let items = |pattern: bool| {
            let mut v = Vec::new();
            if let Some(c) = under.clone() {
                v.push(fill(c));
            }
            v.push(shade(kind, pattern, Some(QUAD), |p| f(p)));
            on(v)
        };
        case(format!("Ш-{name}"), &items(true))
            .standard_as("ISO 32000-1 §8.7.4.4, §11.7.4.3", &items(false))
            .gs_mode_as_gs()
    };
    cases.push(twin_pair("H4", Some(C), Shade::FlatK, &|p| {
        p.ca = Some("0.5".into())
    }));
    cases.push(twin_pair("SP4", None, Shade::FlatB, &|p| {
        p.ca = Some("0.5".into())
    }));
    cases.push(twin_pair(
        "узор-рампа-K-ca",
        Some(C),
        Shade::RampK,
        &|p| p.ca = Some("0.5".into()),
    ));
    cases.push(twin_pair(
        "узор-multiply",
        Some(M),
        Shade::RampC,
        &|p| p.mode = Some("Multiply".into()),
    ));
    // Ревью диффа шага 5г, пп. 4–5: `B` узором с `OP` без неявной группы; узор с
    // `/Background` и `sh` с `/BBox` меньше обтравки при `ca 0.5`.
    cases.push(case(
        "Ш-узор-B-OP",
        &on(vec![
            fill(C),
            fill_stroke(Shade::RampC, Some("/SA false /OP true /op true /OPM 1")),
        ]),
    ));
    // Узор с фоном при `ca 0.5` — путь `QUAD` (край задет меньше чем наполовину при всех
    // dpi): gs режет рамкой группы шейдинга и фон (§18.5) — по стандарту; двойник — та же
    // заливка при `ca` 1 в неизолированной выбивающей группе формы с `ca 0.5` (рамка
    // группы формы не режет, группы шейдинга нет).
    let background = |group: bool| {
        let paint = |p: &mut Fill| p.ca = (!group).then(|| "0.5".into());
        let item = shade(Shade::RampCBackground, true, Some(QUAD), paint);
        let item = if group {
            Item::Group(
                vec![item],
                Group {
                    knockout: true,
                    ca: Some("0.5".into()),
                    ..Group::default()
                },
            )
        } else {
            item
        };
        on(vec![fill(M), item])
    };
    cases.push(
        case("Ш-узор-фон-ca", &background(false))
            .standard_as("ISO 32000-1 §8.7.4.4, §11.7.4.3", &background(true))
            .gs_mode_as_gs(),
    );
    cases.push(case(
        "Ш-узор-фон",
        &on(vec![
            fill(M),
            shade(Shade::RampCBackground, true, None, |_| {}),
        ]),
    ));
    for (name, kind, pattern) in [
        ("sh-фон", Shade::RampCBackground, false),
        ("sh-BBox", Shade::RampCBBox, false),
        ("узор-BBox", Shade::RampCBBox, true),
    ] {
        for alpha in [None, Some("0.5")] {
            let suffix = if alpha.is_some() { "-ca" } else { "" };
            cases.push(case(
                format!("Ш-{name}{suffix}"),
                &on(vec![
                    fill(M),
                    shade(kind, pattern, None, |p| p.ca = alpha.map(Into::into)),
                ]),
            ));
        }
    }
    cases.push(twin_pair("узор-B-op-ca", Some(C), Shade::RampB, &|p| {
        p.op = true;
        p.opm = Some(1);
        p.ca = Some("0.5".into());
    }));
    cases.push(twin_pair(
        "узор-B-op-screen",
        Some(C),
        Shade::RampB,
        &|p| {
            p.op = true;
            p.opm = Some(1);
            p.mode = Some("Screen".into());
        },
    ));
    // Шейдинг в ICCBased sRGB под группой страницы со своим пространством: цвета идут
    // связью в пространство группы, ею же — проверка линейности (`research/26` §6.9,
    // `research/27` §6.7; A4 шага 5г). У RGB-группы связь тождественна.
    for cs in ["/DeviceGray", "/DeviceRGB"] {
        cases.push(case(
            format!("Ш-sRGB-в-группе-{}", &cs[7..]),
            &Scene {
                page: Some(Page {
                    cs: Some(cs.into()),
                    ..Page::default()
                }),
                items: vec![shade(Shade::RampIcc, false, None, none)],
                enabler: true,
                ..Scene::default()
            },
        ));
    }
    // Ревью диффа шага 5г, п. 2; `research/27` §18.2, §18.6 Г1–Г5, Г7: проверка
    // линейности под группой со своим пространством — связью «пространство шейдинга →
    // группа»; тождество — только у равных профилей; серый в CMYK — кривая K.
    let page_cs = |name: &str, kind: Shade, cs: &str| {
        case(
            format!("Ш-{name}-в-группе-{}", &cs[7..]),
            &Scene {
                page: Some(Page {
                    cs: Some(cs.into()),
                    ..Page::default()
                }),
                items: vec![shade(kind, false, None, none)],
                enabler: true,
                ..Scene::default()
            },
        )
    };
    for (name, kind) in [
        ("CMYK", Shade::RampCmyk),
        ("Gray", Shade::RampGray),
        ("RGB", Shade::RampRgb),
    ] {
        for cs in ["/DeviceGray", "/DeviceRGB", "/DeviceCMYK"] {
            cases.push(page_cs(name, kind, cs));
        }
    }
    cases.push(page_cs("B2", Shade::RampB2, "/DeviceRGB"));
    // Без группы страницы: серый — кривая K, CMYK — тождество.
    for (name, kind) in [("CMYK", Shade::RampCmyk), ("Gray", Shade::RampGray)] {
        cases.push(case(
            format!("Ш-{name}-без-группы"),
            &on(vec![shade(kind, false, None, none)]),
        ));
    }
    // Группа формы `/CS /DeviceRGB`: изолированная — связью группы, неизолированная —
    // `/CS` не действует (Г5).
    for isolated in [true, false] {
        cases.push(case(
            format!("Ш-CMYK-в-форме-RGB-{}", if isolated { "I" } else { "не-I" }),
            &on(vec![Item::Group(
                vec![shade(Shade::RampCmyk, false, None, none)],
                Group {
                    isolated,
                    cs: Some("/DeviceRGB".into()),
                    ..Group::default()
                },
            )]),
        ));
    }
    cases
}

/// ШМ — шейдинг в мягкой маске и под ней (шаг 6; `research/27` §18.3, §18.6 М1–М8):
/// маска Luminosity, в `/G` — осевой шейдинг на всю операцию, под маской — K 100 % над C
/// (пластина K — маска, §8.3). Случаи и их число — коммитом до первой сверки с gs.
fn mask_shadings() -> Vec<Case> {
    let mut cases = Vec::new();
    let none = |_: &mut Fill| {};
    let sm = |v: &'static str| move |p: &mut Fill| p.extra = Some(format!("/SM {v}"));
    // `before` — до `gs` с маской, `after` — между ним и объектом под маской.
    let scene = |inner: Vec<Item>, mask: Mask, before: Vec<Item>, after: Vec<Item>| {
        let mut items = vec![fill(C)];
        items.extend(before);
        items.push(Item::Mask(inner, mask));
        items.extend(after);
        items.push(fill(K));
        on(items)
    };
    let knee = || shade(Shade::KneeCmyk, false, None, none);
    let iso = |items: Vec<Item>, cs: &str| {
        Item::Group(
            items,
            Group {
                isolated: true,
                cs: Some(cs.into()),
                ..Group::default()
            },
        )
    };
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("ШМ-{name}"), &sc));
    // М1: `/CS` группы маски на проверку не влияет.
    for (name, cs) in [
        ("gray", Some("/DeviceGray")),
        ("rgb", Some("/DeviceRGB")),
        ("cmyk", Some("/DeviceCMYK")),
        ("без-cs", None),
    ] {
        let mask = Mask {
            cs: cs.map(Into::into),
            ..Mask::default()
        };
        add(
            &format!("1-{name}"),
            scene(vec![knee()], mask, vec![], vec![]),
        );
    }
    // М2: RGB — практически линейно; `/SM` внутри маски.
    for v in ["0.02", "0.001"] {
        add(
            &format!("2-rgb-sm{v}"),
            scene(
                vec![shade(Shade::RampRgb, false, None, sm(v))],
                Mask::default(),
                vec![],
                vec![],
            ),
        );
    }
    // М3: ICCBased — служебный профиль по числу компонент.
    add(
        "3-icc-wide",
        scene(
            vec![shade(Shade::RampIccWide, false, None, none)],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "3-icc-cmyk",
        scene(
            vec![shade(Shade::RampIccCmyk, false, None, none)],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // М4: серый — тождество; сшитая функция делится только на своей границе.
    add(
        "4-gray-sm0.2",
        scene(
            vec![shade(Shade::RampGray, false, None, sm("0.2"))],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "4-gray-сшитая-sm0.2",
        scene(
            vec![shade(Shade::StitchedGray, false, None, sm("0.2"))],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // М5: изолированная группа с `/CS` в маске — служебный профиль её пространства.
    // CMYK в служебный RGB: у профилей маски описан только Y (`research/27` §8.3), а
    // проверка §6.9 идёт по трём каналам RGB — граница кусков у излома у gs другая (замер
    // шага 6: столбцы 7–8 при 72 dpi), модели нет.
    let mut nested = |name: &str, sc: Scene, label: &'static str| {
        cases.push(case(format!("ШМ-{name}"), &sc).expect(Expect::NotReady(label)));
    };
    nested(
        "5-rgb-cmyk",
        scene(
            vec![iso(vec![knee()], "/DeviceRGB")],
            Mask::default(),
            vec![],
            vec![],
        ),
        "R5+",
    );
    // Буфер RGB в служебный CMYK: обратной таблицы CMYK маски нет в описании.
    nested(
        "5-cmyk-rgb-вложенная",
        scene(
            vec![iso(
                vec![iso(
                    vec![
                        fill(Col::Rgb([230, 40, 10])),
                        shade(Shade::RampRgb, false, None, none),
                    ],
                    "/DeviceRGB",
                )],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
        "R10+ (S1-20)",
    );
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("ШМ-{name}"), &sc));
    add(
        "5-rgb-rgb",
        scene(
            vec![iso(
                vec![shade(Shade::RampRgb, false, None, none)],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-rgb-заливки",
        scene(
            vec![iso(
                vec![
                    fill(Col::Rgb([230, 40, 10])),
                    fill_with(Col::Rgb([20, 90, 250]), |p| p.ca = Some("0.5".into())),
                ],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-cmyk-cmyk",
        scene(
            vec![iso(vec![knee()], "/DeviceCMYK")],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // Серый во вложенной CMYK-группе маски: связь служебных профилей или только K, как
    // у серого в CMYK-группе вне маски (`research/23` §4.4) — §18.3 не говорит.
    add(
        "5-cmyk-gray",
        scene(
            vec![iso(
                vec![shade(Shade::RampGray, false, None, none)],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-cmyk-серые-заливки",
        scene(
            vec![iso(
                vec![
                    fill(Col::Gray(200)),
                    fill_with(Col::Gray(60), |p| p.ca = Some("0.5".into())),
                ],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-gray-rgb",
        scene(
            vec![iso(
                vec![shade(Shade::RampRgb, false, None, none)],
                "/DeviceGray",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-rgb-не-I",
        scene(
            vec![Item::Group(
                vec![knee()],
                Group {
                    cs: Some("/DeviceRGB".into()),
                    ..Group::default()
                },
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // М6: состояние маски — снятое при `gs`: (а) `/SM` после `gs` с маской, (б) до него,
    // (в) в том же `ExtGState`; то же с `/RI`.
    for (name, keys) in [("sm", "/SM 0.2"), ("ri", "/RI /Perceptual")] {
        add(
            &format!("6а-{name}"),
            scene(
                vec![knee()],
                Mask::default(),
                vec![],
                vec![Item::State(keys.into())],
            ),
        );
        add(
            &format!("6б-{name}"),
            scene(
                vec![knee()],
                Mask::default(),
                vec![Item::State(keys.into())],
                vec![],
            ),
        );
        add(
            &format!("6в-{name}"),
            scene(
                vec![knee()],
                Mask {
                    extra: Some(keys.into()),
                    ..Mask::default()
                },
                vec![],
                vec![],
            ),
        );
    }
    // Цвет заливки до `gs` с маской и заливка без цвета в маске: что ещё берётся из
    // снятого состояния (§18.3 п. 6 — «копия состояния»).
    add(
        "6-цвет",
        scene(
            vec![Item::Raw("1 1 8 8 re f".into())],
            Mask::default(),
            vec![Item::Raw("0.6 g".into())],
            vec![],
        ),
    );
    // Цвет вызывающего при `/CS` группы маски и в группе формы с `/CS`.
    for (name, cs, color) in [
        ("6-цвет-cs-gray", Some("/DeviceGray"), "0.6 g"),
        ("6-цвет-cs-rgb", Some("/DeviceRGB"), "0.6 g"),
        ("6-цвет-cmyk", None, "0 1 0 0 k"),
        ("6-цвет-cmyk-cs-gray", Some("/DeviceGray"), "0 1 0 0 k"),
    ] {
        add(
            name,
            scene(
                vec![Item::Raw("1 1 8 8 re f".into())],
                Mask {
                    cs: cs.map(Into::into),
                    ..Mask::default()
                },
                vec![Item::Raw(color.into())],
                vec![],
            ),
        );
    }
    for (name, isolated, cs) in [
        ("6-цвет-группа-формы-cs", true, Some("/DeviceRGB")),
        ("6-цвет-группа-формы", true, None),
    ] {
        add(
            name,
            on(vec![
                fill(C),
                Item::Raw("0 0.6 0 0 k".into()),
                Item::Group(
                    vec![Item::Raw("1 1 4 8 re f".into())],
                    Group {
                        isolated,
                        cs: cs.map(Into::into),
                        ..Group::default()
                    },
                ),
            ]),
        );
    }
    // Обтравка при `gs` — тоже из снятого состояния: шейдинг маски рисуется под ней, и
    // разбиение шейдинга на трапеции идёт по её рамке (страница корпуса `78c88a21512e`
    // стр. 1176: без обтравки вызывающего — разница в 1 уровень). Шейдинг маски повёрнут;
    // `RampGray` вне страницы — только ради ресурса `/SRampGray`.
    for (name, cm) in [
        ("6-обтравка-повёрнутый", "0.6 0.8 -0.8 0.6 3.3 -0.7"),
        ("6-обтравка-прямой", "1 0 0 1 0 0"),
    ] {
        add(
            name,
            scene(
                vec![
                    shade(Shade::RampGray, false, Some("-20 -20 1 1 re"), none),
                    Item::Raw(format!("q {cm} cm /SRampGray sh Q")),
                ],
                Mask::default(),
                vec![Item::Raw(
                    "1.3 1.2 m 9 1.6 l 8.7 6 l 7 9.2 4 8.9 1.4 7.3 c h W n".into(),
                )],
                vec![],
            ),
        );
    }
    // М7: `/BC` и `/TR` в проверке не участвуют.
    add(
        "7-bc",
        scene(
            vec![knee()],
            Mask {
                bc: vec!["0.3".into()],
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    add(
        "7-tr",
        scene(
            vec![knee()],
            Mask {
                tr: Tr::Square,
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    // М8: плашка страницы в маске — через запасное в уровнях серого маски; та же плашка
    // на странице (над плиткой) — «линейно всегда».
    let mut spot = scene(
        vec![shade(Shade::RampB3, false, None, none)],
        Mask::default(),
        vec![shade(Shade::RampB3, false, Some("1 11 8 8 re"), none)],
        vec![],
    );
    add("8-плашка", spot.clone());
    spot.items.remove(1);
    add("8-плашка-только-в-маске", spot);
    // Объект под маской — цель проверки — буфер родителя (§18.3): группа страницы RGB.
    let rgb_page = |items: Vec<Item>| Scene {
        page: Some(Page {
            cs: Some("/DeviceRGB".into()),
            ..Page::default()
        }),
        items,
        enabler: true,
        ..Scene::default()
    };
    let gray_mask = || {
        Item::Mask(
            vec![fill(Col::Gray(255)), fill(Col::Gray(100))],
            Mask::default(),
        )
    };
    for (name, kind) in [("rgb", Shade::RampRgb), ("cmyk", Shade::KneeCmyk)] {
        add(
            &format!("под-маской-{name}-в-группе-rgb"),
            rgb_page(vec![fill(C), gray_mask(), shade(kind, false, None, none)]),
        );
    }
    // Как в корпусе (`measurements.md`, шаг 6): группа страницы RGB; (1) в маске — серый
    // сшитый, под ней — RGB; (2) маска `/BC [0]` `/CS /DeviceGray`, в ней — изолированная
    // группа RGB с RGB-шейдингом, под маской — неизолированная группа.
    add(
        "как-корпус-1",
        rgb_page(vec![
            fill(C),
            Item::Mask(
                vec![shade(Shade::StitchedGray, false, None, none)],
                Mask {
                    cs: Some("/DeviceGray".into()),
                    ..Mask::default()
                },
            ),
            shade(Shade::RampRgb, false, None, none),
        ]),
    );
    add(
        "как-корпус-2",
        rgb_page(vec![
            fill(C),
            Item::Mask(
                vec![iso(
                    vec![shade(Shade::RampRgb, false, None, none)],
                    "/DeviceRGB",
                )],
                Mask {
                    bc: vec!["0".into()],
                    ..Mask::default()
                },
            ),
            Item::Group(vec![fill(Col::Rgb([200, 60, 30]))], Group::default()),
        ]),
    );
    // Ревью диффа шага 6 (`review.md`, решения координатора). С1а: сброс группы маски по
    // ISO 32000-1 §11.6.6 — при `gs` с маской уже действуют `/ca 0.5 /BM /Multiply` и
    // прежняя маска состояния; в новой маске две заливки с перекрытием — режим Normal,
    // альфа 1, маски нет.
    add(
        "6-сброс",
        scene(
            vec![
                fill(Col::Gray(230)),
                fill_with(Col::Gray(60), |p| p.out = true),
            ],
            Mask::default(),
            vec![
                Item::State("/ca 0.5 /BM /Multiply".into()),
                Item::Mask(vec![fill(Col::Gray(120))], Mask::default()),
            ],
            vec![],
        ),
    );
    // С2: оверпринт во вложенной CMYK-группе маски действует (буфер вычитательный): C на
    // всю операцию, затем `op` OPM 1 и M полосой — в полосе яркость C + M.
    add(
        "5-cmyk-op",
        scene(
            vec![iso(
                vec![
                    fill(C),
                    Item::State("/op true /OP true /OPM 1".into()),
                    Item::Raw("0 1 0 0 k 3 1 4 8 re f".into()),
                ],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // Ж2: серый объект в группе маски со служебным RGB (Gray → Rgb) и изолированная серая
    // группа внутри такой группы (буфер Gray → Rgb).
    add(
        "5-rgb-серые-полосы",
        scene(
            vec![iso(
                vec![Item::Raw(
                    "0.2 g 1 1 3 8 re f 0.55 g 4 1 2 8 re f 0.9 g 6 1 3 8 re f".into(),
                )],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-rgb-серая-группа",
        scene(
            vec![iso(
                vec![iso(
                    vec![Item::Raw("0.3 g 1 1 4 8 re f 0.7 g 5 1 4 8 re f".into())],
                    "/DeviceGray",
                )],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // Ж3: `AIS` и `TK` того же `ExtGState`, что `/SMask`, — после `/SMask` по порядку
    // ключей gs (`research/27` §18.3 п. 6), в снимок маски не входят. `AIS` различим
    // только плоскостью формы в выбивании (§6.5): в маске — выбивающая группа, в ней
    // белая заливка, затем под своей маской (серый 128) изолированная группа с заливкой
    // `ca 0.5` в углу. С `AIS` форма группы 128 — пропуск (белое остаётся), без `AIS` —
    // форма 255, группа выбивает белое. `ШМ-6-ais-в-маске` — `AIS` задан в потоке маски.
    // Прежние входы (замер gs после коммита ожиданий): выбивание заливок одной группы
    // форму не смотрит — `AIS` не различим; группа из одной заливки `ca 0` в выбивающем
    // родителе у gs не выбивает и без `AIS` (строка очереди) — заменены до пересчёта.
    let ais = |state: Option<&str>| {
        let mut inner: Vec<Item> = state.map(|s| Item::State(s.into())).into_iter().collect();
        inner.push(Item::Group(
            vec![
                fill(Col::Gray(255)),
                Item::Mask(vec![fill(Col::Gray(128))], Mask::default()),
                Item::Group(
                    vec![fill_with(Col::Gray(0), |p| {
                        p.ca = Some("0.5".into());
                        p.out = true;
                    })],
                    Group {
                        isolated: true,
                        ..Group::default()
                    },
                ),
            ],
            Group {
                knockout: true,
                ..Group::default()
            },
        ));
        inner
    };
    add(
        "6-ais",
        scene(
            ais(None),
            Mask {
                extra: Some("/AIS true".into()),
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    add(
        "6-ais-в-маске",
        scene(ais(Some("/AIS true")), Mask::default(), vec![], vec![]),
    );
    // `TK`: два перекрытых квадрата `ca 0.5` в маске.
    add(
        "6-tk",
        scene(
            vec![text(
                Text {
                    shows: vec!["aa".into()],
                    ..Text::default()
                },
                Col::Gray(255),
                |p| p.ca = Some("0.5".into()),
            )],
            Mask {
                extra: Some("/TK false".into()),
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    // `/CS` ICCBased группы маски: до S1-40 — `R10+`; с S1-40 (бриф Р4, решение Ильи
    // 2026-12-01) профиль `/CS` маски не применяется, как gs.
    cases.push(case(
        "ШМ-1-icc",
        &scene(
            vec![knee()],
            Mask {
                cs: Some("[/ICCBased {icc} 0 R]".into()),
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    ));
    cases
}

/// Р1–Р6 (`research/27` §18.5, §18.6): рамка группы шейдинга у заливки узором. Прямоугольник
/// узором K (`FlatK`) над C; стороны — в пикселях устройства при своём dpi, дробь `d` у
/// одной стороны, прочие — на целых. Двойник — та же заливка при `ca` 1 в неизолированной
/// выбивающей группе формы с `ca 0.5` (или `/BM`), где gs не режет. Свой рендер — по
/// стандарту и равен gs двойника; запись `pdf.by_standard` — ровно тогда, когда gs режет
/// (его эталон страницы ≠ эталону двойника).
struct Frame {
    name: String,
    dpi: u32,
    page: Scene,
    twin: Scene,
}

fn frame_cases() -> Vec<Frame> {
    let mut out = Vec::new();
    // Страница 24 × 72 pt — целое число пикселей при 72, 150 и 300 dpi. Пиксели
    // устройства → pt: x = px·72/dpi; y — от верха страницы.
    let pt = |px: f64, dpi: u32| px * 72.0 / f64::from(dpi);
    let ypt = |px: f64, dpi: u32| 72.0 - px * 72.0 / f64::from(dpi);
    let sized = |mut sc: Scene| {
        sc.size = Some((24, 72));
        sc
    };
    let rect = |l: f64, r: f64, t: f64, b: f64, dpi: u32| {
        format!(
            "{:.6} {:.6} m {:.6} {:.6} l {:.6} {:.6} l {:.6} {:.6} l h",
            pt(l, dpi),
            ypt(b, dpi),
            pt(r, dpi),
            ypt(b, dpi),
            pt(r, dpi),
            ypt(t, dpi),
            pt(l, dpi),
            ypt(t, dpi)
        )
    };
    // Целые стороны при dpi: левая ≈ 2 pt, правая ≈ 7 pt, верх ≈ 65 pt от верха
    // страницы (y 7 pt), низ ≈ 70 (y 2 pt) — внутри заливки C плитки.
    let sides = |dpi: u32| {
        let k = f64::from(dpi) / 72.0;
        (
            (2.0 * k).round(),
            (7.0 * k).round(),
            (65.0 * k).round(),
            (70.0 * k).round(),
        )
    };
    let pattern_page = |path: String, f: &dyn Fn(&mut Fill)| {
        sized(on(vec![
            fill(C),
            shade(Shade::FlatK, true, Some(&path), |p| f(p)),
        ]))
    };
    let twin_page = |path: String, group: Group| {
        sized(on(vec![
            fill(C),
            Item::Group(vec![shade(Shade::FlatK, true, Some(&path), |_| {})], group),
        ]))
    };
    let ca_group = || Group {
        knockout: true,
        ca: Some("0.5".into()),
        ..Group::default()
    };
    let half = |p: &mut Fill| p.ca = Some("0.5".into());
    let one_side = |side: usize, d: f64, dpi: u32| {
        let (l, r, t, b) = sides(dpi);
        let mut v = [l, r, t, b];
        v[side] += d;
        v
    };
    const SIDE: [&str; 4] = ["лев", "прав", "верх", "низ"];
    // Р1: 72 dpi, d ∈ {¼, ½, ½ + 1/256, ¾}; Р2: 150 и 300 dpi, d ∈ {¼, ¾}.
    for (dpi, ds) in [
        (72, &[0.25, 0.5, 0.5 + 1.0 / 256.0, 0.75][..]),
        (150, &[0.25, 0.75][..]),
        (300, &[0.25, 0.75][..]),
    ] {
        for (side, side_name) in SIDE.iter().enumerate() {
            for &d in ds {
                let [l, r, t, b] = one_side(side, d, dpi);
                let path = rect(l, r, t, b, dpi);
                out.push(Frame {
                    name: format!("Р1-{side_name}-{d}-{dpi}"),
                    dpi,
                    page: pattern_page(path.clone(), &half),
                    twin: twin_page(path, ca_group()),
                });
            }
        }
    }
    // Р3: `sh` под обтравкой тем же прямоугольником — потерь нет ни при каком d.
    for (side, side_name) in SIDE.iter().enumerate().take(2) {
        for d in [0.25, 0.75] {
            let [l, r, t, b] = one_side(side, d, 72);
            let path = rect(l, r, t, b, 72);
            out.push(Frame {
                name: format!("Р3-sh-{side_name}-{d}"),
                dpi: 72,
                page: sized(on(vec![
                    fill(C),
                    shade(Shade::FlatK, false, Some(&path), half),
                ])),
                twin: twin_page(path, ca_group()),
            });
        }
    }
    // Р4: левая сторона — кривая (x0, t) → (x0, b) с контрольными (x0 − a, t), (x0, b):
    // видимый край — x0 − 4a/9 (s = ⅓), дробь ¾ (потерялся бы без контрольных точек);
    // первая контрольная точка на 2 px левее видимого края (a = 3,6). Путь — внутри
    // плитки: у двойника `/BBox` формы — плитка (замер шага 6: вторая контрольная точка
    // далеко справа выводила заливку за `/BBox` двойника).
    {
        let (l, r, t, b) = sides(72);
        let a = 3.6;
        let x0 = l + 0.75 + 4.0 * a / 9.0;
        let path = format!(
            "{:.6} {:.6} m {:.6} {:.6} {:.6} {:.6} {:.6} {:.6} c {:.6} {:.6} l {:.6} {:.6} l h",
            pt(x0, 72),
            ypt(t, 72),
            pt(x0 - a, 72),
            ypt(t, 72),
            pt(x0, 72),
            ypt(b, 72),
            pt(x0, 72),
            ypt(b, 72),
            pt(r, 72),
            ypt(b, 72),
            pt(r, 72),
            ypt(t, 72)
        );
        out.push(Frame {
            name: "Р4-кривая".into(),
            dpi: 72,
            page: pattern_page(path.clone(), &half),
            twin: twin_page(path, ca_group()),
        });
    }
    // Р5: `ca` 1 — при Normal группы шейдинга нет, потерь нет; при Multiply — есть.
    for dpi in [72, 300] {
        let [l, r, t, b] = one_side(1, 0.25, dpi);
        let path = rect(l, r, t, b, dpi);
        out.push(Frame {
            name: format!("Р5-normal-{dpi}"),
            dpi,
            page: pattern_page(path.clone(), &|_| {}),
            twin: twin_page(
                path.clone(),
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        });
        out.push(Frame {
            name: format!("Р5-multiply-{dpi}"),
            dpi,
            page: pattern_page(path.clone(), &|p| p.mode = Some("Multiply".into())),
            twin: twin_page(
                path,
                Group {
                    knockout: true,
                    mode: Some("Multiply".into()),
                    ..Group::default()
                },
            ),
        });
    }
    // Р6: обводка узором с `CA 0.5` (`2 w`, отрезок по оси) — объект шейдинга (бриф S1-73
    // П2, Т4; до П2 — «R10 (S1-20, шаг 5)»); замер gs: страница = двойник (обводка при `CA`
    // 1 в группе с `ca 0.5`), рамка группы у обводки — по точкам с выносом, не режет.
    for d in [0.25, 0.75] {
        let stroke = |head: &str| {
            format!(
                "q {head}/Pattern CS /PFlatK SCN 2 w {:.6} {:.6} m {:.6} {:.6} l S Q",
                pt(2.0 + d, 72),
                ypt(67.0 + d, 72),
                pt(7.0 + d, 72),
                ypt(67.0 + d, 72)
            )
        };
        let base = |items: Vec<Item>| {
            // Узоры — в ресурсах сцены, если в ней есть шейдинг: точка вне плитки.
            let mut v = vec![
                fill(C),
                shade(Shade::FlatK, false, Some("0 0 0 0 re"), |_| {}),
            ];
            v.extend(items);
            sized(on(v))
        };
        let page = base(vec![Item::State("/CA 0.5".into()), Item::Raw(stroke(""))]);
        let twin = base(vec![Item::Group(vec![Item::Raw(stroke(""))], ca_group())]);
        out.push(Frame {
            name: format!("Р6-обводка-{d}"),
            dpi: 72,
            page,
            twin,
        });
    }
    out
}

/// Есть ли у своего рендера страницы запись `pdf.by_standard` о рамке группы шейдинга
/// (охват узора-шейдинга урезан у gs).
fn frame_noted(page: &[u8], dpi: u32) -> bool {
    let doc = common::open(page);
    let page = doc.page(1).expect("страница").expect("страница читается");
    ifpdf_render::render(&doc, &page, &common::gs_options(dpi)).is_ok_and(|r| {
        r.warnings.iter().any(|w| {
            w.code == ifpdf_color::BY_STANDARD && w.text.contains("with a shading pattern")
        })
    })
}

/// Хеши Р1–Р5 (ревью диффа шага 6, Ж1): свой рендер страницы — хеш пластин gs двойника и
/// запись `pdf.by_standard` ⇔ gs режет; пишет и сверяет `pattern_frame_against_gs`,
/// без gs сверяет `hashes`. Режим gs (бриф S1-39, А5) сверяется с gs страницы там же.
const FRAME_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pattern_frame.tsv");

/// Строка файла хешей Р1–Р5: имя, dpi, sha256 входа страницы, хеш пластин, запись
/// `pdf.by_standard` (`да`/`нет`).
fn frame_line(f: &Frame, page: &[u8], hash: &str, noted: bool) -> String {
    format!(
        "{}\t{}\t{}\t{hash}\t{}",
        f.name,
        f.dpi,
        gsref::hex(&gsref::sha256(page)),
        if noted { "да" } else { "нет" }
    )
}

fn read_frame_file() -> BTreeMap<String, String> {
    let text = fs::read_to_string(FRAME_FILE).unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let name = l.split('\t').next().unwrap_or_default();
            (name.to_string(), l.to_string())
        })
        .collect()
}

/// Р1–Р5 без gs (Ж1): свой рендер и запись `pdf.by_standard` — по файлу хешей.
fn frame_errors() -> Vec<String> {
    let file = read_frame_file();
    let mut errors = Vec::new();
    let mut seen = 0;
    for f in frame_cases().iter() {
        seen += 1;
        let page = scene::pdf(&f.page);
        let Some(want) = file.get(&f.name) else {
            errors.push(format!(
                "{}: нет строки в pattern_frame.tsv; {HINT}",
                f.name
            ));
            continue;
        };
        match ours(&page, &common::gs_options(f.dpi)) {
            Ok((r, _)) => {
                let noted = frame_noted(&page, f.dpi);
                let line = frame_line(f, &page, &plates_hash(&r), noted);
                if line != *want {
                    errors.push(format!("{}: свой {line}, файл {want}", f.name));
                }
            }
            Err(e) => errors.push(format!("{}: рендер {e}", f.name)),
        }
    }
    if file.len() != seen {
        errors.push(format!(
            "pattern_frame.tsv: строк {}, случаев {seen}; {HINT}",
            file.len()
        ));
    }
    errors
}

/// Р1–Р6 против gs: свой рендер = gs двойника; `pdf.by_standard` ⇔ gs страницы ≠ gs
/// двойника (gs режет рамкой группы шейдинга, `research/27` §18.5). Строки файла хешей —
/// из эталонов gs (хеш двойника и «режет»); пересчёт — `PDFE_RENDER_REGEN=1`.
#[test]
fn pattern_frame_against_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("pattern_frame_against_gs") {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    let cache = cache();
    let inputs = Temp::new("transparency-frame");
    let mut bad = Vec::new();
    let mut cut = 0;
    let cases = frame_cases();
    let file = read_frame_file();
    let mut lines = Vec::new();
    for f in &cases {
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, f.dpi);
        recipe.profiles = Some(Set::Gsref.recipe());
        let reference = |name: &str, pdf: &[u8]| {
            let input = input(&inputs.0, name, pdf);
            let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
            gsref::reference(&cache, &input, 1, &recipe).map(|(r, _)| plates_hash(&r))
        };
        let page = scene::pdf(&f.page);
        let twin = scene::pdf(&f.twin);
        let (Ok(gs_page), Ok(gs_twin)) = (
            reference(&f.name, &page),
            reference(&format!("{}-двойник", f.name), &twin),
        ) else {
            bad.push(format!("{}: нет эталона gs", f.name));
            continue;
        };
        let differs = gs_page != gs_twin;
        cut += usize::from(differs);
        let line = frame_line(f, &page, &gs_twin, differs);
        if !regen && file.get(&f.name) != Some(&line) {
            bad.push(format!("{}: файл ≠ gs ({line}); {HINT}", f.name));
        }
        lines.push(line);
        match ours(&page, &common::gs_options(f.dpi)) {
            Ok((r, _)) => {
                let own = plates_hash(&r);
                if own != gs_twin {
                    bad.push(format!("{}: свой {own} ≠ gs двойника {gs_twin}", f.name));
                }
                // Запись о рамке группы шейдинга — заливки (или обводки, бриф S1-73 П2)
                // узором-шейдингом; прочие записи `pdf.by_standard` не о ней (у обводки Р6
                // при 72 dpi — правило обводки S1-24, табл. 52 `/SA`).
                let noted = frame_noted(&page, f.dpi);
                if noted != differs {
                    bad.push(format!(
                        "{}: запись pdf.by_standard {noted}, а gs режет {differs}",
                        f.name
                    ));
                }
            }
            Err(e) => bad.push(format!("{}: рендер {e}", f.name)),
        }
        // Режим gs (бриф S1-39, Р3, А5): рамка группы шейдинга режет, как gs страницы.
        let mut options = common::gs_options(f.dpi);
        common::gs_rules(&mut options, true);
        match ours(&page, &options) {
            Ok((r, _)) if plates_hash(&r) == gs_page => {}
            Ok((r, _)) => bad.push(format!(
                "{}: режим gs {} ≠ gs страницы {gs_page}",
                f.name,
                plates_hash(&r)
            )),
            Err(e) => bad.push(format!("{}: режим gs {e}", f.name)),
        }
    }
    if regen {
        let mut text = String::from(
            "# Р1–Р5 S1-20 (ревью диффа шага 6, Ж1): имя\tdpi\tsha256 входа страницы\t\
             хеш пластин gs двойника\tgs режет (pdf.by_standard). Пересчёт — только из \
             эталонов gs.\n",
        );
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FRAME_FILE, text).unwrap();
        eprintln!("pattern_frame.tsv пересчитан");
    } else if file.len() != lines.len() {
        bad.push(format!(
            "pattern_frame.tsv: строк {}, случаев {}; {HINT}",
            file.len(),
            lines.len()
        ));
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    assert!(
        bad.is_empty(),
        "Р1–Р6{kept}: {} из {}:\n{}",
        bad.len(),
        cases.len(),
        bad.join("\n")
    );
    eprintln!("Р1–Р6: {} случаев, gs режет в {cut}", cases.len());
}

fn stroke(path: &str, op: &str, color: Col, fill: Option<Col>, line: &str, gs: &str) -> Item {
    let gs = if gs.contains("/SA") {
        gs.to_string()
    } else {
        format!("/SA false {gs}").trim_end().to_string()
    };
    Item::Stroke(Box::new(Stroke {
        path: path.into(),
        op: op.into(),
        color,
        fill,
        line: line.into(),
        gs,
    }))
}

/// ТО — обводка текста в компоновщике (шаг 5г; `research/27` §17.11 п. 4; замер
/// `method/m_tstroke.py`): режимы 1, 2, 5, 6, Liberation Sans 30 pt на странице 200 × 40 pt
/// над голубым фоном. Глифы без перекрытия («HIH») — как gs: альфы, режим, оверпринт,
/// маска, неявная группа режимов 2 и 6, обтравка 5 и 6. С перекрытием («HH», `-14 Tc`) —
/// по стандарту там, где gs (весь показ — один путь) иначе: при `TK` false глифы
/// составляются друг с другом (ISO 32000-1 §9.3.8), заливка и обводка — по глифу (§9.3.6);
/// двойник — те же глифы отдельными показами. Признак у пути глифа — правило глифа (`op`,
/// `OP` при Normal его не дают).
fn text_strokes() -> Vec<Case> {
    let mut cases = Vec::new();
    let bg = || stroke("0 0 200 40 re", "f", K, Some(C), "", "");
    let sans = |shows: &[&str], render: u8, ops: &str, tk: Option<bool>| Text {
        face: Face::Sans,
        shows: shows.iter().map(|s| s.to_string()).collect(),
        size: 30,
        render,
        tk,
        tm: Some("1 0 0 1 4 10 Tm".into()),
        stroke: Some(ops.into()),
        ..Text::default()
    };
    let gs_of = |keys: &'static str| {
        move |p: &mut Fill| {
            p.extra = Some(format!("/SA false {keys}").trim_end().to_string());
        }
    };
    let scene = |items: Vec<Item>| {
        let mut sc = on(items);
        sc.size = Some((200, 40));
        sc
    };
    // Толщина 2: тоньше — при 72 dpi подгонка gs (S1-24, `pdf.by_standard`).
    let k_stroke = "2 w 0 0 0 1 K";
    let m_fill = M.clone();
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("ТО-{name}"), &sc));
    // Без перекрытия — как gs.
    for (name, render, keys, tk) in [
        ("1", 1, "", None),
        ("1-CA", 1, "/CA 0.5", None),
        ("1-CA-tk-false", 1, "/CA 0.5", Some(false)),
        ("1-ca", 1, "/ca 0.5", None),
        ("1-multiply", 1, "/BM /Multiply /CA 0.7", None),
        ("1-OP", 1, "/OP true /OPM 1", None),
        ("1-OP-CA", 1, "/OP true /OPM 1 /CA 0.5", None),
        ("2", 2, "", None),
        ("2-ca-CA", 2, "/ca 0.5 /CA 0.5", None),
        ("2-ca-CA-tk-false", 2, "/ca 0.5 /CA 0.5", Some(false)),
        ("2-ca", 2, "/ca 0.5", None),
        ("2-CA", 2, "/CA 0.5", None),
        ("2-multiply", 2, "/BM /Multiply", None),
        ("2-AIS", 2, "/AIS true /ca 0.5 /CA 0.5", None),
    ] {
        add(
            name,
            scene(vec![
                bg(),
                text(
                    sans(&["HIH"], render, k_stroke, tk),
                    m_fill.clone(),
                    gs_of(keys),
                ),
            ]),
        );
    }
    // Режим 2 с `op`, `OP` и `ca` = `CA` (§11.7.4.4: невыбивающая группа с
    // `CompatibleOverprint`): над закрашенным фоном gs обводку теряет (замер
    // `method/m_tstroke_op.py`). Двойник — та же группа формой с `/ca 0.5`: заливка режимом
    // 2 с невидимой обводкой и `op`, затем обводка режимом 1 с `OP`.
    let op_keys = "/op true /OP true /OPM 1";
    let one = scene(vec![
        bg(),
        text(
            sans(&["HIH"], 2, k_stroke, None),
            m_fill.clone(),
            gs_of("/op true /OP true /OPM 1 /ca 0.5 /CA 0.5"),
        ),
    ]);
    let twin = scene(vec![
        bg(),
        Item::Group(
            vec![
                text(
                    sans(&["HIH"], 2, "[0.001 1000] 500 d 2 w 0 0 0 1 K", None),
                    m_fill.clone(),
                    gs_of(op_keys),
                ),
                text(
                    sans(&["HIH"], 1, k_stroke, None),
                    m_fill.clone(),
                    gs_of(op_keys),
                ),
            ],
            Group {
                ca: Some("0.5".into()),
                bbox: Some("[0 0 200 40]".into()),
                ..Group::default()
            },
        ),
    ]);
    let mut extra = vec![case("ТО-2-op-OP-ca-CA", &one).standard_as(
        "ISO 32000-1 §11.7.4.4: op, OP, ca = CA — группа с CompatibleOverprint",
        &twin,
    )];
    // Под мягкой маской состояния.
    for (name, render) in [("1-маска", 1), ("2-маска", 2)] {
        add(
            name,
            scene(vec![
                bg(),
                Item::Mask(vec![fill(Col::Gray(127))], Mask::default()),
                text(
                    sans(&["HIH"], render, k_stroke, None),
                    m_fill.clone(),
                    gs_of(""),
                ),
            ]),
        );
    }
    // Обтравка 5 и 6.
    for (name, render) in [("5-CA", 5), ("6-ca-CA", 6)] {
        let mut t = sans(&["HIH"], render, k_stroke, None);
        t.clip_fill = Some(Col::Cmyk([0, 0, 255, 0]));
        add(
            name,
            scene(vec![
                bg(),
                text(t, m_fill.clone(), gs_of("/ca 0.5 /CA 0.5")),
            ]),
        );
    }
    // Признак у пути глифа: альфа даёт, `OP` при Normal — нет, с Darken — да; у частей
    // режима 2 — правило `B` (`ca` при `CA` 1 обводке его не даёт, `ca` с `OP` — даёт).
    let tilted = "0.99 0.12 -0.12 0.99 3 6 Tm";
    for (name, render, keys) in [
        ("признак-1-CA", 1, "/CA 0.9999999"),
        ("признак-1-OP", 1, "/OP true /OPM 1"),
        ("признак-1-darken-OP", 1, "/BM /Darken /OP true /OPM 1"),
        ("признак-2-ca", 2, "/ca 0.9999999"),
        ("признак-2-ca-OP", 2, "/ca 0.9999999 /OP true /OPM 1"),
    ] {
        let mut t = sans(&["WAVMNKXZWAVMN"], render, "2 w 0 0 0 1 K", None);
        t.tm = Some(tilted.into());
        let fill_col = if render == 2 {
            Col::Cmyk([0, 0, 0, 0])
        } else {
            K
        };
        add(name, scene(vec![text(t, fill_col, gs_of(keys))]));
    }
    // Перекрытие глифов показа: при `TK` true (выбивающая группа) и одной краске — как
    // gs; при `TK` false или разных красках заливки и обводки — по стандарту.
    // Прямые края: у косых gs ещё и составляет дважды пиксели узких вырезов (§17.2 п. 3).
    // Кегль 48 на странице 200 × 60 pt: внутри штрихов заливка видна и при 72 dpi.
    let overlap = "2 w 0 0 0 1 K -20 Tc";
    let big = |shows: &[&str], render: u8, tk: Option<bool>| Text {
        size: 48,
        ..sans(shows, render, overlap, tk)
    };
    let tall = |items: Vec<Item>| {
        let mut sc = on(items);
        sc.size = Some((200, 60));
        sc
    };
    add(
        "1-CA-внахлёст",
        tall(vec![
            bg(),
            text(big(&["HH"], 1, None), m_fill.clone(), gs_of("/CA 0.5")),
        ]),
    );
    add(
        "2-ca-CA-внахлёст-одна-краска",
        tall(vec![
            bg(),
            text(big(&["HH"], 2, None), K, gs_of("/ca 0.5 /CA 0.5")),
        ]),
    );
    let standard = [
        (
            "1-CA-внахлёст-tk-false",
            1,
            "/CA 0.5",
            Some(false),
            m_fill.clone(),
            "ISO 32000-1 §9.3.8: TK false — глифы составляются друг с другом",
        ),
        (
            "2-внахлёст",
            2,
            "",
            None,
            m_fill.clone(),
            "ISO 32000-1 §9.3.6: заливка и обводка по глифу",
        ),
        (
            "2-ca-CA-внахлёст",
            2,
            "/ca 0.5 /CA 0.5",
            None,
            m_fill.clone(),
            "ISO 32000-1 §9.3.6, §11.7.4.4: глиф — свой объект заливки и обводки",
        ),
        (
            "2-ca-CA-внахлёст-tk-false",
            2,
            "/ca 0.5 /CA 0.5",
            Some(false),
            K,
            "ISO 32000-1 §9.3.8, §11.7.4.4: TK false — глифы составляются друг с другом",
        ),
    ];
    for (name, render, keys, tk, col, clause) in standard {
        let one = tall(vec![
            bg(),
            text(big(&["HH"], render, tk), col.clone(), gs_of(keys)),
        ]);
        let twin = tall(vec![
            bg(),
            text(big(&["H", "H"], render, tk), col, gs_of(keys)),
        ]);
        // Режим gs — весь показ одним объектом, как gs.
        extra.push(
            case(format!("ТО-{name}"), &one)
                .standard_as(clause, &twin)
                .gs_mode_as_gs(),
        );
    }
    cases.extend(extra);
    cases
}

/// О — обводка в компоновщике (шаг 5в, `measurements.md` «Шаг 5в»): обводка — один объект
/// (ISO 32000-1 §11.6.2), `CA`, `OP`, режим, маска, плашки, группы; `B` и `b` — неявная
/// группа §11.7.4.4 и рамка её у gs; обводка в глифе Type 3 с `d1`; память распознавателя
/// «градиента из штрихов» под компоновщиком. Пути осевые: построчный вариант закраски gs
/// под прозрачностью (вопрос координатору) их не меняет.
fn strokes() -> Vec<Case> {
    let mut cases = Vec::new();
    let y = Col::Cmyk([0, 0, 255, 0]);
    let square = "3 3 4 4 re";
    let cross = "2 5 m 8 5 l 5 2 m 5 8 l";
    let s = |color: Col, gs: &str| stroke(square, "S", color, None, "2 w", gs);
    let b = |color: Col, gs: &str| stroke(square, "B", color, Some(M), "2 w", gs);
    let half_mask = || Item::Mask(vec![fill(Col::Gray(127))], Mask::default());
    let mut add = |name: &str, items: Vec<Item>| cases.push(case(format!("О-{name}"), &on(items)));
    // Один объект, альфа, режим (А, Б).
    add("CA", vec![fill(C), s(K, "/CA 0.5")]);
    add(
        "крест",
        vec![fill(C), stroke(cross, "S", K, None, "2 w", "/CA 0.5")],
    );
    add(
        "пунктир-внахлёст",
        vec![
            fill(C),
            stroke("2 5 m 8 5 l", "S", K, None, "2 w 2 J [1 1] 0 d", "/CA 0.5"),
        ],
    );
    add("ca-CA", vec![fill(C), s(K, "/ca 0.3 /CA 0.7")]);
    add("AIS", vec![fill(C), s(K, "/AIS true /CA 0.5")]);
    add("multiply", vec![fill(C), s(M, "/BM /Multiply /CA 0.7")]);
    add("luminosity", vec![fill(C), s(M, "/BM /Luminosity")]);
    // Оверпринт (В).
    add("OP", vec![fill(C), s(M, "/OP true /op false /OPM 1")]);
    add(
        "OP-CA",
        vec![fill(C), s(M, "/OP true /op false /OPM 1 /CA 0.5")],
    );
    add(
        "op-без-OP",
        vec![fill(C), s(M, "/op true /OP false /OPM 1")],
    );
    add("OP-OPM0", vec![fill(C), s(M, "/OP true /OPM 0 /CA 0.5")]);
    add(
        "OP-пусто",
        vec![fill(C), s(Col::Cmyk([0, 0, 0, 0]), "/OP true /OPM 1")],
    );
    add(
        "OP-rgb",
        vec![fill(C), s(Col::Rgb([255, 0, 0]), "/OP true /OPM 1 /CA 0.5")],
    );
    add(
        "OP-multiply",
        vec![fill(C), s(M, "/OP true /OPM 1 /BM /Multiply")],
    );
    add(
        "плашка",
        vec![fill(Col::SepA(200)), s(Col::SepA(100), "/CA 0.5")],
    );
    add(
        "плашка-OP",
        vec![
            fill(C),
            s(Col::N([0, 0, 0, 0, 255, 0]), "/OP true /OPM 1 /CA 0.5"),
        ],
    );
    // `/BM /CompatibleOverprint` — правило 4 (К1–К12).
    add("CO-без-OP", vec![fill(C), s(M, "/BM /CompatibleOverprint")]);
    add(
        "CO-после-op",
        vec![
            fill_with(C, |p| {
                p.op = true;
                p.opm = Some(1);
            }),
            s(M, "/BM /CompatibleOverprint"),
        ],
    );
    add(
        "CO-OP",
        vec![
            fill(C),
            s(
                M,
                "/BM /CompatibleOverprint /OP true /OPM 1 /ca 0.5 /CA 0.5",
            ),
        ],
    );
    // Маска состояния (Г).
    add("маска", vec![fill(C), half_mask(), s(K, "/ca 0.5 /CA 0.5")]);
    add(
        "маска-multiply",
        vec![fill(C), half_mask(), s(M, "/BM /Multiply")],
    );
    // Группы (Е).
    add(
        "в-выбивающей",
        vec![
            fill(C),
            Item::Group(
                vec![fill(M), s(K, "/CA 0.5")],
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        ],
    );
    add(
        "в-изолированной-multiply",
        vec![
            fill(C),
            Item::Group(
                vec![
                    s(M, "/CA 0.5"),
                    stroke(cross, "S", K, None, "2 w", "/BM /Multiply"),
                ],
                Group {
                    isolated: true,
                    mode: Some("Multiply".into()),
                    ..Group::default()
                },
            ),
        ],
    );
    add(
        "в-маске",
        vec![
            fill(C),
            Item::Mask(
                vec![
                    fill(Col::Gray(255)),
                    stroke(cross, "S", Col::Gray(0), None, "2 w", "/CA 0.5"),
                ],
                Mask::default(),
            ),
            fill(K),
        ],
    );
    // Тонкая линия: непрозрачная под компоновщиком — как без него.
    add("0w", vec![fill(C), stroke(square, "S", K, None, "0 w", "")]);
    // Память распознавателя «градиента из штрихов» (`research/22` §5.4): под
    // компоновщиком заливка между обводками её стирает (S1-24, З4).
    let comb = |x: &str| {
        stroke(
            &format!("{x} 9 m {x} 3 l"),
            "S",
            Col::Gray(0),
            None,
            "2.4 w 0 J",
            "/SA true",
        )
    };
    add(
        "градиент-память",
        vec![
            fill(C),
            comb("5.95"),
            fill_with(M, |p| p.out = true),
            comb("7.95"),
        ],
    );
    // `B`, `b` (Д, Ж).
    add("B-ca-CA", vec![fill(C), b(K, "/ca 0.5 /CA 0.5")]);
    add("B-ca.3-CA.7", vec![fill(C), b(K, "/ca 0.3 /CA 0.7")]);
    add("B-AIS", vec![fill(C), b(K, "/AIS true /ca 0.3 /CA 0.7")]);
    add("B-multiply", vec![fill(C), b(K, "/BM /Multiply")]);
    add("B-darken", vec![fill(C), b(K, "/BM /Darken")]);
    add("B-непрозрачная", vec![fill(C), b(K, "")]);
    add(
        "B-op-OP",
        vec![
            fill(C),
            b(y.clone(), "/op true /OP true /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    add(
        "B-op-OP-multiply",
        vec![
            fill(C),
            b(
                y.clone(),
                "/op true /OP true /OPM 1 /BM /Multiply /ca 0.3 /CA 0.3",
            ),
        ],
    );
    add(
        "B-op-OP-разные",
        vec![
            fill(C),
            b(y.clone(), "/op true /OP true /OPM 1 /ca 0.5 /CA 0.3"),
        ],
    );
    add(
        "B-OP",
        vec![
            fill(C),
            b(y.clone(), "/OP true /op false /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    add(
        "B-op",
        vec![
            fill(C),
            b(y.clone(), "/op true /OP false /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    add(
        "B-op-OP-rgb",
        vec![
            fill(C),
            stroke(
                square,
                "B",
                y.clone(),
                Some(Col::Rgb([255, 0, 0])),
                "2 w",
                "/op true /OP true /OPM 1 /ca 0.5 /CA 0.5",
            ),
        ],
    );
    add(
        "b*-дыра",
        vec![
            fill(C),
            stroke(
                "2 2 6 6 re 4 4 2 2 re",
                "b*",
                K,
                Some(M),
                "1 w",
                "/ca 0.5 /CA 0.5",
            ),
        ],
    );
    // Рамка неявной группы `B` у gs режет пиксель «потолка» обводки с целой границей: он
    // есть при подгонке (`/SA true`; gs ниже 150 dpi подгоняет и без неё, замер Д1 против
    // Д15). Под маской при Normal группы `B` нет — рамка временной группы маски не режет.
    for (name, gs, masked) in [
        ("ca-CA", "/SA true /ca 0.5 /CA 0.5", false),
        ("multiply", "/SA true /BM /Multiply", false),
        (
            "op-OP",
            "/SA true /op true /OP true /OPM 1 /ca 0.5 /CA 0.5",
            false,
        ),
        ("маска", "/SA true /ca 0.5 /CA 0.5", true),
        ("маска-multiply", "/SA true /BM /Multiply", true),
    ] {
        let mut items = vec![fill(C)];
        if masked {
            items.push(half_mask());
        }
        items.push(b(K, gs));
        add(&format!("B-SA-{name}"), items);
    }
    // Расширение рамки по правилу З7 S1-24 без запаса: острый стык открытой ломаной — на
    // `M · hw`, квадратный конец отрезка — на `√2 · hw` (не режут), плоский — на `hw`
    // (режет строку «потолка»).
    for (name, path, line) in [
        ("угол", "2 2 m 2 8 l 8 8 l", "2 w 0 j 4 M"),
        ("квадратный-конец", "2 5 m 8 5 l", "2 w 2 J"),
        ("плоский-конец", "2 5 m 8 5 l", "2 w 0 J"),
    ] {
        add(
            &format!("B-SA-{name}"),
            vec![
                fill(C),
                stroke(path, "B", K, Some(M), line, "/SA true /ca 0.5 /CA 0.5"),
            ],
        );
    }
    add(
        "B-маска",
        vec![fill(C), half_mask(), b(K, "/ca 0.5 /CA 0.5")],
    );
    add(
        "B-маска-multiply",
        vec![fill(C), half_mask(), b(K, "/BM /Multiply")],
    );
    add(
        "B-маска-op-OP",
        vec![
            fill(C),
            half_mask(),
            b(y.clone(), "/op true /OP true /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    // Глиф Type 3: обводка в `d1` — часть глифа (цвет заливки текста), в `d0` — своя.
    for (name, show) in [("d1", "a"), ("d0", "b")] {
        add(
            &format!("глиф-{name}"),
            vec![
                fill(C),
                text(
                    Text {
                        face: Face::Stroked,
                        shows: vec![show.into()],
                        ..Text::default()
                    },
                    M,
                    |p| {
                        p.ca = Some("0.5".into());
                        p.extra = Some("/SA false".into());
                    },
                ),
            ],
        );
    }
    // Обводка текста (`Tr` 1, 2) внутри глифа Type 3 (ревью диффа шага 5г, п. 3): в `d1`
    // с кэшем — часть глифа (маска кэша, цвет заливки внешнего текста), в `d0` — свой
    // объект с цветом и `CA` состояния. Внешний текст — `TK` false: вложенный `ET` при
    // группе `TK` gs снимает с жалобой (`Т-вложенный-*`).
    for (name, show) in [("d1-1", "a"), ("d1-2", "b"), ("d0-1", "c")] {
        for (alpha, gs) in [
            ("ca", "/SA false /ca 0.5 /CA 0.5"),
            ("op", "/SA false /op true /OP true /OPM 1"),
        ] {
            add(
                &format!("глиф-текст-{name}-{alpha}"),
                vec![
                    fill(C),
                    text(
                        Text {
                            face: Face::Outlined,
                            shows: vec![show.into()],
                            tk: Some(false),
                            ..Text::default()
                        },
                        M,
                        move |p| p.extra = Some(gs.into()),
                    ),
                ],
            );
        }
    }
    // Тонкая линия в прозрачном состоянии — многоугольником (`research/27` §17.4).
    add(
        "0w-CA",
        vec![fill(C), stroke(square, "S", K, None, "0 w", "/CA 0.5")],
    );
    add(
        "B-0w",
        vec![
            fill(C),
            stroke(square, "B", K, Some(M), "0 w", "/ca 0.5 /CA 0.5"),
        ],
    );
    // Без модели (`R10+`): `B` с `/BM /CompatibleOverprint`.
    cases.push(
        case(
            "О-B-CO",
            &on(vec![
                fill(C),
                b(
                    y.clone(),
                    "/BM /CompatibleOverprint /op true /OP true /OPM 1",
                ),
            ]),
        )
        .expect(Expect::NotReady("R10+ (S1-20)")),
    );
    // По стандарту: альфа обводки — `CA` и во временной группе объекта (ISO 32000-1
    // §11.6.4.4, табл. 58), gs берёт `ca`; двойник — то же с `ca` = `CA`.
    let ca = "ISO 32000-1 §11.6.4.4";
    for (name, before, gs, twin) in [
        ("маска-CA", true, "/CA 0.5", "/CA 0.5 /ca 0.5"),
        (
            "OP-multiply-CA",
            false,
            "/OP true /OPM 1 /BM /Multiply /CA 0.5",
            "/OP true /OPM 1 /BM /Multiply /CA 0.5 /ca 0.5",
        ),
        (
            "CO-OP-CA",
            false,
            "/BM /CompatibleOverprint /OP true /OPM 1 /CA 0.5",
            "/BM /CompatibleOverprint /OP true /OPM 1 /CA 0.5 /ca 0.5",
        ),
    ] {
        let items = |gs: &str| {
            let mut items = vec![fill(C)];
            if before {
                items.push(half_mask());
            }
            items.push(s(M, gs));
            items
        };
        cases.push(case(format!("О-{name}"), &on(items(gs))).standard_as(ca, &on(items(twin))));
    }
    // `B` под маской при `ca` ≠ `CA` — выбивающая группа §11.7.4.4 с маской; gs кладёт обе
    // части во временную группу маски с `ca`. Двойник — форма `/K true` под той же маской.
    let knockout = Group {
        knockout: true,
        ..Group::default()
    };
    cases.push(
        case(
            "О-B-маска-разные",
            &on(vec![fill(C), half_mask(), b(K, "/ca 0.5 /CA 0.3")]),
        )
        .standard_as(
            "ISO 32000-1 §11.7.4.4",
            &on(vec![
                fill(C),
                half_mask(),
                Item::Group(
                    vec![
                        stroke(square, "f", K, Some(M), "2 w", "/ca 0.5"),
                        stroke(square, "S", K, None, "2 w", "/CA 0.3"),
                    ],
                    knockout,
                ),
            ]),
        ),
    );
    cases.extend(paint_variants());
    // Обводка без заливки в глифе `d1` — без модели (`R10+`): gs рисует иначе, чем
    // объединение обводки глифа (ревью диффа шага 5г, п. 3).
    for c in cases.iter_mut() {
        if c.name.starts_with("О-глиф-текст-d1-1-") {
            c.expect = Expect::NotReady("R10+ (S1-20)");
        }
    }
    cases
}

/// Б — обводка `B` с заливкой узором-шейдингом без неявной группы (бриф S1-39, Р1, А1;
/// `research/27` §17.1): обводка — часть `B`, без признака «прозрачная покраска» и при `OP`
/// в Separation или DeviceN (одиночная `S` с `OP` в том же состоянии — с признаком; так
/// рисует откат Р1). Пути с острыми вершинами и стыками `0 j`, где варианты закраски
/// различаются (как у `О-закраска-*`); режим gs — тот же рендер. Контроли — тот же `B` с
/// `OP` false и «`f`, затем `S`» с `OP`: Р1 их не трогает ([`pattern_b_rollback`]).
fn pattern_b_parts() -> Vec<Case> {
    let tri = "1.3 1.7 m 8.6 2.2 l 4.1 8.9 l h";
    let zig4 = "1.1 8.3 m 4.7 1.6 l 6.2 7.9 l 9.1 2.2 l";
    let sep = "/CSB CS 1 SCN";
    let devn = "/CSN CS 0 0 0 0 0 1 SCN";
    // Плашка SpotA под узором; с ней же в ресурсах плашки. Обводка Separation SpotB с `OP`
    // её сохраняет; DeviceN `/CSN` называет все краски страницы (C M Y K SpotA SpotB) — с ней
    // `OP` не сохраняет ничего, случай ловит только смену варианта закраски.
    let under = || fill(Col::SepA(153));
    let b = |path: &str, line: &str, color: &str, gs: &str| {
        Item::Shade(
            Box::new(Shading {
                shade: Shade::RampC,
                pattern: true,
                path: Some(path.into()),
                stroke: Some(format!("{line} {color}")),
            }),
            Fill {
                extra: Some(format!("/SA false {gs}").trim_end().to_string()),
                ..Fill::default()
            },
        )
    };
    let mut cases = Vec::new();
    // Подбор замером (до Р1, `tiffsep`, режим стандарта): `B` с `OP` у треугольника с 1,1
    // pt расходится с gs при 72 dpi, у ломаной с 1,9 pt — при 600 (по 1 пикселю
    // SpotB); 0,7 pt и тоньше при 72 dpi — тонкие линии S1-24 (запись обводки).
    for (geometry, path, line) in [
        ("вершины", tri, "1.1 w 0 j 10 M"),
        ("стык", zig4, "1.9 w 0 j 4 M"),
    ] {
        for (space, color) in [("sep", sep), ("devn", devn)] {
            cases.push(
                case(
                    format!("Б-узор-B-OP-{geometry}-{space}"),
                    &on(vec![under(), b(path, line, color, "/OP true")]),
                )
                .gs_mode_as_gs(),
            );
        }
        cases.push(
            case(
                format!("Б-узор-B-{geometry}-sep"),
                &on(vec![under(), b(path, line, sep, "")]),
            )
            .gs_mode_as_gs(),
        );
        let f = shade(Shade::RampC, true, Some(path), |p| {
            p.extra = Some("/SA false".into())
        });
        let s = stroke(path, "S", Col::SepB(255), None, line, "/OP true");
        cases.push(
            case(
                format!("Б-узор-fS-OP-{geometry}-sep"),
                &on(vec![under(), f, s]),
            )
            .gs_mode_as_gs(),
        );
    }
    // Ревью диффа посадки 1, Ж3: после `B` с узором — отдельная `S` SpotB с `OP` тем же
    // треугольником, сдвинутым на плитку вверх (не под обводкой `B`): флаг части `B`,
    // не снятый после неё, дал бы этой `S` вариант части `B` — при 72 dpi на 1 пиксель
    // SpotB иначе, чем у gs.
    let up = "1.3 11.7 m 8.6 12.2 l 4.1 18.9 l h";
    cases.push(
        case(
            "Б-узор-B-OP-затем-S-вершины-sep",
            &on(vec![
                under(),
                b(tri, "1.1 w 0 j 10 M", sep, "/OP true"),
                stroke(up, "S", Col::SepB(255), None, "1.1 w 0 j 10 M", "/OP true"),
            ]),
        )
        .gs_mode_as_gs(),
    );
    cases
}

/// Путь шире страницы (бриф S1-39, А2): рамка группы шейдинга gs (`research/27` §18.5) —
/// рамка обтравки, целая, срезов нет ни при каком dpi.
const WIDE: &str = "-5 -5 20 30 re";

/// Нейтральная мягкая маска: белая Luminosity на всю плитку (`method/brief_mask.py`).
fn neutral_mask() -> Item {
    Item::Mask(
        vec![Item::Raw("q 1 g 0 0 10 10 re f Q".into())],
        Mask::default(),
    )
}

/// Б-op — режим gs, `op` узора-шейдинга в группе шейдинга (бриф S1-39, Р2, А2;
/// `method/divg_syn_b404.py`): плашка SpotA под осевым узором SpotB с `op`, путь [`WIDE`].
/// В группе шейдинга (`ca` ≠ 1 или режим, не идемпотентный для шейдинга) gs теряет `op` —
/// по стандарту, двойник — `sh` под обтравкой тем же путём с тем же состоянием (gs рисует
/// его по стандарту); режим gs = gs. Контроли «совпал» без записи: Normal и Lighten при
/// `ca 1` (группы нет; Lighten различает ошибочную потерю `op`: SpotA стала бы 0) и под
/// нейтральной маской (там gs `op` не теряет, `method/brief_mask.py`). У Lighten — узор
/// SpotB 100 % → 100 %: у осевого SpotB 0 → 100 % перекрытие кусков шейдинга с `op` при
/// Lighten gs составляет иначе (строка очереди S1-39). Под маской страница — одна плитка:
/// маска покрывает всю страницу (иначе на 16 битах — ошибка gs О2).
fn gs_pattern_op() -> Vec<Case> {
    let state = |mode: Option<&'static str>, ca: Option<&'static str>| {
        move |p: &mut Fill| {
            p.op = true;
            p.mode = mode.map(Into::into);
            p.ca = ca.map(Into::into);
        }
    };
    let items = |kind: Shade, pattern: bool, masked: bool, mode, ca| {
        let mut v = vec![fill(Col::SepA(179))];
        if masked {
            v.push(neutral_mask());
        }
        v.push(shade(kind, pattern, Some(WIDE), state(mode, ca)));
        let mut sc = on(v);
        if masked {
            sc.size = Some((scene::TILE, scene::TILE));
        }
        sc
    };
    let mut cases = Vec::new();
    for (name, mode, ca) in [
        ("normal-ca", None, Some("0.5")),
        ("multiply", Some("Multiply"), None),
        ("multiply-ca", Some("Multiply"), Some("0.5")),
        ("screen", Some("Screen"), None),
    ] {
        cases.push(
            case(
                format!("Б-op-{name}"),
                &items(Shade::RampB, true, false, mode, ca),
            )
            .standard_as(
                "ISO 32000-1 §8.7.4.4, §11.7.4.3",
                &items(Shade::RampB, false, false, mode, ca),
            )
            .gs_mode_as_gs(),
        );
    }
    for (name, kind, masked, mode, ca) in [
        ("normal", Shade::RampB, false, None, None),
        ("lighten", Shade::FlatB, false, Some("Lighten"), None),
        (
            "маска-multiply-ca",
            Shade::RampB,
            true,
            Some("Multiply"),
            Some("0.5"),
        ),
        ("маска-normal-ca", Shade::RampB, true, None, Some("0.5")),
    ] {
        cases.push(
            case(format!("Б-op-{name}"), &items(kind, true, masked, mode, ca)).gs_mode_as_gs(),
        );
    }
    cases
}

/// Б-срез — режим gs, рамка группы шейдинга gs у заливки узором (бриф S1-39, Р3, А3;
/// `research/27` §18.5; замеры `method/brief_mask.py`, `brief_mask2.py`): путь [`QUAD`] —
/// края 1,88 и 8,2 gs срезает при всех dpi. Под нейтральной маской при режиме, не
/// идемпотентном для шейдинга (Multiply, Screen, Multiply `ca 0.5`), — по стандарту с новой
/// записью; при Normal `ca 0.5` под маской gs не режет — «совпал» без записи. Под маской —
/// узор K 100 % → 100 % над C: срез виден у обоих краёв при любом режиме. Осевой узор
/// без маски (`ca 0.5`) — строка цвета по пикселю, срез слева сдвигает её начало. Двойник
/// — `sh` под обтравкой тем же путём с тем же состоянием (рамка `sh` — обтравка, целая).
fn gs_pattern_cut() -> Vec<Case> {
    let state = |mode: Option<&'static str>, ca: Option<&'static str>| {
        move |p: &mut Fill| {
            p.mode = mode.map(Into::into);
            p.ca = ca.map(Into::into);
        }
    };
    let items = |kind: Shade, under: Col, pattern: bool, masked: bool, mode, ca| {
        let mut v = vec![fill(under)];
        if masked {
            v.push(neutral_mask());
        }
        v.push(shade(kind, pattern, Some(QUAD), state(mode, ca)));
        on(v)
    };
    let mut cases = Vec::new();
    for (name, kind, under, masked, mode, ca) in [
        (
            "маска-multiply",
            Shade::FlatK,
            C,
            true,
            Some("Multiply"),
            None,
        ),
        ("маска-screen", Shade::FlatK, C, true, Some("Screen"), None),
        (
            "маска-multiply-ca",
            Shade::FlatK,
            C,
            true,
            Some("Multiply"),
            Some("0.5"),
        ),
        ("осевой-ca", Shade::RampC, M, false, None, Some("0.5")),
    ] {
        cases.push(
            case(
                format!("Б-срез-{name}"),
                &items(kind, under.clone(), true, masked, mode, ca),
            )
            .standard_as(
                "ISO 32000-1 §8.7.4.4",
                &items(kind, under, false, masked, mode, ca),
            )
            .gs_mode_as_gs(),
        );
    }
    cases.push(
        case(
            "Б-срез-маска-normal-ca",
            &items(Shade::FlatK, C, true, true, None, Some("0.5")),
        )
        .gs_mode_as_gs(),
    );
    cases
}

/// Две части заливки со щелью 5,07…5,13 pt внутри окна 5,04…5,16 pt (при 72, 150, 300 и
/// 600 dpi — внутри столбцов 5, 10, 21, 42): строку задевают два отрезка.
const TWO_PARTS: &str = "1 1 m 5.07 1 l 5.07 9 l 1 9 l h 5.13 1 m 9 1 l 9 9 l 5.13 9 l h";
/// Три части, щели 5,06…5,08 и 5,12…5,14 pt в том же окне (`method/brief_triple.py`).
const THREE_PARTS: &str = "1 1 m 5.06 1 l 5.06 9 l 1 9 l h 5.08 1 m 5.12 1 l 5.12 9 l 5.08 9 l \
     h 5.14 1 m 9 1 l 9 9 l 5.14 9 l h";

/// Б-двойной — режим gs, пиксель k отрезков строки — k нанесений (бриф S1-39, Р4, А4;
/// `research/27` §17.2 п. 3, §17.3; `method/divg_syn_b429.py`, `brief_triple.py`): одна `f`
/// из двух или трёх частей, Multiply, K 0,6 — gs составляет общий столбец два или три раза
/// (при 72 dpi — 214 и 239 вместо 153); так же во временной группе маски. По стандарту
/// пиксель составляется один раз; двойник — та же заливка в неизолированной выбивающей
/// группе формы (повтор там — на тот же фон). С `ca 0.5` в выбивающей группе повтор итога
/// не меняет — «совпал» без записи.
fn gs_double_paint() -> Vec<Case> {
    let part = |path: &str, gs: &str| {
        stroke(
            path,
            "f",
            Col::Cmyk([0, 0, 0, 255]),
            Some(Col::Cmyk([0, 0, 0, 153])),
            "",
            gs,
        )
    };
    let knockout = |items: Vec<Item>| {
        Item::Group(
            items,
            Group {
                knockout: true,
                ..Group::default()
            },
        )
    };
    let mut cases = Vec::new();
    for (name, path, masked) in [
        ("две", TWO_PARTS, false),
        ("три", THREE_PARTS, false),
        ("маска-две", TWO_PARTS, true),
    ] {
        let page = |grouped: bool| {
            let mut v = Vec::new();
            if masked {
                v.push(neutral_mask());
            }
            let fill = part(path, "/BM /Multiply");
            v.push(if grouped { knockout(vec![fill]) } else { fill });
            on(v)
        };
        cases.push(
            case(format!("Б-двойной-{name}"), &page(false))
                .standard_as("ISO 32000-1 §11.3.3, §11.6.2", &page(true))
                .gs_mode_as_gs(),
        );
    }
    cases.push(
        case(
            "Б-двойной-выбивающая-ca",
            &on(vec![knockout(vec![part(
                TWO_PARTS,
                "/BM /Multiply /ca 0.5",
            )])]),
        )
        .gs_mode_as_gs(),
    );
    cases
}

/// Откаты правил режима gs Р2–Р4 (бриф S1-39, А6), без gs, на dpi случая: рендер в режиме
/// gs с откатом ≠ без отката (а без отката режим gs = gs — `with_gs`); в режиме стандарта
/// флаг ничего не меняет.
#[test]
fn gs_rule_rollbacks() {
    let cases = all();
    let rows: &[(&str, &[&str], u32)] = &[
        (
            "gs_pattern_keeps_op",
            &[
                "Б-op-normal-ca",
                "Б-op-multiply",
                "Б-op-multiply-ca",
                "Б-op-screen",
            ],
            72,
        ),
        (
            "gs_pattern_uncut",
            &[
                "Б-срез-маска-multiply",
                "Б-срез-маска-screen",
                "Б-срез-маска-multiply-ca",
                "Б-срез-осевой-ca",
            ],
            72,
        ),
        (
            "gs_single_paint",
            &["Б-двойной-две", "Б-двойной-три", "Б-двойной-маска-две"],
            72,
        ),
    ];
    let mut bad = Vec::new();
    for &(flag, names, dpi) in rows {
        let rollback = ifpdf_render::Rollback::from_stand(flag).expect("флаг");
        for name in names {
            let case = cases.iter().find(|c| c.name == *name).expect(name);
            let hash = |gs_mode: bool, rolled: bool| {
                let mut options = common::gs_options(dpi);
                common::gs_rules(&mut options, gs_mode);
                if rolled {
                    options.rollback = rollback;
                }
                ours(&case.pdf, &options)
                    .map(|(r, _)| plates_hash(&r))
                    .map_err(|e| e.to_string())
            };
            let (gs, gs_rolled) = (hash(true, false), hash(true, true));
            if gs.is_err() || gs == gs_rolled {
                bad.push(format!(
                    "{flag} ({name}, {dpi} dpi): откат не ловится: {gs:?}"
                ));
            }
            let (standard, standard_rolled) = (hash(false, false), hash(false, true));
            if standard.is_err() || standard != standard_rolled {
                bad.push(format!(
                    "{flag} ({name}, {dpi} dpi): откат меняет режим стандарта: \
                     {standard:?} → {standard_rolled:?}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Откат Р1 (бриф S1-39, А6): обводка `B` с узором — как одиночная `S` с признаком. Без gs,
/// против хешей файла (из эталона gs): у каждого случая `B` с `OP` хеш с откатом ≠ хешу
/// файла хотя бы при одном dpi (там, где варианты закраски различаются); у контролей (`OP`
/// false, «`f`, затем `S`») откат хеша не меняет ни при одном dpi.
#[test]
fn pattern_b_rollback() {
    let file = read_file();
    let mut bad = Vec::new();
    for case in pattern_b_parts() {
        let control = !case.name.starts_with("Б-узор-B-OP-");
        let mut caught = Vec::new();
        for dpi in DPIS {
            let key = format!("{}\ttiffsep\t{dpi}", case.name);
            let (_, _, want) = file
                .get(&key)
                .unwrap_or_else(|| panic!("{key}: нет строки; {HINT}"));
            let mut options = common::gs_options(dpi);
            options.rollback =
                ifpdf_render::Rollback::from_stand("pattern_b_stroke_alone").expect("флаг Р1");
            match ours(&case.pdf, &options).map(|(r, _)| plates_hash(&r)) {
                Ok(hash) if hash == *want => {}
                Ok(_) if !control => caught.push(dpi),
                other => bad.push(format!("{key}: с откатом {other:?}, файл {want}")),
            }
        }
        if !control && caught.is_empty() {
            bad.push(format!(
                "{}: откат Р1 не ловится ни при одном dpi",
                case.name
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Страница `method/divg_syn_b410.py` (бриф S1-39, А1): плашка SpotB под `B` с заливкой
/// осевым узором и тонкой обводкой SpotB 0,213 pt, `OP` true, `op` false, `ca` = `CA` = 1,
/// Normal; компоновщик включён объектом с `ca 0.5`. `b` = false — «`f`, затем `S`».
fn thin_pattern_b(b: bool) -> Vec<u8> {
    let path = "95.32418 151.3707 m 81.37008 155.1075 68.19388 152.503 65.89358 145.5523 c \
                63.59378 138.6016 73.04148 129.9371 86.99508 126.2002 c \
                100.94868 122.4634 114.12598 125.0684 116.42528 132.0186 c \
                118.72558 138.9693 109.27778 147.6333 95.32418 151.3707 c h";
    let paint = if b {
        format!("{path} B")
    } else {
        format!("{path} f {path} S")
    };
    let content = format!(
        "q /GA gs 0 0 0 1 k 0 0 5 5 re f Q\n/SB cs 0.5 scn 50 110 90 60 re f\n\
         /G9 gs /Pattern cs /P scn /SB CS 1 SCN 0.213 w\n{paint}\n"
    );
    let mut pdf = Pdf::new("0 0 200 200", &content);
    pdf.resources = "/ColorSpace << /SA 5 0 R /SB 6 0 R >> /Pattern << /P 7 0 R >> \
                     /ExtGState << /GA << /ca 0.5 >> /G9 << /OP true /op false >> >>"
        .into();
    pdf.objects = vec![
        b"[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
           /C1 [0.6 0 1 0] /N 1 >>]"
            .to_vec(),
        b"[/Separation /SpotB /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
           /C1 [1 0.86 0.2 0.1] /N 1 >>]"
            .to_vec(),
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace 5 0 R /Coords [60 0 120 0] \
           /Function << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.9] /N 1 >> \
           /Extend [true true] >> >>"
            .to_vec(),
    ];
    pdf.bytes()
}

/// Тонкая обводка `B` с узором-шейдингом (бриф S1-39, Р1, А1; [`thin_pattern_b`]): обводка
/// — часть `B` без признака; режим gs = gs при 72, 300 и 600 dpi (до Р1 при 300 dpi
/// расходилось 4 пикселя SpotB), «`f`, затем `S`» — тоже. Режим стандарта не сверяется:
/// тонкие линии там по правилам S1-24 (запись обводки).
#[test]
fn thin_pattern_b_against_gs() {
    if !gs_ready("thin_pattern_b_against_gs") {
        return;
    }
    let cache = cache();
    let inputs = Temp::new("transparency-thin-b");
    let mut bad = Vec::new();
    for (name, pdf) in [
        ("Б-тонкий-B", thin_pattern_b(true)),
        ("Б-тонкий-fS", thin_pattern_b(false)),
    ] {
        for dpi in [72, 300, 600] {
            let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, dpi);
            recipe.profiles = Some(Set::Gsref.recipe());
            let gs = {
                let input = input(&inputs.0, name, &pdf);
                let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
                gsref::reference(&cache, &input, 1, &recipe).map(|(r, _)| plates_hash(&r))
            };
            let mut options = common::gs_options(dpi);
            common::gs_rules(&mut options, true);
            match (gs, ours(&pdf, &options)) {
                (Ok(gs), Ok((r, _))) if plates_hash(&r) == gs => {}
                (Ok(gs), Ok((r, _))) => bad.push(format!(
                    "{name} {dpi} dpi: режим gs {} ≠ gs {gs}",
                    plates_hash(&r)
                )),
                (gs, own) => bad.push(format!(
                    "{name} {dpi} dpi: gs {gs:?}, свой {:?}",
                    own.map(|_| ())
                )),
            }
        }
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (входы — {})", inputs.keep().display())
    };
    assert!(bad.is_empty(), "тонкий B{kept}:\n{}", bad.join("\n"));
}

/// О-закраска — вариант закраски `ifpdf-raster` под прозрачностью (`measurements.md` «Охват
/// под прозрачностью», таблица «Когда»; решение координатора по `stop.md` a0670793):
/// площадь — построчно, тонкая линия — без добавочных пикселей и без сдвига 1/256, у
/// объекта, которого повторное нанесение изменило бы (`ca` или `CA` ≠ 1, режим не Normal,
/// Darken, Lighten, флаг оверпринта своей операции); мягкая маска и `AIS` при альфе 1 — как
/// без прозрачности, тонкая линия под маской — в рамке точек пути. Пиксель, который
/// построчная закраска задевает дважды (узкий вырез), gs составляет дважды — по стандарту
/// один раз, двойник — та же заливка непрозрачно построчно в группе с альфой.
fn paint_variants() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut add =
        |name: &str, items: Vec<Item>| cases.push(case(format!("О-закраска-{name}"), &on(items)));
    // Пути с острыми вершинами: варианты различаются (72–600 dpi).
    let tri = "1.3 1.7 m 8.6 2.2 l 4.1 8.9 l h";
    let quad = "0.7 9.3 m 9.1 5.2 l 2.4 0.8 l 6.6 4.9 l h";
    let zig = "1.5 1.5 m 5.3 8.2 l 8.7 1.9 l";
    let zig4 = "1.1 8.3 m 4.7 1.6 l 6.2 7.9 l 9.1 2.2 l";
    let f = |path: &str, gs: &str| stroke(path, "f", K, Some(K), "", gs);
    let half_mask = || Item::Mask(vec![fill(Col::Gray(127))], Mask::default());
    add("вершины-ca", vec![fill(C), f(tri, "/ca 0.5")]);
    add("вершины-четыре-ca", vec![fill(C), f(quad, "/ca 0.5")]);
    add("вершины-ca-0.999", vec![fill(C), f(tri, "/ca 0.999")]);
    add("вершины-CA-заливка", vec![fill(C), f(tri, "/CA 0.5")]);
    add("вершины-multiply", vec![fill(C), f(tri, "/BM /Multiply")]);
    add("вершины-darken", vec![fill(C), f(tri, "/BM /Darken")]);
    add("вершины-op", vec![fill(C), f(tri, "/op true /OPM 1")]);
    add(
        "вершины-OP-заливка",
        vec![fill(C), f(tri, "/OP true /OPM 1")],
    );
    add("вершины-маска", vec![fill(C), half_mask(), f(tri, "")]);
    // Под маской альфы уходят во временную группу (`research/27` §17.1): признака нет.
    add(
        "вершины-маска-ca",
        vec![fill(C), half_mask(), f(tri, "/ca 0.5")],
    );
    // Сравнение — в `f32`: 0,99999999 — это 1, признака нет.
    add(
        "вершины-ca-0.99999999",
        vec![fill(C), f(tri, "/ca 0.99999999")],
    );
    add("вершины-AIS", vec![fill(C), f(tri, "/AIS true")]);
    // Оверпринт в содержимом маски (ревью диффа шага 5в, п. 9; замер `m_mask_op.py`): gs
    // ставит признак по `op` и там — построчно; значения — как без `op` (составление
    // оверпринт в маске не учитывает).
    for (name, color) in [
        ("маска-op-внутри-серый", Col::Gray(153)),
        ("маска-op-внутри-cmyk", Col::Cmyk([0, 0, 0, 102])),
    ] {
        let inner = stroke(tri, "f", K, Some(color), "", "/op true /OPM 1");
        add(
            &format!("вершины-{name}"),
            vec![fill(C), Item::Mask(vec![inner], Mask::default()), fill(K)],
        );
    }
    let st = |path: &str, line: &str, gs: &str| stroke(path, "S", K, None, line, gs);
    let miter = "1.6 w 0 j 10 M";
    add("стык-CA", vec![fill(C), st(zig, miter, "/CA 0.5")]);
    add(
        "стык-ca",
        vec![fill(C), st(zig4, "2.3 w 0 j 10 M", "/ca 0.5")],
    );
    add("стык-OP", vec![fill(C), st(zig, miter, "/OP true /OPM 1")]);
    add("стык-op", vec![fill(C), st(zig, miter, "/op true /OPM 1")]);
    add("стык-маска", vec![fill(C), half_mask(), st(zig, miter, "")]);
    add(
        "B-стык",
        vec![
            fill(C),
            stroke(zig4, "B", K, Some(M), "2.3 w 0 j 10 M", "/ca 0.5 /CA 0.5"),
        ],
    );
    // Тонкая линия с признаком (`research/27` §17.4): многоугольник 1 px поперёк главной
    // оси, концы по `J` у начала и конца открытого подпутя, без стыков, по центру пикселя;
    // с подгонкой — поперёк на середину пикселя.
    let one = "1.3 2.7 m 8.6 7.1 l";
    let slant = "1.3 2.7 m 8.6 7.1 l 2.2 8.8 l";
    let flat = "2 5.3 m 8 5.3 l";
    let thin = [
        ("отрезок-CA", one, "0 w", "/CA 0.5"),
        ("горизонталь-CA", "2 5 m 8 5 l", "0 w", "/CA 0.5"),
        ("вертикаль-CA", "5 2 m 5 8 l", "0 w", "/CA 0.5"),
        ("J1-CA", flat, "0 w 1 J", "/CA 0.5"),
        ("J2-CA", flat, "0 w 2 J", "/CA 0.5"),
        ("точка-J1-CA", "5.2 5.3 m 5.2 5.3 l", "0 w 1 J", "/CA 0.5"),
        (
            "пунктир-CA",
            "2 5.3 m 8.4 5.3 l",
            "0 w [1 0.6] 0 d",
            "/CA 0.5",
        ),
        ("ломаная-CA", slant, "0 w", "/CA 0.5"),
        ("re-CA", "2 2 6 6 re", "0 w", "/CA 0.5"),
        ("multiply", one, "0 w", "/BM /Multiply"),
        ("OP", one, "0 w", "/OP true /OPM 1"),
        ("op", slant, "0 w", "/op true /OPM 1"),
        ("ломаная-SA-CA", slant, "0 w", "/SA true /CA 0.5"),
        ("re-SA-CA", "2 2 6 6 re", "0 w", "/SA true /CA 0.5"),
        (
            "горизонталь-SA-CA",
            "2 5 m 8 5 l",
            "0 w",
            "/SA true /CA 0.5",
        ),
        (
            "короткая-SA-CA",
            "4.2 5.3 m 4.9 5.3 l",
            "0 w",
            "/SA true /CA 0.5",
        ),
        (
            "короткая-J2-SA-CA",
            "4.2 5.3 m 4.9 5.3 l",
            "0 w 2 J",
            "/SA true /CA 0.5",
        ),
        (
            "точка-J1-SA-CA",
            "5.2 5.3 m 5.2 5.3 l",
            "0 w 1 J",
            "/SA true /CA 0.5",
        ),
        ("SA-толщина-CA", slant, "0.1 w", "/SA true /CA 0.5"),
    ];
    for (name, path, line, gs) in thin {
        add(&format!("тонкая-{name}"), vec![fill(C), st(path, line, gs)]);
    }
    // `op` при RGB признака не даёт: тонкая линия — как без прозрачности.
    add(
        "тонкая-op-RGB",
        vec![
            fill(C),
            stroke(
                one,
                "S",
                Col::Rgb([255, 0, 0]),
                None,
                "0 w",
                "/op true /OPM 1",
            ),
        ],
    );
    // Под маской признака нет (`research/27` §17.5): непрозрачная тонкая линия в рамке
    // своих многоугольников — конец на целой границе (72 dpi) теряет добавочный пиксель, на
    // дробной и при круглом конце — нет; точка другого подпутя рамку расширяет.
    let masked = [
        ("целый", "2 5.5 m 8 5.5 l", "0 w"),
        ("дробный", "2.3 5.5 m 8.3 5.5 l", "0 w"),
        ("J1", "2 5.5 m 8 5.5 l", "0 w 1 J"),
        ("вертикаль", "5.3 2.25 m 5.3 8 l", "0 w"),
        ("рамка-шире", "2 5.5 m 8 5.5 l 9 3 m 9.5 3 l", "0 w"),
    ];
    for (name, path, line) in masked {
        add(
            &format!("тонкая-маска-{name}"),
            vec![fill(C), half_mask(), st(path, line, "")],
        );
    }
    // Под маской память распознавателя «градиента из штрихов» стирается перед обводкой.
    add(
        "распознаватель-маска",
        vec![
            fill(C),
            half_mask(),
            st("5.95 9 m 5.95 3 l", "2.4 w 0 J", "/SA true"),
            st("7.95 9 m 7.95 3 l", "2.4 w 0 J", "/SA true"),
        ],
    );
    // `B` (`research/27` §17.1): без группы (альфы 1, Normal, `op` и `OP`) обводка без
    // признака; в выбивающей группе — по `CA`, режиму и `OP`. Заливка с `op` при RGB и
    // Darken — без признака.
    let open = "1.6 2.3 m 8.4 2.9 l 4.6 8.2 l";
    let b_thin = [
        ("op-OP", "/op true /OP true /OPM 1"),
        ("ca", "/ca 0.5"),
        ("CA", "/CA 0.5"),
    ];
    for (name, gs) in b_thin {
        add(
            &format!("B-тонкая-{name}"),
            vec![fill(C), stroke(open, "B", K, Some(M), "0 w", gs)],
        );
    }
    add(
        "f-op-darken-RGB",
        vec![
            fill(C),
            stroke(
                quad,
                "f",
                Col::Rgb([0, 255, 255]),
                Some(Col::Rgb([0, 255, 255])),
                "",
                "/BM /Darken /op true /OPM 1",
            ),
        ],
    );
    // Узкий вырез: два отрезка строки задевают один пиксель. С оверпринтом при альфе 1
    // повтор ничего не меняет — «совпал» без записи.
    let notch = "1 1 m 9 1 l 9 9 l 5.7 9 l 5.5 3 l 5.3 9 l 1 9 l h";
    add("вырез-op", vec![fill(C), f(notch, "/op true /OPM 1")]);
    let mut out = cases;
    // Двойное нанесение (`research/27` §17.2 п. 3, §17.3): щель уже пикселя между отрезками
    // строки одной обводки — gs наносит столбец дважды; по стандарту (§11.6.2) — один раз.
    // Двойник — та же обводка в неизолированной выбивающей группе: повтор там не виден
    // (§17.2 п. 4).
    let u = "4.46 9 m 4.46 1 l 6.49 1 l 6.49 9 l";
    // На 16 битах составление группы округляет иначе, чем одно нанесение объекта (§19.8,
    // §16.5): двойник `psdcmyk16` без выбивающей группы. `CA`: заливка с той же альфой на
    // тех же пикселях (прямоугольник с признаком — столбцы 3…7, строки 0…8, §17.2 п. 1, как
    // пиксели обводки при 72 dpi); Multiply: обводка Normal с альфой 1 (повтор не виден)
    // в изолированной группе с режимом.
    for (name, color, gs) in [
        ("CA", K, "/CA 0.5"),
        ("multiply", Col::Cmyk([0, 0, 0, 128]), "/BM /Multiply"),
    ] {
        let item = || stroke(u, "S", color.clone(), None, "2 w 0 j", gs);
        let twin16 = if name == "CA" {
            on(vec![fill(C), f("3 0 m 8 0 l 8 9 l 3 9 l h", "/ca 0.5")])
        } else {
            on(vec![
                fill(C),
                Item::Group(
                    vec![stroke(u, "S", color.clone(), None, "2 w 0 j", "")],
                    Group {
                        isolated: true,
                        mode: Some("Multiply".into()),
                        ..Group::default()
                    },
                ),
            ])
        };
        out.push(
            case(
                format!("О-закраска-двойной-{name}"),
                &on(vec![fill(C), item()]),
            )
            .standard_as(
                "ISO 32000-1 §11.3.3, §11.6.2",
                &on(vec![
                    fill(C),
                    Item::Group(
                        vec![item()],
                        Group {
                            knockout: true,
                            ..Group::default()
                        },
                    ),
                ]),
            )
            .twin_psd(&twin16),
        );
    }
    out.push(
        case(
            "О-закраска-вырез-ca",
            &on(vec![fill(C), f(notch, "/ca 0.5")]),
        )
        .standard_as(
            "ISO 32000-1 §11.3.3, §11.6.2",
            &on(vec![
                fill(C),
                Item::Group(
                    vec![stroke(
                        &format!("1 1 m 1 1 1 1 1 1 c {}", &notch[6..]),
                        "f",
                        K,
                        Some(K),
                        "0.5 i",
                        "",
                    )],
                    Group {
                        ca: Some("0.5".into()),
                        ..Group::default()
                    },
                ),
            ]),
        )
        // Режим gs (бриф S1-39, Р4, А5): пиксель выреза — два нанесения, как у gs.
        .gs_mode_as_gs(),
    );
    out
}

/// A3 S1-29 «перепись ⇔ рендер» (бриф S1-29, A3): по всем случаям этого файла перепись
/// готова (`ifpdf_render::missing` по признакам `inks` и компоновщику по ресурсам) ⇔ рендер
/// без «черновика» (`tiffsep`, 8 бит, 72 dpi) не `NotReady`. Без gs. Расхождения вне
/// видов S1-29 — поимённо, с причиной.
#[test]
fn census_matches_render_s129() {
    use std::collections::BTreeSet;
    // Неготовое после прохода, которого перепись не видит: виды S1-20, не S1-29 (строка
    // очереди «перепись не видит отказов рендера после прохода»).
    const KNOWN: &[(&str, &str)] = &[
        (
            "М-группа-без-group",
            "Г: группа мягкой маски без /Group — жалоба рендера после прохода",
        ),
        (
            "М-маска-без-group",
            "Г: группа мягкой маски без /Group — жалоба рендера после прохода",
        ),
        (
            "Из-matte-в-маске",
            "R10+ S1-20: /Matte маски изображения (в маске; не Device-пространство)",
        ),
        (
            "Из-matte-sep",
            "R10+ S1-20: /Matte маски изображения (в маске; не Device-пространство)",
        ),
        (
            "Из-matte-indexed",
            "R10+ S1-20: /Matte маски изображения (в маске; не Device-пространство)",
        ),
        (
            "Из-трафарет-интерполяция",
            "R10+ S1-20: ImageMask с /Interpolate в компоновщике",
        ),
        (
            "Т-маска-полоса-d0",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-d0-полосы-под-маской-tk-false",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-изобр-в-глифе-под-маской",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-изобр-в-глифе-под-маской-tk-false",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-группа-в-глифе-d1",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-группа-в-глифе-d1-ca1",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-маска-в-глифе-d1",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-маска-в-глифе-d1-ca1",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "Т-маска-полоса-d1",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "О-глиф-текст-d1-1-ca",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "О-глиф-текст-d1-1-op",
            "R10+ S1-20: маска, группа, изображение или обводка в глифе Type 3",
        ),
        (
            "О-B-CO",
            "R10+ S1-20: заливка и обводка одним оператором (/BM /CompatibleOverprint, узор-шейдинг под прозрачностью)",
        ),
        (
            "ШМ-5-rgb-cmyk",
            "R5+ S1-20: цвет без модели во вложенной группе маски со служебным RGB или CMYK (mask_described)",
        ),
        (
            "ШМ-5-cmyk-rgb-вложенная",
            "R5+ S1-20: цвет без модели во вложенной группе маски со служебным RGB или CMYK (mask_described)",
        ),
    ];
    let cases = all();
    let next = AtomicUsize::new(0);
    let errors: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let seen: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(k) else { break };
                    let doc = open(&case.pdf);
                    let page = doc.page(1).unwrap().unwrap();
                    let content = ifpdf_content::Options {
                        annotations: case.annotations,
                        ..ifpdf_content::Options::default()
                    };
                    let interpreter = ifpdf_content::Interpreter::new(&doc, content)
                        .unwrap()
                        .value;
                    let mut features = interpreter.inks(&page).unwrap().features;
                    if ifpdf_render::compositor_enabled(&doc, &page, case.annotations, &features)
                        .unwrap()
                    {
                        features.insert(ifpdf_content::Feature::GsCompositor);
                    }
                    let ready = ifpdf_render::missing(&features).is_empty();
                    let mut options = common::gs_options(72);
                    options.annotations = case.annotations;
                    let rendered = render(&doc, &page, &options);
                    let not_ready = matches!(rendered, Err(Error::NotReady(_)));
                    let known = KNOWN.iter().any(|(name, _)| *name == case.name);
                    if known {
                        seen.lock().unwrap().insert(case.name.clone());
                    }
                    // Ревью диффа S1-29, Ж3: исключение без расхождения — тоже ошибка.
                    let differ = ready == not_ready;
                    if differ && !known {
                        errors.lock().unwrap().push(format!(
                            "{}: перепись {}, рендер {:?}",
                            case.name,
                            if ready {
                                "готова"
                            } else {
                                "не готова"
                            },
                            rendered.map(|_| "Ok")
                        ));
                    } else if known && !differ {
                        errors.lock().unwrap().push(format!(
                            "{}: расхождения нет — исключение больше не нужно",
                            case.name
                        ));
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().unwrap();
    assert!(
        errors.is_empty(),
        "перепись ⇔ рендер: {} из {}:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
    let seen = seen.into_inner().unwrap();
    for (name, _) in KNOWN {
        assert!(seen.contains(*name), "исключение {name}: случая нет");
    }
}
