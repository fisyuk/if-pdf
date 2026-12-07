//! Общее тестов CLI: одна функция вызова бинарника и синтетика PDF.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ifpdf_cos::Entry as XrefEntry;
use ifpdf_model::{Body, Bytes, Document, Limits, ObjId};

/// Путь бинарника: `CARGO_BIN_EXE_*` — только здесь.
pub fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ifpdf"))
}

/// Запуск программы без окружения gs (бриф, «Общие проверки»).
pub fn call(program: &Path, args: &[&str], cwd: &Path) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env_remove("GS_OPTIONS")
        .env_remove("GS_DEVICE")
        .output()
        .expect("запуск бинарника")
}

/// Пустая папка теста под `CARGO_TARGET_TMPDIR`.
pub fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("s147")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("папка теста");
    d
}

/// PDF 1.7 без сжатия, страницы 72 × 36 pt: по потоку содержимого на страницу.
pub fn pdf(contents: &[&str]) -> Vec<u8> {
    let mut objs: Vec<String> = vec![String::new(); 3 + 2 * contents.len()];
    let mut kids = Vec::new();
    for (i, c) in contents.iter().enumerate() {
        let (cn, pn) = (3 + 2 * i, 4 + 2 * i);
        objs[cn] = format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len());
        objs[pn] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {cn} 0 R /Resources << >> >>"
        );
        kids.push(format!("{pn} 0 R"));
    }
    objs[1] = "<< /Type /Catalog /Pages 2 0 R >>".into();
    objs[2] = format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        kids.len()
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate().skip(1) {
        offs.push(out.len());
        out.extend_from_slice(format!("{i} 0 obj\n{o}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len()).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len()
        )
        .as_bytes(),
    );
    out
}

/// Поток: словарь с `extra` и `/Length`.
pub fn stream(extra: &str, data: &str) -> String {
    format!(
        "<< {extra} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// PDF из тел объектов: `objs[0]` — объект 1 (каталог), дальше по порядку.
pub fn raw_pdf(objs: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Одна страница 72 × 36 pt: содержимое, ресурсы, прочее словаря страницы, прочее
/// каталога и объекты с номера 5.
pub fn page_pdf(
    content: &str,
    resources: &str,
    page: &str,
    catalog: &str,
    extra: &[String],
) -> Vec<u8> {
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << {resources} >> {page} >>"
        ),
        stream("", content),
    ];
    objs.extend_from_slice(extra);
    raw_pdf(&objs)
}

/// Аннотация `/Square` (или иной `subtype`) с `/F` (`None` — без ключа) и видом.
pub fn annot_pdf(flags: Option<u32>, subtype: &str, ap: bool) -> Vec<u8> {
    let f = flags.map(|f| format!("/F {f}")).unwrap_or_default();
    let ap_key = if ap { "/AP << /N 6 0 R >>" } else { "" };
    page_pdf(
        "",
        "",
        "/Annots [5 0 R]",
        "",
        &[
            format!("<< /Type /Annot /Subtype /{subtype} /Rect [10 10 30 30] {f} {ap_key} >>"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
                "0 0 0 1 k 0 0 20 20 re f",
            ),
        ],
    )
}

/// Синтетика шага 0 (`method/s147_gs_cli.py`, `synth`): файлы в `d`.
pub fn synth(d: &Path) {
    let rect = |c: &str| format!("{c} 10 10 30 10 re f");
    let mut broken = pdf(&[&rect("1 0 0 0 k")]);
    // Смещения xref сдвинуты на 7 (brokenxref.pdf шага 0).
    let text = String::from_utf8(broken.clone()).expect("ASCII");
    let at = text.find("xref\n").expect("xref") + "xref\n0 6\n0000000000 65535 f \n".len();
    let mut fixed = text[..at].to_owned();
    for line in text[at..].lines() {
        match line.strip_suffix(" 00000 n ") {
            Some(off) => fixed.push_str(&format!(
                "{:010} 00000 n \n",
                off.parse::<usize>().expect("смещение") + 7
            )),
            None => {
                fixed.push_str(line);
                fixed.push('\n');
            }
        }
    }
    broken = fixed.into_bytes();
    let files: [(&str, Vec<u8>); 7] = [
        ("one.pdf", pdf(&[&rect("1 0 0 0 k")])),
        ("two.pdf", pdf(&[&rect("1 0 0 0 k"), &rect("0 1 0 0 k")])),
        (
            "three.pdf",
            pdf(&[
                "1 0 0 0 k 0 0 72 36 re f",
                "0 1 0 0 k 0 0 72 36 re f",
                "0 0 1 0 k 0 0 72 36 re f",
            ]),
        ),
        ("bad.pdf", b"%PDF-1.4\nmusor\n".to_vec()),
        ("brokenxref.pdf", broken),
        ("sp.ps", b" ".to_vec()),
        // Не профиль ICC (табл. G посадки П1).
        ("junk.icc", b"junk".to_vec()),
    ];
    for (name, bytes) in files {
        std::fs::write(d.join(name), bytes).expect("синтетика");
    }
}

/// `pdfwrite`, путь (А): три страницы 72 × 36 pt с метками `%<prefix>page-N` в
/// несжатом содержимом; оглавление o1→1, o2→2 (`/GoTo`), o3→3; дерево `/Names /Dests`
/// n1–n3; `/Dests` d1 (массив), d3 (словарь с `/D`); на стр. 2 ссылки: `/Dest [1]`,
/// `/GoTo [3]`, `/Dest (n3)`, `/Dest /d1`, `/Dest [2]` (`nav.pdf` замера П2, шаг 0).
/// Номера: страницы 3–5, содержимое 6–8, оглавление 9–12, деревья 13–14, ссылки 15–19.
pub fn nav_pdf(prefix: &str) -> Vec<u8> {
    raw_pdf(&nav_objs(prefix))
}

/// Объекты `nav_pdf` по порядку номеров (объект `n` — элемент `n - 1`).
pub fn nav_objs(prefix: &str) -> Vec<String> {
    let link = |x: u32, action: &str| {
        format!(
            "<< /Type /Annot /Subtype /Link /Rect [{x} 0 {} 10] /Border [0 0 0] {action} >>",
            x + 10
        )
    };
    let page = |content: u32, annots: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {content} 0 R \
             /Resources << >> {annots} >>"
        )
    };
    vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 9 0 R /Names << /Dests 13 0 R >> \
         /Dests 14 0 R >>"
            .to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_owned(),
        page(6, ""),
        page(7, "/Annots [15 0 R 16 0 R 17 0 R 18 0 R 19 0 R]"),
        page(8, ""),
        stream("", &format!("%{prefix}page-1\n1 0 0 0 k 0 0 72 36 re f")),
        stream("", &format!("%{prefix}page-2\n0 1 0 0 k 0 0 72 36 re f")),
        stream("", &format!("%{prefix}page-3\n0 0 1 0 k 0 0 72 36 re f")),
        "<< /Type /Outlines /First 10 0 R /Last 12 0 R /Count 3 >>".to_owned(),
        "<< /Title (o1) /Parent 9 0 R /Next 11 0 R /Dest [3 0 R /Fit] >>".to_owned(),
        "<< /Title (o2) /Parent 9 0 R /Prev 10 0 R /Next 12 0 R /A << /S /GoTo /D [4 0 R /Fit] >> >>"
            .to_owned(),
        "<< /Title (o3) /Parent 9 0 R /Prev 11 0 R /Dest [5 0 R /Fit] >>".to_owned(),
        "<< /Names [(n1) [3 0 R /Fit] (n2) [4 0 R /Fit] (n3) [5 0 R /Fit]] >>".to_owned(),
        "<< /d1 [3 0 R /Fit] /d3 << /D [5 0 R /Fit] >> >>".to_owned(),
        link(0, "/Dest [3 0 R /Fit]"),
        link(10, "/A << /S /GoTo /D [5 0 R /Fit] >>"),
        link(20, "/Dest (n3)"),
        link(30, "/Dest /d1"),
        link(40, "/Dest [4 0 R /Fit]"),
    ]
}

/// Одна страница с боксами: `media` и прочее словаря страницы `more`; полоса содержимого
/// −20…220 по ширине выходит за MediaBox (`boxes.pdf` замера П2, шаг 0).
pub fn boxes_pdf(media: &str, more: &str) -> Vec<u8> {
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] {more} /Contents 4 0 R /Resources << >> >>"
        ),
        stream(
            "",
            "0 0 0 1 k -20 95 240 10 re f 1 0 0 0 k 20 20 160 160 re S 0 1 0 0 k 40 40 30 30 re f",
        ),
    ])
}

/// Страницы разного размера по порядку (порядок страниц выхода виден по размерам):
/// `sizes[i]` — ширина и высота страницы `i + 1`, метка `%size-N`.
pub fn sizes_pdf(sizes: &[(u32, u32)]) -> Vec<u8> {
    let n = sizes.len();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {n} >>",
            (0..n)
                .map(|i| format!("{} 0 R", 3 + i))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ];
    for (i, (w, h)) in sizes.iter().enumerate() {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R /Resources << >> >>",
            3 + n + i
        ));
    }
    for (i, (w, h)) in sizes.iter().enumerate() {
        objs.push(stream(
            "",
            &format!("%size-{}\n0 0 0 1 k 0 0 {} {} re f", i + 1, w / 2, h / 2),
        ));
    }
    raw_pdf(&objs)
}

/// Документ из байтов с пределами по умолчанию.
pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("PDF открывается")
}

/// Байты значений по номерам (`File::raw_value`), у потоков — и данные.
pub fn raws(bytes: &[u8]) -> std::collections::BTreeMap<u32, Vec<u8>> {
    let doc = open(bytes);
    let file = doc.store().file().expect("файл");
    let mut out = std::collections::BTreeMap::new();
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            XrefEntry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            XrefEntry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let mut raw = file
            .raw_value(id)
            .expect("сырые байты")
            .map(|r| r.to_vec())
            .unwrap_or_default();
        if let Some(parsed) = doc.get(id).expect("объект")
            && let Body::Stream(s) = &parsed.body
        {
            raw.extend_from_slice(s.data.as_ref());
        }
        out.insert(number, raw);
    }
    out
}

/// Нетронутые объекты — байт в байт с прежними номерами (принцип 1; проверка S1-25):
/// объект выхода с номером входа равен ему, кроме узлов дерева и страниц и номеров
/// `changed`. Итог — число равных.
pub fn untouched(input: &[u8], output: &[u8], changed: &[u32]) -> usize {
    let (a, b) = (raws(input), raws(output));
    let doc = open(output);
    let mut same = 0;
    for (number, raw) in &b {
        let Some(before) = a.get(number) else {
            continue;
        };
        if before == raw {
            same += 1;
            continue;
        }
        let text = String::from_utf8_lossy(raw);
        let kind = doc
            .value(ObjId::new(*number, 0))
            .ok()
            .flatten()
            .and_then(|v| v.dict().and_then(|d| d.get(b"Type")).cloned());
        let tree = matches!(&kind, Some(ifpdf_model::Object::Name(n))
            if matches!(n.as_bytes(), b"Page" | b"Pages"));
        assert!(
            tree || changed.contains(number),
            "объект {number} изменён:\n{}\n→\n{text}",
            String::from_utf8_lossy(before)
        );
    }
    same
}

/// Пластины рендера страницы.
pub fn plates(bytes: &[u8], page: usize, options: &ifpdf_render::Options) -> ifpdf_render::Plates {
    let doc = open(bytes);
    let page = doc.page(page).expect("страница").expect("читается");
    ifpdf_render::render(&doc, &page, options)
        .expect("рендер")
        .plates
}

/// Страница 72 × 36 pt с плашкой: прямоугольник CMYK и прямоугольник краски `/Orange`
/// (Separation, запасное — DeviceCMYK). Вход примеров документации (бриф S1-48 П1, Р5).
pub fn spot_pdf() -> Vec<u8> {
    page_pdf(
        "0 0 0 1 k 4 4 30 28 re f /CS0 cs 1 scn 38 4 30 28 re f",
        "/ColorSpace << /CS0 [/Separation /Orange /DeviceCMYK 5 0 R] >>",
        "",
        "",
        &["<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>".to_owned()],
    )
}

// Brief S1-78 П2б, step 4: moved from `geometry.rs`, bodies unchanged (`stream` is now
// `stream_bytes`).

pub const GS: &str = gsref::manifest::DEFAULT_GS;

/// Сверка с gs — только на macOS (кег `gsref`), как у прочих стендов.
pub fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: сверка с gs пропущена — gs только на macOS");
    }
    skip
}

/// PDF 1.7 из объектов (байты как есть), без сжатия.
pub fn raw(objs: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

pub fn stream_bytes(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< /Length {} {dict} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Выход `pamcmyk32` в stdout: ours и gs, оба с кодом 0.
pub fn pam_both(d: &Path, input: &str, args: &[&str]) -> (Vec<u8>, Vec<u8>) {
    let mut line = vec!["-q", "-sDEVICE=pamcmyk32", "-o", "-"];
    line.extend_from_slice(args);
    line.push(input);
    let ours = call(&bin(), &line, d);
    assert!(
        ours.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&ours.stderr)
    );
    let gs = call(Path::new(GS), &line, d);
    assert!(gs.status.success(), "gs {args:?}");
    (plain(&ours.stdout), plain(&gs.stdout))
}

/// PAM без строк комментария заголовка (gs пишет свою подпись).
pub fn plain(b: &[u8]) -> Vec<u8> {
    let end = b.windows(7).position(|w| w == b"ENDHDR\n").expect("ENDHDR") + 7;
    let head: String = String::from_utf8_lossy(&b[..end])
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    let mut out = head.into_bytes();
    out.extend_from_slice(&b[end..]);
    out
}

/// Значения тегов 282, 283 первого IFD TIFF: (числитель, знаменатель).
pub fn tiff_resolution(tiff: &[u8]) -> [(u32, u32); 2] {
    let little = &tiff[..2] == b"II";
    let u16_at = |i: usize| {
        let b = [tiff[i], tiff[i + 1]];
        if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |i: usize| {
        let b: [u8; 4] = tiff[i..i + 4].try_into().unwrap();
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let ifd = u32_at(4) as usize;
    let tag = |t: u16| {
        let at = (0..usize::from(u16_at(ifd)))
            .map(|k| ifd + 2 + 12 * k)
            .find(|&e| u16_at(e) == t)
            .expect("тег");
        let value = u32_at(at + 8) as usize;
        (u32_at(value), u32_at(value + 4))
    };
    [tag(282), tag(283)]
}

/// Данные ресурса PSD 1005.
pub fn psd_1005(psd: &[u8]) -> Vec<u8> {
    let be32 = |i: usize| u32::from_be_bytes(psd[i..i + 4].try_into().unwrap()) as usize;
    let mut q = 26 + 4 + be32(26) + 4;
    loop {
        let rid = u16::from_be_bytes([psd[q + 4], psd[q + 5]]);
        let name = usize::from(psd[q + 6]);
        q += 7 + name + (1 + name) % 2;
        let size = be32(q);
        if rid == 1005 {
            return psd[q + 4..q + 4 + size].to_vec();
        }
        q += 4 + size + size % 2;
    }
}

/// Страница `w × h` pt с началом MediaBox (x0, y0), ключами `extra` и содержимым `content`
/// (по умолчанию — разметка замера: K = 1 на всю страницу, метка C 6 × 6 pt в левом
/// верхнем углу).
pub fn boxed(x0: f64, y0: f64, w: f64, h: f64, extra: &str, content: Option<&str>) -> Vec<u8> {
    let marks = format!(
        "0 0 0 1 k {x0} {y0} {w} {h} re f 1 0 0 0 k {x0} {} 6 6 re f",
        y0 + h - 6.0
    );
    let content = content.unwrap_or(&marks);
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{x0} {y0} {} {}] {extra} /Resources << >> \
             /Contents 4 0 R >>",
            x0 + w,
            y0 + h
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
    ];
    raw(&objs)
}

/// The eight-slot pages of the render-key requests (`docs/tasks/S1-78-P3/method/`) and
/// "= gs" on them: 240 × 100 pt at `-r72`, slots 30 pt wide, the probe of slot i is pixel
/// (14 + 30·i, 50). Both programs name the profiles of the repository; gs takes the font
/// map of the engine (`gsref::fonts`).
pub mod slots {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::{GS, bin, call, dir, raw, stream_bytes, without_gs};

    pub struct Case {
        pub name: &'static str,
        pub resources: &'static str,
        pub content: &'static str,
        /// Objects 5, 6, …: bodies as in the request.
        pub extra: &'static [&'static str],
    }

    /// Case `kinds` of `p3_filter`.
    pub const KINDS: Case = Case {
        name: "kinds",
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [94 0 114 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.1 0.9 0.2] /C1 [0.1 0.9 0.2] /N 1 >> /Extend [true true] >> >>",
        content: "0.1 0.9 0.2 rg\n0.1 0.9 0.2 RG\nBT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET\n34 15 20 70 re f\nq 20 0 0 70 64 15 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q\nq 94 15 20 70 re W n /Sh0 sh Q\nq 20 0 0 70 124 15 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q\n20 w 164 15 m 164 85 l S\nBT /F3 20 Tf 1 0 0 3.5 184 15 Tm (a) Tj ET",
        extra: &["<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream"],
    };

    pub const MAX: u64 = 1 << 24;
    pub const WIDTH: usize = 240;
    /// The folder of the measurement requests of S1-78-P3.
    pub const METHOD: &str = "docs/tasks/S1-78-P3/method";

    /// A measurement request of `METHOD`: the pages gs was measured on and the keys of its
    /// variants, so a test runs both programs on what the tables of `measurements.md` hold.
    pub struct Request(serde_json::Value);

    impl Request {
        pub fn load(name: &str) -> Request {
            let path = repo(&format!("{METHOD}/{name}.json"));
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
            Request(serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}")))
        }

        /// A case by its name; its strings live to the end of the test program.
        pub fn case(&self, name: &str) -> Case {
            let keep =
                |text: &str| -> &'static str { Box::leak(text.to_string().into_boxed_str()) };
            let case = self.0["cases"]
                .as_array()
                .and_then(|cases| cases.iter().find(|case| case["name"] == name))
                .unwrap_or_else(|| panic!("no case {name}"));
            assert_eq!(case["media"], serde_json::json!([0, 0, 240, 100]), "{name}");
            let text = |field: &str| keep(case[field].as_str().unwrap_or(""));
            let extra: Vec<&'static str> = case["extra"]
                .as_array()
                .map(|bodies| {
                    bodies
                        .iter()
                        .map(|body| keep(body.as_str().expect("object body")))
                        .collect()
                })
                .unwrap_or_default();
            Case {
                name: text("name"),
                resources: text("resources"),
                content: text("content"),
                extra: Box::leak(extra.into_boxed_slice()),
            }
        }

        /// The keys the variant adds to the variant `base` of the request; the path of a
        /// profile is made absolute, the read permits of gs are left to `run`.
        pub fn keys(&self, variant: &str, base: &str) -> Vec<String> {
            let of = |name: &str| -> Vec<String> {
                self.0["variants"][name]["keys"]
                    .as_array()
                    .unwrap_or_else(|| panic!("no variant {name}"))
                    .iter()
                    .map(|key| key.as_str().expect("key").to_string())
                    .collect()
            };
            let base = of(base);
            of(variant)
                .into_iter()
                .filter(|key| !base.contains(key) && !key.starts_with("--permit-file-read"))
                .map(|key| match key.split_once('=') {
                    Some((name, path)) if name.starts_with("-s") && path.contains('/') => {
                        format!("{name}={}", repo(&Self::moved(path)))
                    }
                    _ => key,
                })
                .collect()
        }

        /// A path of the request as it is now: the requests were written before S1-90
        /// moved the crate folders `crates/pdfe-<name>` to `crates/ifpdf-<name>`.
        fn moved(path: &str) -> String {
            match path.strip_prefix("crates/pdfe-") {
                Some(rest) => format!("crates/ifpdf-{rest}"),
                None => path.to_string(),
            }
        }

        /// `keys` of several variants, one key set each.
        pub fn sets(&self, variants: &[&str], base: &str) -> Vec<Vec<String>> {
            variants
                .iter()
                .map(|variant| self.keys(variant, base))
                .collect()
        }
    }

    /// `equals_gs` on key sets built at run time.
    pub fn equals_gs_on(
        test: &str,
        case: &Case,
        device: &str,
        sets: &[Vec<String>],
        kept: usize,
        skip: &[(usize, usize)],
    ) {
        let sets: Vec<Vec<&str>> = sets
            .iter()
            .map(|keys| keys.iter().map(String::as_str).collect())
            .collect();
        let sets: Vec<&[&str]> = sets.iter().map(Vec::as_slice).collect();
        equals_gs(test, case, device, &sets, kept, skip);
    }

    pub fn case_pdf(case: &Case) -> Vec<u8> {
        let mut objs = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 100] /Resources << {} >> /Contents \
                 4 0 R >>",
                case.resources
            )
            .into_bytes(),
            stream_bytes("", case.content.as_bytes()),
        ];
        objs.extend(case.extra.iter().map(|body| body.as_bytes().to_vec()));
        raw(&objs)
    }

    /// Whether the closed directory `path` starts with (`docs/tasks/` or `docs/research/`) is
    /// absent, as in the public tree; if so, prints the skip line.
    pub fn closed_absent(path: &str) -> bool {
        let dir: String = path.split_inclusive('/').take(2).collect();
        let absent = !Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(dir)
            .is_dir();
        if absent {
            eprintln!("skipped: {path} is not in this tree");
        }
        absent
    }

    pub fn repo(path: &str) -> String {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
            .canonicalize()
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .display()
            .to_string()
    }

    /// The profiles of the repository, for both programs: gs never reads its own defaults.
    pub fn profile_keys() -> Vec<String> {
        let dir = "crates/ifpdf-color/profiles";
        vec![
            format!(
                "-sDefaultGrayProfile={}",
                repo(&format!("{dir}/sGrey-v4.icc"))
            ),
            format!("-sDefaultRGBProfile={}", repo(&format!("{dir}/sRGB.icc"))),
            format!(
                "-sDefaultCMYKProfile={}",
                repo(&format!("{dir}/ISOcoated_v2_bas.ICC"))
            ),
            format!(
                "-sOutputICCProfile={}",
                repo(&format!("{dir}/ISOcoated_v2_bas.ICC"))
            ),
        ]
    }

    /// One run: the program writes the file `out` (and the plates of `tiffsep`) into `d`.
    pub fn run(d: &Path, gs: bool, device: &str, keys: &[&str], out: &str) -> std::process::Output {
        let mut args: Vec<String> = ["-q", "-dBATCH", "-dNOPAUSE", "-r72"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.push(format!("-sDEVICE={device}"));
        if device.starts_with("tiff") {
            args.push("-sCompression=none".into());
        }
        args.extend(profile_keys());
        if gs {
            let (map, _) = gsref::fonts::prepare(&d.join("gsfonts")).expect("font map");
            args.push("-dSAFER".into());
            args.push("-dNONATIVEFONTMAP".into());
            args.push(format!("-sFONTMAP={}", map.display()));
            args.push(format!(
                "--permit-file-read={}/",
                repo("crates/ifpdf-color/profiles")
            ));
            args.push(format!(
                "--permit-file-read={}/",
                d.join("gsfonts").display()
            ));
            // The profiles the colour keys of the requests name.
            for folder in ["crates/ifpdf-icc/tests/fixtures/icc", METHOD] {
                if closed_absent(folder) {
                    continue;
                }
                args.push(format!("--permit-file-read={}/", repo(folder)));
            }
        }
        args.extend(keys.iter().map(|s| s.to_string()));
        args.push("-o".into());
        args.push(out.into());
        args.push("in.pdf".into());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let program = if gs { PathBuf::from(GS) } else { bin() };
        call(&program, &args, d)
    }

    pub fn ok(d: &Path, gs: bool, device: &str, keys: &[&str], out: &str) {
        let done = run(d, gs, device, keys, &format!("{out}.tif"));
        assert!(
            done.status.success(),
            "{} {device} {keys:?}: {}",
            if gs { "gs" } else { "ours" },
            String::from_utf8_lossy(&done.stderr)
        );
    }

    /// The files of a run whose names start with `stem`: name → bytes.
    pub fn files(d: &Path, stem: &str) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for entry in std::fs::read_dir(d).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_file() && name.starts_with(stem) {
                out.insert(
                    name[stem.len()..].to_string(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
        out
    }

    /// Probe values of the eight slots, by plate: ink, 0 — none. `tiff32nc` — `C`, `M`, `Y`,
    /// `K` of the composite; `tiffsep` — every plate file, by the rest of its name.
    pub fn probes(d: &Path, device: &str, stem: &str) -> BTreeMap<String, [u8; 8]> {
        let at = |i: usize| 50 * WIDTH + 14 + 30 * i;
        let mut out = BTreeMap::new();
        for (rest, bytes) in files(d, stem) {
            if rest == ".tif" && device == "tiff32nc" {
                let (w, _, raw) = gsref::read::tiff_composite(&bytes, MAX).expect("composite");
                assert_eq!(w as usize, WIDTH);
                for (c, name) in ["C", "M", "Y", "K"].iter().enumerate() {
                    out.insert(
                        name.to_string(),
                        std::array::from_fn(|i| raw[at(i) * 4 + c]),
                    );
                }
            } else if rest != ".tif" {
                let plate = gsref::read::tiff(&bytes, MAX).expect("plate");
                assert_eq!(plate.width as usize, WIDTH);
                let gsref::Samples::U8(ink) = plate.ink else {
                    panic!("{rest}: 8 bit expected")
                };
                out.insert(rest, std::array::from_fn(|i| ink[at(i)]));
            }
        }
        assert!(!out.is_empty(), "{stem}: no plates");
        out
    }

    pub fn near(a: &BTreeMap<String, [u8; 8]>, b: &BTreeMap<String, [u8; 8]>, slot: usize) -> bool {
        a.len() == b.len()
            && a.iter().all(|(plate, values)| {
                b.get(plate)
                    .is_some_and(|other| values[slot].abs_diff(other[slot]) <= 1)
            })
    }

    /// "= gs" of one case on one device: for each key set the slots kept by the base run are
    /// within ±1 of gs. `kept` — how many slots the base run must keep; `skip` — slots left
    /// out for a set (key set index, slot): deliberate differences.
    pub fn equals_gs(
        test: &str,
        case: &Case,
        device: &str,
        sets: &[&[&str]],
        kept: usize,
        skip: &[(usize, usize)],
    ) {
        if without_gs(test) {
            return;
        }
        let d = dir(&format!("{test}_{}_{device}", case.name));
        std::fs::write(d.join("in.pdf"), case_pdf(case)).unwrap();
        ok(&d, false, device, &[], "ob");
        ok(&d, true, device, &[], "gb");
        let (ours, gs) = (probes(&d, device, "ob"), probes(&d, device, "gb"));
        let slots: Vec<usize> = (0..8).filter(|&slot| near(&ours, &gs, slot)).collect();
        eprintln!("{test} {} {device}: base slots kept {slots:?}", case.name);
        assert_eq!(
            slots.len(),
            kept,
            "{} {device}: slots kept {slots:?}",
            case.name
        );
        for (n, keys) in sets.iter().enumerate() {
            ok(&d, false, device, keys, &format!("o{n}"));
            ok(&d, true, device, keys, &format!("g{n}"));
            let ours = probes(&d, device, &format!("o{n}"));
            let gs = probes(&d, device, &format!("g{n}"));
            for &slot in &slots {
                if skip.contains(&(n, slot)) {
                    continue;
                }
                assert!(
                    near(&ours, &gs, slot),
                    "{} {device} {keys:?}, slot {slot}: ours {ours:?}, gs {gs:?}",
                    case.name
                );
            }
        }
    }
}
