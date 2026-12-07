//! A3 S1-34: синтетика пробелов публичных наборов против gs (бриф S1-34, A3). Хеши —
//! `tests/public_gaps.tsv` (стенд `tests/r11/harness.rs`). Случаи — как замеры шага 0
//! (`docs/tasks/S1-34/method/step0.py`, `measurements.md` Ш0.1–Ш0.6): WinAnsi, примечание 3
//! (Р2), обводка в глифе `d1` (Р3), MMType1 (Р4), Widget без `/AP` (Р5), xref (Р6),
//! `/DefaultRGB` (Р10); S1-49, посадка 2 — `/DefaultGray`, `/DefaultCMYK` (`dgc-*`, шаг 0
//! `docs/tasks/S1-49/measurements.md`). Шрифты Type 1 и CFF собираются здесь; TrueType — Liberation Sans
//! 2.1.5 карты движка.
//!
//! Catches: a raster ≠ gs on the gaps of the public sets (WinAnsi, Type 1/MM, d1, widgets,
//! xref, `/DefaultRGB`, `/DefaultGray`/`/DefaultCMYK`); axes: 72 and 300 dpi on `tiffsep`;
//! `psdcmyk16` — one case per family of wa, x, w, mm, d1, all cases of dr and dgc; dr and dgc
//! at 300 dpi only with an image or a shading — sampled paths (S1-81-P6).

mod common;
#[path = "r11/harness.rs"]
mod harness;

use harness::{Case, Expect, case};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/public_gaps.tsv");
const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test public_gaps";
const TITLE: &str = "пробелы публичных наборов S1-34";

const R8_PLUS: &str = "R8+";
const R11_PLUS: &str = "R11+ (S1-21)";
/// Метка `group_space` (S1-20).
const R10_PLUS: &str = "R10+ (S1-20)";
/// Метка неготовых видов изображений (S1-17).
const R7_PLUS: &str = "R7+ (S1-17)";
/// Метка жалоб gs («Илья»): негодный `/DefaultRGB` (бриф S1-34, Р10, правило четырёх случаев).
const ILYA: &str = "Ilya";
/// Часть текста `pdf.by_standard` счёта обводки S1-24: при 72 dpi gs подгоняет обводку сам
/// (`/SA` по умолчанию — `false`, табл. 52), пиксели этих случаев совпадают.
const STROKE_SA: &str = "Table 52 /SA";

// ---------------------------------------------------------------- PDF

#[derive(Default)]
struct Doc {
    objs: Vec<Vec<u8>>,
}

impl Doc {
    fn add(&mut self, body: impl Into<Vec<u8>>) -> usize {
        self.objs.push(body.into());
        self.objs.len()
    }

    fn reserve(&mut self) -> usize {
        self.add(Vec::new())
    }

    fn bytes(&self, root: usize) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offs = Vec::new();
        for (i, body) in self.objs.iter().enumerate() {
            offs.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let x = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", self.objs.len() + 1).as_bytes(),
        );
        for o in offs {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{x}\n%%EOF\n",
                self.objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    /// Страница `media` с содержимым `content`, ресурсами `res`, ключами страницы `page` и
    /// каталога `cat`.
    fn finish(
        mut self,
        content: &[u8],
        res: &str,
        media: (u32, u32),
        page: &str,
        cat: &str,
    ) -> Vec<u8> {
        let c = self.add(stream("", content));
        let pages = self.reserve();
        let pg = self.reserve();
        self.objs[pg - 1] = format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 {} {}] /Resources << {res} >> \
             /Contents {c} 0 R {page} >>",
            media.0, media.1
        )
        .into_bytes();
        self.objs[pages - 1] = format!("<< /Type /Pages /Kids [{pg} 0 R] /Count 1 >>").into_bytes();
        let root = self.add(format!("<< /Type /Catalog /Pages {pages} 0 R {cat} >>"));
        self.bytes(root)
    }
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

// ---------------------------------------------------------------- шрифты

/// Число charstring Type 1 и Type 2 (−1131…1131).
fn num(v: i32) -> Vec<u8> {
    match v {
        -107..=107 => vec![(v + 139) as u8],
        108..=1131 => {
            let v = v - 108;
            vec![(247 + v / 256) as u8, (v % 256) as u8]
        }
        -1131..=-108 => {
            let v = -v - 108;
            vec![(251 + v / 256) as u8, (v % 256) as u8]
        }
        _ => panic!("{v}"),
    }
}

enum Cs {
    N(i32),
    Op(u8),
}

fn charstring(prog: &[Cs]) -> Vec<u8> {
    prog.iter()
        .flat_map(|p| match p {
            Cs::N(v) => num(*v),
            Cs::Op(op) => vec![*op],
        })
        .collect()
}

fn encrypt(plain: &[u8], mut r: u16) -> Vec<u8> {
    plain
        .iter()
        .map(|&p| {
            let c = p ^ (r >> 8) as u8;
            r = (u16::from(c).wrapping_add(r))
                .wrapping_mul(52845)
                .wrapping_add(22719);
            c
        })
        .collect()
}

const HSBW: u8 = 13;
const RMOVETO: u8 = 21;
const RLINETO: u8 = 5;
const CLOSEPATH: u8 = 9;
const ENDCHAR: u8 = 14;

/// Type 1 (`FontFile`): глифы `.notdef`, `bullet` (квадрат), `A` (треугольник); с
/// `blend` — `/WeightVector` и `/Blend` в открытой части (мастера). Итог — программа и
/// длины Length1–3.
fn type1_font(blend: bool) -> (Vec<u8>, [usize; 3]) {
    use Cs::{N, Op};
    let glyphs: [(&str, Vec<u8>); 3] = [
        (
            ".notdef",
            charstring(&[N(0), N(600), Op(HSBW), Op(ENDCHAR)]),
        ),
        (
            "bullet",
            charstring(&[
                N(0),
                N(600),
                Op(HSBW),
                N(150),
                N(250),
                Op(RMOVETO),
                N(300),
                N(0),
                Op(RLINETO),
                N(0),
                N(300),
                Op(RLINETO),
                N(-300),
                N(0),
                Op(RLINETO),
                Op(CLOSEPATH),
                Op(ENDCHAR),
            ]),
        ),
        (
            "A",
            charstring(&[
                N(0),
                N(600),
                Op(HSBW),
                N(100),
                N(0),
                Op(RMOVETO),
                N(400),
                N(0),
                Op(RLINETO),
                N(-200),
                N(650),
                Op(RLINETO),
                Op(CLOSEPATH),
                Op(ENDCHAR),
            ]),
        ),
    ];
    let extra = if blend {
        "/WeightVector [0.5 0.5] def\n/Blend 1 dict dup begin /FontBBox {{0 0 1000 1000} \
         {0 0 1000 1000}} def end readonly def\n"
    } else {
        ""
    };
    let clear = format!(
        "%!PS-AdobeFont-1.0: PdfeStep0 001.000\n12 dict begin\n/FontName /PdfeStep0 def\n\
         /Encoding StandardEncoding def\n/PaintType 0 def\n/FontType 1 def\n\
         /FontMatrix [0.001 0 0 0.001 0 0] readonly def\n/FontBBox {{0 0 1000 1000}} readonly def\n\
         {extra}currentdict end\ncurrentfile eexec\n"
    )
    .into_bytes();
    let mut private = format!(
        "dup /Private 8 dict dup begin\n/RD{{string currentfile exch readstring pop}}executeonly def\n\
         /ND{{noaccess def}}executeonly def\n/NP{{noaccess put}}executeonly def\n/BlueValues [] def\n\
         /MinFeature {{16 16}} def\n/password 5839 def\n/lenIV 4 def\n/Subrs 0 array ND\n\
         2 index /CharStrings {} dict dup begin\n",
        glyphs.len()
    )
    .into_bytes();
    for (name, cs) in &glyphs {
        let mut plain = vec![0u8; 4];
        plain.extend_from_slice(cs);
        let enc = encrypt(&plain, 4330);
        private.extend_from_slice(format!("/{name} {} RD ", enc.len()).as_bytes());
        private.extend_from_slice(&enc);
        private.extend_from_slice(b" ND\n");
    }
    private.extend_from_slice(
        b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\n\
          mark currentfile closefile\n",
    );
    let mut plain = vec![0u8; 4];
    plain.extend_from_slice(&private);
    let body = encrypt(&plain, 55665);
    let mut tail = Vec::new();
    for _ in 0..8 {
        tail.extend_from_slice(&[b'0'; 64]);
        tail.push(b'\n');
    }
    tail.extend_from_slice(b"cleartomark\n");
    let lengths = [clear.len(), body.len(), tail.len()];
    let mut out = clear;
    out.extend_from_slice(&body);
    out.extend_from_slice(&tail);
    (out, lengths)
}

fn cff_index(items: &[Vec<u8>]) -> Vec<u8> {
    if items.is_empty() {
        return vec![0, 0];
    }
    let mut offs = vec![1u32];
    for it in items {
        offs.push(offs.last().unwrap() + it.len() as u32);
    }
    let size = if *offs.last().unwrap() < 0x100 { 1 } else { 4 };
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    out.push(size as u8);
    for o in offs {
        out.extend_from_slice(&o.to_be_bytes()[4 - size..]);
    }
    for it in items {
        out.extend_from_slice(it);
    }
    out
}

fn int5(v: usize) -> Vec<u8> {
    let mut out = vec![29];
    out.extend_from_slice(&(v as i32).to_be_bytes());
    out
}

/// Голый CFF (Type1C): `.notdef`, `bullet` (SID 116), `A` (SID 34); с `masters` — оператор
/// Top DICT (12, 24) MultipleMaster.
fn cff_font(masters: bool) -> Vec<u8> {
    use Cs::{N, Op};
    let glyphs = vec![
        charstring(&[Op(ENDCHAR)]),
        charstring(&[
            N(150),
            N(250),
            Op(RMOVETO),
            N(300),
            N(0),
            N(0),
            N(300),
            N(-300),
            N(0),
            Op(RLINETO),
            Op(ENDCHAR),
        ]),
        charstring(&[
            N(100),
            N(0),
            Op(RMOVETO),
            N(400),
            N(0),
            N(-200),
            N(650),
            Op(RLINETO),
            Op(ENDCHAR),
        ]),
    ];
    let name = cff_index(&[b"PdfeStep0".to_vec()]);
    let strings = cff_index(&[]);
    let gsubrs = cff_index(&[]);
    let charset = [0u8, 0, 116, 0, 34];
    let chars = cff_index(&glyphs);
    let private = [139u8, 20];
    let top = |cs_at: usize, ch_at: usize, pr_at: usize| {
        let mut t = Vec::new();
        if masters {
            t.extend_from_slice(&[141, 140, 139, 139, 12, 24]);
        }
        t.extend(int5(cs_at));
        t.push(15);
        t.extend(int5(ch_at));
        t.push(17);
        t.extend(int5(private.len()));
        t.extend(int5(pr_at));
        t.push(18);
        t
    };
    let probe = cff_index(&[top(0, 0, 0)]);
    let at_charset = 4 + name.len() + probe.len() + strings.len() + gsubrs.len();
    let at_chars = at_charset + charset.len();
    let at_private = at_chars + chars.len();
    let mut out = vec![1, 0, 4, 4];
    out.extend(name);
    out.extend(cff_index(&[top(at_charset, at_chars, at_private)]));
    out.extend(strings);
    out.extend(gsubrs);
    out.extend_from_slice(&charset);
    out.extend(chars);
    out.extend_from_slice(&private);
    out
}

fn liberation() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf"
    );
    std::fs::read(path).expect("Liberation Sans")
}

/// Liberation Sans с одной подтаблицей cmap (3,1): symbolic без (3,0).
fn tt_only31(data: &[u8]) -> Vec<u8> {
    let be16 = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]) as usize;
    let be32 = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let n = be16(4);
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..n)
        .map(|i| {
            let e = 12 + 16 * i;
            let tag: [u8; 4] = data[e..e + 4].try_into().unwrap();
            let (off, len) = (be32(e + 8), be32(e + 12));
            (tag, data[off..off + len].to_vec())
        })
        .collect();
    for (tag, table) in tables.iter_mut() {
        if tag != b"cmap" {
            continue;
        }
        let t = table.clone();
        let count = u16::from_be_bytes([t[2], t[3]]) as usize;
        let sub = (0..count)
            .find_map(|i| {
                let r = 4 + 8 * i;
                let (p, e) = (
                    u16::from_be_bytes([t[r], t[r + 1]]),
                    u16::from_be_bytes([t[r + 2], t[r + 3]]),
                );
                let o = u32::from_be_bytes(t[r + 4..r + 8].try_into().unwrap()) as usize;
                let len = u16::from_be_bytes([t[o + 2], t[o + 3]]) as usize;
                ((p, e) == (3, 1)).then(|| t[o..o + len].to_vec())
            })
            .expect("(3,1)");
        let mut cmap = vec![0, 0, 0, 1, 0, 3, 0, 1, 0, 0, 0, 12];
        cmap.extend(sub);
        *table = cmap;
    }
    tables.sort_by_key(|(tag, _)| *tag);
    let mut out = data[..4].to_vec();
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    out.extend_from_slice(&data[6..12]);
    let mut at = 12 + 16 * tables.len();
    let mut body = Vec::new();
    for (tag, t) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&((at + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(t.len() as u32).to_be_bytes());
        body.extend_from_slice(t);
        body.resize(body.len().div_ceil(4) * 4, 0);
    }
    at += body.len();
    let _ = at;
    out.extend(body);
    out
}

fn descriptor(d: &mut Doc, key: &str, program: &[u8], extra: &str, flags: u32) -> usize {
    let f = d.add(stream(extra, program));
    d.add(format!(
        "<< /Type /FontDescriptor /FontName /PdfeStep0 /Flags {flags} /FontBBox [0 0 1000 1000] \
         /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 700 /StemV 80 /{key} {f} 0 R >>"
    ))
}

fn widths() -> String {
    format!(
        "/FirstChar 0 /LastChar 255 /Widths [{}]",
        "600 ".repeat(256)
    )
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Type1,
    Cff,
    TrueType,
    TrueTypeSymbolic,
    Type3,
    Standard,
}

fn font(d: &mut Doc, kind: Kind, enc: &str) -> usize {
    let e = if enc.is_empty() {
        String::new()
    } else {
        format!(" /Encoding {enc}")
    };
    let w = widths();
    match kind {
        Kind::Type1 => {
            let (prog, [l1, l2, l3]) = type1_font(false);
            let fd = descriptor(
                d,
                "FontFile",
                &prog,
                &format!("/Length1 {l1} /Length2 {l2} /Length3 {l3}"),
                32,
            );
            d.add(format!("<< /Type /Font /Subtype /Type1 /BaseFont /PdfeStep0 {w} /FontDescriptor {fd} 0 R{e} >>"))
        }
        Kind::Cff => {
            let fd = descriptor(d, "FontFile3", &cff_font(false), "/Subtype /Type1C", 32);
            d.add(format!("<< /Type /Font /Subtype /Type1 /BaseFont /PdfeStep0 {w} /FontDescriptor {fd} 0 R{e} >>"))
        }
        Kind::TrueType | Kind::TrueTypeSymbolic => {
            let mut data = liberation();
            let mut flags = 32;
            if let Kind::TrueTypeSymbolic = kind {
                data = tt_only31(&data);
                flags = 4;
            }
            let fd = descriptor(
                d,
                "FontFile2",
                &data,
                &format!("/Length1 {}", data.len()),
                flags,
            );
            d.add(format!("<< /Type /Font /Subtype /TrueType /BaseFont /PdfeStep0 {w} /FontDescriptor {fd} 0 R{e} >>"))
        }
        Kind::Type3 => {
            let bullet = d.add(stream("", b"600 0 0 0 1000 1000 d1 150 250 300 300 re f"));
            let a = d.add(stream(
                "",
                b"600 0 0 0 1000 1000 d1 100 0 m 500 0 l 300 650 l h f",
            ));
            d.add(format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
                 /CharProcs << /bullet {bullet} 0 R /A {a} 0 R >> {w}{e} >>"
            ))
        }
        Kind::Standard => d.add(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica{e} >>"
        )),
    }
}

// ---------------------------------------------------------------- Р2: WinAnsi

const ENC_BASE: &str = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding >>";
const ENC_DIFF: &str = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [65 /A] >>";
const ENC_D127: &str = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [127 /A] >>";

fn text_page(kind: Kind, enc: &str, code: u8) -> Vec<u8> {
    let mut d = Doc::default();
    let f = font(&mut d, kind, enc);
    let content = format!("BT /F1 40 Tf 20 20 Td <{code:02x}> Tj ET");
    d.finish(
        content.as_bytes(),
        &format!("/Font << /F1 {f} 0 R >>"),
        (100, 80),
        "",
        "",
    )
}

/// Варианты `/Encoding` вида шрифта: подпись и значение.
type Encodings = &'static [(&'static str, &'static str)];

fn winansi() -> Vec<Case> {
    let mut out = Vec::new();
    let kinds: [(Kind, &str, Encodings); 6] = [
        (Kind::Type1, "t1", &[("base", ENC_BASE), ("diff", ENC_DIFF)]),
        (Kind::Cff, "cff", &[("base", ENC_BASE), ("diff", ENC_DIFF)]),
        (
            Kind::TrueType,
            "ttn",
            &[
                ("name", "/WinAnsiEncoding"),
                ("diff", ENC_DIFF),
                ("none", ""),
            ],
        ),
        (
            Kind::TrueTypeSymbolic,
            "tts",
            &[("name", "/WinAnsiEncoding"), ("diff", ENC_DIFF)],
        ),
        (Kind::Type3, "t3", &[("base", ENC_BASE), ("diff", ENC_DIFF)]),
        (
            Kind::Standard,
            "std",
            &[("base", ENC_BASE), ("diff", ENC_DIFF)],
        ),
    ];
    for (kind, label, encs) in kinds {
        for (elabel, enc) in encs {
            for code in [127u8, 129, 141, 143, 144, 157] {
                out.push(case(
                    format!("wa-{label}-{elabel}-{code}"),
                    text_page(kind, enc, code),
                ));
            }
        }
        out.push(case(
            format!("wa-{label}-d127"),
            text_page(kind, ENC_D127, 127),
        ));
    }
    out
}

// ---------------------------------------------------------------- Р3: обводка в глифе `d1`

#[derive(Clone, Copy)]
struct D1<'a> {
    shape: &'a str,
    colors: &'a str,
    tr: u8,
    size: u32,
    gs: &'a str,
    compose: bool,
    bg: bool,
    media: u32,
}

const D1_BASE: D1<'static> = D1 {
    shape: "40 w 200 200 600 600 re S",
    colors: "1 0 0 0 k 0 1 0 0 K",
    tr: 0,
    size: 50,
    gs: "",
    compose: false,
    bg: false,
    media: 100,
};

fn d1_page(p: D1<'_>) -> Vec<u8> {
    let mut d = Doc::default();
    let glyph = d.add(stream(
        "",
        format!("1000 0 0 0 1000 1000 d1 {}", p.shape).as_bytes(),
    ));
    let f = d.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
         /CharProcs << /a {glyph} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
         /FirstChar 97 /LastChar 97 /Widths [1000] >>"
    ));
    let res = format!(
        "/Font << /F3 {f} 0 R >> /ExtGState << /G1 << {} >>{} >>",
        p.gs,
        // Прозрачность в ресурсах включает компоновщик и у gs, и у движка: только у
        // `compose`.
        if p.compose { " /G9 << /ca 0.5 >>" } else { "" }
    );
    let mut c = String::new();
    if p.bg {
        c += &format!("0 1 0 0 k 0 0 {0} {0} re f ", p.media);
    }
    if p.compose {
        c += "q /G9 gs 0 0 0 1 k 0 0 3 3 re f Q ";
    }
    c += &format!(
        "/G1 gs {} BT /F3 {} Tf {} Tr 10 10 Td (a) Tj ET",
        p.colors, p.size, p.tr
    );
    d.finish(c.as_bytes(), &res, (p.media, p.media), "", "")
}

fn d1() -> Vec<Case> {
    let mut out = Vec::new();
    let shapes = [
        ("S", "40 w 200 200 600 600 re S"),
        ("fS", "100 100 300 300 re f 40 w 500 500 400 400 re S"),
        ("B", "40 w 200 200 600 600 re B"),
    ];
    for (label, shape) in shapes {
        for compose in [false, true] {
            for tr in 0..4 {
                let c = if compose { "c" } else { "n" };
                let one = case(
                    format!("d1-{label}-{c}-tr{tr}"),
                    d1_page(D1 {
                        shape,
                        tr,
                        compose,
                        ..D1_BASE
                    }),
                );
                out.push(if tr == 3 {
                    one
                } else {
                    one.match_counted(STROKE_SA)
                });
            }
        }
    }
    for compose in [false, true] {
        for (op, big_op) in [("true", "false"), ("false", "true")] {
            let c = if compose { "c" } else { "n" };
            let gs = format!("/OPM 1 /op {op} /OP {big_op}");
            out.push(case(
                format!("d1-op-{c}-{op}-{big_op}"),
                d1_page(D1 {
                    colors: "1 0 0 0 k 1 0 0 0 K",
                    gs: &gs,
                    compose,
                    bg: true,
                    ..D1_BASE
                }),
            ));
        }
        for shape in ["40 w 200 200 600 600 re S", "40 w 200 200 600 600 re B"] {
            let c = if compose { "c" } else { "n" };
            let s = if shape.ends_with('S') { "S" } else { "B" };
            out.push(case(
                format!("d1-big-{s}-{c}"),
                d1_page(D1 {
                    shape,
                    size: 600,
                    compose,
                    media: 700,
                    ..D1_BASE
                }),
            ));
        }
    }
    for (ca, big_ca) in [("0.5", "1"), ("1", "0.5")] {
        let gs = format!("/ca {ca} /CA {big_ca}");
        out.push(case(
            format!("d1-alpha-{ca}-{big_ca}"),
            d1_page(D1 {
                colors: "1 0 0 0 k 1 0 0 0 K",
                gs: &gs,
                ..D1_BASE
            }),
        ));
    }
    // Обводка нарисована (кроме `Tr 3`) — при 72 dpi счёт обводки S1-24.
    out.into_iter()
        .map(|c| {
            if c.name.ends_with("tr3") || c.counted.is_some() {
                c
            } else {
                c.match_counted(STROKE_SA)
            }
        })
        .collect()
}

// ---------------------------------------------------------------- Р4: MMType1

fn mm_page(subtype: &str, cff: bool, masters: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let fd = if cff {
        descriptor(
            &mut d,
            "FontFile3",
            &cff_font(masters),
            "/Subtype /Type1C",
            32,
        )
    } else {
        let (prog, [l1, l2, l3]) = type1_font(masters);
        descriptor(
            &mut d,
            "FontFile",
            &prog,
            &format!("/Length1 {l1} /Length2 {l2} /Length3 {l3}"),
            32,
        )
    };
    let f = d.add(format!(
        "<< /Type /Font /Subtype /{subtype} /BaseFont /PdfeStep0 {} /FontDescriptor {fd} 0 R \
         /Encoding /WinAnsiEncoding >>",
        widths()
    ));
    d.finish(
        b"BT /F1 40 Tf 10 20 Td <9541> Tj ET",
        &format!("/Font << /F1 {f} 0 R >>"),
        (120, 80),
        "",
        "",
    )
}

fn mmtype1() -> Vec<Case> {
    vec![
        case("mm-cff", mm_page("MMType1", true, false)),
        case("mm-t1", mm_page("MMType1", false, false)),
        case("mm-cff-masters", mm_page("MMType1", true, true)).expect(Expect::NotReady(R8_PLUS)),
        case("mm-t1-masters", mm_page("MMType1", false, true))
            .expect(Expect::NotReady(R8_PLUS))
            .complaint(),
    ]
}

// ---------------------------------------------------------------- Р5: Widget

fn widget_page(annots: &[String], fields: &str, extra: &[String]) -> Vec<u8> {
    let mut d = Doc::default();
    for body in extra {
        d.add(body.as_bytes());
    }
    let refs: Vec<String> = annots
        .iter()
        .map(|a| format!("{} 0 R", d.add(a.as_bytes())))
        .collect();
    let refs = refs.join(" ");
    let fields = if fields.is_empty() {
        refs.as_str()
    } else {
        fields
    };
    d.finish(
        b"0 0 1 0 k 10 10 30 30 re f",
        "",
        (200, 100),
        &format!("/Annots [{refs}]"),
        &format!("/AcroForm << /Fields [{fields}] /SigFlags 3 >>"),
    )
}

fn widgets() -> Vec<Case> {
    let mut out = Vec::new();
    let r = "/Rect [60 20 160 70]";
    for ft in ["Sig", "Btn"] {
        let f = ft.to_lowercase();
        for (label, mk) in [("nomk", ""), ("mkempty", "/MK << >>")] {
            out.push(case(
                format!("w-{f}-{label}"),
                widget_page(
                    &[format!(
                        "<< /Type /Annot /Subtype /Widget /FT /{ft} /T (x) /F 4 {r} {mk} >>"
                    )],
                    "",
                    &[],
                ),
            ));
            out.push(case(
                format!("w-{f}-{label}-zero"),
                widget_page(
                    &[format!("<< /Type /Annot /Subtype /Widget /FT /{ft} /T (x) /F 132 /Rect [-10 -10 -10 -10] {mk} >>")],
                    "",
                    &[],
                ),
            ));
        }
        out.push(case(
            format!("w-{f}-parent"),
            widget_page(
                &[format!(
                    "<< /Type /Annot /Subtype /Widget /FT /{ft} /Parent 1 0 R /F 4 {r} /MK << >> >>"
                )],
                "1 0 R",
                &[format!("<< /T (p) /FT /{ft} /Kids [2 0 R] >>")],
            ),
        ));
        for (label, mk) in [
            ("bg", "/MK << /BG [1 0 0] >>"),
            ("bc", "/MK << /BC [0 0 1] >>"),
        ] {
            out.push(
                case(
                    format!("w-{f}-{label}"),
                    widget_page(
                        &[format!(
                            "<< /Type /Annot /Subtype /Widget /FT /{ft} /T (x) /F 4 {r} {mk} >>"
                        )],
                        "",
                        &[],
                    ),
                )
                .expect(Expect::NotReady(R11_PLUS)),
            );
        }
    }
    out.push(case(
        "w-btn-v",
        widget_page(
            &[format!(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /T (x) /V /Yes /AS /Yes /F 4 {r} >>"
            )],
            "",
            &[],
        ),
    ));
    out.push(case(
        "w-sig-v",
        widget_page(
            &[format!(
                "<< /Type /Annot /Subtype /Widget /FT /Sig /T (x) /V << /Type /Sig /Filter /Adobe.PPKLite \
                 /Contents <00> >> /F 4 {r} >>"
            )],
            "",
            &[],
        ),
    ));
    out.push(case(
        "w-btn-parent-v",
        widget_page(
            &[format!(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /Parent 1 0 R /AS /Yes /F 4 {r} >>"
            )],
            "1 0 R",
            &["<< /T (p) /FT /Btn /V /Yes /Kids [2 0 R] >>".to_string()],
        ),
    ));
    out
}

// ---------------------------------------------------------------- Р6: xref

const XREF_BODY: [&str; 4] = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 REF R >>",
    "<< /Length 26 >>\nstream\n0 0 1 0 k 10 10 50 50 re f\nendstream",
];

/// Классическая таблица: поколение объекта 0, свободный объект 5, у объекта 4 — поколения
/// записи, ссылки и заголовка.
pub fn xref_classic(gen0: u32, free5: Option<u32>, occupied: (u32, u32, u32)) -> Vec<u8> {
    let (eg, rg, hg) = occupied;
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, body) in XREF_BODY.iter().enumerate() {
        offs.push(out.len());
        let generation = if i == 3 { hg } else { 0 };
        out.extend_from_slice(
            format!(
                "{} {generation} obj\n{}\nendobj\n",
                i + 1,
                body.replace("REF", &rg.to_string())
            )
            .as_bytes(),
        );
    }
    let x = out.len();
    let size = if free5.is_some() { 6 } else { 5 };
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 {gen0:05} f \n").as_bytes());
    for (i, o) in offs.iter().enumerate() {
        let generation = if i == 3 { eg } else { 0 };
        out.extend_from_slice(format!("{o:010} {generation:05} n \n").as_bytes());
    }
    if let Some(g) = free5 {
        out.extend_from_slice(format!("0000000000 {g:05} f \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n").as_bytes(),
    );
    out
}

/// Поток xref (`/W [1 4 width]`): поколение объекта 0, свободный объект 5.
pub fn xref_stream(gen0: u64, free5: Option<u64>, width: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, body) in XREF_BODY.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(
            format!("{} 0 obj\n{}\nendobj\n", i + 1, body.replace("REF", "0")).as_bytes(),
        );
    }
    let n = if free5.is_some() { 6 } else { 5 };
    let mut rows: Vec<(u8, u64, u64)> = vec![(0, 0, gen0)];
    rows.extend(offs.iter().map(|&o| (1, o as u64, 0)));
    if let Some(g) = free5 {
        rows.push((0, 0, g));
    }
    let x = out.len();
    rows.push((1, x as u64, 0));
    let mut data = Vec::new();
    for (t, f2, g) in rows {
        data.push(t);
        data.extend_from_slice(&(f2 as u32).to_be_bytes());
        data.extend_from_slice(&g.to_be_bytes()[8 - width..]);
    }
    out.extend_from_slice(
        format!(
            "{n} 0 obj\n<< /Type /XRef /Size {} /W [1 4 {width}] /Root 1 0 R /Length {} >>\nstream\n",
            n + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&data);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{x}\n%%EOF\n").as_bytes());
    out
}

fn xref() -> Vec<Case> {
    // Предупреждения открытия (`pdf.xref_free0`, `pdf.xref_free_gen`) — у документа, не у
    // рендера страницы: их проверяют тесты `ifpdf-cos` (`xref/tests.rs`).
    vec![
        case("x-c0-65536", xref_classic(65536, None, (0, 0, 0))),
        case("x-c0-99999", xref_classic(99999, None, (0, 0, 0))),
        case("x-s0-65536", xref_stream(65536, None, 3)),
        case("x-s0-99999", xref_stream(99999, None, 3)),
        case("x-c5-65536", xref_classic(65535, Some(65536), (0, 0, 0))),
        case("x-s5-65536-w3", xref_stream(65535, Some(65536), 3)),
        case(
            "x-s5-4294967296-w5",
            xref_stream(65535, Some(4_294_967_296), 5),
        ),
        case(
            "x-occ-65536-65536-65536",
            xref_classic(65535, None, (65536, 65536, 65536)),
        )
        .expect(Expect::Error),
        case(
            "x-occ-65536-65536-0",
            xref_classic(65535, None, (65536, 65536, 0)),
        )
        .expect(Expect::Error),
        case("x-occ-0-0-65536", xref_classic(65535, None, (0, 0, 65536))).expect(Expect::Error),
    ]
}

// ---------------------------------------------------------------- Р10: `/DefaultRGB`

/// Цвет `1 0.5 0.25`: у DeviceN на 3 краски — суммы краски 4 : 2 : 1 (Ш0.6).
const DR_C: &str = "1 0.5 0.25";
const DR_RECT: &str = " 10 10 50 50 re f";
const SRGB_ICC: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const WIDE_ICC: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
const JPX18: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/sub420.jp2");
/// Пункт `pdf.by_standard` `/DefaultRGB`.
const DR_CLAUSE: &str = "§8.6.5.6";
/// Краски пространств по умолчанию: страница, форма, глиф, вид аннотации (Ш0.6).
const PG: [&str; 3] = ["PA", "PB", "PC"];
const FM: [&str; 3] = ["FA", "FB", "FC"];
const GL: [&str; 3] = ["GA", "GB", "GC"];
const AN: [&str; 3] = ["AA", "AB", "AC"];

/// Функция типа 4: `n_in` входов → `n_out` нулей.
fn fn_zero(d: &mut Doc, n_in: usize, n_out: usize) -> usize {
    let dict = format!(
        "/FunctionType 4 /Domain [{}] /Range [{}]",
        "0 1 ".repeat(n_in),
        "0 1 ".repeat(n_out)
    );
    let prog = format!("{{{}{}}}", "pop ".repeat(n_in), "0 ".repeat(n_out));
    d.add(stream(&dict, prog.as_bytes()))
}

/// DeviceN на краски `names` с запасным `alt` и функцией-нулём.
fn dr_dn(d: &mut Doc, names: &[&str], alt: &str) -> String {
    let n_out = if alt == "/DeviceRGB" { 3 } else { 4 };
    let f = fn_zero(d, names.len(), n_out);
    let names: Vec<String> = names.iter().map(|n| format!("/{n}")).collect();
    format!("[/DeviceN [{}] {alt} {f} 0 R]", names.join(" "))
}

fn dr_icc(d: &mut Doc, data: &[u8], n: u32, extra: &str) -> String {
    format!(
        "[/ICCBased {} 0 R]",
        d.add(stream(&format!("/N {n} {extra}"), data))
    )
}

/// CalRGB: столбцы матрицы sRGB D65 в порядке `perm` (0 — красный, 1 — зелёный, 2 — синий),
/// гамма `gamma`.
fn dr_cal(perm: [usize; 3], gamma: &str) -> String {
    let cols = [
        "0.4124 0.2126 0.0193",
        "0.3576 0.7152 0.1192",
        "0.1805 0.0722 0.9505",
    ];
    format!(
        "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [{gamma} {gamma} {gamma}] /Matrix [{} {} \
         {}] >>]",
        cols[perm[0]], cols[perm[1]], cols[perm[2]]
    )
}

/// Вид `/DefaultRGB` (бриф A3: ICCBased рецепта и другой, CalRGB, DeviceN на 3 краски с
/// запасным DeviceCMYK и DeviceRGB, `/DeviceRGB`).
#[derive(Clone, Copy)]
enum Dflt {
    DnCmyk,
    DnRgb,
    IccSrgb,
    IccWide,
    Cal,
    Dev,
}

fn dr_space(d: &mut Doc, kind: Dflt, inks: [&str; 3]) -> String {
    match kind {
        Dflt::DnCmyk => dr_dn(d, &inks, "/DeviceCMYK"),
        Dflt::DnRgb => dr_dn(d, &inks, "/DeviceRGB"),
        Dflt::IccSrgb => dr_icc(d, SRGB_ICC, 3, ""),
        Dflt::IccWide => dr_icc(d, WIDE_ICC, 3, ""),
        // Красный ↔ зелёный.
        Dflt::Cal => dr_cal([1, 0, 2], "2.2"),
        Dflt::Dev => "/DeviceRGB".into(),
    }
}

/// Ресурсы `res` и `/ColorSpace << cs >>` (слияние с готовым словарём `/ColorSpace`).
fn with_cs(res: &str, cs: &str) -> String {
    if res.contains("/ColorSpace << ") {
        res.replacen("/ColorSpace << ", &format!("/ColorSpace << {cs} "), 1)
    } else {
        format!("{res} /ColorSpace << {cs} >>")
    }
}

fn dr_form(d: &mut Doc, content: &[u8], res: Option<&str>, extra: &str) -> usize {
    let r = res.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 200 100] {r} {extra}"),
        content,
    ))
}

fn dr_shading(space: &str) -> String {
    format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 200 0] /Extend [true true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [{DR_C}] /C1 [{DR_C}] /N 1 >> >>"
    )
}

/// Изображение 1×1 `FF 80 40` в пространстве `space`; `extra` — ключи словаря.
fn dr_image(d: &mut Doc, space: &str, extra: &str) -> usize {
    d.add(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
             {space} {extra}"
        ),
        b"\xff\x80\x40",
    ))
}

/// Места таблицы Р10.
#[derive(Clone, Copy)]
enum Place {
    Rg,
    Stroke,
    Cs,
    Text,
    Inline,
    InlineDev,
    Image,
    Sh,
    Pattern,
    Indexed,
    Jpx18,
}

impl Place {
    const ALL: [Place; 11] = [
        Place::Rg,
        Place::Stroke,
        Place::Cs,
        Place::Text,
        Place::Inline,
        Place::InlineDev,
        Place::Image,
        Place::Sh,
        Place::Pattern,
        Place::Indexed,
        Place::Jpx18,
    ];

    fn name(self) -> &'static str {
        match self {
            Place::Rg => "rg",
            Place::Stroke => "stroke",
            Place::Cs => "cs",
            Place::Text => "text",
            Place::Inline => "inline",
            Place::InlineDev => "inline-dev",
            Place::Image => "image",
            Place::Sh => "sh",
            Place::Pattern => "pattern",
            Place::Indexed => "indexed",
            Place::Jpx18 => "jpx18",
        }
    }
}

/// Содержимое и ресурсы места `place` (без `/DefaultRGB`).
fn dr_place(d: &mut Doc, place: Place) -> (Vec<u8>, String) {
    match place {
        Place::Rg => (format!("{DR_C} rg{DR_RECT}").into_bytes(), String::new()),
        Place::Cs => (
            format!("/DeviceRGB cs {DR_C} sc{DR_RECT}").into_bytes(),
            String::new(),
        ),
        // Явное `/SA false`: gs при 72 dpi иначе подгоняет обводку сам (S1-24).
        Place::Stroke => (
            format!("/SA0 gs {DR_C} RG 8 w 10 10 50 50 re S").into_bytes(),
            "/ExtGState << /SA0 << /SA false >> >>".into(),
        ),
        Place::Text => (
            format!("{DR_C} rg BT /Helvetica 40 Tf 10 20 Td (HH) Tj ET").into_bytes(),
            "/Font << /Helvetica << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        ),
        Place::Inline | Place::InlineDev => {
            let cs = if matches!(place, Place::Inline) {
                "/RGB"
            } else {
                "/DeviceRGB"
            };
            let mut content =
                format!("q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS {cs} ID ").into_bytes();
            content.extend_from_slice(b"\xff\x80\x40 EI Q");
            (content, String::new())
        }
        Place::Image => {
            let im = dr_image(d, "/DeviceRGB", "");
            (
                b"q 50 0 0 50 10 10 cm /Im1 Do Q".to_vec(),
                format!("/XObject << /Im1 {im} 0 R >>"),
            )
        }
        Place::Sh => (
            b"q 10 10 50 50 re W n /Sh1 sh Q".to_vec(),
            format!("/Shading << /Sh1 {} >>", dr_shading("/DeviceRGB")),
        ),
        Place::Pattern => (
            format!("/Pattern cs /P1 scn{DR_RECT}").into_bytes(),
            format!(
                "/Pattern << /P1 << /PatternType 2 /Shading {} >> >>",
                dr_shading("/DeviceRGB")
            ),
        ),
        Place::Indexed => (
            format!("/CSI cs 0 sc{DR_RECT}").into_bytes(),
            "/ColorSpace << /CSI [/Indexed /DeviceRGB 0 <ff8040>] >>".into(),
        ),
        Place::Jpx18 => {
            let im = d.add(stream(
                "/Type /XObject /Subtype /Image /Width 16 /Height 8 /Filter /JPXDecode",
                JPX18,
            ));
            (
                b"q 50 0 0 50 10 10 cm /Im1 Do Q".to_vec(),
                format!("/XObject << /Im1 {im} 0 R >>"),
            )
        }
    }
}

/// Страница 100×100: место `place`, `/DefaultRGB` страницы — `kind` (или нет).
fn dr_page(place: Place, kind: Option<Dflt>) -> Vec<u8> {
    let mut d = Doc::default();
    let (content, mut res) = dr_place(&mut d, place);
    if let Some(kind) = kind {
        let s = dr_space(&mut d, kind, PG);
        res = with_cs(&res, &format!("/DefaultRGB {s}"));
    }
    d.finish(&content, &res, (100, 100), "", "")
}

/// `/DefaultRGB` страницы (и вызывающей формы) — DeviceN PA…PC (FA…FC у формы).
#[derive(Clone, Copy, PartialEq)]
enum Dfl {
    /// Есть.
    On,
    /// Нет, а краски те же регистрирует `cs` с тем же DeviceN под другим именем в начале
    /// потока: двойник по стандарту, где пространство по умолчанию не берётся, а его
    /// краски gs и свой рендер регистрируют при входе (замер Ш0.9).
    Registered,
}

/// Ресурсы потока с `/DefaultRGB` вида `dfl` (краски `inks`, имя для `Registered` — `name`)
/// и приставка содержимого.
fn dr_dfl(d: &mut Doc, res: &str, dfl: Dfl, inks: [&str; 3], name: &str) -> (String, String) {
    match dfl {
        Dfl::On => {
            let s = dr_dn(d, &inks, "/DeviceCMYK");
            (with_cs(res, &format!("/DefaultRGB {s}")), String::new())
        }
        Dfl::Registered => {
            let s = dr_dn(d, &inks, "/DeviceCMYK");
            (
                with_cs(res, &format!("/{name} {s}")),
                format!("/{name} cs "),
            )
        }
    }
}

/// Ресурсы формы.
#[derive(Clone, Copy, PartialEq)]
enum FormRes {
    /// Свой `/DefaultRGB` (FA…FC).
    Own,
    /// Свои `/Resources` без `/DefaultRGB`.
    OwnNone,
    /// Свой `/DefaultRGB /DeviceRGB`.
    OwnDev,
    /// Свой битый `/DefaultRGB` (Lab).
    OwnLab,
    /// Без `/Resources`: имена — в ресурсах страницы.
    NoRes,
}

/// Страница с формой `/Fx`: место `place` в форме с ресурсами `fres`; `/DefaultRGB`
/// страницы — `page`.
fn dr_form_page(place: Place, fres: FormRes, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let (inner, ires) = dr_place(&mut d, place);
    let mut pres = String::new();
    let fx = match fres {
        FormRes::NoRes => {
            pres = ires;
            dr_form(&mut d, &inner, None, "")
        }
        FormRes::Own => {
            let s = dr_dn(&mut d, &FM, "/DeviceCMYK");
            dr_form(
                &mut d,
                &inner,
                Some(&with_cs(&ires, &format!("/DefaultRGB {s}"))),
                "",
            )
        }
        FormRes::OwnDev => dr_form(
            &mut d,
            &inner,
            Some(&with_cs(&ires, "/DefaultRGB /DeviceRGB")),
            "",
        ),
        FormRes::OwnLab => dr_form(
            &mut d,
            &inner,
            Some(&with_cs(
                &ires,
                "/DefaultRGB [/Lab << /WhitePoint [0.9505 1 1.089] >>]",
            )),
            "",
        ),
        FormRes::OwnNone => dr_form(&mut d, &inner, Some(&format!("{ires} /ProcSet [/PDF]")), ""),
    };
    let (page_res, prefix) = dr_dfl(
        &mut d,
        &format!("{pres} /XObject << /Fx {fx} 0 R >>"),
        page,
        PG,
        "PQ",
    );
    d.finish(
        format!("{prefix}/Fx Do").as_bytes(),
        &page_res,
        (100, 100),
        "",
        "",
    )
}

/// Вложенные формы: F1 со своим `/DefaultRGB` FA…FC (`f1`), F2 с `rg` — без `/Resources`
/// или со своими без `/DefaultRGB`; страница — PA…PC (`page`).
fn dr_nested(f2_res: bool, f1: Dfl, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let content = format!("{DR_C} rg{DR_RECT}");
    let f2 = dr_form(
        &mut d,
        content.as_bytes(),
        f2_res.then_some("/ProcSet [/PDF]"),
        "",
    );
    let (f1_res, f1_prefix) = dr_dfl(
        &mut d,
        &format!("/XObject << /F2 {f2} 0 R >>"),
        f1,
        FM,
        "FQ",
    );
    let f1 = dr_form(
        &mut d,
        format!("{f1_prefix}/F2 Do").as_bytes(),
        Some(&f1_res),
        "",
    );
    let (page_res, prefix) = dr_dfl(
        &mut d,
        &format!("/XObject << /F1 {f1} 0 R >>"),
        page,
        PG,
        "PQ",
    );
    d.finish(
        format!("{prefix}/F1 Do").as_bytes(),
        &page_res,
        (100, 100),
        "",
        "",
    )
}

/// Двойник `dr-nested-nores` по стандарту (бриф S1-50, посадка Ц6, Т3): F2 со своими
/// `/Resources` с `/DefaultRGB` страницы (PA…PC); F1 и страница — как у `dr_nested(false,
/// Dfl::On, Dfl::On)`.
fn dr_nested_page_twin() -> Vec<u8> {
    let mut d = Doc::default();
    let content = format!("{DR_C} rg{DR_RECT}");
    let (f2_res, _) = dr_dfl(&mut d, "/ProcSet [/PDF]", Dfl::On, PG, "PQ");
    let f2 = dr_form(&mut d, content.as_bytes(), Some(&f2_res), "");
    let (f1_res, _) = dr_dfl(
        &mut d,
        &format!("/XObject << /F2 {f2} 0 R >>"),
        Dfl::On,
        FM,
        "FQ",
    );
    let f1 = dr_form(&mut d, b"/F2 Do", Some(&f1_res), "");
    let (page_res, _) = dr_dfl(
        &mut d,
        &format!("/XObject << /F1 {f1} 0 R >>"),
        Dfl::On,
        PG,
        "PQ",
    );
    d.finish(b"/F1 Do", &page_res, (100, 100), "", "")
}

/// Ресурсы шрифта Type 3.
#[derive(Clone, Copy, PartialEq)]
enum GlyphRes {
    /// Свой `/DefaultRGB` (GA…GC).
    Own,
    /// Свои `/Resources` без `/DefaultRGB`.
    OwnNone,
    /// Без `/Resources`.
    NoRes,
    /// Двойник по стандарту для `Own`: `/Y` = GA…GC в ресурсах шрифта, глиф — `/Y cs … scn`.
    TwinOwn,
    /// Двойник по стандарту для `NoRes` в форме: `/Y` = DeviceN PA…PC (страницы) в
    /// ресурсах шрифта, глиф — `/Y cs … scn`.
    TwinPage,
}

/// Глиф Type 3 (`d0`, цвет в глифе): текст на странице или в форме со своим `/DefaultRGB`
/// FA…FC (`in_form`); страница — PA…PC (`page`).
fn dr_glyph(gres: GlyphRes, in_form: bool, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let glyph = match gres {
        GlyphRes::TwinOwn | GlyphRes::TwinPage => {
            format!("1000 0 d0 /Y cs {DR_C} scn 0 0 1000 1000 re f")
        }
        _ => format!("1000 0 d0 {DR_C} rg 0 0 1000 1000 re f"),
    };
    let g = d.add(stream("", glyph.as_bytes()));
    let fres = match gres {
        GlyphRes::Own => format!(
            "/Resources << /ColorSpace << /DefaultRGB {} >> >>",
            dr_dn(&mut d, &GL, "/DeviceCMYK")
        ),
        GlyphRes::TwinOwn => format!(
            "/Resources << /ColorSpace << /Y {} >> >>",
            dr_dn(&mut d, &GL, "/DeviceCMYK")
        ),
        GlyphRes::TwinPage => format!(
            "/Resources << /ColorSpace << /Y {} >> >>",
            dr_dn(&mut d, &PG, "/DeviceCMYK")
        ),
        GlyphRes::OwnNone => "/Resources << /ProcSet [/PDF] >>".into(),
        GlyphRes::NoRes => String::new(),
    };
    let f = d.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 \
         0 0] /CharProcs << /a {g} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
         /FirstChar 97 /LastChar 97 /Widths [1000] {fres} >>"
    ));
    let text = b"BT /F3 50 Tf 10 10 Td (a) Tj ET";
    let page_res = if in_form {
        let s = dr_dn(&mut d, &FM, "/DeviceCMYK");
        let fx = dr_form(
            &mut d,
            text,
            Some(&format!(
                "/Font << /F3 {f} 0 R >> /ColorSpace << /DefaultRGB {s} >>"
            )),
            "",
        );
        format!("/XObject << /Fx {fx} 0 R >>")
    } else {
        format!("/Font << /F3 {f} 0 R >>")
    };
    let (page_res, prefix) = dr_dfl(&mut d, &page_res, page, PG, "PQ");
    let content: &[u8] = if in_form { b"/Fx Do" } else { text };
    let mut bytes = prefix.into_bytes();
    bytes.extend_from_slice(content);
    d.finish(&bytes, &page_res, (100, 100), "", "")
}

/// Вид аннотации `/Square` с `rg`: свои ресурсы с `/DefaultRGB` AA…AC (`Some(true)`), свои
/// без него (`Some(false)`), без `/Resources` (`None`); страница — PA…PC (`page`).
fn dr_annot(own: Option<bool>, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let ares = match own {
        Some(true) => format!(
            "/Resources << /ColorSpace << /DefaultRGB {} >> >>",
            dr_dn(&mut d, &AN, "/DeviceCMYK")
        ),
        Some(false) => "/Resources << /ProcSet [/PDF] >>".into(),
        None => String::new(),
    };
    let ap = d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 50 50] {ares}"),
        format!("{DR_C} rg 0 0 50 50 re f").as_bytes(),
    ));
    let an = d.add(format!(
        "<< /Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP << /N {ap} 0 R >> >>"
    ));
    let (res, prefix) = dr_dfl(&mut d, "", page, PG, "PQ");
    d.finish(
        prefix.as_bytes(),
        &res,
        (100, 100),
        &format!("/Annots [{an} 0 R]"),
        "",
    )
}

/// DeviceN на краски `inks` с запасным DeviceRGB и перестановкой компонент `prog`
/// (функция типа 4): в группе мягкой маски краски не регистрируются, яркость — по запасному.
fn dr_dn_perm(d: &mut Doc, inks: [&str; 3], prog: &str) -> String {
    let f = d.add(stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
        prog.as_bytes(),
    ));
    format!(
        "[/DeviceN [/{} /{} /{}] /DeviceRGB {f} 0 R]",
        inks[0], inks[1], inks[2]
    )
}

/// Мягкая маска (яркость) с `1 0 0 rg` в группе маски `/CS /DeviceRGB`: свои ресурсы маски
/// с `/DefaultRGB` — DeviceN MA…MC, красный → синий (`Some(true)`), свои без (`Some(false)`),
/// без `/Resources` (`None`); страница — DeviceN PA…PC, красный → зелёный (`page`).
fn dr_smask(own: Option<bool>, page: Dfl) -> Vec<u8> {
    let mut d = Doc::default();
    let mres = match own {
        Some(true) => Some(format!(
            "/ColorSpace << /DefaultRGB {} >>",
            dr_dn_perm(&mut d, ["MA", "MB", "MC"], "{3 -1 roll}")
        )),
        Some(false) => Some("/ProcSet [/PDF]".to_string()),
        None => None,
    };
    let mask = dr_form(
        &mut d,
        b"1 0 0 rg 0 0 200 100 re f",
        mres.as_deref(),
        "/Group << /S /Transparency /CS /DeviceRGB >>",
    );
    let gs = format!("/ExtGState << /M << /SMask << /S /Luminosity /G {mask} 0 R >> >> >>");
    let (res, prefix) = match page {
        Dfl::On => (
            format!(
                "{gs} /ColorSpace << /DefaultRGB {} >>",
                dr_dn_perm(&mut d, PG, "{3 1 roll}")
            ),
            String::new(),
        ),
        Dfl::Registered => (
            format!(
                "{gs} /ColorSpace << /PQ {} >>",
                dr_dn_perm(&mut d, PG, "{3 1 roll}")
            ),
            "/PQ cs ".to_string(),
        ),
    };
    d.finish(
        format!("{prefix}/M gs 1 0 0 0 k 0 0 200 100 re f").as_bytes(),
        &res,
        (200, 100),
        "",
        "",
    )
}

/// Два объекта с `ca` 0,5 (голубой и жёлтый DeviceCMYK): смешение идёт в значениях
/// пространства группы.
const DR_GROUP_OBJ: &[u8] = b"/H gs 1 0 0 0 k 20 20 100 60 re f 0 0 1 0 k 60 40 100 50 re f";
const DR_GROUP_GS: &str = "/ExtGState << /H << /ca 0.5 >> >>";

/// Пространство по умолчанию у `/CS` групп.
#[derive(Clone, Copy)]
enum GroupDflt {
    /// CalRGB: компоновщик его как пространство смешения не знает — `group_space`.
    Cal,
    /// ICCBased WideGamutCompat.
    Icc,
    /// DeviceN PA…PC: не пространство смешения (§11.3.4).
    Dn,
}

fn dr_group_space(d: &mut Doc, kind: GroupDflt, gamma: &str) -> String {
    match kind {
        GroupDflt::Cal => dr_cal([0, 1, 2], gamma),
        GroupDflt::Icc => dr_icc(d, WIDE_ICC, 3, ""),
        GroupDflt::Dn => dr_dn(d, &PG, "/DeviceCMYK"),
    }
}

/// `/CS /DeviceRGB` группы страницы; `/DefaultRGB` страницы — `kind` (CalRGB γ 1).
fn dr_group_page(kind: GroupDflt) -> Vec<u8> {
    let mut d = Doc::default();
    let s = dr_group_space(&mut d, kind, "1");
    d.finish(
        DR_GROUP_OBJ,
        &format!("{DR_GROUP_GS} /ColorSpace << /DefaultRGB {s} >>"),
        (200, 100),
        "/Group << /S /Transparency /CS /DeviceRGB /I true >>",
        "",
    )
}

/// `/CS /DeviceRGB` группы формы: свой `/DefaultRGB` формы — CalRGB γ 1 (если `own`),
/// страницы — `kind` (CalRGB γ 3).
fn dr_group_form(own: bool, kind: GroupDflt) -> Vec<u8> {
    let mut d = Doc::default();
    let mut fres = DR_GROUP_GS.to_string();
    if own {
        fres = with_cs(&fres, &format!("/DefaultRGB {}", dr_cal([0, 1, 2], "1")));
    }
    let page = dr_group_space(&mut d, kind, "3");
    let fx = dr_form(
        &mut d,
        DR_GROUP_OBJ,
        Some(&fres),
        "/Group << /S /Transparency /CS /DeviceRGB /I true >>",
    );
    d.finish(
        b"/Fx Do",
        &format!("/XObject << /Fx {fx} 0 R >> /ColorSpace << /DefaultRGB {page} >>"),
        (200, 100),
        "",
        "",
    )
}

/// `/CS /DeviceRGB` группы вложенной формы F2 в F1 со своим `/DefaultRGB` γ 1; страница — γ 3.
fn dr_group_nested() -> Vec<u8> {
    let mut d = Doc::default();
    let f2 = dr_form(
        &mut d,
        DR_GROUP_OBJ,
        Some(DR_GROUP_GS),
        "/Group << /S /Transparency /CS /DeviceRGB /I true >>",
    );
    let f1 = dr_form(
        &mut d,
        b"/F2 Do",
        Some(&format!(
            "/XObject << /F2 {f2} 0 R >> /ColorSpace << /DefaultRGB {} >>",
            dr_cal([0, 1, 2], "1")
        )),
        "",
    );
    d.finish(
        b"/F1 Do",
        &format!(
            "/XObject << /F1 {f1} 0 R >> /ColorSpace << /DefaultRGB {} >>",
            dr_cal([0, 1, 2], "3")
        ),
        (200, 100),
        "",
        "",
    )
}

/// `/CS /DeviceRGB` группы мягкой маски: свой `/DefaultRGB` маски — γ 1 (если `own`),
/// страницы — γ 3; `blend` — два объекта с `ca` 0,5 в группе маски.
fn dr_mask_group(own: bool, blend: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let mut mres = if blend {
        DR_GROUP_GS.to_string()
    } else {
        "/ProcSet [/PDF]".to_string()
    };
    if own {
        mres = with_cs(&mres, &format!("/DefaultRGB {}", dr_cal([0, 1, 2], "1")));
    }
    let content: &[u8] = if blend {
        b"/H gs 0.6 0 0 0 k 0 0 150 100 re f 0 0 0.9 0 k 50 0 150 100 re f"
    } else {
        b"0.6 0 0 0 k 0 0 200 100 re f"
    };
    let mask = dr_form(
        &mut d,
        content,
        Some(&mres),
        "/Group << /S /Transparency /CS /DeviceRGB >>",
    );
    d.finish(
        b"/M gs 0 1 0 0 k 0 0 200 100 re f",
        &format!(
            "/ColorSpace << /DefaultRGB {} >> /ExtGState << /M << /SMask << /S /Luminosity /G \
             {mask} 0 R >> >> >>",
            dr_cal([0, 1, 2], "3")
        ),
        (200, 100),
        "",
        "",
    )
}

/// Общий Indexed (по ссылке) на странице (PA…PC) и в форме со своим `/DefaultRGB` (FA…FC).
fn dr_shared_indexed() -> Vec<u8> {
    let mut d = Doc::default();
    let ind = d.add("[/Indexed /DeviceRGB 0 <ff8040>]");
    let fs = dr_dn(&mut d, &FM, "/DeviceCMYK");
    let fx = dr_form(
        &mut d,
        b"/CSI cs 0 sc 50 50 40 40 re f",
        Some(&format!(
            "/ColorSpace << /CSI {ind} 0 R /DefaultRGB {fs} >>"
        )),
        "",
    );
    let ps = dr_dn(&mut d, &PG, "/DeviceCMYK");
    d.finish(
        b"/CSI cs 0 sc 10 10 30 30 re f /Fx Do",
        &format!("/XObject << /Fx {fx} 0 R >> /ColorSpace << /CSI {ind} 0 R /DefaultRGB {ps} >>"),
        (100, 100),
        "",
        "",
    )
}

/// Плашка `/Spot` с запасным `alt` на странице с `/DefaultRGB` PA…PC.
fn dr_spot(alt_rgb: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (alt, c1) = if alt_rgb {
        ("/DeviceRGB", "[1 0.5 0.25]".to_string())
    } else {
        ("/DeviceCMYK", "[0 0.5 0.75 0]".to_string())
    };
    let c0 = if alt_rgb { "[1 1 1]" } else { "[0 0 0 0]" };
    let sep = d.add(format!(
        "[/Separation /Spot {alt} << /FunctionType 2 /Domain [0 1] /C0 {c0} /C1 {c1} /N 1 >>]"
    ));
    let s = dr_dn(&mut d, &PG, "/DeviceCMYK");
    d.finish(
        format!("/S1 cs 1 sc{DR_RECT}").as_bytes(),
        &format!("/ColorSpace << /S1 {sep} 0 R /DefaultRGB {s} >>"),
        (100, 100),
        "",
        "",
    )
}

/// Битые `/DefaultRGB` (Ш0.6): gs рисует как без него, молча.
fn dr_broken(label: &str) -> Vec<u8> {
    let mut d = Doc::default();
    let value = match label {
        "lab" => "[/Lab << /WhitePoint [0.9505 1 1.089] >>]".to_string(),
        "indexed" => "[/Indexed /DeviceRGB 0 <ff0000>]".into(),
        "pattern" => "/Pattern".into(),
        "icc4" => dr_icc(&mut d, common::ISOCOATED, 4, ""),
        "cmyk" => "/DeviceCMYK".into(),
        "gray" => "/DeviceGray".into(),
        "sep" => {
            let f = fn_zero(&mut d, 1, 4);
            format!("[/Separation /SX /DeviceCMYK {f} 0 R]")
        }
        "dn4" => dr_dn(&mut d, &["QA", "QB", "QC", "QD"], "/DeviceCMYK"),
        "number" => "5".into(),
        "dict" => "<< /A 1 >>".into(),
        "badref" => "99 0 R".into(),
        "badicc" => format!(
            "[/ICCBased {} 0 R]",
            d.add(stream("/N 3", &b"not a profile".repeat(10)))
        ),
        _ => panic!("{label}"),
    };
    d.finish(
        format!("{DR_C} rg{DR_RECT}").as_bytes(),
        &format!("/ColorSpace << /DefaultRGB {value} >>"),
        (100, 100),
        "",
        "",
    )
}

/// A3 `/DefaultRGB` (бриф A3, Р10; замеры Ш0.6): места таблицы Р10 на странице, виды
/// пространства по умолчанию, формы, глиф Type 3, вид аннотации, мягкая маска, `/CS`
/// группы, общий Indexed, плашка, битые виды, `/DefaultGray` и `/DefaultCMYK`. Где gs
/// берёт страничный (или вызывающего), — «по стандарту» с двойником по стандарту; режим
/// gs сверяет [`gs_mode_is_gs`].
fn default_rgb() -> Vec<Case> {
    let mut out = Vec::new();
    // Места на странице: DeviceN PA…PC с запасным DeviceCMYK. JPX `colr` 18 (sYCC) не
    // готов (S1-17); `colr` 16 — в A2 (`tests/default_rgb.rs`): разжатие 9/7 расходится с
    // gs и без `/DefaultRGB`.
    for place in Place::ALL {
        let c = case(
            format!("dr-page-{}", place.name()),
            dr_page(place, Some(Dflt::DnCmyk)),
        );
        out.push(match place {
            Place::Jpx18 => c.expect(Expect::NotReady(R7_PLUS)),
            _ => c,
        });
    }
    // Виды пространства по умолчанию на `rg` и изображении (и Indexed, `sh`).
    for (label, kind) in [
        ("dn-rgb", Dflt::DnRgb),
        ("icc-srgb", Dflt::IccSrgb),
        ("icc-wide", Dflt::IccWide),
        ("cal", Dflt::Cal),
        ("dev", Dflt::Dev),
    ] {
        for place in [Place::Rg, Place::Image] {
            let c = case(
                format!("dr-{label}-{}", place.name()),
                dr_page(place, Some(kind)),
            );
            // `/DefaultRGB /DeviceRGB` не битый (Р10), а gs жалуется (замер Ш0.9).
            out.push(if matches!(kind, Dflt::Dev) {
                c.complaint()
            } else {
                c
            });
        }
    }
    out.push(case(
        "dr-cal-indexed",
        dr_page(Place::Indexed, Some(Dflt::Cal)),
    ));
    out.push(case(
        "dr-icc-wide-sh",
        dr_page(Place::Sh, Some(Dflt::IccWide)),
    ));
    out.push(case(
        "dr-icc-wide-inline",
        dr_page(Place::Inline, Some(Dflt::IccWide)),
    ));
    // Формы: свой `/DefaultRGB` и без `/Resources` — как gs.
    for place in [
        Place::Rg,
        Place::Image,
        Place::Sh,
        Place::Pattern,
        Place::Indexed,
        Place::Inline,
    ] {
        out.push(case(
            format!("dr-form-own-{}", place.name()),
            dr_form_page(place, FormRes::Own, Dfl::On),
        ));
    }
    for place in [Place::Rg, Place::Sh, Place::Indexed, Place::Inline] {
        let c = case(
            format!("dr-form-nores-{}", place.name()),
            dr_form_page(place, FormRes::NoRes, Dfl::On),
        );
        // Имя из ресурсов вызывающего: gs жалуется «stream inherited a resource».
        out.push(if matches!(place, Place::Sh | Place::Indexed) {
            c.complaint()
        } else {
            c
        });
    }
    // Формы со своими `/Resources` без `/DefaultRGB` или с `/DefaultRGB /DeviceRGB`: по
    // стандарту — DeviceRGB (двойник — страница без `/DefaultRGB`), gs — страничный.
    for (label, fres, places) in [
        (
            "none",
            FormRes::OwnNone,
            &[Place::Rg, Place::Image, Place::Sh, Place::Indexed][..],
        ),
        ("dev", FormRes::OwnDev, &[Place::Rg, Place::Image][..]),
    ] {
        for &place in places {
            let c = case(
                format!("dr-form-{label}-{}", place.name()),
                dr_form_page(place, fres, Dfl::On),
            )
            .standard_as(
                DR_CLAUSE,
                dr_form_page(place, FormRes::OwnNone, Dfl::Registered),
            );
            out.push(if fres == FormRes::OwnDev {
                c.complaint()
            } else {
                c
            });
        }
    }
    // Свой негодный `/DefaultRGB` формы: gs жалуется — «Илья».
    out.push(
        case(
            "dr-form-lab-rg",
            dr_form_page(Place::Rg, FormRes::OwnLab, Dfl::On),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
    );
    // Вложенная форма: F2 без `/Resources` по стандарту — словарь страницы (ISO 32000-2
    // §7.8.3, §8.6.5.6; бриф S1-50, посадка Ц6, Т3: двойник — F2 со своими `/Resources` с
    // `/DefaultRGB` страницы), gs — F1; F2 со своими без `/DefaultRGB` — по стандарту
    // DeviceRGB, gs — F1.
    out.push(
        case("dr-nested-nores", dr_nested(false, Dfl::On, Dfl::On))
            .standard_as(DR_CLAUSE, dr_nested_page_twin()),
    );
    out.push(
        case("dr-nested-own-none", dr_nested(true, Dfl::On, Dfl::On))
            .standard_as(DR_CLAUSE, dr_nested(true, Dfl::Registered, Dfl::Registered)),
    );
    // Глиф Type 3.
    out.push(case(
        "dr-glyph-nores",
        dr_glyph(GlyphRes::NoRes, false, Dfl::On),
    ));
    out.push(
        case("dr-glyph-own", dr_glyph(GlyphRes::Own, false, Dfl::On))
            .standard_as(DR_CLAUSE, dr_glyph(GlyphRes::TwinOwn, false, Dfl::On)),
    );
    out.push(
        case(
            "dr-glyph-own-none",
            dr_glyph(GlyphRes::OwnNone, false, Dfl::On),
        )
        .standard_as(
            DR_CLAUSE,
            dr_glyph(GlyphRes::OwnNone, false, Dfl::Registered),
        ),
    );
    out.push(
        case(
            "dr-glyph-inform-own",
            dr_glyph(GlyphRes::Own, true, Dfl::On),
        )
        .standard_as(DR_CLAUSE, dr_glyph(GlyphRes::TwinOwn, true, Dfl::On)),
    );
    // Глиф без `/Resources` шрифта в форме: по стандарту — ресурсы страницы (табл. 112),
    // gs — формы.
    out.push(
        case(
            "dr-glyph-inform-nores",
            dr_glyph(GlyphRes::NoRes, true, Dfl::On),
        )
        .standard_as(DR_CLAUSE, dr_glyph(GlyphRes::TwinPage, true, Dfl::On)),
    );
    // Вид аннотации.
    out.push(case("dr-annot-own", dr_annot(Some(true), Dfl::On)));
    out.push(
        case("dr-annot-own-none", dr_annot(Some(false), Dfl::On))
            .standard_as(DR_CLAUSE, dr_annot(Some(false), Dfl::Registered)),
    );
    out.push(case("dr-annot-nores", dr_annot(None, Dfl::On)));
    // Мягкая маска (цвет в группе маски).
    out.push(case("dr-smask-own", dr_smask(Some(true), Dfl::On)));
    out.push(
        case("dr-smask-own-none", dr_smask(Some(false), Dfl::On))
            .standard_as(DR_CLAUSE, dr_smask(Some(false), Dfl::Registered)),
    );
    // DeviceN страницы в группе мягкой маски: яркость у gs иная, чем у того же
    // пространства, заданного явно (замер Ш0.9) — «Илья».
    out.push(case("dr-smask-nores", dr_smask(None, Dfl::On)).expect(Expect::NotReady(ILYA)));
    // `/CS /DeviceRGB` групп.
    // CalRGB как пространство смешения компоновщик не знает: неготово `group_space`.
    let group_space = Expect::NotReady(R10_PLUS);
    out.push(case("dr-group-page-cal", dr_group_page(GroupDflt::Cal)).expect(group_space));
    out.push(case("dr-group-page-icc", dr_group_page(GroupDflt::Icc)));
    out.push(case("dr-group-page-dn", dr_group_page(GroupDflt::Dn)));
    out.push(
        case("dr-group-form-own-cal", dr_group_form(true, GroupDflt::Cal)).expect(group_space),
    );
    out.push(
        case(
            "dr-group-form-none-cal",
            dr_group_form(false, GroupDflt::Cal),
        )
        .expect(group_space),
    );
    out.push(case(
        "dr-group-form-none-icc",
        dr_group_form(false, GroupDflt::Icc),
    ));
    out.push(case("dr-group-nested-cal", dr_group_nested()).expect(group_space));
    out.push(
        case("dr-mgroup-own", dr_mask_group(true, false)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    out.push(
        case("dr-mgroup-none", dr_mask_group(false, false)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    out.push(
        case("dr-mgroup2-own", dr_mask_group(true, true)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    out.push(
        case("dr-mgroup2-none", dr_mask_group(false, true)).on_psd(Expect::Quant16(MASK_CMYK_16)),
    );
    // Общий Indexed, плашки.
    out.push(case("dr-shared-indexed", dr_shared_indexed()));
    // Запасное DeviceRGB плашки → DeviceN: §8.6.6.4 не допускает, gs жалуется — «Илья».
    out.push(
        case("dr-spot-alt-rgb", dr_spot(true))
            .expect(Expect::NotReady(ILYA))
            .complaint(),
    );
    out.push(case("dr-spot-alt-cmyk", dr_spot(false)));
    // Битые: gs рисует как без него и жалуется (замер Ш0.9) — «Илья» (правило четырёх
    // случаев, п. 3). Неразрешимая ссылка в `/ColorSpace` — отказ модели, как у любого
    // ресурса.
    for label in [
        "lab", "indexed", "pattern", "icc4", "cmyk", "gray", "sep", "dn4", "number", "dict",
    ] {
        out.push(
            case(format!("dr-bad-{label}"), dr_broken(label))
                .expect(Expect::NotReady(ILYA))
                .complaint(),
        );
    }
    // A `/DefaultRGB` ICCBased whose profile the engine does not process, no `/Alternate`:
    // Device by `/N` (S1-50 C7; ISO 32000-2 Table 65), as gs paints it with a complaint;
    // not counted (D:205).
    out.push(case("dr-bad-badicc", dr_broken("badicc")).complaint());
    out.push(case("dr-bad-badref", dr_broken("badref")).expect(Expect::Error));
    out
}

// ------------------------------------- S1-49, посадка 2: `/DefaultGray`, `/DefaultCMYK`

/// Случаи «по стандарту», где режим gs цепочкой gs не повторяет (строка очереди «S1-49,
/// посадка 2: режим gs в мягкой маске»): Separation или DeviceN вызывающего потока в группе
/// мягкой маски — в режиме gs неготово «Илья», как `dr-smask-nores` (шаг 0, `m_g_sep_page`,
/// `m_k_dn_page`); ICCBased вызывающего — цепочка заменяет, но яркость маски у движка без
/// управления цветом (решение 2026-12-01): K 127 и C84 … K98, у gs — K 55 и C49 … K57
/// (§8.3, шаг 0 `m_k_none`).
const GS_MODE_ILYA: [&str; 6] = [
    "dgc-mask-g-sep-page",
    "dgc-mask-k-dn-page",
    "dgc-mask-g-none",
    "dgc-mask-g-own",
    "dgc-mask-k-none",
    "dgc-mask-k-own",
];

/// Часть текста записи `/Default*` (`ifpdf_content::DEFAULT_RGB_BY_STANDARD`).
const DGC_CLAUSE: &str = "§8.6.5.6: /DefaultGray";

/// Вид `/DefaultGray` или `/DefaultCMYK` (шаг 0 посадки 2).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dg {
    None,
    /// ICCBased не выходного профиля: γ 2,2 у Gray, PSO Uncoated у CMYK.
    Icc,
    /// ICCBased выходного профиля (ISOcoated v2) — только CMYK.
    Out,
    /// CalGray γ 2,2 — только Gray.
    Cal,
    /// Separation SpotA — только Gray.
    Sep,
    /// DeviceN [PA PB PC PD] с запасным DeviceCMYK, функция — тождество — только CMYK.
    Dn4,
    /// То же Device-пространство.
    Dev,
}

const SEP_A: &str = "[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 \
                     0] /C1 [0 0.8 0.2 0.1] /N 1 >>]";

fn dg_value(d: &mut Doc, cmyk: bool, kind: Dg) -> Option<String> {
    Some(match kind {
        Dg::None => return None,
        Dg::Icc if cmyk => dr_icc(d, common::PSO, 4, ""),
        Dg::Icc => dr_icc(d, &common::g22_icc(), 1, ""),
        Dg::Out => dr_icc(d, common::ISOCOATED, 4, ""),
        Dg::Cal => "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]".into(),
        Dg::Sep => SEP_A.into(),
        Dg::Dn4 => {
            let f = d.add(stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{}",
            ));
            format!("[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK {f} 0 R]")
        }
        Dg::Dev if cmyk => "/DeviceCMYK".into(),
        Dg::Dev => "/DeviceGray".into(),
    })
}

/// Ключ и Device-пространство.
fn dg_key(cmyk: bool) -> (&'static str, &'static str) {
    if cmyk {
        ("DefaultCMYK", "/DeviceCMYK")
    } else {
        ("DefaultGray", "/DeviceGray")
    }
}

/// Чёрный и средний тон: компоненты.
fn dg_tones(cmyk: bool) -> (&'static str, &'static str) {
    if cmyk {
        ("0 0 0 1", "0.2 0.4 0.6 0.1")
    } else {
        ("0", "0.5")
    }
}

/// Заливка (`stroke` — обводка) цветом `c`: оператором устройства или явным `/X`.
fn dg_paint(cmyk: bool, twin: bool, stroke: bool, c: &str) -> String {
    match (twin, stroke, cmyk) {
        (true, false, _) => format!("/X cs {c} scn"),
        (true, true, _) => format!("/X CS {c} SCN"),
        (false, false, true) => format!("{c} k"),
        (false, true, true) => format!("{c} K"),
        (false, false, false) => format!("{c} g"),
        (false, true, false) => format!("{c} G"),
    }
}

/// Места на странице 200×100 (шаг 0 посадки 2): верхний ряд — заливка чёрным и средним,
/// обводка, изображение XObject, встроенное; нижний — Indexed с базой Device*, `sh`,
/// узор-шейдинг, изображение Indexed, изображение чёрным. `twin` — двойник: без
/// `/Default*`, пространство по умолчанию записано явно везде. Обводка (`stroke`) — только
/// без gs: при 72 dpi у неё своя запись S1-24 (`STROKE_SA`), а 300 dpi её нет.
fn dgc_page(cmyk: bool, kind: Dg, twin: bool, stroke: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let value = dg_value(&mut d, cmyk, kind);
    let (key, dev) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let space = match (&value, twin) {
        (Some(v), true) => v.clone(),
        _ => dev.to_string(),
    };
    let (bk, md): (&[u8], &[u8]) = if cmyk {
        (&[0, 0, 0, 255], &[0x33, 0x66, 0x99, 0x1a])
    } else {
        (&[0], &[0x80])
    };
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let image = |d: &mut Doc, sp: &str, data: &[u8]| {
        d.add(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {sp}"
            ),
            data,
        ))
    };
    let im = image(&mut d, &space, md);
    let ib = image(&mut d, &space, bk);
    let indexed = format!("[/Indexed {space} 1 <{}{}>]", hex(bk), hex(md));
    let ii = image(&mut d, &indexed, &[1]);
    let sh = format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 200 0] /Extend [true true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [{mid}] /C1 [{mid}] /N 1 >> >>"
    );
    let inline = match (twin, cmyk) {
        (true, _) => "/X",
        (false, true) => "/CMYK",
        (false, false) => "/G",
    };
    let content = format!(
        "q {} 0 60 20 20 re f Q q {} 40 60 20 20 re f Q q 8 w {}{} \
         q 20 0 0 20 120 60 cm /Im Do Q \
         q 20 0 0 20 160 60 cm BI /W 1 /H 1 /BPC 8 /CS {inline} /F /AHx ID {}> EI Q \
         q /I cs 1 sc 0 10 20 20 re f Q q 40 10 20 20 re W n /S sh Q \
         q /Pattern cs /P scn 80 10 20 20 re f Q q 20 0 0 20 120 10 cm /Ii Do Q \
         q 20 0 0 20 160 10 cm /Ib Do Q",
        dg_paint(cmyk, twin, false, black),
        dg_paint(cmyk, twin, false, mid),
        dg_paint(cmyk, twin, true, mid),
        if stroke {
            " 80 70 m 100 70 l S Q"
        } else {
            " Q"
        },
        hex(md),
    );
    let default = match (&value, twin) {
        (Some(v), false) => format!("/{key} {v}"),
        _ => String::new(),
    };
    d.finish(
        content.as_bytes(),
        &format!(
            "/ColorSpace << {default} /X {space} /I {indexed} >> /XObject << /Im {im} 0 R /Ii \
             {ii} 0 R /Ib {ib} 0 R >> /Shading << /S {sh} >> /Pattern << /P << /PatternType 2 \
             /Shading {sh} >> >>"
        ),
        (200, 100),
        "",
        "",
    )
}

/// JPX без `/ColorSpace` (`colr` 17 — серый, `colr` 12 — CMYK) при `/Default*` вида
/// `kind`; `twin` — то же изображение с `/ColorSpace` пространства по умолчанию, без
/// `/Default*` (`kind` `None` — `/ColorSpace` Device*).
fn dgc_jpx(cmyk: bool, kind: Dg, twin: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let value = dg_value(&mut d, cmyk, kind);
    let (key, dev) = dg_key(cmyk);
    let (data, w, h): (&[u8], u32, u32) = if cmyk {
        (JPX12, 40, 30)
    } else {
        (JPX17, 37, 23)
    };
    let cs = if twin {
        format!("/ColorSpace {}", value.clone().unwrap_or(dev.into()))
    } else {
        String::new()
    };
    let im = d.add(stream(
        &format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /Filter /JPXDecode {cs}"),
        data,
    ));
    let default = match (&value, twin) {
        (Some(v), false) => format!("/ColorSpace << /{key} {v} >>"),
        _ => String::new(),
    };
    d.finish(
        b"q 80 0 0 60 10 20 cm /Im Do Q",
        &format!("{default} /XObject << /Im {im} 0 R >>"),
        (100, 100),
        "",
        "",
    )
}

const JPX17: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
const JPX12: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/cmyk8_53.jp2");

/// Ресурсы формы и аннотации: свой `/Default*` (`Some(true)`), свои без (`Some(false)`),
/// без `/Resources` (`None`).
fn dg_own(d: &mut Doc, cmyk: bool, own: Option<bool>) -> String {
    let (key, _) = dg_key(cmyk);
    match own {
        Some(true) => {
            let v = dg_value(d, cmyk, Dg::Icc).unwrap_or_default();
            format!("/Resources << /ColorSpace << /{key} {v} >> >>")
        }
        Some(false) => "/Resources << >>".into(),
        None => String::new(),
    }
}

/// Страница с `/Default*` ICCBased не выходного (`page`; иначе — без): A — чёрный
/// страницы (явным `/X`, если `twin`), D — форма со своими ресурсами `own` и чёрным.
fn dgc_form(cmyk: bool, page: bool, own: Option<bool>, twin: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, dev) = dg_key(cmyk);
    let (black, _) = dg_tones(cmyk);
    let fres = dg_own(&mut d, cmyk, own);
    let fx = d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 20 20] {fres}"),
        format!("{} 0 0 20 20 re f", dg_paint(cmyk, false, false, black)).as_bytes(),
    ));
    let value = if page || twin {
        dg_value(&mut d, cmyk, Dg::Icc)
    } else {
        None
    };
    let x = value.clone().unwrap_or(dev.into());
    let default = match (&value, twin) {
        (Some(v), false) => format!("/{key} {v}"),
        _ => String::new(),
    };
    d.finish(
        format!(
            "q {} 0 40 20 20 re f Q q 1 0 0 1 60 40 cm /Fx Do Q",
            dg_paint(cmyk, twin, false, black)
        )
        .as_bytes(),
        &format!("/ColorSpace << {default} /X {x} >> /XObject << /Fx {fx} 0 R >>"),
        (100, 100),
        "",
        "",
    )
}

/// Вид аннотации `/Square` с чёрным и средним; страница — с `/Default*` ICCBased не
/// выходного (`page`) или без; ресурсы вида — `own`.
fn dgc_annot(cmyk: bool, page: bool, own: Option<bool>) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, _) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let fres = dg_own(&mut d, cmyk, own);
    let ap = d.add(stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 20] {fres}"),
        format!(
            "{} 0 0 20 20 re f {} 40 0 20 20 re f",
            dg_paint(cmyk, false, false, black),
            dg_paint(cmyk, false, false, mid)
        )
        .as_bytes(),
    ));
    let annot = d.add(format!(
        "<< /Type /Annot /Subtype /Square /F 4 /Rect [0 40 100 60] /AP << /N {ap} 0 R >> >>"
    ));
    let res = if page {
        let v = dg_value(&mut d, cmyk, Dg::Icc).unwrap_or_default();
        format!("/ColorSpace << /{key} {v} >>")
    } else {
        String::new()
    };
    d.finish(b"", &res, (100, 100), &format!("/Annots [{annot} 0 R]"), "")
}

/// Глиф Type 3 (`d0`, чёрный и средний в глифе) со своими ресурсами `own`; страница — с
/// `/Default*` ICCBased не выходного (`page`) или без.
fn dgc_glyph(cmyk: bool, page: bool, own: Option<bool>) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, _) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let fres = dg_own(&mut d, cmyk, own);
    let ga = d.add(stream(
        "",
        format!(
            "1000 0 d0 {} 0 0 1000 1000 re f",
            dg_paint(cmyk, false, false, black)
        )
        .as_bytes(),
    ));
    let gb = d.add(stream(
        "",
        format!(
            "1000 0 d0 {} 0 0 1000 1000 re f",
            dg_paint(cmyk, false, false, mid)
        )
        .as_bytes(),
    ));
    let font = d.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 \
         0 0] /CharProcs << /a {ga} 0 R /b {gb} 0 R >> /Encoding << /Type /Encoding \
         /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 /Widths [1000 1000] {fres} >>"
    ));
    let cs = if page {
        let v = dg_value(&mut d, cmyk, Dg::Icc).unwrap_or_default();
        format!("/ColorSpace << /{key} {v} >>")
    } else {
        String::new()
    };
    d.finish(
        b"BT /F3 20 Tf 0 40 Td (a) Tj ET BT /F3 20 Tf 40 40 Td (b) Tj ET",
        &format!("/Font << /F3 {font} 0 R >> {cs}"),
        (100, 100),
        "",
        "",
    )
}

/// Мягкая маска `/Luminosity`: группа маски `/CS Device*`, во всю форму `fill`; под маской
/// — чёрный CMYK `under` (оператором или явным `/X`). `page` — значение `/Default*`
/// страницы, `mres` — `/Resources` формы маски (`None` — без), `more` — ещё ресурсы
/// страницы (двойник).
fn dgc_mask(
    d: &mut Doc,
    cmyk: bool,
    page: Option<&str>,
    mres: Option<&str>,
    fill: &str,
    under: &str,
    more: &str,
) -> Vec<u8> {
    let (key, dev) = dg_key(cmyk);
    let mres = mres.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    let form = d.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS \
             {dev} >> {mres}"
        ),
        format!("{fill} 0 0 100 100 re f").as_bytes(),
    ));
    let default = page.map_or(String::new(), |v| format!("/{key} {v}"));
    let content = format!("q /M gs {under} 20 20 60 60 re f Q");
    let d = std::mem::take(d);
    d.finish(
        content.as_bytes(),
        &format!(
            "/ExtGState << /M << /SMask << /S /Luminosity /G {form} 0 R >> >> >> /ColorSpace << \
             {default} {more} >>"
        ),
        (100, 100),
        "",
        "",
    )
}

/// Сцены мягкой маски шага 0 (`m_*`): (имя, страница, двойник по стандарту — без замены
/// в маске; `None` — «совпал»).
fn dgc_masks() -> Vec<(String, Vec<u8>, Option<Vec<u8>>)> {
    let mut out = Vec::new();
    // Gray: страница γ 2,2; маска `0.5 g`; под маской `0 0 0 1 k`.
    for (label, mres, standard) in [
        ("none", None, true),
        ("own", Some(""), true),
        ("def", Some("own"), false),
    ] {
        let mut d = Doc::default();
        let v = dg_value(&mut d, false, Dg::Icc).unwrap_or_default();
        let own = format!("/ColorSpace << /DefaultGray {v} >>");
        let mres = mres.map(|m| if m == "own" { own.as_str() } else { m });
        let pdf = dgc_mask(&mut d, false, Some(&v), mres, "0.5 g", "0 0 0 1 k", "");
        let twin = standard.then(|| {
            dgc_mask(
                &mut Doc::default(),
                false,
                None,
                None,
                "0.5 g",
                "0 0 0 1 k",
                "",
            )
        });
        out.push((format!("dgc-mask-g-{label}"), pdf, twin));
    }
    // CMYK: страница PSO; маска `0 0 0 0.5 k`; под маской — чёрный страницы (заменён).
    for (label, page, mres, standard) in [
        ("none", true, None, true),
        ("own", true, Some(""), true),
        ("def", true, Some("own"), false),
        ("ownonly", false, Some("own"), false),
    ] {
        let mut d = Doc::default();
        let v = dg_value(&mut d, true, Dg::Icc).unwrap_or_default();
        let own = format!("/ColorSpace << /DefaultCMYK {v} >>");
        let mres = mres.map(|m| if m == "own" { own.as_str() } else { m });
        let pdf = dgc_mask(
            &mut d,
            true,
            page.then_some(v.as_str()),
            mres,
            "0 0 0 0.5 k",
            "0 0 0 1 k",
            "",
        );
        let twin = standard.then(|| {
            let mut d = Doc::default();
            let v = dg_value(&mut d, true, Dg::Icc).unwrap_or_default();
            dgc_mask(
                &mut d,
                true,
                None,
                None,
                "0 0 0 0.5 k",
                "/X cs 0 0 0 1 scn",
                &format!("/X {v}"),
            )
        });
        out.push((format!("dgc-mask-k-{label}"), pdf, twin));
    }
    // Separation как `/DefaultGray` маски (своя) и страницы.
    let own = format!("/ColorSpace << /DefaultGray {SEP_A} >>");
    let plain = |d: &mut Doc| dgc_mask(d, false, None, None, "0.5 g", "0 0 0 1 k", "");
    out.push((
        "dgc-mask-g-sep-own".into(),
        dgc_mask(
            &mut Doc::default(),
            false,
            None,
            Some(&own),
            "0.5 g",
            "0 0 0 1 k",
            "",
        ),
        Some(plain(&mut Doc::default())),
    ));
    // Страничный: краска SpotA регистрируется при входе — у двойника `cs` в начале.
    out.push((
        "dgc-mask-g-sep-page".into(),
        dgc_mask(
            &mut Doc::default(),
            false,
            Some(SEP_A),
            None,
            "0.5 g",
            "0 0 0 1 k",
            "",
        ),
        Some(dgc_mask(
            &mut Doc::default(),
            false,
            None,
            None,
            "0.5 g",
            "/R cs 0 0 0 1 k",
            &format!("/R {SEP_A}"),
        )),
    ));
    // DeviceN как `/DefaultCMYK` маски (своя: запасное — тождество, «совпал») и страницы.
    let mut d = Doc::default();
    let v = dg_value(&mut d, true, Dg::Dn4).unwrap_or_default();
    let own = format!("/ColorSpace << /DefaultCMYK {v} >>");
    out.push((
        "dgc-mask-k-dn-own".into(),
        dgc_mask(
            &mut d,
            true,
            None,
            Some(&own),
            "0.2 0.4 0.6 0.1 k",
            "0 0 0 1 k",
            "",
        ),
        None,
    ));
    let mut d = Doc::default();
    let v = dg_value(&mut d, true, Dg::Dn4).unwrap_or_default();
    let pdf = dgc_mask(
        &mut d,
        true,
        Some(&v),
        None,
        "0.2 0.4 0.6 0.1 k",
        "0 0 0 1 k",
        "",
    );
    let mut d = Doc::default();
    let v = dg_value(&mut d, true, Dg::Dn4).unwrap_or_default();
    let twin = dgc_mask(
        &mut d,
        true,
        None,
        None,
        "0.2 0.4 0.6 0.1 k",
        "/X cs 0 0 0 1 scn",
        &format!("/X {v}"),
    );
    out.push(("dgc-mask-k-dn-page".into(), pdf, Some(twin)));
    out
}

/// Группа `/CS Device*` страницы (`form` — формы во всю страницу с `/I true`) при
/// `/Default*` ICCBased не выходного у страницы (`page`) и формы (`own`): A — чёрный,
/// B — средний, C — `1 0 0 rg`, D — B и поверх A с `ca` 0,5, E — `1 0 0 rg` с `ca` 0,5. В
/// форме — только RGB (A, B — `0 0 1 rg`, `0 1 0 rg`): видно пространство смешения, а
/// замена содержимого формы со своими `/Resources` — случай `dgc-form-*-own`.
fn dgc_group(cmyk: bool, form: bool, page: bool, own: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, dev) = dg_key(cmyk);
    let (black, mid) = dg_tones(cmyk);
    let (a, b) = if form {
        ("0 0 1 rg".to_string(), "0 1 0 rg".to_string())
    } else {
        (
            dg_paint(cmyk, false, false, black),
            dg_paint(cmyk, false, false, mid),
        )
    };
    let content = format!(
        "q {a} 0 40 20 20 re f Q q {b} 40 40 20 20 re f Q q 1 0 0 rg 80 40 20 20 re f Q \
         q {b} 120 40 20 20 re f Q q /T gs {a} 120 40 20 20 re f Q \
         q /T gs 1 0 0 rg 160 40 20 20 re f Q"
    );
    let gs = "/ExtGState << /T << /ca 0.5 >> >>";
    let cs = |d: &mut Doc, on: bool| {
        if on {
            let v = dg_value(d, cmyk, Dg::Icc).unwrap_or_default();
            format!("/ColorSpace << /{key} {v} >>")
        } else {
            String::new()
        }
    };
    let pres = cs(&mut d, page);
    if form {
        let fres = cs(&mut d, own);
        let fx = d.add(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency \
                 /CS {dev} /I true >> /Resources << {gs} {fres} >>"
            ),
            content.as_bytes(),
        ));
        d.finish(
            b"/Fx Do",
            &format!("{pres} /XObject << /Fx {fx} 0 R >>"),
            (200, 100),
            "",
            "",
        )
    } else {
        d.finish(
            content.as_bytes(),
            &format!("{pres} {gs}"),
            (200, 100),
            &format!("/Group << /S /Transparency /CS {dev} >>"),
            "",
        )
    }
}

/// Наложение (решение координатора п. 3, шаг 0 `op_*`): фон `0.3 0.3 0.3 0.3 k` и поверх
/// под `/OP true` плашка SpotB 0,5; затем под `/OP true /OPM opm`: A — чёрный, B —
/// `0.2 0 0 0.5 k` (у Gray — `0.5 g`). `twin` — без `/Default*`, всё явным `/X`; `op`
/// `false` — то же без наложения у A и B (опора правила).
fn dgc_op(cmyk: bool, kind: Dg, opm: u8, twin: bool, op: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let value = dg_value(&mut d, cmyk, kind);
    let (key, dev) = dg_key(cmyk);
    let x = value.clone().unwrap_or(dev.into());
    let spot = if cmyk {
        "[/Separation /SpotB /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.5] /N \
         1 >>]"
    } else {
        "[/Separation /SpotB /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 \
         [0.5 0 0.5 0] /N 1 >>]"
    };
    let default = match (&value, twin) {
        (Some(v), false) => format!("/{key} {v}"),
        _ => String::new(),
    };
    let bg = if twin && cmyk {
        "/X cs 0.3 0.3 0.3 0.3 scn"
    } else {
        "0.3 0.3 0.3 0.3 k"
    };
    let (a, b) = if cmyk {
        ("0 0 0 1", "0.2 0 0 0.5")
    } else {
        ("0", "0.5")
    };
    // У двойника краски пространства регистрируются первыми, как у `/Default*` при входе.
    let first = if twin { "q /X cs Q " } else { "" };
    let content = format!(
        "{first}{bg} 0 0 100 100 re f q /On gs /SB cs 0.5 scn 0 0 100 100 re f Q q /O gs {} 0 40 20 20 \
         re f {} 40 40 20 20 re f Q",
        dg_paint(cmyk, twin, false, a),
        dg_paint(cmyk, twin, false, b)
    );
    let flag = if op { "true" } else { "false" };
    d.finish(
        content.as_bytes(),
        &format!(
            "/ColorSpace << /SB {spot} /X {x} {default} >> /ExtGState << /On << /OP true /op \
             true /OPM 1 >> /O << /OP {flag} /op {flag} /OPM {opm} >> >>"
        ),
        (100, 100),
        "",
        "",
    )
}

/// Негодный `/Default*` (`label`) на странице с чёрным и средним; `extra` — ещё ресурсы.
fn dgc_bad(cmyk: bool, value: &str, content: &str, extra: &str) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, _) = dg_key(cmyk);
    let value = if value == "dn4" {
        dg_value(&mut d, true, Dg::Dn4).unwrap_or_default()
    } else {
        value.to_string()
    };
    let extra = extra.replace("DN4", &value);
    d.finish(
        content.as_bytes(),
        &format!("/ColorSpace << /{key} {value} {extra} >>"),
        (100, 100),
        "",
        "",
    )
}

/// Виды заливки негодных: чёрный и средний.
fn dg_fill(cmyk: bool) -> String {
    let (black, mid) = dg_tones(cmyk);
    format!(
        "{} 0 40 20 20 re f {} 40 40 20 20 re f",
        dg_paint(cmyk, false, false, black),
        dg_paint(cmyk, false, false, mid)
    )
}

/// A3 `/DefaultGray`, `/DefaultCMYK` (бриф S1-49, посадка 2, проверки A2; шаг 0 —
/// `measurements.md`): места, виды, JPX, формы, вид аннотации, глиф Type 3, мягкая маска,
/// группы, наложение, негодные.
fn default_gray_cmyk() -> Vec<Case> {
    let mut out = Vec::new();
    for (cmyk, kinds) in [
        (false, &[Dg::Icc, Dg::Cal, Dg::Sep, Dg::Dev][..]),
        (true, &[Dg::Icc, Dg::Out, Dg::Dn4, Dg::Dev][..]),
    ] {
        let k = if cmyk { "k" } else { "g" };
        for &kind in kinds {
            let c = case(
                format!("dgc-page-{k}-{kind:?}").to_lowercase(),
                dgc_page(cmyk, kind, false, false),
            );
            // `/DefaultCMYK /DeviceCMYK`: годен, gs жалуется (как `/DefaultRGB /DeviceRGB`).
            out.push(if cmyk && kind == Dg::Dev {
                c.complaint()
            } else {
                c
            });
        }
        let jpx: &[Dg] = if cmyk {
            &[Dg::Icc, Dg::Out, Dg::Dn4]
        } else {
            &[Dg::Icc, Dg::Sep]
        };
        for &kind in jpx {
            out.push(case(
                format!("dgc-jpx-{k}-{kind:?}").to_lowercase(),
                dgc_jpx(cmyk, kind, false),
            ));
        }
        // Формы: свои `/Resources` без `/Default*` — по стандарту без замены, gs —
        // страничный; без `/Resources` и со своим — «совпал».
        out.push(
            case(
                format!("dgc-form-{k}-own"),
                dgc_form(cmyk, true, Some(false), false),
            )
            .standard_as(DR_CLAUSE, dgc_form(cmyk, false, Some(false), true)),
        );
        out.push(case(
            format!("dgc-form-{k}-nores"),
            dgc_form(cmyk, true, None, false),
        ));
        out.push(case(
            format!("dgc-form-{k}-def"),
            dgc_form(cmyk, true, Some(true), false),
        ));
        out.push(case(
            format!("dgc-annot-{k}-own"),
            dgc_annot(cmyk, false, Some(true)),
        ));
        out.push(
            case(
                format!("dgc-annot-{k}-own-none"),
                dgc_annot(cmyk, true, Some(false)),
            )
            .standard_as(DR_CLAUSE, dgc_annot(cmyk, false, Some(false))),
        );
        out.push(case(
            format!("dgc-annot-{k}-nores"),
            dgc_annot(cmyk, true, None),
        ));
        // Глиф Type 3: своих ресурсов gs не смотрит.
        out.push(
            case(
                format!("dgc-glyph-{k}-own-none"),
                dgc_glyph(cmyk, true, Some(false)),
            )
            .standard_as(DR_CLAUSE, dgc_glyph(cmyk, false, Some(false))),
        );
        out.push(case(
            format!("dgc-glyph-{k}-nores"),
            dgc_glyph(cmyk, true, None),
        ));
        // Группы.
        for (label, form, page, own) in [
            ("page", false, true, false),
            ("form-callers", true, true, false),
            ("form-own", true, false, true),
        ] {
            out.push(case(
                format!("dgc-group-{k}-{label}"),
                dgc_group(cmyk, form, page, own),
            ));
        }
        // Наложение: gs = правилу п. 2.
        let op: &[Dg] = if cmyk {
            &[Dg::None, Dg::Icc, Dg::Out, Dg::Dn4]
        } else {
            &[Dg::None, Dg::Icc, Dg::Sep]
        };
        for &kind in op {
            for opm in [0, 1] {
                out.push(case(
                    format!("dgc-op-{k}-{kind:?}-{opm}").to_lowercase(),
                    dgc_op(cmyk, kind, opm, false, true),
                ));
            }
        }
    }
    for (name, pdf, twin) in dgc_masks() {
        // Свой DeviceN маски: по стандарту без замены, gs заменяет; запасное — тождество,
        // пиксели совпали (запись — объявлена).
        let counted = name == "dgc-mask-k-dn-own";
        let c = case(name, pdf);
        out.push(match twin {
            Some(twin) => c.standard_as(DR_CLAUSE, twin),
            None if counted => c.match_counted(DGC_CLAUSE),
            None => c,
        });
    }
    // `/DefaultGray /DeviceGray` — gs молчит; Separation без серого — пустая пластина.
    out.push(case(
        "dgc-sep-unused",
        dgc_bad(false, SEP_A, "0 0 0 1 k 0 40 20 20 re f", ""),
    ));
    // Негодные: gs рисует как без них и жалуется — «Илья».
    for (cmyk, label, value) in [
        (
            false,
            "calrgb",
            "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]",
        ),
        (false, "lab", "[/Lab << /WhitePoint [0.9505 1 1.089] >>]"),
        (false, "indexed", "[/Indexed /DeviceGray 1 <0080>]"),
        (false, "pattern", "/Pattern"),
        (true, "sep", SEP_A),
        (true, "indexed", "[/Indexed /DeviceCMYK 0 <00000000>]"),
        (true, "pattern", "/Pattern"),
        (true, "gray", "/DeviceGray"),
    ] {
        let k = if cmyk { "k" } else { "g" };
        out.push(
            case(
                format!("dgc-bad-{k}-{label}"),
                dgc_bad(cmyk, value, &dg_fill(cmyk), ""),
            )
            .expect(Expect::NotReady(ILYA))
            .complaint(),
        );
    }
    // Двойник DeviceN явно на странице с тем же DeviceN в `/DefaultCMYK`: запасное
    // заменилось бы на DeviceN — gs отказывает `cs` с жалобой (шаг 0, `k_dn4`) — «Илья».
    out.push(
        case(
            "dgc-dn4-explicit",
            dgc_bad(
                true,
                "dn4",
                "/X cs 0.2 0.4 0.6 0.1 scn 0 40 20 20 re f",
                "/X DN4",
            ),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
    );
    // Плашка с запасным DeviceCMYK при `/DefaultCMYK` PSO (запасное заменяется) и DeviceN
    // («Илья», §8.6.6.4).
    let spot = "/S [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 \
                0] /C1 [0 0.5 0.75 0] /N 1 >>]";
    let mut d = Doc::default();
    let pso = dg_value(&mut d, true, Dg::Icc).unwrap_or_default();
    out.push(case(
        "dgc-spot-alt-cmyk-icc",
        d.finish(
            b"/S cs 1 sc 10 10 50 50 re f",
            &format!("/ColorSpace << /DefaultCMYK {pso} {spot} >>"),
            (100, 100),
            "",
            "",
        ),
    ));
    out.push(
        case(
            "dgc-spot-alt-cmyk-dn4",
            dgc_bad(true, "dn4", "/S cs 1 sc 10 10 50 50 re f", spot),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
    );
    out
}

// ---------------------------------------------------------------- A2 без gs (посадка 2)

/// Свой рендер (профили рецепта): пластины, счёт расхождения с gs, тексты
/// `render.default_applied`, `pdf.by_standard` `/Default*`.
struct Own {
    hash: String,
    plates: gsref::Rendered,
    differs: u64,
    applied: Vec<String>,
    standard: bool,
}

fn own_render(pdf: &[u8], gs_mode: bool) -> Own {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = common::gs_options(72);
    options.profiles = common::Set::Gsref.render();
    common::gs_rules(&mut options, gs_mode);
    let r = ifpdf_render::render(&doc, &page, &options).expect("свой рендер");
    let plates = common::to_gsref(&r.plates);
    Own {
        hash: common::plates_hash(&plates),
        plates,
        differs: r.spent.default_gs_differs,
        applied: r
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_render::DEFAULT_APPLIED)
            .map(|w| w.text.clone())
            .collect(),
        standard: r.warnings.iter().any(|w| {
            w.code == ifpdf_content::BY_STANDARD && w.text == ifpdf_content::DEFAULT_RGB_BY_STANDARD
        }),
    }
}

/// Отсчёт пластины `name` в точке (x, y) пикселей сверху; нет пластины — 0.
fn px(r: &gsref::Rendered, name: &[u8], x: u32, y: u32) -> u32 {
    let at = (y * r.width + x) as usize;
    r.plates
        .iter()
        .find(|p| p.name == name)
        .map_or(0, |p| match &p.ink {
            gsref::Samples::U8(v) => u32::from(v[at]),
            gsref::Samples::U16(v) => u32::from(v[at]),
        })
}

const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// Хеш процессных пластин.
fn process_hash(r: &gsref::Rendered) -> String {
    let mut r = r.clone();
    r.plates.retain(|p| PROCESS.contains(&p.name.as_slice()));
    common::plates_hash(&r)
}

/// Заметка ждётся у ICCBased и CalGray, кроме ICCBased выходного профиля.
fn noted(kind: Dg) -> bool {
    matches!(kind, Dg::Icc | Dg::Cal)
}

#[test]
fn gray_cmyk_places_equal_twin() {
    // Движок = своему рендеру двойника `/X cs` (бриф S1-49, посадка 2, A2): места страницы
    // и JPX, оба режима; заметка — раз на страницу и ключ, текст побайтно.
    for (cmyk, kinds) in [
        (false, &[Dg::Icc, Dg::Cal, Dg::Sep, Dg::Dev][..]),
        (true, &[Dg::Icc, Dg::Out, Dg::Dn4, Dg::Dev][..]),
    ] {
        let key = if cmyk {
            ifpdf_content::DefaultKey::Cmyk
        } else {
            ifpdf_content::DefaultKey::Gray
        };
        let none = own_render(&dgc_page(cmyk, Dg::None, false, true), false).hash;
        for &kind in kinds {
            let name = format!("{kind:?} cmyk={cmyk}");
            let own = own_render(&dgc_page(cmyk, kind, false, true), false);
            let twin = own_render(&dgc_page(cmyk, kind, true, true), false);
            assert_eq!(own.hash, twin.hash, "{name}: ≠ двойнику");
            // Режим gs — против режима gs двойника: обводка в нём по правилу gs.
            assert_eq!(
                own_render(&dgc_page(cmyk, kind, false, true), true).hash,
                own_render(&dgc_page(cmyk, kind, true, true), true).hash,
                "{name}: режим gs"
            );
            assert_eq!((own.differs, own.standard), (0, false), "{name}: счёт");
            if matches!(kind, Dg::Icc | Dg::Cal | Dg::Sep | Dg::Dn4) {
                assert_ne!(own.hash, none, "{name}: замены нет");
            }
            let want: Vec<String> = if noted(kind) {
                vec![ifpdf_render::default_applied_text(key).into()]
            } else {
                Vec::new()
            };
            assert_eq!(own.applied, want, "{name}: заметка");
        }
        // JPX: `colr` 12 заменяется, `colr` 17 — нет (шаг 0, `jpx_*`).
        let jpx: &[Dg] = if cmyk {
            &[Dg::Icc, Dg::Out, Dg::Dn4]
        } else {
            &[Dg::Icc, Dg::Sep]
        };
        let plain = process_hash(&own_render(&dgc_jpx(cmyk, Dg::None, false), false).plates);
        for &kind in jpx {
            let own = own_render(&dgc_jpx(cmyk, kind, false), false);
            // Краски `/DefaultGray` Separation регистрируются при входе (пустая пластина) —
            // у серого сравниваются процессные.
            let (got, want) = if cmyk {
                (own.hash, own_render(&dgc_jpx(cmyk, kind, true), false).hash)
            } else {
                (process_hash(&own.plates), plain.clone())
            };
            assert_eq!(got, want, "JPX {kind:?} cmyk={cmyk}");
            let note = cmyk && kind == Dg::Icc;
            assert_eq!(
                own.applied.len(),
                usize::from(note),
                "JPX {kind:?}: заметка"
            );
        }
    }
}

#[test]
fn default_applied_once_per_page_and_key() {
    // Заметка `render.default_applied` — раз на страницу и ключ (бриф S1-49, посадка 2):
    // `/Default*` ICCBased страницы и свой ICCBased формы — два разных пространства одного
    // ключа на одной странице, заметка одна; оба режима.
    for cmyk in [false, true] {
        let key = if cmyk {
            ifpdf_content::DefaultKey::Cmyk
        } else {
            ifpdf_content::DefaultKey::Gray
        };
        let pdf = dgc_form(cmyk, true, Some(true), false);
        for gs_mode in [false, true] {
            assert_eq!(
                own_render(&pdf, gs_mode).applied,
                [ifpdf_render::default_applied_text(key)],
                "cmyk={cmyk}, режим gs {gs_mode}"
            );
        }
    }
}

/// Группа страницы `/CS Device*`, `/Default*` ICCBased не выходного у страницы (`page`);
/// на странице — только `1 0 0 rg` с `ca` 0,5: Device-пространство ключа не выбирается,
/// замена — только у `/CS` группы (ревью диффа посадки 2, Ж1; сцена `s149r2_grp_note`).
fn dgc_group_rgb(cmyk: bool, page: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let (key, dev) = dg_key(cmyk);
    let pres = if page {
        let v = dg_value(&mut d, cmyk, Dg::Icc).unwrap_or_default();
        format!("/ColorSpace << /{key} {v} >>")
    } else {
        String::new()
    };
    d.finish(
        b"q /T gs 1 0 0 rg 0 40 20 20 re f Q",
        &format!("{pres} /ExtGState << /T << /ca 0.5 >> >>"),
        (200, 100),
        &format!("/Group << /S /Transparency /CS {dev} >>"),
        "",
    )
}

#[test]
fn default_applied_on_group_space() {
    // Замена `/CS` группы — применение `/Default*` (ISO 32000-2, табл. 145, `CS`; ревью
    // диффа посадки 2, Ж1): заметка `render.default_applied` раз на ключ, оба режима — у
    // группы страницы (`/Default*` страницы) и у группы формы (`/Default*` вызывающего,
    // шаг 0 посадки 2). Свой `/Default*` формы её `/CS` не заменяет — заметки нет.
    for cmyk in [false, true] {
        let key = if cmyk {
            ifpdf_content::DefaultKey::Cmyk
        } else {
            ifpdf_content::DefaultKey::Gray
        };
        let note = [ifpdf_render::default_applied_text(key)];
        let page = dgc_group_rgb(cmyk, true);
        for gs_mode in [false, true] {
            assert_eq!(
                own_render(&page, gs_mode).applied,
                note,
                "cmyk={cmyk}, режим gs {gs_mode}: группа страницы"
            );
            assert_eq!(
                own_render(&dgc_group(cmyk, true, true, false), gs_mode).applied,
                note,
                "cmyk={cmyk}, режим gs {gs_mode}: группа формы"
            );
            assert!(
                own_render(&dgc_group(cmyk, true, false, true), gs_mode)
                    .applied
                    .is_empty(),
                "cmyk={cmyk}, режим gs {gs_mode}: свой /Default* формы"
            );
        }
        // Замена видна: смешение `ca` 0,5 в профиле `/Default*` (шаг 0, сцены `grp_page_*`).
        assert_ne!(
            own_render(&page, false).hash,
            own_render(&dgc_group_rgb(cmyk, false), false).hash,
            "cmyk={cmyk}: замены /CS нет"
        );
    }
}

/// Плашка SpotB с запасным DeviceCMYK, `1 sc` в (0…20, 40…60), при `/DefaultCMYK`
/// страницы вида `page`: на странице или (`form`) в форме со своими `/Resources` без
/// `/Default*` (сцены `s149r2_note_spot`, `s149r2_note_spot_form`, `s149p2f_spotdn_form`).
fn dgc_spot(page: Dg, form: bool) -> Vec<u8> {
    let mut d = Doc::default();
    let dflt = dg_value(&mut d, true, page)
        .map(|v| format!("/DefaultCMYK {v}"))
        .unwrap_or_default();
    let spot = "[/Separation /SpotB /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 0.5 0.75 0] /N 1 >>]";
    let paint = b"/S cs 1 sc 0 40 20 20 re f";
    if form {
        let fx = d.add(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Resources << /ColorSpace \
                 << /S {spot} >> >>"
            ),
            paint,
        ));
        d.finish(
            b"/F Do",
            &format!("/ColorSpace << {dflt} >> /XObject << /F {fx} 0 R >>"),
            (200, 100),
            "",
            "",
        )
    } else {
        d.finish(
            paint,
            &format!("/ColorSpace << {dflt} /S {spot} >>"),
            (200, 100),
            "",
            "",
        )
    }
}

#[test]
fn spot_alternate_not_selected() {
    // Запасное плашки заменяется, только если выбрано (ISO 32000-2 §8.6.5.6); краска есть —
    // не выбрано (ревью диффа посадки 2, М1): при `/DefaultCMYK` PSO плашка — как без него,
    // заметки нет, счёта и записи нет — и на странице, и в форме со своими `/Resources` без
    // `/Default*` (цепочка gs дала бы PSO, но запасное и у gs не выбрано: SpotB 255).
    for form in [false, true] {
        let none = own_render(&dgc_spot(Dg::None, form), false);
        let pso = own_render(&dgc_spot(Dg::Icc, form), false);
        assert_eq!(pso.hash, none.hash, "form={form}: ≠ без /DefaultCMYK");
        assert_eq!(px(&pso.plates, b"SpotB", 10, 50), 255, "form={form}: SpotB");
        assert!(pso.applied.is_empty(), "form={form}: заметка");
        assert_eq!((pso.differs, pso.standard), (0, false), "form={form}: счёт");
    }
    // Счёт остаётся, где gs видно иной: `/DefaultCMYK` DeviceN страницы по цепочке gs в
    // форме — gs отказывает `cs` с жалобой «error executing PDF token», плашки нет (замер
    // `s149p2f_spotdn_form_dn`: A — 0, без `/DefaultCMYK` — SpotB 255); по стандарту
    // замены нет — SpotB 255, «по стандарту».
    let dn = own_render(&dgc_spot(Dg::Dn4, true), false);
    assert_eq!(px(&dn.plates, b"SpotB", 10, 50), 255, "DeviceN: SpotB");
    assert!(
        dn.differs > 0 && dn.standard,
        "DeviceN: счёт {}",
        dn.differs
    );
}

#[test]
fn gs_mode_of_mask_cases() {
    // Шесть случаев `GS_MODE_ILYA` в режиме gs (ревью диффа посадки 2, М7): итог закреплён.
    // ICCBased вызывающего в группе маски цепочка gs подставляет, но яркость маски у движка —
    // без управления цветом (решение 2026-12-01), и подстановка её не меняет: режим gs =
    // обычному режиму побайтно (у gs иначе: K55, C49 M49 Y52 K57 — строка очереди Н9),
    // счёта и записи нет. Separation и DeviceN вызывающего в группе маски — неготово «Илья»
    // с видом `default_space` (как `dr-smask-nores`; бриф, случай 4).
    let masks = dgc_masks();
    for name in GS_MODE_ILYA {
        let Some((_, pdf, _)) = masks.iter().find(|(n, ..)| n == name) else {
            panic!("{name}: нет случая");
        };
        if name.ends_with("-page") {
            let key = if name.contains("-k-") {
                "DefaultCMYK"
            } else {
                "DefaultGray"
            };
            let doc = common::open(pdf);
            let page = doc.page(1).expect("страница").expect("страница читается");
            let mut options = common::gs_options(72);
            options.profiles = common::Set::Gsref.render();
            common::gs_rules(&mut options, true);
            let kind = format!("default_space (/{key} Separation or DeviceN of the calling stream");
            match ifpdf_render::render(&doc, &page, &options) {
                Err(ifpdf_render::Error::NotReady(missing)) => assert!(
                    missing
                        .iter()
                        .any(|m| m.task == ILYA && m.kinds.iter().any(|k| k.starts_with(&kind))),
                    "{name}: {missing:?}"
                ),
                other => panic!("{name}: не «Илья»: {:?}", other.map(|r| r.spent)),
            }
        } else {
            let standard = own_render(pdf, false);
            let gs = own_render(pdf, true);
            assert_eq!(gs.hash, standard.hash, "{name}: режим gs ≠ обычному");
            assert!(standard.differs > 0 && standard.standard, "{name}: обычный");
            assert_eq!((gs.differs, gs.standard), (0, false), "{name}: режим gs");
        }
    }
}

#[test]
fn gray_cmyk_overprint_equals_twin_and_rule() {
    // Под наложением замена — как явное пространство (решение координатора п. 2, 3):
    // движок = двойнику; числа пластин — по правилу: ICCBased не выходного и Gray красят
    // все четыре процессных (как без наложения), выходной при OPM 1 — нулевые не трогает,
    // DeviceN и Separation — свои краски; плашка фона SpotB — всегда фон.
    let (ax, bx, y) = (10, 50, 50);
    for (cmyk, kinds) in [
        (false, &[Dg::None, Dg::Icc, Dg::Sep][..]),
        (true, &[Dg::None, Dg::Icc, Dg::Out, Dg::Dn4][..]),
    ] {
        for &kind in kinds {
            for opm in [0u8, 1] {
                let name = format!("{kind:?} cmyk={cmyk} OPM {opm}");
                let own = own_render(&dgc_op(cmyk, kind, opm, false, true), false);
                let twin = own_render(&dgc_op(cmyk, kind, opm, true, true), false);
                assert_eq!(own.hash, twin.hash, "{name}: ≠ двойнику");
                let plain = own_render(&dgc_op(cmyk, kind, opm, false, false), false).plates;
                let p = &own.plates;
                let bg = |n: &[u8]| px(p, n, 90, y);
                for x in [ax, bx] {
                    assert_eq!(px(p, b"SpotB", x, y), bg(b"SpotB"), "{name}: плашка фона");
                    let inks: Vec<&[u8]> = match kind {
                        Dg::Dn4 => vec![b"PA", b"PB", b"PC", b"PD"],
                        Dg::Sep => vec![b"SpotA"],
                        _ => PROCESS.to_vec(),
                    };
                    let kept_zero = cmyk && opm == 1 && matches!(kind, Dg::None | Dg::Out);
                    for ink in inks {
                        let painted = px(&plain, ink, x, y);
                        let want = if kept_zero && painted == 0 {
                            bg(ink)
                        } else {
                            painted
                        };
                        assert_eq!(
                            px(p, ink, x, y),
                            want,
                            "{name}: {} в x {x}",
                            String::from_utf8_lossy(ink)
                        );
                    }
                    if matches!(kind, Dg::Sep) {
                        for ink in PROCESS {
                            assert_eq!(px(p, ink, x, y), bg(ink), "{name}: процессные не тронуты");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn gray_cmyk_by_standard_counts() {
    // Форма со своими `/Resources` без `/Default*`: по стандарту замены нет — квадрат D
    // (60…80) — DeviceGray 0 → K 255 (или DeviceCMYK K 1 → K 255), счёт > 0, запись.
    for cmyk in [false, true] {
        let own = own_render(&dgc_form(cmyk, true, Some(false), false), false);
        assert!(own.differs > 0 && own.standard, "cmyk={cmyk}: счёт");
        for (x, y) in [(62, 42), (77, 42), (62, 57), (77, 57)] {
            let at = |n: &[u8]| px(&own.plates, n, x, 99 - y);
            assert_eq!(
                [at(b"Cyan"), at(b"Magenta"), at(b"Yellow"), at(b"Black")],
                [0, 0, 0, 255],
                "cmyk={cmyk}: D в ({x}, {y})"
            );
        }
        let gs = own_render(&dgc_form(cmyk, true, Some(false), false), true);
        assert_eq!((gs.differs, gs.standard), (0, false), "режим gs: счёт");
    }
    // Группа мягкой маски: замены нет — под маской K 127 во всех четырёх случаях §8.3.
    for (label, pdf) in dgc_masks().into_iter().map(|(n, p, _)| (n, p)) {
        if !label.starts_with("dgc-mask-g-") || label.contains("sep") {
            continue;
        }
        let own = own_render(&pdf, false);
        for (x, y) in [(30, 30), (70, 30), (30, 70), (70, 70)] {
            assert_eq!(px(&own.plates, b"Black", x, y), 127, "{label}: ({x}, {y})");
        }
        assert_eq!(
            own.differs > 0,
            !label.ends_with("-def"),
            "{label}: счёт {}",
            own.differs
        );
    }
    let nodef = dgc_mask(
        &mut Doc::default(),
        false,
        None,
        None,
        "0.5 g",
        "0 0 0 1 k",
        "",
    );
    assert_eq!(px(&own_render(&nodef, false).plates, b"Black", 50, 50), 127);
}

// ---------------------------------------------------------------- сборка

/// Группа мягкой маски с CMYK внутри (`dr-mgroup*`), `psdcmyk16`: узлы профиля CMYK маски —
/// без поправок (S1-70: Δ маски убраны, бриф Р8); сверка с gs — |Δ| ≤ 2 по пластине
/// (замер S1-70, `docs/tasks/S1-70/measurements.md`), в файле — свой хеш.
const MASK_CMYK_16: u16 = 2;

/// Families on `tiffsep` at 72 and 300 dpi, `psdcmyk16` only for the first case of the family
/// at 72 dpi (S1-81-P6, audit A rule).
const TIFFSEP_FAMILIES: [&str; 5] = ["wa", "x", "w", "mm", "d1"];

/// Families at 72 dpi only, except the cases with an image or a shading ([`samples`]) — also
/// at 300 dpi (S1-81-P6, audit A rule).
const LOW_FAMILIES: [&str; 2] = ["dr", "dgc"];

/// Family of a case: its name up to the first `-` (`dr-page-rg` — dr).
fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// The file draws an image (`/Subtype /Image`, inline `BI`) or a shading (`/ShadingType`).
fn samples(pdf: &[u8]) -> bool {
    [&b"/Subtype /Image"[..], b"/ShadingType", b" BI "]
        .iter()
        .any(|m| pdf.windows(m.len()).any(|w| w == *m))
}

/// Все случаи при 72 dpi и те же при 300 dpi (A3), by the axis rules of [`TIFFSEP_FAMILIES`]
/// and [`LOW_FAMILIES`].
fn all() -> Vec<Case> {
    let mut base: Vec<Case> = Vec::new();
    base.extend(winansi());
    base.extend(d1());
    base.extend(mmtype1());
    base.extend(widgets());
    base.extend(xref());
    base.extend(default_rgb());
    base.extend(default_gray_cmyk());
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for mut c in base {
        let fam = family(&c.name).to_string();
        let tiffsep_only = TIFFSEP_FAMILIES.contains(&fam.as_str());
        let first = seen.insert(fam.clone());
        if tiffsep_only && !first {
            c.psd_job = false;
        }
        if LOW_FAMILIES.contains(&fam.as_str()) && !samples(&c.pdf) {
            out.push(c);
            continue;
        }
        let mut hi = case(format!("{}@300", c.name), c.pdf.clone()).at_dpi(300);
        hi.psd_job = !tiffsep_only;
        hi.expect = c.expect;
        hi.psd = c.psd;
        hi.codes = c.codes.clone();
        hi.complaint = c.complaint;
        hi.twin = c.twin.clone();
        // Объявленная запись S1-34 — только при 72 dpi (обводка); у `dgc-*` — при обоих.
        if c.name.starts_with("dgc-") {
            hi.counted = c.counted;
        }
        out.push(c);
        out.push(hi);
    }
    out
}

#[test]
fn hashes() {
    harness::hashes(&all(), FILE, TITLE, HINT);
}

#[test]
fn with_gs() {
    harness::with_gs(&all(), FILE, TITLE, HINT);
    // После стенда, в том же тесте: gs — одним процессом разом.
    gs_mode_is_gs();
}

/// Случаи `/DefaultRGB` «по стандарту»: gs берёт другое пространство. Кроме
/// `dr-smask-own-none`: режим gs берёт там DeviceN страницы в группе мягкой маски —
/// неготово «Илья» (`dr-smask-nores`, замер Ш0.9).
fn gs_differs_cases() -> Vec<Case> {
    all()
        .into_iter()
        .filter(|c| {
            (c.name.starts_with("dr-") || c.name.starts_with("dgc-"))
                && !c.name.starts_with("dr-smask-own-none")
                && !GS_MODE_ILYA.iter().any(|n| c.name.starts_with(n))
                && matches!(c.expect, Expect::StandardAs(_))
        })
        .collect()
}

/// Свой рендер случая в режиме gs (`Options::gs_mode`, профили рецепта): хеш пластин,
/// счёт расхождения и `pdf.by_standard`.
fn own_gs_mode(c: &Case) -> (String, u64, usize) {
    let doc = common::open(&c.pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = common::gs_options(c.dpi);
    options.profiles = common::Set::Gsref.render();
    common::gs_rules(&mut options, true);
    let r = ifpdf_render::render(&doc, &page, &options).expect("рендер в режиме gs");
    let standard = r
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.by_standard")
        .count();
    (
        common::plates_hash(&common::to_gsref(&r.plates)),
        r.spent.default_gs_differs,
        standard,
    )
}

/// Режим gs = gs (бриф A3, `/DefaultRGB`): у случаев «по стандарту» свой рендер в режиме
/// gs равен эталону gs `tiffsep` (72 и 300 dpi), без счёта и без `pdf.by_standard`.
fn gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cases = gs_differs_cases();
    assert!(!cases.is_empty(), "нет случаев «по стандарту» /DefaultRGB");
    let cache = common::cache();
    let dir = common::Temp::new("s134-gs-mode");
    let mut errors = Vec::new();
    for c in &cases {
        let input = common::input(&dir.0, &c.name, &c.pdf);
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, c.dpi);
        recipe.profiles = Some(common::Set::Gsref.recipe());
        let reference = match gsref::reference_full(&cache, &input, 1, &recipe) {
            Ok((reference, _)) => reference,
            Err(e) => {
                errors.push(format!("{}: нет эталона gs: {e:?}", c.name));
                continue;
            }
        };
        let gs = common::plates_hash(&reference);
        let (own, differs, standard) = own_gs_mode(c);
        if own != gs || differs != 0 || standard != 0 {
            errors.push(format!(
                "{} @{}: режим gs {own} ≠ gs {gs} или счёт {differs}, pdf.by_standard {standard}",
                c.name, c.dpi
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "режим gs /DefaultRGB: {} из {} не так:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
    eprintln!(
        "режим gs /DefaultRGB = gs: {} из {}",
        cases.len(),
        cases.len()
    );
}
