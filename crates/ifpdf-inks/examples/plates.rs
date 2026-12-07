//! Пластины своего рендера для сверок корпуса S1-43 (Б1, Б2; бриф Р6): все страницы
//! файла как `separate` (72 dpi, 8 бит, печатные аннотации) в «черновике»; на пластину —
//! SHA-256 отсчётов. Имена — шестнадцатеричной записью байтов (имён красок в выводе нет).
//!
//! `cargo run --release -p ifpdf-inks --example plates -- <pdf>` (ключи эталонов рендера
//! `--removed` и `--alias` сняты с самими эталонами — бриф S1-51, «У», «Д1»).
//!
//! Выход — JSON-строки: `{"page": n, "plate": "<hex>", "sha256": "…"}` на пластину,
//! `{"page": n, "skipped": k}` — неготовое, пропущенное «черновиком», `{"page": n,
//! "error": "<код>"}` — отказ страницы.
//!
//! `plates --compare <вход> <выход>` (Г1, Г2; бриф S1-43, «Проверки» Г): выход против
//! входа, где плашки, которых нет на пластинах выхода, рисуются как на устройстве без них
//! (`Options::unavailable`). На страницу — `{"page": n, "worst": d, "over1": k, "over13": m,
//! "keep": b, "missing": p}`: наибольшая разница отсчётов, точек больше 1 и больше 13 (порог
//! «плавный цвет»), из них точек, где эталон 0, а выход нет (фон, сохранённый наложением,
//! ответ (Б)), пластин только у одной стороны; `rest` — наибольшая разница там, где эталон не 0.
//! Класс «фон (Б)» доказывается (ревью диффа посадки 2, Б-Ж4; ч. 4, решение 1): точка `keep`
//! объяснена, если выход ±1 равен (а) обычному рендеру входа на той же пластине
//! (`keep_plain`) или (б) значению перевода переведённой краски с ненулевой пластиной в
//! этой точке — функция оттенка через запасное от отсчётов пластин её пространства
//! (`keep_spot`); необъяснённые — `keep_bad` (`keep_worst` — наибольшая разница с обычным
//! рендером), на странице со смешивающей прозрачностью — `keep_mixed` («не проверено»);
//! `sources` — пространств входа с переведёнными красками, `transparency` — признак;
//! `rest_flat` и `rest_smooth` — `rest` вне и внутри «плавного» (маска рендера: шейдинги типов
//! 1, 4–7 и `/Interpolate`; шейдинг типа 2–3 на странице — `axial`, вся страница плавная);
//! `skipped` — пропуски «черновика» выхода, входа и эталона (не нули — страница не проверена).
//! С `PLATES_DETAIL=<папка>` — ещё строка на пластину с расхождением (процессные — по имени,
//! прочие — `plateN`; `frame` — рамка точек `rest` > 1) и PGM `got`/`want`/`plain` в папку.
//!
//! `plates --explain <вход> <папка>` (gs-сверка Г1, ч. 4, решение 1): (б) для точек `keep`
//! пластин gs, не объяснённых обычным рендером входа. В папке на страницу n — `pn.json`
//! (`{"translated": [<hex>…], "plates": [<hex>…], "points": [[<hex>, at, ink]…]}`) и пластины
//! обычного рендера `pn_<hex>.raw` (краска, 0 — нет); выход — `{"page": n, "spot": k,
//! "mixed": m, "bad": b}`.
//!
//! `plates --raw <вход> <выход>` (Б3): `{"objects": n, "raw_same": k}` — объектов выхода
//! и тех, чьи сырые байты значения (и данные потока) равны байтам того же номера во входе;
//! `changed` — номера правленых, `added` — число новых (S1-44, Б2).
use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_color::{Converter, Intent, Painted};
use ifpdf_content::{ColorSpace, Feature, Flow, Interpreter, Paint, PaintKind, Sink};
use ifpdf_cos::Entry;
use ifpdf_model::{Body, Bytes, Document, Limits, Name, ObjId};
use ifpdf_render::{Options, Samples, render};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Сырые байты значений по номеру: `File::raw_value`, у потоков — и данные.
fn raws(path: &str) -> Option<std::collections::BTreeMap<u32, Vec<u8>>> {
    let bytes = std::fs::read(path).ok()?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).ok()?;
    let file = doc.store().file()?;
    let mut out = std::collections::BTreeMap::new();
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let mut raw = match file.raw_value(id) {
            Ok(Some(raw)) => raw.to_vec(),
            _ => Vec::new(),
        };
        if let Ok(Some(parsed)) = doc.get(id)
            && let Body::Stream(stream) = &parsed.body
        {
            raw.extend_from_slice(stream.data.as_ref());
        }
        out.insert(number, raw);
    }
    Some(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, input, output] = args.as_slice()
        && flag == "--raw"
    {
        let (Some(before), Some(after)) = (raws(input), raws(output)) else {
            println!("{{\"error\": \"open\"}}");
            return ExitCode::SUCCESS;
        };
        let same = after
            .iter()
            .filter(|(number, raw)| before.get(number) == Some(raw))
            .count();
        // S1-44 Б2: номера правленых (есть во входе, байты другие) и число новых.
        let changed: Vec<String> = after
            .iter()
            .filter(|(number, raw)| before.get(number).is_some_and(|old| old != *raw))
            .map(|(number, _)| number.to_string())
            .collect();
        let added = after
            .keys()
            .filter(|number| !before.contains_key(number))
            .count();
        println!(
            "{{\"objects\": {}, \"raw_same\": {same}, \"changed\": [{}], \"added\": {added}}}",
            after.len(),
            changed.join(", ")
        );
        return ExitCode::SUCCESS;
    }
    if let [flag, input, output] = args.as_slice()
        && flag == "--compare"
    {
        compare(input, output);
        return ExitCode::SUCCESS;
    }
    if let [flag, input, dir] = args.as_slice()
        && flag == "--dump"
    {
        dump(input, dir);
        return ExitCode::SUCCESS;
    }
    if let [flag, input, dir] = args.as_slice()
        && flag == "--explain"
    {
        explain_points(input, dir);
        return ExitCode::SUCCESS;
    }
    let Some(path) = args.first() else {
        eprintln!("plates <pdf>");
        return ExitCode::from(2);
    };
    if args.len() > 1 {
        eprintln!("plates <pdf>: лишние аргументы");
        return ExitCode::from(2);
    }
    let mut options = Options::new(72);
    options.draft = true;
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let doc = match Document::open(Bytes::from(bytes), &Limits::default()) {
        Ok(doc) => doc,
        Err(error) => {
            println!("{{\"error\": \"{}\"}}", error.code());
            return ExitCode::SUCCESS;
        }
    };
    for number in 1..=doc.page_count() {
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            Some(Err(error)) => {
                println!("{{\"page\": {number}, \"error\": \"{}\"}}", error.code());
                continue;
            }
            None => continue,
        };
        match render(&doc, &page, &options) {
            Ok(rendered) => {
                if !rendered.skipped.is_empty() {
                    println!(
                        "{{\"page\": {number}, \"skipped\": {}}}",
                        rendered.skipped.len()
                    );
                }
                for plane in &rendered.plates.planes {
                    let mut hasher = Sha256::new();
                    match &plane.samples {
                        Samples::U8(data) => hasher.update(data),
                        Samples::U16(data) => {
                            for value in data {
                                hasher.update(value.to_be_bytes());
                            }
                        }
                    }
                    println!(
                        "{{\"page\": {number}, \"plate\": \"{}\", \"sha256\": \"{}\"}}",
                        hex(plane.name.as_bytes()),
                        hex(&hasher.finalize())
                    );
                }
            }
            Err(error) => println!("{{\"page\": {number}, \"error\": \"{}\"}}", error.code()),
        }
    }
    ExitCode::SUCCESS
}

/// `plates --dump <pdf> <папка>` (ревью диффа посадки 2, ч. 6: цены (А) и (Б)): пластины
/// обычного рендера всех страниц — PGM `p<n>_<hex>.pgm` (краска, 0 — нет).
fn dump(path: &str, dir: &str) {
    let Some(doc) = open_doc(path) else {
        println!("{{\"error\": \"open\"}}");
        return;
    };
    let mut options = Options::new(72);
    options.draft = true;
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let Ok(rendered) = render(&doc, &page, &options) else {
            println!("{{\"page\": {number}, \"error\": \"render\"}}");
            continue;
        };
        println!(
            "{{\"page\": {number}, \"skipped\": {}}}",
            rendered.skipped.len()
        );
        for plane in &rendered.plates.planes {
            let mut bytes = format!(
                "P5\n{} {}\n255\n",
                rendered.plates.width, rendered.plates.height
            )
            .into_bytes();
            bytes.extend_from_slice(&bytes_of(&plane.samples));
            let file = format!("{dir}/p{number}_{}.pgm", hex(plane.name.as_bytes()));
            if std::fs::write(&file, bytes).is_err() {
                println!("{{\"page\": {number}, \"error\": \"write\"}}");
            }
        }
    }
}

fn open_doc(path: &str) -> Option<Document> {
    let bytes = std::fs::read(path).ok()?;
    Document::open(Bytes::from(bytes), &Limits::default()).ok()
}

fn bytes_of(samples: &Samples) -> Vec<u8> {
    match samples {
        Samples::U8(data) => data.clone(),
        Samples::U16(data) => data.iter().map(|v| (v >> 8) as u8).collect(),
    }
}

/// Шейдинг типа 2 или 3 достижим со страницы (ресурсы и виды аннотаций, через формы,
/// узоры, `ExtGState`): у таких точек маски «плавного цвета» нет (рендер ведёт её только
/// для типов 1, 4–7 и `/Interpolate`), поэтому их порог — на страницу (ревью диффа посадки
/// 2, Б-Ж4). Обход — без `/Parent` и `/P`; общий узел — один раз.
fn reaches_axial(doc: &Document, page: &ifpdf_model::Page<'_>) -> bool {
    use ifpdf_model::Object;
    let mut seen = std::collections::BTreeSet::new();
    let mut stack: Vec<Object> = vec![Object::Dict(page.resources().dict().clone())];
    if let Some(annots) = page.dict().get(b"Annots") {
        stack.push(annots.clone());
    }
    while let Some(object) = stack.pop() {
        let dict = match object {
            Object::Ref(id) => {
                if !seen.insert(id) {
                    continue;
                }
                match doc.get(id) {
                    Ok(Some(parsed)) => match &parsed.body {
                        Body::Object(object) => {
                            stack.push(object.clone());
                            continue;
                        }
                        Body::Stream(stream) => stream.dict.clone(),
                    },
                    _ => continue,
                }
            }
            Object::Array(items) => {
                stack.extend(items);
                continue;
            }
            Object::Dict(dict) => dict,
            _ => continue,
        };
        if matches!(dict.get(b"ShadingType"), Some(Object::Int(2 | 3))) {
            return true;
        }
        for (key, value) in dict.iter() {
            if !matches!(key.as_bytes(), b"Parent" | b"P") {
                stack.push(value.clone());
            }
        }
    }
    false
}

/// Пластины одной стороны сверки: имя и отсчёты (8 бит, 0 — нет краски), ширина строки.
struct Side {
    width: usize,
    planes: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Side {
    fn of(rendered: &ifpdf_render::Rendered) -> Side {
        Side {
            width: rendered.plates.width as usize,
            planes: rendered
                .plates
                .planes
                .iter()
                .map(|p| (p.name.as_bytes().to_vec(), bytes_of(&p.samples)))
                .collect(),
        }
    }

    fn plate(&self, name: &[u8]) -> Option<&[u8]> {
        self.planes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, data)| data.as_slice())
    }
}

/// Процессная пластина: плоскость перевода цвета 0–3.
fn process_index(name: &[u8]) -> Option<usize> {
    [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black"]
        .iter()
        .position(|p| *p == name)
}

/// Пространство страницы входа с переведёнными красками: краски по порядку компонент,
/// какие из них переведены, намерение рисования.
struct Source {
    space: Arc<ColorSpace>,
    intent: Intent,
    names: Vec<Vec<u8>>,
    translated: Vec<bool>,
}

/// Сборщик [`Source`] прогона страницы входа: заливки и обводки путей и текста,
/// изображения (маска — цветом заливки), шейдинги, узоры-шейдинги; у Indexed и узора —
/// база. Повтор — один раз.
struct Spaces<'u> {
    translated: &'u [Vec<u8>],
    sources: Vec<Source>,
    /// Виденные `Arc` по намерению; держатся, чтобы адрес не занял другой объект.
    seen: HashMap<(usize, Intent), Arc<ColorSpace>>,
}

impl Spaces<'_> {
    fn add(&mut self, space: &Arc<ColorSpace>, intent: Intent) {
        let key = (Arc::as_ptr(space) as usize, intent);
        if self.seen.contains_key(&key) {
            return;
        }
        self.seen.insert(key, Arc::clone(space));
        self.leaf(space, intent, 0);
    }

    fn leaf(&mut self, space: &ColorSpace, intent: Intent, depth: usize) {
        if depth > 8 {
            return;
        }
        let names: Vec<Vec<u8>> = match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                return self.leaf(base, intent, depth + 1);
            }
            ColorSpace::Separation { name, .. } => vec![name.as_bytes().to_vec()],
            ColorSpace::DeviceN { names, .. } => {
                names.iter().map(|n| n.as_bytes().to_vec()).collect()
            }
            _ => return,
        };
        let translated: Vec<bool> = names.iter().map(|n| self.translated.contains(n)).collect();
        if !translated.contains(&true)
            || self
                .sources
                .iter()
                .any(|s| s.intent == intent && s.space.same(space))
        {
            return;
        }
        self.sources.push(Source {
            space: Arc::new(space.clone()),
            intent,
            names,
            translated,
        });
    }
}

impl Sink for Spaces<'_> {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        let intent = ifpdf_color::intent_of(&state.intent);
        let mut colors = Vec::new();
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some() {
                    colors.push(&state.fill);
                }
                if *stroke {
                    colors.push(&state.stroke);
                }
            }
            PaintKind::Text { .. } => colors.extend([&state.fill, &state.stroke]),
            PaintKind::Image(image) => match &image.space {
                Some(space) => self.add(space, intent),
                None => colors.push(&state.fill),
            },
            PaintKind::Shading { space, .. } => self.leaf(space, intent, 0),
        }
        for color in colors {
            self.add(&color.space, intent);
            if let Some((space, _)) = color.pattern.as_ref().and_then(|p| p.shading.as_ref()) {
                self.add(space, intent);
            }
        }
        Flow::Continue
    }
}

/// Второй эталон точек `keep` (ревью диффа посадки 2, ч. 4, решение 1): значения
/// переводов переведённых красок страницы входа — функция оттенка через запасное, как у
/// эталона `unavailable` (тот же перевод цвета, `ifpdf_color::Converter`), от отсчётов
/// пластин их красок в обычном рендере входа.
struct Explain<'d> {
    converter: Option<Converter<'d>>,
    sources: Vec<Source>,
    /// Пластина обычного рендера каждой краски источника (индекс в [`Side`]); нет — 0.
    inputs: Vec<Vec<Option<usize>>>,
    memo: HashMap<(usize, Vec<u8>), Option<Vec<u16>>>,
    /// На странице входа есть смешивающая прозрачность (`ca`/`CA` < 1, режим смешения,
    /// мягкие маски).
    transparency: bool,
    /// Сколько необъяснённых точек ещё разобрать в stderr (`PLATES_EXPLAIN`).
    debug: usize,
}

impl<'d> Explain<'d> {
    fn new(
        doc: &'d Document,
        page: &ifpdf_model::Page<'d>,
        options: &Options,
        translated: &[Vec<u8>],
    ) -> Result<Explain<'d>, &'static str> {
        let interpreter = Interpreter::new(
            doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                ..ifpdf_content::Options::default()
            },
        )
        .map_err(|_| "explain")?
        .value;
        let mut sink = Spaces {
            translated,
            sources: Vec::new(),
            seen: HashMap::new(),
        };
        let outcome = interpreter.census(page, &mut sink).map_err(|_| "explain")?;
        let transparency = outcome.features.iter().any(|f| {
            matches!(
                f,
                Feature::ConstantAlpha
                    | Feature::BlendMode
                    | Feature::SoftMaskAlpha
                    | Feature::SoftMaskLuminosity
                    | Feature::ImageSoftMask
            )
        });
        let converter = match sink.sources.is_empty() {
            true => None,
            false => {
                let limits = ifpdf_color::Limits::default();
                let planes = ifpdf_color::planes_device(&outcome.inks, &limits, translated)
                    .map_err(|_| "explain")?;
                let color = ifpdf_color::Options {
                    draft: true,
                    ..ifpdf_color::Options::default()
                };
                let mut converter = Converter::new(doc, &planes, &color).map_err(|_| "explain")?;
                for source in &sink.sources {
                    converter
                        .register(&source.space, source.intent)
                        .map_err(|_| "explain")?;
                }
                Some(converter)
            }
        };
        Ok(Explain {
            converter,
            sources: sink.sources,
            inputs: Vec::new(),
            memo: HashMap::new(),
            transparency,
            debug: std::env::var("PLATES_EXPLAIN")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        })
    }

    /// Пластины обычного рендера входа по красками источников.
    fn bind(&mut self, plain: &Side) {
        self.inputs = self
            .sources
            .iter()
            .map(|s| {
                s.names
                    .iter()
                    .map(|n| plain.planes.iter().position(|(m, _)| m == n))
                    .collect()
            })
            .collect();
    }

    /// (б): значения переводов на пластине `plate` в точке `at` — у каждого источника, где
    /// пластина хоть одной переведённой краски не 0: компоненты — отсчёты пластин всех его
    /// красок (DeviceN — вектор).
    /// Разбор необъяснённой точки (`PLATES_EXPLAIN=<n>` — первые n точек страницы):
    /// пластина выхода по индексу, выход, обычный рендер; у каждого источника — род
    /// пространства, переведённые компоненты и отсчёты пластин его красок (имён нет).
    fn describe(
        &self,
        plain: &Side,
        at: usize,
        plate: usize,
        got: u8,
        base: Option<u8>,
        values: &[u8],
    ) {
        let width = plain.width.max(1);
        let sources: Vec<String> = self
            .sources
            .iter()
            .zip(&self.inputs)
            .map(|(s, inputs)| {
                let family = match &*s.space {
                    ColorSpace::Separation { .. } => "sep",
                    ColorSpace::DeviceN { nchannel: true, .. } => "nch",
                    _ => "devn",
                };
                let parts: Vec<String> = s
                    .names
                    .iter()
                    .zip(&s.translated)
                    .zip(inputs)
                    .map(|((name, t), i)| {
                        let kind = match (process_index(name), t) {
                            (Some(k), _) => ["C", "M", "Y", "K"][k].to_string(),
                            (None, true) => "t".to_string(),
                            (None, false) => "s".to_string(),
                        };
                        let v = i.and_then(|i| plain.planes[i].1.get(at).copied());
                        format!("{kind}={v:?}")
                    })
                    .collect();
                format!("{family}[{}]", parts.join(" "))
            })
            .collect();
        eprintln!(
            "необъяснённая: пластина {plate}, точка ({}, {}), выход {got}, обычный {base:?}, (б) {values:?}; {}",
            at % width,
            at / width,
            sources.join("; ")
        );
    }

    fn values(&mut self, plain: &Side, at: usize, plate: &[u8], out: &mut Vec<u8>) {
        out.clear();
        let Some(converter) = self.converter.as_mut() else {
            return;
        };
        let Some(target) =
            process_index(plate).or_else(|| converter.planes().spot(&Name::new(plate.to_vec())))
        else {
            return;
        };
        for (index, source) in self.sources.iter().enumerate() {
            let inputs: Vec<u8> = self.inputs[index]
                .iter()
                .map(|i| {
                    i.and_then(|i| plain.planes[i].1.get(at).copied())
                        .unwrap_or(0)
                })
                .collect();
            if !inputs
                .iter()
                .zip(&source.translated)
                .any(|(v, t)| *t && *v != 0)
            {
                continue;
            }
            let values = self
                .memo
                .entry((index, inputs))
                .or_insert_with_key(|(_, inputs)| {
                    let components: Vec<f32> =
                        inputs.iter().map(|v| f32::from(*v) / 255.0).collect();
                    let mut values = vec![0u16; converter.planes().count()];
                    match converter.convert(&source.space, &components, source.intent, &mut values)
                    {
                        Ok(Painted::Ink) => Some(values),
                        _ => None,
                    }
                });
            if let Some(value) = values.as_ref().and_then(|v| v.get(target)) {
                out.push((value >> 8) as u8);
            }
        }
    }
}

/// Счёт сверки страницы.
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    worst: u8,
    over1: u64,
    over13: u64,
    keep: u64,
    /// Точки `keep`, объяснённые (а) обычным рендером входа и (б) переводом краски.
    keep_plain: u64,
    keep_spot: u64,
    /// Необъяснённые точки `keep` страницы с прозрачностью: смесь, «не проверено».
    keep_mixed: u64,
    keep_bad: u64,
    keep_worst: u8,
    missing: u64,
    rest: u8,
    rest_flat: u8,
    rest_smooth: u8,
}

/// Пластина с расхождением (`PLATES_DETAIL`): индекс у выхода, точек > 1, из них `keep`,
/// наибольшая разница вне `keep`, рамка таких точек.
struct Detail {
    index: usize,
    over1: u64,
    keep: u64,
    rest: u8,
    frame: Option<(usize, usize, usize, usize)>,
}

/// Пластины выхода `got` против эталона `want` (вход с `unavailable` = пластины входа,
/// которых нет у выхода). Точка `keep` (эталон 0, выход нет, разница > 1; ответ (Б) —
/// наложение сохранило фон) объяснена, если выход ±1 равен (а) обычному рендеру входа
/// `plain` на той же пластине или (б) значению перевода переведённой краски с ненулевой
/// пластиной в этой точке ([`Explain::values`]; ревью диффа посадки 2, ч. 4, решение 1);
/// иначе, если точка «плавная» и разница ≤ 13, — разброс плавного цвета; иначе на странице
/// с прозрачностью — `keep_mixed` («не проверено»); иначе `keep_bad`. Порог прочих точек —
/// по роду объекта: «плавные» — `rest_smooth`, прочие — `rest_flat` (ожидание ±1).
fn tally(
    got: &Side,
    want: &Side,
    plain: &Side,
    smooth_at: &dyn Fn(usize) -> bool,
    explain: &mut Explain<'_>,
    details: &mut Vec<Detail>,
) -> Counts {
    let mut c = Counts::default();
    let mut values = Vec::new();
    let width = got.width.max(1);
    for (index, (name, a)) in got.planes.iter().enumerate() {
        let Some(b) = want.plate(name) else {
            c.missing += 1;
            continue;
        };
        let base = plain.plate(name);
        let mut plate = Detail {
            index,
            over1: 0,
            keep: 0,
            rest: 0,
            frame: None,
        };
        for (at, (x, y)) in a.iter().zip(b).enumerate() {
            let d = x.abs_diff(*y);
            c.worst = c.worst.max(d);
            if d > 13 {
                c.over13 += 1;
            }
            if d <= 1 {
                continue;
            }
            c.over1 += 1;
            plate.over1 += 1;
            let smooth = smooth_at(at);
            if *y == 0 {
                c.keep += 1;
                plate.keep += 1;
                let from_plain = base
                    .and_then(|data| data.get(at))
                    .map_or(u8::MAX, |v| x.abs_diff(*v));
                if from_plain <= 1 {
                    c.keep_plain += 1;
                    continue;
                }
                explain.values(plain, at, name, &mut values);
                if values.iter().any(|v| x.abs_diff(*v) <= 1) {
                    c.keep_spot += 1;
                } else if smooth && d <= 13 {
                    c.rest_smooth = c.rest_smooth.max(d);
                } else if explain.transparency {
                    c.keep_mixed += 1;
                } else {
                    c.keep_bad += 1;
                    c.keep_worst = c.keep_worst.max(from_plain);
                    if explain.debug > 0 {
                        explain.debug -= 1;
                        explain.describe(
                            plain,
                            at,
                            index,
                            *x,
                            base.and_then(|d| d.get(at)).copied(),
                            &values,
                        );
                    }
                }
                continue;
            }
            plate.rest = plate.rest.max(d);
            if smooth {
                c.rest_smooth = c.rest_smooth.max(d);
            } else {
                c.rest_flat = c.rest_flat.max(d);
            }
            let (px, py) = (at % width, at / width);
            plate.frame = Some(match plate.frame {
                None => (px, py, px, py),
                Some((x0, y0, x1, y1)) => (x0.min(px), y0.min(py), x1.max(px), y1.max(py)),
            });
        }
        c.rest = c.rest.max(plate.rest);
        if plate.over1 > 0 {
            details.push(plate);
        }
    }
    c.missing += want
        .planes
        .iter()
        .filter(|(n, _)| got.plate(n).is_none())
        .count() as u64;
    c
}

/// Итог страницы `--compare`.
struct Row {
    counts: Counts,
    axial: bool,
    skipped: [usize; 3],
    sources: usize,
    transparency: bool,
}

/// Страница `number`: выход против эталона ([`tally`]); `detail` — папка PGM
/// `got`/`want`/`plain` пластин с расхождением (и строка на пластину).
fn compare_page(
    before: &Document,
    after: &Document,
    number: usize,
    detail: Option<&str>,
) -> Result<Row, &'static str> {
    let mut options = Options::new(72);
    options.draft = true;
    options.smooth_mask = true;
    let (Some(Ok(page_in)), Some(Ok(page_out))) = (before.page(number), after.page(number)) else {
        return Err("page");
    };
    let got = render(after, &page_out, &options).map_err(|_| "render_out")?;
    let plain = render(before, &page_in, &options).map_err(|_| "render_in")?;
    let names: Vec<Vec<u8>> = got
        .plates
        .planes
        .iter()
        .map(|p| p.name.as_bytes().to_vec())
        .collect();
    let mut reference = options.clone();
    reference.unavailable = plain
        .plates
        .planes
        .iter()
        .map(|p| p.name.as_bytes().to_vec())
        .filter(|name| !names.contains(name))
        .collect();
    let want = render(before, &page_in, &reference).map_err(|_| "render_ref")?;
    let mut explain = Explain::new(before, &page_in, &options, &reference.unavailable)?;
    let (got_side, want_side, plain_side) = (Side::of(&got), Side::of(&want), Side::of(&plain));
    explain.bind(&plain_side);
    let axial = reaches_axial(before, &page_in) || reaches_axial(after, &page_out);
    let smooth_at = |at: usize| {
        axial
            || [&got.smooth, &want.smooth].iter().any(|mask| {
                mask.as_ref()
                    .is_some_and(|m| m.sources.get(at).copied().flatten().is_some())
            })
    };
    let mut details = Vec::new();
    let counts = tally(
        &got_side,
        &want_side,
        &plain_side,
        &smooth_at,
        &mut explain,
        &mut details,
    );
    if let Some(dir) = detail {
        for plate in details {
            let (name, a) = &got_side.planes[plate.index];
            let label = match process_index(name) {
                Some(_) => String::from_utf8_lossy(name).into_owned(),
                None => format!("plate{}", plate.index),
            };
            let frame = plate.frame.map_or("null".to_string(), |(x0, y0, x1, y1)| {
                format!("[{x0}, {y0}, {x1}, {y1}]")
            });
            println!(
                "{{\"page\": {number}, \"plate\": \"{label}\", \"over1\": {}, \"keep\": {}, \"rest\": {}, \"frame\": {frame}}}",
                plate.over1, plate.keep, plate.rest
            );
            let empty = Vec::new();
            let b = want_side.plate(name).unwrap_or(&empty);
            let base = plain_side.plate(name).unwrap_or(&empty);
            for (side, data) in [("got", a.as_slice()), ("want", b), ("plain", base)] {
                let mut pgm =
                    format!("P5\n{} {}\n255\n", got.plates.width, got.plates.height).into_bytes();
                pgm.extend_from_slice(data);
                let _ = std::fs::write(format!("{dir}/p{number}_{label}_{side}.pgm"), pgm);
            }
        }
    }
    Ok(Row {
        counts,
        axial,
        skipped: [got.skipped.len(), plain.skipped.len(), want.skipped.len()],
        sources: explain.sources.len(),
        transparency: explain.transparency,
    })
}

fn compare(input: &str, output: &str) {
    let (Some(before), Some(after)) = (open_doc(input), open_doc(output)) else {
        println!("{{\"error\": \"open\"}}");
        return;
    };
    let detail = std::env::var("PLATES_DETAIL").ok();
    for number in 1..=before.page_count().max(after.page_count()) {
        let row = match compare_page(&before, &after, number, detail.as_deref()) {
            Ok(row) => row,
            Err(error) => {
                println!("{{\"page\": {number}, \"error\": \"{error}\"}}");
                continue;
            }
        };
        let c = row.counts;
        println!(
            "{{\"page\": {number}, \"worst\": {}, \"over1\": {}, \"over13\": {}, \"keep\": {}, \"keep_plain\": {}, \"keep_spot\": {}, \"keep_mixed\": {}, \"keep_bad\": {}, \"keep_worst\": {}, \"missing\": {}, \"rest\": {}, \"rest_flat\": {}, \"rest_smooth\": {}, \"axial\": {}, \"sources\": {}, \"transparency\": {}, \"skipped\": [{}, {}, {}]}}",
            c.worst,
            c.over1,
            c.over13,
            c.keep,
            c.keep_plain,
            c.keep_spot,
            c.keep_mixed,
            c.keep_bad,
            c.keep_worst,
            c.missing,
            c.rest,
            c.rest_flat,
            c.rest_smooth,
            row.axial,
            row.sources,
            row.transparency,
            row.skipped[0],
            row.skipped[1],
            row.skipped[2]
        );
    }
}

/// `--explain`: точки `keep` gs-сверки против (б) ([`Explain::values`]) — объяснена (`spot`),
/// на странице с прозрачностью — `mixed`, иначе `bad`.
fn explain_points(input: &str, dir: &str) {
    let Some(before) = open_doc(input) else {
        println!("{{\"error\": \"open\"}}");
        return;
    };
    let mut options = Options::new(72);
    options.draft = true;
    let names = |value: &serde_json::Value| -> Vec<Vec<u8>> {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| unhex(item.as_str()?))
                    .collect()
            })
            .unwrap_or_default()
    };
    for number in 1..=before.page_count() {
        let Ok(text) = std::fs::read_to_string(format!("{dir}/p{number}.json")) else {
            continue;
        };
        let (Ok(task), Some(Ok(page))) = (
            serde_json::from_str::<serde_json::Value>(&text),
            before.page(number),
        ) else {
            println!("{{\"page\": {number}, \"error\": \"page\"}}");
            continue;
        };
        let translated = names(&task["translated"]);
        let mut explain = match Explain::new(&before, &page, &options, &translated) {
            Ok(explain) => explain,
            Err(error) => {
                println!("{{\"page\": {number}, \"error\": \"{error}\"}}");
                continue;
            }
        };
        let plain = Side {
            width: 0,
            planes: names(&task["plates"])
                .into_iter()
                .map(|name| {
                    let data = std::fs::read(format!("{dir}/p{number}_{}.raw", hex(&name)))
                        .unwrap_or_default();
                    (name, data)
                })
                .collect(),
        };
        explain.bind(&plain);
        let (mut spot, mut mixed, mut bad) = (0u64, 0u64, 0u64);
        let mut values = Vec::new();
        for point in task["points"].as_array().into_iter().flatten() {
            let (Some(name), Some(at), Some(ink)) = (
                point[0].as_str().and_then(unhex),
                point[1].as_u64(),
                point[2].as_u64(),
            ) else {
                bad += 1;
                continue;
            };
            explain.values(&plain, at as usize, &name, &mut values);
            if values.iter().any(|v| u64::from(*v).abs_diff(ink) <= 1) {
                spot += 1;
            } else if explain.transparency {
                mixed += 1;
            } else {
                bad += 1;
            }
        }
        println!(
            "{{\"page\": {number}, \"spot\": {spot}, \"mixed\": {mixed}, \"bad\": {bad}, \"sources\": {}}}",
            explain.sources.len()
        );
    }
}

/// Синтетика критерия «фон (Б)» (ревью диффа посадки 2, ч. 4, решение 1): верные выходы
/// перевода (фон — процесс; фон — переведённая плашка; оба под одним объектом; фон —
/// DeviceN из двух переведённых) — ни одной необъяснённой точки; испорченные (фон выбит
/// наполовину; фон заменён чужим значением) — все точки `keep` необъяснённые.
#[cfg(test)]
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::common::{Doc, Page, stream};
    use super::*;

    /// Плашки A, B (тип 2, N 1), Q (N 2), DeviceN `[/A2 /A3]` (тип 4: M = (a + b)/2, Y = a)
    /// и DeviceN `[/Cyan /Yellow]` выхода; `/OP` — наложение без `/OPM`, `/T` — `ca` 0,5.
    fn doc(content: &str) -> Document {
        let resources = "<</ColorSpace <<\
            /A [/Separation /A /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0 0] /N 1>>] \
            /Q [/Separation /Q /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0 0] /N 2>>] \
            /B [/Separation /B /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0] /N 1>>] \
            /N [/DeviceN [/A2 /A3] /DeviceCMYK 101 0 R] \
            /BX [/DeviceN [/Cyan /Yellow] /DeviceCMYK 100 0 R]>> \
            /ExtGState <</OP <</OP true /op true>> /T <</ca 0.5 /CA 0.5>>>>>>";
        let page = Page::new(content.as_bytes(), resources).extra(" /MediaBox [0 0 100 100]");
        let four = "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]";
        let bytes = Doc::new(vec![page])
            .obj(100, &stream(four, b"{0 exch 0}"))
            .obj(
                101,
                &stream(four, b"{2 copy add 0.5 mul exch pop exch 0 3 1 roll 0}"),
            )
            .bytes();
        Document::open(Bytes::from(bytes), &Limits::default()).expect("документ")
    }

    const TOP_IN: &str = "/OP gs /B cs 1 scn 20 20 60 60 re f\n";
    const TOP_OUT: &str = "/OP gs /BX cs 0.8 0.4 scn 20 20 60 60 re f\n";

    fn counts(input: &str, output: &str) -> Counts {
        let (before, after) = (doc(input), doc(output));
        compare_page(&before, &after, 1, None)
            .expect("сверка")
            .counts
    }

    #[test]
    fn criterion_explains_correct_outputs() {
        let process = "0 1 0 0 k 0 0 100 100 re f\n";
        let spot_in = "/A cs 0.5 scn 0 0 100 100 re f\n";
        let spot_out = "0 0.3 0 0 k 0 0 100 100 re f\n";
        let both_in = "0 1 0 0 k 0 0 50 100 re f\n/A cs 0.5 scn 50 0 50 100 re f\n";
        let both_out = "0 1 0 0 k 0 0 50 100 re f\n0 0.3 0 0 k 50 0 50 100 re f\n";
        let pair_in = "/N cs 0.4 0.8 scn 0 0 100 100 re f\n";
        let pair_out = "0 0.6 0.4 0 k 0 0 100 100 re f\n";
        // (фон, вход, выход, ждём (а), ждём (б))
        for (what, back_in, back_out, plain, spot) in [
            ("процесс", process, process, true, false),
            ("переведённая плашка", spot_in, spot_out, false, true),
            ("оба под одним объектом", both_in, both_out, true, true),
            (
                "DeviceN из двух переведённых",
                pair_in,
                pair_out,
                false,
                true,
            ),
        ] {
            let c = counts(
                &format!("{back_in}{TOP_IN}"),
                &format!("{back_out}{TOP_OUT}"),
            );
            assert!(c.keep > 0, "{what}: {c:?}");
            assert_eq!((c.keep_bad, c.keep_mixed), (0, 0), "{what}: {c:?}");
            assert_eq!(c.keep_plain + c.keep_spot, c.keep, "{what}: {c:?}");
            assert_eq!(
                (c.keep_plain > 0, c.keep_spot > 0),
                (plain, spot),
                "{what}: {c:?}"
            );
            assert!(c.rest_flat <= 1, "{what}: {c:?}");
        }
    }

    #[test]
    fn criterion_rejects_spoiled_outputs() {
        let process = "0 1 0 0 k 0 0 100 100 re f\n";
        let spot_in = "/A cs 0.5 scn 0 0 100 100 re f\n";
        let spot_out = "0 0.3 0 0 k 0 0 100 100 re f\n";
        let pair_in = "/N cs 0.4 0.8 scn 0 0 100 100 re f\n";
        let pair_out = "0 0.6 0.4 0 k 0 0 100 100 re f\n";
        // Квадрат без наложения: M выхода — не фон и не его перевод.
        for (what, input, output) in [
            (
                "процесс выбит наполовину",
                format!("{process}{TOP_IN}"),
                format!("{process}0.8 0.5 0.4 0 k 20 20 60 60 re f\n"),
            ),
            (
                "плашка выбита наполовину",
                format!("{spot_in}{TOP_IN}"),
                format!("{spot_out}0.8 0.15 0.4 0 k 20 20 60 60 re f\n"),
            ),
            (
                "плашка заменена чужим значением",
                format!("{spot_in}{TOP_IN}"),
                format!("{spot_out}0.8 0.9 0.4 0 k 20 20 60 60 re f\n"),
            ),
            (
                "DeviceN: перевод от одной компоненты",
                format!("{pair_in}{TOP_IN}"),
                format!("{pair_out}0.8 0.2 0.4 0 k 20 20 60 60 re f\n"),
            ),
        ] {
            let c = counts(&input, &output);
            assert!(c.keep > 0, "{what}: {c:?}");
            assert_eq!(c.keep_bad, c.keep, "{what}: {c:?}");
        }
    }

    /// Прозрачность: перевод нелинейной функции под `ca` 0,5 — смесь, не равная ни (а), ни
    /// (б): «не проверено», не «расхождение» и не «совпал».
    #[test]
    fn criterion_transparency_unchecked() {
        let c = counts(
            &format!("q /T gs /Q cs 1 scn 0 0 100 100 re f Q\n{TOP_IN}"),
            &format!("q /T gs 0 0.6 0 0 k 0 0 100 100 re f Q\n{TOP_OUT}"),
        );
        assert!(c.keep > 0, "{c:?}");
        assert_eq!((c.keep_mixed, c.keep_bad), (c.keep, 0), "{c:?}");
    }
}
