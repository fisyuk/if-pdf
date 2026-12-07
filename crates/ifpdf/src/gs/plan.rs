//! The plan: the device, the output, the inputs with their keys, the keys by class, `-c` (brief
//! S1-47, R2,
//! R5, R6). The order of checks is R10: the device → the keys and `-c` in line order; inputs and
//! pages — at execution.

use super::devices::{self, Device, Family};
use super::output::{self, Output};
use super::parse::{Form, Input, Item, Switch, Value};
use super::ps;
use super::switches::{Class, Cond, INPUT_KEYS, Kind, classify};
use crate::{CliError, PREFIX};

/// The input keys at the moment of the input (R2): they act on the inputs after them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputKeys {
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub list: Option<String>,
    /// Named boxes with `true`: a set, a repeat with `false` removes the key; the page box is
    /// chosen by `super::boxes` (brief P7, item 1).
    pub boxes: Vec<String>,
    pub hide_annots: bool,
    pub screen: bool,
    /// `-dPreserveAnnots=false` before an input (S1-57 P3, R6).
    pub flatten_annots: bool,
    pub no_user_unit: bool,
    /// `-dPDFSTOPONERROR` (any value, the `-s` form) is before an input (S1-61 P4, G15,
    /// G16).
    pub stop: bool,
    /// `--repair` anywhere in the line: acts on all inputs (S1-61 P4).
    pub repair: bool,
}

/// An input with keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub input: Input,
    pub keys: InputKeys,
}

/// The condition on a file and the key that set it; `from` is the first input it applies
/// to.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub cond: Cond,
    pub switch: Switch,
    pub from: usize,
}

/// The execution plan.
#[derive(Clone, Debug)]
pub struct Plan {
    pub device: &'static Device,
    pub kind: Kind,
    /// The output of the devices that need it (all except `nullpage`).
    pub output: Option<Output>,
    pub inputs: Vec<Source>,
    /// By input: the switches before it, in command-line order; a definition file reads
    /// its `systemdict` defines and permitted paths from them (brief S1-86, C5).
    pub before: Vec<Vec<Switch>>,
    pub checks: Vec<Check>,
    /// `-r` as an integer; without the key — by the device.
    pub dpi: u32,
    /// `-r` with a fraction or X ≠ Y (brief S1-78 P2a, item 5): (X, Y); then `dpi` does not act.
    pub resolution: Option<[f64; 2]>,
    /// The canvas of the keys `-g`, `-dFIXEDMEDIA`, `-dPDFFitPage`, `-sPAPERSIZE` and the sizes
    /// (brief
    /// S1-78 P2a, item 5) — on CMYK only; otherwise `Page`.
    pub media: ifpdf_separate::Media,
    /// Profile keys `-sDefault*Profile`, `-sOutputICCProfile`: the key as in the line and the path.
    /// The file is checked before the inputs on any device, also on `nullpage` (gs: 255 and 1 —
    /// `measurements.md`, part P1, Table G).
    /// Profile keys: (key name as on the command line, path).
    pub profiles: Vec<(String, String, String)>,
    pub draft: bool,
    pub strict: bool,
    /// `Warning: …` in order.
    pub warnings: Vec<String>,
    /// All keys in line order: `pdfwrite` takes the write parameters and the steps of
    /// `plan::apply` from them ('Junction with S1-52').
    pub switches: Vec<Switch>,
}

/// Profile keys (R5): an ICC file.
pub const PROFILE_KEYS: [&str; 4] = [
    "DefaultGrayProfile",
    "DefaultRGBProfile",
    "DefaultCMYKProfile",
    "OutputICCProfile",
];

/// Profile keys of the render keys (brief S1-78-P3, item 10): the output profile of an object
/// kind, the proof profile and the device link. Checked as [`PROFILE_KEYS`], on the CMYK
/// devices only: the other families refuse the keys or take no action.
pub const COLOR_PROFILE_KEYS: [&str; 5] = [
    "VectorICCProfile",
    "TextICCProfile",
    "ImageICCProfile",
    "ProofProfile",
    "DeviceLinkProfile",
];

/// Build the plan. `gs_device` is `GS_DEVICE` (the gs environment, always read).
pub fn plan(items: &[Item], gs_device: Option<&str>) -> Result<Plan, CliError> {
    let (device, proof) = device(items, gs_device)?;
    let kind = match device.family {
        Family::Cmyk => Kind::Cmyk,
        Family::Rgb if proof => Kind::Rgb,
        Family::Gray if proof => Kind::Gray,
        Family::Rgb => Kind::RgbDevice,
        Family::Gray => Kind::GrayDevice,
        Family::Null => Kind::Null,
        Family::Pdfwrite => Kind::Pdfwrite,
    };
    let own = |name: &str| {
        items.iter().any(|i| {
            matches!(i, Item::Switch(s) if s.name.strip_prefix(PREFIX) == Some(name)
                && s.value == Value::Bool(true))
        })
    };
    let mut plan = Plan {
        device,
        kind,
        output: None,
        inputs: Vec::new(),
        before: Vec::new(),
        checks: Vec::new(),
        dpi: device.dpi,
        resolution: None,
        media: ifpdf_separate::Media::Page,
        profiles: Vec::new(),
        draft: own("Draft"),
        strict: own("Strict"),
        warnings: Vec::new(),
        switches: Vec::new(),
    };
    let mut keys = InputKeys {
        repair: items
            .iter()
            .any(|i| matches!(i, Item::Switch(s) if s.form == Form::Repair)),
        ..InputKeys::default()
    };
    let mut ignored: Vec<String> = Vec::new();
    let mut raw_output = None;
    let mut canvas = Canvas::default();
    // Ключ не входа после первого входа не действует, как у gs (замер А, «П6, автор брифа»;
    // бриф П6а, п. 4): последнее значение ищется до первого входа.
    let first_input = items
        .iter()
        .position(|i| matches!(i, Item::Input(_)))
        .unwrap_or(items.len());
    let before = &items[..first_input];
    // `-dNOSAFER` или `-dDELAYSAFER` с любым значением до первого входа снимают отказ на
    // `**` в имени выхода, после входа — нет, `-dSAFER` его не возвращает (замер Д3,
    // `measurements.md`, «П6б, исполнитель»).
    let safer = !before.iter().any(|i| {
        matches!(i, Item::Switch(s) if s.form == Form::D
            && matches!(s.name.as_str(), "NOSAFER" | "DELAYSAFER"))
    });
    let mut seen: Vec<Switch> = Vec::new();
    for item in items {
        let switch = match item {
            Item::Input(input) => {
                plan.inputs.push(Source {
                    input: input.clone(),
                    keys: keys.clone(),
                });
                plan.before.push(seen.clone());
                continue;
            }
            Item::PostScript(tokens) => {
                ps::classify(tokens)?;
                continue;
            }
            Item::Switch(switch) => switch,
        };
        seen.push(switch.clone());
        let decision = classify(switch, kind, device.name);
        let input_key = INPUT_KEYS.contains(&switch.name.as_str());
        let acts =
            matches!(decision.class, Class::Supported | Class::Refused) || decision.cond.is_some();
        // `--repair` действует на все входы, где бы ни стоял (S1-61 П4).
        let anywhere = input_key || switch.form == Form::Repair;
        // Свои ключи — как прежде, кроме `-d<PREFIX>Proof`: устройство цветопробы после входа
        // не включается, как `-sDEVICE` (бриф П5а, Р1).
        let own = switch
            .name
            .strip_prefix(PREFIX)
            .is_some_and(|name| name != "Proof");
        // Ключ устройства после первого входа не применяется, как у gs (замер А; бриф П6б,
        // п. 1 (а)): предупреждение `switch.ignored` раз на имя, с `-d<PREFIX>Strict` —
        // ошибка; в параметры записи не попадает. Ключи входа, `--repair` и свои — как
        // прежде.
        if !plan.inputs.is_empty() && !anywhere && !own {
            if acts || decision.class != Class::NoAction {
                if plan.strict {
                    return Err(CliError::new(
                        "switch.ignored",
                        format!(
                            "{}: not applied after the first input, as in gs (-d{PREFIX}Strict)",
                            switch.raw
                        ),
                    ));
                }
                if !ignored.contains(&switch.name) {
                    ignored.push(switch.name.clone());
                    plan.warnings
                        .push(format!("Warning: switch.ignored: {}", switch.raw));
                }
            }
            continue;
        }
        plan.switches.push(switch.clone());
        match decision.class {
            Class::Refused => {
                return Err(CliError::new(
                    "switch.unsupported",
                    format!("{}: {}", switch.raw, decision.hint),
                ));
            }
            // «Не готово» `pdfwrite` — по владельцу строки («Стык с S1-52», п. 6).
            Class::NotReady if kind == Kind::Pdfwrite => {
                crate::pdfwrite::plan::check(std::slice::from_ref(switch))?;
            }
            Class::NotReady => {
                return Err(CliError::new(
                    "switch.not_ready",
                    format!("{}: {}", switch.raw, decision.hint),
                ));
            }
            Class::Ignored if plan.strict => {
                return Err(CliError::new(
                    "switch.ignored",
                    format!(
                        "{}: not applied ({}; -d{PREFIX}Strict)",
                        switch.raw, decision.hint
                    ),
                ));
            }
            Class::Ignored => {
                if !ignored.contains(&switch.name) {
                    ignored.push(switch.name.clone());
                    plan.warnings
                        .push(format!("Warning: switch.ignored: {}", switch.raw));
                }
            }
            Class::Supported | Class::NoAction => {}
        }
        // Действует последнее значение названного ключа до первого входа, как у gs (ревью
        // диффа П2, п. 9; бриф П6а, п. 4).
        if let Some((name, value)) = decision.with
            && before
                .iter()
                .rev()
                .find_map(|i| match i {
                    Item::Switch(s) if s.name == name => Some(s),
                    _ => None,
                })
                .is_none_or(|s| s.value.text() != Some(value))
        {
            return Err(CliError::new(
                "switch.unsupported",
                format!("{}: {}", switch.raw, decision.hint),
            ));
        }
        if let Some(cond) = decision.cond {
            plan.checks.push(Check {
                cond,
                switch: switch.clone(),
                from: plan.inputs.len(),
            });
        }
        if input_key {
            input_keys(&mut keys, switch)?;
            if switch.name == "FirstPage" && switch.value.int().is_some_and(|n| n < 1) {
                plan.warnings.push(format!(
                    "Warning: pages.first: {}: page numbers start at 1; from page 1",
                    switch.raw
                ));
            }
        }
        match (switch.name.as_str(), &switch.value) {
            // Шаблон вывода и stdout у файла с перемоткой — на месте `-o` (Р10; ревью диффа
            // П1, п. 6).
            ("OutputFile", v) => {
                raw_output = v.text().map(str::to_owned);
                if kind != Kind::Null
                    && let Some(raw) = &raw_output
                {
                    output_of(raw, device, kind, safer)?;
                }
            }
            (name, v)
                if PROFILE_KEYS.contains(&name)
                    || (kind == Kind::Cmyk && COLOR_PROFILE_KEYS.contains(&name)) =>
            {
                if let Some(path) = v.text() {
                    plan.profiles
                        .push((switch.name.clone(), switch.raw.clone(), path.to_owned()));
                }
            }
            ("r", Value::Res(x, y)) if decision.class == Class::Supported => {
                if x == y && x.fract() == 0.0 {
                    plan.dpi = *x as u32;
                    plan.resolution = None;
                } else {
                    plan.resolution = Some([*x, *y]);
                }
            }
            _ if kind == Kind::Cmyk && plan.inputs.is_empty() => canvas.take(switch),
            _ => {}
        }
    }
    if kind == Kind::Cmyk {
        let axes = plan.resolution.unwrap_or([f64::from(plan.dpi); 2]);
        plan.media = canvas.media(axes);
    }
    if kind != Kind::Null {
        let raw = raw_output.ok_or_else(|| {
            CliError::new(
                "output.none",
                format!(
                    "device {} needs an output file: -o <file> or -sOutputFile=<file>",
                    device.name
                ),
            )
        })?;
        plan.output = Some(output_of(&raw, device, kind, safer)?);
    }
    // `pdfwrite` без входов — `pages.none` при исполнении (Р8).
    if plan.inputs.is_empty() && kind != Kind::Pdfwrite {
        plan.warnings
            .push("Warning: input.none: no input files".into());
    }
    Ok(plan)
}

/// Ключи холста по порядку строки (бриф S1-78 П2а, п. 5; постановление координатора по
/// `stop.md` — `docs/tasks/S1-78/review.md`; замер — `measurements.md`, «П2а, шаг 0»).
#[derive(Clone, Copy, Debug, Default)]
struct Canvas {
    /// `-dFIXEDMEDIA` или `-g` — любое значение.
    fixed: bool,
    /// `-dPDFFitPage`, `-dFitPage` — любое значение; старше `fixed`.
    fit: bool,
    /// Ключ размера есть: без закрепления — `Paper`.
    sized: bool,
    /// По оси: `-g` и `-dDEVICEWIDTH` (`-dDEVICEHEIGHT`) в пикселях — последний в строке.
    pixels: [Option<f64>; 2],
    /// По оси: `-dDEVICEWIDTHPOINTS` (`-dDEVICEHEIGHTPOINTS`) в pt — старше пикселей в любом
    /// порядке.
    points: [Option<f64>; 2],
    /// `-sPAPERSIZE`, последний; неизвестное имя — Letter (`switch.ignored`).
    paper: Option<[f64; 2]>,
}

/// Носитель gs по умолчанию — Letter (замер; FACTS, «CLI gs»).
const LETTER: [f64; 2] = [612.0, 792.0];

impl Canvas {
    fn take(&mut self, switch: &Switch) {
        let number = match &switch.value {
            Value::Int(n) => Some(*n as f64),
            Value::Real(r) => Some(*r),
            _ => None,
        };
        match (switch.name.as_str(), &switch.value) {
            ("g", Value::Size(w, h)) => {
                self.fixed = true;
                self.sized = true;
                self.pixels = [Some(f64::from(*w)), Some(f64::from(*h))];
            }
            ("FIXEDMEDIA", _) => self.fixed = true,
            ("PDFFitPage" | "FitPage", _) => self.fit = true,
            ("PAPERSIZE", v) => {
                self.sized = true;
                self.paper = v.text().and_then(super::paper::size);
            }
            (name @ ("DEVICEWIDTH" | "DEVICEHEIGHT"), _) => {
                self.sized = true;
                self.pixels[usize::from(name == "DEVICEHEIGHT")] = number;
            }
            (name @ ("DEVICEWIDTHPOINTS" | "DEVICEHEIGHTPOINTS"), _) => {
                self.sized = true;
                self.points[usize::from(name == "DEVICEHEIGHTPOINTS")] = number;
            }
            _ => {}
        }
    }

    /// Холст при разрешении `axes`: по оси POINTS, затем пиксели · 72 / r, затем
    /// `-sPAPERSIZE`, затем Letter.
    fn media(&self, axes: [f64; 2]) -> ifpdf_separate::Media {
        use ifpdf_separate::Media;
        let side = |i: usize| {
            self.points[i]
                .or(self.pixels[i].map(|p| p * 72.0 / axes[i]))
                .or(self.paper.map(|p| p[i]))
                .unwrap_or(LETTER[i])
        };
        let (width, height) = (side(0), side(1));
        if self.fit {
            Media::Fit { width, height }
        } else if self.fixed {
            Media::Fixed { width, height }
        } else if self.sized {
            Media::Paper { width, height }
        } else {
            Media::Page
        }
    }
}

/// Вывод по имени: шаблон (`output::parse`), stdout у устройства с перемоткой и `**` при
/// `-dSAFER` (`output::stars`; бриф П6б, п. 1 (в)).
fn output_of(raw: &str, device: &Device, kind: Kind, safer: bool) -> Result<Output, CliError> {
    let out = output::parse(raw)?;
    if let Output::File(t) = &out
        && safer
        && output::stars(t, kind == Kind::Pdfwrite)
    {
        return Err(CliError::new(
            "output.name",
            format!(
                "{raw}: two * in a row after the page number is replaced by *; gs refuses such a name with -dSAFER"
            ),
        ));
    }
    if out == Output::Stdout && device.seekable {
        return Err(CliError::new(
            "output.stdout",
            format!(
                "device {} writes a seekable file and cannot write to stdout",
                device.name
            ),
        ));
    }
    Ok(out)
}

/// Устройство (Р2, Р3): `-dNODISPLAY` сильнее `-sDEVICE` (`Use.html`; замер П1, табл. E);
/// из нескольких `-sDEVICE` до первого входа — последний (§1, §2 E); иначе `GS_DEVICE`.
/// Цветопроба — с `-d<PREFIX>Proof` до первого входа; после входа ключ её не включает, как
/// `-sDEVICE` (бриф П5а, Р1). Also whether the proof is on.
fn device(items: &[Item], gs_device: Option<&str>) -> Result<(&'static Device, bool), CliError> {
    let mut name = None;
    let mut null = false;
    let mut late = false;
    let mut proof = false;
    let mut before = true;
    for item in items {
        match item {
            Item::Input(_) => before = false,
            Item::Switch(s) if s.name == "DEVICE" => {
                if before {
                    name = s.value.text().map(str::to_owned);
                } else {
                    late = true;
                }
            }
            Item::Switch(s) if s.name == "NODISPLAY" && s.value == Value::Bool(true) && before => {
                null = true;
            }
            Item::Switch(s)
                if before
                    && s.name.strip_prefix(PREFIX) == Some("Proof")
                    && s.value == Value::Bool(true) =>
            {
                proof = true;
            }
            _ => {}
        }
    }
    let device = if null {
        devices::null()
    } else if let Some(name) = name.as_deref().or(gs_device) {
        devices::find(name)?
    } else {
        let note = if late {
            " (-sDEVICE after the first input is not applied)"
        } else {
            ""
        };
        return Err(CliError::new(
            "device.none",
            format!("no device given{note}; supported: {}", devices::supported()),
        ));
    };
    devices::ready(device)?;
    Ok((device, proof && device.proof))
}

/// Записать ключ входа. `FirstPage` меньше 1 — с первой страницы, `LastPage` меньше 1 —
/// страниц нет (`pages::select`): как gs, когда `FirstPage` стоит после `LastPage`
/// (`measurements.md`, посадка П1, табл. G; справка о номерах меньше 1 молчит).
fn input_keys(keys: &mut InputKeys, switch: &Switch) -> Result<(), CliError> {
    let bad = || {
        CliError::new(
            "switch.value",
            format!("{}: a page number is expected", switch.raw),
        )
    };
    let on = switch.value == Value::Bool(true);
    match switch.name.as_str() {
        "FirstPage" | "LastPage" => {
            let n = switch.value.int().ok_or_else(bad)?;
            if switch.name == "FirstPage" {
                keys.first = Some(n);
            } else {
                keys.last = Some(n);
            }
        }
        "PageList" => {
            keys.list = match &switch.value {
                Value::Int(n) => Some(n.to_string()),
                v => v.text().map(str::to_owned),
            }
        }
        "ShowAnnots" => keys.hide_annots = !on,
        "Printed" => keys.screen = !on,
        "PreserveAnnots" => keys.flatten_annots = !on,
        // Ключ входа ради позиции (Р6): значения у него нет.
        "ShowAcroForm" => {}
        "NoUserUnit" => keys.no_user_unit = on,
        "PDFSTOPONERROR" => keys.stop = true,
        name => {
            keys.boxes.retain(|b| b != name);
            if on {
                keys.boxes.push(name.to_owned());
            }
        }
    }
    Ok(())
}
