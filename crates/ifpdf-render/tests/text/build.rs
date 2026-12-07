//! Построитель PDF синтетики текста (бриф S1-18, A5): шрифты из фикстур `ifpdf-font`
//! и Liberation карты, страница с ресурсами `/Font`, ширины `/Widths` из программы.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ifpdf_content::{Flow, Font, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_model::{Bytes, Document, Limits};

/// Байты фикстуры `crates/ifpdf-font/tests/fixtures/<name>`.
pub fn fixture(name: &str) -> Arc<[u8]> {
    load(&format!("tests/fixtures/{name}"))
}

/// Байты TTF карты `crates/ifpdf-font/fonts/liberation-2.1.5/<name>.ttf`.
pub fn liberation(name: &str) -> Arc<[u8]> {
    load(&format!("fonts/liberation-2.1.5/{name}.ttf"))
}

fn load(rel: &str) -> Arc<[u8]> {
    static FILES: OnceLock<Mutex<BTreeMap<String, Arc<[u8]>>>> = OnceLock::new();
    let files = FILES.get_or_init(Default::default);
    let mut files = files.lock().unwrap();
    files
        .entry(rel.to_string())
        .or_insert_with(|| {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../ifpdf-font")
                .join(rel);
            Arc::from(std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        })
        .clone()
}

/// LS — Liberation Sans 2.1.5 целиком (GID как у §19).
pub fn ls() -> Arc<[u8]> {
    liberation("LiberationSans-Regular")
}

/// Копия TrueType, у которой сегменты подтаблицы cmap (3,0) формата 4 с кодами
/// 0xF000–0xF0FF перенесены в 0x`high`00–0x`high`FF (ISO 32000-1 §9.6.6.4: у (3,0) —
/// диапазоны 0xF000, 0xF100 и 0xF200). Глифы те же: `idDelta` уменьшен на сдвиг.
pub fn cmap30_high(data: &[u8], high: u8) -> Arc<[u8]> {
    let u16_at = |d: &[u8], at: usize| u16::from_be_bytes([d[at], d[at + 1]]);
    let u32_at = |d: &[u8], at: usize| u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    let mut out = data.to_vec();
    let tables = usize::from(u16_at(data, 4));
    let cmap = (0..tables)
        .map(|i| 12 + 16 * i)
        .find(|&rec| &data[rec..rec + 4] == b"cmap")
        .map(|rec| u32_at(data, rec + 8) as usize)
        .expect("cmap");
    let subtables = usize::from(u16_at(data, cmap + 2));
    let shift = (u16::from(high) - 0xF0) << 8;
    for i in 0..subtables {
        let rec = cmap + 4 + 8 * i;
        if (u16_at(data, rec), u16_at(data, rec + 2)) != (3, 0) {
            continue;
        }
        let t = cmap + u32_at(data, rec + 4) as usize;
        assert_eq!(u16_at(data, t), 4, "формат 4");
        let seg = usize::from(u16_at(data, t + 6)) / 2;
        let (ends, starts) = (t + 14, t + 16 + 2 * seg);
        let (deltas, ranges) = (starts + 2 * seg, starts + 4 * seg);
        for k in 0..seg {
            let (start, end) = (u16_at(data, starts + 2 * k), u16_at(data, ends + 2 * k));
            if start >> 8 != 0xF0 || end >> 8 != 0xF0 {
                continue;
            }
            assert_eq!(u16_at(data, ranges + 2 * k), 0, "idRangeOffset 0");
            let delta = u16_at(data, deltas + 2 * k).wrapping_sub(shift);
            out[starts + 2 * k..starts + 2 * k + 2].copy_from_slice(&(start + shift).to_be_bytes());
            out[ends + 2 * k..ends + 2 * k + 2].copy_from_slice(&(end + shift).to_be_bytes());
            out[deltas + 2 * k..deltas + 2 * k + 2].copy_from_slice(&delta.to_be_bytes());
        }
    }
    Arc::from(out)
}

/// Копия TrueType с таблицей `post` версии 3.0: имён глифов нет (FreeType снимает
/// `FT_FACE_FLAG_GLYPH_NAMES` при `FormatType` 3.0, `src/sfnt/sfobjs.c` 2.15.0).
pub fn post3(data: &[u8]) -> Arc<[u8]> {
    let mut out = data.to_vec();
    let tables = usize::from(u16::from_be_bytes([data[4], data[5]]));
    for k in 0..tables {
        let at = 12 + 16 * k;
        if &data[at..at + 4] == b"post" {
            let offset = u32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
            out[offset..offset + 4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
            return Arc::from(out);
        }
    }
    panic!("нет таблицы post");
}

/// Объекты PDF: номер — место в списке + 1.
#[derive(Default)]
pub struct Objects(Vec<Vec<u8>>);

impl Objects {
    pub fn add(&mut self, body: impl Into<Vec<u8>>) -> u32 {
        self.0.push(body.into());
        self.0.len() as u32
    }

    pub fn reserve(&mut self) -> u32 {
        self.add(Vec::new())
    }

    pub fn set(&mut self, n: u32, body: impl Into<Vec<u8>>) {
        self.0[n as usize - 1] = body.into();
    }
}

/// Поток: ключи словаря и данные.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Программа шрифта: ключ дескриптора, ключи потока и байты.
#[derive(Clone)]
pub struct Program {
    pub key: &'static str,
    pub dict: String,
    pub data: Arc<[u8]>,
}

impl Program {
    pub fn truetype(data: Arc<[u8]>) -> Program {
        Program {
            key: "FontFile2",
            dict: String::new(),
            data,
        }
    }

    pub fn type1(data: Arc<[u8]>) -> Program {
        Program {
            key: "FontFile",
            dict: "/Length1 0 /Length2 0 /Length3 0".into(),
            data,
        }
    }

    pub fn file3(subtype: &str, data: Arc<[u8]>) -> Program {
        Program {
            key: "FontFile3",
            dict: format!("/Subtype /{subtype}"),
            data,
        }
    }
}

/// Шрифт страницы.
#[derive(Clone)]
pub enum FontDef {
    /// Простой: `/Subtype`, `/BaseFont`, ключи сверх них (`/Encoding`, `/Widths` …),
    /// флаги дескриптора (`None` — без дескриптора), программа.
    Simple {
        subtype: &'static str,
        base: String,
        keys: String,
        flags: Option<u32>,
        program: Option<Program>,
    },
    /// Type0 с одним потомком: `/Encoding` Type0, ключи потомка, программа.
    Type0 {
        encoding: String,
        descendant: String,
        program: Option<Program>,
    },
    /// Словарь целиком (Type 3 и прочее): тело с `{n}` — номера объектов `extra`.
    Raw { body: String, extra: Vec<Vec<u8>> },
}

impl FontDef {
    pub fn simple(
        subtype: &'static str,
        base: &str,
        keys: &str,
        flags: u32,
        program: Option<Program>,
    ) -> FontDef {
        FontDef::Simple {
            subtype,
            base: base.into(),
            keys: keys.into(),
            flags: Some(flags),
            program,
        }
    }

    /// Простой TrueType из байтов `data`, флаг 32, WinAnsi, `/Widths` из программы.
    pub fn tt(data: Arc<[u8]>) -> FontDef {
        FontDef::simple(
            "TrueType",
            "PdfeTest",
            "/Encoding /WinAnsiEncoding",
            32,
            Some(Program::truetype(data)),
        )
        .with_widths(32, 255)
    }

    /// Ключи сверх прежних.
    pub fn keys(mut self, more: &str) -> FontDef {
        if let FontDef::Simple { keys, .. } = &mut self {
            keys.push(' ');
            keys.push_str(more);
        }
        self
    }

    /// `/FirstChar`, `/LastChar`, `/Widths` из программы (округлённые ширины
    /// `linearHoriAdvance`, ответ `ifpdf-font`): те же числа читают gs и мы.
    pub fn with_widths(self, first: u32, last: u32) -> FontDef {
        let widths = program_widths(&self, first, last);
        let list: Vec<String> = widths.iter().map(|w| w.to_string()).collect();
        self.keys(&format!(
            "/FirstChar {first} /LastChar {last} /Widths [{}]",
            list.join(" ")
        ))
    }

    /// Ширина кода по `/FirstChar` и `/Widths` словаря, в тысячных кегля (у Type 3 этих
    /// тестов `FontMatrix` — 0,001); `None` — нет ключей или код вне `/Widths`.
    pub fn width(&self, code: u8) -> Option<f64> {
        let text = match self {
            FontDef::Simple { keys, .. } => keys.as_str(),
            FontDef::Raw { body, .. } => body.as_str(),
            FontDef::Type0 { .. } => return None,
        };
        let after = |key: &str| text.split_once(key).map(|(_, rest)| rest.trim_start());
        let first: u32 = after("/FirstChar")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        let list = after("/Widths")?.strip_prefix('[')?.split_once(']')?.0;
        let index = u32::from(code).checked_sub(first)?;
        list.split_whitespace()
            .nth(usize::try_from(index).ok()?)?
            .parse()
            .ok()
    }

    /// Объекты шрифта; номер словаря шрифта.
    pub fn build(&self, objects: &mut Objects) -> u32 {
        match self {
            FontDef::Simple {
                subtype,
                base,
                keys,
                flags,
                program,
            } => {
                let descriptor = flags.map(|flags| descriptor(objects, base, flags, program));
                let fd = descriptor
                    .map(|n| format!(" /FontDescriptor {n} 0 R"))
                    .unwrap_or_default();
                objects.add(format!(
                    "<< /Type /Font /Subtype /{subtype} /BaseFont /{base} {keys}{fd} >>"
                ))
            }
            FontDef::Type0 {
                encoding,
                descendant,
                program,
            } => {
                let fd = descriptor(objects, "PdfeTest", 4, program);
                let child = objects.add(format!(
                    "<< /Type /Font {descendant} /BaseFont /PdfeTest /CIDSystemInfo << \
                     /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                     /FontDescriptor {fd} 0 R >>"
                ));
                objects.add(format!(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding {encoding} \
                     /DescendantFonts [{child} 0 R] >>"
                ))
            }
            FontDef::Raw { body, extra } => {
                // `{k}` — номер объекта `extra[k]`; подстановка — в словаре и в словаре
                // потока (до `stream`), не в данных.
                let numbers: Vec<u32> = extra.iter().map(|_| objects.reserve()).collect();
                let subst = |bytes: &[u8]| -> Vec<u8> {
                    let end = bytes
                        .windows(7)
                        .position(|w| w == b"stream\n")
                        .unwrap_or(bytes.len());
                    let mut head = String::from_utf8(bytes[..end].to_vec()).unwrap();
                    for (k, n) in numbers.iter().enumerate() {
                        head = head.replace(&format!("{{{k}}}"), &n.to_string());
                    }
                    let mut out = head.into_bytes();
                    out.extend_from_slice(&bytes[end..]);
                    out
                };
                for (n, body) in numbers.iter().zip(extra) {
                    objects.set(*n, subst(body));
                }
                objects.add(subst(body.as_bytes()))
            }
        }
    }
}

fn descriptor(objects: &mut Objects, base: &str, flags: u32, program: &Option<Program>) -> u32 {
    let file = program.as_ref().map(|p| {
        let n = objects.add(stream(&p.dict, &p.data));
        format!(" /{} {n} 0 R", p.key)
    });
    objects.add(format!(
        "<< /Type /FontDescriptor /FontName /{base} /Flags {flags} \
         /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
         /CapHeight 700 /StemV 80{} >>",
        file.unwrap_or_default()
    ))
}

/// Страница: MediaBox `w × h` pt, шрифты `/F0`, `/F1`, …, содержимое, прочие ресурсы.
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub fonts: Vec<FontDef>,
    pub content: String,
    pub resources: String,
    /// Слой `/oc1` выключен (`/OCProperties /D /OFF`): содержимое `/OC /oc1 BDC … EMC`
    /// скрыто (ISO 32000-1 §8.11.3.1).
    pub hidden: bool,
    /// Свои объекты (тела); в `resources` их номера — `{o0}`, `{o1}`, …
    pub objects: Vec<Vec<u8>>,
}

impl Page {
    pub fn new(width: f64, height: f64, fonts: Vec<FontDef>, content: impl Into<String>) -> Page {
        Page {
            width,
            height,
            fonts,
            content: content.into(),
            resources: String::new(),
            hidden: false,
            objects: Vec::new(),
        }
    }

    /// Та же страница со скрытым слоем `/oc1`.
    pub fn with_hidden(mut self) -> Page {
        self.hidden = true;
        self
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut objects = Objects::default();
        let catalog = objects.reserve();
        let pages = objects.reserve();
        let page = objects.reserve();
        let content = objects.add(stream("", self.content.as_bytes()));
        let fonts: Vec<String> = self
            .fonts
            .iter()
            .enumerate()
            .map(|(k, f)| format!("/F{k} {} 0 R", f.build(&mut objects)))
            .collect();
        let mut resources = self.resources.clone();
        for (k, body) in self.objects.iter().enumerate() {
            let n = objects.add(body.clone());
            resources = resources.replace(&format!("{{o{k}}}"), &n.to_string());
        }
        let (properties, oc) = if self.hidden {
            let ocg = objects.add("<< /Type /OCG /Name (L) >>");
            (
                format!(" /Properties << /oc1 {ocg} 0 R >>"),
                format!(" /OCProperties << /OCGs [{ocg} 0 R] /D << /OFF [{ocg} 0 R] >> >>"),
            )
        } else {
            (String::new(), String::new())
        };
        objects.set(
            catalog,
            format!("<< /Type /Catalog /Pages {pages} 0 R{oc} >>"),
        );
        objects.set(
            pages,
            format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"),
        );
        objects.set(
            page,
            format!(
                "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 {} {}] /Resources << \
                 /Font << {} >> {}{properties} >> /Contents {content} 0 R >>",
                fmt(self.width),
                fmt(self.height),
                fonts.join(" "),
                resources
            ),
        );
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.0.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        let size = objects.0.len() + 1;
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size {size} /Root {catalog} 0 R >>\nstartxref\n{xref}\n%%EOF\n")
                .as_bytes(),
        );
        out
    }
}

/// Число без экспоненты и лишних нулей.
pub fn fmt(v: f64) -> String {
    let mut s = format!("{v:.10}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".into() } else { s }
}

/// Строка PDF в скобках: `(`, `)`, `\` экранируются, байты не ASCII — `\ooo`.
pub fn pdf_string(bytes: &[u8]) -> String {
    let mut out = String::from("(");
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(char::from(b));
            }
            0x20..=0x7e => out.push(char::from(b)),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push(')');
    out
}

/// Ширины кодов `first..=last` шрифта `font` из программы (тысячные, округлённые).
fn program_widths(font: &FontDef, first: u32, last: u32) -> Vec<i64> {
    let bytes = Page::new(10.0, 10.0, vec![font.clone()], "BT /F0 1 Tf (A) Tj ET").bytes();
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    struct First(Option<Arc<Font>>);
    impl Sink for First {
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, .. } = &paint.kind {
                self.0.get_or_insert_with(|| Arc::clone(font));
            }
            Flow::Continue
        }
    }
    let mut sink = First(None);
    interpreter.run(&page, &mut sink).unwrap();
    let font = sink.0.expect("шрифт показа");
    let library = ifpdf_font::Library::new(&ifpdf_font::Limits::default().freetype).unwrap();
    let mut fonts = ifpdf_font::Fonts::new(&doc, &library, &ifpdf_font::Limits::default()).unwrap();
    (first..=last)
        .map(|code| {
            fonts
                .metrics(&font, code)
                .map(|m| m.advance.round() as i64)
                .unwrap_or(0)
        })
        .collect()
}

/// Глиф первого кода показа `content` на странице `page` при `dpi` — контур (§6.2) по
/// ответу `ifpdf-font`. Только для выбора кеглей у порога (семейство Р): проверку даёт
/// сверка с gs.
pub fn is_outline(page: &Page, dpi: u32) -> bool {
    let bytes = page.bytes();
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
    let doc_page = doc.page(1).unwrap().unwrap();
    let geometry = ifpdf_render::geometry(&doc_page, &ifpdf_render::Options::new(dpi))
        .unwrap()
        .value;
    let options = Options {
        device: geometry.device,
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options).unwrap().value;
    struct First(Option<(Arc<Font>, u32, [f32; 6])>);
    impl Sink for First {
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, glyphs } = &paint.kind
                && self.0.is_none()
                && let Some(g) = glyphs.first()
                && let Some(gs) = g.gs
            {
                self.0 = Some((Arc::clone(font), g.code, gs.matrix));
            }
            Flow::Continue
        }
    }
    let mut sink = First(None);
    interpreter.run(&doc_page, &mut sink).unwrap();
    let (font, code, matrix) = sink.0.expect("глиф показа");
    let library = ifpdf_font::Library::new(&ifpdf_font::Limits::default().freetype).unwrap();
    let mut fonts = ifpdf_font::Fonts::new(&doc, &library, &ifpdf_font::Limits::default()).unwrap();
    matches!(
        fonts.glyph(&font, code, matrix, dpi),
        Ok(ifpdf_font::GlyphImage::Outline(_))
    )
}

/// Число DICT CFF: целое — 5 байт (оператор 29), иначе — вещественное BCD (оператор 30,
/// TN 5176 табл. 5) по десятичной записи `f64`.
fn dict_number(out: &mut Vec<u8>, v: f64) {
    if v.fract() == 0.0 && v.abs() < 2e9 {
        out.push(29);
        out.extend_from_slice(&(v as i32).to_be_bytes());
        return;
    }
    let text = format!("{v}");
    let mut nibbles: Vec<u8> = text
        .bytes()
        .map(|b| match b {
            b'0'..=b'9' => b - b'0',
            b'.' => 0xa,
            b'-' => 0xe,
            _ => panic!("число {text}"),
        })
        .collect();
    nibbles.push(0xf);
    if nibbles.len() % 2 == 1 {
        nibbles.push(0xf);
    }
    out.push(30);
    out.extend(nibbles.chunks(2).map(|p| p[0] << 4 | p[1]));
}

/// INDEX CFF с `offSize` 4.
fn cff_index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    out.push(4);
    let mut at = 1u32;
    out.extend_from_slice(&at.to_be_bytes());
    for item in items {
        at += item.len() as u32;
        out.extend_from_slice(&at.to_be_bytes());
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

/// CID-keyed CFF (TN 5176) для ширины `/W` у CIDFontType0 (`research/25` §25): `glyphs`
/// глифов (глиф 0 пуст, прочие — ножка 80 × 700 единиц с левым краем 100), CID = GID;
/// FontMatrix верхнего словаря `top` (`None` — записи нет), у FD — `fds` (`None` — нет),
/// FDSelect формата 3 — отрезки (первый GID, FD) по возрастанию.
pub fn cid_cff_fm(
    glyphs: u16,
    top: Option<[f64; 6]>,
    fds: &[Option<[f64; 6]>],
    select: &[(u16, u8)],
) -> Arc<[u8]> {
    let stem: Vec<u8> = vec![239, 139, 21, 219, 6, 249, 80, 7, 59, 6, 14];
    let charstrings: Vec<Vec<u8>> = (0..glyphs)
        .map(|g| if g == 0 { vec![14] } else { stem.clone() })
        .collect();
    let name = cff_index(&[b"PdfeTestCidFm".to_vec()]);
    let strings = cff_index(&[b"Adobe".to_vec(), b"Identity".to_vec()]);
    let global = cff_index(&[]);
    let mut charset = vec![2];
    charset.extend_from_slice(&1u16.to_be_bytes());
    charset.extend_from_slice(&(glyphs - 2).to_be_bytes());
    let mut fdselect = vec![3];
    fdselect.extend_from_slice(&(select.len() as u16).to_be_bytes());
    for &(first, fd) in select {
        fdselect.extend_from_slice(&first.to_be_bytes());
        fdselect.push(fd);
    }
    fdselect.extend_from_slice(&glyphs.to_be_bytes());
    let chars = cff_index(&charstrings);
    let private = vec![139, 20]; // defaultWidthX 0
    let matrix = |out: &mut Vec<u8>, m: &Option<[f64; 6]>| {
        if let Some(m) = m {
            for v in m {
                dict_number(out, *v);
            }
            out.extend_from_slice(&[12, 7]);
        }
    };
    let top_dict = |charset: f64, fdselect: f64, chars: f64, fdarray: f64| {
        let mut out = Vec::new();
        for v in [391.0, 392.0, 0.0] {
            dict_number(&mut out, v);
        }
        out.extend_from_slice(&[12, 30]);
        matrix(&mut out, &top);
        dict_number(&mut out, f64::from(glyphs));
        out.extend_from_slice(&[12, 34]);
        for (v, op) in [
            (charset, &[15][..]),
            (fdselect, &[12, 37]),
            (chars, &[17]),
            (fdarray, &[12, 36]),
        ] {
            dict_number(&mut out, v);
            out.extend_from_slice(op);
        }
        out
    };
    let fd_dict = |m: &Option<[f64; 6]>, at: f64| {
        let mut out = Vec::new();
        matrix(&mut out, m);
        dict_number(&mut out, private.len() as f64);
        dict_number(&mut out, at);
        out.push(18);
        out
    };
    let top_len = cff_index(&[top_dict(0.0, 0.0, 0.0, 0.0)]).len();
    let at_charset = 4 + name.len() + top_len + strings.len() + global.len();
    let at_fdselect = at_charset + charset.len();
    let at_chars = at_fdselect + fdselect.len();
    let at_fdarray = at_chars + chars.len();
    let fdarray_len = cff_index(&fds.iter().map(|m| fd_dict(m, 0.0)).collect::<Vec<_>>()).len();
    let at_private = at_fdarray + fdarray_len;
    let fdarray = cff_index(
        &fds.iter()
            .enumerate()
            .map(|(i, m)| fd_dict(m, (at_private + i * private.len()) as f64))
            .collect::<Vec<_>>(),
    );
    assert_eq!(fdarray.len(), fdarray_len);
    let mut out = vec![1, 0, 4, 4];
    out.extend_from_slice(&name);
    out.extend_from_slice(&cff_index(&[top_dict(
        at_charset as f64,
        at_fdselect as f64,
        at_chars as f64,
        at_fdarray as f64,
    )]));
    out.extend_from_slice(&strings);
    out.extend_from_slice(&global);
    out.extend_from_slice(&charset);
    out.extend_from_slice(&fdselect);
    out.extend_from_slice(&chars);
    out.extend_from_slice(&fdarray);
    for _ in fds {
        out.extend_from_slice(&private);
    }
    Arc::from(out)
}
