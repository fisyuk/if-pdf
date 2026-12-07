//! A3: аннотации при печати против gs (бриф S1-21, Р2–Р4). Хеши — `tests/annots.tsv`
//! (стенд — `tests/r11/harness.rs`).
//!
//! Входы:
//! - строки «Показ» и `/Annots` `crates/ifpdf-model/tests/common/annot_cases.rs`;
//! - строки замера З2 (`docs/tasks/S1-21/method/z2.py`, `z2_view.py`) и З3
//!   (`z3_synth.py`; `measurements.md`);
//! - входы тестов аннотаций S1-8 `crates/ifpdf-preview/src/tests.rs`;
//! - семейство АМ: `/Rect`, `/BBox`, `/Matrix` × `/Rotate`;
//! - группа вида и включение компоновщика (`research/29` §1.9), плашки вида без
//!   аннотаций (§1.11).
//!
//! Catches: a printed annotation raster ≠ gs (appearance choice, `/Rect`–`/BBox`–`/Matrix`
//! fit, `/Rotate`, flags, appearance groups); axes: `normal`/`draft` — the draft path;
//! `tiffsep`/`psdcmyk16` — 8- and 16-bit samples; 72 dpi, a case's own dpi only where a rule
//! is not seen at 72 (`Case::at_dpi`) (S1-81-P6).

mod common;
#[path = "r11/harness.rs"]
mod harness;
#[path = "../../ifpdf-model/tests/common/mod.rs"]
mod model;

use harness::{Case, Expect, case};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/annots.tsv");
const HINT: &str =
    "пересчёт: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test annots";
const TITLE: &str = "аннотации S1-21";

const R11_PLUS: &str = "R11+ (S1-21)";
/// Компоновщик в 16 битах — у соседа (S1-20).
/// Часть текста `pdf.by_standard` счёта обводки S1-24 (`/SA` по умолчанию — `false`, табл.
/// 52; gs ниже 150 dpi подгоняет сам).
const STROKE_SA: &str = "Table 52 /SA";
const ILYA: &str = "Ilya";

/// Пункты стандарта строк «по стандарту».
const PRINT_FLAG: &str = "ISO 32000-1 табл. 165";
const OC: &str = "ISO 32000-1 §8.11.3.3";
const LINK_BS: &str = "ISO 32000-1 табл. 173";

const VIEW: &str = "0 1 0 0 k 0 0 100 100 re f";
/// У `Link` вид — внутренний квадрат: рамка gs у края им не закрыта (З2).
const LINK_VIEW: &str = "0 1 0 0 k 10 10 80 80 re f";
const R: &str = "/Rect [100 0 200 100]";
const AP: &str = "/AP << /N 5 0 R >>";
const OCP: &str = "/OCProperties << /OCGs [10 0 R 11 0 R] /D << /OFF [11 0 R] >> >>";
const BBOX: &str = "/BBox [0 0 100 100]";
const CONTENT: &str = "1 0 0 0 k 0 0 100 100 re f";

/// Как `annotated` З2: страница 200 × 100, слева голубое содержимое, справа аннотация
/// `<< /Type /Annot {annot} >>`; вид — объект 5 (`/BBox [0 0 100 100]`, пурпур).
#[derive(Default)]
struct Page<'a> {
    annot: &'a str,
    version: &'a str,
    catalog: &'a str,
    page: &'a str,
    view: &'a str,
    view_dict: &'a str,
    /// `/BBox` вида; `None` — `[0 0 100 100]`, пустая строка — без `/BBox`.
    bbox: Option<&'a str>,
    /// `/MediaBox`; пусто — `[0 0 200 100]`.
    media: &'a str,
    /// Содержимое страницы; `None` — голубой квадрат слева.
    content: Option<&'a str>,
    /// Тело `/Resources` страницы; пусто — ключа нет.
    resources: &'a str,
    /// Сверх: объекты 6…9, 12… .
    objects: Vec<(u32, String)>,
}

impl Page<'_> {
    fn pdf(&self) -> Vec<u8> {
        let version = if self.version.is_empty() {
            "1.7"
        } else {
            self.version
        };
        let media = if self.media.is_empty() {
            "0 0 200 100"
        } else {
            self.media
        };
        let resources = if self.resources.is_empty() {
            String::new()
        } else {
            format!(" /Resources << {} >>", self.resources)
        };
        let mut objects = vec![
            (
                1,
                format!("<< /Type /Catalog /Pages 2 0 R {} >>", self.catalog),
            ),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
            (
                3,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] {}{resources} /Contents \
                     4 0 R /Annots [<< /Type /Annot {} >>] >>",
                    self.page, self.annot
                ),
            ),
            (4, model::stream("", self.content.unwrap_or(CONTENT))),
            (
                5,
                model::stream(
                    &format!(
                        "/Type /XObject /Subtype /Form {} {}",
                        self.bbox.unwrap_or(BBOX),
                        self.view_dict
                    ),
                    if self.view.is_empty() {
                        VIEW
                    } else {
                        self.view
                    },
                ),
            ),
            (10, "<< /Type /OCG /Name (L1) >>".into()),
            (11, "<< /Type /OCG /Name (L2) >>".into()),
        ];
        objects.extend(self.objects.iter().cloned());
        model::build(version, &objects, "", &[])
    }
}

/// Вид аннотации с цепочкой из `n` форм внутри (объекты 100…99 + n): вид — `/X Do`,
/// каждая форма цепочки — `/X Do` следующей, последняя — пурпур (`z2_forms.py`).
fn nested_view(n: u32) -> Vec<u8> {
    let objects = (0..n)
        .map(|k| {
            let body = if k + 1 < n {
                model::stream(
                    &format!("/Type /XObject /Subtype /Form {BBOX} /Resources << /XObject << /X {} 0 R >> >>", 101 + k),
                    "/X Do",
                )
            } else {
                model::stream(&format!("/Type /XObject /Subtype /Form {BBOX}"), VIEW)
            };
            (100 + k, body)
        })
        .collect();
    Page {
        annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
        view: "/X Do",
        view_dict: "/Resources << /XObject << /X 100 0 R >> >>",
        objects,
        ..Page::default()
    }
    .pdf()
}

fn annotated(annot: &str) -> Vec<u8> {
    Page {
        annot,
        ..Page::default()
    }
    .pdf()
}

/// Строки З2 (Р2).
fn z2_rows() -> Vec<Case> {
    let a = |keys: &str| annotated(&format!("{keys} {R} {AP}"));
    let link = |keys: &str| {
        Page {
            annot: &format!("/Subtype /Link {keys} {R} {AP}"),
            view: LINK_VIEW,
            ..Page::default()
        }
        .pdf()
    };
    let with = |page: Page<'_>| page.pdf();
    vec![
        case("З2-square_print", a("/Subtype /Square /F 4")),
        case("З2-square_noprint", a("/Subtype /Square /F 0")),
        case("З2-square_hidden", a("/Subtype /Square /F 6")),
        case("З2-square_noview", a("/Subtype /Square /F 36")),
        case("З2-square_invisible", a("/Subtype /Square /F 5")),
        case("З2-3d_noprint", a("/Subtype /3D /F 0"))
            .standard_as(PRINT_FLAG, a("/Subtype /3D /F 2")),
        case("З2-3d_print", a("/Subtype /3D /F 4")),
        case(
            "З2-oc_hidden",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /OC 11 0 R {R} {AP}"),
                catalog: OCP,
                ..Page::default()
            }),
        )
        .standard_as(
            OC,
            with(Page {
                annot: &format!("/Subtype /Square /F 0 /OC 11 0 R {R} {AP}"),
                catalog: OCP,
                ..Page::default()
            }),
        ),
        // Пустой вид gs тоже не рисует: `pdf.by_standard` не нужен (ревью диффа части 1,
        // п. 7).
        case(
            "З2-oc_hidden_c_empty",
            with(Page {
                annot: &format!("/Subtype /Link /F 4 /C [] /OC 11 0 R {R} {AP}"),
                view: LINK_VIEW,
                catalog: OCP,
                ..Page::default()
            }),
        ),
        // Свой вид без `/AP` пуст по данным (Р3: `Link` толщиной 0): у скрытой слоем
        // аннотации `pdf.by_standard` не нужен (ревью диффа части 2, Н1).
        case(
            "З2-oc_hidden_own_empty",
            with(Page {
                annot: &format!("/Subtype /Link /F 4 /BS << /W 0 >> /OC 11 0 R {R}"),
                catalog: OCP,
                ..Page::default()
            }),
        ),
        case(
            "З2-oc_visible",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /OC 10 0 R {R} {AP}"),
                catalog: OCP,
                ..Page::default()
            }),
        ),
        case(
            "З2-ap_oc_hidden",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
                catalog: OCP,
                view_dict: "/OC 11 0 R",
                ..Page::default()
            }),
        ),
        case("З2-link_ap_bs", link("/F 4 /BS << /W 2 >>"))
            .standard_as(LINK_BS, link("/F 4 /BS << /W 0 >>")),
        case("З2-link_ap_bs_w0", link("/F 4 /BS << /W 0 >>")),
        case("З2-link_ap_default", link("/F 4")).expect(Expect::NotReady(R11_PLUS)),
        case("З2-link_ap_border0", link("/F 4 /Border [0 0 0]")),
        case("З2-link_ap_border2", link("/F 4 /Border [0 0 2]")).expect(Expect::NotReady(R11_PLUS)),
        case("З2-link_ap_c_empty", link("/F 4 /C []")).warns("pdf.gs_reading"),
        case("З2-link_ap_c_empty_bs", link("/F 4 /C [] /BS << /W 2 >>")).warns("pdf.gs_reading"),
        case("З2-link_ap_border_short", link("/F 4 /Border [0 0]"))
            .draft(ILYA)
            .complaint(),
        case("З2-link_ap_c2", link("/F 4 /C [1 0]"))
            .draft(ILYA)
            .complaint(),
        case("З2-link_ap_c5", link("/F 4 /C [1 0 0 0 0]"))
            .draft(ILYA)
            .complaint(),
        case("З2-link_noprint", link("/F 0")),
        case("З2-popup_open_ap", a("/Subtype /Popup /F 4 /Open true")).warns("pdf.annots"),
        case("З2-popup_ap", a("/Subtype /Popup /F 4")),
        case(
            "З2-popup_open_noprint",
            a("/Subtype /Popup /F 0 /Open true"),
        ),
        case(
            "З2-no_n_d",
            annotated(&format!("/Subtype /Square /F 4 {R} /AP << /D 5 0 R >>")),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2-no_n_r",
            annotated(&format!("/Subtype /Square /F 4 {R} /AP << /R 5 0 R >>")),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2-ap_empty",
            annotated(&format!("/Subtype /Square /F 4 {R} /AP << >>")),
        )
        .draft(ILYA)
        .complaint(),
        case("З2-square_ap_c2", a("/Subtype /Square /F 4 /C [1 0]")),
        case(
            "З2-square_ap_ic5",
            a("/Subtype /Square /F 4 /IC [1 0 0 0 0]"),
        ),
        case(
            "З2-popup_open_ap_half",
            with(Page {
                annot: &format!("/Subtype /Popup /F 4 /Open true {R} {AP}"),
                view: "0 1 0 0 k 0 0 50 100 re f",
                ..Page::default()
            }),
        )
        .warns("pdf.annots"),
        case(
            "З2-state_no_as_ic",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /IC [0 0 1] /AP << /N << /On 5 0 R >> >>"
            )),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
        case(
            "З2-state_no_as",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /AP << /N << /On 5 0 R >> >>"
            )),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2-as_missing",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /AS /Off /AP << /N << /On 5 0 R >> >>"
            )),
        )
        .warns("pdf.annots"),
        case(
            "З2-as_on",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /AS /On /AP << /N << /On 5 0 R >> >>"
            )),
        ),
        case("З2-nozoom", a("/Subtype /Square /F 12")).warns("pdf.gs_reading"),
        case(
            "З2-norotate_rot90",
            with(Page {
                annot: &format!("/Subtype /Square /F 20 {R} {AP}"),
                page: "/Rotate 90",
                ..Page::default()
            }),
        )
        .draft(R11_PLUS),
        case(
            "З2-rot90",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
                page: "/Rotate 90",
                ..Page::default()
            }),
        ),
        case(
            "З2-fixedprint",
            a("/Subtype /Watermark /F 4 /FixedPrint << /Matrix [1 0 0 1 30 0] /H 0.5 /V 0.5 >>"),
        )
        .draft(R11_PLUS),
        case("З2-printermark", a("/Subtype /PrinterMark /F 4")),
        case("З2-trapnet", a("/Subtype /TrapNet /F 4")),
        case("З2-unknown_subtype", a("/Subtype /Foo /F 4")),
        // `/CA` в PDF 1.x не применяется (табл. 170, gs так же). Компоновщик `/CA`
        // включает, как у gs (`research/27` §1), и в 16 битах (S1-30).
        case("З2-ca_17", a("/Subtype /Square /F 4 /CA 0.5")),
        case(
            "З2-ca_20",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /CA 0.5 {R} {AP}"),
                version: "2.0",
                ..Page::default()
            }),
        )
        .draft(R11_PLUS),
        case(
            "З2-ca_20_catalog",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /CA 0.5 {R} {AP}"),
                catalog: "/Version /2.0",
                ..Page::default()
            }),
        )
        .draft(R11_PLUS),
        case(
            "З2-bm_20",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /BM /Multiply {R} {AP}"),
                version: "2.0",
                ..Page::default()
            }),
        )
        .draft(R11_PLUS),
        case("З2-widget_bare", a("/Subtype /Widget /F 4")).expect(Expect::Error),
        case("З2-widget_ft_t", a("/Subtype /Widget /F 4 /FT /Tx /T (a)")),
    ]
}

/// Строки З2 по Р4 (`method/z2_view.py`): числа, особые случаи, состояние.
fn z2_view_rows() -> Vec<Case> {
    let sq = |annot: &str| format!("/Subtype /Square /F 4 {annot}");
    let with = |page: Page<'_>| page.pdf();
    vec![
        case("З2в-plain", annotated(&sq(&format!("{R} {AP}")))),
        case(
            "З2в-rect_reversed",
            annotated(&sq(&format!("/Rect [200 100 100 0] {AP}"))),
        ),
        case(
            "З2в-bbox_offset",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 k 100 200 5 10 re f",
                bbox: Some("/BBox [100 200 110 210]"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-matrix_rot",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 k 0 0 50 50 re f",
                bbox: Some("/BBox [0 0 100 50]"),
                view_dict: "/Matrix [0 1 -1 0 0 0]",
                ..Page::default()
            }),
        ),
        case(
            "З2в-matrix_scale",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 k 0 0 25 50 re f",
                bbox: Some("/BBox [0 0 50 50]"),
                view_dict: "/Matrix [2 0 0 2 0 0]",
                ..Page::default()
            }),
        ),
        case(
            "З2в-rect_zero_width",
            annotated(&sq(&format!("/Rect [150 0 150 100] {AP}"))),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2в-rect_zero_height",
            annotated(&sq(&format!("/Rect [100 50 200 50] {AP}"))),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2в-no_bbox",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                bbox: Some(""),
                ..Page::default()
            }),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2в-bbox_degenerate",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                bbox: Some("/BBox [0 0 0 100]"),
                ..Page::default()
            }),
        )
        .complaint()
        .warns("pdf.content"),
        case("З2в-rect_missing", annotated(&sq(AP))).warns("pdf.annots"),
        case(
            "З2в-rect_len3",
            annotated(&sq(&format!("/Rect [100 0 200] {AP}"))),
        )
        .expect(Expect::Error),
        case(
            "З2в-bbox_len3",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                bbox: Some("/BBox [0 0 100]"),
                ..Page::default()
            }),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2в-matrix_len5",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view_dict: "/Matrix [1 0 0 1 0]",
                ..Page::default()
            }),
        )
        .draft(ILYA)
        .complaint(),
        case(
            "З2в-matrix_degenerate",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view_dict: "/Matrix [0 0 0 0 0 0]",
                ..Page::default()
            }),
        ),
        // М12: числа `/Rect` во float32 видны лишь у больших координат; край половины
        // вида — 67 при float32 и 66,6 без него (`z2_view.py`, `rect_f32`).
        case(
            "З2в-rect_f32",
            with(Page {
                annot: &sq(&format!("/Rect [8400017.4 0 8400116.6 100] {AP}")),
                media: "8400000 0 8400200 100",
                content: Some("1 0 0 0 k 8400000 0 10 100 re f"),
                view: "0 1 0 0 k 50 0 50 100 re f",
                ..Page::default()
            }),
        ),
        // М3 ревью диффа части 2: целые выше 2²⁴ во float32 не все; край половины вида —
        // 67 при float32 и 66,5 без него (`z2_view.py`, `rect_int24`).
        case(
            "З2в-rect_int24",
            with(Page {
                annot: &sq(&format!("/Rect [16777217 0 16777318 100] {AP}")),
                media: "16777200 0 16777400 100",
                content: Some("1 0 0 0 k 16777200 0 10 100 re f"),
                view: "0 1 0 0 k 50 0 50 100 re f",
                ..Page::default()
            }),
        ),
        // Правило масштаба (М2 ревью диффа части 2; `measurements.md`, «Правило масштаба»):
        // xx·sx в double с записью во float32, а не xx·f32(sx). При 600 dpi левый край
        // заливки — 680,25 пикс., по второму правилу — 679,75: пиксель 679 пуст у gs.
        case(
            "З2в-scale_rule",
            with(Page {
                annot: &sq(&format!("/Rect [50 0 178.875 100] {AP}")),
                bbox: Some("/BBox [532136.375 0 532272.625 100]"),
                view: "0 1 0 0 k 532169.75 0 50 100 re f",
                ..Page::default()
            }),
        )
        .at_dpi(600),
        // За пределом чтения gs (целое > 2³² − 1) — значение по стандарту, без float32:
        // ширина `/Rect` 100, а не 0 (f32(2³² + 1) = f32(2³² + 101) = 2³²), починки
        // «scale factor of zero» нет.
        case(
            "З2в-rect_beyond",
            with(Page {
                annot: &sq(&format!("/Rect [4294967297 0 4294967397 100] {AP}")),
                ..Page::default()
            }),
        )
        .expect(Expect::Own),
        // Н4 ревью диффа части 2: вид + 511 форм gs рисует (`z2_forms.py`).
        case("З2в-forms_511", nested_view(511)),
        case(
            "З2в-rot90_page",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                page: "/Rotate 90",
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_color",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 0 100 100 re f",
                content: Some("1 0 0 0 k 0 0 100 100 re f 0 0 1 0 k 5 w"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_clip",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                content: Some("1 0 0 0 k 0 0 100 100 re f 0 0 50 50 re W n"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_ctm",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                content: Some("1 0 0 0 k 0 0 100 100 re f 1 0 0 1 -50 0 cm"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_q",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 0 100 100 re f",
                content: Some("1 0 0 0 k 0 0 100 100 re f q q 0 0 1 0 k"),
                ..Page::default()
            }),
        )
        .complaint(),
        // Линия вида — обводка: готова с S1-24 (её бриф, Р12). Без `/SA` ниже 150 dpi gs
        // по правилу подгоняет её сам, стандарт — нет: счёт S1-24 и `pdf.by_standard`;
        // пиксели при этом совпали с gs — «совпал» с объявленным предупреждением (решение
        // координатора S1-24 по `stop.md` 410c38ba).
        case(
            "З2в-state_width",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 K 0 50 m 100 50 l S",
                content: Some("1 0 0 0 k 0 0 100 100 re f 20 w"),
                ..Page::default()
            }),
        )
        .match_counted(STROKE_SA),
        case(
            "З2в-state_ca",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                content: Some("1 0 0 0 k 0 0 100 100 re f /G gs"),
                resources: "/ExtGState << /G << /ca 0.5 >> >>",
                ..Page::default()
            }),
        ),
    ]
}

/// Строки З3 (`method/z3_synth.py`): подтипы без `/AP` и ветви Р3.
fn z3_rows() -> Vec<Case> {
    const HELV: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let dr = "/DR << /Font << /Helv 6 0 R >> >>";
    let da = "/DA (/Helv 12 Tf 0 g)";
    // Без `/AP`: страница 200 × 100 белая, аннотация — объект 7, шрифт — 6, родитель — 8.
    let page = |annot: &str, acroform: &str, parent: Option<&str>| {
        let fields = if parent.is_some() { "8 0 R" } else { "7 0 R" };
        let catalog = if acroform.is_empty() && parent.is_none() {
            String::new()
        } else {
            format!("/AcroForm << /Fields [{fields}] {acroform} >>")
        };
        let mut objects = vec![
            (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> \
                 /Annots [7 0 R] >>"
                    .to_string(),
            ),
            (6, HELV.to_string()),
            (7, format!("<< /Type /Annot /F 4 {R} {annot} >>")),
        ];
        if let Some(parent) = parent {
            objects.push((8, parent.to_string()));
        }
        model::build("1.7", &objects, "", &[])
    };
    let plain = |annot: &str| page(annot, "", None);
    let w = "/Subtype /Widget /T (a)";
    let wp = "/Subtype /Widget /Parent 8 0 R";
    let parent_tx = "<< /FT /Tx /T (p) /Kids [7 0 R] >>";
    let mut v = Vec::new();
    // Подтипы: gs рисует свой вид — «R11+»; ничего не рисует — тоже «R11+» (ветвей
    // «пусто» у них нет, Р3).
    for (name, keys, complaint) in [
        ("text", "/Subtype /Text", false),
        ("link", "/Subtype /Link", false),
        ("square_c", "/Subtype /Square /C [0 0 1]", false),
        ("square_bare", "/Subtype /Square", false),
        (
            "highlight",
            "/Subtype /Highlight /QuadPoints [100 100 200 100 100 0 200 0] /C [1 1 0]",
            false,
        ),
        ("stamp", "/Subtype /Stamp", false),
        ("stamp_draft", "/Subtype /Stamp /Name /Draft", true),
        ("redact", "/Subtype /Redact /C [0 0 1]", false),
        ("caret", "/Subtype /Caret /C [0 0 1]", false),
    ] {
        let mut c = case(format!("З3-{name}"), plain(keys)).expect(Expect::NotReady(R11_PLUS));
        if complaint {
            c = c.complaint();
        }
        v.push(c);
    }
    // Ветви Р3: `Widget`.
    v.extend([
        case(
            "З3-w_tx_da",
            page(&format!("{w} /FT /Tx {da} /MK << >>"), dr, None),
        ),
        case(
            "З3-w_tx_da_own_dr",
            plain(&format!("{w} /FT /Tx {da} {dr}")),
        ),
        case("З3-w_tx_noda", plain(&format!("{w} /FT /Tx"))).expect(Expect::NotReady(R11_PLUS)),
        // Шрифт `/DA` — ссылка на отсутствующий объект: не найден (ревью диффа части 2,
        // Н2); gs чинит таблицу xref с сообщением.
        case(
            "З3-w_tx_da_font_broken",
            page(
                &format!("{w} /FT /Tx {da}"),
                "/DR << /Font << /Helv 99 0 R >> >>",
                None,
            ),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
        case(
            "З3-w_tx_da_nofont",
            page(&format!("{w} /FT /Tx {da}"), "", None),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
        case(
            "З3-w_tx_v",
            page(&format!("{w} /FT /Tx {da} /V (Abc)"), dr, None),
        )
        .expect(Expect::NotReady(R11_PLUS)),
        case(
            "З3-w_tx_mk_bg",
            page(&format!("{w} /FT /Tx {da} /MK << /BG [0 0 1] >>"), dr, None),
        )
        .expect(Expect::NotReady(R11_PLUS)),
        case("З3-w_ch_da", page(&format!("{w} /FT /Ch {da}"), dr, None))
            .expect(Expect::NotReady(R11_PLUS)),
        // С `/Parent` и найденным `/DA` gs пишет `circular reference`; без `/V` и цветов
        // `/MK`, со шрифтом `/DA` вид пуст и по стандарту — не рисуется, `pdf.content`
        // (ревью диффа части 2, п. 6; корпус — 96 страниц).
        case(
            "З3-w_parent_da_self",
            page(&format!("{wp} /FT /Tx {da}"), dr, Some(parent_tx)),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З3-w_parent_da_parent",
            page(
                &format!("{wp} /FT /Tx"),
                dr,
                Some(&format!("<< /FT /Tx /T (p) /Kids [7 0 R] {da} >>")),
            ),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З3-w_parent_da_acroform",
            page(
                &format!("{wp} /FT /Tx"),
                &format!("{dr} {da}"),
                Some(parent_tx),
            ),
        )
        .warns("pdf.content")
        .complaint(),
        // Шрифт `/DA` — в `/DR` родителя, у `/AcroForm` `/DR` нет (§1.6.16: по цепочке).
        case(
            "З3-w_parent_dr_parent",
            page(
                &format!("{wp} /FT /Tx {da}"),
                "",
                Some(&format!("<< /FT /Tx /T (p) /Kids [7 0 R] {dr} >>")),
            ),
        )
        .warns("pdf.content")
        .complaint(),
        // Шрифт не найден, `/V` или цвета `/MK` у виджета — починка («Илья»).
        case(
            "З3-w_parent_da_nofont",
            page(&format!("{wp} /FT /Tx {da}"), "", Some(parent_tx)),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
        case(
            "З3-w_parent_v",
            page(&format!("{wp} /FT /Tx {da} /V (Abc)"), dr, Some(parent_tx)),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
        case(
            "З3-w_parent_mk_bg",
            page(
                &format!("{wp} /FT /Tx {da} /MK << /BG [0 0 1] >>"),
                dr,
                Some(parent_tx),
            ),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
        // `/V` только у родителя: по стандарту значение поля, gs его не рисует — «R11+».
        case(
            "З3-w_parent_v_parent",
            page(
                &format!("{wp} /FT /Tx {da}"),
                dr,
                Some("<< /FT /Tx /T (p) /Kids [7 0 R] /V (Abc) >>"),
            ),
        )
        .expect(Expect::NotReady(R11_PLUS))
        .complaint(),
        case(
            "З3-w_parent_ch",
            page(
                &format!("{wp} /FT /Ch {da}"),
                dr,
                Some("<< /FT /Ch /T (p) /Kids [7 0 R] >>"),
            ),
        )
        .expect(Expect::NotReady(ILYA))
        .complaint(),
        case(
            "З3-w_parent_noda",
            page(&format!("{wp} /FT /Tx"), dr, Some(parent_tx)),
        )
        .expect(Expect::NotReady(R11_PLUS)),
    ]);
    // Ветви Р3: `Link`.
    for (name, keys) in [
        ("link_bs_w0", "/BS << /W 0 >>"),
        ("link_border0", "/Border [0 0 0]"),
        ("link_bs_w0_border2", "/BS << /W 0 >> /Border [0 0 2]"),
        ("link_bs_w_neg", "/BS << /W -1 >>"),
        ("link_corpus", "/BS << /W 0 >> /Border [0 0 0]"),
    ] {
        v.push(case(
            format!("З3-{name}"),
            plain(&format!("/Subtype /Link {keys}")),
        ));
    }
    v.push(case("З3-link_c_empty", plain("/Subtype /Link /C []")).warns("pdf.gs_reading"));
    for (name, keys) in [
        ("link_bs_default", "/BS << >>"),
        ("link_border2", "/Border [0 0 2]"),
    ] {
        v.push(
            case(
                format!("З3-{name}"),
                plain(&format!("/Subtype /Link {keys}")),
            )
            .expect(Expect::NotReady(R11_PLUS)),
        );
    }
    v
}

/// Входы тестов аннотаций S1-8 (`crates/ifpdf-preview/src/tests.rs`): после содержимого —
/// серый цвет, синяя обводка, толщина 3, `cm` и незакрытый `q`; виды с поворотом в
/// `/Matrix`, словарь состояний, `/CA`, `PrinterMark`.
fn s18_rows() -> Vec<Case> {
    const DIRTY: &str = "q 0.9 0.9 0.9 rg 0 0 200 200 re f Q 0 0 1 RG 3 w 0 0 1 rg 2 0 0 2 5 5 cm \
                         q 0 0 20 20 re f";
    const STAMP: &str = "/Subtype /Stamp /Rect [120 20 180 60] /F 4 /AP << /N 5 0 R >>";
    const WIDGET: &str = "/Subtype /Widget /FT /Btn /Rect [20 120 60 160] /F 4 /AS /On /AP << /N \
                          << /On 6 0 R /Off 7 0 R >> >>";
    const TRANSLUCENT: &str =
        "/Subtype /Stamp /Rect [120 120 180 180] /F 4 /CA 0.5 /AP << /N 8 0 R >>";
    const MARK: &str = "/Subtype /PrinterMark /Rect [150 5 190 15] /F 4 /AP << /N 9 0 R >>";
    // У `WIDGET` S1-8 нет `/T`: модель такой виджет не пропускает (gs его не рисует, с
    // сообщением). С `/T` — тот же вход, который рисуется.
    let widget_t = WIDGET.replace("/FT /Btn", "/FT /Btn /T (w)");
    let source = |catalog: &str, page: &str, annots: &[&str]| {
        let list = annots
            .iter()
            .map(|annot| format!("<< /Type /Annot {annot} >>"))
            .collect::<Vec<_>>()
            .join(" ");
        model::build(
            "1.7",
            &[
                (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
                (
                    2,
                    "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".into(),
                ),
                (
                    3,
                    format!(
                        "<< /Type /Page /Parent 2 0 R {page} /Contents 4 0 R /Annots [{list}] >>"
                    ),
                ),
                (4, model::stream("", DIRTY)),
                (
                    5,
                    model::stream(
                        "/Type /XObject /Subtype /Form /BBox [10 10 60 40] /Matrix [0 1 -1 0 0 0] \
                         /Resources << >>",
                        "10 10 m 60 40 l S 30 15 5 5 re f 0 1 0 rg 20 20 20 10 re f",
                    ),
                ),
                (
                    6,
                    model::stream(
                        "/BBox [0 0 40 40] /Resources << >>",
                        "1 0 0 rg 0 0 40 40 re f 0 0 m 40 40 l S",
                    ),
                ),
                (
                    7,
                    model::stream(
                        "/BBox [0 0 40 40] /Resources << >>",
                        "0 0 1 rg 0 0 40 40 re f",
                    ),
                ),
                (
                    8,
                    model::stream(
                        "/Subtype /Form /BBox [0 0 10 10] /Resources << >>",
                        "0 0 10 10 re f",
                    ),
                ),
                (
                    9,
                    model::stream(
                        "/Subtype /Form /BBox [0 0 20 5] /Resources << >>",
                        "0 0 0 1 k 0 0 20 5 re f",
                    ),
                ),
                (10, "<< /Type /OCG /Name (Marks) >>".into()),
            ],
            "",
            &[],
        )
    };
    let hidden_state = WIDGET.replace("/AS /On", "/AS /Missing");
    let hidden_state_t = widget_t.replace("/AS /On", "/AS /Missing");
    let stamp_unprinted_oc = format!("{} /OC 10 0 R", STAMP.replace(" /F 4", ""));
    let unprinted = "/Subtype /Stamp /Rect [20 20 80 60] /AP << /N 5 0 R >>";
    let stamp_oc = format!("{STAMP} /OC 10 0 R");
    let hidden = "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>";
    let shown = "/OCProperties << /OCGs [10 0 R] /D << >> >>";
    // Обводка в видах `STAMP` и `WIDGET` готова с S1-24 (её бриф, Р12), под компоновщиком
    // (`/CA` включает его) — с шага 5в S1-20; компоновщик в 16 битах — у S1-20. Незакрытый
    // `q` содержимого — жалоба gs.
    vec![
        case(
            "S18-printable",
            source("", "", &[STAMP, WIDGET, TRANSLUCENT, MARK]),
        )
        .expect(Expect::Error),
        case(
            "S18-printable_t",
            source("", "", &[STAMP, &widget_t, TRANSLUCENT, MARK]),
        )
        .complaint(),
        case(
            "S18-printable_t_rot90_crop",
            source(
                "",
                "/Rotate 90 /CropBox [10 5 190 195]",
                &[STAMP, &widget_t, TRANSLUCENT, MARK],
            ),
        )
        .complaint(),
        case("S18-mark", source("", "", &[MARK])).complaint(),
        case(
            "S18-mark_rot90_crop",
            source("", "/Rotate 90 /CropBox [10 5 190 195]", &[MARK]),
        )
        .complaint(),
        case("S18-translucent", source("", "", &[TRANSLUCENT])).complaint(),
        case("S18-unprinted", source("", "", &[unprinted, &hidden_state])).expect(Expect::Error),
        case(
            "S18-unprinted_t",
            source("", "", &[unprinted, &hidden_state_t]),
        )
        .complaint()
        .warns("pdf.annots"),
        case("S18-layer_hidden", source(hidden, "", &[&stamp_oc]))
            .standard_as(OC, source(hidden, "", &[&stamp_unprinted_oc]))
            .complaint(),
        case("S18-layer_shown", source(shown, "", &[&stamp_oc])).complaint(),
    ]
}

/// Семейство АМ (A3): `/Rect`, `/BBox`, `/Matrix` × `/Rotate` 90, 180, 270. Вид —
/// несимметричный: пурпур по всему `BBox`, голубой квадрат в левом нижнем углу, жёлтая
/// полоса сверху.
fn am_rows() -> Vec<Case> {
    let view = |bbox: [f64; 4]| {
        let [x0, y0, x1, y1] = bbox;
        let (w, h) = (x1 - x0, y1 - y0);
        format!(
            "0 1 0 0 k {x0} {y0} {w} {h} re f 1 0 0 0 k {x0} {y0} {} {} re f 0 0 1 0 k {x0} {} \
             {w} {} re f",
            w / 3.0,
            h / 3.0,
            y1 - h / 5.0,
            h / 5.0
        )
    };
    let geometries: [(&str, &str, [f64; 4], &str); 10] = [
        ("plain", "100 0 200 100", [0.0, 0.0, 100.0, 100.0], ""),
        ("scaled", "20 10 180 90", [0.0, 0.0, 50.0, 50.0], ""),
        ("reversed", "180 90 20 10", [0.0, 0.0, 50.0, 50.0], ""),
        (
            "bbox_offset",
            "30 20 130 80",
            [100.0, 200.0, 150.0, 250.0],
            "",
        ),
        (
            "rot",
            "40 10 140 90",
            [0.0, 0.0, 60.0, 40.0],
            "/Matrix [0 1 -1 0 0 0]",
        ),
        (
            "rot45",
            "50 10 150 90",
            [0.0, 0.0, 50.0, 50.0],
            "/Matrix [0.7071 0.7071 -0.7071 0.7071 0 0]",
        ),
        (
            "skew",
            "60 20 160 80",
            [0.0, 0.0, 40.0, 40.0],
            "/Matrix [1 0 0.5 1 0 0]",
        ),
        (
            "scale_shift",
            "10 10 110 90",
            [0.0, 0.0, 40.0, 80.0],
            "/Matrix [2 0 0 0.5 10 -5]",
        ),
        (
            "flip",
            "100 0 200 100",
            [0.0, 0.0, 50.0, 50.0],
            "/Matrix [-1 0 0 1 0 0]",
        ),
        (
            "fraction",
            "10.3 20.7 150.45 77.25",
            [0.5, 0.25, 33.3, 21.1],
            "/Matrix [1 0 0 1 0.125 0.375]",
        ),
    ];
    let mut v = Vec::new();
    for rotate in [90, 180, 270] {
        for (name, rect, bbox, matrix) in geometries {
            let [x0, y0, x1, y1] = bbox;
            v.push(case(
                format!("АМ-{name}-{rotate}"),
                Page {
                    annot: &format!("/Subtype /Square /F 4 /Rect [{rect}] {AP}"),
                    page: &format!("/Rotate {rotate}"),
                    view: &view(bbox),
                    bbox: Some(&format!("/BBox [{x0} {y0} {x1} {y1}]")),
                    view_dict: matrix,
                    content: Some(""),
                    ..Page::default()
                }
                .pdf(),
            ));
        }
    }
    v
}

/// Группа вида (Р4, `research/29` §1.5, §1.9) и плашки вида без аннотаций (§1.11).
fn group_rows() -> Vec<Case> {
    // Две заливки с `ca 0.5` внахлёст: у группы с выбиванием вторая не ложится на первую.
    let grouped = |group: &str| {
        Page {
            annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
            view: "/G gs 0 1 0 0 k 0 0 70 70 re f 1 0 0 0 k 30 30 70 70 re f",
            view_dict: &format!(
                "/Group << /S /Transparency {group} >> /Resources << /ExtGState << /G << /ca 0.5 \
                 >> >> >>"
            ),
            ..Page::default()
        }
        .pdf()
    };
    // Вид из словаря состояний компоновщик не включает (§1.9: только поток `/AP /N`).
    let state_group = Page {
        annot: &format!("/Subtype /Square /F 4 {R} /AS /On /AP << /N << /On 5 0 R >> >>"),
        view_dict: "/Group << /S /Transparency >>",
        ..Page::default()
    }
    .pdf();
    // Плашка `B` и `All` содержимого, плашка `A` вида: без аннотаций места `A` в ёмкости
    // нет — у `psdcmyk16` нет и свободного места, которое красит `All` (§1.11, А50;
    // `research/23` §1.4).
    let separation = |name: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 0.5 0 0] /N 1 >>]"
        )
    };
    let spot = Page {
        annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
        view: "/CS0 cs 1 scn 0 0 100 100 re f",
        view_dict: &format!(
            "/Resources << /ColorSpace << /CS0 {} >> >>",
            separation("A")
        ),
        content: Some("/CSB cs 1 scn 0 0 50 100 re f /CSAll cs 1 scn 50 0 50 100 re f"),
        resources: &format!(
            "/ColorSpace << /CSB {} /CSAll {} >>",
            separation("B"),
            separation("All")
        ),
        ..Page::default()
    }
    .pdf();
    // A view group without transparency in the resources does not turn the compositor on
    // (§1.9; diff review of part 2, М1; measurement `z2_view.py`, `group_only`): in gs the page
    // group `/CS /DeviceRGB` does not act, the view's K stays K. By the standard (S1-50 C9) the page group acts
    // always: the row is a `KindRow` of kind `page_cs` (`r11/harness.rs`).
    let group_only = Page {
        annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
        page: "/Group << /S /Transparency /CS /DeviceRGB >>",
        view: "0 0 0 1 k 0 0 100 100 re f",
        view_dict: "/Group << /S /Transparency >>",
        ..Page::default()
    }
    .pdf();
    vec![
        case("АГ-group", grouped("")),
        case("АГ-group_knockout", grouped("/K true")),
        case("АГ-group_isolated", grouped("/I true")),
        case("АГ-state_group", state_group),
        case("АГ-group_only", group_only),
        case("АГ-spot", spot.clone()),
        case("АГ-spot_no_annots", spot).without_annotations(),
    ]
}

/// Строки «Показ» и `/Annots` модели: отказ — ошибка; печатная — «совпал» (неготовое
/// «R11+» и починки — `NotReady`); непечатная — «совпал»; 3D без `Print` — по стандарту
/// с двойником `Hidden`. Жалоба gs — по столбцу строки.
fn model_rows() -> Vec<Case> {
    let mut all = model::annot_cases::annots();
    all.extend(model::annot_cases::printing());
    let mut cases = Vec::new();
    // Строки «Отбор» (Р2) повторяют З2 — там их ожидания явные.
    for row in all.into_iter().filter(|row| row.table != "Отбор") {
        let name = format!("модель-{}", row.name);
        let complained = ![model::cases::CLEAN, model::cases::UNMEASURED].contains(&row.gs);
        let mut c = case(name, row.bytes.clone());
        if matches!(
            row.expect,
            model::Expect::Refuse(..) | model::Expect::Limit(..)
        ) {
            cases.push(c.expect(Expect::Error));
            continue;
        }
        let (printed, pending) = selected(&row.bytes);
        let beyond = matches!(row.expect, model::Expect::Accept(codes) if codes
            .iter()
            .any(|(_, code)| *code == "pdf.gs_limit"));
        let standard = matches!(row.expect, model::Expect::Accept(codes) if codes
            .iter()
            .any(|(_, code)| *code == "pdf.by_standard"));
        // `Highlight` включает компоновщик gs и непечатный (`research/27` §1); в 16 битах
        // он ещё не готов.
        c = if standard {
            // Двойник — та же 3D с `Hidden`: замена той же длины, xref не сдвигается.
            let twin = String::from_utf8_lossy(&row.bytes)
                .replace("/Subtype /3D /F 0", "/Subtype /3D /F 2")
                .replace("/Subtype /3D /F 32", "/Subtype /3D /F 34");
            c.standard_as(PRINT_FLAG, twin.into_bytes())
        } else if printed && pending {
            // Свой рисунок gs (рамка `Link`, вид без `/AP`) — «R11+».
            c.expect(Expect::NotReady(R11_PLUS))
        } else if beyond {
            c.expect(Expect::Own)
        } else {
            c
        };
        if complained {
            c = c.complaint();
        }
        cases.push(c);
    }
    cases
}

/// По модели у печатных аннотаций страницы 1: есть ли печатная, есть ли у какой-то
/// неготовое «R11+» (`pending` или свой вид без `/AP`, кроме пустых ветвей Р3 — их
/// здесь нет: у строк модели `Link` и `Widget` без `/AP` не пусты).
fn selected(pdf: &[u8]) -> (bool, bool) {
    let Ok(doc) = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    ) else {
        return (false, false);
    };
    let Some(Ok(page)) = doc.page(1) else {
        return (false, false);
    };
    let list = page
        .annotations()
        .map(|read| read.value)
        .unwrap_or_default();
    let printed: Vec<_> = list.iter().filter(|a| a.printed()).collect();
    (
        !printed.is_empty(),
        printed.iter().any(|a| {
            a.pending() != ifpdf_model::Pending::default()
                || matches!(a.appearance(), ifpdf_model::Appearance::Own)
        }),
    )
}

fn all() -> Vec<Case> {
    let mut cases = model_rows();
    cases.extend(z2_rows());
    cases.extend(z2_view_rows());
    cases.extend(z3_rows());
    cases.extend(s18_rows());
    cases.extend(am_rows());
    cases.extend(group_rows());
    cases
}

/// Вид аннотации уровнем вложенности форм не считается (Н4 ревью диффа части 2): у gs вид
/// с цепочкой из 511 форм рисуется, из 512 — `Unrecoverable error` (`z2_forms.py`), как
/// цепочка из 511 и 512 форм в содержимом страницы (FACTS, замер S1-12 П1).
#[test]
fn view_form_levels() {
    let limit = |n| {
        let (_, codes) = harness::render_codes(&nested_view(n), false).expect("рендер");
        codes.contains(&"pdf.gs_limit")
    };
    assert!(!limit(511), "вид + 511 форм — в пределах gs");
    assert!(limit(512), "вид + 512 форм — предел gs");
}

/// «Совпал» с объявленным `pdf.by_standard` (`Case::match_counted`; решение координатора
/// S1-24 по `stop.md` 410c38ba): ровно одно объявленное — да; объявленное, но не выданное, —
/// ошибка; другое или лишнее — ошибка; без объявления — ни одного.
#[test]
fn match_counted_needs_exactly_declared_warning() {
    let stroke = format!("по стандарту (ISO 32000-1 {STROKE_SA}; …), gs иначе: 1 обводка");
    let other = "аннотация: Link с /BS — рамка по стандарту".to_string();
    let check = harness::standard_warnings;
    assert!(check(Some(STROKE_SA), std::slice::from_ref(&stroke)).is_ok());
    assert!(check(Some(STROKE_SA), &[]).is_err(), "объявлено, не выдано");
    assert!(
        check(Some(STROKE_SA), std::slice::from_ref(&other)).is_err(),
        "другое"
    );
    assert!(
        check(Some(STROKE_SA), &[stroke.clone(), other]).is_err(),
        "лишнее"
    );
    assert!(check(None, &[]).is_ok());
    assert!(check(None, &[stroke]).is_err(), "без объявления");
}

#[test]
fn hashes() {
    harness::hashes(&all(), FILE, TITLE, HINT);
}

#[test]
fn with_gs() {
    harness::with_gs(&all(), FILE, TITLE, HINT);
}
