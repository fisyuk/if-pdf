//! S1-44, решения координатора о поиске ресурсов, п. 2 (в): событие [`Sink::lookup`]
//! шлётся из каждого пути, где интерпретатор ищет имя в ресурсах, и удачного, и
//! отказного (`cs`/`CS`, `scn`/`SCN`, `sh`, `Do`, `gs`, `Tf`, `BDC /OC`, `BI`), и не
//! шлётся там, где имя в ресурсах не ищется (имена семейств, база `[/I …]` у `BI`, `BDC`
//! без `/OC`, `DP`). Во всех файлах «не ищется» ресурс с тем же именем в ресурсах есть.
//! `/DefaultRGB`, `/DefaultGray`, `/DefaultCMYK` — свой тест (четвёртое ревью правок
//! посадки 1a, С2): событие при каждой подмене, кадр словаря и при промахе.
mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Lookup, Operator, Options, Sink};
use ifpdf_model::Category;

/// Событие поиска: категория, имя, у находки — держатель значения и держатель словаря
/// ресурсов, номер кадра находки.
type Seen = (Category, String, Option<(u32, Option<u32>)>, usize);

#[derive(Default)]
struct Lookups {
    seen: Vec<Seen>,
    /// События `/Default*` пространств.
    defaults: Vec<Seen>,
    operators: usize,
}

impl Sink for Lookups {
    fn operator(&mut self, _: &Operator<'_>) -> Flow {
        self.operators += 1;
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        let list = match lookup.name.starts_with(b"Default") {
            true => &mut self.defaults,
            false => &mut self.seen,
        };
        list.push((
            lookup.category,
            String::from_utf8_lossy(lookup.name).into_owned(),
            lookup.found.map(|(value, resources)| {
                (value.holder().num, resources.holder().map(|id| id.num))
            }),
            lookup.frame,
        ));
    }
}

fn lookups(bytes: &[u8]) -> Lookups {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Lookups::default();
    interpreter
        .run(&page, &mut sink)
        .expect("прогон без отказа");
    assert!(sink.operators > 0, "операторы исполнены");
    sink
}

const SHADING: &str = "<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 10 0] \
                       /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>";

/// Ресурсы страницы со всеми именами тестов: `/CX` (объект 20), `/P0` (21), `/S0` (22),
/// `/Im` (23), `/F1` (24), `/G0` (прямой словарь у страницы), `/oc` (25). В конце
/// содержимого — `0 g`: прогон дошёл до конца потока.
fn page(content: &str) -> Vec<u8> {
    Page::new(
        format!("{content}\n0 g").as_bytes(),
        b"<</ColorSpace <</CX 20 0 R /DeviceCMYK 20 0 R /DeviceGray 20 0 R /DeviceRGB 20 0 R \
          /Pattern 20 0 R /G 20 0 R /RGB 20 0 R /CMYK 20 0 R /I 20 0 R /Indexed 20 0 R>> \
          /Pattern <</P0 21 0 R>> /Shading <</S0 22 0 R>> /XObject <</Im 23 0 R /E 26 0 R>> \
          /Font <</F1 24 0 R>> /ExtGState <</G0 <</OP true>>>> /Properties <</oc 25 0 R>>>>",
    )
    .obj(20, &sep("X", "0 0 0 1"))
    .obj(
        21,
        format!("<</PatternType 2 /Shading {SHADING}>>").as_bytes(),
    )
    .obj(22, SHADING.as_bytes())
    .obj(
        23,
        &stream(
            b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
              /BitsPerComponent 8",
            b"\x00",
        ),
    )
    .obj(24, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
    .obj(25, b"<</Type /OCG /Name (L)>>")
    .obj(
        26,
        &form(
            b"/CX cs 1 sc /CY cs 0 0 1 1 re f",
            Some(b"<</ColorSpace <</CY 20 0 R>>>>"),
            b"",
        ),
    )
    .bytes()
}

fn found(category: Category, name: &str, holder: u32) -> Seen {
    (category, name.into(), Some((holder, Some(3))), 0)
}

fn missing(category: Category, name: &str) -> Seen {
    (category, name.into(), None, 0)
}

/// Событие есть: на каждом операторе поиска — одно событие с находкой (держатель значения
/// и словаря ресурсов страницы, кадр 0), а с именем, которого нет нигде, — одно событие
/// «не найдено» (отказной путь оператора). У формы со своими ресурсами: своё имя —
/// кадр 1, имя страницы — кадр 0.
#[test]
fn lookup_event_on_every_search_and_miss() {
    use Category::*;
    let cases: [(&str, &str, Category, &str, u32); 10] = [
        ("/CX cs", "/NO cs", ColorSpace, "CX", 20),
        ("/CX CS", "/NO CS", ColorSpace, "CX", 20),
        (
            "/Pattern cs /P0 scn",
            "/Pattern cs /NO scn",
            Pattern,
            "P0",
            21,
        ),
        (
            "/Pattern CS /P0 SCN",
            "/Pattern CS /NO SCN",
            Pattern,
            "P0",
            21,
        ),
        ("/S0 sh", "/NO sh", Shading, "S0", 22),
        ("/Im Do", "/NO Do", XObject, "Im", 23),
        ("/G0 gs", "/NO gs", ExtGState, "G0", 3),
        ("BT /F1 12 Tf ET", "BT /NO 12 Tf ET", Font, "F1", 24),
        ("/OC /oc BDC EMC", "/OC /NO BDC EMC", Properties, "oc", 25),
        (
            "BI /CS /CX /W 1 /H 1 /BPC 8 ID \x00 EI",
            "BI /CS /NO /W 1 /H 1 /BPC 8 ID \x00 EI",
            ColorSpace,
            "CX",
            20,
        ),
    ];
    for (hit, miss, category, name, holder) in cases {
        assert_eq!(
            lookups(&page(hit)).seen,
            vec![found(category, name, holder)],
            "{hit}"
        );
        assert_eq!(
            lookups(&page(miss)).seen,
            vec![missing(category, "NO")],
            "{miss}"
        );
    }
    assert_eq!(
        lookups(&page("/E Do")).seen,
        vec![
            found(XObject, "E", 26),
            (ColorSpace, "CX".into(), Some((20, Some(3))), 0),
            (ColorSpace, "CY".into(), Some((20, Some(26))), 1),
        ],
        "форма: имя страницы и своё"
    );
}

/// События нет: имена семейств у `cs`/`CS` и у `BI` (табл. 93) — при ресурсах
/// `/ColorSpace` с теми же именами.
#[test]
fn no_lookup_event_for_family_names() {
    for content in [
        "/DeviceGray cs",
        "/DeviceRGB CS",
        "/DeviceCMYK cs",
        "/Pattern cs",
        "/Pattern CS",
        "BI /CS /G /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS /RGB /W 1 /H 1 /BPC 8 ID \x00\x00\x00 EI",
        "BI /CS /CMYK /W 1 /H 1 /BPC 8 ID \x00\x00\x00\x00 EI",
        "BI /CS /DeviceGray /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS /I /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS /Indexed /W 1 /H 1 /BPC 8 ID \x00 EI",
    ] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// События нет: база массива `[/I база …]` у `BI` в ресурсах не ищется.
#[test]
fn no_lookup_event_for_inline_indexed_base() {
    for content in [
        "BI /CS [/I /CX 0 <00>] /W 1 /H 1 /BPC 8 ID \x00 EI",
        "BI /CS [/Indexed /CX 0 <00>] /W 1 /H 1 /BPC 8 ID \x00 EI",
    ] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// События нет: `BDC` с тегом не `/OC` — имя свойств в ресурсах не ищется.
#[test]
fn no_lookup_event_for_bdc_without_oc() {
    for content in ["/Span /oc BDC EMC", "/Artifact /oc BDC EMC"] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// События нет: `DP` — ни с каким тегом, `/OC` тоже.
#[test]
fn no_lookup_event_for_dp() {
    for content in ["/Span /oc DP", "/OC /oc DP"] {
        assert_eq!(lookups(&page(content)).seen, vec![], "{content}");
    }
}

/// `/DefaultRGB` (объект 27 у страницы и у формы 28), `/DefaultGray` нет нигде
/// (четвёртое ревью правок посадки 1a, С2): событие — при каждой подмене, и из кеша
/// разбора: ещё один `rg` — ещё одно событие `/DefaultRGB` с находкой; кадр — кадр словаря:
/// у формы — 1, и при промахе `/DefaultGray` у закраски серым (итог от вызывающих не
/// зависит).
#[test]
fn lookup_event_on_every_default_space_use() {
    let file = |content: &str| {
        Page::new(
            format!("{content}\n0 g 0 0 1 1 re f").as_bytes(),
            b"<</ColorSpace <</DefaultRGB 27 0 R>> /XObject <</E 28 0 R>>>>",
        )
        .obj(27, b"[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]")
        .obj(
            28,
            &form(
                b"1 0 0 rg 0 0 1 1 re f 0 g 0 0 1 1 re f",
                Some(b"<</ColorSpace <</DefaultRGB 27 0 R>>>>"),
                b"",
            ),
        )
        .bytes()
    };
    let rgb = |seen: &[Seen], frame: usize, holder: u32| {
        seen.iter()
            .filter(|(category, name, found, at)| {
                *category == Category::ColorSpace
                    && name == "DefaultRGB"
                    && *found == Some((27, Some(holder)))
                    && *at == frame
            })
            .count()
    };
    let mut before = None;
    for n in 1..=4 {
        let seen = lookups(&file(&"1 0 0 rg ".repeat(n))).defaults;
        assert!(
            seen.iter().all(|(_, name, found, at)| *at == 0
                && (name != "DefaultRGB" || *found == Some((27, Some(3))))),
            "{seen:?}"
        );
        let count = rgb(&seen, 0, 3);
        if let Some(before) = before {
            assert_eq!(count, before + 1, "{n} rg: {seen:?}");
        }
        before = Some(count);
    }
    let seen = lookups(&file("/E Do")).defaults;
    assert!(rgb(&seen, 1, 28) >= 2, "вход в форму и rg: {seen:?}");
    let gray = |frame: usize| {
        seen.iter()
            .any(|seen| *seen == (Category::ColorSpace, "DefaultGray".into(), None, frame))
    };
    assert!(
        gray(1) && gray(0),
        "промах /DefaultGray — кадр словаря: {seen:?}"
    );
}

/// События прогона страницы 1 файла `bytes`; `gs` — режим gs.
fn lookups_mode(bytes: &[u8], gs: bool) -> Lookups {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("интерпретатор")
        .value;
    interpreter.set_gs_mode(gs);
    let page = doc.page(1).expect("страница 1").expect("страница читается");
    let mut sink = Lookups::default();
    interpreter
        .run(&page, &mut sink)
        .expect("прогон без отказа");
    sink
}

/// `/DefaultGray` и `/DefaultCMYK` (S1-49, посадка 2; решения координатора по ревью диффа
/// посадки 2, п. 6) — тем же путём, что `/DefaultRGB` (четвёртое ревью правок посадки 1a
/// S1-44, С2): событие при входе в поток — у всех трёх ключей, и при промахе, кадр
/// словаря; при каждой подмене — и из кеша разбора (ещё один `g` или `k` — ещё одно
/// событие с находкой). Цепочка gs берёт разобранное из кеша без события (решения
/// координатора S1-44 о проверке правок четвёртого ревью, п. 3): у формы со своими
/// `/Resources` без `/Default*` вне режима gs значение страницы сообщается только при
/// входе в страницу; в режиме gs подмена значением страницы шлёт событие по её словарю.
#[test]
fn lookup_event_on_every_default_gray_cmyk_use() {
    let keys = ["DefaultGray", "DefaultRGB", "DefaultCMYK"];
    let cases = [
        (
            "DefaultGray",
            "[/CalGray <</WhitePoint [0.9505 1 1.089] /Gamma 2.2>>]",
            "0.5 g",
        ),
        (
            "DefaultCMYK",
            "[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK 29 0 R]",
            "0 0 0 1 k",
        ),
    ];
    for (key, value, op) in cases {
        let file = |content: &str, own: &str| {
            Page::new(
                format!("{content}\n0 0 1 1 re f").as_bytes(),
                format!("<</ColorSpace <</{key} 27 0 R>> /XObject <</E 28 0 R>>>>").as_bytes(),
            )
            .obj(27, value.as_bytes())
            .obj(
                28,
                &form(
                    format!("{op} 0 0 1 1 re f").as_bytes(),
                    Some(own.as_bytes()),
                    b"",
                ),
            )
            .obj(
                29,
                &stream(
                    b"/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{}",
                ),
            )
            .bytes()
        };
        // События ключа `name` в кадре `frame`: с находкой у держателя `holder` или промах.
        let count = |seen: &[Seen], name: &str, frame: usize, holder: Option<u32>| {
            seen.iter()
                .filter(|(category, n, found, at)| {
                    *category == Category::ColorSpace
                        && n == name
                        && *found == holder.map(|holder| (27, Some(holder)))
                        && *at == frame
                })
                .count()
        };
        for n in 0..=3 {
            let seen = lookups_mode(&file(&format!("{op} ").repeat(n), "<<>>"), false).defaults;
            assert!(seen.iter().all(|(.., at)| *at == 0), "{key} {n}: {seen:?}");
            assert_eq!(
                count(&seen, key, 0, Some(3)),
                n + 1,
                "{key}: вход и {n} подмен: {seen:?}"
            );
            for other in keys.iter().filter(|&&other| other != key) {
                assert_eq!(count(&seen, other, 0, None), 1, "{key}: вход, {other}");
            }
        }
        let own = format!("<</ColorSpace <</{key} 27 0 R>>>>");
        let seen = lookups_mode(&file("/E Do", &own), false).defaults;
        assert_eq!(
            count(&seen, key, 1, Some(28)),
            2,
            "{key}: вход в форму и подмена: {seen:?}"
        );
        for other in keys.iter().filter(|&&other| other != key) {
            assert_eq!(
                count(&seen, other, 1, None),
                1,
                "{key}: вход в форму, промах {other}: {seen:?}"
            );
        }
        for (gs, page) in [(false, 1), (true, 2)] {
            let seen = lookups_mode(&file("/E Do", "<<>>"), gs).defaults;
            assert_eq!(
                count(&seen, key, 1, None),
                2,
                "{key}, gs {gs}: вход в форму и выбор — промах в её словаре: {seen:?}"
            );
            assert_eq!(
                count(&seen, key, 0, Some(3)),
                page,
                "{key}, gs {gs}: значение страницы: {seen:?}"
            );
        }
    }
}
