//! Клетка `research/23` §10 без растра: ресурсы случаев, прогон интерпретатора, каждое
//! рисование переводится в цвет одного пикселя (рисуемые плоскости — новое значение,
//! прочие — прежнее).
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::{
    Converter, Equivalent, Error, Ink, Notes, Op, Options, Painted, Planes, Profiles, intent_of,
    planes_status,
};
use ifpdf_content::{ColorSpace, Flow, Interpreter, Operator, Outcome, Paint, PaintKind, Sink};
use ifpdf_model::Name;

use super::{calc, file, open, sampled, stream};

pub const GREY: &[u8] = include_bytes!("../../profiles/sGrey-v4.icc");
pub const SRGB: &[u8] = include_bytes!("../../profiles/sRGB.icc");
pub const ISOCOATED: &[u8] = include_bytes!("../../profiles/ISOcoated_v2_bas.ICC");
pub const PSO: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"
));
pub const CGATS: &[u8] = include_bytes!("../fixtures/CGATS001Compat-v2-micro.icc");

/// Набор `gsref-foreign.txt`: умолчания, но `cmyk` — CGATS.
pub fn foreign() -> Arc<Profiles> {
    Arc::new(Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(CGATS),
        Arc::from(ISOCOATED),
    ))
}

/// Функция типа 2 с одним входом: C0, C1, N (пустое — без `/N`).
fn exponential(c0: &str, c1: &str, n: &str) -> Vec<u8> {
    format!("<</FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] {n}>>").into_bytes()
}

/// Отсчёты типа 0 «C = v, M = Y = K = 0».
fn cyan(values: &[u32]) -> Vec<u32> {
    values.iter().flat_map(|&v| [v, 0, 0, 0]).collect()
}

/// Ресурсы §10 (кроме `SNul`: байт 0 в имени — отказ `ifpdf-cos`, Вопрос 1) и объекты.
pub fn resources() -> (String, BTreeMap<u32, Vec<u8>>) {
    let mut objects = BTreeMap::new();
    let range4 = "0 1 0 1 0 1 0 1";
    objects.insert(10, exponential("0 0 0 0", "0 0 0 1", "/N 1"));
    objects.insert(11, exponential("0 0 0 0", "1 0 0 0", "/N 1"));
    objects.insert(12, calc("{ }", "0 1"));
    objects.insert(
        13,
        stream(
            &format!("/FunctionType 4 /Domain [0 1 0 1] /Range [{range4}]"),
            b"{ pop pop 0 0 0 1 }",
        ),
    );
    objects.insert(
        14,
        stream(
            &format!("/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1] /Range [{range4}]"),
            b"{ pop }",
        ),
    );
    objects.insert(15, stream("/N 3", SRGB));
    objects.insert(16, stream("/N 4", PSO));
    objects.insert(17, stream("/N 4", ISOCOATED));
    objects.insert(18, stream("/N 1", GREY));
    objects.insert(19, stream("/N 4 /Alternate /DeviceCMYK", &[b'x'; 104]));
    objects.insert(20, stream("/N 3 /Range [0 2 0 2 0 2]", SRGB));
    let t0l = cyan(&[0, 64, 128, 192, 255]);
    let t0lz = cyan(&[0, 255, 0, 255, 0, 200, 30]);
    objects.insert(21, sampled(&[5], 8, &t0l, 4, ""));
    objects.insert(22, sampled(&[7], 8, &t0lz, 4, ""));
    objects.insert(23, sampled(&[7], 8, &t0lz, 4, "/Order 3"));
    objects.insert(24, sampled(&[5], 8, &t0l, 4, "/Encode [4 0]"));
    objects.insert(25, sampled(&[5], 8, &t0l, 4, "/Encode [4 0] /Order 3"));
    objects.insert(26, sampled(&[5], 8, &t0l, 4, "/Decode [1 0 0 1 0 1 0 1]"));
    let short: Vec<u32> = t0l.iter().copied().take(8).collect();
    objects.insert(27, sampled(&[5], 8, &short, 4, ""));
    objects.insert(28, exponential("0.1 0 0 0", "0.9 0 0 0", "/N 2.2"));
    objects.insert(29, exponential("0.1 0 0 0", "0.9 0 0 0", ""));
    objects.insert(
        30,
        b"<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [31 0 R 32 0 R]>>"
            .to_vec(),
    );
    objects.insert(31, exponential("0 0 0 0", "0.2 0 0 0", "/N 1"));
    objects.insert(32, exponential("0.8 0 0 0", "1 0 0 0", "/N 1"));
    let wide = "-10 10 0 1 0 1 0 1";
    objects.insert(33, calc("{ 16777216 add 16777216 sub 0 0 0 }", wide));
    objects.insert(34, calc("{ 10 mul round 10 div 0 0 0 }", wide));
    objects.insert(35, calc("{ 3 mul abcdefgh 3 div 0 0 0 }", wide));
    objects.insert(36, calc("{ 0 div 0 0 0 }", wide));
    objects.insert(37, calc("{ 0.5 0.9 0.8 4 -1 roll 0 0 0 }", wide));
    // Сверх §10 (icc.rs): ICCBased с /N не по профилю, Lab с белой точкой D50.
    objects.insert(38, stream("/N 3", ISOCOATED));
    objects.insert(
        39,
        stream("/N 3 /Filter /FlateDecode", b"not a deflate stream"),
    );
    objects.insert(
        40,
        b"<</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [0 0 0] /N 1>>".to_vec(),
    );
    // Эквиваленты (З1, З2 брифа S1-16).
    objects.insert(
        41,
        exponential("0 0 0 0", "0.123 0.456 0.789 0.333", "/N 1"),
    );
    objects.insert(42, exponential("0 0 0", "1 0 0", "/N 1"));
    objects.insert(
        43,
        stream(
            &format!("/FunctionType 4 /Domain [0 1 0 1] /Range [{range4}]"),
            b"{ 0.6 mul exch 0.3 mul exch 0 0 }",
        ),
    );
    objects.insert(44, exponential("0 0 0 0", "0 0 0.9 0", "/N 1"));
    // Запасное DeviceGray эквивалента (промежуточное ревью диффа S1-15, п. 3).
    objects.insert(45, exponential("1", "0.5", "/N 1"));
    objects.insert(46, exponential("1", "0", "/N 1"));

    let ic: String = (0..=255u32)
        .map(|i| format!("{i:02x}{:02x}0000", 255 - i))
        .collect();
    let ig: String = (0..=255u32).map(|i| format!("{i:02x}")).collect();
    let white = "/WhitePoint [0.9505 1 1.089]";
    let separation =
        |name: &str, function: u32| format!("[/Separation /{name} /DeviceCMYK {function} 0 R]");
    let device_n = |names: &str| format!("[/DeviceN [{names}] /DeviceCMYK 13 0 R]");
    let tint = |function: u32| format!("[/Separation /Non /DeviceCMYK {function} 0 R]");
    let spaces = [
        ("SA", separation("SpotA", 10)),
        ("SB", separation("SpotB", 10)),
        ("SC", separation("Cyan", 10)),
        ("Scy", separation("cyan", 10)),
        ("SAll", separation("All", 10)),
        ("SNone", separation("None", 10)),
        ("SE", "[/Separation / /DeviceCMYK 10 0 R]".to_string()),
        ("XN", separation("No", 11)),
        ("XG", "[/Separation /N /DeviceGray 12 0 R]".to_string()),
        ("NAB", device_n("/SpotA /SpotB")),
        ("NAA", device_n("/SpotA /SpotA")),
        ("NCM", device_n("/Cyan /Magenta")),
        ("NNo", device_n("/None /SpotB")),
        ("NNN", device_n("/No /Non")),
        ("NMB", device_n("/Magenta /SpotB")),
        ("NAZ", device_n("/All /SpotZ")),
        ("EqC", "[/Separation /EqC /DeviceCMYK 41 0 R]".to_string()),
        ("EqR", "[/Separation /EqR /DeviceRGB 42 0 R]".to_string()),
        ("EqN", "[/DeviceN [/DX /DY] /DeviceCMYK 43 0 R]".to_string()),
        ("EqX", "[/Separation /DX /DeviceCMYK 44 0 R]".to_string()),
        ("EqT", "[/Separation /EqT /DeviceCMYK 36 0 R]".to_string()),
        ("EqG", "[/Separation /EqG /DeviceGray 45 0 R]".to_string()),
        ("EqZ", "[/Separation /EqZ /DeviceGray 46 0 R]".to_string()),
        (
            "EqK",
            "[/DeviceN [/DX /DY] /DeviceCMYK 43 0 R \
             << /Colorants << /DX [/Separation /DX /DeviceCMYK 44 0 R] >> >>]"
                .to_string(),
        ),
        ("IC", format!("[/Indexed /DeviceCMYK 255 <{ic}>]")),
        ("IG", format!("[/Indexed /DeviceGray 255 <{ig}>]")),
        (
            "IO",
            "[/Indexed /DeviceCMYK 4 <00ff0000ff000000800080000000008000000000>]".to_string(),
        ),
        ("L", format!("[/Lab << {white} >>]")),
        (
            "L50",
            "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]".to_string(),
        ),
        (
            "CR",
            format!(
                "[/CalRGB << {white} /Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 0.3576 \
                 0.7152 0.1192 0.1805 0.0722 0.9505] >>]"
            ),
        ),
        ("CG", format!("[/CalGray << {white} /Gamma 2.2 >>]")),
        ("ISR", "[/ICCBased 15 0 R]".to_string()),
        ("IPU", "[/ICCBased 16 0 R]".to_string()),
        ("IIC", "[/ICCBased 17 0 R]".to_string()),
        ("ISG", "[/ICCBased 18 0 R]".to_string()),
        ("IBA", "[/ICCBased 19 0 R]".to_string()),
        ("IRg", "[/ICCBased 20 0 R]".to_string()),
        ("INw", "[/ICCBased 38 0 R]".to_string()),
        ("IZf", "[/ICCBased 39 0 R]".to_string()),
        (
            "Lr",
            "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-50 50 -60 60] >>]".to_string(),
        ),
        (
            "Lw",
            "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-200 200 -200 200] >>]".to_string(),
        ),
        (
            "ILd",
            "[/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] >>] 2 <000000 80c040 ff20e0>]"
                .to_string(),
        ),
        (
            "ILf",
            "[/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] 2 \
             <000000 80c040 ff20e0>]"
                .to_string(),
        ),
        (
            "XL",
            "[/Separation /Non [/Lab << /WhitePoint [0.9642 1 0.8249] >>] 40 0 R]".to_string(),
        ),
        ("FT0L", tint(21)),
        ("FT0LZ", tint(22)),
        ("FT0C", tint(23)),
        ("FT0E", tint(24)),
        ("FT0E3", tint(25)),
        ("FT0D", tint(26)),
        ("FT0S", tint(27)),
        ("FT2", tint(28)),
        ("FT2n", tint(29)),
        ("FT3", tint(30)),
        ("FT4F", tint(33)),
        ("FT4R", tint(34)),
        ("FT4U", tint(35)),
        ("FT4Z", tint(36)),
        ("FT4X", tint(37)),
        (
            "BO",
            "[/DeviceN [/Cyan /Magenta /Yellow /Black /SpotA] /DeviceCMYK 14 0 R]".to_string(),
        ),
    ];
    let spaces: String = spaces
        .iter()
        .map(|(key, value)| format!("/{key} {value} "))
        .collect();
    let states = "/OP1 << /OP true /OPM 1 >> /OP0 << /OP true /OPM 0 >> \
                  /OPf << /OP true /op false /OPM 1 >> /opt << /OP false /op true /OPM 1 >> \
                  /OPM2 << /OP true /OPM 2 >> /RP << /RI /Perceptual >> \
                  /RA << /RI /AbsoluteColorimetric >>";
    (
        format!("<< /ColorSpace << {spaces}>> /ExtGState << {states} >> >>"),
        objects,
    )
}

/// Основа O (§10): DeviceN [C M Y K SpotA] 1 0,4 0 0 1 — C 255, M 102, SpotA 255.
pub const BASE: &str = "/BO cs 1 0.4 0 0 1 scn 0 0 1 1 re f ";

/// Итог клетки.
#[derive(Debug)]
pub struct Cell {
    pub pixel: Vec<u16>,
    pub planes: Planes,
    /// Исход и значения каждого рисования по порядку.
    pub painted: Vec<Painted>,
    pub inks: Vec<Ink>,
    /// `Converter::direct` пространства каждого рисования.
    pub direct: Vec<bool>,
    /// Пространство цвета каждого рисования.
    pub spaces: Vec<Arc<ColorSpace>>,
    /// Расхождения `convert` с `paint` без флага оверпринта (должно быть пусто).
    pub mismatches: Vec<String>,
    pub notes: Notes,
    pub outcome: Outcome,
    /// Работа перевода цвета после прохода (счёт видов S1-50 — по событию: рисование и
    /// эквивалент).
    pub spent: ifpdf_color::Spent,
}

impl Cell {
    /// cv пластины по имени: C, M, Y, K, зарегистрированная плашка; иначе — свободное
    /// место (общий буфер, если он есть, иначе 0).
    pub fn plate(&self, name: &str) -> u16 {
        plate(&self.planes, &self.pixel, name)
    }

    /// cv пластины `name` в значениях рисования `index` (без маски).
    pub fn value(&self, index: usize, name: &str) -> u16 {
        plate(&self.planes, &self.inks[index].values, name)
    }

    /// Коды записей перевода цвета: предупреждения, починки, неготовые.
    pub fn codes(&self) -> Vec<&'static str> {
        let mut codes: Vec<_> = self
            .notes
            .warnings
            .iter()
            .chain(&self.notes.repairs)
            .chain(&self.notes.skipped)
            .map(|warning| warning.code)
            .collect();
        codes.sort_unstable();
        codes.dedup();
        codes
    }
}

fn plate(planes: &Planes, values: &[u16], name: &str) -> u16 {
    let plane = match name {
        "C" => Some(0),
        "M" => Some(1),
        "Y" => Some(2),
        "K" => Some(3),
        _ => planes
            .spot(&Name::new(name.as_bytes()))
            .or_else(|| planes.shared().then(|| planes.named())),
    };
    plane.map_or(0, |plane| values[plane])
}

struct Recorder<'c, 'd> {
    converter: &'c mut Converter<'d>,
    ink: Ink,
    pixel: Vec<u16>,
    painted: Vec<Painted>,
    inks: Vec<Ink>,
    direct: Vec<bool>,
    spaces: Vec<Arc<ColorSpace>>,
    mismatches: Vec<String>,
    error: Option<Error>,
}

impl Recorder<'_, '_> {
    fn apply(
        &mut self,
        color: &ifpdf_content::Color<'_>,
        state: &ifpdf_content::GState<'_>,
        op: Op,
    ) {
        if self.error.is_some() {
            return;
        }
        let painted = match self.converter.paint(color, state, op, &mut self.ink) {
            Ok(painted) => painted,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        if painted == Painted::Ink {
            for (plane, slot) in self.pixel.iter_mut().enumerate() {
                if self.ink.is_drawn(plane) {
                    *slot = self.ink.values[plane];
                }
            }
        }
        self.painted.push(painted);
        self.inks.push(self.ink.clone());
        self.direct.push(self.converter.direct(&color.space));
        self.spaces.push(color.space.clone());
        let flag = match op {
            Op::Fill => state.overprint.fill,
            Op::Stroke => state.overprint.stroke,
        };
        if !flag {
            let components: Vec<f32> = color.components.iter().map(|&c| c as f32).collect();
            let mut values = vec![0; self.ink.values.len()];
            match self.converter.convert(
                &color.space,
                &components,
                intent_of(&state.intent),
                &mut values,
            ) {
                Ok(converted) if converted != painted => self
                    .mismatches
                    .push(format!("convert {converted:?}, paint {painted:?}")),
                Ok(_) if painted == Painted::Ink && values != self.ink.values => self
                    .mismatches
                    .push(format!("convert {values:?}, paint {:?}", self.ink.values)),
                Ok(_) => {}
                Err(error) => self.error = Some(error),
            }
        }
    }
}

impl Sink for Recorder<'_, '_> {
    /// `cs`, `CS` — регистрация для связи серого страницы, как у устройства рендера.
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let space = match op.name {
            b"cs" => &op.state.fill.space,
            b"CS" => &op.state.stroke.space,
            _ => return Flow::Continue,
        };
        if let Err(error) = self.converter.register(space, intent_of(&op.state.intent)) {
            self.error = Some(error);
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        // Рисование — событие цвета, как у устройства рендера (бриф S1-50, «Счёт — по
        // событию цвета»).
        self.converter.event();
        if let PaintKind::Path { fill, stroke, .. } = paint.kind {
            if fill.is_some() {
                self.apply(&paint.state.fill, paint.state, Op::Fill);
            }
            if stroke {
                self.apply(&paint.state.stroke, paint.state, Op::Stroke);
            }
        }
        Flow::Continue
    }
}

/// Файл с ресурсами §10 и содержимым `content`.
pub fn bytes(content: &str) -> Vec<u8> {
    let (resources, objects) = resources();
    file(content.as_bytes(), &resources, &objects)
}

/// Имена (а) S1-50 Ц5а (пустое, `N`, `No`, `Non`): в ресурсах §10 и в тестах на них они —
/// средство пути запасного (`/SE`, `/XN`, `/XG`, `/NNN`, `/FT*`, `/XL`). По стандарту это
/// краски со своей пластиной, у gs — запасное; поэтому обвязка ведёт их краской, которой
/// нет на устройстве (`unavailable` через [`ifpdf_color::planes_status`], S1-43 Р10, §8.6.6.4):
/// числа строк прежние. Где имя — предмет строки (N05, P01), — [`cell_own`].
pub const MEANS: [&[u8]; 4] = [b"", b"N", b"No", b"Non"];

/// Клетка: содержимое `content` на ресурсах §10.
pub fn cell(content: &str, options: &Options) -> Result<Cell, Error> {
    cell_of(bytes(content), options)
}

/// Клетка, где имена (а) — краски со своей пластиной (без [`MEANS`] в `unavailable`).
pub fn cell_own(content: &str, options: &Options) -> Result<Cell, Error> {
    Ok(cell_then(bytes(content), options, &[], |_| Ok(()))?.0)
}

/// Работа перевода цвета первой страницы файла `bytes` после прохода.
pub fn spent_of(bytes: Vec<u8>, options: &Options) -> Result<ifpdf_color::Spent, Error> {
    Ok(cell_then(bytes, options, &MEANS, |converter| Ok(converter.spent()))?.1)
}

/// Клетка: первая страница файла `bytes`.
pub fn cell_of(bytes: Vec<u8>, options: &Options) -> Result<Cell, Error> {
    Ok(cell_then(bytes, options, &MEANS, |_| Ok(()))?.0)
}

/// Эквиваленты CMYK плоскостей клетки (Р5) по именам: `C`, `M`, `Y`, `K`, плашка или
/// `free` — первое свободное место. Плашки нет — паника.
pub fn equivalents(
    content: &str,
    options: &Options,
    names: &[&str],
) -> Result<(Cell, Vec<Equivalent>), Error> {
    cell_then(bytes(content), options, &MEANS, |converter| {
        names
            .iter()
            .map(|&name| {
                let planes = converter.planes();
                let plane = match name {
                    "C" => 0,
                    "M" => 1,
                    "Y" => 2,
                    "K" => 3,
                    "free" => planes.named(),
                    spot => planes
                        .spot(&Name::new(spot.as_bytes()))
                        .unwrap_or_else(|| panic!("нет плашки {spot}")),
                };
                converter.equivalent_cmyk(plane)
            })
            .collect()
    })
}

/// Клетка и действие с переводом цвета до `finish`; краски `unavailable` — не на
/// устройстве.
fn cell_then<T>(
    bytes: Vec<u8>,
    options: &Options,
    unavailable: &[&[u8]],
    then: impl FnOnce(&mut Converter<'_>) -> Result<T, Error>,
) -> Result<(Cell, T), Error> {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница");
    let inks = interpreter.inks(&page).expect("краски");
    let unavailable: Vec<Vec<u8>> = unavailable.iter().map(|name| name.to_vec()).collect();
    let planes = planes_status(&inks.inks, &options.limits, &unavailable)?;
    let mut converter = Converter::new(&doc, &planes, options)?;
    let mut recorder = Recorder {
        ink: Ink::new(&planes),
        pixel: vec![0; planes.count()],
        converter: &mut converter,
        painted: Vec::new(),
        inks: Vec::new(),
        direct: Vec::new(),
        spaces: Vec::new(),
        mismatches: Vec::new(),
        error: None,
    };
    let outcome = interpreter.run(&page, &mut recorder).expect("прогон");
    if let Some(error) = recorder.error {
        return Err(error);
    }
    let Recorder {
        pixel,
        painted,
        inks,
        direct,
        spaces,
        mismatches,
        ..
    } = recorder;
    let value = then(&mut converter)?;
    let spent = converter.spent();
    Ok((
        Cell {
            pixel,
            planes,
            painted,
            inks,
            direct,
            spaces,
            mismatches,
            notes: converter.finish(),
            outcome,
            spent,
        },
        value,
    ))
}

/// Параметры: профили, «черновик», чтение. Ячейки сверяются с gs, поэтому
/// компенсация чёрной точки — явно включена, как у gs (S1-50, посадка 1, (б)):
/// смена умолчания `bpc` ожиданий не трогает.
/// Те же параметры с правилом gs вида Ц1 (`gray_curve`, бриф S1-50, посадка 1): кривая K
/// по намерению, связь «первого события», ICCBased с байтами `gray` как DeviceGray.
pub fn gray_curve(options: Options) -> Options {
    Options {
        color_gs: options.color_gs.with(ifpdf_color::ColorKind::Gray),
        ..options
    }
}

pub fn options(profiles: Arc<Profiles>, draft: bool, reading: ifpdf_color::Reading) -> Options {
    Options {
        profiles,
        draft,
        reading,
        bpc: true,
        ..Options::default()
    }
}
