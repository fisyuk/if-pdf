//! Сверка синтетики S1-21 с gs (бриф A2, A3): общий стенд `tests/layers.rs` и
//! `tests/annots.rs`. Строка файла `.tsv` — случай × режим × устройство при 72 dpi (или
//! dpi случая, [`Case::at_dpi`]): имя, режим (`normal`, `draft`), устройство, dpi,
//! sha256 входа, размер, хеш набора пластин (как `tests/color.rs`) или ожидание
//! (`not_ready`, `error:<код>`).
//!
//! - `hashes` — везде, без gs: свой рендер против файла.
//! - `with_gs` — на macOS: эталон gs (рецепт `gsref` с профилями `gsref.txt`, кеш основной
//!   копии или `PDFE_GSREF_CACHE`) против файла и своего рендера; флаг жалобы — как у
//!   случая. «По стандарту» — свой ≠ gs, свой = gs двойника. Вне macOS — пропуск.
//! - Пересчёт файла — только из эталонов gs: `PDFE_RENDER_REGEN=1`.
//! - Композит превью (бриф S1-21, A4): у работ `tiffsep`, где пластины совпали с gs,
//!   композит `ifpdf-preview` (модуль `composite.rs` как есть) равен композиту `tiffsep`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, render};

/// Композит превью (бриф S1-21, Р5 п. 2): модуль `ifpdf-preview` как есть.
#[path = "../../../ifpdf-preview/src/composite.rs"]
mod preview_composite;

/// Ожидание обычного режима.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expect {
    /// «Совпал» с gs.
    Match,
    /// `NotReady`, в списке — метка задачи.
    NotReady(&'static str),
    /// По стандарту, где gs ему противоречит (Р1, Р2): свой хеш и `pdf.by_standard`; gs
    /// на входе — иначе, gs на двойнике — как свой. Строка — пункт стандарта.
    StandardAs(&'static str),
    /// Вне эталона (gs падает): свой хеш и `pdf.gs_limit`.
    Own,
    /// Отказ модели или интерпретатора с кодом.
    Error,
    /// «Квантование 16 бит» (S1-49, решение координатора на шаге 6, п. 2): только у
    /// `psdcmyk16` ([`Case::on_psd`]). В файле — свой хеш; с gs — |Δ| не больше допуска по
    /// каждой пластине в каждом пикселе (не хешем); побайтно равный gs — строка устарела.
    Quant16(u16),
}

/// Ожидание «черновика».
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Draft {
    No,
    /// «Совпал» с gs.
    Match,
    /// По стандарту в «черновике», пока обычный режим ждёт задачу (Р2: аннотации до
    /// части 2): как `Expect::StandardAs`, но в «черновике».
    StandardAs(&'static str),
}

pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub expect: Expect,
    pub draft: Draft,
    /// Флаг жалобы `gsref` у эталона: `tiffsep`, `psdcmyk16`.
    pub complaint: [bool; 2],
    pub twin: Option<Vec<u8>>,
    /// Коды предупреждений, которые обязан дать свой рендер (обычный режим или, если его
    /// нет, «черновик»).
    pub codes: Vec<&'static str>,
    /// У `NotReady` нет этих признаков ни в одной задаче списка неготового.
    pub forbid: Vec<ifpdf_content::Feature>,
    /// Ожидание обычного режима у `psdcmyk16`, если отличается (неготовое соседа только
    /// в 16 битах).
    pub psd: Option<Expect>,
    /// Печатные аннотации: `Options::annotations` и `-dShowAnnots` (`gsref` `annots`).
    pub annotations: bool,
    /// Разрешение работ случая: [`DPI`] или [`Case::at_dpi`].
    pub dpi: u32,
    /// Объявленное `pdf.by_standard` у «совпал» ([`Case::match_counted`]): часть его текста.
    pub counted: Option<&'static str>,
    /// A `psdcmyk16` job besides the `tiffsep` one (S1-81-P6: a suite may keep one per
    /// family).
    pub psd_job: bool,
}

pub fn case(name: impl Into<String>, pdf: Vec<u8>) -> Case {
    Case {
        name: name.into(),
        pdf,
        expect: Expect::Match,
        draft: Draft::No,
        complaint: [false; 2],
        twin: None,
        codes: Vec::new(),
        forbid: Vec::new(),
        psd: None,
        annotations: true,
        dpi: DPI,
        counted: None,
        psd_job: true,
    }
}

impl Case {
    pub fn expect(mut self, expect: Expect) -> Case {
        self.expect = expect;
        self
    }

    /// `NotReady` с меткой и «совпал» в «черновике».
    pub fn draft(mut self, label: &'static str) -> Case {
        self.expect = Expect::NotReady(label);
        self.draft = Draft::Match;
        self
    }

    pub fn standard_as(mut self, clause: &'static str, twin: Vec<u8>) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    /// `NotReady` с меткой и «по стандарту» в «черновике» с двойником.
    pub fn draft_standard(
        mut self,
        label: &'static str,
        clause: &'static str,
        twin: Vec<u8>,
    ) -> Case {
        self.expect = Expect::NotReady(label);
        self.draft = Draft::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    pub fn complaint(mut self) -> Case {
        self.complaint = [true; 2];
        self
    }

    /// Признака `feature` нет в списке неготового.
    pub fn forbid(mut self, feature: ifpdf_content::Feature) -> Case {
        self.forbid.push(feature);
        self
    }

    /// Ожидание обычного режима у `psdcmyk16`.
    pub fn on_psd(mut self, expect: Expect) -> Case {
        self.psd = Some(expect);
        self
    }

    pub fn warns(mut self, code: &'static str) -> Case {
        self.codes.push(code);
        self
    }

    /// Без аннотаций: `Options::annotations` = false, у gs `-dShowAnnots=false`.
    pub fn without_annotations(mut self) -> Case {
        self.annotations = false;
        self
    }

    /// Работы случая при `dpi` вместо [`DPI`] (правила, которые при 72 dpi не видны).
    pub fn at_dpi(mut self, dpi: u32) -> Case {
        self.dpi = dpi;
        self
    }

    /// «Совпал» с gs при объявленном `pdf.by_standard`: по правилу стандарт и gs различны,
    /// а пиксели совпали (как «со счётом, совпал» у случайных страниц A3 S1-24). Свой хеш
    /// обязан равняться gs; `pdf.by_standard` ровно одно и содержит `fragment` (решение
    /// координатора S1-24 по `stop.md` 410c38ba). Другое, лишнее или невыданное — ошибка
    /// ([`standard_warnings`]).
    pub fn match_counted(mut self, fragment: &'static str) -> Case {
        self.expect = Expect::Match;
        self.counted = Some(fragment);
        self
    }
}

/// Строки «совпал» с записью точного под-счёта Ц1 (бриф S1-50, «Наборы с эталонами gs»):
/// счёт по правилу, а пиксели совпали; имя случая, устройство, причина.
const GRAY_SAME: &[(&str, &str, &str)] = &[];

/// Строки, ушедшие из «совпал» по виду S1-50 (бриф S1-50, «Наборы с эталонами gs»;
/// вариант по строке, [`KindRow`]): в файле — хеш gs; свой ≠ ему, счёт вида > 0, рендер с
/// видом в наборе = ему.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "dgc-page-g-dev",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY16,
    },
    KindRow {
        case: "dgc-page-g-dev@300",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY16,
    },
    KindRow {
        case: "dgc-group-g-form-own",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dgc-group-g-form-own",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dgc-group-g-form-own@300",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dgc-group-g-form-own@300",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dr-cal-rg",
        device: "tiffsep",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-rg",
        device: "psdcmyk16",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-rg@300",
        device: "tiffsep",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-rg@300",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-image",
        device: "tiffsep",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-image",
        device: "psdcmyk16",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-image@300",
        device: "tiffsep",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-image@300",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-indexed",
        device: "tiffsep",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-indexed",
        device: "psdcmyk16",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-indexed@300",
        device: "tiffsep",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-indexed@300",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal",
        device: "tiffsep",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal",
        device: "psdcmyk16",
        dpi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal@300",
        device: "tiffsep",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal@300",
        device: "psdcmyk16",
        dpi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "АГ-group_only",
        device: "tiffsep",
        dpi: 0,
        kind: ColorKind::PageCs,
        also: &[],
        why: PAGE_CS_WHY,
    },
    KindRow {
        case: "АГ-group_only",
        device: "psdcmyk16",
        dpi: 0,
        kind: ColorKind::PageCs,
        also: &[],
        why: PAGE_CS_WHY,
    },
];

/// S1-50 C9: the page group `/CS /DeviceRGB` acts without transparency in the resources (ISO
/// 32000-2 §11.4.7, Table 145): K of the view is composed in RGB and converted back; gs uses
/// the page group only with transparency in the resources.
const PAGE_CS_WHY: &str = "page group /CS /DeviceRGB without transparency in the resources: \
     by the standard the page is composed in RGB (S1-50 C9)";

/// `/DefaultGray /DeviceGray` страницы: DeviceGray (ISO 32000-2 §8.6.5.6 — замена тем же
/// пространством) — K = 1 − g (§10.3.2 → §10.4.2.3). Расходится только Black в 16 битах, у
/// заливки и изображения Indexed с базой DeviceGray, запись 0x80 (`measurements.md` S1-50,
/// «Шаг 3, окончание»): точное K = 127/255 — 32639 (его дают gs и кривая при R, 65535 − u),
/// а u = ⌊f32(1 − g)·65535⌋ = 32638, и путь C базы Indexed даёт 32637 — квантование, а не
/// другое правило.
const GRAY16: &str = "Indexed с базой DeviceGray, запись 0x80: K = 1 − g без кривой (ISO \
     32000-2 §10.3.2 → §10.4.2.3), u = ⌊f32(1 − g)·65535⌋ = 32638, путь C — K 32637; gs и \
     кривая при R — 32639 (= 127/255): единица теряется на ⌊f32⌋ перед путём C, в 16 битах";
/// Изолированная группа формы `/CS /DeviceGray` (свой `/DefaultGray` формы `/CS` группы не
/// меняет — так рисует движок до посадки 7, толкования 13–14 брифа S1-50).
const GRAY_GROUP: &str = "буфер изолированной группы формы /CS /DeviceGray — K = 1 − b, \
     C = M = Y = 0 (ISO 32000-2 §11.7.2; §10.3.2 → §10.4.2.3); gs — связь sGrey → выход";

/// Строка работы в [`KIND_ROWS`]: только обычный режим со сверкой с gs.
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    (!job.draft && job.by_gs())
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.case.dpi))
        .flatten()
}

/// Рендер с видом строки в наборе: хеш и размер.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<(String, String), String> {
    own_seen(
        &job.case.pdf,
        &with_kind(&job.options(), row),
        job.device == Device::Psd16,
    )
    .map(|(r, ..)| (r.hash, format!("{}x{}", r.width, r.height)))
    .map_err(|e| format!("рендер с видом: {e}"))
}

/// Свой рендер по стандарту: хеш пластин и работа рендера.
fn own_spent(job: &Job<'_>) -> Result<(String, ifpdf_render::Spent), String> {
    own_seen(&job.case.pdf, &job.options(), job.device == Device::Psd16)
        .map(|(r, ..)| (r.hash, r.spent))
        .map_err(|e| format!("рендер: {e}"))
}

/// Проверка строки варианта против хеша gs `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, spent) = own_spent(job)?;
    kind_row_check(row, &own, &spent, &kind_hash(job, row)?.0, file)
}

/// Проверка `pdf.by_standard` у строки «совпал»: без объявления — ни одного; с объявлением
/// ([`Case::match_counted`]) — ровно одно, с частью текста `fragment`.
pub fn standard_warnings(counted: Option<&str>, texts: &[String]) -> Result<(), String> {
    match (counted, texts) {
        (None, []) => Ok(()),
        // «По стандарту» — только там, где рисунок расходится с gs (ревью диффа части 1,
        // п. 7): у «совпал» `pdf.by_standard` нет.
        (None, _) => Err(format!("pdf.by_standard у строки «совпал с gs»: {texts:?}")),
        (Some(fragment), [one]) if one.contains(fragment) => Ok(()),
        (Some(fragment), _) => Err(format!(
            "ждали одно pdf.by_standard с «{fragment}», вышло {texts:?}"
        )),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
    pub const ALL: [Device; 2] = [Device::Tiffsep, Device::Psd16];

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

pub const DPI: u32 = 72;

struct Job<'a> {
    case: &'a Case,
    draft: bool,
    device: Device,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.case.name,
            if self.draft { "draft" } else { "normal" },
            self.device.name(),
            self.case.dpi,
        )
    }

    fn options(&self) -> Options {
        let mut o = gs_options(self.case.dpi);
        o.bits = self.device.bits();
        o.draft = self.draft;
        o.profiles = Set::Gsref.render();
        o.annotations = self.case.annotations;
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.case.dpi);
        r.profiles = Some(Set::Gsref.recipe());
        if !self.case.annotations {
            r.annots = gsref::Annots::None;
        }
        r
    }

    fn by_gs(&self) -> bool {
        if self.draft {
            self.case.draft == Draft::Match
        } else {
            self.expect() == Expect::Match
        }
    }

    /// Ожидание обычного режима этой работы.
    fn expect(&self) -> Expect {
        match (self.device, self.case.psd) {
            (Device::Psd16, Some(expect)) => expect,
            _ => self.case.expect,
        }
    }

    /// Пункт стандарта, если эта работа — «по стандарту».
    fn standard(&self) -> Option<&'static str> {
        match (self.draft, self.expect(), self.case.draft) {
            (false, Expect::StandardAs(clause), _) | (true, _, Draft::StandardAs(clause)) => {
                Some(clause)
            }
            _ => None,
        }
    }

    /// Проверять ли обязательные коды в этой работе: в обычном режиме, если он рисует,
    /// иначе в «черновике».
    fn checks_codes(&self) -> bool {
        let normal_draws = !matches!(self.expect(), Expect::NotReady(_) | Expect::Error);
        if self.draft {
            !normal_draws
        } else {
            normal_draws
        }
    }
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
            if device == Device::Psd16 && !case.psd_job {
                continue;
            }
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

/// Свой рендер: растр `gsref` (у `psdcmyk16` — со свободными местами) и коды
/// предупреждений.
pub fn ours(
    pdf: &[u8],
    options: &Options,
    psd: bool,
) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_standard(pdf, options, psd).map(|(rendered, codes, _)| (rendered, codes))
}

/// Свой рендер: пластины, коды предупреждений и тексты `pdf.by_standard`.
type Own = (gsref::Rendered, Vec<&'static str>, Vec<String>);

/// The raster of the own render as the checks take it (S1-81-P6, pattern 1): plate hash,
/// size, plate names, the render's counts and, for `tiffsep`, the preview composite (size,
/// `sha256` of its CMYK bytes) that `composite_differs` compares.
#[derive(Clone)]
struct Hashed {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
    spent: ifpdf_render::Spent,
    composite: Option<(String, [u8; 32])>,
}

/// The own render reduced: [`Hashed`], warning codes, texts of `pdf.by_standard`.
type OwnSeen = (Hashed, Vec<&'static str>, Vec<String>);

fn reduced(pdf: &[u8], options: &Options, psd: bool) -> Result<OwnSeen, Error> {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("страница 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let standard = r
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.clone())
            .collect();
        let raster = if psd {
            to_gsref_psd(&r.plates)
        } else {
            to_gsref(&r.plates)
        };
        let composite = (!psd).then(|| {
            let plates = &r.plates;
            let own = preview_composite::compose(plates, 1, plates.width, plates.height, false);
            (
                format!("{}x{}", own.width, own.height),
                gsref::sha256(&own.cmyk),
            )
        });
        let hashed = Hashed {
            hash: plates_hash(&raster),
            width: raster.width,
            height: raster.height,
            names: raster.plates.iter().map(|p| p.name.clone()).collect(),
            spent: r.spent,
            composite,
        };
        (hashed, codes, standard)
    })
}

/// [`reduced`], once per process for an input, options and depth (S1-81-P6, pattern 1:
/// `hashes` and `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options, psd: bool) -> Result<OwnSeen, Error> {
    if psd {
        crate::common::shared::memo(pdf, options, |pdf, options| reduced(pdf, options, true))
    } else {
        crate::common::shared::memo(pdf, options, |pdf, options| reduced(pdf, options, false))
    }
}

/// Plate names of the own render, for [`in_order_of`]; none on a refusal.
fn own_names(pdf: &[u8], options: &Options, psd: bool) -> Vec<Vec<u8>> {
    own_seen(pdf, options, psd)
        .map(|(r, ..)| r.names)
        .unwrap_or_default()
}

fn ours_standard(pdf: &[u8], options: &Options, psd: bool) -> Result<Own, Error> {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("страница 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let standard = r
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.clone())
            .collect();
        let rendered = if psd {
            to_gsref_psd(&r.plates)
        } else {
            to_gsref(&r.plates)
        };
        (rendered, codes, standard)
    })
}

fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let options = job.options();
    let result = own_seen(&job.case.pdf, &options, job.device == Device::Psd16);
    if let Ok((_, codes, _)) = &result
        && job.checks_codes()
    {
        for code in &job.case.codes {
            if !codes.contains(code) {
                return Err(format!("нет предупреждения {code}: {codes:?}"));
            }
        }
    }
    match (job.draft, job.expect(), result) {
        (false, Expect::Error, Err(Error::Pdf(error))) => {
            Ok((format!("error:{}", error.kind.code()), "-".into()))
        }
        (false, Expect::Error, other) => Err(format!(
            "ждали ошибку модели, вышло {:?}",
            other.map(|_| "Ok")
        )),
        (false, Expect::NotReady(label), Err(Error::NotReady(missing))) => {
            let forbidden = missing
                .iter()
                .any(|m| m.features.iter().any(|f| job.case.forbid.contains(f)));
            if forbidden {
                Err(format!(
                    "в неготовом признаки {:?}: {missing:?}",
                    job.case.forbid
                ))
            } else if missing.iter().any(|m| m.task == label) {
                Ok(("not_ready".into(), "-".into()))
            } else {
                Err(format!("ждали NotReady «{label}», вышло {missing:?}"))
            }
        }
        (false, Expect::NotReady(label), other) => Err(format!(
            "ждали NotReady «{label}», вышло {:?}",
            other.map(|_| "Ok")
        )),
        (false, Expect::Own, Ok((r, codes, _))) => {
            if codes.contains(&"pdf.gs_limit") {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!("вне эталона без pdf.gs_limit: {codes:?}"))
            }
        }
        (false, Expect::StandardAs(_), Ok((r, codes, _)))
        | (true, Expect::NotReady(_), Ok((r, codes, _)))
            if job.standard().is_some() =>
        {
            if codes.contains(&"pdf.by_standard") {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!("по стандарту без pdf.by_standard: {codes:?}"))
            }
        }
        // `pdf.by_standard` у «совпал» — только объявленное (`standard_warnings`); хеш
        // против gs и файла сверяют `with_gs` и `hashes`.
        (false, Expect::Match | Expect::Quant16(_), Ok((r, _, texts))) => {
            // Записи вида Ц1 (бриф S1-50, «Наборы с эталонами gs»): «первого события» на
            // строке «совпал» законна; точного под-счёта — только у строк [`GRAY_SAME`].
            let same = GRAY_SAME
                .iter()
                .any(|(name, device, _)| job.case.name == *name && job.device.name() == *device);
            let texts: Vec<String> = texts
                .into_iter()
                .filter(|t| {
                    !t.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
                        && !(same && t.starts_with(ifpdf_render::GRAY_BY_STANDARD))
                })
                .collect();
            standard_warnings(job.case.counted, &texts)?;
            Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
        }
        (_, _, Ok((r, ..))) => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
        (_, _, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// Порядок плашек эталона `psdcmyk16` — как у своего рендера (см. `tests/color.rs`).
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

fn read_file(path: &str) -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, mode, device, dpi, sha, size, value] = cols[..] else {
            panic!("строка {path}: {line}")
        };
        rows.insert(
            format!("{name}\t{mode}\t{device}\t{dpi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

/// gs — одним процессом разом (решение о нагрузке 2026-11-29).
static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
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

/// Повторов имён случаев нет.
pub fn unique(cases: &[Case]) {
    let mut seen = std::collections::BTreeSet::new();
    for case in cases {
        assert!(seen.insert(&case.name), "повтор имени {}", case.name);
    }
}

/// Свой рендер против файла (без gs).
pub fn hashes(cases: &[Case], path: &str, title: &str, hint: &str) {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("{title}: пропуск — идёт пересчёт файла");
        return;
    }
    unique(cases);
    let jobs = jobs(cases);
    let file = read_file(path);
    let errors: Vec<String> = parallel(&jobs, |job| {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let Some((file_sha, size, value)) = file.get(&key) else {
            return Some(format!("{key}: нет строки в файле; {hint}"));
        };
        if *file_sha != sha {
            return Some(format!("{key}: вход изменился; {hint}"));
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
        "{title}: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("{title}: {total} из {total} по файлу");
}

/// Эталон gs против файла и своего рендера; пересчёт файла при `PDFE_RENDER_REGEN=1`.
pub fn with_gs(cases: &[Case], path: &str, title: &str, hint: &str) {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready(title) {
        assert!(!regen, "пересчёт файла — только с gs на macOS");
        return;
    }
    unique(cases);
    let jobs = jobs(cases);
    let cache = cache();
    let inputs = Temp::new("r11-inputs");
    let file = read_file(path);
    let thresholds = gsref::Thresholds::default();
    let reference_of = |job: &Job<'_>, name: &str, pdf: &[u8]| {
        let input = input(&inputs.0, name, pdf);
        // У `tiffsep` — и композит `p1.tif` (A4).
        crate::common::shared::reference_full(&cache, &input, &job.recipe(), &GS)
    };
    let composites = AtomicUsize::new(0);
    let results = parallel(&jobs, |job| -> (String, Option<String>) {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        // Строка варианта (бриф S1-50): с gs сверяется рендер с видом в наборе.
        let kind = kind_of(job);
        let own = match kind {
            Some(row) => kind_hash(job, row),
            None => own_result(job),
        };
        let options = match kind {
            Some(row) => with_kind(&job.options(), row),
            None => job.options(),
        };
        let psd = job.device == Device::Psd16;
        let mut errors = Vec::new();
        let gs = if matches!(job.expect(), Expect::Own | Expect::Error) {
            None
        } else {
            match reference_of(job, &job.case.name, &job.case.pdf) {
                Ok((reference, complaint)) => {
                    let want = job.case.complaint[usize::from(psd)];
                    if complaint != want {
                        errors.push(format!("флаг жалобы gs {complaint}, ждали {want}"));
                    }
                    let reference = if psd {
                        in_order_of(&reference, &own_names(&job.case.pdf, &job.options(), psd))
                    } else {
                        reference
                    };
                    let hash = plates_hash(&reference);
                    Some((reference, hash))
                }
                Err(e) => {
                    errors.push(format!("нет эталона gs: {e:?}"));
                    None
                }
            }
        };
        if let (Some(clause), Some((_, hash)), Ok((own_hash, _))) = (job.standard(), &gs, &own) {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match &job.case.twin {
                Some(twin) => match reference_of(job, &format!("{}-двойник", job.case.name), twin)
                {
                    Ok((reference, _)) => {
                        let reference = if psd {
                            in_order_of(&reference, &own_names(&job.case.pdf, &job.options(), psd))
                        } else {
                            reference
                        };
                        let twin_hash = plates_hash(&reference);
                        if *own_hash != twin_hash {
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
        if let (false, Expect::Quant16(tolerance), Some((reference, hash)), Ok((own_hash, _))) =
            (job.draft, job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors.push("квантование 16 бит, а свой совпал с gs: строка устарела".into());
            } else {
                match ours(&job.case.pdf, &job.options(), psd) {
                    Ok((side, _)) => {
                        if let Some(e) = beyond(&side, reference, tolerance) {
                            errors.push(e);
                        }
                    }
                    Err(e) => errors.push(format!("рендер: {e}")),
                }
            }
        }
        // Строка варианта: свой по стандарту обязан отличаться от gs.
        if kind.is_some()
            && let Some((_, hash)) = &gs
            && own_spent(job).is_ok_and(|(own, _)| own == *hash)
        {
            errors.push("по стандарту = gs, а строка в KIND_ROWS".into());
        }
        let line_value = if job.by_gs() {
            match &gs {
                Some((reference, hash)) => {
                    let size = format!("{}x{}", reference.width, reference.height);
                    match &own {
                        Ok((own_hash, _)) if own_hash == hash => {
                            // The composite of the shared own render first; the render
                            // again only to count a difference.
                            let same = job.device == Device::Tiffsep
                                && own_seen(&job.case.pdf, &options, false).is_ok_and(|(r, ..)| {
                                    reference.composite.as_ref().is_some_and(|theirs| {
                                        r.composite
                                            == Some((
                                                format!("{}x{}", theirs.width, theirs.height),
                                                gsref::sha256(&theirs.cmyk),
                                            ))
                                    })
                                });
                            if job.device == Device::Tiffsep && same {
                                composites.fetch_add(1, Ordering::Relaxed);
                            } else if job.device == Device::Tiffsep {
                                match composite_differs(job, &options, reference) {
                                    None => {
                                        composites.fetch_add(1, Ordering::Relaxed);
                                    }
                                    Some(e) => errors.push(e),
                                }
                            }
                        }
                        Ok(_) => {
                            let side = ours(&job.case.pdf, &options, psd).ok();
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
                    Some((hash.clone(), size))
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
                    errors.push(format!("вход изменился; {hint}"))
                }
                (Some((_, _, value)), Some((want, _))) if value != want => {
                    errors.push(format!("файл {value} ≠ {want}; {hint}"))
                }
                (None, _) => errors.push(format!("нет строки в файле; {hint}")),
                _ => {}
            }
        }
        let error = (!errors.is_empty()).then(|| format!("{key}: {}", errors.join("; ")));
        (line, error)
    });
    if regen {
        let mut text = format!(
            "# {title} (бриф S1-21): имя\tрежим\tустройство\tdpi\tsha256 входа\tразмер\tхеш \
             пластин или ожидание. Пересчёт — только из эталонов gs.\n"
        );
        for (line, _) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(path, text).unwrap();
        eprintln!("{path} пересчитан");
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
        "{title} с gs{kept}: {} из {total} не так:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!(
        "{title} с gs: {total} из {total}; композит превью = tiffsep: {}",
        composites.into_inner()
    );
}

/// Свой растр против эталона с допуском `tolerance` отсчётов по каждой пластине в каждом
/// пикселе: `None` — в допуске (те же пластины, тот же размер).
pub fn beyond(
    own: &gsref::Rendered,
    reference: &gsref::Rendered,
    tolerance: u16,
) -> Option<String> {
    if (own.width, own.height) != (reference.width, reference.height) {
        return Some(format!(
            "размер {}x{} ≠ gs {}x{}",
            own.width, own.height, reference.width, reference.height
        ));
    }
    let names = |r: &gsref::Rendered| {
        let mut n: Vec<Vec<u8>> = r.plates.iter().map(|p| p.name.clone()).collect();
        n.sort();
        n
    };
    if names(own) != names(reference) {
        return Some("пластины не те, что у gs".into());
    }
    let samples = |p: &gsref::Plane| -> Vec<u32> {
        match &p.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
        }
    };
    let mut worst = Vec::new();
    for theirs in &reference.plates {
        let Some(mine) = own.plates.iter().find(|p| p.name == theirs.name) else {
            return Some("пластины не те, что у gs".into());
        };
        let (a, b) = (samples(mine), samples(theirs));
        if a.len() != b.len() {
            return Some(format!(
                "{}: отсчётов {} ≠ {}",
                String::from_utf8_lossy(&theirs.name),
                a.len(),
                b.len()
            ));
        }
        let max = a
            .iter()
            .zip(&b)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        if max > u32::from(tolerance) {
            worst.push(format!(
                "{} |Δ| {max}",
                String::from_utf8_lossy(&theirs.name)
            ));
        }
    }
    (!worst.is_empty()).then(|| {
        format!(
            "квантование 16 бит: |Δ| > {tolerance}: {}",
            worst.join(", ")
        )
    })
}

/// Композит превью против композита `tiffsep` (A4): `None` — побайтно равны.
fn composite_differs(
    job: &Job<'_>,
    options: &Options,
    reference: &gsref::Rendered,
) -> Option<String> {
    let Some(theirs) = &reference.composite else {
        return Some("у эталона tiffsep нет композита".into());
    };
    // Отказ открыть файл или страницу — расхождение, а не «композит равен» (ревью диффа
    // части 3 S1-21, Н1).
    let doc = match ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(job.case.pdf.clone()),
        &ifpdf_model::Limits::default(),
    ) {
        Ok(doc) => doc,
        Err(e) => return Some(format!("композит: файл не открылся: {e}")),
    };
    let page = match doc.page(1) {
        Some(Ok(page)) => page,
        Some(Err(e)) => return Some(format!("композит: страница 1 не открылась: {e}")),
        None => return Some("композит: нет страницы 1".into()),
    };
    let rendered = match render(&doc, &page, options) {
        Ok(r) => r,
        Err(e) => return Some(format!("композит: рендер {e}")),
    };
    let plates = &rendered.plates;
    let own = preview_composite::compose(plates, 1, plates.width, plates.height, false);
    if (own.width, own.height) != (theirs.width, theirs.height) {
        return Some(format!(
            "композит {}x{} ≠ tiffsep {}x{}",
            own.width, own.height, theirs.width, theirs.height
        ));
    }
    let diff = own
        .cmyk
        .as_chunks::<4>()
        .0
        .iter()
        .zip(theirs.cmyk.as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count();
    (diff > 0).then(|| {
        format!(
            "композит превью ≠ tiffsep в {diff} пикселях; предупреждения {:?}",
            own.warnings.iter().map(|w| w.code).collect::<Vec<_>>()
        )
    })
}

/// Свой рендер страницы с коды предупреждений (для откатов и точечных проверок).
pub fn render_codes(pdf: &[u8], draft: bool) -> Result<(String, Vec<&'static str>), Error> {
    let mut o = gs_options(DPI);
    o.draft = draft;
    o.profiles = Set::Gsref.render();
    ours(pdf, &o, false).map(|(r, codes)| (plates_hash(&r), codes))
}
