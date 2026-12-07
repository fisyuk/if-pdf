//! Правила П1 на синтетике (бриф S1-60, П1, шаг 3): на каждое правило — файл, который его
//! нарушает; файлы прочих случаев его выполняют. Отношения:
//! - наш набор нарушенных правил П1 = набору, ради которого случай построен (все три части);
//! - с veraPDF (`PDFE_VERAPDF`): наш вердикт по каждой паре «файл, правило П1» = вердикту
//!   veraPDF, кроме пар Т-строк брифа (`EXCEPTIONS`).
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeSet;
use std::time::Instant;

use common::{ID, framed_pdf, full, pdf};
use ifpdf_conform::testing::verapdf::{Flavour, VeraPdf};
use ifpdf_conform::{Level, Options, Part, RuleSet, Status};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, SET, check, check_bytes};

/// Случай: имя, байты, нарушенные правила П1 частей 2 и 3 и части 1.
struct Case {
    name: &'static str,
    bytes: Vec<u8>,
    two: &'static [&'static str],
    one: &'static [&'static str],
}

fn case(
    name: &'static str,
    bytes: Vec<u8>,
    two: &'static [&'static str],
    one: &'static [&'static str],
) -> Case {
    Case {
        name,
        bytes,
        two,
        one,
    }
}

/// Каталог (1), `/Pages` (2), страница A4 (3) и объекты `extra` с номера 4.
fn doc(catalog: &str, page: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    doc_with(catalog, page, extra, ID)
}

fn doc_with(catalog: &str, page: &str, extra: &[Vec<u8>], trailer: &str) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] {page} >>").into_bytes(),
    ];
    objects.extend(extra.iter().cloned());
    pdf(&objects, trailer)
}

/// Поток со словарём `dict` и данными `data`, `/Length` по данным.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// Вид аннотации — пустая форма.
fn form() -> Vec<u8> {
    stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"")
}

/// Профиль ICC: заголовок 128 байт и пустая таблица тегов.
fn icc(class: &[u8; 4], space: &[u8; 4], major: u8) -> Vec<u8> {
    let mut header = vec![0u8; 132];
    header[0..4].copy_from_slice(&132u32.to_be_bytes());
    header[8] = major;
    header[9] = 0x10;
    header[12..16].copy_from_slice(class);
    header[16..20].copy_from_slice(space);
    header[20..24].copy_from_slice(b"XYZ ");
    header[36..40].copy_from_slice(b"acsp");
    let components = match space {
        b"GRAY" => 1,
        b"CMYK" => 4,
        _ => 3,
    };
    stream(&format!("/N {components}"), &header)
}

/// Страница с одной аннотацией (4) и видом (5).
fn annot(dict: &str) -> Vec<u8> {
    doc(
        "",
        "/Annots [4 0 R]",
        &[format!("<< /Type /Annot {dict} >>").into_bytes(), form()],
    )
}

const GOOD_ANNOT: &str = "/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >>";

/// Каталог с действием `/OpenAction`.
fn action(dict: &str) -> Vec<u8> {
    doc(&format!("/OpenAction << {dict} >>"), "", &[])
}

/// Форма: поле-виджет `widget` (4) на странице, вид (5).
fn acroform(form_extra: &str, widget: &str) -> Vec<u8> {
    doc(
        &format!("/AcroForm << /Fields [4 0 R] {form_extra} >>"),
        "/Annots [4 0 R]",
        &[
            format!(
                "<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /F 4 /P 3 0 R /T (f) {widget} >>"
            )
            .into_bytes(),
            form(),
        ],
    )
}

/// Подпись у потомка поля: виджет-потомок `kid` (4), словарь подписи с `Digest*` и
/// `/ByteRange` не по файлу (5), поле-родитель `parent` (6) в `/Fields`; `/Perms` — DocMDP.
fn sig_family(kid: &str, parent: &str) -> Vec<u8> {
    doc(
        "/Perms << /DocMDP 5 0 R >> /AcroForm << /Fields [6 0 R] /SigFlags 3 >>",
        "/Annots [4 0 R]",
        &[
            format!(
                "<< /Type /Annot /Subtype /Widget /Parent 6 0 R {kid} /Rect [0 0 0 0] /F 4 /P 3 0 R >>"
            )
            .into_bytes(),
            b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> \
              /Reference [<< /Type /SigRef /TransformMethod /DocMDP /DigestMethod /MD5 >>] >>".to_vec(),
            format!("<< {parent} /Kids [4 0 R] >>").into_bytes(),
        ],
    )
}

/// Слои: OCG (4) и конфигурации.
fn layers(ocp: &str) -> Vec<u8> {
    layers_with("/OCGs [4 0 R]", ocp)
}

/// Слои: OCG (4), свой `/OCGs` и конфигурации.
fn layers_with(ocgs: &str, ocp: &str) -> Vec<u8> {
    doc(
        &format!("/OCProperties << {ocgs} {ocp} >>"),
        "",
        &[b"<< /Type /OCG /Name (a) >>".to_vec()],
    )
}

/// Output intents каталога и профили с номера 4.
fn intents(list: &str, profiles: &[Vec<u8>]) -> Vec<u8> {
    doc(&format!("/OutputIntents [{list}]"), "", profiles)
}

fn intent(subtype: &str, profile: u32, extra: &str) -> String {
    format!(
        "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (x) \
         /DestOutputProfile {profile} 0 R {extra} >>"
    )
}

/// Объект 4 в каталоге под ключом `/X`.
fn with_x(body: Vec<u8>) -> Vec<u8> {
    doc("/X 4 0 R", "", &[body])
}

/// Байты `prefix` перед `%PDF-`; смещения последней секции xref и `startxref` — от байта 0
/// входа (сдвинуты на длину `prefix`).
fn from_zero(bytes: &[u8], prefix: &[u8]) -> Vec<u8> {
    let shift = prefix.len();
    let number = |digits: &[u8]| -> usize {
        std::str::from_utf8(digits)
            .expect("цифры")
            .parse()
            .expect("число")
    };
    let start = bytes
        .windows(6)
        .rposition(|window| window == b"\nxref\n")
        .expect("xref")
        + 6;
    let trailer = start
        + bytes[start..]
            .windows(7)
            .position(|window| window == b"trailer")
            .expect("trailer");
    let mut out = prefix.to_vec();
    out.extend_from_slice(&bytes[..start]);
    for line in bytes[start..trailer].split_inclusive(|byte| *byte == b'\n') {
        if line.len() == 20 && line[17] == b'n' {
            out.extend_from_slice(format!("{:010}", number(&line[..10]) + shift).as_bytes());
            out.extend_from_slice(&line[10..]);
        } else {
            out.extend_from_slice(line);
        }
    }
    let tail = &bytes[trailer..];
    let at = tail
        .windows(10)
        .rposition(|window| window == b"startxref\n")
        .expect("startxref")
        + 10;
    let end = at
        + tail[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .expect("EOL");
    out.extend_from_slice(&tail[..at]);
    out.extend_from_slice((number(&tail[at..end]) + shift).to_string().as_bytes());
    out.extend_from_slice(&tail[end..]);
    out
}

/// Заменить байты `from` на `to` той же длины.
fn patch(mut bytes: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len(), "замена той же длины");
    let at = bytes
        .windows(from.len())
        .position(|window| window == from)
        .expect("заменяемое есть");
    bytes[at..at + from.len()].copy_from_slice(to);
    bytes
}

/// Файл с потоком xref (без двоичного комментария и `/ID`).
fn xref_stream() -> Vec<u8> {
    ifpdf_cos::testing::stream_document(
        "1.7",
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
        ],
    )
}

/// Линеаризованный файл (первое тело — словарь `/Linearized`, `/L` — длина файла): секция
/// первой страницы (на неё указывает последний `startxref`) — сразу за телами, основная —
/// в конце файла (ISO 32000-1, прил. F). `/ID` — в трейлере первой страницы (`head`) или
/// основном (`old`).
fn linearized(head: &str, old: &str) -> Vec<u8> {
    let objects = [
        b"<< /Linearized 1 /L 0000000000 >>".to_vec(),
        b"<< /Type /Catalog /Pages 3 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [4 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 3 0 R /MediaBox [0 0 595 842] >>".to_vec(),
    ];
    let base = patch(pdf(&objects, old), b"/Root 1 0 R", b"/Root 2 0 R");
    let at = base
        .windows(6)
        .rposition(|window| window == b"\nxref\n")
        .expect("xref")
        + 1;
    let section = |prev: usize| {
        format!(
            "xref\n0 1\n0000000000 65535 f\r\ntrailer\n<< /Size 5 /Root 2 0 R /Prev {prev:010} {head} >>\nstartxref\n0\n%%EOF\n"
        )
    };
    let size = section(0).len();
    let mut bytes = base[..at].to_vec();
    bytes.extend_from_slice(section(at + size).as_bytes());
    let text = String::from_utf8_lossy(&base[at..]).into_owned();
    let (main, _) = text.rsplit_once("startxref\n").expect("startxref");
    bytes.extend_from_slice(format!("{main}startxref\n{at}\n%%EOF\n").as_bytes());
    let length = format!("/L {:010}", bytes.len());
    patch(bytes, b"/L 0000000000", length.as_bytes())
}

/// Второй `/ID`: вторая строка другая.
const ID2: &str = "/ID [<0123456789ABCDEF0123456789ABCDEF> <FFFF456789ABCDEF0123456789ABCDEF>]";

/// Дописанное обновление: объект `number` и секция xref с `/Prev` на прежний `startxref`;
/// в трейлере — `/Root {root} 0 R` и `trailer`.
fn update(mut bytes: Vec<u8>, number: u32, root: u32, trailer: &str) -> Vec<u8> {
    let prev = {
        let text = String::from_utf8_lossy(&bytes);
        let tail = text.rsplit("startxref\n").next().expect("startxref");
        tail.lines()
            .next()
            .expect("число")
            .trim()
            .parse::<usize>()
            .expect("смещение")
    };
    let offset = bytes.len();
    bytes.extend_from_slice(format!("{number} 0 obj\n<< /A 1 >>\nendobj\n").as_bytes());
    let xref = bytes.len();
    bytes.extend_from_slice(
        format!(
            "xref\n{number} 1\n{offset:010} 00000 n\r\ntrailer\n<< /Size {} /Root {root} 0 R /Prev {prev} {trailer} >>\nstartxref\n{xref}\n%%EOF\n",
            number + 1
        )
        .as_bytes(),
    );
    bytes
}

/// Кусок с рамкой объекта `n` по шаблону: `{n}` — номер.
fn framed(template: &str, number: u32, body: &str) -> Vec<u8> {
    template
        .replace("{n}", &number.to_string())
        .replace("{body}", body)
        .into_bytes()
}

/// Файл, где рамка объекта 3 (страница) задана шаблоном.
fn frame(template: &str) -> Vec<u8> {
    let objects = vec![
        framed(
            "{n} 0 obj\n{body}\nendobj\n",
            1,
            "<< /Type /Catalog /Pages 2 0 R >>",
        ),
        framed(
            "{n} 0 obj\n{body}\nendobj\n",
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        ),
        framed(
            template,
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
        ),
    ];
    framed_pdf(&objects, ID)
}

fn cases() -> Vec<Case> {
    let base = doc("", "", &[]);
    let long_string = format!("/X ({})", "a".repeat(32_768));
    let longer_string = format!("/X ({})", "a".repeat(65_536));
    let big_array = format!("/X [{}]", "0 ".repeat(8_192));
    let big_dict = format!(
        "/X << {} >>",
        (0..4_096).map(|i| format!("/K{i} 0 ")).collect::<String>()
    );
    let long_name = format!("/X /{}", "n".repeat(128));
    vec![
        case("base", base.clone(), &[], &[]),
        case("full", full(), &["6.3.2-1", "6.3.2-2", "6.5.1-1"], &["6.5.3-2", "6.6.1-1"]),
        // 1: заголовок
        case("header_2_0", patch(base.clone(), b"%PDF-1.7", b"%PDF-2.0"), &["6.1.2-1"], &[]),
        // Байты перед `%PDF-`: разбор читает смещения от `%` (S1-61), заголовок — не с
        // байта 0 (ISO 19005-2, 6.1.2); комментарий за строкой заголовка на месте.
        case("header_junk", [b"SomeData\n".as_slice(), &base].concat(), &["6.1.2-1"], &["6.1.2-1"]),
        // То же, но смещения — от байта 0 входа: разбор не отрезает байты перед `%PDF-`,
        // строка заголовка для 6.1.2-2 — всё равно с `%PDF-`.
        case("header_junk_zero", from_zero(&base, b"SomeData\n"), &["6.1.2-1"], &["6.1.2-1"]),
        case(
            "header_comment",
            patch(base.clone(), b"%\xE2\xE3\xCF\xD3", b"%abcd"),
            &["6.1.2-2"],
            &["6.1.2-2"],
        ),
        // 2: трейлер, /ID, %%EOF
        case("id_missing", doc_with("", "", &[], ""), &["6.1.3-1"], &["6.1.3-1"]),
        // Линеаризованный: трейлер файла — трейлер первой страницы во всех частях.
        case("id_first_page", linearized(ID, ""), &[], &[]),
        // Ч.1, 6.1.3-4 (ISO 19005-1 Cor.2): равенство требуется, когда /ID есть в обоих
        // трейлерах; veraPDF ловит и /ID только в основном (Т30).
        case("id_main_only", linearized("", ID), &["6.1.3-1"], &["6.1.3-1"]),
        case("id_first_differs", linearized(ID, ID2), &[], &["6.1.3-4"]),
        // Линеаризованный с дописанным обновлением: /L не равен длине файла — файл не
        // линеаризован (ISO 32000-1, табл. F.1; ISO 19005-1 Cor.2, 6.1.3), трейлер — последний.
        case("lin_update_id", update(linearized(ID, ""), 5, 2, ID2), &[], &[]),
        case(
            "lin_update_no_id",
            update(linearized(ID, ""), 5, 2, ""),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "id_first_empty",
            doc_with("", "", &[], "/ID [<> <0123456789ABCDEF0123456789ABCDEF>]"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "id_second_empty",
            doc_with("", "", &[], "/ID [<0123456789ABCDEF0123456789ABCDEF> <>]"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "id_both_empty",
            doc_with("", "", &[], "/ID [<> <>]"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        // Массив /ID и его строки — косвенные объекты: прямыми ISO 32000-1, табл. 15
        // требует их только при /Encrypt.
        case(
            "id_indirect",
            doc_with(
                "",
                "",
                &[b"[<0123456789ABCDEF0123456789ABCDEF> <0123456789ABCDEF0123456789ABCDEF>]"
                    .to_vec()],
                "/ID 4 0 R",
            ),
            &[],
            &[],
        ),
        case(
            "id_indirect_strings",
            doc_with(
                "",
                "",
                &[
                    b"<0123456789ABCDEF0123456789ABCDEF>".to_vec(),
                    b"<0123456789ABCDEF0123456789ABCDEF>".to_vec(),
                ],
                "/ID [4 0 R 5 0 R]",
            ),
            &[],
            &[],
        ),
        // Ссылка на отсутствующий объект — null (ISO 32000-1, 7.3.10), не массив.
        case(
            "id_indirect_missing",
            doc_with("", "", &[], "/ID 9 0 R"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "after_eof",
            [base.clone(), b"junk\n".to_vec()].concat(),
            &["6.1.3-3"],
            &["6.1.3-3"],
        ),
        // 3: xref
        case(
            "xref_double_space",
            patch_xref(&base, b"xref\n0 4\n", b"xref\n0  4\n"),
            &[],
            &["6.1.4-1"],
        ),
        case(
            "xref_eol",
            patch_xref(&base, b"\nxref\n", b"\nxref\n\n"),
            &["6.1.4-2"],
            &["6.1.4-2"],
        ),
        case("xref_stream", xref_stream(), &["6.1.2-2", "6.1.3-1"], &["6.1.2-2", "6.1.3-1", "6.1.4-3"]),
        // Скаляр и короткий массив косвенным объектом читаются как прямые (С1 ревью диффа).
        case(
            "annot_flags_indirect",
            doc(
                "",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 6 0 R /AP << /N 5 0 R >> >>".to_vec(),
                    form(),
                    b"2".to_vec(),
                ],
            ),
            &["6.3.2-2"],
            &["6.5.3-2"],
        ),
        case(
            "annot_subtype_indirect",
            doc(
                "",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype 6 0 R /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >> >>".to_vec(),
                    form(),
                    b"/Square".to_vec(),
                ],
            ),
            &[],
            &[],
        ),
        case(
            "action_s_indirect",
            doc("/OpenAction << /S 4 0 R /JS (1) >>", "", &[b"/JavaScript".to_vec()]),
            &["6.5.1-1"],
            &["6.6.1-1"],
        ),
        case(
            "action_next_indirect",
            doc(
                "/OpenAction << /S /URI /URI (x) /Next 4 0 R >>",
                "",
                &[b"[<< /S /JavaScript /JS (1) >>]".to_vec()],
            ),
            &["6.5.1-1"],
            &["6.6.1-1"],
        ),
        case(
            "need_appearances_indirect",
            doc("/AcroForm << /Fields [] /NeedAppearances 4 0 R >>", "", &[b"true".to_vec()]),
            &["6.4.1-3"],
            &["6.9-1"],
        ),
        case(
            "filter_indirect",
            doc(
                "/X 4 0 R",
                "",
                &[
                    stream("/Filter 5 0 R", b"\x80\x0b\x60\x50\x22\x0c\x0c\x85\x01"),
                    b"/LZWDecode".to_vec(),
                ],
            ),
            &["6.1.7.2-1"],
            &["6.1.10-1"],
        ),
        case(
            "box_indirect",
            doc("", "/TrimBox [0 0 4 0 R 100]", &[b"2".to_vec()]),
            &["6.1.13-11"],
            &[],
        ),
        case(
            "oc_name_indirect",
            doc(
                "/OCProperties << /OCGs [4 0 R] /D << /Name 5 0 R /Order [4 0 R] >> >>",
                "",
                &[b"<< /Type /OCG /Name (a) >>".to_vec(), b"(d)".to_vec()],
            ),
            &[],
            &["6.1.13-1"],
        ),
        // `/FT /Sig` у родителя поля (замечание 5 ревью диффа): подпись — у поля-потомка.
        case(
            "sig_ft_inherited",
            sig_family("/T (k) /V 5 0 R", "/FT /Sig /T (s)"),
            &["6.1.12-2", "6.4.3-1"],
            &["6.9-2"],
        ),
        // Потомок без своих /FT и /T — виджет поля, не поле: его /V — не подпись поля
        // (6.4.3-1 нет); 6.1.12-2 — по подписи из /Perms, как у `perms_only_docmdp`.
        case(
            "sig_widget_value",
            sig_family("/V 5 0 R", "/FT /Sig /T (s)"),
            &["6.1.12-2"],
            &["6.9-2"],
        ),
        // 4: шестнадцатеричные строки
        case("hex_odd", doc("/X <0A1>", "", &[]), &["6.1.6-1"], &["6.1.6-1"]),
        // `<0G>` в каталоге `Document::open` не принимает: тело — вне разобранного при
        // открытии.
        case("hex_bad", with_x(b"<0G>".to_vec()), &["6.1.6-2"], &["6.1.6-2"]),

        // 5: потоки
        case(
            "stream_length",
            with_x(b"<< /Length 4 >>\nstream\nabc\nendstream".to_vec()),
            &["6.1.7.1-1"],
            &["6.1.7-1"],
        ),
        // CRLF перед `endstream`, `/Length` с CR: CR — последний байт данных, EOL — LF.
        case(
            "stream_length_cr",
            with_x(b"<< /Length 4 >>\nstream\nabc\r\nendstream".to_vec()),
            &[],
            &[],
        ),
        // `stream` + CR без LF `Document::open` не принимает (`pdf.malformed`).
        case(
            "stream_no_eol",
            with_x(b"<< /Length 3 >>\nstream\nabcendstream".to_vec()),
            &["6.1.7.1-2"],
            &["6.1.7-2"],
        ),
        case(
            "stream_crlf_indirect_length",
            doc("/X 4 0 R", "", &[b"<< /Length 5 0 R >>\nstream\r\nabc\r\nendstream".to_vec(), b"3".to_vec()]),
            &[],
            &[],
        ),
        case(
            "stream_f",
            with_x(b"<< /Length 3 /F (ext.dat) >>\nstream\nabc\nendstream".to_vec()),
            &["6.1.7.1-3"],
            &["6.1.7-3"],
        ),
        // 6: фильтры
        case(
            "filter_lzw",
            with_x(stream("/Filter /LZWDecode", b"\x80\x0b\x60\x50\x22\x0c\x0c\x85\x01")),
            &["6.1.7.2-1"],
            &["6.1.10-1"],
        ),
        case(
            "filter_abbreviation",
            with_x(stream("/Filter /AHx", b"41>")),
            &["6.1.7.2-1"],
            &[],
        ),
        // 7: имена UTF-8
        case(
            "name_utf8",
            doc(
                "",
                "/Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R",
                &[
                    b"<< /Type /Font /Subtype /Type1 /BaseFont /Ab#FFcd >>".to_vec(),
                    stream("", b"BT /F1 12 Tf (a) Tj ET"),
                ],
            ),
            &["6.1.8-1"],
            &[],
        ),
        // 8: рамка объекта
        case("frame_spaces", frame("{n}  0 obj\n{body}\nendobj\n"), &["6.1.9-1"], &["6.1.8-1"]),
        case("frame_obj_eol", frame("{n} 0 obj {body}\nendobj\n"), &["6.1.9-1"], &["6.1.8-1"]),
        case("frame_endobj_eol", frame("{n} 0 obj\n{body} endobj\n"), &["6.1.9-1"], &["6.1.8-1"]),
        case("frame_crlf", frame("{n} 0 obj\r\n{body}\r\nendobj\r\n"), &[], &[]),
        // 9: /Perms
        case(
            "perms_key",
            doc("/Perms << /Foo 4 0 R >>", "", &[b"<< /Type /Sig >>".to_vec()]),
            &["6.1.12-1"],
            &[],
        ),
        case(
            "perms_digest",
            doc(
                "/Perms << /DocMDP 5 0 R >> /AcroForm << /Fields [4 0 R] /SigFlags 3 >>",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype /Widget /FT /Sig /T (s) /V 5 0 R /Rect [0 0 0 0] /F 4 /P 3 0 R >>".to_vec(),
                    b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> \
                      /Reference [<< /Type /SigRef /TransformMethod /DocMDP /DigestMethod /MD5 >>] >>".to_vec(),
                ],
            ),
            &["6.1.12-2", "6.4.3-1"],
            &["6.9-2"],
        ),
        case(
            "perms_only_docmdp",
            doc(
                "/Perms << /DocMDP 4 0 R >>",
                "",
                &[b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> \
                    /Reference [<< /Type /SigRef /TransformMethod /DocMDP /DigestMethod /MD5 >>] >>".to_vec()],
            ),
            &["6.1.12-2"],
            &[],
        ),
        // 10: пределы
        case("int_big", doc("/X 2147483648", "", &[]), &["6.1.13-1"], &["6.1.12-1"]),
        case("real_32768", doc("/X 32768.0", "", &[]), &[], &["6.1.12-2"]),
        case(
            "real_huge",
            doc(&format!("/X {}.0", "4".repeat(39)), "", &[]),
            &["6.1.13-2"],
            &["6.1.12-2"],
        ),
        case(
            "real_tiny",
            doc(&format!("/X 0.{}1", "0".repeat(40)), "", &[]),
            &["6.1.13-5"],
            &[],
        ),
        case("string_32768", doc(&long_string, "", &[]), &["6.1.13-3"], &[]),
        case("string_65536", doc(&longer_string, "", &[]), &["6.1.13-3"], &["6.1.12-3"]),
        case("name_128", doc(&long_name, "", &[]), &["6.1.13-4"], &["6.1.12-4"]),
        case("array_8192", doc(&big_array, "", &[]), &[], &["6.1.12-5"]),
        case("dict_4096", doc(&big_dict, "", &[]), &[], &["6.1.12-6"]),
        // 12: боксы
        case(
            "box_small",
            patch(base.clone(), b"/MediaBox [0 0 595 842]", b"/MediaBox [0 0 2.0 842]"),
            &["6.1.13-11"],
            &[],
        ),
        case("box_trim_big", doc("", "/TrimBox [0 0 20000 100]", &[]), &["6.1.13-11"], &[]),
        // 15: output intent
        case(
            "intent_good",
            intents(&intent("GTS_PDFA1", 4, ""), &[icc(b"prtr", b"CMYK", 2)]),
            &[],
            &[],
        ),
        case(
            "intent_class",
            intents(&intent("GTS_PDFA1", 4, ""), &[icc(b"scnr", b"RGB ", 2)]),
            &["6.2.3-1"],
            &["6.2.2-1"],
        ),
        case(
            "intent_v4",
            intents(&intent("GTS_PDFA1", 4, ""), &[icc(b"mntr", b"RGB ", 4)]),
            &[],
            &["6.2.2-1"],
        ),
        case(
            "intent_two_profiles",
            intents(
                &format!("{} {}", intent("GTS_PDFA1", 4, ""), intent("GTS_PDFX", 5, "")),
                &[icc(b"prtr", b"CMYK", 2), icc(b"prtr", b"CMYK", 2)],
            ),
            &["6.2.3-2"],
            &["6.2.2-2"],
        ),
        case(
            "intent_profile_ref",
            intents(
                &intent("GTS_PDFX", 4, "/DestOutputProfileRef << /URLs [(http://x)] >>"),
                &[icc(b"prtr", b"CMYK", 2)],
            ),
            &["6.2.3-3"],
            &[],
        ),
        // 36–39: аннотации
        case("annot_good", annot(GOOD_ANNOT), &[], &[]),
        case(
            "annot_3d",
            annot("/Subtype /3D /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >>"),
            &["6.3.1-1"],
            &["6.5.2-1"],
        ),
        case(
            "annot_polygon",
            annot("/Subtype /Polygon /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >>"),
            &[],
            &["6.5.2-1"],
        ),
        case(
            "annot_no_f",
            annot("/Subtype /Square /Rect [0 0 10 10] /AP << /N 5 0 R >>"),
            &["6.3.2-1"],
            &["6.5.3-2"],
        ),
        case(
            "annot_hidden",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 6 /AP << /N 5 0 R >>"),
            &["6.3.2-2"],
            &["6.5.3-2"],
        ),
        case(
            "annot_toggle_no_view",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 260 /AP << /N 5 0 R >>"),
            &["6.3.2-2"],
            &[],
        ),
        case(
            "annot_ca",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /CA 0.5 /AP << /N 5 0 R >>"),
            &[],
            &["6.5.3-1"],
        ),
        case(
            "annot_c",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /C [1 0 0] /AP << /N 5 0 R >>"),
            &[],
            &["6.5.3-3"],
        ),
        case(
            "annot_no_ap",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4"),
            &["6.3.3-1"],
            &[],
        ),
        case(
            "annot_ap_d",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R /D 5 0 R >>"),
            &["6.3.3-2"],
            &["6.5.3-4"],
        ),
        case(
            "annot_n_dict",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N << /On 5 0 R >> >>"),
            &["6.3.3-4"],
            &["6.5.3-6"],
        ),
        case(
            "widget_btn_stream",
            acroform("", "/FT /Btn /AP << /N 5 0 R >>"),
            &["6.3.3-3"],
            &["6.5.3-5"],
        ),
        case("widget_no_ap", acroform("", "/FT /Tx"), &["6.3.3-1"], &["6.9-2"]),
        // 40: формы
        case("widget_good", acroform("", "/FT /Tx /AP << /N 5 0 R >>"), &[], &[]),
        case(
            "widget_a",
            acroform("", "/FT /Tx /AP << /N 5 0 R >> /A << /S /URI /URI (http://x) >>"),
            &["6.4.1-1"],
            &["6.6.1-3"],
        ),
        case(
            "widget_aa",
            acroform("", "/FT /Tx /AP << /N 5 0 R >> /AA << /E << /S /URI /URI (http://x) >> >>"),
            &["6.4.1-1", "6.4.1-2"],
            &["6.6.2-1", "6.6.2-2"],
        ),
        case(
            "need_appearances",
            acroform("/NeedAppearances true", "/FT /Tx /AP << /N 5 0 R >>"),
            &["6.4.1-3"],
            &["6.9-1"],
        ),
        case(
            "xfa",
            acroform("/XFA (x)", "/FT /Tx /AP << /N 5 0 R >>"),
            &["6.4.2-1"],
            &[],
        ),
        case("needs_rendering", doc("/NeedsRendering true", "", &[]), &["6.4.2-2"], &[]),
        case("needs_rendering_false", doc("/NeedsRendering false", "", &[]), &["6.4.2-2"], &[]),
        // 41: подпись
        case(
            "signature_range",
            doc(
                "/AcroForm << /Fields [4 0 R] /SigFlags 3 >>",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype /Widget /FT /Sig /T (s) /V 5 0 R /Rect [0 0 0 0] /F 4 /P 3 0 R >>".to_vec(),
                    b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> >>".to_vec(),
                ],
            ),
            &["6.4.3-1"],
            &["6.9-2"],
        ),
        // 42: действия
        case("action_javascript", action("/S /JavaScript /JS (x)"), &["6.5.1-1"], &["6.6.1-1"]),
        case("action_hide", action("/S /Hide /T (x)"), &["6.5.1-1"], &["6.6.1-1"]),
        case("action_named", action("/S /Named /N /Print"), &["6.5.1-2"], &["6.6.1-2"]),
        case("action_named_ok", action("/S /Named /N /NextPage"), &[], &[]),
        case(
            "action_next",
            action("/S /URI /URI (http://x) /Next [<< /S /Launch /F (a) >>]"),
            &["6.5.1-1"],
            &["6.6.1-1"],
        ),
        case("action_unknown", action("/S /Foo"), &[], &[]),
        case("action_setocgstate", action("/S /SetOCGState /State []"), &["6.5.1-1"], &[]),
        case(
            "javascript_not_action",
            doc("/A << /S /JavaScript /JS (x) >>", "", &[]),
            &[],
            &[],
        ),
        // 43: /AA
        case(
            "catalog_aa",
            doc("/AA << /WC << /S /URI /URI (http://x) >> >>", "", &[]),
            &["6.5.2-1"],
            &["6.6.2-3"],
        ),
        case(
            "page_aa",
            doc("", "/AA << /O << /S /URI /URI (http://x) >> >>", &[]),
            &["6.5.2-2"],
            &[],
        ),
        // 49: слои
        case("oc_good", layers("/D << /Name (d) /Order [4 0 R] >>"), &[], &["6.1.13-1"]),
        case("oc_no_name", layers("/D << /Order [4 0 R] >>"), &["6.9-1"], &["6.1.13-1"]),
        case(
            "oc_duplicate",
            layers("/D << /Name (d) >> /Configs [<< /Name (d) >>]"),
            &["6.9-2"],
            &["6.1.13-1"],
        ),
        case("oc_order", layers("/D << /Name (d) /Order [] >>"), &["6.9-3"], &["6.1.13-1"]),
        // Два OCG с одним /Name, в /Order — один: «references to all OCGs» (ISO 19005-2,
        // 6.9) — по объектам, а не по именам.
        case(
            "oc_order_same_name",
            doc(
                "/OCProperties << /OCGs [4 0 R 5 0 R] /D << /Name (d) /Order [4 0 R] >> >>",
                "",
                &[
                    b"<< /Type /OCG /Name (a) >>".to_vec(),
                    b"<< /Type /OCG /Name (a) >>".to_vec(),
                ],
            ),
            &["6.9-3"],
            &["6.1.13-1"],
        ),
        // Ссылка /OCGs на отсутствующий объект — null (ISO 32000-1, 7.3.10), не OCG.
        case(
            "oc_ocgs_null",
            layers_with("/OCGs [4 0 R 9 0 R]", "/D << /Name (d) /Order [4 0 R] >>"),
            &[],
            &["6.1.13-1"],
        ),
        case(
            "oc_as",
            layers("/D << /Name (d) /AS [<< /Event /View /Category [/View] /OCGs [4 0 R] >>] >>"),
            &["6.9-4"],
            &["6.1.13-1"],
        ),
        // 50, 51
        case(
            "alternate_presentations",
            doc("/Names << /AlternatePresentations << /Names [] >> >>", "", &[]),
            &["6.10-1"],
            &[],
        ),
        case("pres_steps", doc("", "/PresSteps << /Type /NavNode >>", &[]), &["6.10-2"], &[]),
        case("requirements", doc("/Requirements []", "", &[]), &["6.11-1"], &[]),
    ]
}

/// Заменить в таблице xref (после `startxref` ничего не сдвигается: таблица — в конце).
fn patch_xref(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = bytes
        .windows(from.len())
        .rposition(|window| window == from)
        .expect("заменяемое есть");
    [&bytes[..at], to, &bytes[at + from.len()..]].concat()
}

/// Пары «файл, правило», где наш вердикт и veraPDF расходятся по Т-строке брифа:
/// (случай, номер части, правило, Т).
const EXCEPTIONS: &[(&str, u8, &str, &str)] = &[
    // Т24: пустая любая строка /ID — нарушение; veraPDF 2b ловит только обе, 1b — ни одну.
    ("id_first_empty", 1, "6.1.3-1", "Т24"),
    ("id_first_empty", 2, "6.1.3-1", "Т24"),
    ("id_first_empty", 3, "6.1.3-1", "Т24"),
    ("id_second_empty", 1, "6.1.3-1", "Т24"),
    ("id_second_empty", 2, "6.1.3-1", "Т24"),
    ("id_second_empty", 3, "6.1.3-1", "Т24"),
    ("id_both_empty", 1, "6.1.3-1", "Т24"),
    // Т30: ISO 19005-1 Cor.2, 6.1.3 — «if the ID keyword is present in both the first page
    // trailer dictionary and the last trailer dictionary»; /ID только в основном трейлере
    // под правило не подпадает, veraPDF ловит.
    ("id_main_only", 1, "6.1.3-4", "Т30"),
    // Т36: ISO 19005-2, 6.1.2 — «The file header shall begin at byte zero»; при смещениях
    // от байта 0 veraPDF байты перед `%PDF-` не ловит.
    ("header_junk_zero", 1, "6.1.2-1", "Т36"),
    ("header_junk_zero", 2, "6.1.2-1", "Т36"),
    ("header_junk_zero", 3, "6.1.2-1", "Т36"),
    // Т23: тип вне перечней ISO — не нарушение; veraPDF разрешает перечнем.
    ("action_unknown", 1, "6.6.1-1", "Т23"),
    ("action_unknown", 2, "6.5.1-1", "Т23"),
    ("action_unknown", 3, "6.5.1-1", "Т23"),
    // Т6, Т23: ч.1 — SetOCGState (PDF 1.5) не из перечня 6.6.1.
    ("action_setocgstate", 1, "6.6.1-1", "Т6, Т23"),
    // Толкование ISO 19005-2 и -3, п. 6.1.12: «If DocMDP is present, then the Signature
    // References dictionary … shall not contain … DigestMethod» — ссылки любой подписи
    // DocMDP, в том числе только из /Perms; veraPDF смотрит подписи полей.
    (
        "perms_only_docmdp",
        2,
        "6.1.12-2",
        "толкование ISO, п. 6.1.12",
    ),
    (
        "perms_only_docmdp",
        3,
        "6.1.12-2",
        "толкование ISO, п. 6.1.12",
    ),
    (
        "sig_widget_value",
        2,
        "6.1.12-2",
        "толкование ISO, п. 6.1.12",
    ),
    (
        "sig_widget_value",
        3,
        "6.1.12-2",
        "толкование ISO, п. 6.1.12",
    ),
    // Толкование ISO 19005-2 и -3, п. 6.9: «shall contain references to all OCGs in the
    // conforming file» — по объектам; veraPDF сравнивает OCG с /Order по /Name.
    ("oc_order_same_name", 2, "6.9-3", "толкование ISO, п. 6.9"),
    ("oc_order_same_name", 3, "6.9-3", "толкование ISO, п. 6.9"),
    // Толкование ISO 19005-2 и -3, п. 6.4.2: «a document's Catalog shall not contain the
    // NeedsRendering key» — нарушение само наличие ключа; veraPDF ловит только true.
    (
        "needs_rendering_false",
        2,
        "6.4.2-2",
        "толкование ISO, п. 6.4.2",
    ),
    (
        "needs_rendering_false",
        3,
        "6.4.2-2",
        "толкование ISO, п. 6.4.2",
    ),
];

/// Правила П1 части `part` со статусом `Checked`.
fn p1_rules(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| entry.landing == "P1" && entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| entry.rule.id)
        .collect()
}

fn number(part: &Part) -> u8 {
    if *part == A1B {
        1
    } else if *part == A2B {
        2
    } else {
        3
    }
}

/// Наши нарушенные правила П1 (хвосты id без `pdfa<n>:`).
fn ours(bytes: &[u8], part: &'static Part) -> BTreeSet<String> {
    let rules = p1_rules(part);
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let report = check_bytes(Bytes::from(bytes.to_vec()), &options).expect("проверка");
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .filter_map(|finding| {
            finding
                .rule
                .split_once(':')
                .map(|(_, tail)| tail.to_owned())
        })
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for part in [&A1B, &A2B, &A3B] {
            let declared: BTreeSet<String> = if number(part) == 1 {
                case.one
            } else {
                case.two
            }
            .iter()
            .map(|tail| (*tail).to_owned())
            .collect();
            let found = ours(&case.bytes, part);
            if found != declared {
                wrong.push(format!(
                    "{} по {}: {found:?} вместо {declared:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_p1_rule_has_a_violating_case() {
    let cases = cases();
    // Без случая: `/Encrypt` `Document::open` не открывает (`pdf.encrypted`; 6.1.3-2 —
    // `check_bytes`, Т4); 8 388 608 объектов — файл > 160 МБ. Ч.1 6.1.2-1 — `header_junk`.
    let without = [
        "pdfa1:6.1.3-2",
        "pdfa2:6.1.3-2",
        "pdfa3:6.1.3-2",
        "pdfa1:6.1.12-7",
        "pdfa2:6.1.13-7",
        "pdfa3:6.1.13-7",
    ];
    for part in [&A1B, &A2B, &A3B] {
        for rule in p1_rules(part) {
            let tail = rule.split_once(':').map(|(_, tail)| tail).unwrap_or(rule);
            let covered = cases.iter().any(|case| {
                if number(part) == 1 {
                    case.one
                } else {
                    case.two
                }
                .contains(&tail)
            });
            assert!(covered || without.contains(&rule), "у {rule} нет случая");
        }
    }
}

#[test]
fn verapdf_agrees_on_p1_rules() {
    let Some(vera) = VeraPdf::find() else {
        return;
    };
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p1-{}", std::process::id()));
    let dir = root.join("cases");
    std::fs::create_dir_all(&dir).expect("папка");
    let cases = cases();
    for (index, case) in cases.iter().enumerate() {
        std::fs::write(dir.join(format!("{index}.pdf")), &case.bytes).expect("файл");
    }
    let mut mismatches = Vec::new();
    let mut pairs = 0usize;
    for (flavour, part) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ] {
        let run = vera.validate(&dir, flavour);
        for (index, case) in cases.iter().enumerate() {
            let outcome = run.files.get(&format!("{index}.pdf")).expect("итог файла");
            let ours = ours(&case.bytes, part);
            for rule in p1_rules(part) {
                let tail = rule.split_once(':').map(|(_, tail)| tail).unwrap_or(rule);
                let (clause, test) = tail.rsplit_once('-').expect("пункт и номер");
                let theirs = outcome.failed(clause, test);
                let mine = ours.contains(tail);
                pairs += 1;
                let excused = EXCEPTIONS
                    .iter()
                    .any(|(name, n, r, _)| *name == case.name && *n == number(part) && *r == tail);
                if mine != theirs && !excused {
                    mismatches.push(format!(
                        "{} {} {tail}: мы {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {tail}: исключение не нужно",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!(
        "П1: пар «файл, правило» {pairs}, расхождений {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "расхождения с veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// Т3: байтовое нарушение в теле прежней ревизии — находка.
#[test]
fn bytes_rules_read_previous_revisions() {
    let first = doc("/X <0A1>", "", &[]);
    let startxref = {
        let text = String::from_utf8_lossy(&first);
        let tail = text.rsplit("startxref\n").next().expect("startxref");
        tail.lines()
            .next()
            .expect("число")
            .trim()
            .parse::<usize>()
            .expect("смещение")
    };
    let mut bytes = first.clone();
    let offset = bytes.len();
    bytes.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let xref = bytes.len();
    bytes.extend_from_slice(
        format!(
            "xref\n1 1\n{offset:010} 00000 n\r\ntrailer\n<< /Size 4 /Root 1 0 R /Prev {startxref} {ID} >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .as_bytes(),
    );
    for part in [&A1B, &A2B] {
        let tails = ours(&bytes, part);
        assert!(tails.contains("6.1.6-1"), "{}: {tails:?}", part.name);
    }
    let latest = ours(&doc("", "", &[]), &A2B);
    assert!(latest.is_empty());
}

/// Невмешательство: `check` не меняет документ.
#[test]
fn check_does_not_change_the_document() {
    let doc = Document::open(Bytes::from(full()), &Limits::default()).expect("открывается");
    let fingerprint = |doc: &Document| {
        let store = doc.store();
        (
            store.changed().count(),
            store.next_id(),
            doc.catalog().clone(),
        )
    };
    let before = fingerprint(&doc);
    let options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    check(&doc, &options).expect("проверка");
    assert_eq!(fingerprint(&doc), before);
}

/// Детерминизм: два процесса дают один отчёт. Сравниваются только строки отчёта (метка
/// `REPORT`), без служебного вывода libtest дочернего процесса (в нём время прогона).
#[test]
fn two_processes_give_one_report() {
    const CHILD: &str = "PDFE_PDFA_P1_CHILD";
    const REPORT: &str = "отчёт: ";
    if std::env::var_os(CHILD).is_some() {
        for part in [&A1B, &A2B] {
            let options = Options {
                part: Some(part),
                ..Options::default()
            };
            let report = check_bytes(Bytes::from(full()), &options).expect("проверка");
            println!("{REPORT}{:?}", report.findings);
        }
        return;
    }
    let exe = std::env::current_exe().expect("тест");
    let run = || {
        let output = std::process::Command::new(&exe)
            .args(["--exact", "two_processes_give_one_report", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("дочерний процесс");
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).expect("UTF-8");
        let lines: Vec<String> = stdout
            .lines()
            .filter(|line| line.starts_with(REPORT))
            .map(str::to_owned)
            .collect();
        assert_eq!(lines.len(), 2, "строк отчёта: {stdout}");
        lines.join("\n")
    };
    let first = run();
    assert!(
        first.contains("6.5.1-1"),
        "отчёт дочернего процесса: {first}"
    );
    assert_eq!(first, run());
}

/// Бомбы: длинная цепочка `/Next`, цикл `/Next`, цикл `/Parent` полей и закладок — без
/// паник и зависаний; время цепочки растёт линейно.
#[test]
fn bombs_end_in_linear_time() {
    let chain = |length: u32| {
        let mut extra = Vec::new();
        for index in 0..length {
            let next = if index + 1 < length {
                format!("/Next {} 0 R", index + 5)
            } else {
                String::new()
            };
            extra.push(format!("<< /S /URI /URI (x) {next} >>").into_bytes());
        }
        doc("/OpenAction 4 0 R", "", &extra)
    };
    let time = |bytes: &[u8]| {
        let start = Instant::now();
        ours(bytes, &A2B);
        start.elapsed().as_secs_f64()
    };
    let short = time(&chain(20_000));
    let long = time(&chain(40_000));
    println!("цепочка /Next: 20 000 — {short:.3} с, 40 000 — {long:.3} с");
    assert!(
        long < short * 4.0 + 0.5,
        "время не линейно: {short} → {long}"
    );
    let cycle = doc(
        "/OpenAction 4 0 R /Outlines 6 0 R /AcroForm << /Fields [8 0 R] >>",
        "",
        &[
            b"<< /S /URI /URI (x) /Next 5 0 R >>".to_vec(),
            b"<< /S /URI /URI (y) /Next 4 0 R >>".to_vec(),
            b"<< /First 7 0 R >>".to_vec(),
            b"<< /Title (a) /Next 7 0 R /First 7 0 R >>".to_vec(),
            b"<< /T (a) /Kids [9 0 R] >>".to_vec(),
            b"<< /T (b) /Kids [8 0 R] /Parent 8 0 R >>".to_vec(),
        ],
    );
    assert!(ours(&cycle, &A2B).is_empty());
}

/// Каталог с `/Metadata` не мешает правилам П1 (путь заявки).
#[test]
fn claimed_file_is_checked_by_claim() {
    let bytes = common::minimal(Some(&common::packet(&common::claim_elements("2", "B"))));
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("открывается");
    let report = check(&doc, &Options::default()).expect("проверка");
    assert_eq!(report.part, Some(&A2B));
    let p1 = p1_rules(&A2B);
    assert!(
        report
            .findings
            .iter()
            .all(|finding| !p1.contains(&finding.rule))
    );
}

/// Отчёт части 2 с потолком шагов `items` и распаковки `decoded`.
fn report_with(bytes: &[u8], items: u64, decoded: u64) -> ifpdf_conform::Report {
    let mut options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    options.limits.ceiling.items = items;
    options.limits.ceiling.decoded = decoded;
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("проверка")
}

fn is_unchecked(report: &ifpdf_conform::Report, rule: &str) -> bool {
    report
        .unchecked
        .iter()
        .any(|unchecked| unchecked.rule == rule)
}

/// Бомба слоёв: одна конфигурация 2 000 раз в `/Configs`, `/Order` — один массив из 2 000
/// ссылок. Конфигурация и `/Order` разбираются раз; бюджет кончился — 6.9-x «не
/// проверено».
#[test]
fn layer_bomb_is_bounded() {
    let configs = "5 0 R ".repeat(2_000);
    let order = format!("[{}]", "4 0 R ".repeat(2_000));
    let bytes = doc(
        &format!("/OCProperties << /OCGs [4 0 R] /D 5 0 R /Configs [{configs}] >>"),
        "",
        &[
            b"<< /Type /OCG /Name (a) >>".to_vec(),
            b"<< /Name (d) /Order 6 0 R >>".to_vec(),
            order.into_bytes(),
        ],
    );
    let small = report_with(&bytes, 100, u64::MAX);
    assert!(
        is_unchecked(&small, "pdfa2:6.9-1"),
        "бюджет 100: {:?}",
        small.unchecked
    );
    let start = Instant::now();
    let tails = ours(&bytes, &A2B);
    println!("бомба слоёв: {:.3} с", start.elapsed().as_secs_f64());
    assert!(
        tails.contains("6.9-2"),
        "повтор имени одной конфигурации: {tails:?}"
    );
    assert!(start.elapsed().as_secs_f64() < 2.0);
}

/// Бомба `/Order` у первой конфигурации слоёв: бюджет кончился на `/Order` — 6.9-3 «не
/// проверено», а 6.9-1 и 6.9-4 второй конфигурации проверены до конца.
#[test]
fn order_bomb_keeps_other_layer_rules() {
    let order = format!("[{}]", "4 0 R ".repeat(2_000));
    let bytes = doc(
        "/OCProperties << /OCGs [4 0 R] /D 5 0 R /Configs [6 0 R] >>",
        "",
        &[
            b"<< /Type /OCG /Name (a) >>".to_vec(),
            format!("<< /Name (d) /Order {order} >>").into_bytes(),
            b"<< /AS [] >>".to_vec(),
        ],
    );
    for (items, order_checked) in [(100, false), (u64::MAX, true)] {
        let report = report_with(&bytes, items, u64::MAX);
        let failed: BTreeSet<&str> = report.findings.iter().map(|found| found.rule).collect();
        assert_eq!(
            !is_unchecked(&report, "pdfa2:6.9-3"),
            order_checked,
            "бюджет {items}: {:?}",
            report.unchecked
        );
        for rule in ["pdfa2:6.9-1", "pdfa2:6.9-4"] {
            assert!(
                failed.contains(rule) && !is_unchecked(&report, rule),
                "бюджет {items}, {rule}: {failed:?}, {:?}",
                report.unchecked
            );
        }
    }
}

/// Набор `pdfa` из правил посадок `0` — выбор, как у `pdfa_stand --landings` (по полю
/// `landing` таблицы): правил прочих посадок в наборе нет, их обходы не идут
/// (`Collector::wants`).
struct Landings(&'static [&'static str]);

/// Правила П1–П2б-2: предмет теста бомбы аннотаций — обработка аннотаций П1 (ответ
/// координатора 2026-12-06 в `docs/tasks/S1-60/stop.md`); проход содержимого П3а-1а —
/// свой тест по счёту работы (`checks/content/tests.rs`).
static EARLIER: Landings = Landings(&["P1", "P2a", "P2b-1", "P2b-2"]);

impl RuleSet for Landings {
    fn set(&self) -> &'static str {
        SET.set()
    }

    fn parts(&self) -> &'static [&'static Part] {
        SET.parts()
    }

    fn rules(&self) -> Vec<&'static ifpdf_conform::Rule> {
        RULES
            .iter()
            .filter(|entry| self.0.contains(&entry.landing))
            .map(|entry| &entry.rule)
            .collect()
    }

    fn claims(
        &self,
        doc: &Document,
        limits: &ifpdf_conform::Limits,
    ) -> Result<Vec<ifpdf_conform::Claim>, ifpdf_conform::Error> {
        SET.claims(doc, limits)
    }

    fn identify(
        &self,
        doc: &Document,
        limits: &ifpdf_conform::Limits,
    ) -> Result<ifpdf_conform::Identified, ifpdf_conform::Error> {
        SET.identify(doc, limits)
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[ifpdf_conform::Scope],
        limits: &ifpdf_conform::Limits,
        out: &mut ifpdf_conform::Collector,
    ) -> Result<(), ifpdf_conform::Error> {
        SET.run(doc, part, scopes, limits, out)
    }

    fn maintain(
        &self,
        batch: &mut ifpdf_model::Batch<'_>,
        claim: &ifpdf_conform::Claim,
        edit: ifpdf_conform::Edit,
        date: &ifpdf_conform::Date,
    ) -> Result<(), ifpdf_conform::Error> {
        SET.maintain(batch, claim, edit, date)
    }

    fn drop_claim(
        &self,
        batch: &mut ifpdf_model::Batch<'_>,
        claim: &ifpdf_conform::Claim,
    ) -> Result<(), ifpdf_conform::Error> {
        SET.drop_claim(batch, claim)
    }
}

/// Бомба аннотаций: 300 страниц с одним массивом `/Annots` из 2 000 ссылок на одну
/// аннотацию — массив и аннотация проверяются раз; бюджет кончился — «не проверено».
/// Время — у проверки по правилам П1–П2б-2 ([`EARLIER`]).
#[test]
fn annotation_bomb_is_bounded() {
    let pages = 300u32;
    let annots = pages + 3;
    let kids: String = (0..pages)
        .map(|index| format!("{} 0 R ", index + 3))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>").into_bytes(),
    ];
    for _ in 0..pages {
        objects.push(
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Annots {annots} 0 R >>")
                .into_bytes(),
        );
    }
    objects.push(format!("[{}]", format!("{} 0 R ", annots + 1).repeat(2_000)).into_bytes());
    objects.push(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N {} 0 R >> >>",
            annots + 2
        )
        .into_bytes(),
    );
    objects.push(form());
    let bytes = pdf(&objects, ID);
    let small = report_with(&bytes, 200, u64::MAX);
    assert!(
        is_unchecked(&small, "pdfa2:6.3.1-1"),
        "бюджет 200: {:?}",
        small.unchecked
    );
    // Действия непройденных аннотаций не собраны — правила действий «не проверено».
    for rule in ["pdfa2:6.5.1-1", "pdfa2:6.5.1-2"] {
        assert!(is_unchecked(&small, rule), "бюджет 200, {rule}");
    }
    let start = Instant::now();
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("открытие");
    let options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    let report = ifpdf_conform::check(&doc, &EARLIER, &options).expect("проверка");
    let elapsed = start.elapsed().as_secs_f64();
    println!("бомба аннотаций: {elapsed:.3} с");
    let rules = p1_rules(&A2B);
    let failed: Vec<&str> = report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .map(|finding| finding.rule)
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
    // Правила набора — только П1–П2б-2: ни одного id не из набора.
    assert!(
        report
            .unchecked
            .iter()
            .all(|item| item.rule != ifpdf_conform::RULE_RULE),
        "{:?}",
        report.unchecked
    );
    assert!(elapsed < 2.0);
}

/// Бомба профилей (Flate): 200 разных профилей — общий бюджет распаковки кончается,
/// 6.2.3-1 «не проверено»; 2 000 намерений с одним профилем — заголовок распаковывается
/// раз и бюджета хватает.
#[test]
fn intent_bomb_is_bounded() {
    let plain = icc(b"prtr", b"CMYK", 2);
    let at = plain
        .windows(7)
        .position(|window| window == b"stream\n")
        .expect("stream")
        + 7;
    let flate = stream(
        "/N 4 /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(&plain[at..at + 132]),
    );
    let many: String = (0..200)
        .map(|index| intent("GTS_PDFA1", index + 4, ""))
        .collect();
    let profiles: Vec<Vec<u8>> = (0..200).map(|_| flate.clone()).collect();
    let distinct = intents(&many, &profiles);
    let small = report_with(&distinct, u64::MAX, 2_000);
    assert!(
        is_unchecked(&small, "pdfa2:6.2.3-1"),
        "распаковка 2 000 байт: {:?}",
        small.unchecked
    );
    let same = intents(&intent("GTS_PDFA1", 4, "").repeat(2_000), &[flate]);
    let report = report_with(&same, u64::MAX, 2_000);
    assert!(ours(&same, &A2B).is_empty());
    assert!(
        !is_unchecked(&report, "pdfa2:6.2.3-1"),
        "{:?}",
        report.unchecked
    );
}

/// Битый объект аннотации — правила аннотаций и действий «не проверено», а не тихий
/// пропуск (замечание 1 ревью диффа).
#[test]
fn broken_object_is_unchecked() {
    let bytes = doc(
        "",
        "/Annots [4 0 R]",
        // Ключ без значения: файл открывается, объект 4 не разбирается (`pdf.malformed`).
        &[b"<< /Type /Annot /A >>".to_vec()],
    );
    let report = report_with(&bytes, u64::MAX, u64::MAX);
    for rule in ["pdfa2:6.3.1-1", "pdfa2:6.3.2-2", "pdfa2:6.5.1-1"] {
        assert!(
            is_unchecked(&report, rule),
            "{rule}: {:?}",
            report.unchecked
        );
    }
}

/// Потолок байт (замечание 2 ревью диффа): файл больше потолка — «не проверено» у всех
/// правил обхода тел, в том числе рамок и числа объектов; файл из двух секций xref
/// размером ровно в потолок проверяется (тело читается раз, сколько бы секций ни было).
#[test]
fn bytes_ceiling_covers_every_body_rule() {
    let bytes = update(doc("/X <0A1>", "", &[]), 4, 1, ID);
    let run = |ceiling: u64| {
        let mut options = Options {
            part: Some(&A2B),
            ..Options::default()
        };
        options.limits.ceiling.bytes = ceiling;
        check_bytes(Bytes::from(bytes.clone()), &options).expect("проверка")
    };
    let over = run(bytes.len() as u64 - 1);
    for rule in [
        "pdfa2:6.1.6-1",
        "pdfa2:6.1.13-1",
        "pdfa2:6.1.7.1-1",
        "pdfa2:6.1.7.1-2",
        "pdfa2:6.1.7.1-3",
        "pdfa2:6.1.9-1",
        "pdfa2:6.1.13-7",
    ] {
        assert!(is_unchecked(&over, rule), "{rule}: {:?}", over.unchecked);
    }
    let exact = run(bytes.len() as u64);
    assert!(
        !is_unchecked(&exact, "pdfa2:6.1.6-1"),
        "{:?}",
        exact.unchecked
    );
    assert!(
        exact
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa2:6.1.6-1")
    );
}

/// Лучшее из трёх время проверки по части 2, с.
/// CPU time of the test thread (`cpu_time`), not the wall clock (brief S1-81-P3); each of
/// the three samples repeats the check up to `cpu_time::FLOOR`, so a coarse clock cannot
/// read 0.
fn best_time(bytes: &[u8]) -> f64 {
    (0..3)
        .map(|_| {
            cpu_time::per_run(|| (), |()| ours(bytes, &A2B))
                .0
                .as_secs_f64()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Удвоение входа — время меньше ×3 (квадратичный проход даёт ×4).
fn assert_linear(what: &str, make: impl Fn(u32) -> Vec<u8>, size: u32) {
    let short = best_time(&make(size));
    let long = best_time(&make(size * 2));
    println!("{what}: {size} — {short:.3} с, {} — {long:.3} с", size * 2);
    assert!(
        long < short * 3.0,
        "{what}: время не линейно: {short} → {long}"
    );
}

/// Бомба плоского дерева (С3а ревью диффа): N страниц под одним `/Pages`, `CropBox` у
/// страниц нет — поиск наследуемого бокса идёт к корню на каждой странице. Словарь
/// `/Pages` с `/Kids` из N ссылок при этом не копируется.
#[test]
fn flat_page_tree_scales_linearly() {
    let flat = |pages: u32| {
        let kids: String = (0..pages)
            .map(|index| format!("{} 0 R ", index + 3))
            .collect();
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>").into_bytes(),
        ];
        for _ in 0..pages {
            objects.push(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec());
        }
        pdf(&objects, ID)
    };
    assert_linear("плоское дерево страниц", flat, 10_000);
}

/// The work of the check by part 2 in steps of its budget: the least step ceiling
/// (`ceiling.items`, public `Options`) at which `unchecked` of the report is the same as
/// without a ceiling. Found by doubling, then halving the interval; a check complete at a
/// ceiling stays complete at any larger one (the budget only decides where the work stops).
fn steps(bytes: &[u8]) -> u64 {
    let unlimited = report_with(bytes, u64::MAX, u64::MAX).unchecked;
    let complete = |items: u64| report_with(bytes, items, u64::MAX).unchecked == unlimited;
    let mut high = 1;
    while !complete(high) {
        assert!(high < 1 << 40, "no complete check below 2^40 steps");
        high *= 2;
    }
    let mut low = high / 2;
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if complete(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

/// Бомба слоёв (С3б ревью диффа): N разных конфигураций с одним `/Order` по ссылке на
/// N OCG — сравнение `/OCGs` с `/Order` делается раз на массив, а не раз на конфигурацию.
/// Work is counted in steps of the check budget ([`steps`], brief S1-81-P3, no time): the
/// comparison costs OCGs plus `/Order` members, once per array; once per configuration
/// it would be N times that.
#[test]
fn shared_order_scales_linearly() {
    let shared = |count: u32| {
        let ocgs: String = (0..count)
            .map(|index| format!("{} 0 R ", index + 6))
            .collect();
        let configs: String = (1..count)
            .map(|index| format!("{} 0 R ", 6 + count + index))
            .collect();
        let mut objects = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs 4 0 R /D {} 0 R /Configs 5 0 R >> >>",
                6 + count
            )
            .into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
            format!("[{ocgs}]").into_bytes(),
            format!("[{configs}]").into_bytes(),
        ];
        for index in 0..count {
            objects.push(format!("<< /Type /OCG /Name (g{index}) >>").into_bytes());
        }
        for index in 0..count {
            objects.push(format!("<< /Name (c{index}) /Order 4 0 R >>").into_bytes());
        }
        pdf(&objects, ID)
    };
    assert!(ours(&shared(50), &A2B).is_empty());
    // Linear work is `a·N + b`: the step from 2N to 4N is exactly twice the step from N to
    // 2N. One comparison per configuration adds about 2N² steps and breaks the equality.
    let [one, two, four] = [250, 500, 1_000].map(|count| steps(&shared(count)));
    println!(
        "layer configurations with a shared /Order, 250, 500, 1000: steps {one}, {two}, {four}"
    );
    assert_eq!(four - two, 2 * (two - one), "steps {one}, {two}, {four}");
}
