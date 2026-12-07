//! Строки таблиц К1, Е1, О1, П1 замеров брифа S1-12 — файлы синтетики по описаниям
//! `measurements.md`, построены как в `method/*.py`; строки ревью диффа — по замерам
//! ревьюера в `review.md`. У строки — класс, краски по замеру
//! и ожидаемые предупреждения (код, подстрока текста, поток, место в потоке).
use super::{Page, Sections, form, sep, stream};

/// Класс правила четырёх случаев и толкования «вне структуры».
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    /// 1 — стандарт допускает, gs молчит.
    One,
    /// 1≠ — gs рисует иначе стандарта.
    OneNe,
    /// 2 — стандарт нарушен, gs молчит.
    Two,
    /// А — gs жалуется, рисует по стандарту.
    A,
    /// Г — gs жалуется и чинит.
    G,
    /// Гп — починка gs, принятая решением Ильи по виду (решение 2026-11-28):
    /// `pdf.gs_accepted`, страница не отказывает.
    Accepted,
    /// П — предел gs.
    P,
    /// «По стандарту» (решение 2026-11-29 «стандарт сильнее gs»; бриф S1-21, Р1–Р2):
    /// gs молчит и рисует иначе стандарта; свои краски — `own_spots`, `pdf.by_standard`.
    Std,
}

/// Ожидаемое предупреждение: код, подстрока текста, объект потока и место — первая
/// позиция `needle` в его распакованных байтах (или `None` — смещения нет).
pub struct Note {
    pub code: &'static str,
    pub text: &'static str,
    pub object: u32,
    pub needle: Option<&'static [u8]>,
}

pub struct Case {
    pub name: &'static str,
    pub table: &'static str,
    pub bytes: Vec<u8>,
    pub class: Class,
    /// Краски по замеру gs, по порядку.
    pub spots: Vec<&'static [u8]>,
    /// Свои краски строки «по стандарту» (класс `Std`), по порядку; у прочих — `None`.
    pub own_spots: Option<Vec<&'static [u8]>>,
    /// Сброс по замеру (`skipping one or more colour separations`).
    pub drop: bool,
    pub notes: Vec<Note>,
    /// Потоки содержимого для мест: объект → байты.
    pub streams: Vec<(u32, Vec<u8>)>,
    /// Где gs печатает `stream inherited a resource` (бриф S1-22, столбец W/E);
    /// `None` — строка S1-12 без ожидания.
    pub inherited: Option<Sections>,
    /// Ширины видимых глифов по порядку (бриф S1-18, Р7): решения чтения общие для
    /// обеих цепочек — сдвиг цепочки gs сверяется с точным.
    pub widths: Option<Vec<Option<f64>>>,
    /// Объекты процедур Type 3, исполненных по порядку (бриф S1-18, Р10).
    pub procs: Option<Vec<u32>>,
}

impl Case {
    fn new(name: &'static str, table: &'static str, page: Page, class: Class) -> Case {
        let mut streams = Vec::new();
        if page.content.len() == 1 {
            streams.push((4, page.content[0].clone()));
        } else {
            for (index, part) in page.content.iter().enumerate() {
                streams.push((40 + index as u32, part.clone()));
            }
        }
        Case {
            name,
            table,
            bytes: page.bytes(),
            class,
            spots: Vec::new(),
            own_spots: None,
            drop: false,
            notes: Vec::new(),
            streams,
            inherited: None,
            widths: None,
            procs: None,
        }
    }

    /// Ширины видимых глифов (обе цепочки).
    fn widths(mut self, widths: &[Option<f64>]) -> Case {
        self.widths = Some(widths.to_vec());
        self
    }

    /// Процедуры Type 3 по порядку.
    fn procs(mut self, procs: &[u32]) -> Case {
        self.procs = Some(procs.to_vec());
        self
    }

    fn spots(mut self, spots: &[&'static [u8]]) -> Case {
        self.spots = spots.to_vec();
        self
    }

    /// Строка «по стандарту»: свои краски `own` вместо замера gs `spots`.
    fn standard(mut self, own: &[&'static [u8]]) -> Case {
        self.class = Class::Std;
        self.own_spots = Some(own.to_vec());
        self
    }

    fn drop(mut self) -> Case {
        self.drop = true;
        self
    }

    /// Ожидание W/E: разделы сводки gs со `stream inherited a resource`.
    fn sections(mut self, sections: Sections) -> Case {
        self.inherited = Some(sections);
        self
    }

    /// Ожидаемое предупреждение в потоке `object` у первой позиции `needle`.
    fn note(
        mut self,
        code: &'static str,
        text: &'static str,
        object: u32,
        needle: Option<&'static [u8]>,
    ) -> Case {
        self.notes.push(Note {
            code,
            text,
            object,
            needle,
        });
        self
    }

    /// Поток объекта для мест предупреждений (форма, ячейка, глиф, `/AP`).
    fn stream(mut self, object: u32, data: &[u8]) -> Case {
        self.streams.push((object, data.to_vec()));
        self
    }
}

const SPOT_A: &[u8] = b"SpotA";
const SPOT_B: &[u8] = b"SpotB";
const SPOT_C: &[u8] = b"SpotC";
const SPOT_D: &[u8] = b"SpotD";

fn a() -> Vec<u8> {
    sep("SpotA", "0 1 0 0")
}
fn b() -> Vec<u8> {
    sep("SpotB", "1 0 0 0")
}
fn c() -> Vec<u8> {
    sep("SpotC", "0 0 1 0")
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// `/ColorSpace <</CSA … /CSB … /CSC …>>`.
fn cs() -> Vec<u8> {
    cat(&[
        b"/ColorSpace <</CSA ",
        &a(),
        b" /CSB ",
        &b(),
        b" /CSC ",
        &c(),
        b">>",
    ])
}

fn res(inner: &[u8]) -> Vec<u8> {
    cat(&[b"<<", inner, b">>"])
}

const FILL: &[u8] = b"/CSA cs 1 scn 10 10 30 30 re f\n";
const OCPROPS: &[u8] = b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>";
const OCG: &[u8] = b"<</Type /OCG /Name (L)>>";

fn sh(space: &[u8]) -> Vec<u8> {
    cat(&[
        b"<</ShadingType 2 /ColorSpace ",
        space,
        b" /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>",
    ])
}

fn image(space: &[u8], extra: &[u8]) -> Vec<u8> {
    stream(
        &cat(&[
            b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8",
            extra,
            b" /ColorSpace ",
            space,
        ]),
        b"\x00\x80\xc0\xff",
    )
}

fn tiling(paint: u8, resources: &[u8], body: &[u8], extra: &[u8]) -> Vec<u8> {
    stream(
        &cat(&[
            format!("/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10")
                .as_bytes(),
            extra,
            b" /Resources ",
            resources,
        ]),
        body,
    )
}

/// Шрифт Type 3 (объект 14) с глифом `g` (объект 15) на коде 65.
fn t3(glyph: &[u8], resources: &[u8], matrix: &str) -> Vec<(u32, Vec<u8>)> {
    vec![
        (
            14,
            cat(&[
                format!(
                    "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [{matrix}] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources "
                )
                .as_bytes(),
                resources,
                b">>",
            ]),
        ),
        (15, stream(b"", glyph)),
    ]
}

const MATRIX: &str = "0.001 0 0 0.001 0 0";
const D0: &[u8] = b"1000 0 d0 /CSA cs 1 scn 0 0 800 800 re f";
const D1: &[u8] = b"1000 0 0 0 800 800 d1 /CSA cs 1 scn 0 0 800 800 re f";

/// DeviceN с функцией типа 4 (объект 13).
fn devn(names: &[&str], attributes: &[u8]) -> (Vec<u8>, (u32, Vec<u8>)) {
    let n = names.len();
    let domain = "0 1 ".repeat(n);
    let pops = vec!["pop"; n].join(" ");
    let function = stream(
        format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]").as_bytes(),
        format!("{{{pops} 0 0 0 0}}").as_bytes(),
    );
    let names = names
        .iter()
        .map(|name| format!("/{name}"))
        .collect::<Vec<_>>()
        .join(" ");
    let space = cat(&[
        format!("[/DeviceN [{names}] /DeviceCMYK 13 0 R").as_bytes(),
        attributes,
        b"]",
    ]);
    (space, (13, function))
}

fn annot(flags: u32, ap: u32, extra: &[u8]) -> Vec<u8> {
    cat(&[
        format!(
            "<</Type /Annot /Subtype /Square /Rect [10 10 40 40] /F {flags} /AP <</N {ap} 0 R>>"
        )
        .as_bytes(),
        extra,
        b">>",
    ])
}

fn ap_form(resources: &[u8], body: &[u8]) -> Vec<u8> {
    stream(
        &cat(&[
            b"/Type /XObject /Subtype /Form /BBox [0 0 30 30] /Resources ",
            resources,
        ]),
        body,
    )
}

/// К1: какие плашки gs ставит на пластины `tiffsep`.
pub fn k1() -> Vec<Case> {
    use Class::*;
    let t = "К1";
    let base = || res(&cs());
    let mut all = vec![
        Case::new(
            "declared_only",
            t,
            Page::new(b"0 0 0 1 k 10 10 30 30 re f", &base()),
            One,
        ),
        Case::new(
            "cs_only",
            t,
            Page::new(b"/CSA cs 1 scn 0 0 0 1 k 10 10 30 30 re f", &base()),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "cs_only_n",
            t,
            Page::new(b"/CSA cs 1 scn 10 10 30 30 re n", &base()),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "cs_in_unrun_q",
            t,
            Page::new(b"q /CSA cs Q 0 0 0 1 k 10 10 30 30 re f", &base()),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "sc_gray_after_sep",
            t,
            Page::new(b"/CSA cs /DeviceGray cs 0 g 10 10 30 30 re f", &base()),
            One,
        )
        .spots(&[SPOT_A]),
        // Как в `inks.py`, с лишним `1 1 m`: цвет внутри построения пути — класс 2.
        Case::new(
            "clipped_out",
            t,
            Page::new(
                b"0 0 1 1 re W n 1 1 m /CSA cs 1 scn 50 50 30 30 re f",
                &base(),
            ),
            Two,
        )
        .spots(&[SPOT_A])
        .note(
            "pdf.content",
            "cs inside path construction",
            4,
            Some(b"/CSA cs"),
        ),
        Case::new(
            "tint0",
            t,
            Page::new(b"/CSA cs 0 scn 10 10 30 30 re f", &base()),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "offpage",
            t,
            Page::new(b"/CSA cs 1 scn 500 500 30 30 re f", &base()),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "singular_cm_fill",
            t,
            Page::new(
                b"q 0 0 0 0 0 0 cm /CSA cs 1 scn 10 10 30 30 re f Q",
                &base(),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "stroke_only",
            t,
            Page::new(b"/CSA CS 1 SCN 4 w 10 10 30 30 re S", &base()),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "order_ba",
            t,
            Page::new(
                b"/CSB cs 1 scn 10 10 30 30 re f /CSA cs 1 scn 50 50 30 30 re f",
                &base(),
            ),
            One,
        )
        .spots(&[SPOT_B, SPOT_A]),
        Case::new(
            "order_rev_res",
            t,
            Page::new(
                b"/CSA cs 1 scn 10 10 30 30 re f /CSB cs 1 scn 50 50 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</CSC ",
                    &c(),
                    b" /CSB ",
                    &b(),
                    b" /CSA ",
                    &a(),
                    b">>",
                ])),
            ),
            One,
        )
        .spots(&[SPOT_A, SPOT_B]),
        Case::new(
            "same_name_two_alt",
            t,
            Page::new(
                b"/CSA cs 1 scn 10 10 30 30 re f /CSA2 cs 1 scn 50 50 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</CSA ",
                    &a(),
                    b" /CSA2 ",
                    &sep("SpotA", "1 1 0 0"),
                    b">>",
                ])),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "sc_separation",
            t,
            Page::new(b"/CSA cs 1 sc 10 10 30 30 re f", &base()),
            Two,
        )
        .spots(&[SPOT_A])
        .note("pdf.content", "sc in space Separation", 4, Some(b"1 sc")),
        Case::new(
            "indexed_sep",
            t,
            Page::new(
                b"/IX cs 1 sc 10 10 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</IX [/Indexed ",
                    &a(),
                    b" 1 <00ff>]>>",
                ])),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "sep_name_escape",
            t,
            Page::new(
                b"/CSX cs 1 scn 10 10 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</CSX ",
                    &sep("Spot#20X", "0 1 0 0"),
                    b">>",
                ])),
            ),
            One,
        )
        .spots(&[b"Spot X"]),
        Case::new(
            "sep_cyrillic",
            t,
            Page::new(
                b"/CSX cs 1 scn 10 10 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</CSX ",
                    &sep("\u{41f}\u{430}\u{43d}\u{442}\u{43e}\u{43d}", "0 1 0 0"),
                    b">>",
                ])),
            ),
            One,
        )
        .spots(&["\u{41f}\u{430}\u{43d}\u{442}\u{43e}\u{43d}".as_bytes()]),
        // Separation с пустым именем — краска по стандарту (S1-50 Ц5а), gs её краской не
        // считает: строка `sep_empty_name` ушла в `rules.rs` (`none_prefix_names_are_inks`).
    ];
    for (name, colorant, spots) in [
        ("sep_All", "All", &[][..]),
        ("sep_None", "None", &[][..]),
        ("sep_Cyan", "Cyan", &[][..]),
        ("sep_Black", "Black", &[][..]),
        ("sep_cyan", "cyan", &[&b"cyan"[..]][..]),
        ("sep_black", "black", &[&b"black"[..]][..]),
    ] {
        all.push(
            Case::new(
                name,
                t,
                Page::new(
                    b"/CSX cs 0.5 scn 10 10 30 30 re f",
                    &res(&cat(&[
                        b"/ColorSpace <</CSX ",
                        &sep(colorant, "0 1 0 0"),
                        b">>",
                    ])),
                ),
                One,
            )
            .spots(spots),
        );
    }
    // DeviceN.
    for (name, names, spots, class) in [
        (
            "devn_two",
            &["SpotA", "SpotB"][..],
            &[SPOT_A, SPOT_B][..],
            One,
        ),
        ("devn_none", &["SpotA", "None"][..], &[SPOT_A][..], One),
        ("devn_cyan", &["Cyan", "SpotA"][..], &[SPOT_A][..], One),
        ("devn_dup", &["SpotA", "SpotA"][..], &[SPOT_A][..], Two),
    ] {
        let (space, function) = devn(names, b"");
        let mut case = Case::new(
            name,
            t,
            Page::new(
                b"/DN cs 1 1 scn 10 10 30 30 re f",
                &res(&cat(&[b"/ColorSpace <</DN ", &space, b">>"])),
            )
            .objs(&[function]),
            class,
        )
        .spots(spots);
        if class == Two {
            case = case.note("pdf.content", "repeated colourant name", 4, Some(b"/DN cs"));
        }
        all.push(case);
    }
    // Формы.
    let form_a = form(FILL, Some(&base()), b"");
    all.extend([
        Case::new(
            "form_unused",
            t,
            Page::new(b"0 0 0 1 k 10 10 30 30 re f", b"<</XObject <</Fm1 10 0 R>>>>")
                .obj(10, &form_a),
            One,
        ),
        Case::new(
            "form_used",
            t,
            Page::new(b"/Fm1 Do", b"<</XObject <</Fm1 10 0 R>>>>").obj(10, &form_a),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "form_bbox_offpage",
            t,
            Page::new(b"/Fm1 Do", b"<</XObject <</Fm1 10 0 R>>>>").obj(
                10,
                &stream(
                    &cat(&[b"/Type /XObject /Subtype /Form /BBox [500 500 600 600] /Resources ", &base()]),
                    FILL,
                ),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "form_clipped",
            t,
            Page::new(b"0 0 1 1 re W n /Fm1 Do", b"<</XObject <</Fm1 10 0 R>>>>")
                .obj(10, &form_a),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "form_singular",
            t,
            Page::new(b"q 0 0 0 0 0 0 cm /Fm1 Do Q", b"<</XObject <</Fm1 10 0 R>>>>")
                .obj(10, &form_a),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "zero_bbox_form",
            t,
            Page::new(b"/Fm1 Do", b"<</XObject <</Fm1 10 0 R>>>>").obj(
                10,
                &stream(
                    &cat(&[b"/Type /XObject /Subtype /Form /BBox [0 0 0 100] /Resources ", &base()]),
                    FILL,
                ),
            ),
            A,
        )
        .note("pdf.content", "BBox of zero width", 4, Some(b"/Fm1 Do")),
        Case::new(
            "zero_bbox_pattern",
            t,
            Page::new(b"/Pattern cs /P1 scn 10 10 30 30 re f", b"<</Pattern <</P1 12 0 R>>>>")
                .obj(
                    12,
                    &stream(
                        &cat(&[b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 0 10] /XStep 10 /YStep 10 /Resources ", &base()]),
                        b"/CSA cs 1 scn 0 0 5 5 re f",
                    ),
                ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "form_no_resources",
            t,
            Page::new(b"/Fm1 Do", &res(&cat(&[&cs(), b" /XObject <</Fm1 10 0 R>>"])))
                .obj(10, &form(FILL, None, b"")),
            A,
        )
        .spots(&[SPOT_A])
        .stream(10, FILL)
        .note("pdf.content", "takes the page resources", 10, Some(b"/CSA cs")),
        // Замер `measurements.md` («нет, не нарисовано») снят с файла, где у страницы два
        // ключа /XObject и gs не нашёл саму форму; на чистом файле gs берёт /CSA
        // страницы (`method/res.py`).
        Case::new(
            "form_res_missing_name",
            t,
            Page::new(b"/Fm1 Do", &res(&cat(&[&cs(), b" /XObject <</Fm1 10 0 R>>"])))
                .obj(10, &form(FILL, Some(b"<<>>"), b"")),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(10, FILL)
        .note("pdf.gs_accepted", "taken from the calling stream", 10, Some(b"/CSA cs")),
        Case::new(
            "form_nested_inherit",
            t,
            Page::new(b"/Fo Do", &res(&cat(&[&cs(), b" /XObject <</Fo 24 0 R>>"])))
                .obj(
                    24,
                    &form(
                        b"/Fi Do",
                        Some(&cat(&[b"<</ColorSpace <</CSA ", &b(), b">> /XObject <</Fi 25 0 R>>>>"])),
                        b"",
                    ),
                )
                .obj(25, &form(FILL, None, b"")),
            Accepted,
        )
        .spots(&[SPOT_B])
        .sections(IN_W)
        .stream(25, FILL)
        .note("pdf.gs_accepted", "resources of the calling stream", 25, Some(b"/CSA cs")),
    ]);
    all.extend(missing_names());
    // Изображения и шейдинги.
    let xo = |inner: &[u8]| res(&cat(&[&cs(), b" /XObject <<", inner, b">>"]));
    all.extend([
        Case::new(
            "image_sep",
            t,
            Page::new(b"q 30 0 0 30 10 10 cm /Im1 Do Q", &xo(b"/Im1 11 0 R"))
                .obj(11, &image(&a(), b"")),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "image_with_smask",
            t,
            Page::new(b"q 30 0 0 30 10 10 cm /Im3 Do Q", &xo(b"/Im3 21 0 R"))
                .obj(21, &image(&a(), b" /SMask 19 0 R"))
                .obj(19, &image(b"/DeviceGray", b"")),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "imagemask_spot",
            t,
            Page::new(b"/CSA cs 1 scn q 30 0 0 30 10 10 cm /Im1 Do Q", &xo(b"/Im1 11 0 R"))
                .obj(
                    11,
                    &stream(
                        b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 1 /ImageMask true",
                        b"\x40\x80",
                    ),
                ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "inline_sep",
            t,
            Page::new(
                b"q 30 0 0 30 10 10 cm BI /W 2 /H 2 /BPC 8 /CS /CSA ID \x00\x80\xc0\xff EI Q",
                &base(),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "img_clipped",
            t,
            Page::new(b"0 0 1 1 re W n q 30 0 0 30 50 50 cm /Im1 Do Q", &xo(b"/Im1 11 0 R"))
                .obj(11, &image(&a(), b"")),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "image_unused",
            t,
            Page::new(b"0 0 0 1 k 10 10 30 30 re f", &xo(b"/Im1 11 0 R")).obj(11, &image(&a(), b"")),
            One,
        ),
        Case::new(
            "sh_op",
            t,
            Page::new(b"q 10 10 30 30 re W n /Sh1 sh Q", &res(&cat(&[b"/Shading <</Sh1 ", &sh(&a()), b">>"]))),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "sh_unused",
            t,
            Page::new(b"0 0 0 1 k 10 10 30 30 re f", &res(&cat(&[b"/Shading <</Sh1 ", &sh(&a()), b">>"]))),
            One,
        ),
        Case::new(
            "sh_pattern",
            t,
            Page::new(
                b"/Pattern cs /P1 scn 10 10 30 30 re f",
                &res(&cat(&[b"/Pattern <</P1 <</PatternType 2 /Shading ", &sh(&a()), b">>>>"])),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "sh_pattern_unused",
            t,
            Page::new(
                b"0 0 0 1 k 10 10 30 30 re f",
                &res(&cat(&[b"/Pattern <</P1 <</PatternType 2 /Shading ", &sh(&a()), b">>>>"])),
            ),
            One,
        ),
        // Р: В1 — паттерн-шейдинг ставит пространство при scn.
        Case::new(
            "shpat_set_nofill",
            t,
            Page::new(
                b"/Pattern cs /P1 scn 0 0 0 1 k 10 10 30 30 re f",
                &res(&cat(&[b"/Pattern <</P1 <</PatternType 2 /Shading ", &sh(&a()), b">>>>"])),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "shpat_set_nostroke",
            t,
            Page::new(
                b"/Pattern CS /P1 SCN 0 0 0 1 k 10 10 30 30 re f",
                &res(&cat(&[b"/Pattern <</P1 <</PatternType 2 /Shading ", &sh(&a()), b">>>>"])),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "shpat_set_hidden",
            t,
            Page::new(
                b"/OC /oc1 BDC /Pattern cs /P1 scn EMC 0 0 0 1 k 10 10 30 30 re f",
                &res(&cat(&[
                    b"/Pattern <</P1 <</PatternType 2 /Shading ",
                    &sh(&a()),
                    b">>>> /Properties <</oc1 20 0 R>>",
                ])),
            )
            .obj(20, OCG)
            .catalog_extra(OCPROPS),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "shpat_in_uncolored_cell",
            t,
            Page::new(
                b"/PCS cs 1 /P2 scn 10 10 30 30 re f",
                &res(&cat(&[b"/ColorSpace <</PCS [/Pattern /DeviceGray]>> /Pattern <</P2 22 0 R>>"])),
            )
            .obj(
                22,
                &tiling(
                    2,
                    &res(&cat(&[b"/Pattern <</P1 <</PatternType 2 /Shading ", &sh(&a()), b">>>>"])),
                    b"/Pattern cs /P1 scn 0 0 5 5 re f",
                    b"",
                ),
            ),
            Two,
        )
        .spots(&[SPOT_A])
        .stream(22, b"/Pattern cs /P1 scn 0 0 5 5 re f")
        .note("pdf.content", "uncoloured pattern", 22, Some(b"/Pattern cs"))
        .note("pdf.content", "uncoloured pattern", 22, Some(b"/P1 scn")),
    ]);
    // Плиточные паттерны.
    let colored = tiling(1, &base(), b"/CSA cs 1 scn 0 0 5 5 re f", b"");
    let pat = || b"<</Pattern <</P1 12 0 R>>>>".to_vec();
    all.extend([
        Case::new(
            "pattern_colored",
            t,
            Page::new(b"/Pattern cs /P1 scn 10 10 30 30 re f", &pat()).obj(12, &colored),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "pattern_colored_stroke",
            t,
            Page::new(b"/Pattern CS /P1 SCN 4 w 10 10 30 30 re S", &pat()).obj(12, &colored),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "pattern_colored_set_only",
            t,
            Page::new(b"/Pattern cs /P1 scn 0 0 0 1 k 10 10 30 30 re f", &pat()).obj(12, &colored),
            One,
        ),
        Case::new(
            "pattern_colored_unused",
            t,
            Page::new(b"0 0 0 1 k 10 10 30 30 re f", &pat()).obj(12, &colored),
            One,
        ),
        Case::new(
            "pattern_colored_clipped",
            t,
            Page::new(b"0 0 1 1 re W n /Pattern cs /P1 scn 50 50 30 30 re f", &pat())
                .obj(12, &colored),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "pattern_uncolored",
            t,
            Page::new(
                b"/PCS cs 1 /P1 scn 10 10 30 30 re f",
                &res(&cat(&[b"/ColorSpace <</PCS [/Pattern ", &a(), b"]>> /Pattern <</P1 12 0 R>>"])),
            )
            .obj(12, &tiling(2, b"<<>>", b"0 0 5 5 re f", b"")),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "pattern_unc_colorop",
            t,
            Page::new(
                b"/PCS cs 1 /P2 scn 10 10 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</PCS [/Pattern ",
                    &a(),
                    b"] /CSB ",
                    &b(),
                    b">> /Pattern <</P2 22 0 R>>",
                ])),
            )
            .obj(
                22,
                &tiling(
                    2,
                    &res(&cat(&[b"/ColorSpace <</CSB ", &b(), b">>"])),
                    b"/CSB cs 1 scn 0 0 5 5 re f",
                    b"",
                ),
            ),
            Two,
        )
        .spots(&[SPOT_A, SPOT_B])
        .stream(22, b"/CSB cs 1 scn 0 0 5 5 re f")
        .note("pdf.content", "uncoloured pattern", 22, Some(b"/CSB cs")),
        // PT1: паттерн разрешается в ресурсах потока, где стоит scn.
        Case::new(
            "pt1_pattern_at_scn",
            t,
            Page::new(
                b"/Pattern cs /P1 scn /F Do",
                &res(&cat(&[b"/Pattern <</P1 12 0 R>> /XObject <</F 30 0 R>>"])),
            )
            .obj(12, &colored)
            .obj(
                30,
                &form(
                    b"10 10 30 30 re f",
                    Some(b"<</Pattern <</P1 31 0 R>>>>"),
                    b"",
                ),
            )
            .obj(
                31,
                &tiling(
                    1,
                    &res(&cat(&[b"/ColorSpace <</CSB ", &b(), b">>"])),
                    b"/CSB cs 1 scn 0 0 5 5 re f",
                    b"",
                ),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "xstep0",
            t,
            Page::new(b"/Pattern cs /P1 scn 10 10 30 30 re f", &pat()).obj(
                12,
                &stream(
                    &cat(&[b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 0 /YStep 10 /Resources ", &base()]),
                    b"/CSA cs 1 scn 0 0 5 5 re f",
                ),
            ),
            G,
        )
        .note("pdf.gs_repair", "/XStep", 4, None),
    ]);
    // Type 3.
    let fonts = |glyph: &[u8], matrix: &str| t3(glyph, &base(), matrix);
    let text = |content: &[u8], glyph: &[u8], matrix: &str| {
        Page::new(content, &res(&cat(&[&cs(), b" /Font <</T3 14 0 R>>"])))
            .objs(&fonts(glyph, matrix))
    };
    all.extend([
        Case::new(
            "t3_d0",
            t,
            text(b"0 0 0 1 k BT /T3 20 Tf 10 10 Td (A) Tj ET", D0, MATRIX),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "t3_clipped",
            t,
            text(b"0 0 1 1 re W n 0 0 0 1 k BT /T3 20 Tf 50 50 Td (A) Tj ET", D0, MATRIX),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "t3_offpage",
            t,
            text(b"0 0 0 1 k BT /T3 20 Tf 500 500 Td (A) Tj ET", D0, MATRIX),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "t3_tr3",
            t,
            text(b"0 0 0 1 k BT 3 Tr /T3 20 Tf 10 10 Td (A) Tj ET", D0, MATRIX),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "t3_tr7",
            t,
            text(b"0 0 0 1 k BT 7 Tr /T3 20 Tf 10 10 Td (A) Tj ET", D0, MATRIX),
            // Бриф S1-18, Р10: глиф Type 3 в обтравку не идёт; обтравки без глифов нет
            // (ISO 32000-1 §9.3.6; gs — пустая, `research/25` §11.3; решение Ильи
            // 2026-11-29 «стандарт сильнее gs»).
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "t3_unused",
            t,
            text(b"0 0 0 1 k 10 10 30 30 re f", D0, MATRIX),
            One,
        ),
        Case::new(
            "t3_d1",
            t,
            text(b"0 0 0 1 k BT /T3 20 Tf 10 10 Td (A) Tj ET", D1, MATRIX),
            A,
        )
        .stream(15, D1)
        .note("pdf.content", "d1 glyph has no effect", 15, Some(b"/CSA cs")),
        Case::new(
            "t3_size0",
            t,
            text(b"0 0 0 1 k BT /T3 0 Tf 10 10 Td (A) Tj ET", D0, MATRIX),
            G,
        )
        .note("pdf.gs_repair", "font size 0", 4, Some(b"(A) Tj")),
        Case::new(
            "t3_tz0",
            t,
            text(b"0 0 0 1 k BT /T3 20 Tf 0 Tz 10 10 Td (A) Tj ET", D0, MATRIX),
            G,
        )
        .note("pdf.gs_repair", "Tz 0", 4, Some(b"(A) Tj")),
        Case::new(
            "t3_degenerate_matrix",
            t,
            text(b"0 0 0 1 k BT /T3 20 Tf 10 10 Td (A) Tj ET", D0, "0 0 0 0 0 0"),
            G,
        )
        .spots(&[SPOT_A])
        .note("pdf.gs_repair", "degenerate Type 3 /FontMatrix", 4, Some(b"(A) Tj")),
        Case::new(
            "sh_singular",
            t,
            Page::new(b"q 0 0 0 0 0 0 cm /Sh1 sh Q", &res(&cat(&[b"/Shading <</Sh1 ", &sh(&a()), b">>"]))),
            G,
        )
        .spots(&[SPOT_A])
        .note("pdf.gs_repair", "degenerate CTM", 4, Some(b"/Sh1 sh")),
        Case::new(
            "image_width0",
            t,
            Page::new(b"q 30 0 0 30 10 10 cm /Im1 Do Q", &xo(b"/Im1 11 0 R")).obj(
                11,
                &stream(
                    &cat(&[b"/Type /XObject /Subtype /Image /Width 0 /Height 2 /BitsPerComponent 8 /ColorSpace ", &a()]),
                    b"\x00\x80\xc0\xff",
                ),
            ),
            G,
        )
        .spots(&[SPOT_A])
        .note("pdf.gs_repair", "/Width 0", 4, Some(b"/Im1 Do")),
    ]);
    // Аннотации.
    let ap = ap_form(&base(), b"/CSA cs 1 scn 0 0 30 30 re f");
    let page_with = |annotation: Vec<u8>| {
        Page::new(b"0 0 0 1 k 50 50 10 10 re f", b"<<>>")
            .obj(16, &annotation)
            .obj(17, &ap)
            .page_extra(b" /Annots [16 0 R]")
    };
    all.extend([
        Case::new("annot_print", t, page_with(annot(4, 17, b"")), One).spots(&[SPOT_A]),
        Case::new("annot_noprint", t, page_with(annot(0, 17, b"")), One),
        Case::new("annot_hidden", t, page_with(annot(6, 17, b"")), One),
        // Бриф S1-21, Р2: `/OC` аннотации — по §8.11.3.3, аннотация выключенного слоя не
        // печатается; gs `/OC` аннотаций не читает и красит `SpotA` (замер К1).
        Case::new(
            "annot_oc_off",
            t,
            page_with(annot(4, 17, b" /OC 20 0 R"))
                .obj(20, OCG)
                .catalog_extra(OCPROPS),
            OneNe,
        )
        .spots(&[SPOT_A])
        .standard(&[]),
        Case::new(
            "widget_print",
            t,
            Page::new(b"0 0 0 1 k 50 50 10 10 re f", b"<<>>")
                .obj(
                    16,
                    b"<</Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [10 10 40 40] /F 4 /AP <</N 17 0 R>>>>",
                )
                .obj(17, &ap)
                .page_extra(b" /Annots [16 0 R]")
                .catalog_extra(b" /AcroForm <</Fields [16 0 R]>>"),
            One,
        )
        .spots(&[SPOT_A]),
    ]);
    // Мягкие маски и группы.
    let smask = |group: Vec<u8>, content: &[u8], subtype: &str| {
        Page::new(
            content,
            format!("<</ExtGState <</GS1 <</SMask <</S /{subtype} /G 18 0 R>>>>>>>>").as_bytes(),
        )
        .obj(18, &group)
    };
    let group_spot = stream(
        &cat(&[b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency /CS /DeviceGray>> /Resources ", &base()]),
        b"/CSA cs 1 scn 0 0 100 100 re f",
    );
    all.extend([
        Case::new(
            "smask_spot",
            t,
            smask(group_spot.clone(), b"/GS1 gs 0 0 0 1 k 10 10 30 30 re f", "Luminosity"),
            One,
        ),
        Case::new(
            "smask_spot_nopaint",
            t,
            smask(group_spot.clone(), b"/GS1 gs", "Luminosity"),
            One,
        ),
        Case::new(
            "smask_alpha_spot",
            t,
            smask(group_spot.clone(), b"/GS1 gs 0 0 0 1 k 10 10 30 30 re f", "Alpha"),
            One,
        ),
        Case::new(
            "smask_sh_img",
            t,
            Page::new(
                b"/GS1 gs 0 0 0 1 k 10 10 30 30 re f",
                b"<</ExtGState <</GS1 <</SMask <</S /Luminosity /G 18 0 R>>>>>>>>",
            )
            .obj(
                18,
                &stream(
                    &cat(&[
                        b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency /CS /DeviceGray>> /Resources <</Shading <</Sh1 ",
                        &sh(&a()),
                        b">> /XObject <</Im1 11 0 R>>>>",
                    ]),
                    b"/Sh1 sh q 30 0 0 30 10 10 cm /Im1 Do Q",
                ),
            )
            .obj(11, &image(&a(), b"")),
            One,
        ),
        // KEY1: форма со SpotA сначала в группе маски, затем на странице.
        Case::new(
            "key1_mask_then_page",
            t,
            Page::new(
                b"/GS1 gs 0 0 0 1 k 10 10 30 30 re f /GS0 gs /F Do",
                b"<</ExtGState <</GS1 <</SMask <</S /Luminosity /G 18 0 R>>>> /GS0 <</SMask /None>>>> /XObject <</F 10 0 R>>>>",
            )
            .obj(
                18,
                &stream(
                    b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency /CS /DeviceGray>> /Resources <</XObject <</F 10 0 R>>>>",
                    b"/F Do",
                ),
            )
            .obj(10, &form_a),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "group_spot",
            t,
            Page::new(b"/Fm1 Do", b"<</XObject <</Fm1 19 0 R>>>>").obj(
                19,
                &stream(
                    &cat(&[b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency /I true>> /Resources ", &base()]),
                    FILL,
                ),
            ),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "page_group_spot",
            t,
            Page::new(FILL, &base()).page_extra(b" /Group <</S /Transparency /CS /DeviceCMYK>>"),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "ca_spot",
            t,
            Page::new(
                &cat(&[b"/GS1 gs ", FILL]),
                &res(&cat(&[&cs(), b" /ExtGState <</GS1 <</ca 0.5>>>>"])),
            ),
            One,
        )
        .spots(&[SPOT_A]),
    ]);
    // KEY2: форма с (A) Tj унаследованным Type 3 — при Tf 0, затем Tf 20.
    let key2 = |content: &[u8]| {
        Page::new(
            content,
            &res(&cat(&[b"/Font <</T3 14 0 R>> /XObject <</F 30 0 R>>"])),
        )
        .objs(&t3(
            b"1000 0 d0 /CSB cs 1 scn 0 0 800 800 re f",
            &res(&cat(&[b"/ColorSpace <</CSB ", &b(), b">>"])),
            MATRIX,
        ))
        .obj(30, &form(b"BT 10 10 Td (A) Tj ET", Some(b"<<>>"), b""))
    };
    all.extend([
        Case::new(
            "key2_size0_then_20",
            t,
            key2(b"BT /T3 0 Tf ET /F Do BT /T3 20 Tf ET /F Do"),
            G,
        )
        .spots(&[SPOT_B])
        .stream(30, b"BT 10 10 Td (A) Tj ET")
        .note("pdf.gs_repair", "font size 0", 30, Some(b"(A) Tj")),
        Case::new("key2b_size0_only", t, key2(b"BT /T3 0 Tf ET /F Do"), G)
            .stream(30, b"BT 10 10 Td (A) Tj ET")
            .note("pdf.gs_repair", "font size 0", 30, Some(b"(A) Tj")),
    ]);
    all.extend(hidden());
    all
}

/// Имя, которого нет в ресурсах потока (`method/res.py`, `res2.py`): gs ищет его у
/// вызывающих потоков; форма — `stream inherited a resource` (с S1-22 — Гп, решение
/// 2026-11-28), ячейка, глиф Type 3 и `/AP` — молча (2).
fn missing_names() -> Vec<Case> {
    use Class::*;
    let t = "К1 ресурсы";
    let form_called = |content: &[u8], resources: &[u8], objects: Vec<(u32, Vec<u8>)>| {
        Page::new(content, resources).objs(&objects)
    };
    let missing = || form(FILL, Some(b"<<>>"), b"");
    let a_only = || res(&cat(&[b"/ColorSpace <</CSA ", &a(), b">>"]));
    let mut all = vec![
        Case::new(
            "missing_cs_category",
            t,
            form_called(
                b"/Fm1 Do",
                &res(&cat(&[&cs(), b" /XObject <</Fm1 10 0 R>>"])),
                vec![(10, form(FILL, Some(b"<</ColorSpace <<>>>>"), b""))],
            ),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(10, FILL)
        .note(
            "pdf.gs_accepted",
            "taken from the calling stream",
            10,
            Some(b"/CSA cs"),
        ),
        Case::new(
            "missing_nested_takes_caller",
            t,
            form_called(
                b"/Fo Do",
                &res(&cat(&[&cs(), b" /XObject <</Fo 24 0 R>>"])),
                vec![
                    (
                        24,
                        form(
                            b"/Fi Do",
                            Some(&cat(&[
                                b"<</ColorSpace <</CSA ",
                                &b(),
                                b">> /XObject <</Fi 25 0 R>>>>",
                            ])),
                            b"",
                        ),
                    ),
                    (25, missing()),
                ],
            ),
            Accepted,
        )
        .spots(&[SPOT_B])
        .sections(IN_W)
        .stream(25, FILL)
        .note(
            "pdf.gs_accepted",
            "taken from the calling stream",
            25,
            Some(b"/CSA cs"),
        ),
        Case::new(
            "missing_nowhere",
            t,
            form_called(
                b"/Fm1 Do",
                b"<</XObject <</Fm1 10 0 R>>>>",
                vec![(10, missing())],
            ),
            G,
        )
        .stream(10, FILL)
        .note("pdf.gs_repair", "not found", 10, Some(b"/CSA cs")),
        Case::new("missing_on_page", t, Page::new(FILL, b"<<>>"), G).note(
            "pdf.gs_repair",
            "not found",
            4,
            Some(b"/CSA cs"),
        ),
        Case::new(
            "missing_form_do",
            t,
            form_called(
                b"/Fm1 Do",
                &res(&cat(&[&cs(), b" /XObject <</Fm1 10 0 R /Fm2 26 0 R>>"])),
                vec![
                    (10, form(b"/Fm2 Do", Some(b"<<>>"), b"")),
                    (26, form(FILL, Some(&res(&cs())), b"")),
                ],
            ),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(10, b"/Fm2 Do")
        .note(
            "pdf.gs_accepted",
            "taken from the calling stream",
            10,
            Some(b"/Fm2 Do"),
        ),
        Case::new(
            "missing_ext_gstate",
            t,
            form_called(
                b"/Fm1 Do",
                &res(&cat(&[
                    &cs(),
                    b" /ExtGState <</G1 <</CA 0.5>>>> /XObject <</Fm1 10 0 R>>",
                ])),
                vec![(10, form(&cat(&[b"/G1 gs ", FILL]), Some(&res(&cs())), b""))],
            ),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(10, &cat(&[b"/G1 gs ", FILL]))
        .note(
            "pdf.gs_accepted",
            "taken from the calling stream",
            10,
            Some(b"/G1 gs"),
        ),
    ];
    let cell = b"/CSA cs 1 scn 0 0 5 5 re f";
    all.extend([
        Case::new(
            "missing_in_cell",
            t,
            Page::new(
                b"/Pattern cs /P1 scn 10 10 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</CSA ",
                    &a(),
                    b">> /Pattern <</P1 12 0 R>>",
                ])),
            )
            .obj(12, &tiling(1, b"<<>>", cell, b"")),
            Two,
        )
        .spots(&[SPOT_A])
        .stream(12, cell)
        .note("pdf.content", "gs is silent", 12, Some(b"/CSA cs")),
        Case::new(
            "missing_in_glyph",
            t,
            Page::new(
                b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET",
                &res(&cat(&[
                    b"/ColorSpace <</CSA ",
                    &a(),
                    b">> /Font <</T3 14 0 R>>",
                ])),
            )
            .objs(&t3(D0, b"<<>>", MATRIX)),
            Two,
        )
        .spots(&[SPOT_A])
        .stream(15, D0)
        .note("pdf.content", "gs is silent", 15, Some(b"/CSA cs")),
        Case::new(
            "missing_in_appearance",
            t,
            Page::new(b"0 g 50 50 10 10 re f", &a_only())
                .obj(16, &annot(4, 17, b""))
                .obj(17, &ap_form(b"<<>>", b"/CSA cs 1 scn 0 0 30 30 re f"))
                .page_extra(b" /Annots [16 0 R]"),
            Two,
        )
        .spots(&[SPOT_A])
        .stream(17, b"/CSA cs 1 scn 0 0 30 30 re f")
        .note("pdf.content", "gs is silent", 17, Some(b"/CSA cs")),
        Case::new(
            "missing_form_in_cell",
            t,
            Page::new(
                b"/Pattern cs /P1 scn 10 10 30 30 re f",
                &res(&cat(&[
                    b"/ColorSpace <</CSA ",
                    &a(),
                    b">> /Pattern <</P1 12 0 R>>",
                ])),
            )
            .obj(
                12,
                &tiling(
                    1,
                    &res(&cat(&[
                        b"/ColorSpace <</CSA ",
                        &b(),
                        b">> /XObject <</F 30 0 R>>",
                    ])),
                    b"/F Do",
                    b"",
                ),
            )
            .obj(30, &form(cell, Some(b"<<>>"), b"")),
            Accepted,
        )
        .spots(&[SPOT_B])
        .sections(IN_W)
        .stream(30, cell)
        .note(
            "pdf.gs_accepted",
            "taken from the calling stream",
            30,
            Some(b"/CSA cs"),
        ),
    ]);
    all
}

/// К1, «Скрытое содержимое» и «Стек marked content».
fn hidden() -> Vec<Case> {
    use Class::*;
    let t = "К1";
    let form_a = form(FILL, Some(&res(&cs())), b"");
    let resources = || {
        res(&cat(&[
            &cs(),
            b" /Properties <</oc1 20 0 R>> /XObject <</Fm1 10 0 R /Im1 11 0 R /Im2 12 0 R>> /Shading <</Sh1 ",
            &sh(&a()),
            b">> /Pattern <</P1 13 0 R>> /Font <</T3 14 0 R>>",
        ]))
    };
    let page = |content: &[u8]| {
        Page::new(content, &resources())
            .obj(20, OCG)
            .obj(10, &form_a)
            .obj(11, &image(&a(), b""))
            .obj(12, &image(&a(), b" /OC 20 0 R"))
            .obj(
                13,
                &tiling(1, &res(&cs()), b"/CSA cs 1 scn 0 0 5 5 re f", b""),
            )
            .objs(&t3(D0, &res(&cs()), MATRIX))
            .catalog_extra(OCPROPS)
    };
    let hide = |inner: &[u8]| cat(&[b"/OC /oc1 BDC ", inner, b" EMC"]);
    let mut all = vec![
        Case::new("oc_hidden_fill", t, page(&hide(FILL)), One).spots(&[SPOT_A]),
        Case::new(
            "oc_hidden_cs_then_fill",
            t,
            page(b"/OC /oc1 BDC /CSA cs 1 scn EMC 0 0 0 1 k 10 10 30 30 re f"),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "oc_hidden_cs_fill_after",
            t,
            page(b"/OC /oc1 BDC /CSA cs 1 scn EMC 10 10 30 30 re f"),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new("oc_hidden_form", t, page(&hide(b"/Fm1 Do")), One).spots(&[SPOT_A]),
        Case::new(
            "hid_image",
            t,
            page(&hide(b"q 30 0 0 30 10 10 cm /Im1 Do Q")),
            One,
        ),
        Case::new("hid_sh", t, page(&hide(b"/Sh1 sh")), One),
        Case::new(
            "hid_pattern",
            t,
            page(&hide(b"/Pattern cs /P1 scn 10 10 30 30 re f")),
            One,
        ),
        Case::new(
            "hid_t3",
            t,
            page(&hide(b"0 0 0 1 k BT /T3 20 Tf 10 10 Td (A) Tj ET")),
            One,
        ),
        Case::new(
            "hid_inline",
            t,
            page(&hide(
                b"q 30 0 0 30 10 10 cm BI /W 2 /H 2 /BPC 8 /CS /CSA ID \x00\x80\xc0\xff EI Q",
            )),
            A,
        )
        .note("pdf.content", "hidden content", 4, Some(b"BI")),
        Case::new(
            "image_oc_off",
            t,
            page(b"q 30 0 0 30 10 10 cm /Im2 Do Q"),
            One,
        ),
        Case::new(
            "form_oc_off",
            t,
            Page::new(b"/Fm1 Do", b"<</XObject <</Fm1 10 0 R>>>>")
                .obj(20, OCG)
                .obj(10, &form(FILL, Some(&res(&cs())), b" /OC 20 0 R"))
                .catalog_extra(OCPROPS),
            One,
        ),
        Case::new(
            "ocmd_hidden",
            t,
            Page::new(
                &hide(FILL).replace_oc(),
                &res(&cat(&[
                    &cs(),
                    b" /Properties <</oc2 <</Type /OCMD /OCGs [20 0 R] /P /AllOn>>>>",
                ])),
            )
            .obj(20, OCG)
            .catalog_extra(OCPROPS),
            One,
        )
        .spots(&[SPOT_A]),
    ];
    // Скрытое внутри формы, вызванной из скрытого: изображение и sh пластин не дают.
    all.push(Case::new(
        "hid_form_image_sh",
        t,
        Page::new(
            b"/OC /oc1 BDC /Fx Do EMC",
            &res(&cat(&[
                b"/Properties <</oc1 20 0 R>> /XObject <</Fx 31 0 R>>",
            ])),
        )
        .obj(20, OCG)
        .obj(
            31,
            &form(
                b"/Sh1 sh q 30 0 0 30 10 10 cm /Im1 Do Q",
                Some(&res(&cat(&[
                    b"/Shading <</Sh1 ",
                    &sh(&a()),
                    b">> /XObject <</Im1 11 0 R>>",
                ]))),
                b"",
            ),
        )
        .obj(11, &image(&a(), b""))
        .catalog_extra(OCPROPS),
        One,
    ));
    // T7: незакрытый скрытый BDC страницы скрывает печатную аннотацию.
    let t7 = |content: &[u8]| {
        Page::new(content, b"<</Properties <</oc1 20 0 R>>>>")
            .obj(20, OCG)
            .obj(16, &annot(4, 17, b""))
            .obj(
                17,
                &ap_form(
                    &res(&cat(&[b"/ColorSpace <</CSB ", &b(), b">>"])),
                    b"/CSB cs 1 scn 0 0 30 30 re f",
                ),
            )
            .page_extra(b" /Annots [16 0 R]")
            .catalog_extra(OCPROPS)
    };
    all.extend([
        // В скрытом BDC `cs` и тогда даёт пластину: аннотация со своим `cs` — даёт.
        // Т7 у ревьюера — аннотация рисует sh; здесь — изображение, которое скрытым не
        // регистрируется.
        Case::new(
            "t7_unclosed_bdc_hides_annotation",
            t,
            Page::new(
                b"/OC /oc1 BDC 0 0 0 1 k 50 50 10 10 re f",
                b"<</Properties <</oc1 20 0 R>>>>",
            )
            .obj(20, OCG)
            .obj(16, &annot(4, 17, b""))
            .obj(
                17,
                &ap_form(
                    &res(&cat(&[b"/Shading <</Sh1 ", &sh(&b()), b">>"])),
                    b"/Sh1 sh",
                ),
            )
            .page_extra(b" /Annots [16 0 R]")
            .catalog_extra(OCPROPS),
            Two,
        )
        .note("pdf.content", "BMC/BDC without EMC", 4, None),
        Case::new(
            "t7b_closed_bdc",
            t,
            Page::new(
                b"/OC /oc1 BDC 0 0 0 1 k 50 50 10 10 re f EMC",
                b"<</Properties <</oc1 20 0 R>>>>",
            )
            .obj(20, OCG)
            .obj(16, &annot(4, 17, b""))
            .obj(
                17,
                &ap_form(
                    &res(&cat(&[b"/Shading <</Sh1 ", &sh(&b()), b">>"])),
                    b"/Sh1 sh",
                ),
            )
            .page_extra(b" /Annots [16 0 R]")
            .catalog_extra(OCPROPS),
            One,
        )
        .spots(&[SPOT_B]),
        Case::new(
            "t7c_unclosed_bdc_cs_annotation",
            t,
            t7(b"/OC /oc1 BDC 0 0 0 1 k 50 50 10 10 re f"),
            Two,
        )
        .spots(&[SPOT_B])
        .note("pdf.content", "BMC/BDC without EMC", 4, None),
    ]);
    // T8: EMC в форме закрывает BDC страницы.
    let t8_form = form(b"EMC", Some(b"<<>>"), b"");
    all.extend([
        Case::new(
            "t8_emc_in_form",
            t,
            Page::new(
                b"/OC /oc1 BDC /F Do /Sh1 sh",
                &res(&cat(&[
                    b"/Properties <</oc1 20 0 R>> /XObject <</F 30 0 R>> /Shading <</Sh1 ",
                    &sh(&a()),
                    b">>",
                ])),
            )
            .obj(20, OCG)
            .obj(30, &t8_form)
            .catalog_extra(OCPROPS),
            Two,
        )
        .spots(&[SPOT_A])
        .stream(30, b"EMC")
        .note(
            "pdf.content",
            "BMC/BDC of the calling stream",
            30,
            Some(b"EMC"),
        ),
        Case::new(
            "t8c_emc_next_part",
            t,
            Page::parts(
                &[b"/OC /oc1 BDC 0 0 0 1 k 50 50 10 10 re f", b"EMC /Sh1 sh"],
                &res(&cat(&[
                    b"/Properties <</oc1 20 0 R>> /Shading <</Sh1 ",
                    &sh(&a()),
                    b">>",
                ])),
            )
            .obj(20, OCG)
            .catalog_extra(OCPROPS),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "form_in_annot_hidden_bdc",
            t,
            Page::new(b"0 0 0 1 k 50 50 10 10 re f", b"<<>>")
                .obj(16, &annot(4, 17, b""))
                .obj(
                    17,
                    &ap_form(
                        &res(&cat(&[&cs(), b" /Properties <</oc1 20 0 R>>"])),
                        b"/OC /oc1 BDC /CSA cs 1 scn 0 0 30 30 re f EMC",
                    ),
                )
                .obj(20, OCG)
                .page_extra(b" /Annots [16 0 R]")
                .catalog_extra(OCPROPS),
            One,
        )
        .spots(&[SPOT_A]),
    ]);
    all
}

trait ReplaceOc {
    fn replace_oc(self) -> Vec<u8>;
}

impl ReplaceOc for Vec<u8> {
    /// `/oc1` → `/oc2` для строки OCMD.
    fn replace_oc(self) -> Vec<u8> {
        let text = String::from_utf8_lossy(&self).replace("/oc1", "/oc2");
        text.into_bytes()
    }
}

/// Е1: `/Colorants` и ёмкость.
pub fn e1() -> Vec<Case> {
    use Class::*;
    let t = "Е1";
    let named = |name: &str| sep(name, "0 1 0 0");
    let colorants = |names: &[&str]| {
        let entries = names
            .iter()
            .map(|name| format!("/{name} {}", String::from_utf8_lossy(&named(name))))
            .collect::<Vec<_>>()
            .join(" ");
        format!("<</Colorants <<{entries}>>>>")
    };
    let nchannel = |names: &[&str], extra: &str| {
        let entries = names
            .iter()
            .map(|name| format!("/{name} {}", String::from_utf8_lossy(&named(name))))
            .collect::<Vec<_>>()
            .join(" ");
        format!("<</Subtype /NChannel {extra} /Colorants <<{entries}>>>>")
    };
    let row = |name: &'static str,
               names: &[&str],
               attributes: String,
               extra_cs: &[u8],
               content: &[u8]| {
        let (space, function) = devn(names, format!(" {attributes}").as_bytes());
        Case::new(
            name,
            t,
            Page::new(
                content,
                &res(&cat(&[b"/ColorSpace <</DN ", &space, extra_cs, b">>"])),
            )
            .objs(&[function]),
            One,
        )
    };
    let fill_dn =
        |n: usize| format!("/DN cs {} scn 10 10 30 30 re f", vec!["1"; n].join(" ")).into_bytes();
    let mut all = vec![
        Case {
            class: G,
            ..row(
                "v1",
                &["SpotB", "SpotA"],
                colorants(&["SpotC"]),
                b"",
                &fill_dn(2),
            )
        }
        .spots(&[SPOT_C, SPOT_B])
        .drop()
        .note(
            "pdf.gs_repair",
            "beyond the page capacity",
            4,
            Some(b"/DN cs"),
        ),
        row(
            "v2",
            &["SpotB", "SpotA"],
            colorants(&["SpotC"]),
            &cat(&[b" /D ", &named("SpotD")]),
            &fill_dn(2),
        )
        .spots(&[SPOT_C, SPOT_B, SPOT_A]),
        row(
            "v3",
            &["SpotB", "SpotA"],
            colorants(&["SpotA"]),
            b"",
            &fill_dn(2),
        )
        .spots(&[SPOT_A, SPOT_B]),
        Case {
            class: G,
            ..row(
                "v4",
                &["SpotB"],
                colorants(&["SpotC", "SpotD"]),
                b"",
                &fill_dn(1),
            )
        }
        .spots(&[SPOT_C])
        .drop(),
        Case {
            class: G,
            ..row(
                "v5_nchannel",
                &["SpotB", "SpotA"],
                nchannel(&["SpotC"], ""),
                b"",
                &fill_dn(2),
            )
        }
        .spots(&[SPOT_C, SPOT_B])
        .drop(),
        row(
            "p1_order",
            &["SpotA", "SpotB"],
            colorants(&["SpotB", "SpotA"]),
            b"",
            &fill_dn(2),
        )
        .spots(&[SPOT_B, SPOT_A]),
        Case {
            class: G,
            ..row(
                "b2_one_other",
                &["SpotA"],
                colorants(&["SpotC"]),
                b"",
                &fill_dn(1),
            )
        }
        .spots(&[SPOT_C])
        .drop(),
        Case {
            class: G,
            ..row(
                "b2_nchannel_one_other",
                &["SpotA"],
                nchannel(&["SpotC"], ""),
                b"",
                &fill_dn(1),
            )
        }
        .spots(&[SPOT_C])
        .drop(),
        Case {
            class: G,
            ..row(
                "b2_one_two",
                &["SpotA"],
                colorants(&["SpotC", "SpotA"]),
                b"",
                &fill_dn(1),
            )
        }
        .spots(&[SPOT_C])
        .drop(),
        Case {
            class: G,
            ..row(
                "b2_two_other_two",
                &["SpotA", "SpotB"],
                colorants(&["SpotC", "SpotD"]),
                b"",
                &fill_dn(2),
            )
        }
        .spots(&[SPOT_C, SPOT_D])
        .drop(),
        row(
            "b2_two_one",
            &["SpotA", "SpotB"],
            colorants(&["SpotB"]),
            b"",
            &fill_dn(2),
        )
        .spots(&[SPOT_B, SPOT_A]),
        // S1-50 C5b: the rows `nchannel_process_names`, `nchannel_process_colorants`
        // (gs: `/Components` names of a CMYK `/Process` are spots) left this table: by
        // ISO 32000-2 §8.6.6.5 they are process components by place; render counts the
        // difference (kind C5, `ifpdf-render/tests/color_standard.rs`).
    ];
    // V6: V5 в скрытом BDC.
    let (space, function) = devn(
        &["SpotB", "SpotA"],
        format!(" {}", nchannel(&["SpotC"], "")).as_bytes(),
    );
    all.push(
        Case::new(
            "v6_hidden",
            t,
            Page::new(
                b"/OC /oc1 BDC /DN cs 1 1 scn 10 10 30 30 re f EMC",
                &res(&cat(&[
                    b"/ColorSpace <</DN ",
                    &space,
                    b">> /Properties <</oc1 20 0 R>>",
                ])),
            )
            .objs(&[function, (20, OCG.to_vec())])
            .catalog_extra(OCPROPS),
            G,
        )
        .spots(&[SPOT_C, SPOT_B])
        .drop(),
    );
    // CAP1–CAP3: V1 и SpotD в аннотации или невызванной форме.
    let (v1, function) = devn(
        &["SpotB", "SpotA"],
        format!(" {}", colorants(&["SpotC"])).as_bytes(),
    );
    let v1_page = |extra_res: &[u8]| {
        Page::new(
            &fill_dn(2),
            &res(&cat(&[b"/ColorSpace <</DN ", &v1, b">>", extra_res])),
        )
        .objs(std::slice::from_ref(&function))
    };
    let spot_d = res(&cat(&[b"/ColorSpace <</D ", &named("SpotD"), b">>"]));
    all.extend([
        Case::new(
            "cap1_annotation_sets_d",
            t,
            v1_page(b"")
                .obj(16, &annot(4, 17, b""))
                .obj(17, &ap_form(&spot_d, b"/D cs 1 scn 0 0 30 30 re f"))
                .page_extra(b" /Annots [16 0 R]"),
            G,
        )
        .spots(&[SPOT_C, SPOT_B, SPOT_A])
        .drop(),
        Case::new(
            "cap2_annotation_declares_d",
            t,
            v1_page(b"")
                .obj(16, &annot(4, 17, b""))
                .obj(17, &ap_form(&spot_d, b"0 g 0 0 30 30 re f"))
                .page_extra(b" /Annots [16 0 R]"),
            One,
        )
        .spots(&[SPOT_C, SPOT_B, SPOT_A]),
        Case::new(
            "cap3_unused_form_declares_d",
            t,
            v1_page(b" /XObject <</F1 30 0 R>>")
                .obj(30, &form(b"0 g 1 1 1 1 re f", Some(&spot_d), b"")),
            One,
        )
        .spots(&[SPOT_C, SPOT_B, SPOT_A]),
    ]);
    all.extend(capacity());
    all
}

/// Е1, «Ёмкость N»: база — V4, установка регистрирует SpotC, SpotD, SpotB.
fn capacity() -> Vec<Case> {
    use Class::*;
    let t = "Е1";
    let x = || sep("SpotX", "0 1 0 0");
    let y = || sep("SpotY", "0 1 0 0");
    let f4 = stream(
        b"/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{pop 0 0 0 1}",
    );
    let f4b = stream(
        b"/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{pop pop 0 0 0 1}",
    );
    let dn = cat(&[
        b"[/DeviceN [/SpotB] /DeviceCMYK 90 0 R <</Colorants <</SpotC ",
        &sep("SpotC", "0 1 0 0"),
        b" /SpotD ",
        &sep("SpotD", "0 1 0 0"),
        b">>>>]",
    ]);
    let content: &[u8] = b"/DN cs 1 scn 10 10 30 30 re f";
    let base = |cs_extra: &[u8], res_extra: &[u8]| {
        Page::new(
            content,
            &res(&cat(&[
                b"/ColorSpace <</DN ",
                &dn,
                cs_extra,
                b">>",
                res_extra,
            ])),
        )
        .obj(90, &f4)
        .obj(91, &f4b)
    };
    let fx = |resources: &[u8]| form(b"0 g 1 1 1 1 re f", Some(resources), b"");
    let x_res = || res(&cat(&[b"/ColorSpace <</X ", &x(), b">>"]));
    let two: &[&[u8]] = &[SPOT_C, SPOT_D];
    let one: &[&[u8]] = &[SPOT_C];
    let three: &[&[u8]] = &[SPOT_C, SPOT_D, SPOT_B];
    let sh_x = cat(&[
        b"<</ShadingType 2 /ColorSpace ",
        &x(),
        b" /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>",
    ]);
    let t3x = cat(&[
        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 25 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources ",
        &x_res(),
        b">>",
    ]);
    let glyph = stream(b"", b"1000 0 d0 0 0 1 1 re f");
    let square = |flags: u32, ap: &[u8]| {
        cat(&[
            format!("<</Type /Annot /Subtype /Square /Rect [60 60 90 90] /F {flags} /AP ")
                .as_bytes(),
            ap,
            b">>",
        ])
    };
    let rows: Vec<(&'static str, Page, &[&[u8]])> = vec![
        ("cap_base", base(b"", b""), one),
        ("cap_page_cs", base(&cat(&[b" /X ", &x()]), b""), two),
        ("cap_page_cs_two", base(&cat(&[b" /X ", &x(), b" /Y ", &y()]), b""), three),
        (
            "cap_page_cs_devn",
            base(b" /XY [/DeviceN [/SpotX /SpotY] /DeviceCMYK 91 0 R]", b""),
            three,
        ),
        (
            "cap_page_nchannel_colorants",
            base(
                &cat(&[
                    b" /XY [/DeviceN [/SpotY] /DeviceCMYK 90 0 R <</Subtype /NChannel /Colorants <</SpotX ",
                    &x(),
                    b">>>>]",
                ]),
                b"",
            ),
            two,
        ),
        (
            "cap_all_none_cyan",
            base(
                &cat(&[
                    b" /A ",
                    &sep("All", "0 1 0 0"),
                    b" /N ",
                    &sep("None", "0 1 0 0"),
                    b" /C ",
                    &sep("Cyan", "0 1 0 0"),
                ]),
                b"",
            ),
            one,
        ),
        ("cap_same_b", base(&cat(&[b" /B2 ", &sep("SpotB", "1 0 0 0")]), b""), one),
        ("cap_pattern_base", base(&cat(&[b" /PX [/Pattern ", &x(), b"]"]), b""), two),
        ("cap_indexed", base(&cat(&[b" /IX [/Indexed ", &x(), b" 1 <00ff>]"]), b""), two),
        (
            "cap_indexed_devn",
            base(b" /IX [/Indexed [/DeviceN [/SpotX /SpotY] /DeviceCMYK 91 0 R] 1 <0000ffff>]", b""),
            three,
        ),
        ("cap_form_unused", base(b"", b" /XObject <</F1 20 0 R>>").obj(20, &fx(&x_res())), two),
        (
            "cap_form_nested2",
            base(b"", b" /XObject <</F1 20 0 R>>")
                .obj(20, &fx(b"<</XObject <</F2 21 0 R>>>>"))
                .obj(21, &fx(&x_res())),
            two,
        ),
        (
            "cap_image_unused",
            base(b"", b" /XObject <</I1 22 0 R>>").obj(
                22,
                &stream(
                    &cat(&[b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace ", &x()]),
                    b"\x80",
                ),
            ),
            two,
        ),
        ("cap_shading_unused", base(b"", &cat(&[b" /Shading <</S1 ", &sh_x, b">>"])), two),
        (
            "cap_shpattern_unused",
            base(b"", &cat(&[b" /Pattern <</P1 <</PatternType 2 /Shading ", &sh_x, b">>>>"])),
            two,
        ),
        (
            "cap_tiling_unused",
            base(b"", b" /Pattern <</P1 23 0 R>>")
                .obj(23, &tiling(1, &x_res(), b"/X cs 1 scn 0 0 5 5 re f", b"")),
            two,
        ),
        (
            "cap_t3_unused",
            base(b"", b" /Font <</T3 24 0 R>>").obj(24, &t3x).obj(25, &glyph),
            two,
        ),
        (
            "cap_annot_print",
            base(b"", b"")
                .obj(26, &square(4, b"<</N 27 0 R>>"))
                .obj(27, &fx(&x_res()))
                .page_extra(b" /Annots [26 0 R]"),
            two,
        ),
        (
            "cap_annot_noprint",
            base(b"", b"")
                .obj(26, &square(0, b"<</N 27 0 R>>"))
                .obj(27, &fx(&x_res()))
                .page_extra(b" /Annots [26 0 R]"),
            two,
        ),
        (
            "cap_annot_state_dict",
            base(b"", b"")
                .obj(26, &square(4, b"<</N <</On 27 0 R /Off 28 0 R>>>> /AS /On"))
                .obj(27, &fx(b"<<>>"))
                .obj(28, &fx(&x_res()))
                .page_extra(b" /Annots [26 0 R]"),
            one,
        ),
        (
            "cap_annot_down",
            base(b"", b"")
                .obj(26, &square(4, b"<</N 27 0 R /D 28 0 R>>"))
                .obj(27, &fx(b"<<>>"))
                .obj(28, &fx(&x_res()))
                .page_extra(b" /Annots [26 0 R]"),
            one,
        ),
        (
            "cap_smask_group",
            base(b"", b" /ExtGState <</G1 <</SMask <</S /Luminosity /G 29 0 R>>>>>>").obj(
                29,
                &form(b"0 g 1 1 1 1 re f", Some(&x_res()), b" /Group <</S /Transparency /CS /DeviceGray>>"),
            ),
            one,
        ),
        (
            "cap_t3_glyph_form",
            base(b"", b" /Font <</T3 24 0 R>>")
                .obj(
                    24,
                    &cat(&[
                        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 25 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <</XObject <</F 20 0 R>>>>>>",
                    ]),
                )
                .obj(25, &glyph)
                .obj(20, &fx(&x_res())),
            two,
        ),
    ];
    let mut all = Vec::new();
    for (name, page, spots) in rows {
        let drop = spots.len() < 3;
        let mut case = Case::new(name, t, page, if drop { G } else { One }).spots(spots);
        if drop {
            case = case.drop();
        }
        all.push(case);
    }
    // cap4: печатный виджет, у которого SpotX только в /AP /N /On при /AS /On.
    let fx_x = stream(
        &cat(&[
            b"/Type /XObject /Subtype /Form /BBox [0 0 30 30] /Resources ",
            &x_res(),
        ]),
        b"/X cs 1 scn 0 0 30 30 re f",
    );
    all.push(
        Case::new(
            "cap4_state_on_only",
            t,
            Page::new(b"0 g 1 1 2 2 re f", b"<<>>")
                .obj(
                    26,
                    b"<</Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [60 60 90 90] /F 4 /AS /On /AP <</N <</On 28 0 R>>>>>>",
                )
                .obj(28, &fx_x)
                .page_extra(b" /Annots [26 0 R]"),
            G,
        )
        .drop(),
    );
    all
}

/// О1: ошибки содержимого. Цвета-метки: C до дефекта, M после.
pub fn o1() -> Vec<Case> {
    use Class::*;
    let t = "О1";
    const C: &[u8] = b"1 0 0 0 k 10 10 20 20 re f\n";
    const M: &[u8] = b"0 1 0 0 k 40 40 20 20 re f\n";
    let glyph = b"1000 0 0 0 800 800 d1 0 0 800 800 re f";
    let resources = || {
        res(&cat(&[
            b"/ColorSpace <</CSA ",
            &a(),
            b" /DN [/DeviceN [/SpotA /SpotB] /DeviceCMYK 13 0 R]>> /Font <</T3 14 0 R>> /Properties <</oc1 20 0 R>> /ExtGState <</G1 <</CA 1>>>>",
        ]))
    };
    let f4 = stream(
        b"/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{pop pop 0 0 0 0}",
    );
    let p = |content: &[u8]| {
        Page::new(content, &resources())
            .objs(&t3(glyph, b"<<>>", MATRIX))
            .obj(20, OCG)
            .obj(13, &f4)
            .catalog_extra(OCPROPS)
    };
    let px = |content: &[u8], xobjects: &[u8], objects: Vec<(u32, Vec<u8>)>| {
        let mut resources = resources();
        resources.truncate(resources.len() - 2);
        resources.extend_from_slice(&cat(&[b" /XObject <<", xobjects, b">>>>"]));
        Page::new(content, &resources)
            .objs(&t3(glyph, b"<<>>", MATRIX))
            .obj(20, OCG)
            .obj(13, &f4)
            .objs(&objects)
            .catalog_extra(OCPROPS)
    };
    let parts = |list: &[&[u8]]| {
        Page::parts(list, &resources())
            .objs(&t3(glyph, b"<<>>", MATRIX))
            .obj(20, OCG)
            .obj(13, &f4)
            .catalog_extra(OCPROPS)
    };
    let ii: &[u8] = b"q 20 0 0 20 40 40 cm BI /W 2 /H 2 /BPC 8 /CS /G ID ";
    let mut all =
        vec![
        Case::new("unknown_op", t, p(&cat(&[C, b"xyz\n", M])), G)
            .note("pdf.gs_repair", "unknown operator", 4, Some(b"xyz")),
        Case::new("unknown_op_args", t, p(&cat(&[C, b"1 2 xyz\n", M])), G)
            .note("pdf.gs_repair", "unknown operator", 4, Some(b"1 2 xyz")),
        Case::new("bx_unknown", t, p(&cat(&[C, b"BX 1 2 xyz EX\n", M])), A)
            .note("pdf.content", "BX…EX", 4, Some(b"1 2 xyz")),
        Case::new("bx_unclosed", t, p(&cat(&[C, b"BX\n", M])), Two)
            .note("pdf.content", "BX without EX", 4, None),
        Case::new("ex_extra", t, p(&cat(&[C, b"EX\n", M])), Two)
            .note("pdf.content", "EX without BX", 4, Some(b"EX")),
        Case::new("re_too_few", t, p(&cat(&[b"1 0 0 0 k 10 10 20 re f\n", M])), G)
            .note("pdf.gs_repair", "too few operands for re", 4, Some(b"10 10 20 re")),
        Case::new("re_too_many", t, p(&cat(&[b"1 0 0 0 k 99 10 10 20 20 re f\n", M])), Two)
            .note("pdf.content", "extra operands for re", 4, Some(b"99")),
        Case::new("re_wrong_type", t, p(&cat(&[b"1 0 0 0 k /A 10 20 20 re f\n", M])), G)
            .note("pdf.gs_repair", "invalid operand type for re", 4, Some(b"/A 10")),
        Case::new("k_too_many", t, p(&cat(&[b"0.5 1 0 0 0 k 10 10 20 20 re f\n", M])), Two)
            .note("pdf.content", "extra operands for k", 4, Some(b"0.5")),
        Case::new("k_too_few", t, p(&cat(&[b"1 0 0 k 10 10 20 20 re f\n", M])), G)
            .note("pdf.gs_repair", "too few operands for k", 4, Some(b"1 0 0 k")),
        Case::new(
            "scn_too_many",
            t,
            p(&cat(&[b"/CSA cs 1 1 scn 10 10 20 20 re f ", M])),
            Two,
        )
        .spots(&[SPOT_A])
        .note("pdf.content", "extra operands for scn", 4, Some(b"1 1 scn")),
        Case::new(
            "scn_too_few",
            t,
            p(&cat(&[b"/DN cs 1 scn 10 10 20 20 re f ", M])),
            G,
        )
        .spots(&[SPOT_A, SPOT_B])
        .note("pdf.gs_repair", "too few operands for scn", 4, Some(b"1 scn")),
        Case::new(
            "scn_wrong_type",
            t,
            p(&cat(&[b"/CSA cs /X scn 10 10 20 20 re f ", M])),
            G,
        )
        .spots(&[SPOT_A])
        .note("pdf.gs_repair", "invalid operand type for scn", 4, Some(b"/X scn")),
        Case::new("rg_too_many", t, p(&cat(&[b"0.1 1 0 0 rg 10 10 20 20 re f ", M])), Two)
            .note("pdf.content", "extra operands for rg", 4, Some(b"0.1")),
        Case::new("operands_left_before_op", t, p(&cat(&[C, b"1 2 3\n", M])), Two)
            .note("pdf.content", "extra operands for k", 4, Some(b"1 2 3")),
        Case::new("operands_at_end", t, p(&cat(&[C, M, b"1 2 3"])), Two)
            .note("pdf.content", "operands without an operator", 4, None),
        Case::new("extra_q", t, p(&cat(&[C, b"Q\n", M])), G)
            .note("pdf.gs_repair", "Q without q", 4, Some(b"Q\n")),
        Case::new(
            "unclosed_q",
            t,
            p(&cat(&[b"q 1 0 0 1 5 5 cm ", C])),
            A,
        )
        .note("pdf.content", "q without Q", 4, None),
        Case::new(
            "q_in_bt",
            t,
            p(b"BT 1 0 0 0 k q 0 1 0 0 k Q ET 10 10 20 20 re f"),
            Two,
        )
        .note("pdf.content", "q inside BT", 4, Some(b"q 0 1")),
        Case::new("cm_in_bt", t, p(&cat(&[b"BT 1 0 0 1 30 30 cm ET ", C])), G)
            .note("pdf.gs_repair", "cm inside a text object", 4, Some(b"1 0 0 1 30")),
        Case::new(
            "missing_et",
            t,
            p(&cat(&[C, b"BT /T3 20 Tf 40 40 Td (A) Tj"])),
            A,
        )
        .note("pdf.content", "BT without ET", 4, None),
        Case::new(
            "missing_et_then_path",
            t,
            p(&cat(&[b"BT /T3 20 Tf 40 40 Td (A) Tj ", C])),
            G,
        )
        .note("pdf.gs_repair", "inside a text object", 4, Some(b"10 10 20 20 re")),
        Case::new(
            "nested_bt",
            t,
            p(b"BT /T3 20 Tf 40 40 Td BT (A) Tj ET ET"),
            G,
        )
        .note("pdf.gs_repair", "BT inside a text object", 4, Some(b"BT (A)")),
        Case::new(
            "tj_outside_bt",
            t,
            p(b"BT /T3 20 Tf 40 40 Td ET (A) Tj"),
            G,
        )
        .note("pdf.gs_repair", "Tj outside a text object", 4, Some(b"(A) Tj")),
        Case::new("et_extra", t, p(&cat(&[C, b"ET ", M])), G)
            .note("pdf.gs_repair", "ET outside a text object", 4, Some(b"ET")),
        Case::new("path_in_bt", t, p(&cat(&[b"BT ", C, b"ET"])), G)
            .note("pdf.gs_repair", "inside a text object", 4, Some(b"10 10 20 20 re")),
        Case::new(
            "tf_missing",
            t,
            p(&cat(&[b"BT /F9 20 Tf 40 40 Td (A) Tj ET ", C])),
            G,
        )
        .note("pdf.gs_repair", "not found", 4, Some(b"/F9 20 Tf")),
        Case::new("no_tf", t, p(&cat(&[b"BT 40 40 Td (A) Tj ET ", C])), G)
            .note("pdf.gs_repair", "without a font", 4, Some(b"(A) Tj")),
        Case::new(
            "tj_number",
            t,
            p(&cat(&[b"BT /T3 20 Tf 40 40 Td 5 Tj ET ", C])),
            G,
        )
        .note("pdf.gs_repair", "invalid operand type for Tj", 4, Some(b"5 Tj")),
        Case::new(
            "tj_bad_elem",
            t,
            p(&cat(&[b"BT /T3 20 Tf 10 10 Td [(A) /X (A)] TJ ET ", M])),
            G,
        )
        .note("pdf.gs_repair", "TJ with an element", 4, Some(b"[(A)")),
        Case::new(
            "tf_negative",
            t,
            p(b"BT /T3 -20 Tf 40 40 Td (A) Tj ET"),
            One,
        ),
        Case::new("do_missing", t, p(&cat(&[C, b"/Fx Do\n", M])), G)
            .note("pdf.gs_repair", "not found", 4, Some(b"/Fx Do")),
        Case::new(
            "cs_missing",
            t,
            p(&cat(&[b"/CSx cs 1 scn 10 10 20 20 re f\n", M])),
            G,
        )
        .note("pdf.gs_repair", "not found", 4, Some(b"/CSx cs")),
        Case::new("gs_missing", t, p(&cat(&[C, b"/GSx gs\n", M])), G)
            .note("pdf.gs_repair", "not found", 4, Some(b"/GSx gs")),
        Case::new("sh_missing", t, p(&cat(&[C, b"/Shx sh\n", M])), G)
            .note("pdf.gs_repair", "not found", 4, Some(b"/Shx sh")),
        Case::new(
            "bdc_prop_missing",
            t,
            p(&cat(&[b"/OC /ocx BDC ", C, b"EMC ", M])),
            G,
        )
        .note("pdf.gs_repair", "not found", 4, Some(b"/OC /ocx")),
        Case::new(
            "bdc_inline_ocg_dict",
            t,
            p(&cat(&[b"/OC <</Type /OCG /Name (x)>> BDC ", C, b"EMC ", M])),
            Two,
        )
        .note("pdf.content", "direct property dictionary", 4, Some(b"/OC <<")),
        Case::new("extra_emc", t, p(&cat(&[C, b"EMC ", M])), Two)
            .note("pdf.content", "EMC without BMC", 4, Some(b"EMC")),
        Case::new(
            "missing_emc",
            t,
            p(&cat(&[b"/OC /oc1 BDC ", C])),
            Two,
        )
        .note("pdf.content", "BMC/BDC without EMC", 4, None),
        Case::new(
            "missing_emc_2streams",
            t,
            parts(&[&cat(&[b"/OC /oc1 BDC ", C]), M]),
            Two,
        )
        .note("pdf.content", "BMC/BDC without EMC", 41, None),
        Case::new(
            "op_split_streams",
            t,
            parts(&[b"1 0 0 0 k 10 10", b"20 20 re f"]),
            One,
        ),
        Case::new(
            "token_split_streams",
            t,
            parts(&[b"1 0 0 0 k 10 10 2", b"0 20 20 re f"]),
            Two,
        )
        .note("pdf.content", "extra operands for re", 40, Some(b"10 10 2")),
        Case::new(
            "q_across_streams",
            t,
            parts(&[b"q 1 0 0 1 30 30 cm", &cat(&[b"Q ", C])]),
            One,
        ),
        Case::new(
            "bt_across_streams",
            t,
            parts(&[b"BT /T3 20 Tf 10 10 Td", b"(A) Tj ET"]),
            One,
        ),
        Case::new(
            "string_split",
            t,
            parts(&[b"BT /T3 20 Tf 10 10 Td (A", &cat(&[b"A) Tj ET ", M])]),
            G,
        )
        .note("pdf.gs_repair", "string cut by a boundary", 40, Some(b"(A")),
        Case::new(
            "inline_across_streams",
            t,
            parts(&[
                &cat(&[C, b"q 20 0 0 20 40 40 cm BI /W 2 /H 2 /BPC 8 /CS /G ID \x00\x80"]),
                b"\xc0\xff EI Q",
            ]),
            G,
        )
        .note("pdf.gs_repair", "inline image is cut by a boundary", 40, Some(b"BI")),
        Case::new("unclosed_string", t, p(&cat(&[C, M, b"(abc"])), Two)
            .note("pdf.content", "unclosed string", 4, Some(b"(abc")),
        Case::new("unclosed_array", t, p(&cat(&[C, M, b"[1 2 "])), Two)
            .note("pdf.content", "unclosed array", 4, Some(b"[1 2")),
        Case::new("dict_in_content", t, p(&cat(&[C, b"<</A 1>> pop ", M])), G)
            .note("pdf.gs_repair", "unknown operator", 4, Some(b"<</A 1>> pop")),
        Case::new(
            "exp_number",
            t,
            p(&cat(&[b"1 0 0 0 k 1e1 10 20 20 re f\n", M])),
            G,
        )
        .note("pdf.gs_repair", "unknown operator", 4, Some(b"1e1")),
        Case::new(
            "big_int",
            t,
            p(&cat(&[b"1 0 0 0 k 99999999999999999999 10 20 20 re f\n", M])),
            G,
        )
        .note("pdf.gs_repair", "operand not parsed", 4, Some(b"9999")),
        Case::new(
            "singular_cm",
            t,
            p(&cat(&[b"q 0 0 0 0 0 0 cm ", C, b"Q ", M])),
            One,
        ),
        Case::new(
            "neg_width",
            t,
            p(&cat(&[b"1 0 0 0 K -4 w 10 10 20 20 re S ", M])),
            Two,
        )
        .note("pdf.content", "|w|", 4, Some(b"-4 w")),
        Case::new(
            "dash_negative",
            t,
            p(&cat(&[b"[3 -1] 0 d ", C])),
            G,
        )
        .note("pdf.gs_repair", "dash has a negative element", 4, Some(b"[3 -1]")),
        Case::new("dash_zeros", t, p(&cat(&[b"[0 0] 0 d ", C])), G)
            .note("pdf.gs_repair", "dash is all zeros", 4, Some(b"[0 0]")),
        Case::new("cap_5", t, p(&cat(&[b"5 J ", C])), G)
            .note("pdf.gs_repair", "J outside", 4, Some(b"5 J")),
        Case::new("flatness_200", t, p(&cat(&[b"200 i ", C])), Two)
            .note("pdf.content", "i outside", 4, Some(b"200 i")),
        Case::new("miter_half", t, p(&cat(&[b"0.5 M ", C])), Two)
            .note("pdf.content", "M less than 1", 4, Some(b"0.5 M")),
        // Бриф S1-14, Р14 (решение 2026-11-28, п. 3): gs жалуется и рисует как
        // RelativeColorimetric — по §8.6.5.8, класс А (было Г).
        Case::new("ri_unknown", t, p(&cat(&[b"/Foo ri ", C])), A).note(
            "pdf.content",
            "unknown rendering intent ri",
            4,
            Some(b"/Foo ri"),
        ),
        Case::new(
            "inline_ok",
            t,
            p(&cat(&[C, ii, b"\x00\x80\xc0\xff EI Q ", M])),
            One,
        ),
        Case::new(
            "inline_ei_inside",
            t,
            p(&cat(&[C, ii, b"\x00 EI\xff EI Q ", M])),
            G,
        )
        .note("pdf.gs_repair", "is not W·H", 4, Some(b"BI")),
        Case::new(
            "inline_short",
            t,
            p(&cat(&[C, ii, b"\x00\x80 EI Q ", M])),
            G,
        )
        .note("pdf.gs_repair", "is not W·H", 4, Some(b"BI")),
        Case::new(
            "inline_long",
            t,
            p(&cat(&[C, ii, b"\x00\x80\xc0\xff\x11\x22 EI Q ", M])),
            G,
        )
        .note("pdf.gs_repair", "is not W·H", 4, Some(b"BI")),
        // Без `q`: у `errs.py` незакрытый `q` даёт свою жалобу gs.
        Case::new(
            "inline_no_ei",
            t,
            p(&cat(&[C, b"BI /W 2 /H 2 /BPC 8 /CS /G ID \x00\x80\xc0\xff"])),
            Two,
        )
        .note("pdf.content", "without EI", 4, Some(b"BI")),
        Case::new(
            "inline_unknown_key",
            t,
            p(&cat(&[
                C,
                b"q 20 0 0 20 40 40 cm BI /W 2 /H 2 /BPC 8 /CS /G /Zz 5 ID \x00\x80\xc0\xff EI Q ",
                M,
            ])),
            One,
        ),
        Case::new("d0_on_page", t, p(&cat(&[C, b"1000 0 d0 ", M])), G)
            .note("pdf.gs_repair", "d0 outside a glyph procedure", 4, Some(b"1000 0 d0")),
    ];
    // Формы.
    let fself = form(
        &cat(&[C, b"/Fm1 Do\n", M]),
        Some(b"<</XObject <</Fm1 30 0 R>>>>"),
        b"",
    );
    let y: &[u8] = b"0 0 1 0 k 70 70 20 20 re f\n";
    all.extend([
        Case::new(
            "form_self",
            t,
            px(&cat(&[b"/Fm1 Do ", y]), b"/Fm1 30 0 R", vec![(30, fself)]),
            G,
        )
        .stream(30, &cat(&[C, b"/Fm1 Do\n", M]))
        .note("pdf.gs_repair", "form loop", 30, Some(b"/Fm1 Do")),
        Case::new(
            "form_cycle2",
            t,
            px(
                &cat(&[b"/Fm1 Do ", y]),
                b"/Fm1 30 0 R",
                vec![
                    (
                        30,
                        form(
                            &cat(&[C, b"/Fm2 Do\n"]),
                            Some(b"<</XObject <</Fm2 31 0 R>>>>"),
                            b"",
                        ),
                    ),
                    (
                        31,
                        form(
                            &cat(&[M, b"/Fm1 Do\n"]),
                            Some(b"<</XObject <</Fm1 30 0 R>>>>"),
                            b"",
                        ),
                    ),
                ],
            ),
            G,
        )
        .stream(31, &cat(&[M, b"/Fm1 Do\n"]))
        .note("pdf.gs_repair", "form loop", 31, Some(b"/Fm1 Do")),
        Case::new(
            "form_extra_q",
            t,
            px(
                b"q 1 0 0 0 k /Fm1 Do 10 10 20 20 re f Q",
                b"/Fm1 30 0 R",
                vec![(30, form(b"Q 0 1 0 0 k", Some(b"<<>>"), b""))],
            ),
            G,
        )
        .stream(30, b"Q 0 1 0 0 k")
        .note("pdf.gs_repair", "Q without q", 30, Some(b"Q")),
        Case::new(
            "form_unclosed_q",
            t,
            px(
                b"1 0 0 0 k /Fm1 Do 10 10 20 20 re f",
                b"/Fm1 30 0 R",
                vec![(30, form(b"q 0 1 0 0 k", Some(b"<<>>"), b""))],
            ),
            G,
        )
        .note("pdf.gs_repair", "q without Q", 30, None),
        Case::new(
            "form_unclosed_bt",
            t,
            px(
                &cat(&[b"/Fm1 Do ", C]),
                b"/Fm1 30 0 R",
                vec![(
                    30,
                    form(
                        b"BT /T3 20 Tf 40 40 Td (A) Tj",
                        Some(b"<</Font <</T3 14 0 R>>>>"),
                        b"",
                    ),
                )],
            ),
            G,
        )
        .note("pdf.gs_repair", "BT without ET", 30, None),
        Case::new(
            "form_unknown_op",
            t,
            px(
                &cat(&[b"/Fm1 Do ", y]),
                b"/Fm1 30 0 R",
                vec![(30, form(&cat(&[C, b"xyz ", M]), Some(b"<<>>"), b""))],
            ),
            G,
        )
        .stream(30, &cat(&[C, b"xyz ", M]))
        .note("pdf.gs_repair", "unknown operator", 30, Some(b"xyz")),
        Case::new(
            "form_bad_matrix",
            t,
            px(
                &cat(&[b"/Fm1 Do ", y]),
                b"/Fm1 30 0 R",
                vec![(30, form(C, Some(b"<<>>"), b" /Matrix [1 0 0]"))],
            ),
            G,
        )
        .note("pdf.gs_repair", "/Matrix", 4, Some(b"/Fm1 Do")),
        Case::new(
            "form_no_bbox",
            t,
            px(
                &cat(&[b"/Fm1 Do ", y]),
                b"/Fm1 30 0 R",
                vec![(
                    30,
                    stream(b"/Type /XObject /Subtype /Form /Resources <<>>", C),
                )],
            ),
            G,
        )
        .note("pdf.gs_repair", "has no /BBox", 4, Some(b"/Fm1 Do")),
        Case::new(
            "xobject_no_subtype",
            t,
            px(
                &cat(&[b"/Fm1 Do ", y]),
                b"/Fm1 30 0 R",
                vec![(
                    30,
                    stream(b"/Type /XObject /BBox [0 0 100 100] /Resources <<>>", C),
                )],
            ),
            G,
        )
        .note(
            "pdf.gs_repair",
            "XObject without /Subtype",
            4,
            Some(b"/Fm1 Do"),
        ),
        Case::new(
            "form_unclosed_bdc",
            t,
            px(
                &cat(&[b"/Fm1 Do ", C]),
                b"/Fm1 30 0 R",
                vec![(
                    30,
                    form(
                        b"/OC /oc1 BDC",
                        Some(b"<</Properties <</oc1 20 0 R>>>>"),
                        b"",
                    ),
                )],
            ),
            Two,
        )
        .note("pdf.content", "BMC/BDC without EMC", 4, None),
    ]);
    // Скрытый текст, текстовая обтравка.
    let hidden_props = || {
        let mut resources = resources();
        resources.truncate(resources.len() - 2);
        resources.extend_from_slice(b">>");
        resources
    };
    let _ = hidden_props;
    all.extend([
        // Скрытый показ сдвигает позицию — по стандарту (ISO 32000-1 §8.11.3.1; gs — нет,
        // стандарт сильнее gs: ревью диффа S1-18 шага 4, Н2), класс 1 без заметки.
        Case::new(
            "hidden_text_advance",
            t,
            p(b"BT /T3 20 Tf 10 10 Td /OC /oc1 BDC (A) Tj EMC (A) Tj ET"),
            One,
        ),
        Case::new(
            "hidden_tj_advance",
            t,
            p(b"BT /T3 20 Tf 10 10 Td /OC /oc1 BDC [(A) -1000 (A)] TJ EMC (A) Tj ET"),
            One,
        ),
        Case::new(
            "hidden_td_applies",
            t,
            p(b"BT /T3 20 Tf 10 10 Td /OC /oc1 BDC 30 30 Td EMC (A) Tj ET"),
            One,
        ),
        Case::new(
            "hidden_cm_clip",
            t,
            p(b"/OC /oc1 BDC 1 0 0 1 30 30 cm 0 0 10 10 re W n EMC 0 0 0 1 k 0 0 100 100 re f"),
            One,
        ),
        // Текстовая обтравка без глифов не обтравливает (ISO 32000-1 §9.3.6; gs —
        // обтравлено всё, замер C1; решение Ильи 2026-11-29 «стандарт сильнее gs»).
        Case::new(
            "c1_empty_text_clip",
            t,
            p(b"BT 7 Tr ET 0 0 0 1 k 0 0 100 100 re f"),
            One,
        ),
        Case::new(
            "c2_space_glyph_clip",
            t,
            p(b"BT /T3 20 Tf 7 Tr 10 10 Td ( ) Tj ET 0 0 0 1 k 0 0 100 100 re f"),
            // Бриф S1-18, Р10: глиф Type 3 в обтравку не идёт (`research/25` §11.3).
            One,
        ),
        Case::new(
            "t9_hidden_tj_tr7",
            t,
            p(b"BT /T3 20 Tf 7 Tr 10 10 Td /OC /oc1 BDC (A) Tj EMC ET 0 0 0 1 k 0 0 100 100 re f"),
            One,
        ),
        // Шрифт не Type 3: с Type 3 и до первого глифа gs молчит (`method/tr.py`).
        Case::new(
            "tr7_then_tr0",
            t,
            Page::new(
                b"BT /H 20 Tf 7 Tr 10 10 Td (A) Tj 0 Tr ET",
                b"<</Font <</H <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>",
            ),
            G,
        )
        .note("pdf.gs_repair", "Tr from a clipping mode", 4, Some(b"0 Tr")),
    ]);
    all
}

/// О1, «Объект пути»: где gs молчит, класс 2.
pub fn path_rows() -> Vec<Case> {
    use Class::*;
    let t = "О1 путь";
    let resources = || {
        res(&cat(&[
            b"/ExtGState <</G <</LW 6>>>> /ColorSpace <</CA ",
            &a(),
            b">>",
        ]))
    };
    let p = |content: &[u8]| Page::new(content, &resources());
    let rev: &[u8] = b" 0 0 1 0 k 0 0 100 100 re f";
    vec![
        Case::new(
            "color_in_path",
            t,
            p(b"10 10 m 50 10 l 1 0 0 0 k 50 50 l f"),
            Two,
        )
        .note(
            "pdf.content",
            "k inside path construction",
            4,
            Some(b"1 0 0 0 k"),
        ),
        Case::new(
            "w_in_path",
            t,
            p(b"1 0 0 0 K 10 10 m 50 10 l 6 w 50 50 l S"),
            Two,
        )
        .note("pdf.content", "w inside path construction", 4, Some(b"6 w")),
        Case::new(
            "gs_in_path",
            t,
            p(b"1 0 0 0 K 10 10 m 50 10 l /G gs 50 50 l S"),
            Two,
        )
        .note(
            "pdf.content",
            "gs inside path construction",
            4,
            Some(b"/G gs"),
        ),
        Case::new(
            "q_color_q_in_path",
            t,
            p(b"1 0 0 0 k 10 10 m q 0 1 0 0 k 50 10 l Q 50 50 l f"),
            Two,
        )
        .note(
            "pdf.content",
            "q inside path construction",
            4,
            Some(b"q 0 1"),
        ),
        Case::new(
            "cm_in_path",
            t,
            p(b"10 10 m 50 10 l 2 0 0 2 0 0 cm 50 50 l f"),
            Two,
        )
        .note(
            "pdf.content",
            "cm inside path construction",
            4,
            Some(b"2 0 0 2"),
        ),
        Case::new(
            "w_then_more_path",
            t,
            p(&cat(&[b"10 10 30 30 re W 50 50 30 30 re 1 0 0 0 k f", rev])),
            Two,
        )
        .note(
            "pdf.content",
            "k inside path construction",
            4,
            Some(b"1 0 0 0 k"),
        ),
        Case::new(
            "w_bt_et_then_path",
            t,
            p(&cat(&[
                b"10 10 30 30 re W BT ET 50 50 30 30 re 1 0 0 0 k f",
                rev,
            ])),
            Two,
        )
        .note(
            "pdf.content",
            "BT inside path construction",
            4,
            Some(b"BT ET"),
        ),
        Case::new(
            "bt_in_path",
            t,
            p(b"1 0 0 0 k 10 10 m 50 10 l BT ET 50 50 l f"),
            Two,
        )
        .note(
            "pdf.content",
            "BT inside path construction",
            4,
            Some(b"BT ET"),
        ),
        Case::new("f_no_path", t, p(b"1 0 0 0 k f 10 10 20 20 re f"), Two).note(
            "pdf.content",
            "f without a path",
            4,
            Some(b"f 10"),
        ),
        Case::new("n_no_path", t, p(b"n 1 0 0 0 k 10 10 20 20 re f"), Two).note(
            "pdf.content",
            "n without a path",
            4,
            Some(b"n 1"),
        ),
        Case::new("h_no_path", t, p(b"h 1 0 0 0 k 10 10 20 20 re f"), Two).note(
            "pdf.content",
            "h without a path",
            4,
            Some(b"h 1"),
        ),
        Case::new(
            "path_open_at_end",
            t,
            p(b"1 0 0 0 k 10 10 20 20 re f 40 40 20 20 re"),
            Two,
        )
        .note("pdf.content", "unclosed path", 4, None),
        Case::new(
            "cs_in_path",
            t,
            p(b"10 10 m 50 10 l /CA cs 1 scn 50 50 l f"),
            Two,
        )
        .spots(&[SPOT_A])
        .note(
            "pdf.content",
            "cs inside path construction",
            4,
            Some(b"/CA cs"),
        ),
        Case::new(
            "w_n_then_w_f",
            t,
            p(&cat(&[
                b"10 10 50 50 re W n 30 30 50 50 re W 1 0 0 0 k f",
                rev,
            ])),
            Two,
        )
        .note(
            "pdf.content",
            "k inside path construction",
            4,
            Some(b"1 0 0 0 k"),
        ),
        Case::new(
            "l_without_m",
            t,
            p(b"10 10 l 1 0 0 0 k 10 10 20 20 re f"),
            G,
        )
        .note(
            "pdf.gs_repair",
            "l without a current point",
            4,
            Some(b"10 10 l"),
        ),
        Case::new(
            "do_in_path",
            t,
            Page::new(
                b"10 10 m /Fm1 Do 50 50 l f",
                b"<</XObject <</Fm1 10 0 R>>>>",
            )
            .obj(10, &form(b"0 g 0 0 5 5 re f", Some(b"<<>>"), b"")),
            G,
        )
        .note(
            "pdf.gs_repair",
            "Do inside path construction",
            4,
            Some(b"/Fm1 Do"),
        ),
    ]
}

/// П1: пределы gs.
pub fn p1() -> Vec<Case> {
    let chain = |n: u32| {
        let mut page = Page::new(
            b"/F0 Do 0 0 1 0 k 70 70 20 20 re f",
            b"<</XObject <</F0 100 0 R>>>>",
        );
        for i in 0..n {
            let (body, resources) = if i + 1 < n {
                (
                    format!("/F{} Do", i + 1).into_bytes(),
                    format!("<</XObject <</F{} {} 0 R>>>>", i + 1, 100 + i + 1).into_bytes(),
                )
            } else {
                (b"1 0 0 0 k 10 10 20 20 re f".to_vec(), b"<<>>".to_vec())
            };
            page = page.obj(100 + i, &form(&body, Some(&resources), b""));
        }
        page
    };
    vec![
        Case::new("chain_511", "П1", chain(511), Class::One),
        Case::new("chain_512", "П1", chain(512), Class::P)
            .stream(610, b"/F511 Do")
            .note(
                "pdf.gs_limit",
                "form nesting of 512",
                610,
                Some(b"/F511 Do"),
            ),
    ]
}

/// Ревью диффа S1-12, п. 10: два шрифта Type 3 с одной процедурой глифа и своими
/// `/Resources`, где `/CS0` — разные плашки; прямые словари в одном держателе и
/// косвенные. Замер ревьюера (gs 10.08.0, `tiffsep`): SpotA и SpotB, без жалоб.
fn review() -> Vec<Case> {
    use Class::*;
    let t = "ревью диффа";
    let face = |spot: &[u8]| -> Vec<u8> {
        cat(&[
            b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <</ColorSpace <</CS0 ",
            spot,
            b">>>>>>",
        ])
    };
    let glyph = stream(b"", b"1000 0 d0 /CS0 cs 1 scn 0 0 800 800 re f");
    let content: &[u8] = b"BT /FA 20 Tf 10 10 Td (A) Tj /FB 20 Tf 30 0 Td (A) Tj ET";
    let direct = cat(&[
        b"<</Font <</FA ",
        &face(&a()),
        b" /FB ",
        &face(&b()),
        b">>>>",
    ]);
    vec![
        Case::new(
            "t3_direct_two",
            t,
            Page::new(content, &direct).obj(15, &glyph),
            One,
        )
        .spots(&[SPOT_A, SPOT_B]),
        Case::new(
            "t3_indirect_two",
            t,
            Page::new(content, b"<</Font <</FA 20 0 R /FB 21 0 R>>>>")
                .obj(15, &glyph)
                .obj(20, &face(&a()))
                .obj(21, &face(&b())),
            One,
        )
        .spots(&[SPOT_A, SPOT_B]),
    ]
}

// ---- S1-22: имя, которого нет в /Resources потока ----

/// Ожидания W/E (бриф S1-22): разделы сводки gs со `stream inherited a resource`.
const IN_W: Sections = Sections {
    warnings: true,
    errors: false,
};
const IN_E: Sections = Sections {
    warnings: false,
    errors: true,
};
const IN_WE: Sections = Sections {
    warnings: true,
    errors: true,
};
const IN_NONE: Sections = Sections {
    warnings: false,
    errors: false,
};

/// Подстроки текстов S1-22 по месту находки (бриф, правка 3).
const ACCEPTED: &str = "taken from the calling stream, as gs does (it warns that the stream inherited a resource; Gp, decision 2026-11-28)";
const BELOW: &str = "taken from the calling stream, as gs does (it warns that the stream inherited a resource): the search went below the frame of a cell, glyph or mask";
const PAGE_FIRST: &str = "taken from the page resources, as gs does; gs is silent (class 2)";
const CALLER_RES: &str = "resources of the calling stream, as gs does (it warns that the stream inherited a resource; Gp, decision 2026-11-28)";
const PAGE_RES: &str = "the page resources (§7.8.3, class A)";

/// `measure.py`: `FILL` ячейки и глифа, рисование под маской, ExtGState с маской.
const CELL_FILL: &[u8] = b"/CSA cs 1 scn 0 0 5 5 re f";
const GLYPH: &[u8] = b"1000 0 d0 /CSA cs 1 scn 0 0 800 800 re f";
const PAINT: &[u8] = b"/GS1 gs 0 0 0 1 k 0 0 100 100 re f";
const GS1: &[u8] = b"/ExtGState <</GS1 <</SMask <</S /Luminosity /G 20 0 R>>>>>>";

/// `/ColorSpace <</key spot>>`.
fn space(key: &str, spot: &[u8]) -> Vec<u8> {
    cat(&[b"/ColorSpace <</", key.as_bytes(), b" ", spot, b">>"])
}

/// ` /XObject <<inner>>`.
fn xobjects(inner: &str) -> Vec<u8> {
    cat(&[b" /XObject <<", inner.as_bytes(), b">>"])
}

/// ` /Pattern <<inner>>`.
fn patterns(inner: &str) -> Vec<u8> {
    cat(&[b" /Pattern <<", inner.as_bytes(), b">>"])
}

/// Форма с `/BBox [0 0 1000 1000]` (глиф, `/X` глифа `d1`), как `measure.form`.
fn glyph_form(resources: &[u8], body: &[u8]) -> Vec<u8> {
    stream(
        &cat(&[
            b"/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] /Resources ",
            resources,
        ]),
        body,
    )
}

/// Ячейка окрашенного паттерна `size × size`, как `measure.tiling`: `None` — без
/// ключа `/Resources`.
fn cell(resources: Option<&[u8]>, body: &[u8], size: u32) -> Vec<u8> {
    let mut dict = format!(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {size} {size}] /XStep {size} /YStep {size}"
    )
    .into_bytes();
    if let Some(resources) = resources {
        dict.extend_from_slice(b" /Resources ");
        dict.extend_from_slice(resources);
    }
    stream(&dict, body)
}

/// Шрифт Type 3 с глифом `g` (объект `proc`) на коде 65, как `measure.t3`: `None` —
/// без ключа `/Resources`.
fn font3(resources: Option<&[u8]>, proc: u32) -> Vec<u8> {
    let mut dict = format!(
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g {proc} 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000]"
    )
    .into_bytes();
    if let Some(resources) = resources {
        dict.extend_from_slice(b" /Resources ");
        dict.extend_from_slice(resources);
    }
    dict.extend_from_slice(b">>");
    dict
}

/// Группа мягкой маски (объект 20), как `measure.grp`: `None` — без ключа `/Resources`.
pub fn mask_group(resources: Option<&[u8]>, body: &[u8]) -> Vec<u8> {
    form(
        body,
        resources,
        b" /Group <</S /Transparency /CS /DeviceGray>>",
    )
}

/// Какую `/Fw` маски находит gs: объект 31 (`left`) или 32 (`right`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fw {
    Left,
    Right,
}

impl Fw {
    /// Объект этой `/Fw`.
    pub fn object(self) -> u32 {
        match self {
            Fw::Left => 31,
            Fw::Right => 32,
        }
    }

    /// Другая `/Fw`.
    pub fn other(self) -> Fw {
        match self {
            Fw::Left => Fw::Right,
            Fw::Right => Fw::Left,
        }
    }
}

/// Строки масок S1-22 (М1, М2, М4–М6, В8, В9) с телами `/Fw`: объект 31 — `left`,
/// 32 — `right` (оба есть в каждом файле). Под маской страница рисует `0 0 0 1 k`.
/// Итог: строка таблицы, её страница (для контролей П2) и `/Fw`, которую находит gs.
pub fn mask_rows(left: &[u8], right: &[u8]) -> Vec<(Case, Page, Fw)> {
    use Class::*;
    let t = "S1-22 ресурсы";
    let fw = |page: Page| {
        page.obj(31, &form(left, Some(b"<<>>"), b""))
            .obj(32, &form(right, Some(b"<<>>"), b""))
    };
    let page_fw = || res(&cat(&[GS1, &xobjects("/Fw 31 0 R")]));
    // `gs` в Fm с `/Fw` = 32; у страницы `/Fw` = 31 или нет.
    let in_fm = |page_res: &[u8], group: Vec<u8>| {
        fw(Page::new(b"/Fm Do", page_res).obj(20, &group).obj(
            23,
            &form(
                PAINT,
                Some(&res(&cat(&[GS1, &xobjects("/Fw 32 0 R")]))),
                b"",
            ),
        ))
    };
    let with_fm_l = || res(&xobjects("/Fw 31 0 R /Fm 23 0 R"));
    let only_fm = || res(&xobjects("/Fm 23 0 R"));
    // М5 с рисованием в Fp (`/Fw` = 31): `gs` в Fm.
    let fm_fp = |group: Vec<u8>| {
        fw(Page::new(b"/Fm Do", &only_fm())
            .obj(20, &group)
            .obj(
                33,
                &form(
                    b"0 0 0 1 k 0 0 100 100 re f",
                    Some(&res(&xobjects("/Fw 31 0 R"))),
                    b"",
                ),
            )
            .obj(
                23,
                &form(
                    b"/GS1 gs /Fp Do",
                    Some(&res(&cat(&[GS1, &xobjects("/Fw 32 0 R /Fp 33 0 R")]))),
                    b"",
                ),
            ))
    };
    // В8: форма Fx (33) в группе зовёт `/Fw`.
    let in_group = |group_res: &str, fx: Option<&[u8]>| {
        fw(Page::new(PAINT, &page_fw())
            .obj(20, &mask_group(Some(&res(&xobjects(group_res))), b"/Fx Do"))
            .obj(33, &form(b"/Fw Do", fx, b"")))
    };
    let rows: Vec<(&'static str, Page, Class, Fw)> = vec![
        (
            "inh_M1",
            fw(Page::new(PAINT, &page_fw()).obj(20, &mask_group(Some(b"<<>>"), b"/Fw Do"))),
            Two,
            Fw::Left,
        ),
        (
            "inh_M2",
            in_fm(&with_fm_l(), mask_group(Some(b"<<>>"), b"/Fw Do")),
            Two,
            Fw::Left,
        ),
        (
            "inh_M4",
            in_fm(&with_fm_l(), mask_group(None, b"/Fw Do")),
            Two,
            Fw::Left,
        ),
        (
            "inh_M5_empty",
            in_fm(&only_fm(), mask_group(Some(b"<<>>"), b"/Fw Do")),
            G,
            Fw::Right,
        ),
        (
            "inh_M5_nores",
            in_fm(&only_fm(), mask_group(None, b"/Fw Do")),
            G,
            Fw::Right,
        ),
        (
            "inh_M5_empty_fp",
            fm_fp(mask_group(Some(b"<<>>"), b"/Fw Do")),
            G,
            Fw::Right,
        ),
        (
            "inh_M5_nores_fp",
            fm_fp(mask_group(None, b"/Fw Do")),
            G,
            Fw::Right,
        ),
        (
            "inh_M6",
            fw(Page::new(b"/Fo Do", &res(&xobjects("/Fo 23 0 R")))
                .obj(20, &mask_group(Some(b"<<>>"), b"/Fw Do"))
                .obj(
                    23,
                    &form(
                        b"/Fi Do",
                        Some(&res(&xobjects("/Fw 31 0 R /Fi 24 0 R"))),
                        b"",
                    ),
                )
                .obj(
                    24,
                    &form(
                        PAINT,
                        Some(&res(&cat(&[GS1, &xobjects("/Fw 32 0 R")]))),
                        b"",
                    ),
                )),
            G,
            Fw::Right,
        ),
        (
            "inh_B8a",
            in_group("/Fx 33 0 R /Fw 32 0 R", Some(b"<<>>")),
            Accepted,
            Fw::Right,
        ),
        (
            "inh_B8b",
            in_group("/Fx 33 0 R /Fw 32 0 R", None),
            Accepted,
            Fw::Right,
        ),
        (
            "inh_B8c",
            in_group("/Fx 33 0 R", Some(b"<<>>")),
            Accepted,
            Fw::Left,
        ),
        (
            "inh_B9",
            fw(Page::new(b"/Fm Do", &only_fm())
                .obj(
                    20,
                    &mask_group(Some(&res(&xobjects("/Fx 33 0 R"))), b"/Fx Do"),
                )
                .obj(33, &form(b"/Fw Do", Some(b"<<>>"), b""))
                .obj(
                    23,
                    &form(
                        PAINT,
                        Some(&res(&cat(&[GS1, &xobjects("/Fw 32 0 R")]))),
                        b"",
                    ),
                )),
            G,
            Fw::Right,
        ),
    ];
    rows.into_iter()
        .map(|(name, page, class, found)| {
            let case = Case::new(name, t, page.clone(), class);
            let case = match name {
                "inh_M1" | "inh_M2" => case.sections(IN_NONE).stream(20, b"/Fw Do").note(
                    "pdf.content",
                    PAGE_FIRST,
                    20,
                    Some(b"/Fw Do"),
                ),
                "inh_M4" => case.sections(IN_NONE).stream(20, b"/Fw Do").note(
                    "pdf.content",
                    PAGE_RES,
                    20,
                    Some(b"/Fw Do"),
                ),
                "inh_B8a" | "inh_B8c" => case.sections(IN_W).stream(33, b"/Fw Do").note(
                    "pdf.gs_accepted",
                    ACCEPTED,
                    33,
                    Some(b"/Fw Do"),
                ),
                "inh_B8b" => case.sections(IN_W).stream(33, b"/Fw Do").note(
                    "pdf.gs_accepted",
                    CALLER_RES,
                    33,
                    Some(b"/Fw Do"),
                ),
                "inh_B9" => case.sections(IN_WE).stream(33, b"/Fw Do").note(
                    "pdf.gs_repair",
                    BELOW,
                    33,
                    Some(b"/Fw Do"),
                ),
                _ => case.sections(IN_E).stream(20, b"/Fw Do").note(
                    "pdf.gs_repair",
                    BELOW,
                    20,
                    Some(b"/Fw Do"),
                ),
            };
            (case, page, found)
        })
        .collect()
}

/// S1-22: строки таблицы замера `docs/tasks/S1-22/method/measure.py` (gs 10.08.0) —
/// имя, которого нет в `/Resources` потока; файлы — как в скрипте. Я8, Z2, E1 и М8 —
/// вне таблицы (кеш gs); Г4, М3, А2 не меняются.
pub fn inherited() -> Vec<Case> {
    use Class::*;
    let t = "S1-22 ресурсы";
    let pa = || space("CSA", &a());
    let page_res = |parts: &[&[u8]]| res(&cat(parts));
    // Ф5, Ф6: Fi в Fo без имени (`/CSB`), у страницы A.
    let fo_lacks = |fi: Option<&[u8]>| {
        Page::new(b"/Fo Do", &page_res(&[&pa(), &xobjects("/Fo 24 0 R")]))
            .obj(
                24,
                &form(
                    b"/Fi Do",
                    Some(&page_res(&[&space("CSB", &b()), &xobjects("/Fi 25 0 R")])),
                    b"",
                ),
            )
            .obj(25, &form(FILL, fi, b""))
    };
    // Ф9: форма `<<>>` берёт ресурс каждой категории у страницы.
    let categories = |body: &[u8]| {
        let shading = cat(&[
            b"<</ShadingType 2 /ColorSpace ",
            &a(),
            b" /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] /N 1>>>>",
        ]);
        Page::new(
            b"/Fm Do",
            &page_res(&[
                &pa(),
                b" /Font <</F1 <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /Shading <</Sh1 ",
                &shading,
                b">> /Pattern <</P1 12 0 R>> /ExtGState <</G1 <</CA 0.5>>>>",
                &xobjects("/Fm 23 0 R /Fx 31 0 R"),
                b" /Properties <</oc1 40 0 R>>",
            ]),
        )
        .obj(23, &form(body, Some(b"<<>>"), b""))
        .obj(12, &cell(Some(&res(&pa())), CELL_FILL, 10))
        .obj(
            31,
            &form(b"/CSA cs 1 scn 0 0 50 50 re f", Some(&res(&pa())), b""),
        )
        .obj(40, OCG)
        .catalog_extra(b" /OCProperties <</OCGs [40 0 R] /D <</OFF [40 0 R]>>>>")
    };
    let form_do = || cell(Some(&res(&xobjects("/F 30 0 R"))), b"/F Do", 10);
    let glyph_do = || stream(b"", b"1000 0 d0 /F Do");
    let glyph_fill = || glyph_form(b"<<>>", b"/CSA cs 1 scn 0 0 800 800 re f");
    let annotated = |ap: Vec<u8>, inner: Vec<u8>| {
        Page::new(b"0 g 50 50 10 10 re f", &res(&pa()))
            .obj(16, &annot(4, 17, b""))
            .obj(17, &ap)
            .obj(30, &inner)
            .page_extra(b" /Annots [16 0 R]")
    };
    // Я2–Я4, Я6: `scn` в Fs (B), рисование в Fs или в Fp (C).
    let scn_fs = |cell: Vec<u8>, paint_fp: bool, page_cs: Vec<u8>| {
        let body: &[u8] = if paint_fp {
            b"/Pattern cs /P1 scn /Fp Do"
        } else {
            b"/Pattern cs /P1 scn 10 10 30 30 re f"
        };
        Page::new(b"/Fs Do", &page_res(&[&page_cs, &xobjects("/Fs 23 0 R")]))
            .obj(
                23,
                &form(
                    body,
                    Some(&page_res(&[
                        &space("CSA", &b()),
                        &patterns("/P1 12 0 R"),
                        &xobjects("/Fp 24 0 R"),
                    ])),
                    b"",
                ),
            )
            .obj(
                24,
                &form(b"10 10 30 30 re f", Some(&res(&space("CSA", &c()))), b""),
            )
            .obj(12, &cell)
    };
    let empty_cell = || cell(Some(b"<<>>"), CELL_FILL, 10);
    let bare_cell = || cell(None, CELL_FILL, 10);
    // Г2, Г3, Г5, Г6: шрифт в Fs (B), показ в Fs или в Fp (C).
    let show_fs = |font: Vec<u8>, show_fp: bool, page_cs: Vec<u8>| {
        let body: &[u8] = if show_fp {
            b"0 g BT /T3 20 Tf ET /Fp Do"
        } else {
            b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET"
        };
        Page::new(b"/Fs Do", &page_res(&[&page_cs, &xobjects("/Fs 23 0 R")]))
            .obj(
                23,
                &form(
                    body,
                    Some(&page_res(&[
                        &space("CSA", &b()),
                        b" /Font <</T3 14 0 R>>",
                        &xobjects("/Fp 24 0 R"),
                    ])),
                    b"",
                ),
            )
            .obj(
                24,
                &form(
                    b"BT 10 10 Td (A) Tj ET",
                    Some(&res(&space("CSA", &c()))),
                    b"",
                ),
            )
            .obj(14, &font)
            .obj(15, &stream(b"", GLYPH))
    };
    // D1: глиф `d1` с `/X` у вызывающих: у G1 — левая половина, у G2 — правая.
    let d1 = |via_form: bool| {
        let (proc, resources): (&[u8], Vec<u8>) = if via_form {
            (
                b"1000 0 0 0 1000 1000 d1 /F Do",
                res(&xobjects("/F 30 0 R")),
            )
        } else {
            (b"1000 0 0 0 1000 1000 d1 /X Do", b"<<>>".to_vec())
        };
        Page::new(
            b"0 g BT /T3 40 Tf ET /G1 Do /G2 Do",
            &page_res(&[b" /Font <</T3 14 0 R>>", &xobjects("/G1 31 0 R /G2 32 0 R")]),
        )
        .obj(14, &font3(Some(&resources), 15))
        .obj(15, &stream(b"", proc))
        .obj(30, &glyph_form(b"<<>>", b"/X Do"))
        .obj(41, &glyph_form(b"<<>>", b"0 0 500 1000 re f"))
        .obj(42, &glyph_form(b"<<>>", b"500 0 500 1000 re f"))
        .obj(
            31,
            &form(
                b"BT 0 30 Td (A) Tj ET",
                Some(&res(&xobjects("/X 41 0 R"))),
                b"",
            ),
        )
        .obj(
            32,
            &form(
                b"BT 50 30 Td (A) Tj ET",
                Some(&res(&xobjects("/X 42 0 R"))),
                b"",
            ),
        )
    };
    let mut all = vec![
        Case::new("inh_F5", t, fo_lacks(Some(b"<<>>")), Accepted)
            .spots(&[SPOT_A])
            .sections(IN_W)
            .stream(25, FILL)
            .note("pdf.gs_accepted", ACCEPTED, 25, Some(b"/CSA cs")),
        Case::new("inh_F6", t, fo_lacks(None), Accepted)
            .spots(&[SPOT_A])
            .sections(IN_W)
            .stream(25, FILL)
            .note("pdf.gs_accepted", ACCEPTED, 25, Some(b"/CSA cs")),
        Case::new(
            "inh_F7",
            t,
            Page::new(b"/F1 Do", &page_res(&[&pa(), &xobjects("/F1 24 0 R")]))
                .obj(
                    24,
                    &form(
                        b"/F2 Do",
                        Some(&page_res(&[&space("CSA", &b()), &xobjects("/F2 25 0 R")])),
                        b"",
                    ),
                )
                .obj(
                    25,
                    &form(
                        b"/F3 Do",
                        Some(&page_res(&[&space("CSA", &c()), &xobjects("/F3 26 0 R")])),
                        b"",
                    ),
                )
                .obj(26, &form(FILL, Some(b"<<>>"), b"")),
            Accepted,
        )
        .spots(&[SPOT_C])
        .sections(IN_W)
        .stream(26, FILL)
        .note("pdf.gs_accepted", ACCEPTED, 26, Some(b"/CSA cs")),
        Case::new(
            "inh_F8",
            t,
            Page::new(
                b"/Fo Do",
                &page_res(&[&pa(), &xobjects("/Fo 24 0 R /Fi 25 0 R")]),
            )
            .obj(24, &form(b"/Fi Do", None, b""))
            .obj(25, &form(FILL, Some(b"<<>>"), b"")),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(25, FILL)
        .stream(24, b"/Fi Do")
        .note("pdf.gs_accepted", ACCEPTED, 25, Some(b"/CSA cs"))
        .note("pdf.content", PAGE_RES, 24, Some(b"/Fi Do")),
        Case::new(
            "inh_F9_tf",
            t,
            categories(b"0 g BT /F1 20 Tf 10 10 Td (A) Tj ET"),
            Accepted,
        )
        .sections(IN_W)
        .stream(23, b"0 g BT /F1 20 Tf 10 10 Td (A) Tj ET")
        .note("pdf.gs_accepted", ACCEPTED, 23, Some(b"/F1 20 Tf")),
        Case::new("inh_F9_sh", t, categories(b"/Sh1 sh"), Accepted)
            .spots(&[SPOT_A])
            .sections(IN_W)
            .stream(23, b"/Sh1 sh")
            .note("pdf.gs_accepted", ACCEPTED, 23, Some(b"/Sh1 sh")),
        Case::new(
            "inh_F9_scn",
            t,
            categories(b"/Pattern cs /P1 scn 10 10 30 30 re f"),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(23, b"/Pattern cs /P1 scn 10 10 30 30 re f")
        .note("pdf.gs_accepted", ACCEPTED, 23, Some(b"/P1 scn")),
        Case::new(
            "inh_F9_bdc",
            t,
            categories(b"/OC /oc1 BDC 0 0 0 1 k 0 0 50 50 re f EMC"),
            Accepted,
        )
        .sections(IN_W)
        .stream(23, b"/OC /oc1 BDC 0 0 0 1 k 0 0 50 50 re f EMC")
        .note("pdf.gs_accepted", ACCEPTED, 23, Some(b"/OC /oc1 BDC")),
        Case::new(
            "inh_F11b",
            t,
            Page::new(b"/Fm Do", &res(&xobjects("/Fm 23 0 R"))).obj(23, &form(FILL, None, b"")),
            G,
        )
        .sections(IN_NONE)
        .stream(23, FILL)
        .note("pdf.gs_repair", "not found", 23, Some(b"/CSA cs")),
        // ---- форма в ячейке, глифе, виде
        Case::new(
            "inh_B2",
            t,
            Page::new(
                b"/Pattern cs /P1 scn /Fm Do",
                &page_res(&[&pa(), &patterns("/P1 12 0 R"), &xobjects("/Fm 23 0 R")]),
            )
            .obj(12, &form_do())
            .obj(30, &form(CELL_FILL, Some(b"<<>>"), b""))
            .obj(
                23,
                &form(b"10 10 30 30 re f", Some(&res(&space("CSA", &c()))), b""),
            ),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(30, CELL_FILL)
        .note("pdf.gs_accepted", ACCEPTED, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_B3",
            t,
            Page::new(b"/Fm Do", &res(&xobjects("/Fm 23 0 R")))
                .obj(
                    23,
                    &form(
                        b"/Pattern cs /P1 scn 10 10 30 30 re f",
                        Some(&page_res(&[&space("CSA", &c()), &patterns("/P1 12 0 R")])),
                        b"",
                    ),
                )
                .obj(12, &form_do())
                .obj(30, &form(CELL_FILL, Some(b"<<>>"), b"")),
            G,
        )
        .spots(&[SPOT_C])
        .sections(IN_WE)
        .stream(30, CELL_FILL)
        .note("pdf.gs_repair", BELOW, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_B4",
            t,
            Page::new(
                b"/Pattern cs /P1 scn 10 10 30 30 re f",
                &page_res(&[&pa(), &patterns("/P1 12 0 R")]),
            )
            .obj(
                12,
                &cell(
                    Some(&page_res(&[&space("CSA", &b()), &xobjects("/F 30 0 R")])),
                    b"/F Do",
                    10,
                ),
            )
            .obj(30, &form(CELL_FILL, None, b"")),
            Accepted,
        )
        .spots(&[SPOT_B])
        .sections(IN_W)
        .stream(30, CELL_FILL)
        .note("pdf.gs_accepted", CALLER_RES, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_B5",
            t,
            Page::new(
                b"0 g BT /T3 20 Tf ET /Fp Do",
                &page_res(&[&pa(), b" /Font <</T3 14 0 R>>", &xobjects("/Fp 24 0 R")]),
            )
            .obj(
                24,
                &form(
                    b"BT 10 10 Td (A) Tj ET",
                    Some(&res(&space("CSA", &c()))),
                    b"",
                ),
            )
            .obj(14, &font3(Some(&res(&xobjects("/F 30 0 R"))), 15))
            .obj(15, &glyph_do())
            .obj(30, &glyph_fill()),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(30, b"/CSA cs 1 scn 0 0 800 800 re f")
        .note("pdf.gs_accepted", ACCEPTED, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_B6",
            t,
            Page::new(b"/Fm Do", &res(&xobjects("/Fm 23 0 R")))
                .obj(
                    23,
                    &form(
                        b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET",
                        Some(&page_res(&[&space("CSA", &c()), b" /Font <</T3 14 0 R>>"])),
                        b"",
                    ),
                )
                .obj(14, &font3(Some(&res(&xobjects("/F 30 0 R"))), 15))
                .obj(15, &glyph_do())
                .obj(30, &glyph_fill()),
            G,
        )
        .spots(&[SPOT_C])
        .sections(IN_WE)
        .stream(30, b"/CSA cs 1 scn 0 0 800 800 re f")
        .note("pdf.gs_repair", BELOW, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_B7a",
            t,
            annotated(
                ap_form(
                    &page_res(&[&space("CSA", &b()), &xobjects("/F 30 0 R")]),
                    b"/F Do",
                ),
                form(CELL_FILL, None, b""),
            ),
            Accepted,
        )
        .spots(&[SPOT_B])
        .sections(IN_W)
        .stream(30, CELL_FILL)
        .note("pdf.gs_accepted", CALLER_RES, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_B7b",
            t,
            annotated(
                ap_form(&res(&xobjects("/F 30 0 R")), b"/F Do"),
                form(CELL_FILL, Some(b"<<>>"), b""),
            ),
            Accepted,
        )
        .spots(&[SPOT_A])
        .sections(IN_W)
        .stream(30, CELL_FILL)
        .note("pdf.gs_accepted", ACCEPTED, 30, Some(b"/CSA cs")),
        // ---- ячейка паттерна
        Case::new("inh_P2a", t, scn_fs(empty_cell(), false, pa()), Two)
            .spots(&[SPOT_A])
            .sections(IN_NONE)
            .stream(12, CELL_FILL)
            .note("pdf.content", PAGE_FIRST, 12, Some(b"/CSA cs")),
        Case::new("inh_P2b", t, scn_fs(empty_cell(), true, pa()), Two)
            .spots(&[SPOT_A])
            .sections(IN_NONE)
            .stream(12, CELL_FILL)
            .note("pdf.content", PAGE_FIRST, 12, Some(b"/CSA cs")),
        Case::new("inh_P3a", t, scn_fs(empty_cell(), false, Vec::new()), G)
            .spots(&[SPOT_B])
            .sections(IN_E)
            .stream(12, CELL_FILL)
            .note("pdf.gs_repair", BELOW, 12, Some(b"/CSA cs")),
        Case::new("inh_P3b", t, scn_fs(empty_cell(), true, Vec::new()), G)
            .spots(&[SPOT_C])
            .sections(IN_E)
            .stream(12, CELL_FILL)
            .note("pdf.gs_repair", BELOW, 12, Some(b"/CSA cs")),
        Case::new("inh_P4", t, scn_fs(bare_cell(), false, pa()), A)
            .spots(&[SPOT_A])
            .sections(IN_NONE)
            .stream(12, CELL_FILL)
            .note("pdf.content", PAGE_RES, 12, Some(b"/CSA cs")),
        Case::new(
            "inh_P5",
            t,
            Page::new(
                b"/Pattern cs /P1 scn 10 10 30 30 re f",
                &page_res(&[&pa(), &patterns("/P1 12 0 R")]),
            )
            .obj(12, &bare_cell()),
            A,
        )
        .spots(&[SPOT_A])
        .sections(IN_NONE)
        .stream(12, CELL_FILL)
        .note("pdf.content", PAGE_RES, 12, Some(b"/CSA cs")),
        Case::new("inh_P6", t, scn_fs(bare_cell(), true, Vec::new()), G)
            .spots(&[SPOT_C])
            .sections(IN_E)
            .stream(12, CELL_FILL)
            .note("pdf.gs_repair", BELOW, 12, Some(b"/CSA cs")),
        Case::new(
            "inh_P7",
            t,
            Page::new(
                b"/Pattern cs /P1 scn 0 0 100 100 re f",
                &page_res(&[&pa(), &patterns("/P1 12 0 R")]),
            )
            .obj(
                12,
                &cell(
                    Some(&page_res(&[&space("CSA", &b()), &patterns("/P2 13 0 R")])),
                    b"/Pattern cs /P2 scn 0 0 50 50 re f",
                    50,
                ),
            )
            .obj(13, &empty_cell()),
            Two,
        )
        .spots(&[SPOT_A])
        .sections(IN_NONE)
        .stream(13, CELL_FILL)
        .note("pdf.content", PAGE_FIRST, 13, Some(b"/CSA cs")),
        // ---- глиф Type 3
        Case::new(
            "inh_T2a",
            t,
            show_fs(font3(Some(b"<<>>"), 15), false, pa()),
            Two,
        )
        .spots(&[SPOT_A])
        .sections(IN_NONE)
        .stream(15, GLYPH)
        .note("pdf.content", PAGE_FIRST, 15, Some(b"/CSA cs")),
        Case::new(
            "inh_T2b",
            t,
            show_fs(font3(Some(b"<<>>"), 15), true, pa()),
            Two,
        )
        .spots(&[SPOT_A])
        .sections(IN_NONE)
        .stream(15, GLYPH)
        .note("pdf.content", PAGE_FIRST, 15, Some(b"/CSA cs")),
        Case::new(
            "inh_T2c",
            t,
            Page::new(
                b"0 g BT /T3 20 Tf ET /Fp Do",
                &page_res(&[&pa(), b" /Font <</T3 14 0 R>>", &xobjects("/Fp 24 0 R")]),
            )
            .obj(
                24,
                &form(
                    b"BT 10 10 Td (A) Tj ET",
                    Some(&res(&space("CSA", &c()))),
                    b"",
                ),
            )
            .obj(14, &font3(Some(b"<<>>"), 15))
            .obj(15, &stream(b"", GLYPH)),
            Two,
        )
        .spots(&[SPOT_A])
        .sections(IN_NONE)
        .stream(15, GLYPH)
        .note("pdf.content", PAGE_FIRST, 15, Some(b"/CSA cs")),
        Case::new(
            "inh_T3a",
            t,
            show_fs(font3(Some(b"<<>>"), 15), false, Vec::new()),
            G,
        )
        .spots(&[SPOT_B])
        .sections(IN_E)
        .stream(15, GLYPH)
        .note("pdf.gs_repair", BELOW, 15, Some(b"/CSA cs")),
        Case::new(
            "inh_T3b",
            t,
            show_fs(font3(Some(b"<<>>"), 15), true, Vec::new()),
            G,
        )
        .spots(&[SPOT_C])
        .sections(IN_E)
        .stream(15, GLYPH)
        .note("pdf.gs_repair", BELOW, 15, Some(b"/CSA cs")),
        Case::new("inh_T5a", t, show_fs(font3(None, 15), false, pa()), Two)
            .spots(&[SPOT_A])
            .sections(IN_NONE)
            .stream(15, GLYPH)
            .note("pdf.content", PAGE_RES, 15, Some(b"/CSA cs")),
        Case::new("inh_T5b", t, show_fs(font3(None, 15), true, pa()), Two)
            .spots(&[SPOT_A])
            .sections(IN_NONE)
            .stream(15, GLYPH)
            .note("pdf.content", PAGE_RES, 15, Some(b"/CSA cs")),
        Case::new("inh_T6a", t, show_fs(font3(None, 15), false, Vec::new()), G)
            .spots(&[SPOT_B])
            .sections(IN_E)
            .stream(15, GLYPH)
            .note("pdf.gs_repair", BELOW, 15, Some(b"/CSA cs")),
        Case::new("inh_T6b", t, show_fs(font3(None, 15), true, Vec::new()), G)
            .spots(&[SPOT_C])
            .sections(IN_E)
            .stream(15, GLYPH)
            .note("pdf.gs_repair", BELOW, 15, Some(b"/CSA cs")),
        Case::new(
            "inh_T7",
            t,
            Page::new(
                b"0 g BT /T3a 20 Tf 10 10 Td (A) Tj ET",
                &page_res(&[&pa(), b" /Font <</T3a 18 0 R>>"]),
            )
            .obj(
                18,
                &font3(
                    Some(&page_res(&[&space("CSA", &b()), b" /Font <</T3b 14 0 R>>"])),
                    16,
                ),
            )
            .obj(
                16,
                &stream(b"", b"1000 0 d0 BT /T3b 1000 Tf 0 0 Td (A) Tj ET"),
            )
            .obj(14, &font3(Some(b"<<>>"), 15))
            .obj(15, &stream(b"", GLYPH)),
            Two,
        )
        .spots(&[SPOT_A])
        .sections(IN_NONE)
        .stream(15, GLYPH)
        .note("pdf.content", PAGE_FIRST, 15, Some(b"/CSA cs")),
        Case::new("inh_D1g", t, d1(false), G)
            .sections(IN_E)
            .stream(15, b"1000 0 0 0 1000 1000 d1 /X Do")
            .note("pdf.gs_repair", BELOW, 15, Some(b"/X Do")),
        Case::new("inh_D1f", t, d1(true), G)
            .sections(IN_WE)
            .stream(30, b"/X Do")
            .note("pdf.gs_repair", BELOW, 30, Some(b"/X Do")),
        // ---- вид аннотации
        Case::new(
            "inh_A3",
            t,
            Page::new(b"0 g 50 50 10 10 re f", b"<<>>")
                .obj(16, &annot(4, 17, b""))
                .obj(17, &ap_form(b"<<>>", b"/CSA cs 1 scn 0 0 30 30 re f"))
                .page_extra(b" /Annots [16 0 R]"),
            G,
        )
        .sections(IN_NONE)
        .stream(17, b"/CSA cs 1 scn 0 0 30 30 re f")
        .note("pdf.gs_repair", "not found", 17, Some(b"/CSA cs")),
    ];
    // Маски: тела `/Fw`, как в `measure.py` (белое слева и справа).
    all.extend(
        mask_rows(b"1 g 0 0 50 100 re f", b"1 g 50 0 50 100 re f")
            .into_iter()
            .map(|(case, _, _)| case),
    );
    // Повтор и промах (правка 4): итог кадра зависит от вызывающих, `inks` = `run`.
    let two_callers = |content: &[u8], page_cs: Vec<u8>| {
        Page::new(
            content,
            &page_res(&[&page_cs, &xobjects("/F 30 0 R /G 31 0 R")]),
        )
        .obj(30, &form(FILL, Some(b"<<>>"), b""))
        .obj(
            31,
            &form(
                b"/F Do",
                Some(&page_res(&[&space("CSA", &b()), &xobjects("/F 30 0 R")])),
                b"",
            ),
        )
    };
    all.extend([
        Case::new("inh_F10", t, two_callers(b"/F Do /G Do", pa()), Accepted)
            .spots(&[SPOT_A, SPOT_B])
            .sections(IN_W)
            .stream(30, FILL)
            .note("pdf.gs_accepted", ACCEPTED, 30, Some(b"/CSA cs")),
        Case::new("inh_N1", t, two_callers(b"/F Do /G Do", Vec::new()), G)
            .spots(&[SPOT_B])
            .sections(IN_W)
            .stream(30, FILL)
            .note("pdf.gs_repair", "not found", 30, Some(b"/CSA cs"))
            .note("pdf.gs_accepted", ACCEPTED, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_Z1",
            t,
            Page::new(
                b"/G Do /H Do",
                &page_res(&[&pa(), &xobjects("/G 31 0 R /H 32 0 R")]),
            )
            .obj(30, &form(FILL, Some(b"<<>>"), b""))
            .obj(
                31,
                &form(
                    b"/F Do",
                    Some(&page_res(&[&space("CSB", &b()), &xobjects("/F 30 0 R")])),
                    b"",
                ),
            )
            .obj(
                32,
                &form(
                    b"/G Do",
                    Some(&page_res(&[&space("CSA", &b()), &xobjects("/G 31 0 R")])),
                    b"",
                ),
            ),
            Accepted,
        )
        .spots(&[SPOT_A, SPOT_B])
        .sections(IN_W)
        .stream(30, FILL)
        .note("pdf.gs_accepted", ACCEPTED, 30, Some(b"/CSA cs")),
        Case::new(
            "inh_T8",
            t,
            Page::new(
                b"0 g BT /T3 20 Tf ET /G1 Do /G2 Do",
                &page_res(&[b" /Font <</T3 14 0 R>>", &xobjects("/G1 31 0 R /G2 32 0 R")]),
            )
            .obj(14, &font3(Some(b"<<>>"), 15))
            .obj(15, &stream(b"", GLYPH))
            .obj(
                31,
                &form(
                    b"BT 10 10 Td (A) Tj ET",
                    Some(&res(&space("CSA", &b()))),
                    b"",
                ),
            )
            .obj(
                32,
                &form(
                    b"BT 60 60 Td (A) Tj ET",
                    Some(&res(&space("CSA", &c()))),
                    b"",
                ),
            ),
            G,
        )
        .spots(&[SPOT_B, SPOT_C])
        .sections(IN_E)
        .stream(15, GLYPH)
        .note("pdf.gs_repair", BELOW, 15, Some(b"/CSA cs")),
        Case::new(
            "inh_N2",
            t,
            Page::new(
                b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET /G Do",
                &page_res(&[b" /Font <</T3 14 0 R>>", &xobjects("/G 31 0 R")]),
            )
            .obj(14, &font3(Some(b"<<>>"), 15))
            .obj(15, &stream(b"", GLYPH))
            .obj(
                31,
                &form(
                    b"0 g BT /T3 20 Tf 60 60 Td (A) Tj ET",
                    Some(&page_res(&[&space("CSA", &b()), b" /Font <</T3 14 0 R>>"])),
                    b"",
                ),
            ),
            G,
        )
        .spots(&[SPOT_B])
        .sections(IN_E)
        .stream(15, GLYPH)
        .note("pdf.gs_repair", "not found", 15, Some(b"/CSA cs"))
        .note("pdf.gs_repair", BELOW, 15, Some(b"/CSA cs")),
    ]);
    // М7: нет нигде — маска пуста.
    all.push(
        Case::new(
            "inh_M7",
            t,
            Page::new(PAINT, &res(GS1)).obj(20, &mask_group(Some(b"<<>>"), b"/Fw Do")),
            G,
        )
        .sections(IN_NONE)
        .stream(20, b"/Fw Do")
        .note("pdf.gs_repair", "not found", 20, Some(b"/Fw Do")),
    );
    all
}

/// Бриф S1-14, Р14: `i` больше 1 и неизвестное намерение в `ri` и `/RI` — по замерам
/// ревьюера брифа (`review.md`, повторное ревью, п. 1): gs жалуется и рисует как
/// RelativeColorimetric, остальные ключи ExtGState действуют.
pub fn r4() -> Vec<Case> {
    use Class::*;
    let t = "S1-14 Р14";
    const C: &[u8] = b"1 0 0 0 k 10 10 20 20 re f\n";
    let p = |content: &[u8]| {
        Page::new(
            content,
            b"<</ExtGState <</Bogus <</RI /Bogus /LW 3>> /Perc <</RI /Perceptual>>>>>>",
        )
    };
    vec![
        Case::new("flatness_2", t, p(&cat(&[b"2 i ", C])), One),
        Case::new("ri_perceptual", t, p(&cat(&[b"/Perceptual ri ", C])), One),
        Case::new(
            "ri_unknown_after_perceptual",
            t,
            p(&cat(&[b"/Perceptual ri /Bogus ri ", C])),
            A,
        )
        .note(
            "pdf.content",
            "unknown rendering intent ri",
            4,
            Some(b"/Bogus ri"),
        ),
        Case::new("ext_ri_perceptual", t, p(&cat(&[b"/Perc gs ", C])), One),
        Case::new("ext_ri_unknown", t, p(&cat(&[b"/Bogus gs ", C])), A).note(
            "pdf.content",
            "unknown rendering intent /RI",
            4,
            Some(b"/Bogus gs"),
        ),
    ]
}

/// Бриф S1-24, Р10: коды концов и стыков gs, целое вещественным, отрицательная фаза,
/// ExtGState — порядок gs и остановка на первом неверном ключе. Ответ gs — замер З3
/// (`docs/tasks/S1-24/measurements.md` §2.5, `step0.py z3ops`).
pub fn s124() -> Vec<Case> {
    use Class::*;
    let t = "S1-24 Р10";
    const S: &[u8] = b"0 0 0 1 K 6 w 10 10 m 30 10 l 30 30 l S\n";
    let p = |content: &[u8]| {
        Page::new(
            content,
            b"<</ExtGState <</Real <</LC 1.0>> /RealJ <</LJ 1.0>> /Tri <</LC 3>> \
              /NoJoin <</LJ 3>> /TriJ <</LJ 4>> /Phase <</D [[4 2] -1]>> \
              /Stop <</LW 2 /LC 5 /LJ 1>> /Ml <</ML 0.5>> /Frac <</LC 1.5>>>>>>",
        )
    };
    vec![
        Case::new("cap_real", t, p(&cat(&[b"1.0 J ", S])), A).note(
            "pdf.content",
            "an integer written as a real",
            4,
            Some(b"1.0 J"),
        ),
        Case::new("join_real", t, p(&cat(&[b"1.0 j ", S])), A).note(
            "pdf.content",
            "an integer written as a real",
            4,
            Some(b"1.0 j"),
        ),
        Case::new("cap_3", t, p(&cat(&[b"3 J ", S])), Two).note(
            "pdf.content",
            "gs extension",
            4,
            Some(b"3 J"),
        ),
        Case::new("join_3", t, p(&cat(&[b"3 j ", S])), Two).note(
            "pdf.content",
            "gs extension",
            4,
            Some(b"3 j"),
        ),
        Case::new("join_4", t, p(&cat(&[b"4 j ", S])), Two).note(
            "pdf.content",
            "gs extension",
            4,
            Some(b"4 j"),
        ),
        Case::new("cap_frac", t, p(&cat(&[b"1.5 J ", S])), G).note(
            "pdf.gs_repair",
            "J outside",
            4,
            Some(b"1.5 J"),
        ),
        Case::new("join_5", t, p(&cat(&[b"5 j ", S])), G).note(
            "pdf.gs_repair",
            "j outside",
            4,
            Some(b"5 j"),
        ),
        Case::new("dash_phase_negative", t, p(&cat(&[b"[4 2] -1 d ", S])), One),
        Case::new("ext_lc_real", t, p(&cat(&[b"/Real gs ", S])), A).note(
            "pdf.content",
            "an integer written as a real",
            4,
            Some(b"/Real gs"),
        ),
        Case::new("ext_lj_real", t, p(&cat(&[b"/RealJ gs ", S])), A).note(
            "pdf.content",
            "an integer written as a real",
            4,
            Some(b"/RealJ gs"),
        ),
        Case::new("ext_lc_3", t, p(&cat(&[b"/Tri gs ", S])), Two).note(
            "pdf.content",
            "gs extension",
            4,
            Some(b"/Tri gs"),
        ),
        Case::new("ext_lj_3", t, p(&cat(&[b"/NoJoin gs ", S])), Two).note(
            "pdf.content",
            "gs extension",
            4,
            Some(b"/NoJoin gs"),
        ),
        Case::new("ext_lj_4", t, p(&cat(&[b"/TriJ gs ", S])), Two).note(
            "pdf.content",
            "gs extension",
            4,
            Some(b"/TriJ gs"),
        ),
        Case::new(
            "ext_dash_phase_negative",
            t,
            p(&cat(&[b"/Phase gs ", S])),
            One,
        ),
        Case::new("ext_stop", t, p(&cat(&[b"/Stop gs ", S])), G).note(
            "pdf.gs_repair",
            "stops parsing ExtGState",
            4,
            Some(b"/Stop gs"),
        ),
        Case::new("ext_ml_half", t, p(&cat(&[b"/Ml gs ", S])), G).note(
            "pdf.gs_repair",
            "/ML ExtGState is less than 1",
            4,
            Some(b"/Ml gs"),
        ),
        Case::new("ext_lc_frac", t, p(&cat(&[b"/Frac gs ", S])), G).note(
            "pdf.gs_repair",
            "/LC ExtGState is fractional",
            4,
            Some(b"/Frac gs"),
        ),
    ]
}

/// Строки Р3 брифа S1-20: ExtGState прозрачности и словари `/Group` по замерам
/// `docs/tasks/S1-20/measurements.md` (`method/m_review.py`, `m_extg.py`).
fn transparency() -> Vec<Case> {
    use Class::*;
    let t = "S1-20 Р3";
    let fill: &[u8] = b"/E gs 0 0 0 1 k 10 10 30 30 re f";
    let ext = |keys: &str| format!("<</ExtGState <</E <<{keys}>> /M <</ca 0.5>>>>>>").into_bytes();
    let mask_group = |group: &[u8]| {
        stream(
            &cat(&[
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                group,
                b" /Resources <<>>",
            ]),
            b"0.5 g 0 0 100 100 re f",
        )
    };
    let image_smask = stream(
        b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        b"\x00\x80\xc0\xff",
    );
    vec![
        // Р3 п. 5: неизвестное имя — gs с ошибкой останавливает разбор ExtGState.
        Case::new("bm_unknown", t, Page::new(fill, &ext("/BM /Foo /ca 0.5")), G).note(
            "pdf.gs_repair",
            "/BM /Foo",
            4,
            Some(b"/E gs"),
        ),
        Case::new("bm_array", t, Page::new(fill, &ext("/BM [/Foo /Multiply]")), One),
        Case::new("bm_soft_light", t, Page::new(fill, &ext("/BM /SoftLight")), One),
        Case::new(
            "bm_compatible_overprint",
            t,
            Page::new(fill, &ext("/BM /CompatibleOverprint")),
            One,
        ),
        // Р3 п. 6: имя найденного ресурса — пропуск молча; не найден — Г.
        Case::new("smask_name_found", t, Page::new(fill, &ext("/SMask /M")), Two).note(
            "pdf.content",
            "/SMask /M",
            4,
            Some(b"/E gs"),
        ),
        Case::new("smask_name_missing", t, Page::new(fill, &ext("/SMask /Nope")), G),
        Case::new("smask_number", t, Page::new(fill, &ext("/SMask 5")), Two),
        // `research/22` §16: словарь маски при разборе не проверяется, жалоба — при маске.
        Case::new(
            "smask_subtype_unknown",
            t,
            Page::new(fill, &ext("/SMask <</S /Foo /G 18 0 R>>"))
                .obj(18, &mask_group(b" /Group <</S /Transparency /CS /DeviceGray>>")),
            G,
        ),
        Case::new(
            "smask_no_group_key",
            t,
            Page::new(fill, &ext("/SMask <</S /Luminosity>> /ca 0.5")),
            G,
        ),
        // Р3 п. 4: вне [0, 1] gs зажимает с предупреждением.
        Case::new("ca_above", t, Page::new(fill, &ext("/ca 1.5")), G),
        Case::new("stroke_alpha_below", t, Page::new(fill, &ext("/CA -1")), G),
        // Р3 п. 1, 2: словари `/Group` не `/S /Transparency` gs молча считает группой.
        Case::new(
            "form_group_subtype",
            t,
            Page::new(
                b"/M gs /F Do",
                b"<</ExtGState <</M <</ca 0.5>>>> /XObject <</F 10 0 R>>>>",
            )
                .obj(10, &form(b"0 0 0 1 k 0 0 50 50 re f", Some(b"<<>>"), b" /Group <</S /Foo>>")),
            One,
        ),
        Case::new(
            "page_group_colorspace",
            t,
            Page::new(b"/M gs 0 0 0 1 k 0 0 50 50 re f", &ext("/ca 1"))
                .page_extra(b" /Group <</S /Transparency /ColorSpace /DeviceRGB>>"),
            One,
        ),
        Case::new(
            "page_group_no_subtype",
            t,
            Page::new(b"/M gs 0 0 0 1 k 0 0 50 50 re f", &ext("/ca 1"))
                .page_extra(b" /Group <</CS /DeviceRGB>>"),
            One,
        ),
        Case::new(
            "mask_group_subtype",
            t,
            Page::new(fill, &ext("/SMask <</S /Luminosity /G 18 0 R>>"))
                .obj(18, &mask_group(b" /Group <</S /Foo /CS /DeviceGray>>")),
            One,
        ),
        // Р3 п. 8: изображение с `/SMask` при маске состояния.
        Case::new(
            "image_smask_in_mask",
            t,
            Page::new(
                b"/E gs q 50 0 0 50 10 10 cm /Im Do Q",
                b"<</ExtGState <</E <</SMask <</S /Luminosity /G 18 0 R>>>>>> /XObject <</Im 11 0 R>>>>",
            )
            .obj(18, &mask_group(b" /Group <</S /Transparency /CS /DeviceGray>>"))
            .obj(
                11,
                &stream(
                    b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 12 0 R",
                    &[0u8; 16],
                ),
            )
            .obj(12, &image_smask),
            One,
        ),
    ]
}

/// Строки брифа S1-15, Р10: имена-префиксы `None`, `All` в DeviceN, `/OPM` по порядку
/// gs, параметры устройства. Ответ gs — `research/23` §1.3, §1.4 (замеры), замер П1
/// (`docs/tasks/S1-15/measurements.md`), `research/22` §16 (замеры порядка ExtGState).
pub fn r10() -> Vec<Case> {
    use Class::*;
    let t = "S1-15 Р10";
    let space = |key: &str, value: &str| format!("<</ColorSpace <</{key} {value}>>>>");
    let f1 = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>";
    let separation = |name: &str| space("X", &format!("[/Separation /{name} /DeviceCMYK {f1}]"));
    let device_n = |names: &str| {
        let n = names.split_whitespace().count();
        let domain = vec!["0 1"; n].join(" ");
        let pops = vec!["pop"; n].join(" ");
        (
            space("X", &format!("[/DeviceN [{names}] /DeviceCMYK 10 0 R]")),
            stream(
                format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]").as_bytes(),
                format!("{{ {pops} 0 0 0 1 }}").as_bytes(),
            ),
        )
    };
    let fill = |components: &str| format!("/X cs {components} scn 10 10 20 20 re f\n");
    let mut rows = Vec::new();
    // Separation с именами `N`, `No`, `Non` (и DeviceN `[/No /Non]` ниже) — краски по
    // стандарту (S1-50 Ц5а, ISO 32000-2 §8.6.6.4), gs их красками не считает: строки ушли из
    // набора с эталонами gs в `rules.rs` (`none_prefix_names_are_inks`).
    rows.push(
        Case::new(
            "sep_nonex",
            t,
            Page::new(fill("0.5").as_bytes(), separation("Nonex").as_bytes()),
            One,
        )
        .spots(&[b"Nonex"]),
    );
    // DeviceN: `None` — не краска, найденные имена — плашки (§1.3, замер).
    let (resources, function) = device_n("/None /SpotB");
    let mut page = Page::new(fill("0.5 0.25").as_bytes(), resources.as_bytes());
    page.objects.insert(10, function);
    rows.push(Case::new("devn_none_spot", t, page, One).spots(&[SPOT_B]));
    // Р10 п. 3: `All` среди нескольких имён — плашка `All` и жалоба gs (§1.4, замер).
    // `All` в ёмкость не входит: при одной SpotZ в ресурсах `All` занимает её место,
    // SpotZ сброшена (как О7); с ещё одним именем в ресурсах — обе плашки.
    let (resources, function) = device_n("/All /SpotZ");
    let mut page = Page::new(fill("0.5 0.25").as_bytes(), resources.as_bytes());
    page.objects.insert(10, function);
    rows.push(
        Case::new("devn_all_among", t, page, G)
            .spots(&[b"All"])
            .drop()
            .note(
                "pdf.gs_repair",
                "DeviceN with the name All",
                4,
                Some(b"/X cs"),
            ),
    );
    let (resources, function) = device_n("/All /SpotZ");
    let resources = resources.replace(
        ">>>>",
        &format!(" /Y [/Separation /SpotQ /DeviceCMYK {f1}]>>>>"),
    );
    let mut page = Page::new(fill("0.5 0.25").as_bytes(), resources.as_bytes());
    page.objects.insert(10, function);
    rows.push(
        Case::new("devn_all_among_room", t, page, G)
            .spots(&[b"All", b"SpotZ"])
            .note(
                "pdf.gs_repair",
                "DeviceN with the name All",
                4,
                Some(b"/X cs"),
            ),
    );
    // DeviceN с одним `All` — Separation `All`, плашек нет (§1.4, замер); gs при этом
    // жалуется (`A DeviceN space used the /All ink name.`, замер этой таблицы).
    let (resources, function) = device_n("/All");
    let mut page = Page::new(fill("0.25").as_bytes(), resources.as_bytes());
    page.objects.insert(10, function);
    rows.push(Case::new("devn_all_single", t, page, G).note(
        "pdf.gs_repair",
        "DeviceN with the name All",
        4,
        Some(b"/X cs"),
    ));
    // Р10 п. 9 (замена координатора): `/OPM` по порядку gs (`research/22` §16).
    let ext = |dict: &str| format!("<</ExtGState <</E {dict}>>>>");
    let paint = b"/E gs 1 0 0 0 k 10 10 20 20 re f\n";
    for (name, dict, class) in [
        ("opm_2_stops", "<</OP true /OPM 2>>", G),
        ("opm_1_5_stops", "<</OP true /OPM 1.5>>", G),
        ("opm_name_stops", "<</OP true /OPM /x>>", G),
        ("opm_real_one", "<</OP true /OPM 1.0>>", A),
        ("opm_low_bits", "<</OP true /OPM 4294967297>>", One),
    ] {
        let mut row = Case::new(name, t, Page::new(paint, ext(dict).as_bytes()), class);
        row = match class {
            G => row.note(
                "pdf.gs_repair",
                "/OPM is neither 0 nor 1",
                4,
                Some(b"/E gs"),
            ),
            A => row.note("pdf.content", "/OPM is a real", 4, Some(b"/E gs")),
            _ => row,
        };
        rows.push(row);
    }
    // Р10 п. 10, замер П1: параметры устройства.
    for (name, dict, class, text) in [
        ("tr_identity", "<</TR /Identity>>", One, ""),
        ("tr2_default", "<</TR2 /Default>>", One, ""),
        (
            "tr_default",
            "<</TR /Default>>",
            G,
            "/TR or /TR2 with an invalid name",
        ),
        ("bg2_default", "<</BG2 /Default /UCR2 /Default>>", One, ""),
        (
            "tr_function",
            "<</TR <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2>>>>",
            One,
            "",
        ),
        ("tr2_stream", "<</TR2 11 0 R>>", One, ""),
        ("tr_array", "<</TR [11 0 R 11 0 R 11 0 R 11 0 R]>>", One, ""),
        (
            "ht_transfer_stream",
            "<</HT <</HalftoneType 1 /Frequency 30 /Angle 45 /SpotFunction /Round \
             /TransferFunction 11 0 R>>>>",
            One,
            "",
        ),
        (
            "ht_transfer_dict",
            "<</HT <</HalftoneType 1 /Frequency 30 /Angle 45 /SpotFunction /Round \
             /TransferFunction <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>>>",
            G,
            "/TransferFunction of the halftone",
        ),
        // Остановки `research/22` §16.2 (промежуточное ревью диффа S1-15, п. 4).
        (
            "bg2_number",
            "<</BG2 5>>",
            G,
            "/BG2 ExtGState has an invalid type",
        ),
        (
            "bg_number",
            "<</BG 5>>",
            G,
            "/BG ExtGState has an invalid type",
        ),
        ("ht_name", "<</HT /Foo>>", G, "/HT as a name"),
        (
            "bg_two_outputs",
            "<</BG <</FunctionType 2 /Domain [0 1] /C0 [0 0] /C1 [1 1] /N 1>>>>",
            G,
            "does not have 1 output",
        ),
        (
            "tr_identity_array",
            "<</TR [/Identity /Identity /Identity /Identity]>>",
            One,
            "",
        ),
        (
            "lc_stops_tr",
            "<</LC 5 /TR 11 0 R>>",
            G,
            "/LC ExtGState is outside 0…3",
        ),
    ] {
        let mut page = Page::new(paint, ext(dict).as_bytes());
        page.objects.insert(
            11,
            stream(b"/FunctionType 4 /Domain [0 1] /Range [0 1]", b"{ }"),
        );
        let mut row = Case::new(name, t, page, class);
        if class == G {
            row = row.note("pdf.gs_repair", text, 4, Some(b"/E gs"));
        }
        rows.push(row);
    }
    rows
}

/// Посадка Ц6 S1-50 (решение 2026-12-05; ISO 32000-2 §7.8.3): строки, ушедшие по стандарту
/// из ожидания замера gs. Замер (краски, класс, заметки) ждётся с правилом gs
/// (`Interpreter::set_form_resources_gs`); по стандарту форма без своих `/Resources` берёт
/// словарь страницы, а у страницы то же имя: значение страницы, заметка класса А
/// (`PAGE_RES`). Строка: имя, краски по стандарту (`None` — как по замеру: значение
/// страницы даёт ту же краску), объект и место заметки, счёт Ц6 > 0 (нет — цепочка gs тоже
/// дошла до страницы: находка та же, разные только заметки), причина.
pub const FORM_RESOURCES_ROWS: &[FormResourcesRow] = &[
    (
        "form_nested_inherit",
        Some(&[SPOT_A]),
        25,
        b"/CSA cs",
        true,
        "F1 со своим /CSA (SpotB) → F2 без /Resources: /CSA страницы (SpotA)",
    ),
    (
        "inh_F6",
        None,
        25,
        b"/CSA cs",
        false,
        "имени нет у вызывающего, есть у страницы: находка — страница, класс А вместо Гп",
    ),
    (
        "inh_B4",
        Some(&[SPOT_A]),
        30,
        b"/CSA cs",
        true,
        "ячейка со своим /CSA (SpotB) → форма без /Resources: /CSA страницы (SpotA)",
    ),
    (
        "inh_B7a",
        Some(&[SPOT_A]),
        30,
        b"/CSA cs",
        true,
        "вид со своим /CSA (SpotB) → форма без /Resources: /CSA страницы (SpotA)",
    ),
    (
        "inh_B8b",
        None,
        33,
        b"/Fw Do",
        true,
        "группа маски со своей /Fw → форма без /Resources: /Fw страницы (значение маски \
         другое, краски те же)",
    ),
];

/// Строка [`FORM_RESOURCES_ROWS`].
pub type FormResourcesRow = (
    &'static str,
    Option<&'static [&'static [u8]]>,
    u32,
    &'static [u8],
    bool,
    &'static str,
);

/// Строка таблиц по стандарту (посадка Ц6 S1-50): ушедшая ([`FORM_RESOURCES_ROWS`]) —
/// краски, класс А и заметка страницы; прочие — как по замеру.
pub fn form_resources_standard(mut case: Case) -> Case {
    if let Some((_, spots, object, needle, _, _)) =
        FORM_RESOURCES_ROWS.iter().find(|row| row.0 == case.name)
    {
        if let Some(spots) = spots {
            case.spots = spots.to_vec();
        }
        case.class = Class::A;
        case.notes = vec![Note {
            code: "pdf.content",
            text: PAGE_RES,
            object: *object,
            needle: Some(needle),
        }];
    }
    case
}

/// Все строки по стандарту (посадка Ц6 S1-50).
pub fn all_standard() -> Vec<Case> {
    all().into_iter().map(form_resources_standard).collect()
}

pub fn all() -> Vec<Case> {
    let mut all = Vec::new();
    all.extend(k1());
    all.extend(e1());
    all.extend(o1());
    all.extend(path_rows());
    all.extend(p1());
    all.extend(review());
    all.extend(inherited());
    all.extend(r4());
    all.extend(s124());
    all.extend(transparency());
    all.extend(r10());
    all.extend(image_dict());
    all.extend(r8());
    all.extend(r9());
    all
}

/// Строки S1-19 (Р6, Р7): `/SM` по чтению gs, как есть; вне [0, 1] — `pdf.content`
/// (ISO 32000-1 §10.6.3, gs молчит).
pub fn r9() -> Vec<Case> {
    use Class::*;
    let t = "S1-19";
    let ext = |dict: &str| format!("<</ExtGState <</E {dict}>>>>");
    let paint = b"/E gs 1 0 0 0 k 10 10 20 20 re f\n";
    let mut rows = Vec::new();
    for (name, dict, class) in [
        ("sm_half", "<</SM 0.5>>", One),
        ("sm_zero", "<</SM 0>>", One),
        ("sm_negative", "<</SM -0.25>>", Two),
        ("sm_above_one", "<</SM 1.5>>", Two),
    ] {
        let mut row = Case::new(name, t, Page::new(paint, ext(dict).as_bytes()), class);
        if class == Two {
            row = row.note("pdf.content", "/SM outside [0, 1]", 4, Some(b"/E gs"));
        }
        rows.push(row);
    }
    rows
}

/// Строки S1-17 (Р2): виды словаря изображения по таблице Р3 брифа и замерам М8
/// (`docs/tasks/S1-17/measurements.md`). Изображение — в `SpotA`, его краска видна,
/// только если gs его рисует.
pub fn image_dict() -> Vec<Case> {
    use Class::*;
    let t = "S1-17 словарь";
    let xo = |inner: &[u8]| res(&cat(&[&cs(), b" /XObject <<", inner, b">>"]));
    let draw: &[u8] = b"q 40 0 0 40 10 10 cm /Im1 Do Q";
    let at: Option<&'static [u8]> = Some(b"/Im1 Do");
    // Отдельный словарь и данные.
    let img = |dict: &[u8], data: &[u8]| {
        Page::new(draw, &xo(b"/Im1 11 0 R")).obj(
            11,
            &stream(&cat(&[b"/Type /XObject /Subtype /Image ", dict]), data),
        )
    };
    let sep = a();
    let gray4 = |extra: &[u8]| {
        cat(&[
            b"/Width 4 /Height 1 /BitsPerComponent 8 /ColorSpace ",
            &sep,
            extra,
        ])
    };
    let data4: &[u8] = b"\x10\x50\x90\xd0";
    vec![
        Case::new("img_width_46", t, img(&cat(&[b"/Width 4.6 /Height 1 /BitsPerComponent 8 /ColorSpace ", &sep]), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "fractional /Width", 4, at),
        Case::new("img_width_44", t, img(&cat(&[b"/Width 4.4 /Height 1 /BitsPerComponent 8 /ColorSpace ", &sep]), data4), Two)
            .spots(&[SPOT_A])
            .note("pdf.content", "fractional /Width", 4, at),
        Case::new("img_width_neg", t, img(&cat(&[b"/Width -4 /Height 1 /BitsPerComponent 8 /ColorSpace ", &sep]), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "negative /Width", 4, at)
            .note("pdf.gs_repair", "(SG8)", 4, at),
        Case::new("img_bpc3", t, img(&cat(&[b"/Width 4 /Height 1 /BitsPerComponent 3 /ColorSpace ", &sep]), data4), G)
            .note("pdf.gs_repair", "(E4)", 4, at),
        Case::new("img_no_bpc", t, img(&cat(&[b"/Width 4 /Height 1 /ColorSpace ", &sep]), b"\x50"), Two)
            .spots(&[SPOT_A])
            .note("pdf.content", "(E15", 4, at),
        Case::new("img_bpc_real", t, img(&cat(&[b"/Width 4 /Height 1 /BitsPerComponent 8.0 /ColorSpace ", &sep]), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "/BitsPerComponent written as a fraction", 4, at),
        Case::new(
            "img_mask_bpc8",
            t,
            Page::new(b"/CSA cs 1 scn q 40 0 0 40 10 10 cm /Im1 Do Q", &xo(b"/Im1 11 0 R")).obj(
                11,
                &stream(b"/Type /XObject /Subtype /Image /Width 4 /Height 1 /ImageMask true /BitsPerComponent 8", data4),
            ),
            G,
        )
        .spots(&[SPOT_A])
        .note("pdf.gs_repair", "(E7)", 4, Some(b"/Im1 Do")),
        Case::new(
            "img_mask_cs_bpc1",
            t,
            Page::new(b"/CSA cs 1 scn q 40 0 0 40 10 10 cm /Im1 Do Q", &xo(b"/Im1 11 0 R")).obj(
                11,
                &stream(b"/Type /XObject /Subtype /Image /Width 4 /Height 1 /ImageMask true /ColorSpace /DeviceGray /BitsPerComponent 1", b"\x50"),
            ),
            G,
        )
        .spots(&[SPOT_A])
        .note("pdf.gs_repair", "(E8, E9)", 4, Some(b"/Im1 Do")),
        Case::new("img_mask_cs_bpc8", t, img(&cat(&[b"/ImageMask true ", &gray4(b"")]), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "(E8, E9)", 4, at),
        Case::new("img_no_cs", t, img(b"/Width 4 /Height 1 /BitsPerComponent 8", data4), G)
            .note("pdf.gs_repair", "(E5)", 4, at),
        Case::new("img_abbrev", t, img(&cat(&[b"/W 4 /H 1 /BPC 8 /CS ", &sep]), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "abbreviation /W", 4, at),
        Case::new("img_decode_short", t, img(&gray4(b" /Decode []"), data4), Two)
            .spots(&[SPOT_A])
            .note("pdf.content", "(E11", 4, at),
        Case::new("img_decode_long", t, img(&gray4(b" /Decode [0 1 0 1]"), data4), Two)
            .spots(&[SPOT_A])
            .note("pdf.content", "/Decode longer than", 4, at),
        Case::new("img_decode_nonnum", t, img(&gray4(b" /Decode [0 /A]"), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "/Decode with a non-number", 4, at),
        Case::new("img_key_frac", t, img(&gray4(b" /Mask [63.6 128.4]"), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "(M16)", 4, at),
        Case::new("img_key_range", t, img(&gray4(b" /Mask [300 400]"), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "(M15", 4, at),
        Case::new("img_key_minmax", t, img(&gray4(b" /Mask [200 100]"), data4), Two)
            .spots(&[SPOT_A])
            .note("pdf.content", "(M14", 4, at),
        Case::new("img_key_short", t, img(&gray4(b" /Mask [0]"), data4), Two)
            .spots(&[SPOT_A])
            .note("pdf.content", "/Mask shorter than", 4, at),
        Case::new("img_key_neg", t, img(&gray4(b" /Mask [-1 5]"), data4), G)
            .spots(&[SPOT_A])
            .note("pdf.gs_repair", "/Mask with a negative", 4, at),
        Case::new("img_intent_name", t, img(&gray4(b" /Intent /Foo"), data4), A)
            .spots(&[SPOT_A])
            .note("pdf.content", "/Intent is an unknown name", 4, at),
        Case::new("img_intent_number", t, img(&gray4(b" /Intent 3"), data4), G)
            .note("pdf.gs_repair", "/Intent is not a name", 4, at),
        Case::new("img_interpolate_number", t, img(&gray4(b" /Interpolate 1"), data4), G)
            .note("pdf.gs_repair", "/Interpolate is not a boolean", 4, at),
        Case::new(
            "img_alternates",
            t,
            img(b"/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Alternates [<</Image 12 0 R /DefaultForPrinting true>>]", b"\xc8")
                .obj(12, &stream(&cat(&[b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace ", &sep]), b"\x00")),
            One,
        )
        .spots(&[SPOT_A]),
        Case::new(
            "inline_no_cs",
            t,
            Page::new(b"q 40 0 0 40 10 10 cm BI /W 1 /H 1 /BPC 8 ID \x00\x00\x00 EI Q", &res(&cs())),
            G,
        )
        .note("pdf.gs_repair", "(E12)", 4, Some(b"BI")),
    ]
}

/// TrueType `PdfeTestSans` из фикстур `ifpdf-font` (производная Liberation Sans 2.1.5,
/// OFL; бриф S1-18, Р15).
const SANS: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/pdfetest-sans.ttf");

/// Type0 (объект 14) с CIDFontType2 из [`SANS`] и CMap `cmap`; `extra` — ключи
/// потомка.
fn cid_font(cmap: &str, extra: &str) -> Vec<(u32, Vec<u8>)> {
    vec![
        (
            14,
            format!(
                "<</Type /Font /Subtype /Type0 /BaseFont /PdfeTestSans /Encoding /{cmap} /DescendantFonts [15 0 R]>>"
            )
            .into_bytes(),
        ),
        (
            15,
            format!(
                "<</Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTestSans /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /FontDescriptor 16 0 R{extra}>>"
            )
            .into_bytes(),
        ),
        (
            16,
            b"<</Type /FontDescriptor /FontName /PdfeTestSans /Flags 4 /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 17 0 R>>".to_vec(),
        ),
        (17, stream(b"", SANS)),
    ]
}

/// Type 3 (объект 14): `/quoteright` (15), `/quotesingle` (16), `/.notdef` (17) — по
/// квадрату в своей четверти; `encoding` — ключ `/Encoding` целиком или пусто.
fn t3_encoding(encoding: &str) -> Vec<(u32, Vec<u8>)> {
    t3_font(
        "/FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0]",
        encoding,
    )
}

/// Type 3 [`t3_encoding`] с ключами `/FontBBox` и `/FontMatrix` из `head`.
fn t3_font(head: &str, encoding: &str) -> Vec<(u32, Vec<u8>)> {
    let glyph = |x: u32| {
        stream(
            b"",
            format!("1000 0 0 0 1000 1000 d1 {x} 0 250 1000 re f").as_bytes(),
        )
    };
    vec![
        (
            14,
            format!(
                "<</Type /Font /Subtype /Type3 {head} /CharProcs <</quoteright 15 0 R /quotesingle 16 0 R /.notdef 17 0 R>>{encoding} /FirstChar 0 /LastChar 255 /Widths [{}]>>",
                "1000 ".repeat(256)
            )
            .into_bytes(),
        ),
        (15, glyph(0)),
        (16, glyph(250)),
        (17, glyph(500)),
    ]
}

/// Бриф S1-18, Р7, Р9, Р10: виды чтения текста gs — ширины простых шрифтов (§13) и
/// CID (§12.4, §10.4), неполный код, смена `Tr` 4–7 → 0–3 (§11.2, З2), кодировка Type 3
/// (§14; замер S1-18, `measurements.md`). Классы — по жалобам gs
/// (`rows_match_ghostscript`); ширины — общие для обеих цепочек.
pub fn r8() -> Vec<Case> {
    use Class::*;
    let t = "S1-18 Р7–Р10";
    let helv = |extra: &str| {
        format!("<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica{extra}>>>>>>")
            .into_bytes()
    };
    let simple = |extra: &str| Page::new(b"BT /F 10 Tf 10 10 Td (AB) Tj ET", &helv(extra));
    let cid = |cmap: &str, extra: &str, content: &[u8]| {
        Page::new(content, b"<</Font <</F 14 0 R>>>>").objs(&cid_font(cmap, extra))
    };
    let type3 = |encoding: &str, content: &[u8]| {
        Page::new(content, b"<</Font <</F 14 0 R>>>>").objs(&t3_encoding(encoding))
    };
    const T3: &[u8] = b"0 0 0 1 k BT /F 40 Tf 10 10 Td <27> Tj ET";
    const TF: &[u8] = b"/F 10 Tf";
    vec![
        Case::new(
            "widths_short",
            t,
            simple(" /FirstChar 65 /LastChar 67 /Widths [600 700]"),
            Two,
        )
        .note("pdf.content", "/Widths is shorter than", 4, Some(TF))
        .widths(&[None, None]),
        Case::new(
            "widths_not_numbers",
            t,
            simple(" /FirstChar 65 /LastChar 66 /Widths [600 /x]"),
            Two,
        )
        .note("pdf.content", "font /Widths is not an array of numbers", 4, Some(TF))
        .widths(&[None, None]),
        Case::new(
            "widths_last_char",
            t,
            simple(" /FirstChar 65 /LastChar 65 /Widths [600 700]"),
            One,
        )
        .widths(&[Some(0.6), Some(0.0)]),
        Case::new(
            "widths_first_after_last",
            t,
            simple(" /FirstChar 66 /LastChar 65 /Widths [600 700]"),
            Two,
        )
        .note("pdf.content", "/FirstChar is greater than /LastChar", 4, Some(TF))
        .note("pdf.content", "/Widths is shorter than", 4, Some(TF))
        .widths(&[None, None]),
        Case::new(
            "w_overlap_first",
            t,
            cid(
                "Identity-H",
                " /W [1 3 500 2 [900]]",
                b"BT /F 10 Tf 10 10 Td <00010002> Tj ET",
            ),
            One,
        )
        .widths(&[Some(0.5), Some(0.5)]),
        Case::new(
            "w_not_table",
            t,
            cid(
                "Identity-H",
                " /W [1 (x)]",
                b"BT /F 10 Tf 10 10 Td <00010002> Tj ET",
            ),
            Two,
        )
        .note("pdf.content", "CID font /W is not by Table 117", 4, Some(TF))
        .widths(&[None, None]),
        Case::new(
            "cid_partial_code",
            t,
            cid(
                "Identity-H",
                " /DW 500",
                b"BT /F 10 Tf 10 10 Td <000100> Tj ET",
            ),
            Two,
        )
        .note("pdf.content", "incomplete code", 4, Some(b"<000100>"))
        .widths(&[Some(0.5), Some(0.5)]),
        // Короткая `CIDToGIDMap` (GID = CID, `research/25` §12.4): gs молчит; выбор
        // глифа — `ifpdf-font`.
        Case::new(
            "cid_to_gid_short",
            t,
            cid(
                "Identity-H",
                " /CIDToGIDMap 18 0 R",
                b"BT /F 10 Tf 10 10 Td <0005> Tj ET",
            )
            .obj(18, &stream(b"", b"\x00\x01")),
            One,
        )
        .widths(&[Some(1.0)]),
        Case::new(
            "identity_v_w2",
            t,
            cid(
                "Identity-V",
                " /W [1 [600]] /W2 [1 [-900 300 800]] /DW2 [700 -1100]",
                b"BT /F 10 Tf 50 90 Td <000100010002> Tj ET",
            ),
            One,
        )
        .widths(&[Some(0.6), Some(0.6), Some(1.0)]),
        Case::new(
            "tr7_tr0_before_glyph",
            t,
            Page::new(
                b"BT /F 10 Tf 7 Tr 0 Tr 10 10 Td (A) Tj ET",
                &helv(" /FirstChar 65 /LastChar 66 /Widths [600 700]"),
            ),
            Two,
        )
        .note("pdf.content", "Tr from a clipping mode", 4, Some(b"0 Tr"))
        .widths(&[Some(0.6)]),
        Case::new(
            "tr7_tr0_type3",
            t,
            type3(
                " /Encoding <</Differences [1 /quotesingle]>>",
                b"0 0 0 1 k BT /F 40 Tf 7 Tr 10 10 Td <27> Tj 0 Tr <27> Tj ET",
            ),
            Two,
        )
        .note("pdf.content", "Tr from a clipping mode", 4, Some(b"0 Tr"))
        .procs(&[15, 15]),
        Case::new(
            "tr4_tr0_after_glyph",
            t,
            Page::new(
                b"BT /F 10 Tf 4 Tr 10 10 Td (A) Tj 0 Tr (B) Tj ET",
                &helv(" /FirstChar 65 /LastChar 66 /Widths [600 700]"),
            ),
            G,
        )
        .note("pdf.gs_repair", "Tr from a clipping mode", 4, Some(b"0 Tr"))
        .widths(&[Some(0.6), Some(0.7)]),
        Case::new(
            "t3_base_standard",
            t,
            type3(" /Encoding <</Differences [1 /quotesingle]>>", T3),
            One,
        )
        .procs(&[15]),
        Case::new(
            "t3_base_winansi",
            t,
            type3(" /Encoding <</BaseEncoding /WinAnsiEncoding>>", T3),
            One,
        )
        .procs(&[16]),
        // Неверное имя базы: стандарт поведения не задаёт, gs чинит с жалобой — Г до
        // решения Ильи (ревью диффа S1-18, п. 10).
        Case::new(
            "t3_base_invalid",
            t,
            type3(" /Encoding <</BaseEncoding /FooEncoding>>", T3),
            G,
        )
        .note(
            "pdf.gs_repair",
            "Type 3 font /BaseEncoding",
            4,
            Some(b"/F 40 Tf"),
        )
        .procs(&[15]),
        Case::new(
            "t3_encoding_name",
            t,
            type3(" /Encoding /WinAnsiEncoding", T3),
            Two,
        )
        .note("pdf.content", "a name, not a dictionary", 4, Some(b"/F 40 Tf"))
        .procs(&[16]),
        Case::new(
            "t3_notdef",
            t,
            type3(
                " /Encoding <</Differences [1 /quotesingle]>>",
                b"0 0 0 1 k BT /F 40 Tf 10 10 Td <05> Tj ET",
            ),
            One,
        )
        .procs(&[17]),
        Case::new("t3_no_encoding", t, type3("", T3), Two)
            .note(
                "pdf.content",
                "Type 3 font /Encoding is missing",
                4,
                Some(b"/F 40 Tf"),
            )
            .procs(&[]),
        // Ширина Type 3 при a < 0 или b ≠ 0 (ревью диффа S1-18, п. 3; замер
        // `measurements.md`): gs сдвигает по x на sign(W)·|(W·a, W·b)| и молчит.
        Case::new(
            "t3_mirrored_matrix",
            t,
            t3_page(
                "/FontBBox [-1000 0 0 1000] /FontMatrix [-0.001 0 0 0.001 0 0]",
                b"0 0 0 1 k BT /F 40 Tf 100 10 Td <2727> Tj ET",
            ),
            OneNe,
        )
        .note("pdf.gs_reading", "Type 3 font FontMatrix", 4, Some(b"/F 40 Tf"))
        .widths(&[Some(1.0), Some(1.0)])
        .procs(&[15, 15]),
        Case::new(
            "t3_rotated_matrix",
            t,
            t3_page(
                "/FontBBox [0 0 1000 1000] /FontMatrix [0 0.001 -0.001 0 0 0]",
                b"0 0 0 1 k BT /F 40 Tf 60 10 Td <2727> Tj ET",
            ),
            OneNe,
        )
        .note("pdf.gs_reading", "Type 3 font FontMatrix", 4, Some(b"/F 40 Tf"))
        .widths(&[Some(1.0), Some(1.0)])
        .procs(&[15, 15]),
        // Без `/FontBBox` из четырёх чисел gs шрифт не грузит и молча подставляет свой
        // (ревью диффа S1-18, п. 5).
        Case::new(
            "t3_no_fontbbox",
            t,
            t3_page("/FontMatrix [0.001 0 0 0.001 0 0]", T3),
            Two,
        )
        .note("pdf.content", "Type 3 font /FontBBox", 4, Some(b"/F 40 Tf"))
        .procs(&[]),
        Case::new(
            "t3_fontbbox_number",
            t,
            t3_page("/FontBBox 5 /FontMatrix [0.001 0 0 0.001 0 0]", T3),
            Two,
        )
        .note("pdf.content", "Type 3 font /FontBBox", 4, Some(b"/F 40 Tf"))
        .procs(&[]),
        Case::new(
            "t3_fontbbox_three",
            t,
            t3_page("/FontBBox [0 0 1000] /FontMatrix [0.001 0 0 0.001 0 0]", T3),
            Two,
        )
        .note("pdf.content", "Type 3 font /FontBBox", 4, Some(b"/F 40 Tf"))
        .procs(&[]),
        // Шрифт из `/Font` ExtGState — те же заметки и признаки, что у `Tf` (ревью
        // диффа S1-18, п. 6).
        Case::new(
            "extgstate_font_notes",
            t,
            Page::new(
                b"/G1 gs BT 10 10 Td (AB) Tj ET",
                b"<</ExtGState <</G1 <</Font [14 0 R 10]>>>>>>",
            )
            .obj(
                14,
                b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 67 /Widths [600 700]>>",
            ),
            Two,
        )
        .note("pdf.content", "/Widths is shorter than", 4, Some(b"/G1 gs"))
        .widths(&[None, None]),
    ]
}

/// Страница с Type 3 [`t3_font`] (кодировка — `/Differences [1 /quotesingle]`).
fn t3_page(head: &str, content: &[u8]) -> Page {
    Page::new(content, b"<</Font <</F 14 0 R>>>>").objs(&t3_font(
        head,
        " /Encoding <</Differences [1 /quotesingle]>>",
    ))
}
