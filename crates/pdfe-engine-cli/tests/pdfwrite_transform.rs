//! `pdfwrite`, `-sColorConversionStrategy=Gray` и `=RGB` в режиме gs (бриф S1-72 П4,
//! «Проверки»): одна дорога с прямым `pdfe_transform::run` (Т1), ключ → поле `ColorTarget`
//! (Т2), отказы (Т3), заявки PDF/X и PDF/A (Т4), аннотации (Т5), таблица и детерминизм (Т6).
//! Ожидания — отношения: выход CLI равен выходу `run` с `ColorTarget`, который тест
//! собирает сам полями п. 2 брифа, и отличается от выхода без ключа.

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use common::{dir, open};
use pdfe_color::Intent;
use pdfe_content::edit::{OpTarget, operators};
use pdfe_engine_cli::pdfwrite::keys::{KEYS, State};
use pdfe_engine_cli::{GsEnv, run};
use pdfe_model::filter::Work;
use pdfe_model::{Body, Document, ObjId, Object, SaveOptions};
use pdfe_transform::{
    Blend, ColorTarget, ImageEncode, InksScope, Limits, Model, OutputIntentRule, Overprint, Plan,
    Sources,
};

/// Итог запуска в процессе.
struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite -o {d}/out.pdf … {d}/in.pdf` в процессе; `{d}` — папка теста,
/// `{g18}`, `{wide}`, `{pso}` — профили репозитория (бриф, «Проверки»).
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let _ = std::fs::remove_file(d.join("out.pdf"));
    let dir = d.to_str().expect("путь UTF-8");
    let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-o", "{d}/out.pdf"];
    all.extend_from_slice(args);
    all.push("{d}/in.pdf");
    let all: Vec<OsString> = all
        .iter()
        .map(|a| {
            OsString::from(
                a.replace("{d}", dir)
                    .replace("{g18}", &repo(G18))
                    .replace("{wide}", &repo(WIDE))
                    .replace("{pso}", &repo(PSO)),
            )
        })
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

const G18: &str = "pdfe-transform/tests/data/s172_gray_g18.icc";
const WIDE: &str = "pdfe-color/src/group/WideGamutCompat-v4.icc";
const PSO: &str = "pdfe-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

/// Путь файла репозитория от `crates/`.
fn repo(rel: &str) -> String {
    format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"))
}

fn bytes_of(rel: &str) -> Vec<u8> {
    let path = repo(rel);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Поток со словарём `dict` и данными `data`.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// Одна страница 20 × 20 pt: 1 — каталог (`catalog` сверх `/Pages`), 2 — страницы, 3 —
/// страница (`resources`, `page` сверх них), 4 — содержимое, далее `extra` с номера 5.
fn synth(content: &str, resources: &str, page: &str, catalog: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 4 0 R /Resources << {resources} >> {page} >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend_from_slice(extra);
    pdfe_cos::testing::document(&objects)
}

/// Вход Т1: RGB, серый, CMYK и ICCBased (встроенный WideGamut, объект 5) на странице с
/// группой `/CS /DeviceRGB`; намерение каталога с CMYK-профилем (объект 6).
fn t1_input() -> Vec<u8> {
    synth(
        "1 0 0 rg 0 0 4 4 re f 0.5 g 4 0 4 4 re f 0.1 0.2 0.3 0.4 k 8 0 4 4 re f \
         /CS0 cs 0.2 0.4 0.6 sc 12 0 4 4 re f",
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA) /DestOutputProfile 6 0 R >>]",
        &[
            stream("/N 3", &bytes_of(WIDE)),
            stream("/N 4", &bytes_of(PSO)),
        ],
    )
}

fn write(d: &Path, bytes: &[u8]) {
    std::fs::write(d.join("in.pdf"), bytes).expect("вход");
}

fn output(d: &Path) -> Vec<u8> {
    std::fs::read(d.join("out.pdf")).expect("выход")
}

/// Выход CLI с ключами `args` над входом `input`: код 0.
fn converted(d: &Path, input: &[u8], args: &[&str]) -> Vec<u8> {
    write(d, input);
    let r = pdfwrite(d, args);
    assert_eq!(r.code, 0, "{args:?}: {}", r.err);
    output(d)
}

/// `ColorTarget` режима gs полями п. 2 брифа (без `plan::colors`): встроенные байты
/// `pdfe_render::Profiles`, `bpc`, `Blend::Replace`, `Overprint::Gs`, `Drop`, `Flate`,
/// подтверждение заявок; `edit` — поле ключа.
fn target(model: Model, edit: impl FnOnce(&mut ColorTarget)) -> ColorTarget {
    let builtin = pdfe_render::Profiles::default();
    let b = builtin.bytes();
    let destination: Arc<[u8]> = Arc::from(match model {
        Model::Gray => b.gray,
        Model::Rgb => b.rgb,
        Model::Cmyk => b.output,
    });
    let sources = Sources::new(Arc::from(b.gray), Arc::from(b.rgb), Arc::from(b.cmyk));
    let mut t = ColorTarget::new(destination, sources);
    t.model = model;
    t.bpc = true;
    t.blend = Some(Blend::Replace);
    t.overprint = Overprint::Gs;
    t.output_intent = Some(OutputIntentRule::Drop);
    t.image_encode = Some(ImageEncode::Flate);
    t.claims_guarded = true;
    edit(&mut t);
    t
}

/// Прямой `pdfe_transform::run` по входу с целью `target`, запись по умолчанию.
fn direct(input: &[u8], target: ColorTarget) -> Vec<u8> {
    let mut doc = open(input);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    pdfe_transform::run(&mut doc, &plan, &Limits::default()).expect("run");
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// Операторы распакованного содержимого страницы 1: `<операнды> <имя>`.
fn ops(bytes: &[u8]) -> Vec<String> {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("page");
    operators(&doc, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .map(|op| {
            let mut parts: Vec<String> = op.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&op.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

/// Распакованные данные потока.
fn decoded(doc: &Document, s: &pdfe_model::Stream) -> Vec<u8> {
    let budget = 1 << 26;
    let mut out = Vec::new();
    doc.decode(s, budget, &mut Work::new(budget), |b| {
        out.extend_from_slice(b)
    })
    .expect("decode");
    out
}

/// Разыменованное дерево значения: ссылки раскрыты, потоки — словарь без ключей записи и
/// распакованные данные; номера объектов в дерево не входят.
fn tree(doc: &Document, object: &Object, seen: &mut Vec<ObjId>) -> String {
    match object {
        Object::Ref(id) => {
            if seen.contains(id) {
                return "<cycle>".to_owned();
            }
            seen.push(*id);
            let parsed = doc.get(*id).expect("get");
            let text = match parsed.as_deref().map(|p| &p.body) {
                None => "null".to_owned(),
                Some(Body::Object(o)) => tree(doc, o, seen),
                Some(Body::Stream(s)) => {
                    let dict: Vec<String> = s
                        .dict
                        .iter()
                        .filter(|(k, _)| {
                            !matches!(k.as_bytes(), b"Length" | b"Filter" | b"DecodeParms")
                        })
                        .map(|(k, v)| {
                            format!("{} {}", show(&Object::Name(k.clone())), tree(doc, v, seen))
                        })
                        .collect();
                    format!("<<{}>> stream {:?}", dict.join(" "), decoded(doc, s))
                }
            };
            seen.pop();
            text
        }
        Object::Dict(d) => {
            let entries: Vec<String> = d
                .iter()
                .map(|(k, v)| format!("{} {}", show(&Object::Name(k.clone())), tree(doc, v, seen)))
                .collect();
            format!("<<{}>>", entries.join(" "))
        }
        Object::Array(a) => {
            let items: Vec<String> = a.iter().map(|o| tree(doc, o, seen)).collect();
            format!("[{}]", items.join(" "))
        }
        other => show(other),
    }
}

/// Страница 1 для сравнения: операторы содержимого и деревья `/Resources`, `/Group`.
fn page(bytes: &[u8]) -> (Vec<String>, String, String) {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("page");
    let entry = |key: &[u8]| {
        page.dict()
            .get(key)
            .map(|o| tree(&doc, o, &mut Vec::new()))
            .unwrap_or_default()
    };
    (ops(bytes), entry(b"Resources"), entry(b"Group"))
}

/// `/CS` группы страницы 1.
fn group_cs(bytes: &[u8]) -> String {
    page(bytes).2
}

/// Т1. Обе формы `=Gray` и `=RGB` — код 0, страница равна прямому `run`; намерений нет,
/// группа — модели цели, операторов чужой модели нет, при RGB `0.5 g` на месте (В1).
#[test]
fn t1_one_road() {
    let d = dir("s172-t1");
    let input = t1_input();
    for (model, forms) in [
        (
            Model::Gray,
            [
                "-sColorConversionStrategy=Gray",
                "-dColorConversionStrategy=/Gray",
            ],
        ),
        (
            Model::Rgb,
            [
                "-sColorConversionStrategy=RGB",
                "-dColorConversionStrategy=/RGB",
            ],
        ),
    ] {
        let want = page(&direct(&input, target(model, |_| {})));
        for form in forms {
            let out = converted(&d, &input, &[form]);
            assert_eq!(page(&out), want, "{form}");
            assert!(
                open(&out).catalog().get(b"OutputIntents").is_none(),
                "{form}: /OutputIntents"
            );
            let ops = ops(&out);
            let has = |names: &[&str]| {
                ops.iter()
                    .any(|op| names.iter().any(|n| op.ends_with(&format!(" {n}"))))
            };
            match model {
                Model::Gray => {
                    assert!(group_cs(&out).contains("/CS /DeviceGray"), "{form}");
                    assert!(!has(&["rg", "RG", "k", "K"]), "{form}: {ops:?}");
                }
                _ => {
                    assert!(group_cs(&out).contains("/CS /DeviceRGB"), "{form}");
                    assert!(!has(&["k", "K"]), "{form}: {ops:?}");
                    assert!(ops.iter().any(|op| op == "0.5 g"), "{form}: {ops:?}");
                }
            }
        }
    }
}

/// Т2. Ключ → поле: выход (а) ≠ выходу без ключа, (б) = прямому `run` с этим полем.
#[test]
fn t2_switch_to_field() {
    let d = dir("s172-t2");
    let input = t1_input();
    let gray = "-sColorConversionStrategy=Gray";
    let rgb = "-sColorConversionStrategy=RGB";
    type Edit = Box<dyn Fn(&mut ColorTarget)>;
    let cases: Vec<(&str, Model, &str, Edit)> = vec![
        (
            gray,
            Model::Gray,
            "-sOutputICCProfile={g18}",
            Box::new(|t| t.destination = Arc::from(bytes_of(G18))),
        ),
        (
            rgb,
            Model::Rgb,
            "-sOutputICCProfile={wide}",
            Box::new(|t| t.destination = Arc::from(bytes_of(WIDE))),
        ),
        (
            gray,
            Model::Gray,
            "-sDefaultCMYKProfile={pso}",
            Box::new(|t| t.sources.cmyk = Arc::from(bytes_of(PSO))),
        ),
        (
            gray,
            Model::Gray,
            "-dRenderIntent=0",
            Box::new(|t| t.intent = Some(Intent::Perceptual)),
        ),
        (
            gray,
            Model::Gray,
            "-dRenderIntent=3",
            Box::new(|t| t.intent = Some(Intent::AbsoluteColorimetric)),
        ),
        (
            gray,
            Model::Gray,
            "-dRenderIntent=2",
            Box::new(|t| t.intent = Some(Intent::Saturation)),
        ),
        (
            gray,
            Model::Gray,
            "-sDefaultRGBProfile={wide}",
            Box::new(|t| t.sources.rgb = Arc::from(bytes_of(WIDE))),
        ),
        (
            gray,
            Model::Gray,
            "-dBlackPtComp=0",
            Box::new(|t| t.bpc = false),
        ),
        (
            gray,
            Model::Gray,
            "-dOverrideICC",
            Box::new(|t| t.override_embedded = true),
        ),
        (
            gray,
            Model::Gray,
            "-sBlendConversionStrategy=None",
            Box::new(|t| t.blend = Some(Blend::Keep)),
        ),
    ];
    for (strategy, model, switch, edit) in cases {
        let without = page(&converted(&d, &input, &[strategy]));
        let with = page(&converted(&d, &input, &[strategy, switch]));
        assert_ne!(with, without, "{switch}: выход как без ключа");
        let want = page(&direct(&input, target(model, |t| edit(t))));
        assert_eq!(with, want, "{switch}: не равен прямому run");
    }
    // `-sDefaultGrayProfile`: DeviceGray цель серого и RGB не переводит, ключ действует на
    // ICCBased N = 1 под `-dOverrideICC` (связь `sources.gray` → P).
    let icc_gray = synth(
        "/CS1 cs 0.5 sc 0 0 4 4 re f",
        "/ColorSpace << /CS1 [/ICCBased 5 0 R] >>",
        "",
        "",
        &[stream("/N 1", &bytes_of(G18))],
    );
    let without = page(&converted(&d, &icc_gray, &[gray, "-dOverrideICC"]));
    let switches = [gray, "-dOverrideICC", "-sDefaultGrayProfile={g18}"];
    let with = page(&converted(&d, &icc_gray, &switches));
    assert_ne!(with, without, "-sDefaultGrayProfile: выход как без ключа");
    let want = page(&direct(
        &icc_gray,
        target(Model::Gray, |t| {
            t.override_embedded = true;
            t.sources.gray = Arc::from(bytes_of(G18));
        }),
    ));
    assert_eq!(with, want, "-sDefaultGrayProfile: не равен прямому run");
    // Группа остаётся `/DeviceRGB` при `Gray` и `None`.
    let out = converted(&d, &input, &[gray, "-sBlendConversionStrategy=None"]);
    assert!(
        group_cs(&out).contains("/CS /DeviceRGB"),
        "{}",
        group_cs(&out)
    );
}

/// Отказ: код 1, файла нет, `Error: <код>: ` в stderr, строк `conform.dropped` нет.
fn fails(d: &Path, input: &[u8], args: &[&str], code: &str) -> String {
    write(d, input);
    let r = pdfwrite(d, args);
    assert_eq!(r.code, 1, "{args:?}: {}", r.err);
    assert!(
        r.err.starts_with(&format!("Error: {code}: ")),
        "{args:?}: {}",
        r.err
    );
    assert!(!r.err.contains("conform.dropped"), "{args:?}: {}", r.err);
    assert!(!d.join("out.pdf").exists(), "{args:?}: файл выхода");
    r.err
}

/// Изображение DeviceRGB 1×1 (объект 5).
fn image_input() -> Vec<u8> {
    synth(
        "q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/XObject << /Im0 5 0 R >>",
        "",
        "",
        &[stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            &[255, 0, 0],
        )],
    )
}

/// Т3. Отказы при переводе — код 1; те же ключи без перевода — код 0 (по случаю на
/// строку), кроме `=sRGB` и `Managed`; `-dKPreserve=2` с `=Gray` — без действия.
#[test]
fn t3_refusals() {
    let d = dir("s172-t3");
    let input = t1_input();
    let folder = d.to_str().expect("путь UTF-8").to_owned();
    let profiles_dir = format!("-sICCProfilesDir={folder}");
    let gray = "-sColorConversionStrategy=Gray";
    for switch in [
        "-dUseFastColor",
        "-sProofProfile={pso}",
        "-dVectorIntent=1",
        profiles_dir.as_str(),
    ] {
        let err = fails(&d, &input, &[gray, switch], "switch.unsupported");
        // The text names the strategy of the run (S1-52 «П1д–П3», decision 7).
        assert!(
            err.contains("with -sColorConversionStrategy=Gray: "),
            "{err}"
        );
        // Без перевода — без действия.
        converted(&d, &input, &[switch]);
    }
    // Отказ — по последнему значению ключа.
    converted(
        &d,
        &input,
        &[gray, "-dUseFastColor", "-dUseFastColor=false"],
    );
    for (switch, code) in [
        ("-sDefaultRGBProfile={pso}", "profile.space"),
        ("-sOutputICCProfile={pso}", "transform.destination"),
        ("-dBlackText", "transform.not_ready"),
    ] {
        fails(&d, &input, &[gray, switch], code);
        converted(&d, &input, &[switch]);
    }
    // Серый P с `-dBlackText`: отказ `run`, а не пространство профиля шага черноты.
    let err = fails(
        &d,
        &input,
        &[gray, "-dBlackText", "-sOutputICCProfile={g18}"],
        "transform.not_ready",
    );
    assert!(err.contains("black paint with gray or RGB target"), "{err}");
    // An RGB image converts (S1-52 «П1д–П3», decision 1): the page of `run` at gray.
    assert_eq!(
        page(&converted(&d, &image_input(), &[gray])),
        page(&direct(&image_input(), target(Model::Gray, |_| {})))
    );
    converted(&d, &image_input(), &[]);
    let err = fails(
        &d,
        &input,
        &["-sColorConversionStrategy=sRGB"],
        "switch.unsupported",
    );
    assert!(err.contains("device-independent colour"), "{err}");
    let err = fails(
        &d,
        &input,
        &["-sBlendConversionStrategy=Managed"],
        "switch.unsupported",
    );
    assert!(err.contains("ICC-managed blending"), "{err}");
    assert_eq!(
        converted(&d, &input, &[gray, "-dKPreserve=2"]),
        converted(&d, &input, &[gray]),
        "-dKPreserve=2"
    );
}

/// Т6. Строки таблицы, детерминизм: два запуска `=Gray` побайтно равны (принцип 5).
#[test]
fn t6_table_and_determinism() {
    let rows: Vec<_> = KEYS
        .iter()
        .filter(|k| k.names.contains(&"ColorConversionStrategy"))
        .filter(|k| {
            matches!(k.when, pdfe_engine_cli::gs::switches::When::Names(v) if v.contains(&"Gray") || v.contains(&"RGB"))
        })
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, State::Base);
    assert_eq!(rows[0].owner, "S1-72 P4");
    let d = dir("s172-t6");
    let input = t1_input();
    let first = converted(&d, &input, &["-sColorConversionStrategy=Gray"]);
    let second = converted(&d, &input, &["-sColorConversionStrategy=Gray"]);
    assert_eq!(first, second);
}

const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";
const PDFAID: &str = "http://www.aiim.org/pdfa/ns/id/";

/// Намерение `/S /<subtype>` с CMYK-профилем объекта 5.
fn intent(subtype: &str) -> String {
    format!(
        "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (FOGRA) /DestOutputProfile 5 0 R >>"
    )
}

/// Заявка: намерения каталога, атрибуты `rdf:Description` XMP каталога, ключи `/Info`.
#[derive(Clone, Default)]
struct Claim {
    intents: Vec<String>,
    xmp: Vec<String>,
    info: String,
}

impl Claim {
    fn x4() -> Claim {
        Claim {
            intents: vec![intent("GTS_PDFX")],
            xmp: vec![format!(
                "xmlns:pdfxid='{PDFXID}' pdfxid:GTS_PDFXVersion='PDF/X-4'"
            )],
            ..Claim::default()
        }
    }

    /// Старая часть PDF/X в `/Info`.
    fn info(version: &str) -> Claim {
        Claim {
            intents: vec![intent("GTS_PDFX")],
            info: format!("/GTS_PDFXVersion ({version})"),
            ..Claim::default()
        }
    }

    fn a2b() -> Claim {
        Claim {
            intents: vec![intent("GTS_PDFA1")],
            xmp: vec![format!(
                "xmlns:pdfaid='{PDFAID}' pdfaid:part='2' pdfaid:conformance='B'"
            )],
            ..Claim::default()
        }
    }

    /// Даты XMP и `/Info`: сторож ведёт заявку и без перевода (S1-53 П2в), поэтому снять её
    /// при переводе может только предварительное снятие.
    fn dates() -> Claim {
        Claim {
            xmp: vec![
                "xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:CreateDate='2020-01-01T10:00:00Z' \
                 xmp:ModifyDate='2020-01-02T10:00:00Z' xmp:MetadataDate='2020-01-02T10:00:00Z'"
                    .to_owned(),
            ],
            info: "/CreationDate (D:20200101100000Z) /ModDate (D:20200102100000Z)".to_owned(),
            ..Claim::default()
        }
    }

    fn and(mut self, other: Claim) -> Claim {
        self.intents.extend(other.intents);
        self.xmp.extend(other.xmp);
        self.info = format!("{} {}", self.info, other.info);
        self
    }

    /// Байты: страница `0 0 0 1 k 0 0 10 10 re f`, 5 — CMYK-профиль, 6 — XMP, 7 — `/Info`.
    fn bytes(&self) -> Vec<u8> {
        let intents = if self.intents.is_empty() {
            String::new()
        } else {
            format!("/OutputIntents [{}]", self.intents.join(" "))
        };
        let packet = format!(
            "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' {}/></rdf:RDF></x:xmpmeta>",
            self.xmp.join(" ")
        );
        let mut bytes = synth(
            "0 0 0 1 k 0 0 10 10 re f",
            "",
            "",
            &format!("{intents} /Metadata 6 0 R"),
            &[
                stream("/N 4", &bytes_of(PSO)),
                stream("/Type /Metadata /Subtype /XML", packet.as_bytes()),
                format!("<< /Producer (synth) {} >>", self.info).into_bytes(),
            ],
        );
        let root = b"/Root 1 0 R";
        let at = bytes
            .windows(root.len())
            .rposition(|w| w == root)
            .expect("trailer");
        bytes.splice(at..at + root.len(), *b"/Root 1 0 R /Info 7 0 R");
        bytes
    }
}

/// Пакет XMP каталога, распакованный.
fn xmp_text(doc: &Document) -> String {
    let Some(id) = doc.catalog().get(b"Metadata").and_then(Object::as_ref_id) else {
        return String::new();
    };
    let parsed = doc.get(id).expect("XMP").expect("XMP");
    let Body::Stream(s) = &parsed.body else {
        panic!("XMP — не поток");
    };
    String::from_utf8_lossy(&decoded(doc, s)).into_owned()
}

/// Заявки выхода по наборам PDF/X и PDF/A: имена частей.
fn parts(doc: &Document) -> Vec<&'static str> {
    use pdfe_conform::RuleSet;
    let sets: [&dyn RuleSet; 2] = [&pdfe_pdfx::SET, &pdfe_pdfa::SET];
    sets.iter()
        .flat_map(|set| {
            set.identify(doc, &pdfe_conform::Limits::default())
                .expect("identify")
                .claims
        })
        .map(|claim| claim.part.name)
        .collect()
}

/// Строки `conform.dropped` в stderr.
fn dropped(err: &str) -> Vec<&str> {
    err.lines()
        .filter(|l| l.contains("conform.dropped"))
        .collect()
}

/// Т4. Заявки (с датами) при `=Gray`: код 0, заявок нет ни в одном носителе, намерений нет,
/// строка `conform.dropped` с причиной перевода на заявку по порядку (PDF/X, затем PDF/A).
/// Неопознанная X-9 при намерении — `transform.not_ready`; без перевода заявка X-4 сохраняется.
#[test]
fn t4_claims() {
    let d = dir("s172-t4");
    let gray = "-sColorConversionStrategy=Gray";
    let mut two = Claim::x4();
    two.intents.push(intent("GTS_PDFX"));
    let mut bare = Claim::x4();
    bare.intents.clear();
    let cases: [(&str, Claim, &[&str]); 7] = [
        ("X-4", Claim::x4(), &["PDF/X-4"]),
        (
            "X-1a:2003",
            Claim::info("PDF/X-1a:2003"),
            &["PDF/X-1a:2003"],
        ),
        ("X-2:2003", Claim::info("PDF/X-2:2003"), &["PDF/X-2:2003"]),
        ("X-4, два /GTS_PDFX", two, &["PDF/X-4"]),
        ("X-4 без намерений", bare, &["PDF/X-4"]),
        ("PDF/A-2b", Claim::a2b(), &["PDF/A-2b"]),
        (
            "X-4 + PDF/A-2b",
            Claim::x4().and(Claim::a2b()),
            &["PDF/X-4", "PDF/A-2b"],
        ),
    ];
    for (name, claim, want) in cases {
        let input = claim.and(Claim::dates()).bytes();
        assert_eq!(parts(&open(&input)), want, "{name}: вход");
        write(&d, &input);
        let r = pdfwrite(&d, &[gray]);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        let out = open(&output(&d));
        assert!(parts(&out).is_empty(), "{name}: {:?}", parts(&out));
        assert!(out.catalog().get(b"OutputIntents").is_none(), "{name}");
        assert!(
            out.info()
                .is_none_or(|info| info.get(b"GTS_PDFXVersion").is_none()),
            "{name}: /Info"
        );
        let packet = xmp_text(&out);
        assert!(
            !packet.contains("pdfxid:GTS_PDFXVersion") && !packet.contains("pdfaid:part"),
            "{name}: {packet}"
        );
        let lines = dropped(&r.err);
        assert_eq!(lines.len(), want.len(), "{name}: {}", r.err);
        for (line, part) in lines.iter().zip(want) {
            assert!(
                line.starts_with("Warning: conform.dropped: ")
                    && line.contains(&format!(
                        "claim {part} dropped: colour conversion drops output intents"
                    )),
                "{name}: {line}"
            );
        }
    }
    // Неопознанная заявка при намерении: снять нечем — отказ `run`.
    let x9 = Claim::info("PDF/X-9").bytes();
    assert!(parts(&open(&x9)).is_empty());
    let err = fails(&d, &x9, &[gray], "transform.not_ready");
    assert!(err.contains("conformance guard"), "{err}");
    // Без перевода сторож ведёт X-4 с датами: правка заявку не ломает (S1-53 П2в).
    write(&d, &Claim::x4().and(Claim::dates()).bytes());
    let r = pdfwrite(&d, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(dropped(&r.err).is_empty(), "{}", r.err);
    assert_eq!(parts(&open(&output(&d))), ["PDF/X-4"]);
}

/// Страница с аннотацией `annot` (объект 5) и прочим каталога `catalog`.
fn annotated(annot: &str, catalog: &str) -> Vec<u8> {
    synth(
        "0 0 0 1 k 0 0 10 10 re f",
        "",
        "/Annots [5 0 R]",
        catalog,
        &[annot.as_bytes().to_vec()],
    )
}

/// Т5. Записи аннотаций при `=Gray` не трогаются (В2); виджет с `/NeedAppearances true`,
/// чей вид пересобрался бы в цвет вне модели, — отказ `run`; с `-dShowAnnots=false`
/// (`Widget` вне `keep`) шаг аннотаций снимает `/AcroForm`, отказа нет.
#[test]
fn t5_annotations() {
    let d = dir("s172-t5");
    let gray = "-sColorConversionStrategy=Gray";
    let square = annotated(
        "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /C [1 0 0] >>",
        "",
    );
    let out = open(&converted(&d, &square, &[gray]));
    let page = out.page(1).expect("page").expect("page");
    let annots = page.dict().get(b"Annots").expect("/Annots");
    let tree = tree(&out, annots, &mut Vec::new());
    assert!(tree.contains("/C [1 0 0]"), "{tree}");
    let widget = annotated(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [0 0 10 10] /F 4 \
         /DA (/Helv 12 Tf 0 0 1 rg) >>",
        "/AcroForm << /Fields [5 0 R] /NeedAppearances true >>",
    );
    let err = fails(&d, &widget, &[gray], "transform.not_ready");
    assert!(err.contains("AcroForm"), "{err}");
    let out = open(&converted(&d, &widget, &[gray, "-dShowAnnots=false"]));
    assert!(out.catalog().get(b"AcroForm").is_none());
}

/// Прямой `run` с целью `target` и шагом плашек `scope` (все краски), запись по умолчанию.
fn direct_inks(input: &[u8], target: ColorTarget, scope: InksScope) -> Vec<u8> {
    let mut doc = open(input);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan.inks = Some(pdfe_transform::InksConvert {
        inks: vec!["*".to_string()],
        ..Default::default()
    });
    plan.inks_scope = scope;
    pdfe_transform::run(&mut doc, &plan, &Limits::default()).expect("run");
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn scope(separation: bool, device_n: bool) -> InksScope {
    let mut scope = InksScope::default();
    scope.separation = separation;
    scope.device_n = device_n;
    scope.cmyk_alternate_only = true;
    scope
}

const CMYK: &str = "-sColorConversionStrategy=CMYK";

/// S1-52 «П1д–П3», decision 7 (the П1а list). `=CMYK` in both forms is one road with `run`
/// and the gs-mode `ColorTarget`: `1 0 0 rg` leaves as `k`, the output intent is gone; an
/// RGB image converts (code 0; its plates are held by the `pdfe-transform` image tests on
/// the same `run`); a key gives its field; profile keys without the strategy change
/// nothing; refusals.
#[test]
fn p_cmyk_one_road() {
    let d = dir("s152-cmyk");
    let input = t1_input();
    let want = direct(&input, target(Model::Cmyk, |_| {}));
    for form in [CMYK, "-dColorConversionStrategy=/CMYK"] {
        let out = converted(&d, &input, &[form]);
        assert_eq!(page(&out), page(&want), "{form}");
        assert!(open(&out).catalog().get(b"OutputIntents").is_none());
        let ops = ops(&out);
        assert!(!ops.iter().any(|op| op.ends_with(" rg")), "{ops:?}");
        assert!(ops.iter().any(|op| op.ends_with(" k")), "{ops:?}");
    }
    let image = converted(&d, &image_input(), &[CMYK]);
    assert_eq!(
        page(&image),
        page(&direct(&image_input(), target(Model::Cmyk, |_| {})))
    );
    assert_ne!(page(&image), page(&converted(&d, &image_input(), &[])));
    type Edit = Box<dyn Fn(&mut ColorTarget)>;
    let cases: Vec<(&str, Edit)> = vec![
        (
            "-dRenderIntent=3",
            Box::new(|t| t.intent = Some(Intent::AbsoluteColorimetric)),
        ),
        ("-dBlackPtComp=0", Box::new(|t| t.bpc = false)),
        (
            "-sOutputICCProfile={pso}",
            Box::new(|t| t.destination = Arc::from(bytes_of(PSO))),
        ),
    ];
    let plain = page(&converted(&d, &input, &[CMYK]));
    let copy = converted(&d, &input, &[]);
    for (switch, edit) in cases {
        let out = page(&converted(&d, &input, &[CMYK, switch]));
        assert_ne!(out, plain, "{switch}");
        assert_eq!(
            out,
            page(&direct(&input, target(Model::Cmyk, edit))),
            "{switch}"
        );
        // Without the strategy the key changes nothing.
        assert_eq!(converted(&d, &input, &[switch]), copy, "{switch}");
    }
    // Refusals with the strategy named; a gray P at CMYK is `transform.destination`.
    for switch in ["-dUseFastColor", "-dVectorIntent=1"] {
        let err = fails(&d, &input, &[CMYK, switch], "switch.unsupported");
        assert!(
            err.contains("with -sColorConversionStrategy=CMYK: "),
            "{err}"
        );
        converted(&d, &input, &[switch]);
    }
    fails(
        &d,
        &input,
        &[CMYK, "-sOutputICCProfile={g18}"],
        "transform.destination",
    );
}

/// Spots for the pair rows: Separation with a DeviceCMYK alternate (`/CS1`), with a Lab
/// alternate (`/CS2`), with a DeviceGray alternate (`/CS4`), DeviceN `[/SpotA /Cyan]` with
/// a DeviceCMYK alternate (`/CS3`); `names` — the spaces the page paints with.
fn spots_input(names: &[&str]) -> Vec<u8> {
    let content: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let tint = if *name == "CS3" { "0.5 0.25" } else { "0.5" };
            format!("/{name} cs {tint} scn {} 0 4 4 re f", 4 * i)
        })
        .collect();
    let f = |c1: &str| {
        let c0 = vec!["0"; c1.split_whitespace().count()].join(" ");
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    synth(
        &content.join(" "),
        &format!(
            "/ColorSpace << /CS1 [/Separation /SpotA /DeviceCMYK {}] \
             /CS2 [/Separation /SpotB [/Lab << /WhitePoint [0.9505 1 1.089] >>] {}] \
             /CS3 [/DeviceN [/SpotA /Cyan] /DeviceCMYK 5 0 R] \
             /CS4 [/Separation /SpotC /DeviceGray {}] >>",
            f("0.1 0.8 0 0.05"),
            f("55 60 20"),
            f("0.6"),
        ),
        "",
        "",
        &[stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0.5 mul exch 0 0.1 }",
        )],
    )
}

/// The pair rows (decision 7; ruling 5b; `measurements.md`, «Step 0.4»): with a strategy
/// the output is `run` with the inks step over all inks and the scope of the keys; each
/// key converts only its kind; a Lab spot stays a spot; without a strategy: code 1.
#[test]
fn p_preserve_pair() {
    let d = dir("s152-pair");
    let sep = "-dPreserveSeparation=false";
    let dn = "-dPreserveDeviceN=false";
    let input = spots_input(&["CS1", "CS2", "CS3"]);
    let kept = page(&converted(&d, &input, &[CMYK]));
    for (switches, separation, device_n) in [
        (vec![sep], true, false),
        (vec![dn], false, true),
        (vec![sep, dn], true, true),
        // The last value of a key counts.
        (vec![sep, dn, "-dPreserveDeviceN=true"], true, false),
    ] {
        let mut args = vec![CMYK];
        args.extend(&switches);
        let out = converted(&d, &input, &args);
        let want = direct_inks(
            &input,
            target(Model::Cmyk, |_| {}),
            scope(separation, device_n),
        );
        assert_eq!(page(&out), page(&want), "{switches:?}");
        assert_ne!(page(&out), kept, "{switches:?}");
        // The Lab spot stays a spot at every scope; a kind outside the scope stays too.
        let (_, resources, _) = page(&out);
        assert!(resources.contains("/SpotB"), "{switches:?}: {resources}");
        assert_eq!(resources.contains("/Cyan"), !device_n, "{switches:?}");
        assert_eq!(
            resources.contains("/Separation /SpotA"),
            !separation,
            "{switches:?}: {resources}"
        );
    }
    // `=Gray`: a spot with a DeviceGray alternate leaves in DeviceGray, as `run` writes it.
    let gray = "-sColorConversionStrategy=Gray";
    let input = spots_input(&["CS4"]);
    let out = converted(&d, &input, &[gray, sep]);
    assert_eq!(
        page(&out),
        page(&direct_inks(
            &input,
            target(Model::Gray, |_| {}),
            scope(true, false)
        ))
    );
    assert!(!page(&out).1.contains("/SpotC"));
    assert!(page(&converted(&d, &input, &[gray])).1.contains("/SpotC"));
    // Without a strategy (and with the default one named): code 1, no file.
    for args in [
        vec![sep],
        vec![dn],
        vec!["-sColorConversionStrategy=LeaveColorUnchanged", sep],
    ] {
        let err = fails(&d, &input, &args, "switch.unsupported");
        assert!(err.contains("gs writes spots as DeviceRGB"), "{err}");
    }
    // The gs default, `true`, stays without action.
    assert_eq!(
        converted(&d, &input, &["-dPreserveSeparation=true"]),
        converted(&d, &input, &[])
    );
}
