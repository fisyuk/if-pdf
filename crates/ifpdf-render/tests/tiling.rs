//! A3 S1-49, посадка 3: узоры-плитки против gs (бриф S1-49, посадка 3, «Проверки A3»). Хеши —
//! `tests/tiling.tsv` (стенд `tests/r11/harness.rs`). Сцены — как замеры шага 0
//! (`docs/tasks/S1-49/method/s149_tile.py`, `measurements.md` §6, §8, «Посадка 3, шаг 0»).
//!
//! Catches: a tiling-pattern raster of the own render ≠ gs (cell, period, phase, cell colour);
//! axes: 72/300/600 dpi — the tiling period reads the scale (`src/tiling.rs`); `psdcmyk16` —
//! 16-bit samples (S1-81-P6).

mod common;
#[path = "r11/harness.rs"]
mod harness;

use harness::{Case, Expect, case};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tiling.tsv");
const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test tiling";
const TITLE: &str = "узоры-плитки S1-49";

const C: &str = "1 0 0 0 k ";
const M: &str = "0 1 0 0 k ";
const K: &str = "0 0 0 1 k ";

// ---------------------------------------------------------------- PDF

/// Страница `w` × `h` pt: объекты 4… — `extra` (ссылки `N 0 R`), содержимое — последним.
fn pdf(content: &str, res: &str, extra: &[Vec<u8>], (w, h): (u32, u32)) -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << {res} >> \
             /Contents {} 0 R >>",
            4 + extra.len()
        )
        .into_bytes(),
    ];
    objs.extend(extra.iter().cloned());
    objs.push(common::stream("", content.as_bytes()));
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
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

/// Узор-плитка.
#[derive(Clone)]
struct Pat {
    cell: String,
    tt: u8,
    paint: u8,
    bbox: String,
    step: (String, String),
    matrix: String,
    res: String,
}

fn pat(cell: &str) -> Pat {
    Pat {
        cell: cell.into(),
        tt: 1,
        paint: 1,
        bbox: "0 0 20 20".into(),
        step: ("20".into(), "20".into()),
        matrix: String::new(),
        res: String::new(),
    }
}

impl Pat {
    fn tt(mut self, tt: u8) -> Pat {
        self.tt = tt;
        self
    }
    fn bbox(mut self, bbox: &str) -> Pat {
        self.bbox = bbox.into();
        self
    }
    fn step(mut self, x: &str, y: &str) -> Pat {
        self.step = (x.into(), y.into());
        self
    }
    fn matrix(mut self, m: &str) -> Pat {
        self.matrix = format!("/Matrix [{m}]");
        self
    }
    fn res(mut self, res: &str) -> Pat {
        self.res = res.into();
        self
    }
    fn uncolored(mut self) -> Pat {
        self.paint = 2;
        self
    }
    fn object(&self) -> Vec<u8> {
        common::stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType {} /TilingType {} /BBox [{}] \
                 /XStep {} /YStep {} {} /Resources << {} >>",
                self.paint, self.tt, self.bbox, self.step.0, self.step.1, self.matrix, self.res
            ),
            self.cell.as_bytes(),
        )
    }
}

/// Заливка области `area` узором `p` (объект 4, имя `/P`) на странице 200 × 100 pt; до неё —
/// `before`.
fn tiled(p: &Pat, before: &str, area: &str) -> Vec<u8> {
    pdf(
        &format!("{before}/Pattern cs /P scn {area}"),
        "/Pattern << /P 4 0 R >>",
        &[p.object()],
        (200, 100),
    )
}

fn fill(p: &Pat) -> Vec<u8> {
    tiled(p, "", "0 0 200 100 re f")
}

// ---------------------------------------------------------------- сцены

fn at(name: &str, pdf: Vec<u8>, dpis: &[u32]) -> Vec<Case> {
    dpis.iter()
        .map(|&dpi| case(format!("{name}@{dpi}"), pdf.clone()).at_dpi(dpi))
        .collect()
}

/// Осевые сцены в пределах табл. 75 (бриф, «Проверки A3», п. 1): «совпал» побайтно.
fn axial() -> Vec<Case> {
    let mut out = Vec::new();
    let sq3 = format!("{C}0 0 3 3 re f");
    for tt in [1, 2, 3] {
        let grid = pat(&format!("{C}0 0 10 10 re f")).tt(tt);
        out.extend(at(&format!("grid_tt{tt}"), fill(&grid), &[72, 300]));
        let frac = pat(&sq3).tt(tt).bbox("0 0 10.3 10.3").step("10.3", "10.3");
        out.extend(at(&format!("frac_tt{tt}"), fill(&frac), &[72, 300, 600]));
        let fracm = frac.clone().matrix("1 0 0 1 0.37 0.61");
        out.extend(at(&format!("fracm_tt{tt}"), fill(&fracm), &[72, 300, 600]));
        let fracs = frac.clone().matrix("1.3 0 0 1.3 0 0");
        out.extend(at(&format!("fracs_tt{tt}"), fill(&fracs), &[72, 300]));
        let flip = frac.clone().matrix("-1 0 0 1 0.37 0.61");
        out.extend(at(&format!("flipx_tt{tt}"), fill(&flip), &[72, 300]));
        let flip = frac.clone().matrix("1 0 0 -1 0.37 0.61");
        out.extend(at(&format!("flipy_tt{tt}"), fill(&flip), &[72, 300]));
    }
    // Перекрытие (`BBox` 30, шаг 20) — порядок правила 4; промежутки (`BBox` 10, шаг 20, фон K).
    let ovl = pat(&format!("{C}0 0 30 30 re f {M}22 0 6 30 re f")).bbox("0 0 30 30");
    out.extend(at("ovl_tt2", fill(&ovl.clone().tt(2)), &[72, 300]));
    let gap = pat(&format!("{C}0 0 10 10 re f")).bbox("0 0 10 10");
    out.extend(at(
        "gap",
        tiled(&gap, &format!("{K}0 0 200 100 re f "), "10 10 180 80 re f"),
        &[72],
    ));
    // Шаг меньше пикселя у TT 1 и TT 2 (§6.3).
    let fine = pat(&format!("{C}0 0 0.2 0.2 re f"))
        .bbox("0 0 0.5 0.5")
        .step("0.5", "0.5");
    out.extend(at("fine_tt1", fill(&fine), &[72]));
    out.extend(at("fine_tt2", fill(&fine.tt(2)), &[72]));
    out
}

/// Обтравка, обводка, бесцветный узор, вложенный узор.
fn kinds() -> Vec<Case> {
    let mut out = Vec::new();
    let p = pat(&format!("{C}0 0 10 10 re f {M}10 10 10 10 re f"));
    out.extend(at(
        "clip",
        tiled(&p, "", "20 20 m 180 30 l 100 90 l h W n 0 0 200 100 re f"),
        &[72, 300],
    ));
    out.extend(at(
        "eo",
        tiled(&p, "", "10 10 180 80 re 50 30 100 40 re f*"),
        &[72],
    ));
    out.extend(at(
        "stroke",
        pdf(
            "/Pattern CS /P SCN 9 w 20 20 m 180 30 l 100 90 l h S",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (200, 100),
        ),
        &[72, 300],
    ));
    out.extend(at(
        "fill_stroke",
        pdf(
            "/Pattern cs /P scn 0 0 0 1 K 3 w 20 20 m 180 30 l 100 90 l h B",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (200, 100),
        ),
        &[72],
    ));
    let pt2 = pat("0 0 10 10 re f").uncolored();
    out.extend(at(
        "pt2_cmyk",
        pdf(
            "/CsP cs 0 0 0 1 /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceCMYK] >>",
            &[pt2.object()],
            (200, 100),
        ),
        &[72],
    ));
    out.extend(at(
        "pt2_sep",
        pdf(
            "/CsP cs 0.5 /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern [/Separation /SpotA \
             /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 \
             >>]] >>",
            &[pt2.object()],
            (200, 100),
        ),
        &[72],
    ));
    // Узор в ячейке узора: внешний — шаг 40, внутри — квадраты внутреннего с шагом 7.
    let inner = pat(&format!("{M}0 0 3 3 re f"))
        .bbox("0 0 7 7")
        .step("7", "7");
    let outer = pat("/Pattern cs /Q scn 0 0 30 30 re f")
        .bbox("0 0 40 40")
        .step("40", "40")
        .res("/Pattern << /Q 5 0 R >>");
    out.extend(at(
        "nested",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[outer.object(), inner.object()],
            (200, 100),
        ),
        &[72, 300],
    ));
    out.extend(text_and_stencil());
    out
}

/// Текст `Tr` 0, 2, 4, 6 и трафарет узором-плиткой (бриф S1-49, посадка 3, правило 1:
/// область — то, что закрасила бы обычная заливка).
fn text_and_stencil() -> Vec<Case> {
    let mut out = Vec::new();
    let p = pat(&format!("{C}0 0 10 10 re f {M}10 10 10 10 re f"));
    let font = "/F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    // Обводка текста — при 300 dpi: при 72 обводка 2–3 pt чёрным уже «по стандарту» у
    // обводчика (тонкие линии, `/SA`; не от узора).
    let text = |name: &str, body: &str, dpis: &[u32]| {
        at(
            name,
            pdf(
                body,
                &format!("/Pattern << /P 4 0 R >> /Font << {font} >>"),
                &[p.object()],
                (200, 100),
            ),
            dpis,
        )
    };
    out.extend(text(
        "text_tr0",
        "/Pattern cs /P scn BT /F1 70 Tf 10 20 Td (AWg) Tj ET",
        &[72, 300],
    ));
    out.extend(text(
        "text_tr2",
        "/Pattern cs /P scn 0 0 0 1 K 2 w BT 2 Tr /F1 70 Tf 10 20 Td (AWg) Tj ET",
        &[300],
    ));
    out.extend(text(
        "text_tr4",
        &format!("/Pattern cs /P scn BT 4 Tr /F1 70 Tf 10 20 Td (AWg) Tj ET {K}0 0 200 50 re f"),
        &[72],
    ));
    out.extend(text(
        "text_tr6",
        "/Pattern cs /P scn 0 0 0 1 K 3 w BT 6 Tr /F1 70 Tf 10 20 Td (AW) Tj ET \
         0 1 1 0 k 0 50 200 50 re f",
        &[300],
    ));
    // Трафарет 8 × 8 (шахматка по 1 бит) во всю страницу почти.
    let mask = common::stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
         /BitsPerComponent 1",
        &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
    );
    out.extend(at(
        "stencil",
        pdf(
            "/Pattern cs /P scn q 160 0 0 80 20 10 cm /M Do Q",
            "/Pattern << /P 4 0 R >> /XObject << /M 5 0 R >>",
            &[p.object(), mask],
            (200, 100),
        ),
        &[72, 300],
    ));
    out.extend(at(
        "stencil_inline",
        pdf(
            "/Pattern cs /P scn q 120 0 0 60 40 20 cm BI /W 4 /H 4 /IM true /BPC 1 ID P0P0 EI \
             Q",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (200, 100),
        ),
        &[72],
    ));
    out
}

/// Изображение в ячейке — по правилу накопителя паттерна (`Context::Pattern`: подгонка к
/// сетке всех сторон ортогонального изображения; замер В3 — `docs/tasks/S1-49/method/s149_img.py`,
/// `measurements.md`, «Посадка 3», шаг 5): 1 × 1 и 2 × 2, TT 1 в режиме постоянного шага с
/// масштабом и TT 2 с дробной фазой.
fn images() -> Vec<Case> {
    let mut out = Vec::new();
    let thin = common::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0],
    );
    let img = pat("q 15 0 0 15 2.3 2.7 cm /Im Do Q")
        .tt(2)
        .matrix("1 0 0 1 0.37 0.61")
        .res("/XObject << /Im 5 0 R >>");
    out.extend(at(
        "image_thin",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[img.object(), thin],
            (200, 100),
        ),
        &[72, 300],
    ));
    let image = common::stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0, 255, 128, 64],
    );
    // `BBox` 19,2 при шаге 19,3: режим постоянного шага с масштабом и при 72, и при 300 dpi
    // (|b − |s|| = 0,1 и 0,42 px).
    let img = pat("q 15 0 0 15 2 2 cm /Im Do Q")
        .bbox("0 0 19.2 19.2")
        .step("19.3", "19.3")
        .res("/XObject << /Im 5 0 R >>");
    out.extend(at(
        "image",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[img.object(), image.clone()],
            (200, 100),
        ),
        &[72, 300],
    ));
    let img = pat("q 15 0 0 15 2.3 2.7 cm /Im Do Q")
        .tt(2)
        .matrix("1 0 0 1 0.37 0.61")
        .res("/XObject << /Im 5 0 R >>");
    out.extend(at(
        "image_tt2m",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[img.object(), image],
            (200, 100),
        ),
        &[72, 300],
    ));
    out
}

/// Поворот `/Matrix` на 90° (xx = yy = 0 на устройстве: оси узора меняются местами) и
/// бесцветный узор с базой, заменённой `/DefaultGray` γ 2,2 (М3; шаг 0, п. 5,
/// `pt2_gray_default`: у gs C220 M200 Y170 K237).
fn turns() -> Vec<Case> {
    let mut out = Vec::new();
    let sq3 = format!("{C}0 0 3 3 re f");
    for tt in [1, 2] {
        let frac = pat(&sq3)
            .tt(tt)
            .bbox("0 0 10.3 10.3")
            .step("10.3", "10.3")
            .matrix("0 1 -1 0 200 0.37");
        out.extend(at(&format!("rot90_tt{tt}"), fill(&frac), &[72, 300]));
    }
    let ovl = pat(&format!("{C}0 0 30 30 re f {M}22 0 6 30 re f"))
        .bbox("0 0 30 30")
        .tt(2)
        .matrix("0 1 -1 0 200 0");
    out.extend(at("ovl_rot90", fill(&ovl), &[72]));
    let pt2 = pat("0 0 10 10 re f").uncolored();
    let grey = common::stream("/N 1", &common::g22_icc());
    out.extend(at(
        "pt2_gray_default",
        pdf(
            "/CsP cs 0 /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceGray] \
             /DefaultGray [/ICCBased 5 0 R] >>",
            &[pt2.object(), grey],
            (200, 100),
        ),
        &[72],
    ));
    out
}

/// Под компоновщиком (бриф S1-49, посадка 3, правило 2), где gs = стандарту (шаг 0, п. 4 и
/// «Где gs = стандарт»): одна неявная группа на область. Прозрачность страницы — от
/// `ca`/`CA` рисования узором или от соседнего объекта с `ca 0.5` (`side`).
fn composed() -> Vec<Case> {
    let mut out = Vec::new();
    let side = format!("q /H gs {K}150 0 50 20 re f Q ");
    let gs =
        |extra: &str| format!("/ExtGState << /S << /ca 0.5 /CA 0.5 >> /H << /ca 0.5 >> {extra}>>");
    let page = |p: &Pat, body: &str, res: &str, more: &[Vec<u8>]| {
        let mut objs = vec![p.object()];
        objs.extend(more.iter().cloned());
        pdf(
            body,
            &format!("/Pattern << /P 4 0 R >> {}", gs(res)),
            &objs,
            (200, 100),
        )
    };
    // Плитки без перекрытия, `ca 0.5`: C128 везде (`two_nov`).
    let seam = pat(&format!("{C}0 0 20 20 re f {M}5 5 10 10 re f"));
    out.extend(at(
        "cmp_nov_ca",
        page(&seam, "/S gs /Pattern cs /P scn 0 0 200 100 re f", "", &[]),
        &[72, 300],
    ));
    // Перекрытие под маской состояния: одна группа (C127 у gs во всех классах).
    let ovl = pat(&format!("{C}0 0 30 20 re f")).bbox("0 0 30 20");
    let mask = common::stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency /CS \
         /DeviceGray >>",
        b"0.5 g 0 0 200 100 re f",
    );
    out.extend(at(
        "cmp_ovl_mask",
        page(
            &ovl,
            "/Q gs /Pattern cs /P scn 0 0 200 100 re f",
            "/Q << /SMask << /S /Luminosity /G 5 0 R >> >> ",
            &[mask],
        ),
        &[72],
    ));
    // Перекрытие, `ca` 1 у заливки, прозрачность страницы от соседа: плитки по порядку.
    out.extend(at(
        "cmp_ovl_opaque",
        page(
            &ovl,
            &format!("{side}/Pattern cs /P scn 0 0 200 100 re f"),
            "",
            &[],
        ),
        &[72],
    ));
    // Multiply внутри ячейки (ресурсы узора — класс C, `ca` 1): неизолированная группа
    // видит фон (`mul_cell`: C255 M255).
    let mul =
        pat(&format!("/U gs {C}0 0 10 10 re f")).res("/ExtGState << /U << /BM /Multiply >> >>");
    out.extend(at(
        "cmp_mul_cell",
        page(
            &mul,
            &format!("{M}0 0 200 100 re f /Pattern cs /P scn 0 0 200 100 re f"),
            "",
            &[],
        ),
        &[72],
    ));
    // `ca 0.5` внутри ячейки (класс B), у заливки `ca` 1 (`ovl_cell`).
    let cell_ca = pat(&format!("/U gs {C}0 0 30 20 re f"))
        .bbox("0 0 30 20")
        .res("/ExtGState << /U << /ca 0.5 >> >>");
    out.extend(at(
        "cmp_ovl_cell_ca",
        page(&cell_ca, "/Pattern cs /P scn 0 0 200 100 re f", "", &[]),
        &[72],
    ));
    // Обводка пути узором с `CA 0.5`, плитки без перекрытия (`CA` — альфа группы).
    out.extend(at(
        "cmp_stroke_ca",
        page(
            &seam,
            "/S gs 12 w /Pattern CS /P SCN 10 50 m 190 50 l S",
            "",
            &[],
        ),
        &[300],
    ));
    // `B` с заливкой узором при `ca` = `CA` = 1 (без неявной группы §11.7.4.4).
    out.extend(at(
        "cmp_fill_stroke",
        page(
            &seam,
            &format!("{side}/Pattern cs /P scn 0 0 0 1 K 4 w 20 20 160 60 re B"),
            "",
            &[],
        ),
        &[300],
    ));
    // Бесцветный узор с `ca 0.5`, база DeviceCMYK.
    let pt2 = pat("0 0 10 10 re f").uncolored();
    out.extend(at(
        "cmp_pt2_ca",
        pdf(
            "/S gs /CsP cs 0 0 0 1 /P scn 0 0 200 100 re f",
            &format!(
                "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceCMYK] >> {}",
                gs("")
            ),
            &[pt2.object()],
            (200, 100),
        ),
        &[72],
    ));
    // Вложенный узор под `ca 0.5`.
    let inner = pat(&format!("{M}0 0 2 2 re f"))
        .bbox("0 0 4 4")
        .step("4", "4");
    let nested = pat("/Pattern cs /Q scn 0 0 10 10 re f").res("/Pattern << /Q 5 0 R >>");
    out.extend(at(
        "cmp_nested_ca",
        pdf(
            "/S gs /Pattern cs /P scn 0 0 200 100 re f",
            &format!("/Pattern << /P 4 0 R >> {}", gs("")),
            &[nested.object(), inner.object()],
            (200, 100),
        ),
        &[72],
    ));
    // Текст и трафарет узором под `ca 0.5`.
    let font = "/F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    out.extend(at(
        "cmp_text_ca",
        pdf(
            "/S gs /Pattern cs /P scn BT /F1 70 Tf 10 20 Td (AWg) Tj ET",
            &format!("/Pattern << /P 4 0 R >> /Font << {font} >> {}", gs("")),
            &[seam.object()],
            (200, 100),
        ),
        &[72, 300],
    ));
    let stencil = common::stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
         /BitsPerComponent 1",
        &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
    );
    out.extend(at(
        "cmp_stencil_ca",
        pdf(
            "/S gs /Pattern cs /P scn q 160 0 0 80 20 10 cm /M Do Q",
            &format!("/Pattern << /P 4 0 R >> /XObject << /M 5 0 R >> {}", gs("")),
            &[seam.object(), stencil],
            (200, 100),
        ),
        &[72],
    ));
    out
}

// ---------------------------------------------------------------- начало ячейки (S1-73 П1)

/// Форма 100 × 100 pt со словарём `/Resources << res >>` (`None` — без `/Resources`).
fn form(res: Option<&str>, content: &str) -> Vec<u8> {
    let res = res.map_or(String::new(), |r| format!(" /Resources << {r} >>"));
    common::stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100]{res}"),
        content.as_bytes(),
    )
}

/// Заливка формы узором `/P` во всю страницу.
const FILL: &str = "/Pattern cs /P scn 0 0 100 100 re f";

/// Сцены таблицы брифа S1-73 П1 (`docs/tasks/S1-73/method/s173_syn.py`; страница 100 × 100
/// pt, ячейка 10 × 10, шаг 10): начало ячейки — начало кадра, где узор поставлен цветом
/// (ISO 32000-2 §8.7.3.1, шаг b; Т1, Т2), цвет-узор в начале ячейки (Т6).
fn start_scenes() -> Vec<(&'static str, Vec<u8>)> {
    let cell = |c: &str| pat(c).bbox("0 0 10 10").step("10", "10").object();
    let fm = |content: &str| form(Some("/Pattern << /P 5 0 R >>"), content);
    let page = |content: &str, res: &str, extra: &[Vec<u8>]| pdf(content, res, extra, (100, 100));
    let xo = "/XObject << /Fm 4 0 R >>";
    let plain = cell("0 0 10 10 re f");
    let rgb = cell("0.2 0.6 0.3 rg 0 0 10 10 re f");
    // t6: F0 ставит P (объект 6) и зовёт Fm; Fm ставит свой P (`own`) и заливает; ячейка Fm
    // без цвета рисует унаследованным P из F0, его ячейка — от начала страницы (голубой).
    let f0 = form(
        Some("/Pattern << /P 6 0 R >> /XObject << /Fm 5 0 R >>"),
        "/Pattern cs /P scn /Fm Do",
    );
    let fm_with = |own: u32| form(Some(&format!("/Pattern << /P {own} 0 R >>")), FILL);
    let c5 = cell("0 0 5 5 re f");
    let f0_xo = "/XObject << /F0 4 0 R >>";
    vec![
        (
            "t1",
            page(&format!("{C}/Fm Do"), xo, &[fm(FILL), plain.clone()]),
        ),
        (
            "t1n",
            page(
                &format!("{C}/Fm Do"),
                &format!("{xo} /Pattern << /P 5 0 R >>"),
                &[form(None, FILL), plain.clone()],
            ),
        ),
        (
            "t2",
            page("6 w /Fm Do", xo, &[fm(FILL), cell("5 0 m 5 10 l S")]),
        ),
        (
            "t3",
            page(
                "/O gs /Fm Do",
                &format!("{xo} /ExtGState << /O 6 0 R >>"),
                &[
                    fm(FILL),
                    cell(&format!("{C}0 0 10 10 re f 0 0 1 0 k 2 2 6 6 re f")),
                    b"<< /Type /ExtGState /OP true /op true /OPM 1 >>".to_vec(),
                ],
            ),
        ),
        (
            "t4",
            page(
                "/A gs /Fm Do",
                &format!("{xo} /ExtGState << /A 6 0 R >>"),
                &[fm(FILL), plain, b"<< /ca 0.5 /CA 0.5 >>".to_vec()],
            ),
        ),
        (
            "c1",
            page(
                "/AbsoluteColorimetric ri /Fm Do",
                xo,
                &[fm(&format!("/RelativeColorimetric ri {FILL}")), rgb.clone()],
            ),
        ),
        (
            "c1p",
            page(
                &format!("/AbsoluteColorimetric ri {FILL}"),
                "/Pattern << /P 4 0 R >>",
                &[rgb],
            ),
        ),
        (
            "t6",
            page(
                &format!("{C}/F0 Do"),
                f0_xo,
                &[f0.clone(), fm_with(7), c5.clone(), c5.clone()],
            ),
        ),
        // t6s: то же, в F0 и Fm один объект узора — по стандарту голубой, gs — пусто.
        (
            "t6s",
            page(&format!("{C}/F0 Do"), f0_xo, &[f0, fm_with(6), c5]),
        ),
    ]
}

/// Строки набора сцен [`start_scenes`] при 72 dpi: «совпал» с gs; t6s — по стандарту,
/// двойник — t6 (другой объект узора в Fm, тот же рисунок по стандарту); t2 — по правилу
/// обводки S1-24.
fn starts() -> Vec<Case> {
    let scenes = start_scenes();
    let twin = scenes
        .iter()
        .find(|(name, _)| *name == "t6")
        .map(|(_, pdf)| pdf.clone())
        .expect("t6");
    // Двойник t2: та же ячейка с заливкой прямоугольника обводки ширины 6 (концы `butt`).
    let fm = form(Some("/Pattern << /P 5 0 R >>"), FILL);
    let rect = pat("2 0 6 10 re f").bbox("0 0 10 10").step("10", "10");
    let t2_twin = pdf(
        "6 w /Fm Do",
        "/XObject << /Fm 4 0 R >>",
        &[fm, rect.object()],
        (100, 100),
    );
    let mut out = Vec::new();
    for (name, pdf) in scenes {
        let cases = at(&format!("start_{name}"), pdf, &[72]);
        out.extend(cases.into_iter().map(|c| match name {
            // gs сообщает о починке: циклическая ссылка (t6s), поток унаследовал ресурс
            // (t1n) — замер без `-q`, `measurements.md`, шаг 3.
            "t6s" => c.standard_as("§8.7.3.1 b", twin.clone()).complaint(),
            "t1n" => c.complaint(),
            // Обводка в ячейке — по правилу S1-24 (табл. 52 /SA; §10.6.4 без подгонки), gs
            // иначе: столбец сверх ширины 6. Ширина 1 с двойником не сойдётся.
            "t2" => c.standard_as("Table 52 /SA", t2_twin.clone()),
            _ => c,
        }));
    }
    out
}

fn t6s() -> Vec<u8> {
    start_scenes()
        .into_iter()
        .find(|(name, _)| *name == "t6s")
        .map(|(_, pdf)| pdf)
        .expect("t6s")
}

/// t6s по стандарту (бриф S1-73 П1, Т6): запись `pdf.by_standard` ровно одна, с числом 1 —
/// одна ячейка Fm внутри ячейки того же объекта (повторы ячеек пропущены).
#[test]
fn nested_pattern_record_counts_cells() {
    let (_, standard) = own(&t6s(), 72, false, false);
    assert_eq!(
        standard,
        vec![format!("{}1", ifpdf_render::PATTERN_NESTED_BY_STANDARD)]
    );
}

/// t6s в режиме gs = gs побайтно (ячейка пуста), без записи и со счётом 0; по стандарту —
/// иначе.
#[test]
fn nested_pattern_gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s173-nested");
    let pdf = t6s();
    let input = common::input(&dir.0, "t6s", &pdf);
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
    recipe.profiles = Some(common::Set::Gsref.recipe());
    let (reference, _) = gsref::reference_full(&cache, &input, 1, &recipe).expect("эталон gs");
    let gs = common::plates_hash(&reference);
    // Режим gs — правило цикла по номеру объекта (Т6): ячейка пуста с починкой
    // `pdf.gs_repair`, поэтому без «черновика» — отказ, как у прочих починок.
    let doc = common::open(&pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = ifpdf_render::Options::new(72);
    options.profiles = common::Set::Gsref.render();
    options.gs_mode = true;
    assert!(
        ifpdf_render::render(&doc, &page, &options).is_err(),
        "без черновика — отказ"
    );
    options.draft = true;
    let r = ifpdf_render::render(&doc, &page, &options).expect("режим gs, черновик");
    assert_eq!(
        common::plates_hash(&common::to_gsref(&r.plates)),
        gs,
        "режим gs"
    );
    assert_eq!(r.spent.pattern_nested, 0, "режим gs — счёт 0");
    assert!(
        r.warnings
            .iter()
            .all(|w| w.code != ifpdf_content::BY_STANDARD),
        "режим gs без записи: {:?}",
        r.warnings
    );
    let (normal, _) = own(&pdf, 72, false, false);
    assert_ne!(common::plates_hash(&normal), gs, "по стандарту ≠ gs");
}

/// Работы `psdcmyk16` класса «квантование 16 бит» (решение координатора S1-49 на шаге 6,
/// п. 2): группа плиток цветного узора при `ca` ≠ 1 — формула группы та же, gs на 16 битах
/// округляет альфу группы плиток по-своему (`measurements.md`, «Посадка 3», шаг 6; на 8
/// битах — побайтно). Сверка с gs — |Δ| ≤ [`QUANT16_TOLERANCE`] по каждой пластине.
const QUANT16: [&str; 6] = [
    "cmp_nov_ca@72",
    "cmp_nov_ca@300",
    "cmp_stroke_ca@300",
    "cmp_nested_ca@72",
    "cmp_stencil_ca@72",
    // Бриф S1-73 П1, t4: заливка формы узором при `ca 0.5` на `Do`.
    "start_t4@72",
];
const QUANT16_TOLERANCE: u16 = 2;

/// Сцены брифа S1-73 П2 (`docs/tasks/S1-73/method/s173_p2.py`, `tests/fixtures/s173_p2/`):
/// обводка текста узором-плиткой. Обводка — при 300 dpi: при 72 двойник голубым — «по
/// стандарту» правилом обводки S1-24 (табл. 52 `/SA`). b2, b4 (`Tr` 2, перекрытие) — по
/// глифу (§9.3.6, Т2), двойник для gs — те же глифы отдельными показами. f5 (`TK` false) —
/// ограничение Т6, тест `text_pattern.rs::tiling_stroke_no_knockout_one_region_per_show`.
fn text_strokes() -> Vec<Case> {
    let scene = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/s173_p2/{name}.pdf",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let mut out = Vec::new();
    for name in [
        "a2_tile",
        "a3_quarter",
        "a4_uncol",
        "b2_tile",
        "b4_tiles",
        "c1_clip",
        "d2_tile_ca",
        "e2_op_tile",
        "f2_tile_tk",
        "g1_quarter_ovl",
    ] {
        let cases = at(&format!("s173p2_{name}"), scene(name), &[300]);
        out.extend(cases.into_iter().map(|c| match name {
            "b2_tile" => c.standard_as("§9.3.6", scene("b2g_split")),
            "b4_tiles" => c.standard_as("§9.3.6", scene("b4g_split")),
            _ => c,
        }));
    }
    out
}

/// Scenes of brief S1-85 (`docs/tasks/S1-85/method/`, `tests/fixtures/s185/`): a `B` with a
/// tiling part in the implicit group §11.7.4.4 (left) beside its explicit twin (right), case
/// `<state>_<fill><stroke>` as in `fill_stroke_pattern.rs`. At 300 dpi: at 72 the solid twin
/// is "by the standard" by the stroke rule S1-24 (table 52 `/SA`). Not here yet: SU and the
/// text t1–t5s, "by the standard" as their solid twins (`docs/tasks/S1-85/measurements.md`).
fn fill_strokes() -> Vec<Case> {
    let scene = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/s185/{name}.pdf",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let mut names = Vec::new();
    for state in ["A", "U", "M", "O", "S", "SM", "G1", "G2"] {
        for pair in ["tK", "Ct", "tt"] {
            names.push(format!("{state}_{pair}"));
        }
    }
    for op in ["opb", "opE", "opJ"] {
        names.push(format!("{op}_tK"));
    }
    let mut out = Vec::new();
    for name in names {
        out.extend(at(&format!("s185_{name}"), scene(&name), &[300]));
    }
    out
}

fn all() -> Vec<Case> {
    let mut out = axial();
    out.extend(kinds());
    out.extend(images());
    out.extend(turns());
    out.extend(composed());
    out.extend(starts());
    out.extend(text_strokes());
    out.extend(fill_strokes());
    let marked = out
        .iter()
        .filter(|c| QUANT16.contains(&c.name.as_str()))
        .count();
    assert_eq!(
        marked,
        QUANT16.len(),
        "перечень «квантование 16 бит» устарел"
    );
    out.into_iter()
        .map(|c| {
            if QUANT16.contains(&c.name.as_str()) {
                c.on_psd(Expect::Quant16(QUANT16_TOLERANCE))
            } else {
                c
            }
        })
        .collect()
}

#[test]
fn hashes() {
    harness::hashes(&all(), FILE, TITLE, HINT);
}

#[test]
fn with_gs() {
    harness::with_gs(&all(), FILE, TITLE, HINT);
}

/// Отладка: пиксели своего рендера против gs у сцены `PDFE_TILING_CASE` (имя@dpi), первые
/// расхождения по пластинам.
#[test]
#[ignore]
fn debug_case() {
    let Ok(name) = std::env::var("PDFE_TILING_CASE") else {
        return;
    };
    // `pwNN@dpi` — строка NN попарного плана A3.
    let mut cases = all();
    if let Some((n, dpi)) = name.strip_prefix("pw").and_then(|r| r.split_once('@'))
        && let (Ok(n), Ok(dpi)) = (n.parse::<usize>(), dpi.parse::<u32>())
    {
        cases = at(&format!("pw{n:02}"), pair_pdf(&PAIRWISE[n]), &[dpi]);
    }
    let case = cases.iter().find(|c| c.name == name).expect("сцена");
    let dir = common::Temp::new("tiling-debug");
    let input = common::input(&dir.0, &case.name, &case.pdf);
    let cache = common::cache();
    // `PDFE_TILING_PSD=1` — 16 бит (`psdcmyk16`).
    let psd = std::env::var_os("PDFE_TILING_PSD").is_some();
    let device = if psd {
        gsref::Device::Psdcmyk16
    } else {
        gsref::Device::Tiffsep
    };
    let mut recipe = gsref::Recipe::new(device, case.dpi);
    recipe.profiles = Some(common::Set::Gsref.recipe());
    let (gs, _) = gsref::reference_full(&cache, &input, 1, &recipe).expect("эталон");
    let mut options = ifpdf_render::Options::new(case.dpi);
    options.profiles = common::Set::Gsref.render();
    if psd {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    let (own, _) = harness::ours(&case.pdf, &options, psd).expect("свой рендер");
    for plate in &gs.plates {
        let mine = own.plates.iter().find(|p| p.name == plate.name);
        let value = |p: &gsref::Plane, at: usize| match &p.ink {
            gsref::Samples::U8(v) => u32::from(v[at]),
            gsref::Samples::U16(v) => u32::from(v[at]),
        };
        if std::env::var_os("PDFE_TILING_COLUMN").is_some() {
            let x: u32 = std::env::var("PDFE_TILING_COLUMN")
                .unwrap()
                .parse()
                .unwrap();
            let col = |p: Option<&gsref::Plane>| -> String {
                (0..gs.height)
                    .map(|y| {
                        let v = p.map_or(0, |p| value(p, (y * gs.width + x) as usize));
                        if v == 0 { '.' } else { '#' }
                    })
                    .collect()
            };
            eprintln!(
                "{} gs  {}",
                String::from_utf8_lossy(&plate.name),
                col(Some(plate))
            );
            eprintln!("{} own {}", String::from_utf8_lossy(&plate.name), col(mine));
        }
        let mut shown = 0;
        for y in 0..gs.height {
            for x in 0..gs.width {
                let at = (y * gs.width + x) as usize;
                let g = value(plate, at);
                let o = mine.map_or(0, |p| value(p, at));
                if g != o && shown < 40 {
                    eprintln!(
                        "{} ({x}, {y}): gs {g}, свой {o}",
                        String::from_utf8_lossy(&plate.name)
                    );
                    shown += 1;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- запись `tiling_tt1_spacing`

/// TT 1 вне режима постоянного шага (|b − |s|| ≥ 0,5 px): квадрат 3 × 3 pt в начале ячейки;
/// (имя, `BBox` по x, шаг, dpi).
const SPACING: [(&str, &str, &str, u32); 3] = [
    ("spacing_5_3", "5.3", "10.3", 72),
    ("spacing_10_1", "10.1", "10.3", 300),
    ("spacing_2s", "20.6", "10.3", 72),
];

fn spacing_pdf(bbox_x: &str, step: &str) -> Vec<u8> {
    fill(
        &pat(&format!("{C}0 0 3 3 re f"))
            .bbox(&format!("0 0 {bbox_x} {step}"))
            .step(step, step),
    )
}

/// Свой рендер `tiffsep`: пластины `gsref`, тексты `pdf.by_standard`.
fn own(pdf: &[u8], dpi: u32, gs_mode: bool, rollback: bool) -> (gsref::Rendered, Vec<String>) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = ifpdf_render::Options::new(dpi);
    options.profiles = common::Set::Gsref.render();
    options.gs_mode = gs_mode;
    options.rollback.tiling_tt1_spacing = rollback;
    let r = ifpdf_render::render(&doc, &page, &options).expect("свой рендер");
    let standard = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.clone())
        .collect();
    (common::to_gsref(&r.plates), standard)
}

/// Начала и ширины закрашенных пролётов строки `y` пластины Cyan.
fn runs_of(r: &gsref::Rendered, y: u32) -> Vec<(u32, u32)> {
    let plate = r.plates.iter().find(|p| p.name == b"Cyan").expect("Cyan");
    let gsref::Samples::U8(v) = &plate.ink else {
        panic!("8 бит");
    };
    let mut out: Vec<(u32, u32)> = Vec::new();
    for x in 0..r.width {
        if v[(y * r.width + x) as usize] == 0 {
            continue;
        }
        match out.last_mut() {
            Some((start, width)) if *start + *width == x => *width += 1,
            _ => out.push((x, 1)),
        }
    }
    out
}

fn spacing_text() -> &'static str {
    ifpdf_render::GS_MODE_RECORDS
        .iter()
        .find(|r| r.code == "tiling_tt1_spacing")
        .expect("вид записи")
        .text
}

/// По стандарту (табл. 75): начала плиток — k·round(s) от начала растра плитки 0 (фаза 0 у
/// `BBox` в начале координат), ширина квадрата — ⌈3·dpi/72⌉ (правило «задет — закрашен» от
/// целого начала); запись ровно одна. Откат — ⌊k·s⌋ gs: начала другие, записи нет.
#[test]
fn tt1_spacing_by_standard() {
    for (name, bbox, step, dpi) in SPACING {
        let pdf = spacing_pdf(bbox, step);
        let scale = (f64::from(dpi) / 72.0) as f32;
        let s = f64::from(step.parse::<f32>().unwrap() * scale);
        let p = s.round() as u32;
        let width = (3.0 * f64::from(dpi) / 72.0 - 1e-9).ceil() as u32;
        let (r, standard) = own(&pdf, dpi, false, false);
        let row = r.height - 2;
        let runs = runs_of(&r, row);
        assert!(runs.len() >= 8, "{name}: {runs:?}");
        for (k, &(start, w)) in runs.iter().enumerate() {
            assert_eq!(start, k as u32 * p, "{name}: начало плитки {k}");
            if start + w < r.width {
                assert_eq!(w, width, "{name}: ширина квадрата {k}");
            }
        }
        assert_eq!(standard, vec![spacing_text().to_string()], "{name}");
        let (back, standard) = own(&pdf, dpi, false, true);
        let starts: Vec<u32> = runs_of(&back, row).iter().map(|r| r.0).collect();
        let floor: Vec<u32> = (0..starts.len() as u32)
            .map(|k| f64::from(k as f32 * s as f32).floor() as u32)
            .collect();
        assert_eq!(starts, floor, "{name}: откат — ⌊k·s⌋ gs");
        assert!(standard.is_empty(), "{name}: откат без записи");
    }
}

/// Режим gs = gs побайтно на сценах записи; по стандарту — иначе, чем gs.
#[test]
fn tt1_spacing_gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-spacing");
    for (name, bbox, step, dpi) in SPACING {
        let pdf = spacing_pdf(bbox, step);
        let input = common::input(&dir.0, name, &pdf);
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, dpi);
        recipe.profiles = Some(common::Set::Gsref.recipe());
        let (reference, _) = gsref::reference_full(&cache, &input, 1, &recipe).expect("эталон gs");
        let gs = common::plates_hash(&reference);
        let (mode, standard) = own(&pdf, dpi, true, false);
        assert_eq!(common::plates_hash(&mode), gs, "{name}: режим gs");
        assert!(standard.is_empty(), "{name}: режим gs без записи");
        let (normal, _) = own(&pdf, dpi, false, false);
        assert_ne!(
            common::plates_hash(&normal),
            gs,
            "{name}: по стандарту ≠ gs"
        );
    }
}

// ---------------------------------------------------------------- записи компоновщика

/// Сцены записей `tiling_overlap_alpha` и `tiling_inherit_alpha` (шаг 0, п. 4, `pred`):
/// узор TT 1, ячейка C во весь `BBox` 30 × 10, шаг 20 (перекрытие по x 25–30 pt, промежуток
/// по y 10–20 pt), заливка страницы с `ca 0.5`; ресурсы узора — (вид, ресурсы).
const ALPHA_RECORDS: [(&str, &str); 3] = [
    ("tiling_overlap_alpha", ""),
    ("tiling_inherit_alpha", "/ExtGState << /U << /ca 0.5 >> >>"),
    (
        "tiling_overlap_alpha",
        "/ExtGState << /U << /BM /Multiply >> >>",
    ),
];

fn alpha_pdf(res: &str) -> Vec<u8> {
    let p = pat(&format!("{C}0 0 30 10 re f"))
        .bbox("0 0 30 10")
        .res(res);
    pdf(
        "/S gs /Pattern cs /P scn 0 0 200 100 re f",
        "/Pattern << /P 4 0 R >> /ExtGState << /S << /ca 0.5 >> >>",
        &[p.object()],
        (200, 100),
    )
}

fn own_with(
    pdf: &[u8],
    gs_mode: bool,
    rollback: ifpdf_render::Rollback,
) -> (gsref::Rendered, Vec<String>) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = ifpdf_render::Options::new(72);
    options.profiles = common::Set::Gsref.render();
    options.gs_mode = gs_mode;
    options.rollback = rollback;
    let r = ifpdf_render::render(&doc, &page, &options).expect("свой рендер");
    let standard = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.clone())
        .collect();
    (common::to_gsref(&r.plates), standard)
}

/// Краска C пикселя (x, y) pt страницы 200 × 100 при 72 dpi.
fn cyan_at(r: &gsref::Rendered, x: u32, y: u32) -> u32 {
    let plate = r.plates.iter().find(|p| p.name == b"Cyan").expect("Cyan");
    let gsref::Samples::U8(v) = &plate.ink else {
        panic!("8 бит");
    };
    u32::from(v[((100 - y - 1) * r.width + x) as usize])
}

fn record_text(code: &str) -> String {
    ifpdf_render::GS_MODE_RECORDS
        .iter()
        .find(|r| r.code == code)
        .expect("вид записи")
        .text
        .to_string()
}

/// По стандарту (правило 2; ISO 32000-2 §11.6.7): одна группа с `ca` 0,5, ячейка с `ca` 1 —
/// C = round(255·0,5) на перекрытии и вне его, 0 в промежутке; запись своего вида ровно
/// одна. Откат записи — правило gs, записи нет и перекрытие другое; откат
/// `tiling_group_per_tile` — перекрытие другое.
#[test]
fn alpha_records_by_standard() {
    let c = (255.0f64 * 0.5).round() as u32;
    for (code, res) in ALPHA_RECORDS {
        let pdf = alpha_pdf(res);
        let (r, standard) = own_with(&pdf, false, ifpdf_render::Rollback::default());
        let (over, outside, gap) = (cyan_at(&r, 25, 5), cyan_at(&r, 10, 5), cyan_at(&r, 10, 15));
        assert_eq!((over, outside, gap), (c, c, 0), "{code} {res}");
        assert_eq!(standard, vec![record_text(code)], "{code} {res}");
        let rollback = ifpdf_render::Rollback::from_stand(code).expect("откат");
        let (back, standard) = own_with(&pdf, false, rollback);
        assert!(standard.is_empty(), "{code} {res}: откат без записи");
        assert_ne!(cyan_at(&back, 25, 5), c, "{code} {res}: откат — правило gs");
        let per_tile = ifpdf_render::Rollback::from_stand("tiling_group_per_tile").expect("откат");
        let (back, _) = own_with(&pdf, false, per_tile);
        assert_ne!(cyan_at(&back, 25, 5), c, "{code} {res}: группа на плитку");
    }
}

/// Режим gs = gs побайтно на сценах записей (8 бит) — и вторая заливка тем же узором с `ca`
/// 1 (кеш gs); по стандарту — иначе, чем gs.
#[test]
fn alpha_records_gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-alpha");
    for (n, (code, res)) in ALPHA_RECORDS.iter().enumerate() {
        let p = pat(&format!("{C}0 0 30 10 re f"))
            .bbox("0 0 30 10")
            .res(res);
        let two = pdf(
            "q /S gs /Pattern cs /P scn 0 50 200 50 re f Q /Pattern cs /P scn 0 0 200 50 re f",
            "/Pattern << /P 4 0 R >> /ExtGState << /S << /ca 0.5 >> >>",
            &[p.object()],
            (200, 100),
        );
        for (m, pdf) in [alpha_pdf(res), two].into_iter().enumerate() {
            let name = format!("alpha_{n}_{m}");
            let input = common::input(&dir.0, &name, &pdf);
            let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (reference, _) =
                gsref::reference_full(&cache, &input, 1, &recipe).expect("эталон gs");
            let gs = common::plates_hash(&reference);
            let (mode, standard) = own_with(&pdf, true, ifpdf_render::Rollback::default());
            assert_eq!(common::plates_hash(&mode), gs, "{code} {name}: режим gs");
            assert!(standard.is_empty(), "{code} {name}: режим gs без записи");
            let (normal, _) = own_with(&pdf, false, ifpdf_render::Rollback::default());
            assert_ne!(
                common::plates_hash(&normal),
                gs,
                "{code} {name}: по стандарту ≠ gs"
            );
        }
    }
}

// ---------------------------------------------------------------- `Tr` 2, 6 по глифу

/// Текст `Tr` `tr` с заливкой узором-плиткой и обводкой K 3 pt; глифы «A» Helvetica 60 pt с
/// `Tc` −20 перекрываются (ширина 40 pt, шаг 20 pt); показ — `shows`.
fn overlap_pdf(tr: &str, shows: &str) -> Vec<u8> {
    let p = pat(&format!("{C}0 0 10 10 re f {M}10 10 10 10 re f"));
    pdf(
        &format!(
            "/Pattern cs /P scn 0 0 0 1 K 3 w BT {tr} Tr /F1 60 Tf -20 Tc 10 20 Td {shows} ET"
        ),
        "/Pattern << /P 4 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont \
         /Helvetica >> >>",
        &[p.object()],
        (200, 100),
    )
}

/// `Tr` 2, 6 с заливкой узором-плиткой — по глифу (ISO 32000-2 §9.3.6: глиф заливается и
/// обводится отдельно; решение координатора S1-49 на шаге 5, п. 2): строка одним `Tj` =
/// те же глифы показами по одному. Режим gs — заливка строки, затем её обводка (gs): на
/// перекрытии иначе, и равен gs побайтно.
#[test]
fn text_fill_stroke_per_glyph() {
    let gs = common::gs_ready(TITLE).then(common::cache);
    let dir = common::Temp::new("s149-per-glyph");
    for tr in ["2", "6"] {
        let one = overlap_pdf(tr, "(AAA) Tj");
        let each = overlap_pdf(tr, "(A) Tj (A) Tj (A) Tj");
        let (line, _) = own(&one, 300, false, false);
        let (glyphs, _) = own(&each, 300, false, false);
        assert_eq!(
            common::plates_hash(&line),
            common::plates_hash(&glyphs),
            "Tr {tr}: строка = глифы по одному"
        );
        let (mode, _) = own(&one, 300, true, false);
        assert_ne!(
            common::plates_hash(&mode),
            common::plates_hash(&line),
            "Tr {tr}: режим gs — строка, затем обводка"
        );
        if let Some(cache) = &gs {
            let input = common::input(&dir.0, &format!("tr{tr}"), &one);
            let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 300);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (reference, _) =
                gsref::reference_full(cache, &input, 1, &recipe).expect("эталон gs");
            assert_eq!(
                common::plates_hash(&mode),
                common::plates_hash(&reference),
                "Tr {tr}: режим gs = gs"
            );
        }
    }
}

// ---------------------------------------------------------------- ускорение (правило 7)

/// Свой рендер с откатом `rollback`: хеш пластин (8 или 16 бит), `Spent::tiles`, итог.
fn raster_run(
    pdf: &[u8],
    dpi: u32,
    sixteen: bool,
    rollback: ifpdf_render::Rollback,
) -> Result<(String, u64), String> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = ifpdf_render::Options::new(dpi);
    options.profiles = common::Set::Gsref.render();
    options.rollback = rollback;
    if sixteen {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    let r = ifpdf_render::render(&doc, &page, &options).map_err(|e| e.to_string())?;
    let plates = if sixteen {
        common::to_gsref_psd(&r.plates)
    } else {
        common::to_gsref(&r.plates)
    };
    Ok((common::plates_hash(&plates), r.spent.tiles))
}

/// Сцены образца (бриф S1-49, «Проверки A3», «Ускорение»; Ж2): ключевая плитка вне страницы
/// (сдвиг `/Matrix` −10⁴), ячейка больше страницы, область у края страницы, узкие листы
/// 10 × 5000 pt и 5000 × 10 pt при 1200 dpi (до 83 333 px по оси, |X| ≥ 2¹⁶ px).
fn sample_scenes() -> Vec<(String, Vec<u8>, u32)> {
    let cell = format!("{C}0 0 6 6 re f {M}6 6 4 4 re f");
    let p = pat(&cell).bbox("0 0 10.3 10.3").step("10.3", "10.3");
    let far = p.clone().matrix("1 0 0 1 -10000 -10000");
    let big = pat(&format!("{C}0 0 150 80 re f {M}150 80 150 80 re f"))
        .bbox("0 0 300 160")
        .step("300", "160")
        .matrix("1 0 0 1 -150 -80");
    let page = |p: &Pat, area: &str, size: (u32, u32)| {
        pdf(
            &format!("/Pattern cs /P scn {area}"),
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            size,
        )
    };
    let tt2 = p.clone().tt(2);
    vec![
        (
            "far".into(),
            page(&far, "0 0 200 100 re f", (200, 100)),
            300,
        ),
        (
            "big".into(),
            page(&big, "0 0 200 100 re f", (200, 100)),
            150,
        ),
        (
            "edge".into(),
            page(&tt2, "-5 -5 60 210 re f", (200, 100)),
            300,
        ),
        (
            "tall".into(),
            page(&p, "0 0 10 5000 re f", (10, 5000)),
            1200,
        ),
        (
            "wide".into(),
            page(&tt2, "0 0 5000 10 re f", (5000, 10)),
            1200,
        ),
    ]
}

/// Ускорение растром образца (правило 7): пластины побайтно равны плиткам по одной (откат
/// `tiling_raster_off`) на всех сценах A3 и сценах образца, 8 и 16 бит; ускорение идёт хоть
/// на части сцен (`Spent::tiles` с ним меньше).
#[test]
fn raster_equals_per_tile() {
    let mut scenes: Vec<(String, Vec<u8>, u32)> =
        all().into_iter().map(|c| (c.name, c.pdf, c.dpi)).collect();
    scenes.extend(sample_scenes());
    let off = ifpdf_render::Rollback::from_stand("tiling_raster_off").expect("откат");
    let mut accelerated = Vec::new();
    for (name, pdf, dpi) in &scenes {
        for sixteen in [false, true] {
            let fast = raster_run(pdf, *dpi, sixteen, ifpdf_render::Rollback::default());
            let slow = raster_run(pdf, *dpi, sixteen, off);
            match (fast, slow) {
                (Ok((a, ta)), Ok((b, tb))) => {
                    assert_eq!(a, b, "{name} {sixteen}: ускорение ≠ плитки по одной");
                    if ta < tb {
                        accelerated.push(name.clone());
                    }
                }
                (fast, slow) => {
                    assert_eq!(
                        fast.map(|f| f.0),
                        slow.map(|s| s.0),
                        "{name} {sixteen}: итог"
                    );
                }
            }
        }
    }
    accelerated.dedup();
    eprintln!("ускорение: {} сцен: {accelerated:?}", accelerated.len());
    for name in ["far", "big", "edge", "tall", "wide"] {
        assert!(
            accelerated.iter().any(|a| a == name),
            "{name}: без ускорения"
        );
    }
}

/// Бомба Б5 (М2): ячейка 0,01 pt с шагом 0,01 pt на A4 при 600 dpi, TT 1 и TT 2 — ускорением
/// за ≤ 5 с (одно исполнение ячейки); откат `tiling_raster_off` — плиток больше 2²⁴:
/// `render.limit` (`tiles`). Release: `cargo test --release -p ifpdf-render --test tiling -- --ignored
/// bomb_fine`.
#[test]
#[ignore]
fn bomb_fine_raster() {
    for tt in [1, 2] {
        let p = pat(&format!("{C}0 0 0.005 0.005 re f"))
            .tt(tt)
            .bbox("0 0 0.01 0.01")
            .step("0.01", "0.01");
        let pdf = pdf(
            "/Pattern cs /P scn 0 0 595 842 re f",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (595, 842),
        );
        let (fast, took) = b5(&format!("TT {tt}, 0,01 pt"), &pdf, 600, |_| {});
        let tiles = fast.expect("ускорение").tiles;
        assert_eq!(tiles, 1, "TT {tt}: одно исполнение ячейки");
        assert!(took <= 5.0, "TT {tt}: {took}");
        let off = ifpdf_render::Rollback::from_stand("tiling_raster_off").expect("откат");
        let slow = raster_run(&pdf, 600, false, off);
        assert!(
            slow.as_ref()
                .is_err_and(|e| e.starts_with("render.limit: tiles")),
            "TT {tt}: откат — {slow:?}"
        );
    }
}

// ---------------------------------------------------------------- предел плиток, работа ускорения

/// Свой рендер с правкой параметров `tune`: хеш пластин 8 бит, `Spent::tiles`; отказ — как
/// есть.
fn tuned(
    pdf: &[u8],
    dpi: u32,
    tune: impl Fn(&mut ifpdf_render::Options),
) -> Result<(String, u64), ifpdf_render::Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = ifpdf_render::Options::new(dpi);
    options.profiles = common::Set::Gsref.render();
    tune(&mut options);
    let r = ifpdf_render::render(&doc, &page, &options)?;
    Ok((
        common::plates_hash(&common::to_gsref(&r.plates)),
        r.spent.tiles,
    ))
}

/// Отказ — предел рендера `what` (`render.limit`).
fn is_limit(r: &Result<(String, u64), ifpdf_render::Error>, what: &str) -> bool {
    matches!(r, Err(e @ ifpdf_render::Error::Limit { what: w, .. }) if e.code() == "render.limit" && *w == what)
}

/// Предел плиток страницы — `render.limit` (`tiles`), как прочие пределы рендера (решение
/// координатора на шаге 8, п. 2): плитки по одной без компоновщика, в группе правила 2 и
/// после образца, чья работа не поместилась в `Limits::work`. С пределом по умолчанию те же
/// страницы рисуются.
#[test]
fn tiles_limit_is_render_limit() {
    let p = pat(&format!("{C}0 0 1 1 re f"))
        .bbox("0 0 2 2")
        .step("2", "2");
    let plain = fill(&p);
    let composed = pdf(
        "/S gs /Pattern cs /P scn 0 0 200 100 re f",
        "/Pattern << /P 4 0 R >> /ExtGState << /S << /ca 0.5 >> >>",
        &[p.object()],
        (200, 100),
    );
    let raster_off = |o: &mut ifpdf_render::Options| o.rollback.tiling_raster_off = true;
    let low = |o: &mut ifpdf_render::Options| o.limits.tiles = 100;
    let low_work = |o: &mut ifpdf_render::Options| {
        o.limits.tiles = 100;
        o.limits.work = 1000;
    };
    type Tune<'a> = &'a dyn Fn(&mut ifpdf_render::Options);
    let cases: [(&str, &[u8], Tune<'_>); 3] = [
        ("по одной", &plain, &|o| {
            raster_off(o);
            low(o);
        }),
        ("в группе", &composed, &low),
        ("образец сверх работы", &plain, &low_work),
    ];
    for (name, pdf, tune) in cases {
        let refused = tuned(pdf, 72, tune);
        assert!(is_limit(&refused, "tiles"), "{name}: {refused:?}");
        assert!(tuned(pdf, 72, |_| {}).is_ok(), "{name}: по умолчанию");
    }
}

/// Рендер в отдельном потоке: итог и время; нет итога за 10 с — паника (зависание и паника
/// потока — красный, а не вечный тест).
fn tuned_in_time(
    pdf: Vec<u8>,
    dpi: u32,
    what: &str,
) -> (Result<(String, u64), ifpdf_render::Error>, f64) {
    let (tx, rx) = std::sync::mpsc::channel();
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        let _ = tx.send(tuned(&pdf, dpi, |_| {}));
    });
    let r = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("{what}: нет итога за 10 с ({e:?})"));
    (r, start.elapsed().as_secs_f64())
}

/// Огромный перенос `/Matrix` у осевой решётки (С1 ревью диффа посадки 3): начало плитки
/// за пределами `i64` — не зависание и не переполнение, а `Ok` или `render.limit` за ≤ 1 с;
/// x и y, отражение, поворот на 90°, TT 1 и 2.
#[test]
fn far_matrix_is_limit() {
    const FAR: &str = "9300000000000000000.0";
    // Шестая сцена (Н1 повторного ревью): режим постоянного шага (|b − s| = 0,2) с
    // отражением по x — целое начало оси переполняло `i64` до проверки «далеко».
    for (tt, m, bbox, xstep) in [
        (1, format!("1 0 0 1 {FAR} 0"), "0 0 10 10", "10"),
        (1, format!("-1 0 0 -1 -{FAR} 0"), "0 0 10 10", "10"),
        (1, format!("0 1 1 0 {FAR} 0"), "0 0 10 10", "10"),
        (1, format!("1 0 0 1 0 {FAR}"), "0 0 10 10", "10"),
        (2, format!("1 0 0 1 {FAR} 0"), "0 0 10 10", "10"),
        (1, format!("-1 0 0 1 {FAR} 0"), "0 0 10.4 10", "10.6"),
    ] {
        let p = pat(&format!("{C}0 0 5 5 re f"))
            .tt(tt)
            .bbox(bbox)
            .step(xstep, "10")
            .matrix(&m);
        let what = format!("TT {tt}, BBox [{bbox}], XStep {xstep}, M [{m}]");
        let (r, took) = tuned_in_time(fill(&p), 72, &what);
        assert!(r.is_ok() || is_limit(&r, "tiles"), "{what}: {r:?}");
        assert!(took <= 1.0, "{what}: {took} с");
    }
}

/// Работа периодической заливки (решение координатора по проверке безопасности, п. 1) —
/// пиксели × плоскости × смещения образца по x × по y — списывается до команды; сверх
/// остатка `Limits::work` — плитки по одной: пластины те же, что у отката
/// `tiling_raster_off`, и что у ускорения с пределом по умолчанию.
#[test]
fn raster_work_falls_back() {
    for tt in [1, 2] {
        // Шаг 1 pt, ячейка 40 pt: 40 смещений образца по каждой оси.
        let p = pat(&format!("{C}0 0 2 2 re f {M}30 30 3 3 re f"))
            .tt(tt)
            .bbox("0 0 40 40")
            .step("1", "1");
        let pdf = fill(&p);
        let fast = tuned(&pdf, 72, |_| {}).expect("ускорение");
        let slow = tuned(&pdf, 72, |o| o.rollback.tiling_raster_off = true).expect("по одной");
        // Предел работы между работой образца (2·10⁴ пикселей × 4 плоскости × 40 × 40
        // смещений ≈ 1,3·10⁸) и работой плиток по одной с пикселями их рамок (Ср3 ревью
        // диффа посадки 3: ≈ 3,4·10⁴ плиток × 1 600 ≈ 5,4·10⁷).
        let tight = |o: &mut ifpdf_render::Options| o.limits.work = 100_000_000;
        let back = tuned(&pdf, 72, tight).expect("возврат к плиткам по одной");
        assert_eq!(fast.1, 1, "TT {tt}: ускорение");
        assert!(
            back.1 > 1,
            "TT {tt}: работа сверх остатка — плитки по одной"
        );
        assert_eq!(back.0, slow.0, "TT {tt}: возврат = плитки по одной");
        assert_eq!(fast.0, slow.0, "TT {tt}: ускорение = плитки по одной");
    }
}

/// Бомба ускорения (решение координатора по проверке безопасности, п. 3): шаг ≪ ячейки
/// на A4 при 600 dpi — у TT 2 шаг 0,5 px при ячейке 800 px (1 600 плиток на пиксель по
/// каждой оси, 800 смещений), у TT 1 по стандарту — шаг 1 px (800). Работа ускорения сверх
/// `Limits::work`, плитки по одной — сверх `Limits::tiles`: `render.limit` (`tiles`) за ≤ 1 с.
/// Release: `cargo test --release -p ifpdf-render --test tiling -- --ignored bomb_overlap`.
#[test]
#[ignore]
fn bomb_overlap_raster() {
    for tt in [1, 2] {
        let p = pat(&format!("{C}94 94 2 2 re f"))
            .tt(tt)
            .bbox("0 0 96 96")
            .step("0.06", "0.06");
        let pdf = pdf(
            "/Pattern cs /P scn 0 0 595 842 re f",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (595, 842),
        );
        let start = std::time::Instant::now();
        let r = tuned(&pdf, 600, |_| {});
        let took = start.elapsed();
        eprintln!("TT {tt}: {:.3} с, {r:?}", took.as_secs_f64());
        assert!(is_limit(&r, "tiles"), "TT {tt}: {r:?}");
        assert!(took.as_secs_f64() <= 1.0, "TT {tt}: {took:?}");
    }
}

// ---------------------------------------------------------------- A3: попарный план

/// Строка попарного плана A3 (бриф S1-49, «Проверки A3», «Остальное»): TT, PaintType, M
/// (осевая, отражение, поворот 30°, наклон), `BBox` (= шагу 10 pt, больше в пределах
/// 0,5 px, больше, меньше), компоновщик (нет, `ca 0.5`, Multiply, `/SMask`), рисование
/// (путь, обводка, текст `Tr` 0, трафарет), ресурсы узора (пусто, с прозрачностью), путь
/// (ускорение, на плитку). Каждая пара значений двух факторов — хотя бы в одной строке
/// (жадный подбор), кроме пар, где ускорение по правилу 7 неприменимо: ускорение — только
/// без компоновщика, при осевой M (и отражении) и ресурсах без прозрачности.
type Pair = (
    u8,
    u8,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Строки 22 и 23 — вне попарного подбора (решение координатора на шаге 10, п. 3): режим
/// рисования не Normal, неразделимый (Luminosity) — класс A с перекрытием (`ca 0.5`
/// рисования, фон во всю страницу) и класс B (`ca 0.5` в ресурсах ячейки); правила режима
/// gs `tiling_overlap_alpha`, `tiling_inherit_alpha` замерены на Multiply и Screen.
const PAIRWISE: [Pair; 24] = [
    (1, 1, "axial", "small", "smask", "fill", "empty", "tile"),
    (3, 2, "flip", "near", "ca", "text", "alpha", "tile"),
    (2, 1, "flip", "big", "none", "stencil", "empty", "raster"),
    (2, 2, "rot30", "eq", "mul", "stroke", "empty", "tile"),
    (1, 2, "skew", "big", "smask", "stencil", "alpha", "tile"),
    (3, 2, "axial", "eq", "none", "fill", "empty", "raster"),
    (1, 1, "rot30", "near", "none", "stroke", "alpha", "tile"),
    (1, 1, "skew", "eq", "ca", "text", "empty", "tile"),
    (2, 1, "axial", "near", "mul", "fill", "alpha", "tile"),
    (3, 2, "rot30", "small", "ca", "stencil", "alpha", "tile"),
    (3, 1, "axial", "big", "ca", "stroke", "alpha", "tile"),
    (2, 2, "skew", "small", "mul", "text", "alpha", "tile"),
    (1, 2, "flip", "small", "none", "stroke", "empty", "raster"),
    (3, 2, "skew", "near", "smask", "stroke", "empty", "tile"),
    (2, 1, "rot30", "eq", "smask", "text", "alpha", "tile"),
    (2, 2, "rot30", "big", "ca", "fill", "empty", "tile"),
    (3, 2, "flip", "eq", "mul", "stencil", "alpha", "tile"),
    (1, 1, "axial", "big", "mul", "text", "alpha", "tile"),
    (1, 2, "flip", "near", "none", "text", "empty", "raster"),
    (3, 1, "axial", "near", "smask", "stencil", "alpha", "tile"),
    (1, 2, "skew", "small", "none", "fill", "empty", "tile"),
    (3, 1, "flip", "near", "smask", "fill", "empty", "tile"),
    (2, 1, "axial", "big", "lumcak", "fill", "empty", "tile"),
    (1, 1, "axial", "eq", "lum", "fill", "alpha", "tile"),
];

/// Страница строки `row` попарного плана: 200 × 100 pt, фон K 30 % в нижней половине.
fn pair_pdf(&(tt, paint, m, bbox, cmp, draw, res, _): &Pair) -> Vec<u8> {
    let b: f64 = match bbox {
        "eq" => 10.0,
        "near" => 10.3,
        "big" => 14.0,
        _ => 7.0,
    };
    let (a, h) = (b * 0.6, b * 0.5);
    // Фон K 30 %: нижняя половина страницы, у `lumk`, `colork`, `lumcak`, `colorcak` — вся
    // страница.
    let ground = if matches!(cmp, "lumk" | "colork" | "lumcak" | "colorcak") {
        "0 0 200 100"
    } else {
        "0 0 200 50"
    };
    let ink = |c: &'static str| if paint == 1 { c } else { "" };
    // Ресурсы с прозрачностью: `alpha` — `ca 0.5`, `alpha75` — `ca 0.75` (разбор).
    let ca = match res {
        "alpha" => Some("0.5"),
        "alpha75" => Some("0.75"),
        _ => None,
    };
    let alpha = if ca.is_some() { "/H gs " } else { "" };
    let cell = format!(
        "{}0 0 {a} {a} re f {alpha}{}{h} {h} {h} {h} re f",
        ink(C),
        ink(M)
    );
    let mut p = pat(&cell)
        .tt(tt)
        .bbox(&format!("0 0 {b} {b}"))
        .step("10", "10");
    if paint == 2 {
        p = p.uncolored();
    }
    if let Some(ca) = ca {
        p = p.res(&format!("/ExtGState << /H << /ca {ca} >> >>"));
    }
    p = match m {
        "flip" => p.matrix("-1 0 0 1 200 0"),
        "rot30" => p.matrix("0.866025 0.5 -0.5 0.866025 50 0"),
        "skew" => p.matrix("1 0 0.3 1 0 0"),
        _ => p,
    };
    let mut objs = vec![p.object()];
    let mut xobjects = String::new();
    let (op, state) = match cmp {
        "ca" => ("/S gs ", "/S << /ca 0.5 /CA 0.5 >>".to_string()),
        "mul" => ("/S gs ", "/S << /BM /Multiply >>".to_string()),
        // Разбор: другие режимы наложения.
        "screen" => ("/S gs ", "/S << /BM /Screen >>".to_string()),
        "mulca" => ("/S gs ", "/S << /BM /Multiply /ca 0.5 >>".to_string()),
        // Неразделимые режимы (решение координатора на шаге 10, п. 3); `…k` — над фоном
        // во всю страницу (без непокрашенной страницы: у неё свой вопрос, строка очереди).
        "lum" | "lumk" => ("/S gs ", "/S << /BM /Luminosity >>".to_string()),
        "color" | "colork" => ("/S gs ", "/S << /BM /Color >>".to_string()),
        "lumcak" => ("/S gs ", "/S << /BM /Luminosity /ca 0.5 >>".to_string()),
        "colorcak" => ("/S gs ", "/S << /BM /Color /ca 0.5 >>".to_string()),
        "smask" => {
            objs.push(common::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency \
                 /CS /DeviceGray >>",
                b"0.5 g 0 0 200 100 re f",
            ));
            (
                "/S gs ",
                format!(
                    "/S << /SMask << /S /Luminosity /G {} 0 R >> >>",
                    3 + objs.len()
                ),
            )
        }
        _ => ("", String::new()),
    };
    if draw == "stencil" {
        objs.push(common::stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
             /BitsPerComponent 1",
            &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
        ));
        xobjects = format!("/XObject << /Mk {} 0 R >>", 3 + objs.len());
    }
    let (fill, stroke) = if paint == 1 {
        ("/Pattern cs /P scn ", "/Pattern CS /P SCN ")
    } else {
        (
            "/CsP cs 0.2 0.4 0 0.1 /P scn ",
            "/CsP CS 0.2 0.4 0 0.1 /P SCN ",
        )
    };
    let body = match draw {
        "stroke" => format!("{stroke}9 w 20 20 m 180 30 l 100 90 l h S"),
        "text" => format!("{fill}BT /F1 70 Tf 10 20 Td (AWg) Tj ET"),
        "stencil" => format!("{fill}q 160 0 0 80 20 10 cm /Mk Do Q"),
        _ => format!("{fill}20 10 m 180 20 l 100 90 l h f"),
    };
    pdf(
        &format!("0 0 0 0.3 k {ground} re f {op}{body}"),
        &format!(
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceCMYK] >> /Font << \
             /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << \
             {state} >> {xobjects}"
        ),
        &objs,
        (200, 100),
    )
}

/// «Без модели» (решение координатора на шаге 9, п. 2): швы неосевой решётки — поворот и
/// наклон, ячейка доходит до края `BBox`; стандарт о растеризации швов молчит, модели gs
/// нет (растр супер-ячейки — строка очереди). Закрытый список: строка плана, 16 бит,
/// наибольшее число «настоящих» пикселей на пластину и наибольший |Δ| среди них (72 dpi,
/// шаг 10, `measurements.md`). Вне списка — расхождение; строка списка с иным классом или
/// большими числами — красная. У pw06 граница |Δ| — вся шкала (255 и 65 535): она пуста,
/// строку держит только число пикселей.
const UNMODELED_SEAMS: [(&str, bool, u64, u32); 10] = [
    ("pw03", false, 16, 102),
    ("pw03", true, 16, 26214),
    ("pw06", false, 28, 255),
    ("pw06", true, 210, 65535),
    ("pw13", false, 11, 51),
    ("pw13", true, 11, 13107),
    ("pw14", false, 53, 127),
    ("pw14", true, 53, 32768),
    ("pw15", false, 61, 51),
    ("pw15", true, 61, 13108),
];

/// Начало записи `pdf.by_standard` «PaintType 2 с прозрачностью в ресурсах» — правила
/// режима gs нет (шаг 10).
const UNCOLORED_ALPHA: &str = "tiling pattern PaintType 2";

/// Начало записи `pdf.by_standard` «трафарет узором с прозрачностью в ресурсах, 16 бит» —
/// правила режима gs нет (шаг 10).
const STENCIL16_ALPHA: &str = "stencil mask painted with a tiling";

/// Свой рендер строки плана: пластины, записи `pdf.by_standard`, `Spent::tiles`.
fn pair_own(
    pdf: &[u8],
    dpi: u32,
    sixteen: bool,
    gs_mode: bool,
    raster_off: bool,
) -> (gsref::Rendered, Vec<String>, u64) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = scene_options(dpi, sixteen, raster_off);
    options.gs_mode = gs_mode;
    let r = ifpdf_render::render(&doc, &page, &options).expect("свой рендер");
    let records = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.chars().take(40).collect())
        .collect();
    let plates = if sixteen {
        common::to_gsref_psd(&r.plates)
    } else {
        common::to_gsref(&r.plates)
    };
    (plates, records, r.spent.tiles)
}

/// Классы строки плана `row` на `tiffsep` и `psdcmyk16` (72 dpi): строка вывода; ошибки —
/// в `errors`.
fn pair_check(
    row: &Pair,
    name: &str,
    dir: &std::path::Path,
    cache: &gsref::Cache,
    errors: &mut Vec<String>,
) -> String {
    // Разбор: `PDFE_PAIR_DPI` — другое разрешение (по умолчанию 72).
    let dpi = std::env::var("PDFE_PAIR_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(72);
    let pdf = pair_pdf(row);
    let input = common::input(dir, name, &pdf);
    let raster_off = row.7 == "tile";
    let mut line = format!("{name} {row:?}:");
    for (device, sixteen) in [
        (gsref::Device::Tiffsep, false),
        (gsref::Device::Psdcmyk16, true),
    ] {
        let mut recipe = gsref::Recipe::new(device, dpi);
        recipe.profiles = Some(common::Set::Gsref.recipe());
        let (reference, _) = gsref::reference_full(cache, &input, 1, &recipe).expect("эталон gs");
        let gs = common::plates_hash(&reference);
        let (own, records, tiles) = pair_own(&pdf, dpi, sixteen, false, raster_off);
        if !raster_off && tiles != 1 {
            errors.push(format!("{name}: без ускорения"));
        }
        let path = if tiles == 1 {
            "ускорение"
        } else {
            "на плитку"
        };
        // «Сдвиг края» (`gsref::compare`: все разные пиксели — значение есть в окне 3 × 3
        // эталона, «настоящих» нет) — только у поворота и наклона (бриф, «Проверки A3»).
        let turned = matches!(row.2, "rot30" | "skew");
        let shifted = |side: &gsref::Rendered| {
            let v = gsref::compare(side, &reference, &gsref::Thresholds::default());
            turned && v.size_equal && v.plates_equal && v.units.iter().all(|u| u.real == 0)
        };
        let near = |side: &gsref::Rendered| {
            common::plates_hash(side) == gs
                || (sixteen && harness::beyond(side, &reference, QUANT16_TOLERANCE).is_none())
                || shifted(side)
        };
        let class = if common::plates_hash(&own) == gs {
            "совпал".to_string()
        } else if sixteen && harness::beyond(&own, &reference, QUANT16_TOLERANCE).is_none() {
            "квантование 16 бит".to_string()
        } else if shifted(&own) {
            "сдвиг края".to_string()
        } else {
            let (mode, _, _) = pair_own(&pdf, dpi, sixteen, true, raster_off);
            if near(&mode) && !records.is_empty() {
                format!("по стандарту {records:?}")
            } else if records
                .iter()
                .any(|r| r.starts_with(UNCOLORED_ALPHA) || r.starts_with(STENCIL16_ALPHA))
            {
                // Запись без правила режима gs (решение координатора на шаге 9, п. 2):
                // режим gs — строка очереди.
                format!("по стандарту, режим gs — очередь {records:?}")
            } else if let Some(&(_, _, real, maxd)) = UNMODELED_SEAMS
                .iter()
                .find(|(n, s, _, _)| *n == name && *s == sixteen)
            {
                let v = gsref::compare(&own, &reference, &gsref::Thresholds::default());
                let most = v.units.iter().map(|u| u.real).max().unwrap_or(0);
                let delta = v.units.iter().map(|u| u.real_maxd).max().unwrap_or(0);
                if most > real || delta > maxd {
                    errors.push(format!(
                        "{name} {device:?}: без модели (швы), настоящих {most} > {real} или \
                         |Δ| {delta} > {maxd}"
                    ));
                }
                format!("без модели: швы неосевой решётки (настоящих {most}, |Δ| {delta})")
            } else {
                let v = gsref::compare(&own, &reference, &gsref::Thresholds::default());
                let units: Vec<String> = v
                    .units
                    .iter()
                    .filter(|u| u.diff > 0)
                    .map(|u| {
                        format!(
                            "{} разных {} сдвиг {} настоящих {} max {}",
                            String::from_utf8_lossy(&u.name),
                            u.diff,
                            u.shift,
                            u.real,
                            u.real_maxd
                        )
                    })
                    .collect();
                let gm = near(&mode);
                errors.push(format!(
                    "{name} {device:?}: расхождение, записи {records:?}, режим gs = gs: {gm}, \
                     {units:?}"
                ));
                "расхождение".to_string()
            }
        };
        let listed = UNMODELED_SEAMS
            .iter()
            .any(|(n, s, _, _)| *n == name && *s == sixteen);
        if listed && !class.starts_with("без модели") && name.starts_with("pw") {
            errors.push(format!(
                "{name} {device:?}: в перечне «без модели», а класс — {class}"
            ));
        }
        line.push_str(&format!(" {device:?} — {class}, {path};"));
    }
    line
}

/// A3, попарный план: у каждой строки и устройства (`tiffsep`, `psdcmyk16`, 72 dpi) класс —
/// «совпал» (побайтно с gs), «квантование 16 бит» (|Δ| ≤ 2, `psdcmyk16`) или «по стандарту»
/// (запись `pdf.by_standard`, а режим gs = gs); иного нет. Строки «ускорение» идут
/// ускорением. Таблица — в выводе теста (`measurements.md`).
#[test]
fn pairwise_a3() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-pairwise");
    let mut errors = Vec::new();
    for (n, row) in PAIRWISE.iter().enumerate() {
        let line = pair_check(row, &format!("pw{n:02}"), &dir.0, &cache, &mut errors);
        eprintln!("{line}");
    }
    assert!(errors.is_empty(), "{errors:#?}");
}

/// Отсчёт краски `name` в пикселе (x, y) pt страницы при 72 dpi (y — от низа страницы).
fn ink_at(r: &gsref::Rendered, name: &[u8], x: u32, y: u32) -> u32 {
    let plate = r.plates.iter().find(|p| p.name == name).expect("краска");
    sample_at(plate, ((r.height - y - 1) * r.width + x) as usize)
}

/// Отсчёт 8 бит доли `v` (половина вверх).
fn level(v: f64) -> i64 {
    (v * 255.0 + 0.5).floor() as i64
}

/// Ср1 ревью диффа посадки 3: PaintType 2 с `ca 0.5` в ресурсах ячейки (запись
/// `TILING_UNCOLORED_ALPHA`, правила режима gs нет) — свои числа по стандарту, а не любая
/// разница: база DeviceCMYK 0,2 0,4 0 0,1 над K 30 % (нижняя половина страницы), ячейка —
/// непрозрачный квадрат [0, 6]² и квадрат [5, 10]² с `ca 0.5` (`pair_pdf`, TT 1, `BBox` =
/// шагу 10). Normal (ISO 32000-2 §11.3.3, §11.3.7): в непрозрачном — цвет базы, в
/// полупрозрачном — ½·фон + ½·база: C 0,1, M 0,2, K 0,2. 8 и 16 бит (16 — уровнем 8 бит ±1).
#[test]
fn uncolored_alpha_by_formula() {
    let row: Pair = (1, 2, "axial", "eq", "none", "fill", "alpha", "tile");
    let pdf = pair_pdf(&row);
    let want = [
        // (x, y) pt: ячейка (2, 2) — непрозрачный; (8, 8) — `ca 0.5`.
        ((102, 22), [0.2, 0.4, 0.0, 0.1]),
        ((108, 28), [0.1, 0.2, 0.0, 0.2]),
    ];
    for sixteen in [false, true] {
        let (own, records, _) = pair_own(&pdf, 72, sixteen, false, false);
        assert!(
            records.iter().any(|r| r.starts_with(UNCOLORED_ALPHA)),
            "запись: {records:?}"
        );
        for ((x, y), cmyk) in want {
            for (name, v) in [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"]
                .into_iter()
                .zip(cmyk)
            {
                let got = i64::from(ink_at(&own, name, x, y));
                let got = if sixteen { (got + 128) / 257 } else { got };
                assert!(
                    (got - level(v)).abs() <= 1,
                    "16 бит {sixteen}, ({x}, {y}) {}: {got}, по формуле {}",
                    String::from_utf8_lossy(name),
                    level(v)
                );
            }
        }
    }
}

/// Ср1 ревью диффа посадки 3: трафарет узором с прозрачностью в ресурсах (pw19, запись
/// `TILING_STENCIL16_ALPHA`) — свой на 16 битах тот же, что на 8: отсчёт 16 бит = 257 ×
/// отсчёт 8 бит ± уровень (у gs на `psdcmyk16` — значения порядка 8-битных, строка очереди).
#[test]
fn stencil_alpha_16_is_8() {
    let pdf = pair_pdf(&PAIRWISE[19]);
    let (eight, _, _) = pair_own(&pdf, 72, false, false, false);
    let (sixteen, records, _) = pair_own(&pdf, 72, true, false, false);
    assert!(
        records.iter().any(|r| r.starts_with(STENCIL16_ALPHA)),
        "запись: {records:?}"
    );
    let n = (eight.width * eight.height) as usize;
    for (a, b) in eight.plates.iter().zip(&sixteen.plates) {
        let far = (0..n)
            .filter(|&i| {
                (i64::from(sample_at(b, i)) - 257 * i64::from(sample_at(a, i))).abs() > 257
            })
            .count();
        assert_eq!(
            far,
            0,
            "{}: пикселей вне уровня",
            String::from_utf8_lossy(&a.name)
        );
    }
}

/// Ср2 ревью диффа посадки 3: свои числа pw23 (Luminosity, ресурсы ячейки с `ca 0.5`, класс
/// B; по стандарту — одна группа плиток в режиме рисования, ISO 32000-2 §11.6.7) по
/// формулам §11.3.5: у CMYK C, M, Y — дополнения RGB, B = SetLum(Cb, Lum(Cs)), Lum = 0,3 R +
/// 0,59 G + 0,11 B; K — от источника. Фон K 30 % (нижняя половина): пиксель ячейки (2, 2) —
/// C 1 непрозрачный: Lum 0,7 → C = M = Y = 0,3, K 0; пиксель (8, 8) — M 1 с `ca 0.5`: Lum
/// 0,41 → B: C = M = Y = 0,59, K 0, итог ½·фон + ½·B — C = M = Y = 0,295, K 0,15. 8 бит.
#[test]
fn pw23_luminosity_by_formula() {
    let (own, _, _) = pair_own(&pair_pdf(&PAIRWISE[23]), 72, false, false, false);
    let lum = |r: f64, g: f64, b: f64| 0.3 * r + 0.59 * g + 0.11 * b;
    // Фон: CMY 0 → RGB 1, 1, 1 (Lum 1); SetLum сдвигает все три на l − 1.
    let set = |l: f64| 1.0 - (1.0 + (l - 1.0));
    let c_only = set(lum(0.0, 1.0, 1.0));
    let m_half = 0.5 * set(lum(1.0, 0.0, 1.0));
    let want = [
        ((102, 22), [c_only, c_only, c_only, 0.0]),
        ((108, 28), [m_half, m_half, m_half, 0.5 * 0.3]),
    ];
    for ((x, y), cmyk) in want {
        for (name, v) in [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"]
            .into_iter()
            .zip(cmyk)
        {
            let got = i64::from(ink_at(&own, name, x, y));
            assert!(
                (got - level(v)).abs() <= 1,
                "({x}, {y}) {}: {got}, по формуле {}",
                String::from_utf8_lossy(name),
                level(v)
            );
        }
    }
}

/// Страница 200 × 200 pt: `area` залита узором с осевым шейдингом в ячейке (TT 1, `BBox` =
/// шагу 100, M — масштаб 0,190933 со сдвигом, как у Altona v2 `technical2` стр. 1, форма Fm7).
fn shading_cell_pdf(space: &str, c0: &str, c1: &str, area: &str) -> Vec<u8> {
    let p = pat("q 0 0 100 100 re W n /Sh1 sh Q")
        .bbox("0 0 100 100")
        .step("100", "100")
        .matrix("0.190933 0 0 0.190933 0.9447 0.74")
        .res(&format!(
            "/Shading << /Sh1 << /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 100] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >> >> >>"
        ));
    pdf(
        &format!("/Pattern cs /P scn {area} re f"),
        "/Pattern << /P 4 0 R >>",
        &[p.object()],
        (200, 200),
    )
}

/// Сцены шейдинга в ячейке: DeviceRGB (перевод ICC) и DeviceCMYK.
const SHADING_CELL: [(&str, &str, &str, &str); 2] = [
    ("rgb", "/DeviceRGB", "1 0.2 0", "0 0.5 1"),
    ("cmyk", "/DeviceCMYK", "0 0.8 1 0", "1 0.5 0 0"),
];

/// Отсчёт `i` пластины.
fn sample_at(plate: &gsref::Plane, i: usize) -> u32 {
    match &plate.ink {
        gsref::Samples::U8(v) => u32::from(v[i]),
        gsref::Samples::U16(v) => u32::from(v[i]),
    }
}

/// Шейдинг в ячейке — один растр на ячейку (С3 ревью диффа посадки 3; правило 3 брифа):
/// свой рендер ячейки не зависит от области рисования узором — заливка 180 × 180 pt и
/// заливка всей страницы дают те же пиксели внутри меньшей области (плитки, обрезанные её
/// краем, — тоже), — и периодичен: у всей страницы пиксель (x, y) = (x + 19, y) = (x, y +
/// 19) (период режима постоянного шага p = round(0,190933 · 100) = 19 px, `crate::tiling`).
/// 8 и 16 бит, 72 dpi.
#[test]
fn shading_cell_one_raster() {
    let p = 19;
    for (name, space, c0, c1) in SHADING_CELL {
        for sixteen in [false, true] {
            let part = pair_own(
                &shading_cell_pdf(space, c0, c1, "10 10 180 180"),
                72,
                sixteen,
                false,
                false,
            )
            .0;
            let page = pair_own(
                &shading_cell_pdf(space, c0, c1, "0 0 200 200"),
                72,
                sixteen,
                false,
                false,
            )
            .0;
            let w = page.width as usize;
            for (a, b) in part.plates.iter().zip(&page.plates) {
                let plate = String::from_utf8_lossy(&a.name);
                let mut cut = 0;
                let mut drift = 0;
                for y in 0..page.height as usize {
                    for x in 0..w {
                        let v = sample_at(b, y * w + x);
                        if (10..190).contains(&x)
                            && (10..190).contains(&y)
                            && sample_at(a, y * w + x) != v
                        {
                            cut += 1;
                        }
                        if x + p < w && sample_at(b, y * w + x + p) != v {
                            drift += 1;
                        }
                        if y + p < page.height as usize && sample_at(b, (y + p) * w + x) != v {
                            drift += 1;
                        }
                    }
                }
                assert_eq!(
                    cut, 0,
                    "{name} 16 бит {sixteen} {plate}: область меняет пиксели ячейки"
                );
                assert_eq!(drift, 0, "{name} 16 бит {sixteen} {plate}: не периодичен");
            }
        }
    }
}

/// A3: шейдинг в ячейке узора-плитки против gs (`tiffsep`, `psdcmyk16`, 72 dpi): DeviceRGB
/// (перевод ICC) и DeviceCMYK — «совпал», побайтно (до С3 ревью диффа посадки 3 DeviceRGB
/// был «без модели»: 559 «настоящих» на пластину, |Δ| 5 на 8 битах).
#[test]
fn shading_cell_a3() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-shading-cell");
    let mut errors = Vec::new();
    for (name, space, c0, c1) in SHADING_CELL {
        let pdf = shading_cell_pdf(space, c0, c1, "10 10 180 180");
        let input = common::input(&dir.0, name, &pdf);
        for (device, sixteen) in [
            (gsref::Device::Tiffsep, false),
            (gsref::Device::Psdcmyk16, true),
        ] {
            let mut recipe = gsref::Recipe::new(device, 72);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (reference, _) =
                gsref::reference_full(&cache, &input, 1, &recipe).expect("эталон gs");
            let (own, _, _) = pair_own(&pdf, 72, sixteen, false, false);
            let v = gsref::compare(&own, &reference, &gsref::Thresholds::default());
            let equal = common::plates_hash(&own) == common::plates_hash(&reference);
            let most = v.units.iter().map(|u| u.real).max().unwrap_or(0);
            let delta = v.units.iter().map(|u| u.real_maxd).max().unwrap_or(0);
            eprintln!("{name} {device:?}: побайтно {equal}, настоящих {most}, |Δ| {delta}");
            if !equal {
                errors.push(format!(
                    "{name} {device:?}: не совпал, настоящих {most}, |Δ| {delta}"
                ));
            }
        }
    }
    assert!(errors.is_empty(), "{errors:#?}");
}

/// Разбор расхождений попарного плана (`#[ignore]`): у строки `PDFE_PAIR` (номер) — она же
/// с одним фактором, заменённым на «простое» значение (M осевая, `BBox` = шагу,
/// компоновщика нет, ресурсы пусты, рисование — путь, TT 2).
#[test]
#[ignore]
fn pairwise_probe() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-pairwise-probe");
    let rows: Vec<usize> = std::env::var("PDFE_PAIR")
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
        .unwrap_or_default();
    let mut errors = Vec::new();
    for n in rows {
        let row = PAIRWISE[n];
        let variants: [(&str, Pair); 7] = [
            ("как есть", row),
            (
                "M осевая",
                (row.0, row.1, "axial", row.3, row.4, row.5, row.6, row.7),
            ),
            (
                "BBox = шагу",
                (row.0, row.1, row.2, "eq", row.4, row.5, row.6, row.7),
            ),
            (
                "без компоновщика",
                (row.0, row.1, row.2, row.3, "none", row.5, row.6, row.7),
            ),
            (
                "ресурсы пусты",
                (row.0, row.1, row.2, row.3, row.4, row.5, "empty", row.7),
            ),
            (
                "путь",
                (row.0, row.1, row.2, row.3, row.4, "fill", row.6, row.7),
            ),
            ("TT 2", (2, row.1, row.2, row.3, row.4, row.5, row.6, row.7)),
        ];
        for (k, (what, v)) in variants.iter().enumerate() {
            let line = pair_check(v, &format!("pr{n:02}_{k}"), &dir.0, &cache, &mut errors);
            eprintln!("{what}: {line}");
        }
    }
    eprintln!("{errors:#?}");
}

/// Разбор (`#[ignore]`): строки `PDFE_PAIRS` вида `tt,pt,m,bbox,cmp,draw,res,path;…` —
/// классы, как у `pairwise_a3`, и у расхождений — частые пары значений «gs, свой» по
/// пластинам (`PDFE_PAIR_DPI` — разрешение).
#[test]
#[ignore]
fn pairwise_rows() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-pairwise-rows");
    let spec = std::env::var("PDFE_PAIRS").unwrap_or_default();
    let dpi = std::env::var("PDFE_PAIR_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(72);
    for (n, row) in spec.split(';').filter(|r| !r.trim().is_empty()).enumerate() {
        let f: Vec<&'static str> = row
            .split(',')
            .map(|v| &*Box::leak(v.trim().to_string().into_boxed_str()))
            .collect();
        assert_eq!(f.len(), 8, "строка {row}");
        let pair: Pair = (
            f[0].parse().expect("TT"),
            f[1].parse().expect("PaintType"),
            f[2],
            f[3],
            f[4],
            f[5],
            f[6],
            f[7],
        );
        let name = format!("px{n:02}");
        let mut errors = Vec::new();
        eprintln!("{}", pair_check(&pair, &name, &dir.0, &cache, &mut errors));
        if errors.is_empty() {
            continue;
        }
        eprintln!("  {errors:?}");
        let pdf = pair_pdf(&pair);
        let input = common::input(&dir.0, &name, &pdf);
        for (device, sixteen) in [
            (gsref::Device::Tiffsep, false),
            (gsref::Device::Psdcmyk16, true),
        ] {
            let mut recipe = gsref::Recipe::new(device, dpi);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (gs, _) = gsref::reference_full(&cache, &input, 1, &recipe).expect("эталон gs");
            let (own, _, _) = pair_own(&pdf, dpi, sixteen, false, pair.7 == "tile");
            for plate in &gs.plates {
                let Some(mine) = own.plates.iter().find(|p| p.name == plate.name) else {
                    continue;
                };
                let values = |p: &gsref::Plane| -> Vec<u32> {
                    match &p.ink {
                        gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
                        gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
                    }
                };
                let mut pairs = std::collections::BTreeMap::new();
                for (at, (g, o)) in values(plate).into_iter().zip(values(mine)).enumerate() {
                    if g != o {
                        let at = at as u32;
                        let e = pairs
                            .entry((g, o))
                            .or_insert((0usize, (at % gs.width, at / gs.width)));
                        e.0 += 1;
                    }
                }
                let mut top: Vec<_> = pairs.into_iter().collect();
                top.sort_by_key(|e| std::cmp::Reverse(e.1.0));
                top.truncate(5);
                if !top.is_empty() {
                    eprintln!(
                        "  {device:?} {}: (gs, свой) × (пикселей, первый) {top:?}",
                        String::from_utf8_lossy(&plate.name)
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Б5 (бомбы)

/// Бомба Б5 (`#[ignore]`, release): рендер с правкой `tune`, время и итог; вывод — строка
/// для `measurements.md` (время, итог, `Spent::tiles`, оценка `Spent::memory`; пик RSS —
/// `/usr/bin/time -l` у процесса с одной бомбой). Release: `cargo test --release -p
/// ifpdf-render --test tiling -- --ignored b5_`.
fn b5(
    name: &str,
    pdf: &[u8],
    dpi: u32,
    tune: impl Fn(&mut ifpdf_render::Options),
) -> (Result<ifpdf_render::Spent, ifpdf_render::Error>, f64) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = ifpdf_render::Options::new(dpi);
    options.profiles = common::Set::Gsref.render();
    tune(&mut options);
    let (cpu0, start) = (cpu_seconds(), std::time::Instant::now());
    let r = ifpdf_render::render(&doc, &page, &options).map(|r| r.spent);
    let wall = start.elapsed().as_secs_f64();
    // Время — процессорное время процесса (рендер в одном потоке: `threads` 1), где `ps`
    // его даёт: стена под чужой нагрузкой машины мерит машину, а не рендер.
    let took = match (cpu0, cpu_seconds()) {
        (Some(a), Some(b)) => b - a,
        _ => wall,
    };
    match &r {
        Ok(spent) => eprintln!(
            "Б5 {name}: {took:.2} с процессора ({wall:.2} с стены), Ok, плиток {}, оценка \
             памяти {} байт",
            spent.tiles, spent.memory
        ),
        Err(e) => eprintln!("Б5 {name}: {took:.2} с процессора ({wall:.2} с стены), {e}"),
    }
    (r, took)
}

/// Процессорное время этого процесса, с (`ps -o time=`: `[[ч:]м:]с.доли`).
fn cpu_seconds() -> Option<f64> {
    let out = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    text.trim().split(':').try_fold(0.0, |acc, part| {
        part.parse::<f64>().ok().map(|v| acc * 60.0 + v)
    })
}

/// Отказ пределом рендера `what`.
fn limit_of(r: &Result<ifpdf_render::Spent, ifpdf_render::Error>, what: &str) -> bool {
    matches!(r, Err(e @ ifpdf_render::Error::Limit { what: w, .. }) if e.code() == "render.limit" && *w == what)
}

/// Страница A4 с заливкой узором `/P` (объект 4) и объектами `more` после него; `res` —
/// ещё ресурсы страницы, `before` — до заливки.
fn a4(p: &Pat, more: &[Vec<u8>], res: &str, before: &str) -> Vec<u8> {
    let mut objs = vec![p.object()];
    objs.extend(more.iter().cloned());
    pdf(
        &format!("{before}/Pattern cs /P scn 0 0 595 842 re f"),
        &format!("/Pattern << /P 4 0 R >> {res}"),
        &objs,
        (595, 842),
    )
}

/// Поворот на 30°.
const TURN30: &str = "0.866025 0.5 -0.5 0.866025 0 0";

/// Б5: штриховка ячейкой 0,01 pt с шагом 0,01 pt, повёрнутая на 30°, A4, 600 dpi — путь «на
/// плитку», плиток больше 2²⁴: `render.limit` (`tiles`) за ≤ 1 с.
#[test]
#[ignore]
fn b5_turn30_limit() {
    let p = pat(&format!("{C}0 0 0.005 0.005 re f"))
        .bbox("0 0 0.01 0.01")
        .step("0.01", "0.01")
        .matrix(TURN30);
    let (r, took) = b5("поворот 30°, 0,01 pt", &a4(&p, &[], "", ""), 600, |_| {});
    assert!(limit_of(&r, "tiles"), "{r:?}");
    assert!(took <= 1.0, "{took}");
}

/// Б5: ячейка 10⁶ × 10⁶ pt на A4 при 600 dpi — одна плитка, растр образца больше
/// `Limits::tile_raster`: путь «на плитку»; `Ok` или отказ пределом за ≤ 60 с.
#[test]
#[ignore]
fn b5_huge_cell() {
    let p = pat(&format!("{C}0 0 1000000 1000000 re f"))
        .bbox("0 0 1000000 1000000")
        .step("1000000", "1000000");
    let (r, took) = b5("ячейка 10⁶ pt", &a4(&p, &[], "", ""), 600, |_| {});
    assert!(r.is_ok() || limit_of(&r, "tiles"), "{r:?}");
    assert!(took <= 60.0, "{took}");
}

/// Б5: 64 уровня вложенных узоров (ячейка уровня i рисует узор уровня i + 1) на A4 при
/// 600 dpi — `Ok` или отказ с видом (глубина) за ≤ 60 с.
#[test]
#[ignore]
fn b5_nested64() {
    let levels = 64;
    let mut objs = Vec::new();
    for i in 0..levels {
        let cell = if i + 1 < levels {
            "/Pattern cs /Q scn 0 0 10 10 re f".to_string()
        } else {
            format!("{C}0 0 5 5 re f")
        };
        let p = pat(&cell)
            .bbox("0 0 10 10")
            .step("10", "10")
            .res(&format!("/Pattern << /Q {} 0 R >>", 5 + i));
        objs.push(p.object());
    }
    let pdf = pdf(
        "/Pattern cs /P scn 0 0 595 842 re f",
        "/Pattern << /P 4 0 R >>",
        &objs,
        (595, 842),
    );
    let (r, took) = b5("64 уровня", &pdf, 600, |_| {});
    eprintln!("64 уровня: {r:?}");
    assert!(took <= 60.0, "{took}");
}

/// Б5: узор, чья ячейка рисует его же (ссылка на себя), на A4 при 600 dpi — `Ok` или отказ
/// с видом за ≤ 60 с, без зависания.
#[test]
#[ignore]
fn b5_self_reference() {
    let p = pat(&format!(
        "{C}0 0 5 5 re f /Pattern cs /P scn 0 0 10 10 re f"
    ))
    .bbox("0 0 10 10")
    .step("10", "10")
    .res("/Pattern << /P 4 0 R >>");
    let (r, took) = b5("ссылка на себя", &a4(&p, &[], "", ""), 600, |_| {});
    eprintln!("ссылка на себя: {r:?}");
    assert!(took <= 60.0, "{took}");
}

/// Б5: путь «на плитку» у предела — штриховка с шагом 0,18 pt, повёрнутая на 30°, A4 при
/// 600 dpi (≈ 1,55·10⁷ плиток, не больше 2²⁴): рисунок, а не отказ, `Ok` за ≤ 60 с.
#[test]
#[ignore]
fn b5_turn30_at_limit() {
    let p = pat(&format!("{C}0 0 0.09 0.18 re f"))
        .bbox("0 0 0.18 0.18")
        .step("0.18", "0.18")
        .matrix(TURN30);
    let (r, took) = b5("поворот 30°, 0,18 pt", &a4(&p, &[], "", ""), 600, |_| {});
    let spent = r.expect("у предела — рисуется");
    assert!(spent.tiles > 1 << 23, "плиток {}", spent.tiles);
    assert!(took <= 60.0, "{took}");
}

/// Страница A4 с узором: ячейка — квадрат во весь `BBox` `b` pt, шаг 1 pt, поворот на 30°
/// (путь «на плитку»): ≈ 5·10⁵ плиток, перекрытие `b`² на пиксель.
fn big_tiles(b: &str) -> Vec<u8> {
    let p = pat(&format!("{C}0 0 {b} {b} re f"))
        .bbox(&format!("0 0 {b} {b}"))
        .step("1", "1")
        .matrix(TURN30);
    a4(&p, &[], "", "")
}

/// Б5 (Ср3 ревью диффа посадки 3): пиксели плиток по одной — в `Limits::work`. Крупная
/// плитка с перекрытием (`BBox` 40 pt при шаге 1 pt, 600 dpi: ≈ 5·10⁵ плиток по ≈ 2·10⁵
/// пикселей рамки — ≈ 10¹¹ записей) — `render.limit` (`work`) до исполнения, за ≤ 1 с; у
/// предела работы (`BBox` 15 pt, ≈ 1,5·10¹⁰ из 2³⁴) — рисунок или отказ пределом за ≤ 60 с
/// процессора.
#[test]
#[ignore]
fn b5_big_tiles() {
    let (r, took) = b5("плитка 40 pt, шаг 1 pt", &big_tiles("40"), 600, |_| {});
    assert!(limit_of(&r, "work"), "{r:?}");
    assert!(took <= 1.0, "{took}");
}

#[test]
#[ignore]
fn b5_big_tiles_at_limit() {
    let (r, took) = b5("плитка 15 pt, шаг 1 pt", &big_tiles("15"), 600, |_| {});
    assert!(
        r.is_ok() || limit_of(&r, "work") || limit_of(&r, "memory"),
        "{r:?}"
    );
    assert!(took <= 60.0, "{took}");
}

/// Пик RSS (байт) процесса этого теста, запущенного заново с одним тестом `name` и
/// окружением `PDFE_B5_CHILD` = `scene` (`/usr/bin/time -l`, macOS).
fn child_peak_rss(name: &str, scene: &str) -> u64 {
    let exe = std::env::current_exe().expect("путь теста");
    let out = std::process::Command::new("/usr/bin/time")
        .arg("-l")
        .arg(exe)
        .args([
            "--exact",
            name,
            "--ignored",
            "--test-threads",
            "1",
            "--nocapture",
        ])
        .env("PDFE_B5_CHILD", scene)
        .output()
        .expect("/usr/bin/time");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{scene}: {err}");
    for line in err.lines().filter(|l| l.starts_with("Б5")) {
        eprintln!("{line}");
    }
    err.lines()
        .find(|l| l.contains("maximum resident set size"))
        .and_then(|l| l.split_whitespace().next()?.parse().ok())
        .unwrap_or_else(|| panic!("{scene}: нет пика RSS в {err}"))
}

/// Б5 (С2 ревью диффа посадки 3): неосевая решётка (поворот 30°) с шагом 0,000016 pt по x и
/// 100 pt по y на A4 при 72 dpi — ≈ 3,8·10⁸ плиток в ≈ 2²⁶ столбцах: `render.limit` (`tiles`)
/// за ≤ 1 с, и столбцы не хранятся — пик RSS процесса не больше пика той же страницы со
/// сплошной заливкой + 10 % (до правки — 2,46 ГБ). Release: `cargo test --release -p
/// ifpdf-render --test tiling -- --ignored --exact b5_free_columns`.
#[test]
#[ignore]
fn b5_free_columns() {
    let name = "b5_free_columns";
    match std::env::var("PDFE_B5_CHILD").as_deref() {
        Ok("free") => {
            let p = pat(&format!("{C}0 0 0.000008 50 re f"))
                .bbox("0 0 0.000016 100")
                .step("0.000016", "100")
                .matrix(TURN30);
            let (r, took) = b5("неосевая, 2²⁶ столбцов", &a4(&p, &[], "", ""), 72, |_| {});
            assert!(limit_of(&r, "tiles"), "{r:?}");
            assert!(took <= 1.0, "{took}");
        }
        Ok("solid") => {
            let pdf = pdf(&format!("{C}0 0 595 842 re f"), "", &[], (595, 842));
            let (r, _) = b5("сплошная заливка", &pdf, 72, |_| {});
            assert!(r.is_ok(), "{r:?}");
        }
        Ok(other) => panic!("нет сцены {other}"),
        Err(_) => {
            let base = child_peak_rss(name, "solid");
            let free = child_peak_rss(name, "free");
            eprintln!("Б5 {name}: пик RSS {free} байт, сплошная заливка — {base}");
            assert!(
                free as f64 <= base as f64 * 1.1,
                "пик RSS {free} > {base} + 10 %"
            );
        }
    }
}

/// Неосевая решётка считается в пространстве устройства: число плиток одной сцены (поворот
/// 30° и наклон, шаг 1 pt, страница 200 × 100 pt) при 72, 300 и 600 dpi одно с точностью до
/// краевых — плиток, чья рамка задевает рамку области только запасом в пиксель и
/// округлением рамки до пикселей (полоса не шире 2 px = 2 pt при 72 dpi с каждой стороны).
/// Ячейка рисуется (плиток не меньше, чем шагов на площади области).
#[test]
fn free_grid_count_is_dpi_free() {
    let (w, h, step) = (200.0_f64, 100.0_f64, 1.0_f64);
    // Краевые: полоса 2 pt вокруг рамки области, расширенной рамкой ячейки (≤ 2 шага).
    let edge = (2.0 * (w + h) + 8.0 * (2.0 + 2.0 * step)) * 2.0 / (step * step);
    for m in [TURN30, "1 0 0.5 1 0 0"] {
        let p = pat(&format!("{C}0 0 0.5 1 re f"))
            .bbox("0 0 1 1")
            .step("1", "1")
            .matrix(m);
        let count = |dpi: u32| {
            tuned(&fill(&p), dpi, |_| {})
                .unwrap_or_else(|e| panic!("M [{m}], {dpi} dpi: {e:?}"))
                .1
        };
        let base = count(72);
        assert!(
            base as f64 >= w * h / (step * step),
            "M [{m}]: плиток {base}"
        );
        for dpi in [300, 600] {
            let n = count(dpi);
            eprintln!("M [{m}]: плиток {base} при 72 dpi, {n} при {dpi} dpi (краевых ≤ {edge})");
            assert!(
                (n as f64 - base as f64).abs() <= edge,
                "M [{m}]: плиток {n} при {dpi} dpi, {base} при 72 dpi (краевых ≤ {edge})"
            );
        }
    }
}

/// Ячейка с группой (`mul_group` шага 0: форма с `/Group` и Multiply над голубым фоном),
/// шаг `step` pt, TT `tt` — A4.
fn group_hatch(step: &str, tt: u8) -> Vec<u8> {
    let form = common::stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {step} {step}] /Group << /S /Transparency \
             >> /Resources << /ExtGState << /X << /BM /Multiply >> >> >>"
        ),
        format!("/X gs {M}0 0 {step} {step} re f").as_bytes(),
    );
    let p = pat("/F Do")
        .tt(tt)
        .bbox(&format!("0 0 {step} {step}"))
        .step(step, step)
        .res("/XObject << /F 5 0 R >>");
    a4(&p, &[form], "", &format!("{C}0 0 595 842 re f "))
}

/// Б5 (Ж3): ячейка с группой на штриховке A4 0,5 pt при 600 dpi (≈ 2·10⁶ плиток) и у
/// предела 2²⁴ (TT 2, шаг 0,175 pt — ≈ 1,6·10⁷ плиток): путь «на плитку», `Ok` за ≤ 60 с
/// каждая.
#[test]
#[ignore]
fn b5_group_hatch() {
    let (r, took) = b5("группа, 0,5 pt", &group_hatch("0.5", 1), 600, |_| {});
    let spent = r.expect("штриховка 0,5 pt рисуется");
    assert!(spent.tiles > 1 << 20, "плиток {}", spent.tiles);
    assert!(took <= 60.0, "{took}");
}

#[test]
#[ignore]
fn b5_group_at_limit() {
    let (r, took) = b5("группа у предела", &group_hatch("0.175", 2), 600, |_| {});
    let spent = r.expect("у предела — рисуется");
    assert!(spent.tiles > 1 << 23, "плиток {}", spent.tiles);
    assert!(took <= 60.0, "{took}");
}

/// Бомба под компоновщиком (решение координатора на шаге 8, п. 1): ячейка 0,01 pt с шагом
/// 0,01 pt под `ca 0.5` на A4 при 600 dpi — плитки по одной в группе правила 2, плиток
/// больше 2²⁴: `render.limit` (`tiles`) до исполнения, за ≤ 1 с, а не зависание.
#[test]
#[ignore]
fn b5_compose_limit() {
    let p = pat(&format!("{C}0 0 0.005 0.005 re f"))
        .bbox("0 0 0.01 0.01")
        .step("0.01", "0.01");
    let pdf = a4(&p, &[], "/ExtGState << /S << /ca 0.5 >> >>", "/S gs ");
    let (r, took) = b5("компоновщик, 0,01 pt", &pdf, 600, |_| {});
    assert!(limit_of(&r, "tiles"), "{r:?}");
    assert!(took <= 1.0, "{took}");
}

// ---------------------------------------------------------------- A10, A11

/// Страницы A10 (бриф S1-49, «Общие проверки»): по пути записи пикселей — (сцена A3, откат
/// `tiling_raster_off`). Плитки по одной без компоновщика и в группе, ускорение (с
/// перекрытием и шагом меньше пикселя), бесцветный узор, обводка, текст.
const A10: [(&str, bool); 8] = [
    ("grid_tt1@72", true),
    ("grid_tt1@72", false),
    ("ovl_tt2@300", false),
    ("fine_tt2@72", false),
    ("cmp_nov_ca@72", false),
    ("pt2_cmyk@72", false),
    ("stroke@72", false),
    ("text_tr0@72", false),
];

fn scene(name: &str) -> Case {
    all()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("нет сцены {name}"))
}

fn scene_options(dpi: u32, sixteen: bool, raster_off: bool) -> ifpdf_render::Options {
    // Compared with gs: explicit `bpc: true` (S1-50 landing 1, "Infrastructure" (b)).
    let mut options = common::gs_options(dpi);
    options.profiles = common::Set::Gsref.render();
    options.rollback.tiling_raster_off = raster_off;
    if sixteen {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    options
}

/// Пластины и `Spent` без `memory`.
fn view(r: &ifpdf_render::Rendered) -> (String, String) {
    let mut spent = r.spent;
    spent.memory = 0;
    (
        common::plates_hash(&common::to_gsref_psd(&r.plates)),
        format!("{spent:?} {:?}", r.content),
    )
}

/// A10: полосы 1, 2, 3, 7, 64 строки, потоки, проходы (`common::A2::Full`) и полосы при 18
/// потоках — пластины и `Spent` (без `memory`) те же, что одной полосой; граница полосы
/// проходит и внутри растра образца, и по шву плиток.
#[test]
fn a10_bands() {
    for (name, raster_off) in A10 {
        let case = scene(name);
        let doc = common::open(&case.pdf);
        let page = doc.page(1).expect("страница").expect("страница читается");
        for sixteen in [false, true] {
            let options = scene_options(case.dpi, sixteen, raster_off);
            let one = common::render_with(&doc, &page, &options, common::A2::Full)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let want = view(&one);
            for (rows, threads) in [(1, 18), (3, 18), (7, 18), (2, 1)] {
                let mut banded = options.clone();
                banded.band_rows = rows;
                banded.threads = threads;
                let got = ifpdf_render::render(&doc, &page, &banded).expect("полосы");
                assert_eq!(
                    view(&got),
                    want,
                    "{name} {sixteen}: полосы {rows}, потоков {threads}"
                );
            }
        }
    }
}

/// A11 (детерминизм): три сцены (ускорение, плитки по одной в группе, текст) — два процесса
/// дают те же пластины (хеш этого процесса — `PDFE_TILING_A11` или вывод теста), `threads`
/// 1 и 18 — побайтно.
#[test]
fn a11_determinism() {
    let mut line = String::new();
    for name in ["ovl_tt2@300", "cmp_nov_ca@72", "text_tr0@72"] {
        let case = scene(name);
        let doc = common::open(&case.pdf);
        let page = doc.page(1).expect("страница").expect("страница читается");
        let mut options = scene_options(case.dpi, false, false);
        options.threads = 1;
        options.band_rows = 5;
        let one = ifpdf_render::render(&doc, &page, &options).expect("рендер");
        options.threads = 18;
        let many = ifpdf_render::render(&doc, &page, &options).expect("рендер");
        assert_eq!(view(&one), view(&many), "{name}: потоки 1 и 18");
        line.push_str(&format!("{name} {} ", view(&one).0));
    }
    eprintln!("A11: {line}");
    if let Ok(want) = std::env::var("PDFE_TILING_A11") {
        assert_eq!(line.trim(), want.trim(), "A11: другой процесс");
    }
}
