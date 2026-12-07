use std::io::Cursor;
use std::io::Write;

use ifpdf_host::Resources;
use serde_json::{Value, json};

use super::{FileOptions, Format, PreviewOptions, preview, preview_file};

const BASIC: &[u8] = include_bytes!("../tests/fixtures/basic.pdf");

/// Итог вызова: ошибка, предупреждения или чисто.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Ok,
    Warning,
    Error,
}

/// Сообщение итога: предупреждение API или ошибка (последней).
#[derive(Clone, Debug, Eq, PartialEq)]
struct Message {
    code: String,
    text: String,
}

/// Итог вызова API: статус, предупреждения (при ошибке — и она последней), данные в JSON
/// (при ошибке — нет).
#[derive(Clone, Debug, PartialEq)]
struct Outcome {
    status: Status,
    messages: Vec<Message>,
    data: Option<Value>,
}

/// Файл превью.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Output {
    bytes: Vec<u8>,
}

struct Run {
    outcome: Outcome,
    outputs: Vec<Output>,
}

/// Прогон API `preview_file` с ресурсами по умолчанию.
fn run(pdf: Vec<u8>, options: FileOptions) -> Run {
    let done = preview_file(&pdf, &options, Resources::default());
    let mut messages: Vec<Message> = done
        .warnings
        .into_iter()
        .map(|(code, text)| Message {
            code: code.to_string(),
            text,
        })
        .collect();
    match done.result {
        Ok(encoded) => Run {
            outcome: Outcome {
                status: if messages.is_empty() {
                    Status::Ok
                } else {
                    Status::Warning
                },
                messages,
                data: Some(serde_json::to_value(&encoded.data).unwrap()),
            },
            outputs: vec![Output {
                bytes: encoded.bytes,
            }],
        },
        Err(error) => {
            messages.push(Message {
                code: error.code.to_string(),
                text: error.text,
            });
            Run {
                outcome: Outcome {
                    status: Status::Error,
                    messages,
                    data: None,
                },
                outputs: Vec::new(),
            }
        }
    }
}

/// Разрешение по масштабу: round(72 · scale) — 72 dpi на единицу масштаба (единица
/// пространства пользователя по умолчанию — 1/72 дюйма, ISO 32000-1, 7.7.3.3, табл. 30).
fn dpi_of(scale: f32) -> u32 {
    (72.0 * f64::from(scale)).round() as u32
}

fn assert_error(run: &Run, code: &str) {
    assert_eq!(run.outcome.status, Status::Error, "{:?}", run.outcome);
    assert_eq!(
        run.outcome.messages.last().unwrap().code,
        code,
        "{:?}",
        run.outcome
    );
    assert!(run.outputs.is_empty());
}

/// Успех вызова: без предупреждений или с ними.
fn assert_done(run: &Run) {
    assert!(
        matches!(run.outcome.status, Status::Ok | Status::Warning),
        "{:?}",
        run.outcome
    );
}

fn codes(run: &Run) -> Vec<String> {
    run.outcome
        .messages
        .iter()
        .map(|m| m.code.to_string())
        .collect()
}

/// Сообщения итога: код и текст.
fn messages(run: &Run) -> Vec<(String, String)> {
    run.outcome
        .messages
        .iter()
        .map(|m| (m.code.to_string(), m.text.clone()))
        .collect()
}

struct Image {
    width: u32,
    height: u32,
    rgba: bool,
    pixels: Vec<u8>,
}

impl Image {
    fn decode(run: &Run) -> Self {
        assert_done(run);
        assert_eq!(run.outputs.len(), 1);
        let output = &run.outputs[0];
        assert!(output.bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG");
        let decoder = png::Decoder::new(Cursor::new(&output.bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        assert!(matches!(
            info.color_type,
            png::ColorType::Rgb | png::ColorType::Rgba
        ));
        Self {
            width: info.width,
            height: info.height,
            rgba: info.color_type == png::ColorType::Rgba,
            pixels,
        }
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(x < self.width && y < self.height);
        let channels = if self.rgba { 4 } else { 3 };
        let offset = (y * self.width + x) as usize * channels;
        let mut pixel = [255; 4];
        pixel[..channels].copy_from_slice(&self.pixels[offset..offset + channels]);
        pixel
    }

    /// Отсчёты превью библиотеки в том же виде: RGB или RGBA.
    fn of(p: &crate::Preview) -> Vec<u8> {
        match &p.alpha {
            None => p.rgb.clone(),
            Some(alpha) => p
                .rgb
                .chunks(3)
                .zip(alpha)
                .flat_map(|(rgb, &a)| [rgb[0], rgb[1], rgb[2], a])
                .collect(),
        }
    }
}

/// Превью библиотеки с параметрами операции по умолчанию (72 dpi, CropBox, печатные
/// аннотации, сглаживание, предел памяти ресурсов без хоста — 4 ГиБ): второй путь к тому
/// же ответу.
fn library(pdf: &[u8], dpi: u32, annotations: bool, transparent: bool) -> crate::Preview {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let mut render = ifpdf_render::Options::new(dpi);
    render.page_box = ifpdf_model::BoxKind::Crop;
    render.annotations = annotations;
    render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
    preview(
        &doc,
        &page,
        &PreviewOptions {
            render,
            antialias: true,
            transparent,
        },
    )
    .unwrap()
}

fn write_pdf(bodies: &[&[u8]], trailer_extra: &str) -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n%\xf0\xf1\xf2\xf3\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in bodies.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj", index + 1).unwrap();
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    let size = bodies.len() + 1;
    write!(pdf, "xref\n0 {size}\n0000000000 65535 f \n").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    write!(
        pdf,
        "trailer\n<< /Size {size} /Root 1 0 R {trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n"
    )
    .unwrap();
    pdf
}

const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";
const PAGES: &[u8] = b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>";

fn stream(dictionary: &str, paint: &str) -> Vec<u8> {
    format!(
        "<< /Length {} {dictionary} >>\nstream\n{paint}\nendstream",
        paint.len()
    )
    .into_bytes()
}

/// Страница `w × h` pt с содержимым `paint` и аннотациями `annots` (словари).
fn page_with(w: f64, h: f64, paint: &str, annots: &[&str]) -> Vec<u8> {
    let list = annots
        .iter()
        .map(|annot| format!("<< /Type /Annot {annot} >>"))
        .collect::<Vec<_>>()
        .join(" ");
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R /Annots [{list}] >>"
    );
    let content = stream("", paint);
    write_pdf(&[CATALOG, PAGES, page.as_bytes(), &content], "")
}

/// Печатный `Square` без `/AP`: свой вид gs, «R11+» (`annotation_synth`).
const SYNTH: &str = "/Subtype /Square /Rect [2 2 8 8] /F 4 /C [1 0 0]";

#[test]
fn defaults_draw_own_preview() {
    let result = run(BASIC.to_vec(), FileOptions::default());
    let image = Image::decode(&result);
    assert_eq!(
        result.outcome.data,
        Some(json!({"page":1,"width":20,"height":10,"scale":1.0,"dpi":72,
                    "antialias":true,"k":4,"format":"png"}))
    );
    assert!(!image.rgba);
    // Второй путь: превью библиотеки с теми же параметрами.
    let own = library(BASIC, 72, true, false);
    assert_eq!((own.width, own.height), (image.width, image.height));
    assert_eq!(image.pixels, Image::of(&own));
    // Бумага: (0, 0, 0, 0) → (255, 255, 255) по фикстуре lcms (бриф A4).
    assert_eq!(image.pixel(0, 0), [255; 4]);
    assert_ne!(image.pixel(4, 6), [255; 4], "заливка видна");
    // Повторяемость: те же байты.
    assert_eq!(
        result.outputs,
        run(BASIC.to_vec(), FileOptions::default()).outputs
    );
}

/// API сам проверяет опции (бриф S1-46, Р3; принцип 7): разрешение — `preview.scale`,
/// прозрачный фон у JPEG и качество JPEG — `preview.ticket`; верные опции проходят.
#[test]
fn api_checks_options() {
    for dpi in [0, 65_536] {
        let options = FileOptions {
            dpi,
            ..Default::default()
        };
        assert_error(&run(BASIC.to_vec(), options), "preview.scale");
    }
    for options in [
        FileOptions {
            format: Format::Jpeg,
            transparent: true,
            ..Default::default()
        },
        FileOptions {
            format: Format::Jpeg,
            quality: 0,
            ..Default::default()
        },
        FileOptions {
            format: Format::Jpeg,
            quality: 101,
            ..Default::default()
        },
    ] {
        assert_error(&run(BASIC.to_vec(), options), "preview.ticket");
    }
    for options in [
        FileOptions::default(),
        FileOptions {
            format: Format::Jpeg,
            quality: 1,
            ..Default::default()
        },
        FileOptions {
            transparent: true,
            quality: 0,
            ..Default::default()
        },
    ] {
        assert_done(&run(BASIC.to_vec(), options));
    }
}

#[test]
fn rejects_pages_outside_the_document() {
    for page in [0, 2] {
        assert_error(
            &run(
                BASIC.to_vec(),
                FileOptions {
                    page,
                    ..Default::default()
                },
            ),
            "preview.page",
        );
    }
}

#[test]
fn output_size_is_checked_before_render() {
    // A8: A2 при 600 dpi — 9 925 × 14 033 > 2²⁷ — `preview.limit` до рендера: на
    // странице есть неготовое, а отказ — по размеру, не `render.not_ready`.
    let a2 = page_with(1191.0, 1684.0, "", &[SYNTH]);
    assert_error(
        &run(
            a2.clone(),
            FileOptions {
                dpi: 72,
                ..Default::default()
            },
        ),
        "render.not_ready",
    );
    assert_error(
        &run(
            a2,
            FileOptions {
                dpi: 600,
                ..Default::default()
            },
        ),
        "preview.limit",
    );
    // Сторона JPEG больше 65 500 — до рендера; у PNG такой стороны нет.
    let long = page_with(65_501.0, 2.0, "", &[SYNTH]);
    assert_error(
        &run(
            long.clone(),
            FileOptions {
                format: Format::Jpeg,
                ..Default::default()
            },
        ),
        "preview.limit",
    );
    assert_error(&run(long, FileOptions::default()), "render.not_ready");
    // Границы: 2²⁷ пикселей проходит, на пиксель больше — нет.
    use super::file::check_size;
    let code = |r: Result<(), super::Error>| r.err().map(|e| e.code.to_string());
    assert_eq!(code(check_size(Format::Png, 72, 8192, 16_384)), None);
    // 2²⁷ + 1 = 3 · 44 739 243.
    assert_eq!(
        code(check_size(Format::Png, 72, 3, 44_739_243)).as_deref(),
        Some("preview.limit")
    );
    assert_eq!(
        code(check_size(Format::Png, 72, 0, 5)).as_deref(),
        Some("preview.scale")
    );
    assert_eq!(code(check_size(Format::Jpeg, 72, 65_500, 1)), None);
    assert_eq!(
        code(check_size(Format::Jpeg, 72, 1, 65_501)).as_deref(),
        Some("preview.limit")
    );
    assert_eq!(code(check_size(Format::Png, 72, 65_501, 1)), None);
    assert_error(
        &run(vec![0; super::MAX_INPUT_BYTES + 1], FileOptions::default()),
        "preview.limit",
    );
}

/// Предел памяти ресурсов операции (Р11; ревью диффа части 4, Ж2, Ж3; бриф S1-36, Р3: без
/// хоста — 4 ГиБ; шаг 12): растр k × dpi рисуется проходами и сводится по ходу, в памяти
/// целиком — только превью (композит CMYK, RGB, альфа и композит краски — (4 + 3 + 1 + 4)·W·H
/// байт), рендеру — остаток. Пустая страница 1100 × 1600 pt при 600 dpi на прозрачном фоне:
/// остатка меньше наименьшей памяти рендера при k = 4 (память А — потолки кешей и буферов
/// по пределам — и две строки растра с запасом вдвое) — `render.limit` до рендера, и k по
/// памяти не уменьшается. (Пустая A3 при 600 dpi раньше отказывала по оценке «четыре
/// плоскости при k × dpi»; теперь она рисуется проходами.)
#[test]
fn transparent_page_at_600_dpi_exceeds_operation_memory() {
    let source = page_with(1100.0, 1600.0, "", &[]);
    let refused = run(
        source.clone(),
        FileOptions {
            dpi: 600,
            transparent: true,
            ..Default::default()
        },
    );
    assert_error(&refused, "render.limit");
    // W × H — геометрия рендера при 600 и 2400 dpi, второй путь к размеру.
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(source),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let mut options = ifpdf_render::Options::new(2400);
    options.page_box = ifpdf_model::BoxKind::Crop;
    let big = ifpdf_render::geometry(&page, &options).unwrap().value;
    options.dpi = 600;
    let size = ifpdf_render::geometry(&page, &options).unwrap().value;
    let area = u64::from(size.width) * u64::from(size.height);
    let own = (4 + 3 + 1 + 4) * area;
    let l = ifpdf_render::Limits::default();
    let fonts = ifpdf_render::FontLimits::default();
    let color = ifpdf_render::ColorLimits::default();
    let a = l.clip_cache
        + fonts.cache as u64
        + fonts.memory as u64
        + l.image_cache
        + color.cache as u64
        + l.image_bytes
        + l.codec_memory;
    let memory = ifpdf_host::LIBRARY_MEMORY;
    assert!(own < memory && own + a > memory, "{area}");
    let need = a + 4 * (4 * u64::from(big.width)) + own;
    assert_eq!(
        refused.outcome.messages.last().unwrap().text,
        format!("page 1: memory: need {need}, limit {memory}")
    );
}

/// Бриф S1-36, шаг 12: превью проходами рендера (строки растра k × dpi сводятся по ходу,
/// хвост — до следующего прохода) — те же байты, что одним проходом: со сглаживанием и
/// без, на прозрачном фоне и нет; проходы по 1, 3, 5 и 64 строки растра.
#[test]
fn passes_give_same_preview() {
    let pdf = page_with(
        40.0,
        30.0,
        "0.2 0.5 0 0.1 k 3 3 30 20 re f 1 0 0 0 k 10 5 m 35 28 l 5 25 l h f",
        &[],
    );
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let at = |transparent: bool, antialias: bool, pass_rows: u32| {
        let mut render = ifpdf_render::Options::new(72);
        render.page_box = ifpdf_model::BoxKind::Crop;
        render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
        render.pass_rows = pass_rows;
        let p = preview(
            &doc,
            &page,
            &PreviewOptions {
                render,
                antialias,
                transparent,
            },
        )
        .unwrap();
        format!(
            "{} {} {} {:?} {:?} {:?} {:?}",
            p.width, p.height, p.k, p.cmyk, p.rgb, p.alpha, p.warnings
        )
    };
    for transparent in [false, true] {
        for antialias in [true, false] {
            let one = at(transparent, antialias, 0);
            for rows in [1u32, 3, 5, 64] {
                assert!(
                    at(transparent, antialias, rows) == one,
                    "прозрачный {transparent}, сглаживание {antialias}, проходы по {rows}"
                );
            }
        }
    }
}

#[test]
fn not_ready_is_refused_and_draft_warns() {
    let source = page_with(20.0, 10.0, "0 0 1 rg 10 2 4 4 re f", &[SYNTH]);
    let refused = run(source.clone(), FileOptions::default());
    assert_error(&refused, "render.not_ready");
    assert!(
        refused
            .outcome
            .messages
            .last()
            .unwrap()
            .text
            .contains("R11+"),
        "{:?}",
        refused.outcome
    );
    // «Черновик»: PNG с предупреждением; без аннотаций неготового нет.
    let draft = run(
        source.clone(),
        FileOptions {
            draft: true,
            ..Default::default()
        },
    );
    let drafted = Image::decode(&draft);
    assert!(
        codes(&draft).iter().any(|c| c == "render.draft"),
        "{:?}",
        draft.outcome
    );
    // Предупреждения документа и страницы модели (здесь — нет `/Resources`) отказ не
    // теряет (ревью диффа части 4, Ж5).
    let mut kept = messages(&refused);
    kept.pop();
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(source.clone()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let model: Vec<_> = doc
        .warnings()
        .iter()
        .map(|w| (w.code.to_string(), w.text.clone()))
        .chain(
            page.warnings()
                .iter()
                .map(|w| (w.code.to_string(), format!("page 1: {}", w.text))),
        )
        .collect();
    assert!(!model.is_empty());
    assert_eq!(kept, model);
    let none = run(
        source,
        FileOptions {
            annotations: false,
            ..Default::default()
        },
    );
    assert_eq!(drafted.pixels, Image::decode(&none).pixels);
    assert!(!codes(&none).iter().any(|c| c == "render.draft"));
}

#[test]
fn reports_unreadable_and_encrypted_pdf_separately() {
    assert_error(
        &run(b"not a pdf".to_vec(), FileOptions::default()),
        "preview.open",
    );
    // Standard security handler, revision 2 (ISO 32000-1 §7.6.3.3, алгоритмы 2–4):
    // пароль пользователя — пустой или locked, владельца — owner.
    let encrypted = |o: &str, u: &str| {
        write_pdf(
            &[
                CATALOG,
                PAGES,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 10] >>",
                format!("<< /Filter /Standard /V 1 /R 2 /P -4 /O <{o}> /U <{u}> >>").as_bytes(),
            ],
            "/Encrypt 4 0 R /ID [<0102030405060708090a0b0c0d0e0f10><0102030405060708090a0b0c0d0e0f10>]",
        )
    };
    let locked = encrypted(
        "8df40f5d54bd4c9644693f33c07cb54f587dce1e2682fe9ecea6107a1ef630dd",
        "f374f8eaa08e82bfdebc7751f2bf8f104e65bae10181fb8f39c09671bcacebcd",
    );
    let open = encrypted(
        "c92422687facee686e373f10b5c7d04738053152f7e2ee30e11c69ec442576ab",
        "4f5c61371be19952d0b185493cdd4888a6b7932c9ea5c46fbf0d99fb8390637d",
    );
    // Сторож фикстур: первый открывается паролем locked, второй — пустым (так его
    // открывало прежнее превью на Hayro).
    assert!(hayro::hayro_syntax::Pdf::new_with_password(locked.clone(), "locked").is_ok());
    assert!(hayro::hayro_syntax::Pdf::new(locked.clone()).is_err());
    assert!(hayro::hayro_syntax::Pdf::new(open.clone()).is_ok());
    // Смена поведения (бриф Р7): шифрованный — отказ, и с пустым паролем.
    assert_error(&run(locked, FileOptions::default()), "preview.encrypted");
    assert_error(&run(open, FileOptions::default()), "preview.encrypted");
}

/// Вход прежнего теста прозрачного фона: `/Rotate 90`, CropBox, `/UserUnit 2`; белая
/// заливка, синяя под `/ca 0.45`, `Square` с видом.
fn transparent_source() -> Vec<u8> {
    let paint = stream(
        "",
        "1 1 1 rg 30 38 12 14 re f\nq /Half gs 0 0 1 rg 54 49 18 15 re f Q",
    );
    let appearance = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 15 11] /Resources << >>",
        "0 1 0 rg 0 0 15 11 re f",
    );
    write_pdf(
        &[
            CATALOG,
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /Rotate 90 /MediaBox [10 15 110 95] >>",
            b"<< /Type /Page /Parent 2 0 R /CropBox [20 25 100 85] /UserUnit 2
                 /Resources << /ExtGState << /Half << /ca 0.45 >> >> >>
                 /Contents 4 0 R /Annots [5 0 R] >>",
            &paint,
            b"<< /Type /Annot /Subtype /Square /Rect [80 27 95 38] /F 4 /AP << /N 6 0 R >> >>",
            &appearance,
        ],
        "",
    )
}

#[test]
fn transparent_background_alpha_is_ink_coverage() {
    let source = transparent_source();
    let result = run(
        source.clone(),
        FileOptions {
            transparent: true,
            ..Default::default()
        },
    );
    let image = Image::decode(&result);
    assert!(image.rgba);
    assert_eq!((image.width, image.height), (120, 160));
    assert_eq!(
        result.outcome.data,
        Some(
            json!({"page":1,"width":120,"height":160,"scale":1.0,"dpi":72,
                    "antialias":true,"k":4,"format":"png"})
        )
    );
    assert_eq!(image.pixels, Image::of(&library(&source, 72, true, true)));
    // Альфа — доля подпикселей с краской (Р5 п. 6): бумага и белая заливка прозрачны
    // (смена поведения: у Hayro белая заливка непрозрачна), краска под `/ca` — 255.
    assert_eq!(image.pixel(0, 0)[3], 0);
    assert_eq!(image.pixel(38, 32)[3], 0, "белая заливка");
    assert_eq!(image.pixel(62, 85)[3], 255, "синяя под /ca 0.45");
    // Печатная аннотация — по умолчанию в превью; `annotations: none` — нет.
    assert_eq!(image.pixel(14, 135)[3], 255, "аннотация");
    let none = run(
        source,
        FileOptions {
            transparent: true,
            annotations: false,
            ..Default::default()
        },
    );
    let none = Image::decode(&none);
    assert_eq!(none.pixel(14, 135)[3], 0);
    assert_eq!(none.pixel(62, 85), image.pixel(62, 85));
}

#[test]
fn jpeg_is_the_library_preview_encoded() {
    let source = transparent_source();
    let result = run(
        source.clone(),
        FileOptions {
            format: Format::Jpeg,
            ..Default::default()
        },
    );
    assert_done(&result);
    assert_eq!(result.outcome.data.as_ref().unwrap()["format"], "jpeg");
    let own = library(&source, 72, true, false);
    assert_eq!(result.outputs[0].bytes, own.jpeg(72, 90).unwrap());
    let q50 = run(
        source,
        FileOptions {
            format: Format::Jpeg,
            quality: 50,
            ..Default::default()
        },
    );
    assert_eq!(q50.outputs[0].bytes, own.jpeg(72, 50).unwrap());
    assert_ne!(q50.outputs[0].bytes, result.outputs[0].bytes);
}

#[test]
fn box_and_antialias_reach_the_renderer() {
    let source = transparent_source();
    let crop = Image::decode(&run(source.clone(), FileOptions::default()));
    let media = run(
        source.clone(),
        FileOptions {
            page_box: ifpdf_model::BoxKind::Media,
            ..Default::default()
        },
    );
    let data = media.outcome.data.clone().unwrap();
    // MediaBox 100 × 80 pt, `/UserUnit 2`, `/Rotate 90`.
    assert_eq!(
        (data["width"].clone(), data["height"].clone()),
        (json!(160), json!(200))
    );
    assert_ne!((crop.width, crop.height), (160, 200));
    // Края на долях пикселя: сглаживание их меняет.
    let fractional = page_with(20.0, 10.0, "0 0 1 rg 2.3 2.3 4.4 4.4 re f", &[]);
    let smooth = Image::decode(&run(fractional.clone(), FileOptions::default()));
    let plain = run(
        fractional,
        FileOptions {
            antialias: false,
            ..Default::default()
        },
    );
    assert_eq!(plain.outcome.data.as_ref().unwrap()["k"], 1);
    assert_eq!(plain.outcome.data.as_ref().unwrap()["antialias"], false);
    assert_ne!(Image::decode(&plain).pixels, smooth.pixels);
    assert!(!codes(&plain).iter().any(|c| c == crate::NO_AA));
}

#[test]
fn same_page_in_four_threads_gives_same_bytes() {
    // A9: одна страница в четырёх потоках — те же байты PNG и JPEG.
    let source = transparent_source();
    for ticket in [
        FileOptions::default(),
        FileOptions {
            format: Format::Jpeg,
            ..Default::default()
        },
    ] {
        let first = run(source.clone(), ticket.clone()).outputs;
        let outputs: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| run(source.clone(), ticket.clone()).outputs))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for out in outputs {
            assert_eq!(out, first, "{ticket:?}");
        }
    }
}

// Слои на листе: оракул — превью входа своим рендером (бриф S1-21, Р7; до S1-21 — Hayro),
// а не своя функция видимости: лист рисуется так же, как его входы.

const LAYERS: [&str; 3] = ["L1", "L2", "L3"];

/// Квадраты слоёв: L1 — синий, L2 — красный, L3 — зелёный.
fn fill(layer: &str) -> &'static str {
    match layer {
        "L1" => "0 0 1 rg 2 2 10 10 re f",
        "L2" => "1 0 0 rg 14 2 10 10 re f",
        _ => "0 1 0 rg 26 2 10 10 re f",
    }
}

fn marked(layers: &[&str]) -> String {
    let mut paint = String::from("0 0 0 rg 2 16 36 10 re f\n");
    for layer in layers {
        paint.push_str(&format!("/OC /{layer} BDC {} EMC\n", fill(layer)));
    }
    paint
}

fn plain_fills(layers: &[&str]) -> String {
    let mut paint = String::from("0 0 0 rg 2 16 36 10 re f\n");
    for layer in layers {
        paint.push_str(fill(layer));
        paint.push('\n');
    }
    paint
}

/// Вход 40×30 pt; OCG — объекты 5–7, `extra` — с 8-го.
fn layer_source(catalog: &str, paint: &str, extra: &[&str]) -> Vec<u8> {
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let content = stream("", paint);
    let ocgs = LAYERS.map(|name| format!("<< /Type /OCG /Name ({name}) >>"));
    let mut bodies: Vec<&[u8]> = vec![
        catalog.as_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 40 30] >>",
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R
             /Resources << /Properties << /L1 5 0 R /L2 6 0 R /L3 7 0 R >> >> >>",
        &content,
    ];
    bodies.extend(ocgs.iter().map(|body| body.as_bytes()));
    bodies.extend(extra.iter().map(|body| body.as_bytes()));
    write_pdf(&bodies, "")
}

/// Вход со слоями, тот же вход без `/OCProperties` и его видимая часть без слоёв.
struct Case {
    layered: Vec<u8>,
    unlayered: Vec<u8>,
    visible: Vec<u8>,
}

impl Case {
    fn new(properties: &str, visible: &[&str]) -> Self {
        Self {
            layered: layer_source(
                &format!("/OCProperties {properties}"),
                &marked(&LAYERS),
                &[],
            ),
            unlayered: layer_source("", &marked(&LAYERS), &[]),
            visible: layer_source("", &plain_fills(visible), &[]),
        }
    }
}

fn png(pdf: Vec<u8>) -> Vec<u8> {
    let result = run(
        pdf,
        FileOptions {
            dpi: 144,
            ..Default::default()
        },
    );
    assert_done(&result);
    result.outputs[0].bytes.clone()
}

/// Лист на новом ядре, как операция `layout` (бриф S1-33, посадка 2): страница 1 входа —
/// форма с группой по решению рендера о компоновщике, `(вход, x, y)` — размещения;
/// аннотации — счёт `Report` по подтипам. Output intents входов лист не сводит: это шаг
/// продукта (бриф S1-63, Т3), во входах этих тестов `/OutputIntents` нет.
struct Sheet {
    pdf: Vec<u8>,
    stamped: std::collections::BTreeMap<String, usize>,
    dropped: std::collections::BTreeMap<String, usize>,
}

fn layout(sources: &[&[u8]], width: f64, height: f64, origins: &[(usize, f64, f64)]) -> Sheet {
    use ifpdf_model::{
        Category, Dict, Document, FormGroup, FormOptions, Limits, Object, PageSpec, Put, Rect,
        SaveOptions, StreamData, Transfer, Version,
    };
    let docs: Vec<Document> = sources
        .iter()
        .map(|bytes| {
            Document::open(ifpdf_model::Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
        })
        .collect();
    let mut sheet = Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap();
    sheet
        .insert_pages(
            1,
            &[PageSpec::new(Rect {
                left: 0.0,
                bottom: 0.0,
                right: width,
                top: height,
            })],
        )
        .unwrap();
    let mut transfers: Vec<Transfer<'_>> = docs.iter().map(Transfer::new).collect();
    let (mut stamped, mut dropped) = (Default::default(), Default::default());
    let mut placed = Vec::new();
    for &(source, x, y) in origins {
        let doc = &docs[source - 1];
        let page = doc.page(1).unwrap().unwrap();
        let group = if ifpdf_render::Composes::new(doc, true)
            .unwrap()
            .page(&page)
            .unwrap()
        {
            FormGroup::Isolate
        } else {
            FormGroup::Drop
        };
        let moved = transfers[source - 1]
            .forms(&mut sheet, &[1], &FormOptions::new(group))
            .unwrap();
        for (into, from) in [
            (&mut stamped, &moved.report.stamped),
            (&mut dropped, &moved.report.dropped),
        ] {
            let into: &mut std::collections::BTreeMap<String, usize> = into;
            for (name, count) in from {
                *into
                    .entry(String::from_utf8_lossy(name.as_bytes()).into_owned())
                    .or_default() += count;
            }
        }
        placed.push((moved.value[0].id, x, y));
    }
    sheet
        .edit_pages(|edit| {
            let mut paint = String::new();
            for (id, x, y) in &placed {
                let name = edit.add_resource(
                    1,
                    Category::XObject,
                    Object::Ref(*id),
                    None,
                    &std::collections::BTreeSet::new(),
                )?;
                paint.push_str(&format!(
                    "q 1 0 0 1 {x} {y} cm /{} Do Q\n",
                    String::from_utf8_lossy(name.as_bytes())
                ));
            }
            let part = edit.batch().add(Put::Stream {
                dict: Dict::default(),
                data: StreamData::Plain(paint.into_bytes().into()),
            })?;
            edit.set_contents(1, &[part])
        })
        .unwrap();
    Sheet {
        pdf: sheet.save(&SaveOptions::default()).unwrap().bytes.to_vec(),
        stamped,
        dropped,
    }
}

fn sheet(sources: &[&[u8]], width: f64, height: f64, origins: &[(usize, f64)]) -> Vec<u8> {
    let placements: Vec<_> = origins
        .iter()
        .map(|&(source, x)| (source, x, 5.0))
        .collect();
    layout(sources, width, height, &placements).pdf
}

#[test]
fn merged_layers_hide_what_each_source_hides() {
    let all = "[5 0 R 6 0 R 7 0 R]";
    let cases = [
        Case::new(
            &format!("<< /OCGs {all} /D << /BaseState /OFF /ON [5 0 R] >> >>"),
            &["L1"],
        ),
        Case::new(
            &format!("<< /OCGs {all} /D << /OFF [6 0 R] /Locked [6 0 R] >> >>"),
            &["L1", "L3"],
        ),
        // L3 в /D нигде не названа: неверное раскрытие /Unchanged её спрячет.
        Case::new(
            &format!("<< /OCGs {all} /D << /BaseState /Unchanged /OFF [6 0 R] >> >>"),
            &["L1", "L3"],
        ),
    ];
    let plain = layer_source("", &plain_fills(&LAYERS), &[]);
    let origins = [(1, 0.0), (2, 50.0), (3, 100.0), (4, 150.0)];
    let build = |pick: fn(&Case) -> &[u8]| {
        let sources: Vec<&[u8]> = cases.iter().map(pick).chain([plain.as_slice()]).collect();
        png(sheet(&sources, 200.0, 40.0, &origins))
    };
    let merged = build(|case| &case.layered);
    assert_ne!(merged, build(|case| &case.unlayered));
    assert_eq!(merged, build(|case| &case.visible));
}

// Аннотации на листе: вход рисует превью с печатными аннотациями (до S1-21 — Hayro
// с `true`), выход — превью листа, где страница стоит в 0,0 и
// лист равен видимой области, а аннотации впечатаны в содержимое.

/// Содержимое страницы оставляет состояние графики грязным: цвет и толщина без `Q`,
/// лишний `q` и `cm`. Штамп, дописанный в содержимое, унаследовал бы это состояние.
const DIRTY: &str =
    "q 0.9 0.9 0.9 rg 0 0 200 200 re f Q 0 0 1 RG 3 w 0 0 1 rg 2 0 0 2 5 5 cm q 0 0 20 20 re f";

/// Внешние виды — объекты 5–9, `/OC` — объект 10. Ни один не задаёт толщину линии и
/// цвет штриха, у двух не задан цвет заливки.
fn appearances() -> Vec<Vec<u8>> {
    vec![
        stream(
            "/Type /XObject /Subtype /Form /BBox [10 10 60 40] /Matrix [0 1 -1 0 0 0] /Resources << >>",
            "10 10 m 60 40 l S 30 15 5 5 re f 0 1 0 rg 20 20 20 10 re f",
        ),
        stream(
            "/BBox [0 0 40 40] /Resources << >>",
            "1 0 0 rg 0 0 40 40 re f 0 0 m 40 40 l S",
        ),
        stream(
            "/BBox [0 0 40 40] /Resources << >>",
            "0 0 1 rg 0 0 40 40 re f",
        ),
        stream(
            "/Subtype /Form /BBox [0 0 10 10] /Resources << >>",
            "0 0 10 10 re f",
        ),
        stream(
            "/Subtype /Form /BBox [0 0 20 5] /Resources << >>",
            "0 0 0 1 k 0 0 20 5 re f",
        ),
        b"<< /Type /OCG /Name (Marks) >>".to_vec(),
    ]
}

const STAMP: &str = "/Subtype /Stamp /Rect [120 20 180 60] /F 4 /AP << /N 5 0 R >>";
const WIDGET: &str = "/Subtype /Widget /FT /Btn /T (w) /Rect [20 120 60 160] /F 4 /AS /On /AP << /N << /On 6 0 R /Off 7 0 R >> >>";
const TRANSLUCENT: &str = "/Subtype /Stamp /Rect [120 120 180 180] /F 4 /CA 0.5 /AP << /N 8 0 R >>";
const MARK: &str = "/Subtype /PrinterMark /Rect [150 5 190 15] /F 4 /AP << /N 9 0 R >>";

/// Вход 200×200 с аннотациями `annots`; `page` и `catalog` дописываются в словари.
fn annotated_source(catalog: &str, page: &str, annots: &[&str]) -> Vec<u8> {
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let list = annots
        .iter()
        .map(|annot| format!("<< /Type /Annot {annot} >>"))
        .collect::<Vec<_>>()
        .join(" ");
    let page = format!("<< /Type /Page /Parent 2 0 R {page} /Contents 4 0 R /Annots [{list}] >>");
    let content = stream("", DIRTY);
    let extra = appearances();
    let mut bodies: Vec<&[u8]> = vec![
        catalog.as_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>",
        page.as_bytes(),
        &content,
    ];
    bodies.extend(extra.iter().map(Vec::as_slice));
    write_pdf(&bodies, "")
}

/// PNG превью входа с печатными аннотациями (`annotations`) или без них.
fn input_png(pdf: &[u8], scale: f32, annotations: bool) -> Vec<u8> {
    let annotations = if annotations { "print" } else { "none" };
    let result = run(
        pdf.to_vec(),
        FileOptions {
            dpi: dpi_of(scale),
            annotations: annotations == "print",
            ..Default::default()
        },
    );
    assert_done(&result);
    result.outputs[0].bytes.clone()
}

/// Лист из страницы входа в 0,0 размера её видимой области.
fn sheet_of(pdf: &[u8]) -> Sheet {
    let (width, height) = visible_size(pdf);
    layout(&[pdf], width, height, &[(1, 0.0, 0.0)])
}

/// Видимый размер страницы 1 входа, pt: размер формы переноса (`Transfer::forms`) — CropBox
/// с `/Rotate` и `/UserUnit`.
fn visible_size(pdf: &[u8]) -> (f64, f64) {
    use ifpdf_model::{Document, FormGroup, FormOptions, Limits, Transfer, Version};
    let source =
        Document::open(ifpdf_model::Bytes::from(pdf.to_vec()), &Limits::default()).unwrap();
    let mut sheet = Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap();
    let moved = Transfer::new(&source)
        .forms(&mut sheet, &[1], &FormOptions::new(FormGroup::Drop))
        .unwrap();
    moved.value[0].size
}

/// PNG превью листа в «черновике»: `layout` оборачивает содержимое страницы в
/// форму, и лишний `q` грязного содержимого ([`DIRTY`]) остаётся без `Q` уже в конце
/// потока формы — это починка gs (`gs_repair`, «Илья»), а не класс А, как в конце
/// содержимого страницы. «Черновик» чинит её как gs (закрывает `q` в конце формы), и
/// картинка листа сравнима с картинкой входа (строка очереди о `layout`). Пропущено и
/// починено только это: иные сообщения роняют тест (ревью диффа части 4, Ж4).
fn sheet_png(pdf: &[u8], scale: f32) -> Vec<u8> {
    let sheet = sheet_of(pdf).pdf;
    let result = run(
        sheet.clone(),
        FileOptions {
            dpi: dpi_of(scale),
            draft: true,
            ..Default::default()
        },
    );
    assert_done(&result);
    let expected = [
        (
            "render.draft",
            "page 1: 'draft': skipped what is not ready: Ilya: gs_repair",
        ),
        (
            "pdf.gs_repair",
            "page 1: q without Q at the end of the region stream",
        ),
    ]
    .map(|(code, text)| (code.to_string(), text.to_string()));
    assert_eq!(messages(&result), expected);
    // Без «черновика» лист отказывает той же починкой. Когда `layout` закроет `q`, тест
    // упадёт здесь: «черновик» листа снять.
    let refused = run(
        sheet,
        FileOptions {
            dpi: dpi_of(scale),
            ..Default::default()
        },
    );
    assert_error(&refused, "render.not_ready");
    assert_eq!(
        refused.outcome.messages.last().unwrap().text,
        "page 1: Ilya: gs_repair"
    );
    result.outputs[0].bytes.clone()
}

fn counts(pairs: &[(&str, usize)]) -> std::collections::BTreeMap<String, usize> {
    pairs
        .iter()
        .map(|(subtype, count)| (subtype.to_string(), *count))
        .collect()
}

#[test]
fn printable_annotations_print_as_readers_draw_them() {
    for page in ["", "/Rotate 90 /CropBox [10 5 190 195]"] {
        let source = annotated_source("", page, &[STAMP, WIDGET, TRANSLUCENT, MARK]);
        let sheet = sheet_of(&source);
        assert_eq!(
            sheet.stamped,
            counts(&[("PrinterMark", 1), ("Stamp", 2), ("Widget", 1)]),
            "{page}"
        );
        assert!(sheet.dropped.is_empty());
        for scale in [1.0, 2.0] {
            let expected = input_png(&source, scale, true);
            assert_ne!(
                input_png(&source, scale, false),
                expected,
                "страж: аннотации видны"
            );
            assert_eq!(sheet_png(&source, scale), expected, "{page} × {scale}");
        }
    }
}

#[test]
fn printer_mark_is_printed() {
    let source = annotated_source("", "", &[MARK]);
    let expected = input_png(&source, 2.0, true);
    assert_ne!(input_png(&source, 2.0, false), expected);
    assert_eq!(sheet_png(&source, 2.0), expected);
}

#[test]
fn unprinted_annotations_are_left_out() {
    let hidden_state = WIDGET.replace("/AS /On", "/AS /Missing");
    let unprinted = "/Subtype /Stamp /Rect [20 20 80 60] /AP << /N 5 0 R >>";
    let source = annotated_source("", "", &[STAMP, unprinted, &hidden_state]);
    let reference = annotated_source("", "", &[STAMP]);
    let expected = input_png(&reference, 1.0, true);
    let printed_stamp = format!("{unprinted} /F 4");
    let printed = annotated_source("", "", &[STAMP, &printed_stamp, &hidden_state]);
    assert_ne!(
        input_png(&printed, 1.0, true),
        expected,
        "страж: тот же штамп с флагом Print виден"
    );
    assert_eq!(input_png(&source, 1.0, true), expected);
    assert_eq!(sheet_png(&source, 1.0), expected);
    let sheet = sheet_of(&source);
    assert_eq!(sheet.stamped, counts(&[("Stamp", 1)]));
    assert_eq!(sheet.dropped, counts(&[("Stamp", 1), ("Widget", 1)]));
}

#[test]
fn annotation_layer_decides_visibility_on_the_sheet() {
    let annot = format!("{STAMP} /OC 10 0 R");
    let hidden = "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>";
    let shown = "/OCProperties << /OCGs [10 0 R] /D << >> >>";
    let without = input_png(&annotated_source(hidden, "", &[]), 1.0, true);
    assert_eq!(
        sheet_png(&annotated_source(hidden, "", &[&annot]), 1.0),
        without
    );
    let visible = annotated_source(shown, "", &[&annot]);
    let with = input_png(&visible, 1.0, true);
    assert_ne!(with, without);
    assert_eq!(sheet_png(&visible, 1.0), with);
}

// ---------- A8 операции: пределы (release, по одному, `--ignored`) ----------

/// Страница `w × h` pt: K на всю страницу и голубой квадрат с краями на долях пикселя.
fn filled(w: f64, h: f64) -> Vec<u8> {
    let paint = format!("0 0 0 1 k 0 0 {w} {h} re f 1 0 0 0 k 10.3 10.3 100.4 100.4 re f");
    page_with(w, h, &paint, &[])
}

/// A8: превью A4 при 300 dpi со сглаживанием — k = 4 в пределе превью 1 ГиБ,
/// без `render.aa`; файл — превью библиотеки с теми же параметрами.
#[test]
#[ignore]
fn a8_operation_a4_300_keeps_k4() {
    let a4 = filled(595.0, 842.0);
    let started = std::time::Instant::now();
    let result = run(
        a4.clone(),
        FileOptions {
            dpi: 300,
            ..Default::default()
        },
    );
    let elapsed = started.elapsed();
    let image = Image::decode(&result);
    assert_eq!(result.outcome.data.as_ref().unwrap()["k"], 4);
    assert!(!codes(&result).iter().any(|c| c == crate::NO_AA));
    let own = library(&a4, 300, true, false);
    assert_eq!(own.k, 4);
    assert_eq!(image.pixels, Image::of(&own));
    eprintln!(
        "A8 операции: A4 300 dpi — {} × {}, k = 4, {} мс",
        image.width,
        image.height,
        elapsed.as_millis()
    );
}

/// A8: превью A3 при 600 dpi со сглаживанием — k = 4 и 2 не входят в 1 ГиБ:
/// k = 1 и предупреждение `render.aa`; файл тот же, что без сглаживания.
#[test]
#[ignore]
fn a8_operation_a3_600_falls_back_to_k1() {
    let a3 = filled(842.0, 1191.0);
    let started = std::time::Instant::now();
    let result = run(
        a3.clone(),
        FileOptions {
            dpi: 600,
            ..Default::default()
        },
    );
    let elapsed = started.elapsed();
    assert_done(&result);
    let data = result.outcome.data.clone().unwrap();
    assert_eq!(data["k"], 1);
    assert_eq!(data["antialias"], true);
    assert!(
        codes(&result).iter().any(|c| c == crate::NO_AA),
        "{:?}",
        result.outcome
    );
    let plain = run(
        a3,
        FileOptions {
            dpi: 600,
            antialias: false,
            ..Default::default()
        },
    );
    assert_eq!(result.outputs, plain.outputs);
    eprintln!(
        "A8 операции: A3 600 dpi — {} × {}, k = 1, render.aa, {} мс",
        data["width"],
        data["height"],
        elapsed.as_millis()
    );
}

/// One 40 × 40 pt page with page dictionary entries `page` and content `paint`.
fn group_source(page: &str, paint: &str) -> Vec<u8> {
    let page =
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R {page} >>");
    let content = stream("", paint);
    write_pdf(&[CATALOG, PAGES, page.as_bytes(), &content], "")
}

/// CMYK plates (`ifpdf_render::render`, 72 dpi) of page 1 of `pdf`.
fn cmyk_plates(pdf: &[u8], bpc: bool) -> ifpdf_render::Plates {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let mut options = ifpdf_render::Options::new(72);
    options.bpc = bpc;
    ifpdf_render::render(&doc, &page, &options).unwrap().plates
}

/// S1-50 C9, step 5.3 (D:256): a page whose group `/CS /DeviceRGB` acts without transparency in
/// its resources (ISO 32000-2 §11.4.7, Table 145) keeps its group on a sheet (`Composes`); on a
/// two-page sheet each page area equals that page rendered alone, plate by plate, in both BPC
/// branches. The second page has no group: its area stays K only.
#[test]
fn page_cs_group_kept_on_sheet() {
    let paint = "0 0 0 1 k 0 0 40 40 re f 0.2 0.7 0.4 rg 10 10 20 20 re f";
    let rgb = group_source("/Group << /S /Transparency /CS /DeviceRGB >>", paint);
    let plain = group_source("", paint);
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(rgb.clone()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert!(
        ifpdf_render::Composes::new(&doc, true)
            .unwrap()
            .page(&page)
            .unwrap(),
        "Composes keeps the page group"
    );
    let sheet = layout(
        &[&rgb, &plain],
        80.0,
        40.0,
        &[(1, 0.0, 0.0), (2, 40.0, 0.0)],
    )
    .pdf;
    for bpc in [false, true] {
        let whole = cmyk_plates(&sheet, bpc);
        assert_eq!((whole.width, whole.height), (80, 40));
        for (source, x0) in [(&rgb, 0usize), (&plain, 40)] {
            let alone = cmyk_plates(source, bpc);
            assert_eq!(alone.planes.len(), whole.planes.len());
            for (a, w) in alone.planes.iter().zip(&whole.planes) {
                let (ifpdf_render::Samples::U8(a), ifpdf_render::Samples::U8(w)) =
                    (&a.samples, &w.samples)
                else {
                    panic!("8-bit plates");
                };
                for y in 0..40 {
                    assert_eq!(
                        &a[y * 40..y * 40 + 40],
                        &w[y * 80 + x0..y * 80 + x0 + 40],
                        "page at x {x0}, row {y}, bpc {bpc}"
                    );
                }
            }
        }
        // The two pages differ: the group composes K in RGB (C9), the plain page keeps K.
        let k = |x: usize| match &whole.planes[0].samples {
            ifpdf_render::Samples::U8(v) => v[20 * 80 + x],
            ifpdf_render::Samples::U16(v) => (v[20 * 80 + x] >> 8) as u8,
        };
        assert!(k(2) > 0 && k(42) == 0, "C of K: {} and {}", k(2), k(42));
    }
}
