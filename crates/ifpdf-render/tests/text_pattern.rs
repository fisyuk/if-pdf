//! Текст узором (бриф S1-73 П2): отношения без gs на сценах
//! `docs/tasks/S1-73/method/s173_p2.py` (`tests/fixtures/s173_p2/`; Helvetica 60 pt, «HH»,
//! `3 w`; Ph — осевой узор-шейдинг C 0 → 1 по x 0…200, у текста C > 0 везде).

mod common;

use ifpdf_render::{Error, Rendered, Samples};

/// Сцена набора `s173_p2.py`.
fn scene(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/s173_p2/{name}.pdf",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn draw(pdf: &[u8], dpi: u32, gs_mode: bool) -> Result<Rendered, Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("страница").expect("страница читается");
    let mut options = common::gs_options(dpi);
    options.gs_mode = gs_mode;
    ifpdf_render::render(&doc, &page, &options)
}

fn drawn(name: &str, dpi: u32, gs_mode: bool) -> Rendered {
    draw(&scene(name), dpi, gs_mode)
        .unwrap_or_else(|e| panic!("{name}, {dpi} dpi, режим gs {gs_mode}: {e}"))
}

/// Пиксели с краской на пластине `plate`.
fn inked(r: &Rendered, plate: &[u8]) -> Vec<bool> {
    let plane = r
        .plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == plate)
        .unwrap_or_else(|| panic!("нет пластины {}", String::from_utf8_lossy(plate)));
    match &plane.samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// Двойники 8 бит, 72 и 300 dpi.
const DPIS: [u32; 2] = [72, 300];

/// Т1: узор-шейдинг Ph красит у текста ту же область, что сплошной голубой (ISO 32000-2
/// §9.3.6: «the same effects for a text object as they do for a path object»): заливка
/// `Tr` 0 (h1), обводка `Tr` 1 (a5), 2 по глифу с заливкой K (b3), 5 с обтравкой (c2),
/// обводка с наложением (e3; `OPM` к шейдингу не применяется — пурпурная пластина иная).
/// Без `TK` false; в режиме gs и вне его.
#[test]
fn shading_covers_like_solid() {
    let pairs: [(&str, &str, &[&[u8]]); 8] = [
        ("h1_fill_shade", "h1s_fill_plain", &[b"Cyan"]),
        // Компоновщик (шаг 2, Т4): `CA` 0,5 у пути и текста, `Tr` 0 с `ca` 0,5.
        ("p2_path_shade_ca", "p1_path_plain_ca", &[b"Cyan"]),
        ("d3_shade_ca", "d1_plain_ca", &[b"Cyan"]),
        ("d5_fill_shade_ca", "d5s_fill_plain_ca", &[b"Cyan"]),
        ("a5_shade", "a1_plain", &[b"Cyan"]),
        ("b3_shade", "b1_plain", &[b"Cyan", b"Black"]),
        ("c2_clipsh", "c1s_clip_plain", &[b"Cyan", b"Magenta"]),
        ("e3_op_shade", "e1_op_plain", &[b"Cyan"]),
    ];
    for (name, twin, plates) in pairs {
        for dpi in DPIS {
            for gs_mode in [false, true] {
                let (a, b) = (drawn(name, dpi, gs_mode), drawn(twin, dpi, gs_mode));
                for &plate in plates {
                    let (x, y) = (inked(&a, plate), inked(&b, plate));
                    assert!(
                        x.iter().any(|&p| p),
                        "{name}, {dpi} dpi: пластина {} пуста",
                        String::from_utf8_lossy(plate)
                    );
                    assert!(
                        x == y,
                        "{name} ≠ {twin}, {dpi} dpi, режим gs {gs_mode}, пластина {}",
                        String::from_utf8_lossy(plate)
                    );
                }
            }
        }
    }
}

/// Т1, Т3, Т4: обводка текста узором-плиткой Ps (ячейка сплошь голубая) побайтно равна
/// обводке голубым: `Tr` 1 (a2 = a1), 2 по глифу с заливкой K (b2 = b1), 5 с обтравкой и
/// пурпурной заливкой после (c1 = c1s), под компоновщиком `CA` 0,5 (d2 = d1) и `TK` true с
/// перекрытием (f2 = f1). 8 бит, 72 и 300 dpi, в режиме gs и вне его; записи
/// `pdf.by_standard` — те же.
#[test]
fn tiling_stroke_equals_solid() {
    let pairs = [
        ("a2_tile", "a1_plain"),
        ("b2_tile", "b1_plain"),
        ("c1_clip", "c1s_clip_plain"),
        ("d2_tile_ca", "d1_plain_ca"),
        ("f2_tile_tk", "f1_plain_tk"),
    ];
    for (name, twin) in pairs {
        for dpi in DPIS {
            for gs_mode in [false, true] {
                let (a, b) = (drawn(name, dpi, gs_mode), drawn(twin, dpi, gs_mode));
                let at = format!("{name} ≠ {twin}, {dpi} dpi, режим gs {gs_mode}");
                assert!(inked(&a, b"Cyan").iter().any(|&p| p), "{at}: пусто");
                assert_eq!(
                    common::plates_hash(&common::to_gsref(&a.plates)),
                    common::plates_hash(&common::to_gsref(&b.plates)),
                    "{at}"
                );
                let standard = |r: &Rendered| {
                    r.warnings
                        .iter()
                        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
                        .map(|w| w.text.clone())
                        .collect::<Vec<_>>()
                };
                assert_eq!(standard(&a), standard(&b), "{at}: pdf.by_standard");
            }
        }
    }
}

/// Т1, Т3, правило «одна область»: показ пробела `( ) Tj` (пустой контур) при `Tr` 1
/// узором-плиткой Ps, затем путь `S` тем же Ps — плитки только в области пути: пластины и
/// число исполнений ячейки — как у одного пути; один показ — ни плиток, ни краски.
#[test]
fn empty_show_takes_no_tiles_of_later_path() {
    let page = |content: &str| {
        let mut pdf = common::Pdf::new("0 0 100 100", content);
        pdf.resources = "/Pattern << /P 5 0 R >> /Font << /F << /Type /Font /Subtype /Type1 \
                         /BaseFont /Helvetica >> >>"
            .into();
        pdf.objects.push(common::stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
             /YStep 10 /Resources << >>",
            b"1 0 0 0 k 0 0 10 10 re f",
        ));
        pdf.bytes()
    };
    let show = "BT /F 60 Tf 1 Tr 10 20 Td ( ) Tj ET";
    let path = "10 10 m 90 90 l S";
    for dpi in DPIS {
        for gs_mode in [false, true] {
            let render = |content: String| {
                draw(&page(&content), dpi, gs_mode)
                    .unwrap_or_else(|e| panic!("{content}, {dpi} dpi: {e}"))
            };
            let both = render(format!("/Pattern CS /P SCN 3 w {show} {path}"));
            let alone = render(format!("/Pattern CS /P SCN 3 w {path}"));
            let empty = render(format!("/Pattern CS /P SCN 3 w {show}"));
            let at = format!("{dpi} dpi, режим gs {gs_mode}");
            assert!(alone.spent.tiles > 0, "{at}");
            assert_eq!(both.spent.tiles, alone.spent.tiles, "{at}");
            assert_eq!(
                common::plates_hash(&common::to_gsref(&both.plates)),
                common::plates_hash(&common::to_gsref(&alone.plates)),
                "{at}"
            );
            assert_eq!(empty.spent.tiles, 0, "{at}");
            assert!(!inked(&empty, b"Cyan").iter().any(|&p| p), "{at}");
        }
    }
}

/// Т6, ограничение: одна область на показ. f5 (`TK` false, перекрытие глифов, `CA` 0,5,
/// обводка Ps) вне режима gs: по §9.3.8 глифы — отдельные объекты и перекрытие
/// накапливается (так у сплошного двойника f4), а движок, как gs (таблица брифа S1-73 П2:
/// C 1 744 у f1–f6, перекрытие не накоплено), даёт одну область на показ: f5 побайтно
/// равна себе в режиме gs и f2 (`TK` true), голубое — одним значением. 72 и 300 dpi.
/// Строка «Для QUEUE» — модель записи.
#[test]
fn tiling_stroke_no_knockout_one_region_per_show() {
    let values = |r: &Rendered| {
        let plane = r
            .plates
            .planes
            .iter()
            .find(|p| p.name.as_bytes() == b"Cyan")
            .expect("голубая пластина");
        match &plane.samples {
            Samples::U8(v) => v
                .iter()
                .copied()
                .filter(|&x| x != 0)
                .collect::<std::collections::BTreeSet<u8>>(),
            Samples::U16(_) => panic!("8 бит"),
        }
    };
    let hash = |r: &Rendered| common::plates_hash(&common::to_gsref(&r.plates));
    for dpi in DPIS {
        let f5 = drawn("f5_tile_nk", dpi, false);
        assert_eq!(
            values(&f5).len(),
            1,
            "f5, {dpi} dpi: перекрытие не накоплено"
        );
        assert_eq!(
            hash(&f5),
            hash(&drawn("f5_tile_nk", dpi, true)),
            "f5, {dpi} dpi"
        );
        assert_eq!(
            hash(&f5),
            hash(&drawn("f2_tile_tk", dpi, false)),
            "f5 ≠ f2, {dpi} dpi"
        );
        let f4 = drawn("f4_plain_nk", dpi, false);
        assert!(
            values(&f4).len() > 1,
            "f4, {dpi} dpi: перекрытие накоплено (§9.3.8)"
        );
    }
}

/// Т1, Т2: `Tr` 2 с заливкой Ph и обводкой голубым (b5) — заливка рисуется (до П2 пусто
/// без отказа): голубое b5 = (голубое ∪ чёрное) двойника b1 с заливкой K, чёрного нет.
#[test]
fn shading_fill_of_fill_stroke_text_draws() {
    for dpi in DPIS {
        for gs_mode in [false, true] {
            let (a, b) = (
                drawn("b5_shfill", dpi, gs_mode),
                drawn("b1_plain", dpi, gs_mode),
            );
            let union: Vec<bool> = inked(&b, b"Cyan")
                .iter()
                .zip(inked(&b, b"Black"))
                .map(|(&c, k)| c || k)
                .collect();
            assert!(
                inked(&a, b"Cyan") == union,
                "b5, {dpi} dpi, режим gs {gs_mode}"
            );
            assert!(!inked(&a, b"Black").iter().any(|&k| k), "b5: чёрного нет");
        }
    }
}

/// Т1, защита: трафарет `ImageMask`, закрашенный узором-шейдингом, — отказ «R9
/// узор-шейдинг» с видом «узор мимо области», а не тихий пропуск.
#[test]
fn stencil_by_shading_is_refused() {
    let mut pdf = common::Pdf::new(
        "0 0 100 100",
        "/Pattern cs /P scn q 80 0 0 80 10 10 cm /M Do Q",
    );
    pdf.resources = "/Pattern << /P 5 0 R >> /XObject << /M 6 0 R >>".into();
    pdf.objects.push(
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
          /Coords [0 0 100 0] /Extend [true true] /Function << /FunctionType 2 \
          /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>"
            .to_vec(),
    );
    pdf.objects.push(common::stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
         /BitsPerComponent 1",
        &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
    ));
    match draw(&pdf.bytes(), 72, false) {
        Err(Error::NotReady(missing)) => assert!(
            missing.iter().any(|m| m.task == "R9 shading pattern"
                && m.kinds
                    .iter()
                    .any(|k| k.contains("pattern outside the drawing area"))),
            "{missing:?}"
        ),
        other => panic!("ждали NotReady: {:?}", other.map(|r| r.warnings)),
    }
}

/// Т2, сцены с gs: b3 (`Tr` 2, обводка Ph), b5 (`Tr` 2, заливка Ph), b2, b4 (`Tr` 2,
/// обводка Ps, заливка K или Py; шаг 4) и p5 (b3 под
/// компоновщиком) вне режима gs — по стандарту, заливка и обводка по глифу; f6 (`TK` false,
/// перекрытие, `CA` 0,5) — глифы составляются друг с другом (§9.3.8, Т6). Строки
/// `shading.tsv` — с размером `std`; в режиме gs (показ — заливкой, затем обводкой, одним
/// объектом) побайтно = gs при 72 и 300 dpi, `tiffsep` и `psdcmyk16` (рецепт набора
/// `shading.tsv`); вне режима gs ≠ gs и пишет `pdf.by_standard`.
#[test]
fn fill_stroke_gs_mode_is_gs() {
    if !common::gs_ready("fill_stroke_gs_mode_is_gs") {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s173p2-fill-stroke");
    for name in [
        "b3_shade",
        "b5_shfill",
        "p5_text_shade_cmp",
        "f6_shade_nk",
        "b2_tile",
        "b4_tiles",
        // `Tr` 2 in the implicit group with a pattern part (brief S1-85, check 2): d4, d6
        // (shading), t2 (tiling stroke), t3 (tiling fill) of `tests/fixtures/s185/`.
        "d4_shade_ca2",
        "d6_shfill_ca",
        "s185/t2",
        "s185/t3",
    ] {
        let pdf = match name.split_once('/') {
            Some((dir, file)) => {
                let path = format!(
                    "{}/tests/fixtures/{dir}/{file}.pdf",
                    env!("CARGO_MANIFEST_DIR")
                );
                std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
            }
            None => scene(name),
        };
        let name = name.replace('/', "-");
        let name = name.as_str();
        let input = common::input(&dir.0, name, &pdf);
        for dpi in DPIS {
            for (device, bits) in [
                (gsref::Device::Tiffsep, ifpdf_render::Bits::Eight),
                (gsref::Device::Psdcmyk16, ifpdf_render::Bits::Sixteen),
            ] {
                let mut recipe = gsref::Recipe::new(device, dpi);
                recipe.profiles = Some(common::Set::Gsref.recipe());
                let (reference, _) =
                    gsref::reference(&cache, &input, 1, &recipe).expect("эталон gs");
                let gs = common::plates_hash(&reference);
                let own = |gs_mode: bool| {
                    let doc = common::open(&pdf);
                    let page = doc.page(1).expect("страница").expect("страница читается");
                    let mut options = common::gs_options(dpi);
                    options.bits = bits;
                    options.gs_mode = gs_mode;
                    ifpdf_render::render(&doc, &page, &options)
                        .unwrap_or_else(|e| panic!("{name}, {dpi} dpi: {e}"))
                };
                let at = format!("{name}, {dpi} dpi, {device:?}");
                let gs_mode = own(true);
                assert_eq!(
                    common::plates_hash(&common::to_gsref(&gs_mode.plates)),
                    gs,
                    "{at}: режим gs ≠ gs"
                );
                let standard = own(false);
                assert_ne!(
                    common::plates_hash(&common::to_gsref(&standard.plates)),
                    gs,
                    "{at}: по стандарту = gs"
                );
                assert!(
                    standard
                        .warnings
                        .iter()
                        .any(|w| w.code == ifpdf_content::BY_STANDARD),
                    "{at}: нет pdf.by_standard: {:?}",
                    standard.warnings
                );
            }
        }
    }
}
