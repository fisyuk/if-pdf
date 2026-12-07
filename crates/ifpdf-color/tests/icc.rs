//! ICC и пространства, кроме Separation и DeviceN (бриф Р7, Р8; `research/23` §4,
//! замеры Л1–Л4, О6): отношения «два пути к одному ответу» на ресурсах §10.
mod common;

use common::cells::{BASE, Cell, cell, cell_of, gray_curve, options, resources};
use ifpdf_color::{Painted, Profiles, Reading};

const PROCESS: [&str; 4] = ["C", "M", "Y", "K"];

fn run(content: &str) -> Cell {
    run_in(content, false)
}

fn run_in(content: &str, draft: bool) -> Cell {
    run_opts(content, options(Profiles::builtin(), draft, Reading::Gs))
}

/// Клетка по правилу gs вида Ц1 (`gray_curve`, бриф S1-50, посадка 1): кривая K по
/// намерению, связь «первого события», ICCBased с байтами `gray` как DeviceGray.
fn run_gs(content: &str) -> Cell {
    run_opts(
        content,
        gray_curve(options(Profiles::builtin(), false, Reading::Gs)),
    )
}

fn run_opts(content: &str, options: ifpdf_color::Options) -> Cell {
    let cell = cell(&format!("q {content} Q"), &options).expect("клетка без ошибки");
    assert!(
        cell.mismatches.is_empty(),
        "{content}: {:?}",
        cell.mismatches
    );
    cell
}

/// Закраска клетки.
const F: &str = " 0 0 1 1 re f";

fn process(cell: &Cell) -> [u16; 4] {
    PROCESS.map(|plate| cell.plate(plate))
}

const INTENTS: [&str; 4] = [
    "/Perceptual",
    "/RelativeColorimetric",
    "/Saturation",
    "/AbsoluteColorimetric",
];

/// Профиль ICCBased, побайтно равный умолчанию своего пространства, — это умолчание
/// (§4.5): sRGB = `rg`, ISOcoated = `k` (тождество) при всех намерениях; sGrey = `g`
/// (кривая K) при Relative, при прочих — связь серого страницы (замер В1,
/// [`gray_link_is_built_by_first_event`]). Пара sGrey — правило gs вида Ц1
/// (`gray_curve`); по стандарту sGrey — своим профилем (бриф S1-50, посадка 1;
/// `color_standard.rs`, сцена 3).
#[test]
fn default_profiles_are_device_spaces() {
    let values = [0.0, 0.003921569, 0.25, 0.5, 0.75, 0.999, 1.0];
    for intent in INTENTS {
        for (i, &a) in values.iter().enumerate() {
            let b = values[(i + 2) % values.len()];
            let c = values[(i + 5) % values.len()];
            let pairs = [
                (format!("/ISR cs {a} {b} {c} sc"), format!("{a} {b} {c} rg")),
                (
                    format!("/IIC cs {a} {b} {c} {a} sc"),
                    format!("{a} {b} {c} {a} k"),
                ),
                (format!("/ISG cs {a} sc"), format!("{a} g")),
            ];
            let gray = usize::from(intent != "/RelativeColorimetric");
            for (k, (icc, device)) in pairs.into_iter().take(3 - gray).enumerate() {
                let run = if k == 2 { run_gs } else { run };
                let icc = run(&format!("{intent} ri {icc}{F}"));
                let device = run(&format!("{intent} ri {device}{F}"));
                assert_eq!(process(&icc), process(&device), "{intent} {a} {b} {c}");
                assert!(icc.codes().is_empty(), "{:?}", icc.codes());
            }
        }
    }
}

/// Связь серого страницы (замер В1 `measurements.md`, gs 10.08.0, `gsref.txt`): при
/// намерении не Relative её строит первое событие — рисование DeviceGray (кривая K),
/// рисование ICCBased, равного `gray`, или регистрация плашки с запасным серым (связь
/// `gray` → `output`); дальше она общая у DeviceGray, базы Indexed и запасного, у
/// ICCBased и у эквивалента плашки. Ожидания — отношения: рисование после первого
/// события равно тому же рисованию, когда первое событие — оно само. Правило gs вида Ц1
/// (`gray_curve`; бриф S1-50, посадка 1): по стандарту порядка событий нет.
#[test]
fn gray_link_is_built_by_first_event() {
    let process = |content: &str| process(&run_gs(content));
    for intent in ["/Perceptual", "/Saturation", "/AbsoluteColorimetric"] {
        let dev = format!("{intent} ri 0.5625 g{F}");
        let icc = format!("{intent} ri /ISG cs 0.5625 sc{F}");
        let curve = process(&dev);
        let link = process(&icc);
        assert_eq!(curve[..3], [0, 0, 0], "{intent}: кривая — только K");
        assert!(
            link[..3].iter().all(|&v| v > 0),
            "{intent}: связь — 4 краски"
        );
        // Рисование: первое решает за второе.
        assert_eq!(
            process(&format!("{dev} {icc}")),
            curve,
            "{intent}: g, затем ICC"
        );
        assert_eq!(
            process(&format!("{icc} {dev}")),
            link,
            "{intent}: ICC, затем g"
        );
        // База Indexed DeviceGray и запасное DeviceGray (путь C) строят кривую.
        for first in [
            format!("{intent} ri /IG cs 143 sc{F}"),
            format!("{intent} ri /XG cs 0.5 scn{F}"),
        ] {
            assert_eq!(process(&format!("{first} {icc}")), curve, "{first}");
        }
        // Регистрация плашки с запасным DeviceGray при намерении — связь, даже без
        // рисования; после рисования DeviceGray — кривая.
        assert_eq!(
            process(&format!("{intent} ri /EqZ cs {dev}")),
            link,
            "{intent}: cs"
        );
        assert_eq!(
            process(&format!("{dev} /EqZ cs {icc}")),
            curve,
            "{intent}: g, cs"
        );
        // Намерение регистрации — на момент `cs`: другое намерение не строит эту связь.
        let other = if intent == "/Perceptual" {
            "/Saturation"
        } else {
            "/Perceptual"
        };
        assert_eq!(
            process(&format!("{other} ri /EqZ cs {dev}")),
            curve,
            "{intent}: cs при {other}"
        );
    }
    // Relative — кривая у всех, регистрация ничего не строит.
    let dev = "0.5625 g 0 0 1 1 re f";
    let curve = process(dev);
    assert_eq!(process(&format!("/ISG cs 0.5625 sc{F}")), curve);
    assert_eq!(process(&format!("/EqZ cs {dev}")), curve);
}

/// Эквивалент плашки с запасным DeviceGray — по связи серого на момент регистрации
/// (замер В1, `%%SeparationColor`: `0 0 0 32646` после рисования `0.5625 g` при
/// Perceptual, `27749 25496 23711 31089` без него). Правило gs вида Ц1 (`gray_curve`;
/// бриф S1-50, посадка 1).
#[test]
fn gray_equivalent_follows_page_link() {
    use ifpdf_color::Equivalent;
    let options = gray_curve(options(Profiles::builtin(), false, Reading::Gs));
    let run = |content: &str| {
        common::cells::equivalents(&format!("q {content} Q"), &options, &["EqZ"])
            .expect("клетка")
            .1
    };
    assert_eq!(
        run(&format!("/Perceptual ri /EqZ cs 1 scn{F}")),
        [Equivalent::Frac([27749, 25496, 23711, 31089])]
    );
    assert_eq!(
        run(&format!("/Perceptual ri 0.5625 g{F} /EqZ cs 1 scn{F}")),
        [Equivalent::Frac([0, 0, 0, 32646])]
    );
}

/// Кеш цвета (ревью диффа шага 4, п. 1): 130 раз ICCBased RGB со своим профилем и по
/// 300 разных `rg` — без отказа, одна связь файла; память кешей меньше двух связей:
/// связь файла считается один раз (у держателя), связь умолчания sRGB → ISOcoated не
/// считается (Р7), `rg` — одна запись кеша по виду пространства, а не по адресу.
#[test]
fn color_cache_counts_links_once() {
    // sRGB с другой подписью создателя (байты 80–83 заголовка): тот же профиль, не
    // равный `rgb` — связь файла.
    let mut own = common::cells::SRGB.to_vec();
    own[80..84].copy_from_slice(b"PDFE");
    let mut content = String::new();
    let mut k = 0u32;
    for i in 0..130u32 {
        content.push_str(&format!(
            "/X cs {} 0.5 0.25 sc 0 0 1 1 re f\n",
            f64::from(i) / 130.0
        ));
        for _ in 0..300 {
            k += 1;
            let c = |m: u32| f64::from((k * m) % 1000) / 1000.0;
            content.push_str(&format!("{} {} {} rg 0 0 1 1 re f\n", c(7), c(13), c(31)));
        }
    }
    let bytes = common::file(
        content.as_bytes(),
        "<< /ColorSpace << /X [/ICCBased 10 0 R] >> >>",
        &[(10, common::stream("/N 3", &own))].into_iter().collect(),
    );
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let spent = common::cells::spent_of(bytes, &options).expect("без отказа");
    assert_eq!(spent.links, 1);
    let limits = ifpdf_icc::Limits::default();
    let link = ifpdf_icc::Transform::new(
        &ifpdf_icc::Profile::from_bytes(&own, &limits).expect("профиль"),
        ifpdf_icc::Model::Rgb,
        &ifpdf_icc::Profile::from_bytes(common::cells::ISOCOATED, &limits).expect("выход"),
        ifpdf_icc::Model::Cmyk,
        &ifpdf_icc::Options::default(),
        &limits,
    )
    .expect("связь");
    let one = (link.memory() + std::mem::size_of::<ifpdf_icc::Transform>()) as u64;
    assert!(
        spent.memory >= one && spent.memory < 2 * one,
        "память {} при связи {one}",
        spent.memory
    );
}

/// Lab и `/WhitePoint` (бриф S1-50, посадка 2; ISO 32000-2 §8.6.5.4). По правилу gs вида Ц2
/// (вид в наборе) белая не учитывается — D65 и D50 дают одно, заметок и счёта нет. По
/// стандарту белая D50 — прежний путь, а Lab D65 — относительно своей белой (Bradford к
/// D50): клетка расходится с правилом gs на той глубине (8 или 16 бит), где счёт Ц2 > 0;
/// заметки `pdf.gs_reading` больше нет — её место занял счёт.
#[test]
fn lab_white_point_by_standard_and_gs_rule() {
    let gs = |content: &str| {
        let options = options(Profiles::builtin(), false, Reading::Gs);
        run_opts(
            content,
            ifpdf_color::Options {
                color_gs: options.color_gs.with(ifpdf_color::ColorKind::LabWhite),
                ..options
            },
        )
    };
    let mut moved = 0;
    for lab in [
        "0 0 0",
        "100 0 0",
        "50 0 0",
        "50 100 -100",
        "73.5 -20.25 40",
        "20 99 99",
    ] {
        let gs65 = gs(&format!("/L cs {lab} sc{F}"));
        let gs50 = gs(&format!("/L50 cs {lab} sc{F}"));
        assert_eq!(process(&gs65), process(&gs50), "{lab}");
        let std65 = run(&format!("/L cs {lab} sc{F}"));
        let std50 = run(&format!("/L50 cs {lab} sc{F}"));
        assert_eq!(process(&std50), process(&gs50), "{lab}");
        for cell in [&gs65, &gs50, &std65, &std50] {
            assert!(cell.codes().is_empty(), "{lab}: {:?}", cell.codes());
        }
        for cell in [&gs65, &gs50, &std50] {
            assert_eq!(cell.spent.lab_white, [0; 2], "{lab}");
        }
        let (a, b) = (process(&std65), process(&gs65));
        let depths = [a.iter().zip(&b).any(|(x, y)| x >> 8 != y >> 8), a != b];
        assert_eq!(
            depths.map(u64::from),
            std65.spent.lab_white.map(|n| n.min(1)),
            "{lab}: {a:?} против правила gs {b:?}"
        );
        moved += usize::from(a != b);
    }
    assert!(
        moved > 0,
        "Lab D65 по стандарту нигде не отошёл от правила gs"
    );
}

/// Lab: a и b зажимаются по `/Range` (§4.3); диапазон шире кодирования lcms
/// [−128, 127] — зажим в него и `pdf.gs_limit` (вне эталона).
#[test]
fn lab_range_clamps() {
    let narrow = run(&format!("/Lr cs 50 100 -100 sc{F}"));
    let edge = run(&format!("/Lr cs 50 50 -60 sc{F}"));
    assert_eq!(process(&narrow), process(&edge));
    let wide = run(&format!("/Lw cs 50 -150 180 sc{F}"));
    let encoded = run(&format!("/Lw cs 50 -128 127 sc{F}"));
    assert_eq!(process(&wide), process(&encoded));
    assert_eq!(wide.codes(), ["pdf.gs_limit"]);
    assert!(encoded.codes().is_empty(), "{:?}", encoded.codes());
}

/// Lab с перевёрнутым `/Range` (§8.6.5.4 велит min ≤ max) — битый вход, gs молчит: как
/// gs, `pdf.content`. Прямо — зажим по порядку: значение меньше минимума — минимум, иначе
/// максимум (замер ревью диффа части 4: 12 клеток gs из 12 равны Lab с `/Range`
/// кодирования в этих точках); база Indexed — b/255 прямо в кодирование (как gs, без С6).
#[test]
fn lab_reversed_range_as_gs() {
    let spaces = "/Lrev [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [50 -50 60 -60] >>] \
                  /Lfull [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] \
                  /ILrev [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [50 -50 60 -60] \
                  >>] 1 <000000 8033cc>] /ILfull [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] \
                  /Range [-128 127 -128 127] >>] 1 <000000 8033cc>]";
    // a ∈ [50 → −50]: 100 ≥ 50 — −50, 10 < 50 — 50; b ∈ [60 → −60]: −100 — 60, 70 — −60.
    for (given, want) in [("50 100 -100", "50 -50 60"), ("50 10 70", "50 50 -60")] {
        let reversed = run_with(spaces, &format!("/Lrev cs {given} sc{F}"));
        let full = run_with(spaces, &format!("/Lfull cs {want} sc{F}"));
        assert_eq!(process(&reversed), process(&full), "{given}");
        assert_eq!(reversed.codes(), ["pdf.content"], "{given}");
    }
    for index in 0..2 {
        let reversed = run_with(spaces, &format!("/ILrev cs {index} sc{F}"));
        let full = run_with(spaces, &format!("/ILfull cs {index} sc{F}"));
        assert_eq!(process(&reversed), process(&full), "индекс {index}");
        assert_eq!(reversed.codes(), ["pdf.content"], "индекс {index}");
    }
}

/// Клетка на ресурсах §10 и своих пространствах `spaces` (чтение gs).
fn run_with(spaces: &str, content: &str) -> Cell {
    let (resources, mut objects) = resources();
    // Объект 60 — sRGB объекта 20 с `/Range [0.2 0.8 …]` (нижняя граница не 0).
    let twenty = objects[&20].clone();
    let key: &[u8] = b"/Range [0 2 0 2 0 2]";
    let at = twenty
        .windows(key.len())
        .position(|window| window == key)
        .expect("/Range объекта 20");
    let mut sixty = twenty[..at].to_vec();
    sixty.extend_from_slice(b"/Range [0.2 0.8 0.2 0.8 0.2 0.8]");
    sixty.extend_from_slice(&twenty[at + key.len()..]);
    objects.insert(60, sixty);
    let resources = resources.replacen("/ColorSpace << ", &format!("/ColorSpace << {spaces} "), 1);
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let bytes = common::file(format!("q {content} Q").as_bytes(), &resources, &objects);
    let cell = cell_of(bytes, &options).expect("клетка без ошибки");
    assert!(
        cell.mismatches.is_empty(),
        "{content}: {:?}",
        cell.mismatches
    );
    cell
}

/// С6: записи с a, b из {0, 51, 102, 153, 204, 255} при `/Range` умолчания [−100, 100]
/// по стандарту дают те же u, что байты {28, 68, 108, 148, 188, 228} при `/Range`
/// кодирования [−128, 127] (расчёт f32: a = −100 + f32(b/255)·200 — те же ⌊·65535⌋);
/// при `/Range [-50 50 -60 60]` (нижняя граница не −100): a из {0, 51, 204} — байты
/// {78, 98, 158}, b из {0, 34, 238} — {68, 84, 180}. ICCBased sRGB с `/Range [0 2 …]`
/// (объект 20) и `[0.2 0.8 …]` (объект 60) — не по профилю (§8.6.5.5): запись b/255, как
/// у DeviceRGB с теми же байтами.
const INDEXED_RANGES: &str = "/ILs [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] >>] 2 \
     <000000 8033cc ffff99>] /ILt [/Indexed [/Lab << /WhitePoint [0.9642 1 0.8249] /Range \
     [-128 127 -128 127] >>] 2 <001c1c 8044bc ffe494>] /ILn [/Indexed [/Lab << /WhitePoint \
     [0.9642 1 0.8249] /Range [-50 50 -60 60] >>] 2 <000000 803322 ffccee>] /ILnt [/Indexed \
     [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>] 2 <004e44 806254 \
     ff9eb4>] /IIR [/Indexed [/ICCBased 20 0 R] 1 <000000 40ff20>] /IIL [/Indexed [/ICCBased \
     60 0 R] 1 <000000 40ff20>] /IRB [/Indexed /DeviceRGB 1 <000000 40ff20>]";

/// С6, ISO 32000-1 §8.6.6.3: байт записи Indexed — в диапазон компоненты базы Lab (0 —
/// минимум, 255 — максимум), с `pdf.by_standard`. Замер gs Л2: `/Range` базы не
/// действует, b/255 идёт прямо в кодирование Lab. Два пути к одному значению: Lab с
/// `/Range` умолчания и узким `/Range` против Lab с `/Range` кодирования [−128, 127] с
/// пересчитанными байтами. ICCBased с `/Range` не по профилю — битый вход: как gs (b/255),
/// `pdf.content`.
#[test]
fn indexed_entry_scales_to_base_range() {
    for (space, twin) in [("ILs", "ILt"), ("ILn", "ILnt")] {
        for index in 0..3 {
            let scaled = run_with(INDEXED_RANGES, &format!("/{space} cs {index} sc{F}"));
            let full = run_with(INDEXED_RANGES, &format!("/{twin} cs {index} sc{F}"));
            assert_eq!(process(&scaled), process(&full), "{space}, индекс {index}");
            assert_eq!(scaled.codes(), ["pdf.by_standard"], "{space}");
            assert!(full.codes().is_empty(), "{:?}", full.codes());
        }
    }
    // Прежнее чтение gs (b/255 прямо в кодирование) дало бы равенство ILd и ILf.
    let default = run(&format!("/ILd cs 1 sc{F}"));
    let full = run(&format!("/ILf cs 1 sc{F}"));
    assert_ne!(process(&default), process(&full));
    for space in ["IIR", "IIL"] {
        for index in 0..2 {
            let icc = run_with(INDEXED_RANGES, &format!("/{space} cs {index} sc{F}"));
            let rgb = run_with(INDEXED_RANGES, &format!("/IRB cs {index} sc{F}"));
            assert_eq!(process(&icc), process(&rgb), "{space}, индекс {index}");
            assert_eq!(icc.codes(), ["pdf.content"], "{space}, индекс {index}");
        }
    }
}

/// Запасное Lab (Л1): тон → Lab → f32(L/100), f32((a + 128)/255) → путь C через ту же
/// связь Lab, что у пространства Lab (путь K): пластины отличаются не больше чем на
/// шаг квантования.
#[test]
fn lab_alternate_follows_lab_link() {
    let alternate = run(&format!("/XL cs 0.5 scn{F}"));
    let lab = run(&format!("/L50 cs 50 0 0 sc{F}"));
    for (a, b) in process(&alternate).iter().zip(process(&lab)) {
        assert!(
            a.abs_diff(b) <= 4,
            "{:?} против {:?}",
            process(&alternate),
            process(&lab)
        );
    }
    assert!(process(&alternate).iter().all(|&v| v > 0));
}

/// ICCBased с `/Range [0 2 …]` (Р7, толкование (2)): значение больше 1 зажимается в
/// область профиля — как 1 — с `pdf.gs_limit`; в [0, 1] — как DeviceRGB, без записей.
#[test]
fn wide_range_clamps_to_profile() {
    let over = run(&format!("/IRg cs 1.5 0.25 2 sc{F}"));
    let clamped = run(&format!("1 0.25 1 rg{F}"));
    assert_eq!(process(&over), process(&clamped));
    assert_eq!(over.codes(), ["pdf.gs_limit"]);
    let inside = run(&format!("/IRg cs 0.5 0.25 1 sc{F}"));
    assert_eq!(
        process(&inside),
        process(&run(&format!("0.5 0.25 1 rg{F}")))
    );
    assert!(inside.codes().is_empty(), "{:?}", inside.codes());
}

/// Намерение (§4.1, О6): DeviceRGB 0,2 0,5 0,8 — Relative и Perceptual по замеру;
/// `/RI` в ExtGState = `ri`.
#[test]
fn intent_reaches_the_link() {
    let relative = run(&format!("0.2 0.5 0.8 rg{F}"));
    assert_eq!(process(&relative)[..3], [51374, 28176, 216]);
    let perceptual = run(&format!("/Perceptual ri 0.2 0.5 0.8 rg{F}"));
    assert_eq!(process(&perceptual)[..3], [50318, 27704, 358]);
    let extgstate = run(&format!("/RP gs 0.2 0.5 0.8 rg{F}"));
    assert_eq!(process(&extgstate), process(&perceptual));
}

/// Ключ кеша результата (Р7, Д9, О6): намерение и OPM берутся на момент закраски —
/// вторая закраска тем же цветом после смены даёт новое значение. Серое зависит от
/// намерения только по правилу gs вида Ц1 (`gray_curve`; бриф S1-50, посадка 1).
#[test]
fn result_cache_keys_intent_and_mode() {
    let cell = run_gs(&format!("0.5625 g{F} /Perceptual ri{F}"));
    assert_eq!([cell.value(0, "K"), cell.value(1, "K")], [28672, 28572]);
    let cell = run_gs(&format!(
        "/Perceptual ri 0.5625 g{F} /RelativeColorimetric ri{F}"
    ));
    assert_eq!([cell.value(0, "K"), cell.value(1, "K")], [28572, 28672]);
    let cell = run(&format!("0.2 0.5 0.8 rg{F} /RP gs{F}"));
    assert_eq!(cell.value(1, "C"), 50318);
    // Основа, `/OP0` 0 0 0 0 k — выбивает; затем `/OP1` тем же цветом — ничего.
    let cell = run(&format!("{BASE}/OP0 gs 0 0 0 0 k{F} /OP1 gs{F}"));
    assert_eq!(cell.painted, [Painted::Ink, Painted::Ink, Painted::Nothing]);
    let cell = run(&format!("{BASE}/OP1 gs 0 0 0 0 k{F} /OP0 gs{F}"));
    assert_eq!(cell.painted, [Painted::Ink, Painted::Nothing, Painted::Ink]);
    assert_eq!(process(&cell), [0; 4]);
    assert_eq!(cell.plate("SpotA"), 65535);
}

/// gs complaints (Р11). `/N` not matching the profile stays a refusal with its kind in
/// `repairs` (S1-50 int. 3); the draft takes Device by `/N`. A profile the engine does not
/// process (garbage bytes, a profile stream that does not decode) gives way to `/Alternate`,
/// else Device by `/N`, in both modes: painted as that space directly, one `pdf.content`
/// note (S1-50 C7; ISO 32000-2 §8.6.5.5, Table 65).
#[test]
fn broken_profiles() {
    let case = "/INw cs 0.25 0.5 0.75 sc";
    let refused = run(&format!("{case}{F}"));
    assert_eq!(refused.painted, [Painted::Refused]);
    assert_eq!(refused.codes(), ["pdf.gs_repair"]);
    let draft = run_in(&format!("{case}{F}"), true);
    let device = run(&format!("0.25 0.5 0.75 rg{F}"));
    assert_eq!(draft.painted, [Painted::Ink]);
    assert_eq!(process(&draft), process(&device));
    assert!(draft.codes().is_empty(), "{:?}", draft.codes());
    for (case, alternate) in [
        ("/IZf cs 0.25 0.5 0.75 sc", "0.25 0.5 0.75 rg"),
        ("/IBA cs 0.25 0.5 0.75 0 sc", "0.25 0.5 0.75 0 k"),
    ] {
        let direct = run(&format!("{alternate}{F}"));
        for draft in [false, true] {
            let cell = run_in(&format!("{case}{F}"), draft);
            assert_eq!(cell.painted, [Painted::Ink], "{case} {draft}");
            assert_eq!(process(&cell), process(&direct), "{case} {draft}");
            assert_eq!(cell.codes(), ["pdf.content"], "{case} {draft}");
        }
    }
}

/// CalGray — построенный профиль и lcms в четыре краски, не кривая K (§4.6, G07);
/// CalRGB с параметрами sRGB близок к sRGB (R09 против R04 — до 2 единиц 8 бит).
#[test]
fn cal_spaces_use_built_profiles() {
    let gray = run(&format!("/CG cs 0.5 sc{F}"));
    assert!(
        process(&gray).iter().all(|&v| v > 0),
        "{:?}",
        process(&gray)
    );
    let cal = run(&format!("/CR cs 0.5 0.5 0.5 sc{F}"));
    let srgb = run(&format!("0.5 0.5 0.5 rg{F}"));
    for (a, b) in process(&cal).iter().zip(process(&srgb)) {
        assert!(
            (a >> 8).abs_diff(b >> 8) <= 2,
            "{:?} против {:?}",
            process(&cal),
            process(&srgb)
        );
    }
}

/// Ревью безопасности шага 5: копия потока профиля без цепочки фильтров (`/Filter` нет,
/// `null`, `[]`, `null` по ссылке) идёт в счёт `decoded`. Два разных профиля по 360 байт
/// (sGrey-v4 и он же с другим байтом строки `desc`): при остатке 800 оба рисуют, при
/// 500 второй — `Limit decoded`.
#[test]
fn raw_profile_streams_are_charged() {
    let mut other = common::cells::GREY.to_vec();
    other[224] ^= 1;
    for filter in ["", "/Filter null", "/Filter []", "/Filter 30 0 R"] {
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(
            10,
            common::stream(&format!("/N 1 {filter}"), common::cells::GREY),
        );
        objects.insert(11, common::stream(&format!("/N 1 {filter}"), &other));
        objects.insert(30, b"null".to_vec());
        let bytes = common::file(
            b"/A cs 0.5 sc 0 0 1 1 re f /B cs 0.5 sc 0 0 1 1 re f",
            "<</ColorSpace <</A [/ICCBased 10 0 R] /B [/ICCBased 11 0 R]>>>>",
            &objects,
        );
        let mut o = options(Profiles::builtin(), false, Reading::Gs);
        o.limits.decoded = 800;
        assert!(
            common::cells::cell_of(bytes.clone(), &o).is_ok(),
            "«{filter}»: остаток 800"
        );
        o.limits.decoded = 500;
        match common::cells::cell_of(bytes, &o) {
            Err(ifpdf_color::Error::Limit { what, .. }) => {
                assert_eq!(what, "decoded", "«{filter}»")
            }
            other => panic!("«{filter}»: остаток 500 — {:?}", other.err()),
        }
    }
}

/// D:209 (S1-50 C7, coordinator ruling 2026-12-06; ISO 32000-2 §8.6.5.5, Table 65): the
/// census asks [`ifpdf_color::Converter::icc_alternate_plates`], the check of the painting,
/// for an ICCBased `/N 1` with `/Alternate [/Separation /SpotQ …]`. Not processed by a
/// valid-input reason (major version 5.0): SpotQ registered under both readings; garbage
/// (invalid input): under `Reading::Standard` only (gs 10.08 `tiffsep` writes no SpotQ
/// plate, `measurements.md` step 3); a processed profile (sGrey-v4): none.
#[test]
fn icc_alternate_registers_plates_by_reading() {
    use ifpdf_content::Interpreter;
    let spot = "[/Separation /SpotQ /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 1 0 0] /N 1 >>]";
    let mut v5 = common::cells::GREY.to_vec();
    v5[8] = 5;
    v5[9] = 0;
    let spots = |profile: &[u8], reading: Reading| {
        let mut objects = std::collections::BTreeMap::new();
        objects.insert(
            10,
            common::stream(&format!("/N 1 /Alternate {spot}"), profile),
        );
        let doc = common::open(common::file(
            b"/Q cs 1 scn 0 0 1 1 re f",
            "<< /ColorSpace << /Q [/ICCBased 10 0 R] >> >>",
            &objects,
        ));
        let page = doc.page(1).unwrap().unwrap();
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let options = options(Profiles::builtin(), false, reading);
        let planes = ifpdf_color::Planes::default();
        let mut converter = ifpdf_color::Converter::new(&doc, &planes, &options).unwrap();
        let mut asked = 0;
        let mut icc = |space: &ifpdf_content::ColorSpace| {
            asked += 1;
            converter.icc_alternate_plates(space).unwrap()
        };
        let outcome = interpreter.inks_measured_icc(&page, &mut icc).0.unwrap();
        let without = interpreter.inks(&page).unwrap();
        assert!(without.inks.spots.is_empty(), "without the check: no plate");
        // Asked at the registration and, if it registers, at the capacity scan.
        let registers = !outcome.inks.spots.is_empty();
        assert_eq!(asked, 1 + usize::from(registers), "asked once per question");
        outcome.inks.spots
    };
    let q = vec![ifpdf_model::Name::new(&b"SpotQ"[..])];
    let garbage = b"not an ICC profile".as_slice();
    for reading in [Reading::Gs, Reading::Standard] {
        assert_eq!(spots(&v5, reading), q, "5.0, {reading:?}");
        assert!(
            spots(common::cells::GREY, reading).is_empty(),
            "sGrey-v4, {reading:?}"
        );
    }
    assert_eq!(spots(garbage, Reading::Standard), q, "garbage, standard");
    assert!(spots(garbage, Reading::Gs).is_empty(), "garbage, gs");
}
