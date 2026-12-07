//! Случаи веток Р11 (S1-28; `research/26` §22.1 п. 15, §22.2 п. 6): замеры Ос-р1, Ф-р1,
//! Ф-р2, Л-р1…Л-р4 и пробы правила типа 1 (`docs/tasks/S1-28/measurements.md`). Входы
//! зафиксированы этим файлом до первой сверки с gs.

use crate::cases::{Case, Expect, sh_page, t2, t3};
use crate::common::{Pdf, stream};
use crate::families::{Rng, n};
use crate::mesh_families::{CONST2, ps2};
use crate::meshes::{Mesh, Record, rect_points, triangles};

const R11: &str = "R9 approximate";
const CMYK: &str = "/DeviceCMYK";

/// Ветка Р11, вид `NotReady`: обычный режим — `NotReady`, «черновик» с gs не сверяется
/// (бриф S1-28 Р2; Ос3 в «черновике» ≠ gs на 3 заданиях из 160, `measurements.md` §3).
fn branch(name: &str, pdf: Vec<u8>, dpis: &[u32]) -> Case {
    Case {
        name: format!("р11-{name}"),
        pdf,
        dpis: dpis.to_vec(),
        expect: Expect::NotReady(R11),
        warning: None,
        built: None,
        sixteen: None,
        draft: false,
    }
}

/// Готовый вид: «совпал» побайтно.
fn exact(name: &str, pdf: Vec<u8>, dpis: &[u32]) -> Case {
    Case {
        name: format!("р11-{name}"),
        pdf,
        dpis: dpis.to_vec(),
        expect: Expect::Match,
        warning: None,
        built: None,
        sixteen: None,
        draft: false,
    }
}

/// Табличная функция CMYK: отсчёты C по узлам (первый вход быстрее), M = Y = K = 0.
fn table_c(size: &[u32], c: &[u8], extra: &str) -> Vec<u8> {
    let domain = vec!["0 1"; size.len()].join(" ");
    let size: Vec<String> = size.iter().map(u32::to_string).collect();
    let data: Vec<u8> = c.iter().flat_map(|&v| [v, 0, 0, 0]).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1] /Size [{}] \
             /BitsPerSample 8{extra}",
            size.join(" ")
        ),
        &data,
    )
}

/// Ос-р1 (§22.1 п. 15): `Order 3`, `Decode` шире `Range` — зажим узлов до интерполяции
/// (п. 10) или после (§21.7 п. 1).
fn os_r1() -> Case {
    let f = table_c(
        &[5],
        &[0, 128, 255, 128, 0],
        " /Order 3 /Decode [-0.5 1.5 0 1 0 1 0 1]",
    );
    let shading = t2("/DeviceCMYK", "0 0 200 0", "false false", "6 0 R", "");
    branch(
        "ос-р1",
        sh_page("0 0 200 10", "", &shading, vec![f], ""),
        &[72, 300],
    )
}

/// Тип 1 Ф-р1, Ф-р2: `Domain [0 1 0 1]`, `Matrix [200 0 0 200 0 0]`, `/SM 0.2`;
/// табличная `Size [21 2]` (обе строки одинаковы) или PostScript.
fn type1(function: Vec<u8>) -> Vec<u8> {
    type1_page(function, true)
}

/// Страница типа 1; без `sh` — страница без шейдинга (M у gs, Р12).
fn type1_page(function: Vec<u8>, sh: bool) -> Vec<u8> {
    let shading = "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
                   /Matrix [200 0 0 200 0 0] /Function 6 0 R >>";
    let mut pdf = Pdf::new("0 0 200 200", if sh { "/G0 gs /Sh0 sh" } else { "/G0 gs" });
    pdf.resources = "/Shading << /Sh0 5 0 R >> /ExtGState << /G0 << /SM 0.2 >> >>".into();
    pdf.objects.push(shading.as_bytes().to_vec());
    pdf.objects.push(function);
    pdf.bytes()
}

/// Вид Ф1 (S1-28, Р3): тип 1 классом «плавный цвет» (Р12 S1-19), двойник — постоянная
/// функция типа 4.
fn smooth1(name: &str, function: Vec<u8>, dpis: &[u32]) -> Case {
    Case {
        name: format!("р11-{name}"),
        pdf: type1(function.clone()),
        dpis: dpis.to_vec(),
        expect: Expect::Smooth {
            twin: type1(ps2(CONST2)),
            blank: type1_page(function, false),
        },
        warning: None,
        built: None,
        sixteen: None,
        draft: false,
    }
}

fn f_rows() -> Vec<Case> {
    let up: Vec<u8> = (0..21).map(|i| 12 * i).collect();
    let down: Vec<u8> = (0..21).map(|i| 240 - 12 * i).collect();
    let with = |row: &[u8], at: usize, v: u8| {
        let mut r = row.to_vec();
        r[at] = v;
        [r.clone(), r].concat()
    };
    let mut out = vec![
        smooth1(
            "ф-р1",
            table_c(&[21, 2], &with(&up, 5, 140), ""),
            &[72, 300],
        ),
        smooth1(
            "ф-р2",
            table_c(&[21, 2], &with(&down, 5, 40), ""),
            &[72, 300],
        ),
    ];
    // Видимые варианты: у типа 1 немонотонность по x делит вдоль y (кривая 0 патча идёт по
    // x, маска не переставляется), поэтому выброс C по x делением не виден. Виден он через
    // M, плавно растущую по y (255·(y/2 + y²/2)): с делением вдоль y M точнее прямой.
    let m_curve = |j: usize| {
        let y = j as f64 / 20.0;
        (255.0 * (0.5 * y + 0.5 * y * y)).round() as u8
    };
    let cm = |row: &[u8]| -> Vec<u8> {
        let data: Vec<u8> = (0..21)
            .flat_map(|j| (0..21).flat_map(move |i| [row[i], m_curve(j), 0, 0]))
            .collect();
        stream(
            "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Size [21 21] \
             /BitsPerSample 8",
            &data,
        )
    };
    let one = |row: &[u8], at: usize, v: u8| {
        let mut r = row.to_vec();
        r[at] = v;
        r
    };
    for (name, row) in [
        ("ф-р1м", one(&up, 5, 140)),
        ("ф-р1м-без", up.clone()),
        ("ф-р2м", one(&down, 5, 40)),
        ("ф-р2м-без", down.clone()),
    ] {
        out.push(smooth1(name, cm(&row), &[72, 300]));
    }
    // Проба: PostScript с ямой при x ∈ (0,2; 0,3) — всегда немонотонна по x (§6.8).
    let ps = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop dup 0.2 gt 1 index 0.3 lt and { pop 0.1 } { 1 exch sub 0.94118 mul } ifelse \
          0 0 0 }",
    );
    out.push(exact("ф-ps-яма", type1(ps), &[72]));
    out
}

const LAB: &str = "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]";

fn lab_f(c0: &str, c1: &str) -> String {
    format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
}

/// Л-р1…Л-р3 (§22.2 п. 6).
fn lab() -> Vec<Case> {
    let ff = "false false";
    let axis = |space: &str, f: &str, env: &str, ext: &str, media: &str| {
        sh_page(
            media,
            env,
            &t2(space, "0 0 200 0", ff, f, ""),
            Vec::new(),
            ext,
        )
    };
    let mb = "0 0 200 200";
    let sm = " /ExtGState << /S1 << /SM 0.2 >> >>";
    let f132 = lab_f("90 -60 40", "30 60 -40");
    let same_sign = lab_f("90 10 20", "30 60 70");
    let wide = "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-200 200 -200 200] >>]";
    // Ветка Р11 (а) снята (S1-28 Р4): Л-р1, Л-р2 — побайтно с gs; Л-р3 (`Range` шире
    // ±128) — по стандарту: свой = gs двойника, где функция ограничена `/Range`.
    let r3 = |range: &str| {
        let f = format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [50 -150 0] /C1 [50 150 0] /N 1{range} >>"
        );
        axis(wide, &f, "", "", "0 0 200 10")
    };
    vec![
        exact("л-132", axis(LAB, &f132, "", "", mb), &[72]),
        exact("л-150", axis(LAB, &f132, "/S1 gs", sm, mb), &[72]),
        exact("л-р2", axis(LAB, &same_sign, "", "", mb), &[72, 300]),
        Case {
            expect: Expect::Standard {
                equivalent: r3(" /Range [0 100 -128 127 -128 127]"),
                window: crate::cases::WHOLE,
            },
            warning: Some("pdf.gs_limit"),
            ..exact("л-р3", r3(""), &[72, 300])
        },
    ]
}

/// A7 S1-28 (Р4, `icc.rs::lab_input`): сплошная заливка Lab — 308 троек × 2 `Range`
/// (616 клеток 4 × 4 pt). У половины троек a или b таковы, что сумма a + 128 во float и в
/// double дают разный 16-битный вход связи (`research/26` §22.2 п. 2 против `research/23`
/// §4.3); у случайных значений это редкость (6 на 10 000).
fn lab_solid() -> Case {
    let differs = |v: f64| {
        let a = v as f32;
        let float = (f64::from(a + 128.0) / 255.0 * 65535.0).floor();
        let double = ((f64::from(a) + 128.0) / 255.0 * 65535.0).floor();
        float != double
    };
    let value = |rng: &mut Rng| {
        let u = (rng.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((u * 200.0 - 100.0) * 10_000.0).round() / 10_000.0
    };
    let text = |v: f64| {
        let s = format!("{v:.4}");
        let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        if s == "-0" { "0".to_string() } else { s }
    };
    let mut rng = Rng(0x5128_0021);
    let (mut sensitive, mut plain) = (Vec::new(), Vec::new());
    while sensitive.len() < 154 || plain.len() < 154 {
        let l = rng.range(0.0, 100.0);
        let (a, b) = (value(&mut rng), value(&mut rng));
        let list = if differs(a) || differs(b) {
            &mut sensitive
        } else {
            &mut plain
        };
        if list.len() < 154 {
            list.push((l, a, b));
        }
    }
    let mut content = String::new();
    let mut k = 0usize;
    for space in ["/L0", "/L1"] {
        for (l, a, b) in sensitive.iter().chain(&plain) {
            let (x, y) = ((k % 25) * 4, (k / 25) * 4);
            content.push_str(&format!(
                "{space} cs {} {} {} sc {x} {y} 4 4 re f\n",
                n(*l),
                text(*a),
                text(*b)
            ));
            k += 1;
        }
    }
    let mut pdf = Pdf::new("0 0 100 100", &content);
    pdf.resources = "/ColorSpace << /L0 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 \
                     -100 100] >>] /L1 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-128 127 \
                     -128 127] >>] >>"
        .into();
    exact("л-сплошь", pdf.bytes(), &[72])
}

/// Р5 (`/ExtGState` паттерна): разрешённые ключи — «совпал» (`/TR /Default` — с
/// `pdf.content`); `/SM` паттерна действует, `/SM` состояния — ни до `scn` (С12), ни после
/// (С14) — нет (З5 S1-19); ключ вне списка — `NotReady` «R9 ExtGState паттерна».
fn pattern_ext() -> Vec<Case> {
    let page = |ext: &str, before: &str, after: &str| {
        let mut pdf = Pdf::new(
            "0 0 200 200",
            &format!("{before} /Pattern cs /P0 scn {after} 0 0 200 200 re f"),
        );
        pdf.resources = "/Pattern << /P0 5 0 R >> /ExtGState << /S1 << /SM 0.2 >> >>".into();
        let ext = if ext.is_empty() {
            String::new()
        } else {
            format!(" /ExtGState << {ext} >>")
        };
        pdf.objects
            .push(format!("<< /PatternType 2 /Shading 6 0 R{ext} >>").into_bytes());
        pdf.objects.push(
            t2(
                CMYK,
                "20 0 180 0",
                "false false",
                "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 3 >>",
                "",
            )
            .into_bytes(),
        );
        pdf.bytes()
    };
    let dpis = [72, 300];
    let mut out = vec![
        exact("пэ-нет", page("", "", ""), &dpis),
        exact("пэ-tr-identity", page("/TR /Identity", "", ""), &dpis),
        Case {
            warning: Some("pdf.content"),
            ..exact("пэ-tr-default", page("/TR /Default", "", ""), &dpis)
        },
        exact("пэ-tr2-identity", page("/TR2 /Identity", "", ""), &dpis),
        exact("пэ-tr2-default", page("/TR2 /Default", "", ""), &dpis),
        exact("пэ-sm", page("/SM 0.2", "", ""), &dpis),
        exact("пэ-с12", page("", "/S1 gs", ""), &dpis),
        exact("пэ-с14", page("", "", "/S1 gs"), &dpis),
    ];
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>";
    for (name, ext) in [
        ("пэ-tr-x2", format!("/TR {f}")),
        ("пэ-tr2-x2", format!("/TR2 {f}")),
        ("пэ-op", "/OP true /op true /OPM 1".to_string()),
    ] {
        out.push(Case {
            expect: Expect::NotReady("R9 ExtGState of a pattern"),
            ..exact(name, page(&ext, "", ""), &dpis)
        });
    }
    out
}

/// Л-р4 (§22.2 п. 6): тип 4 и тип 6, `Function` тип 2 без `Range`, `C1 [1.5 0 0 0]`.
fn l_r4() -> Vec<Case> {
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1.5 0 0 0] /N 1 >>";
    let tri = triangles(&[[
        ((20.0, 20.0), vec![0.0]),
        ((180.0, 20.0), vec![0.0]),
        ((100.0, 180.0), vec![1.0]),
    ]]);
    let t4 = Mesh::with_function(4, f).stream(&tri);
    let patch = [Record {
        flag: Some(0),
        points: rect_points(20.0, 20.0, 180.0, 180.0),
        colors: vec![vec![0.0], vec![0.0], vec![1.0], vec![1.0]],
    }];
    let t6 = Mesh::with_function(6, f).stream(&patch);
    let page = |s: Vec<u8>| {
        let mut pdf = crate::common::Pdf::new("0 0 200 200", "/Sh0 sh");
        pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
        pdf.objects.push(s);
        pdf.bytes()
    };
    vec![
        exact("л-р4-тип4", page(t4), &[72]),
        exact("л-р4-тип6", page(t6), &[72]),
    ]
}

/// Путь `Order 3` на заливке (S1-15, функция оттенка): Separation или DeviceN через
/// запасное DeviceCMYK (`/Non…` — не краски устройства), сетка клеток `re f` с оттенками
/// на `n` уровнях по каждому входу.
fn tint_page(names: &[&str], function: Vec<u8>, n: u32) -> Vec<u8> {
    let m = names.len();
    let space = if m == 1 {
        format!("[/Separation /{} /DeviceCMYK 5 0 R]", names[0])
    } else {
        let list: Vec<String> = names.iter().map(|n| format!("/{n}")).collect();
        format!("[/DeviceN [{}] /DeviceCMYK 5 0 R]", list.join(" "))
    };
    let cells = n.pow(m as u32);
    let side = (cells as f64).sqrt().ceil() as u32;
    let step = 200.0 / f64::from(side);
    let mut content = String::from("/CS0 cs ");
    for k in 0..cells {
        let mut rest = k;
        let tints: Vec<String> = (0..m)
            .map(|_| {
                let v = rest % n;
                rest /= n;
                format!("{}", f64::from(v) / f64::from(n - 1))
            })
            .collect();
        let (x, y) = (f64::from(k % side) * step, f64::from(k / side) * step);
        content.push_str(&format!(
            "{} scn {x:.3} {y:.3} {step:.3} {step:.3} re f ",
            tints.join(" ")
        ));
    }
    let mut pdf = crate::common::Pdf::new("0 0 200 200", content.trim_end());
    pdf.resources = format!("/ColorSpace << /CS0 {space} >>");
    pdf.objects.push(function);
    pdf.bytes()
}

/// Табличная функция CMYK с `m` входами (`Size` по входам), `Order 3`, `extra`; отсчёты —
/// по формуле (выходы C и M меняются по всем входам, Y и K — 0).
fn table_cubic(size: &[u32], extra: &str) -> Vec<u8> {
    let domain = vec!["0 1"; size.len()].join(" ");
    let nodes: u32 = size.iter().product();
    let data: Vec<u8> = (0..nodes)
        .flat_map(|k| {
            let c = (k * 97 + 13) % 256;
            let m = (k * 61 + 200) % 256;
            [c as u8, m as u8, 0, 0]
        })
        .collect();
    let sizes: Vec<String> = size.iter().map(u32::to_string).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1] /Size [{}] \
             /BitsPerSample 8 /Order 3{extra}",
            sizes.join(" ")
        ),
        &data,
    )
}

fn tints() -> Vec<Case> {
    let wide = " /Decode [-0.5 1.5 -0.5 1.5 0 1 0 1]";
    let os_r1 = table_c(
        &[5],
        &[0, 128, 255, 128, 0],
        " /Order 3 /Decode [-0.5 1.5 0 1 0 1 0 1]",
    );
    // `/Non`, `/No`, `/N` — краски не на устройстве (`unavailable` набора, S1-50 Ц5а):
    // Separation идёт через запасное, как у gs (`research/23` §1.3, §2.3).
    // `Decode` шире `Range` (Р1): по стандарту, `pdf.by_standard`; свой = gs двойника, у
    // функции которого `Range` накрывает `Decode` (ожидание сменено после сверки шага 5).
    let standard = |name: &str, names: &[&str], f: Vec<u8>, range: &str| Case {
        expect: Expect::Standard {
            equivalent: tint_page(names, ranged(&f, range), 101),
            window: crate::cases::WHOLE,
        },
        warning: Some("pdf.by_standard"),
        ..exact(name, tint_page(names, f, 101), &[72])
    };
    vec![
        standard("оттенок-ос-р1", &["Non"], os_r1, "-0.5 1.5 0 1 0 1 0 1"),
        exact(
            "оттенок-1",
            tint_page(&["No"], table_cubic(&[7], ""), 101),
            &[72],
        ),
        standard(
            "оттенок-1-шире",
            &["N"],
            table_cubic(&[7], wide),
            "-0.5 1.5 -0.5 1.5 0 1 0 1",
        ),
        standard(
            "оттенок-1-размер-4",
            &["Non"],
            table_cubic(&[4], wide),
            "-0.5 1.5 -0.5 1.5 0 1 0 1",
        ),
    ]
}

/// Поток функции с `/Range [0 1 0 1 0 1 0 1]`, заменённым на `range` (длина данных та же).
fn ranged(f: &[u8], range: &str) -> Vec<u8> {
    let from = b"/Range [0 1 0 1 0 1 0 1]";
    let at = f
        .windows(from.len())
        .position(|w| w == from)
        .expect("Range [0 1 0 1 0 1 0 1]");
    let mut out = f[..at].to_vec();
    out.extend_from_slice(format!("/Range [{range}]").as_bytes());
    out.extend_from_slice(&f[at + from.len()..]);
    out
}

/// Табличная `Order 3` с одним входом на заливке Separation `/Non` (122 тона, как
/// `research/23` §3.1): `Size`, разрядность, `Decode` и `Range` (4 выхода); отсчёты C — с
/// резкими перепадами (выбросы кубики), M — плавные.
fn tone(name: &str, size: u32, bits: u32, decode: &str, range: &str) -> Case {
    let top = (1u64 << bits) - 1;
    let sharp = [0.0, 1.0, 0.0, 1.0, 0.0, 0.78, 0.12];
    let mut data = Vec::new();
    for k in 0..size as usize {
        let c = (sharp[k % sharp.len()] * top as f64).round() as u64;
        let m = ((k as f64 / f64::from(size - 1)).powi(2) * top as f64).round() as u64;
        for v in [c, m, top / 3, 0] {
            if bits == 16 {
                data.extend((v as u16).to_be_bytes());
            } else {
                data.push(v as u8);
            }
        }
    }
    let decode = if decode.is_empty() {
        String::new()
    } else {
        format!(" /Decode [{decode}]")
    };
    let f = stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [{size}] \
             /BitsPerSample {bits} /Order 3{decode}"
        ),
        &data,
    );
    exact(&format!("тон-{name}"), tint_page(&["Non"], f, 122), &[72])
}

fn tones() -> Vec<Case> {
    let unit = "0 1 0 1 0 1 0 1";
    vec![
        tone("5-8", 5, 8, "", unit),
        tone("7-8", 7, 8, "", unit),
        tone("5-16", 5, 16, "", unit),
        tone("7-16", 7, 16, "", unit),
        tone("7-8-внутри", 7, 8, "0.1 0.9 0.2 0.7 0 1 0 1", unit),
        tone("7-16-внутри", 7, 16, "0.1 0.9 0.2 0.7 0 1 0 1", unit),
        tone("7-8-обратный", 7, 8, "1 0 1 0 0 1 0 1", unit),
        tone("5-16-обратный", 5, 16, "0.9 0.05 1 0 0 1 0 1", unit),
        tone_standard("7-8-шире", 7, 8, "-0.5 1.5 -0.2 1.2 0 1 0 1"),
        tone_standard("5-16-шире", 5, 16, "-0.5 1.5 -0.2 1.2 0 1 0 1"),
        tone("7-8-узкий", 7, 8, "", "0.2 0.8 0.1 0.6 0 1 0 1"),
        // Узкий `Range`: двойника нет (решение 2) — свой хеш с `pdf.by_standard`.
        Case {
            expect: Expect::MatchOrStandard,
            warning: Some("pdf.by_standard"),
            ..tone("7-8-узкий-шире", 7, 8, unit, "0.2 0.8 0.1 0.6 0 1 0 1")
        },
    ]
}

/// Тон с `Decode` шире `Range [0 1 …]` (Р1): по стандарту, `pdf.by_standard`; свой = gs
/// двойника с `Range`, равным `Decode` (ожидание сменено после сверки шага 5).
fn tone_standard(name: &str, size: u32, bits: u32, decode: &str) -> Case {
    Case {
        expect: Expect::Standard {
            equivalent: tone("-", size, bits, decode, decode).pdf,
            window: crate::cases::WHOLE,
        },
        warning: Some("pdf.by_standard"),
        ..tone(name, size, bits, decode, "0 1 0 1 0 1 0 1")
    }
}

/// Зёрна видов решётки (решения координатора, п. 2): зафиксированы до первой сверки.
const SEED_OS3: u64 = 0x5128_0003;
const SEED_C9: u64 = 0x5128_0009;
const DPIS: [u32; 4] = [72, 150, 300, 600];

/// Ос3: табличная с одним входом `Order 3` (`Decode` = `Range`), осевые и радиальные со
/// случайной геометрией, `Extend`, `Domain`; 4 выхода (C, M случайны, Y, K — 0); `Size`
/// 4…10. «Черновик» — побайтно с gs (модель без кеша полюсов).
fn os3() -> Vec<Case> {
    let mut rng = Rng(SEED_OS3);
    let mut out = Vec::new();
    for i in 0..20 {
        let size = 4 + rng.pick(7) as u32;
        let samples: Vec<u8> = (0..size)
            .flat_map(|_| [(rng.next() % 256) as u8, (rng.next() % 256) as u8])
            .collect();
        let data: Vec<u8> = samples
            .chunks(2)
            .flat_map(|cm| [cm[0], cm[1], 0, 0])
            .collect();
        let (d0, d1) = if rng.chance(0.3) {
            let a = rng.range(0.0, 1.0);
            (a, a + rng.range(0.5, 2.0))
        } else {
            (0.0, 1.0)
        };
        let f = stream(
            &format!(
                "/FunctionType 0 /Domain [{} {}] /Range [0 1 0 1 0 1 0 1] /Size [{size}] \
                 /BitsPerSample 8 /Order 3",
                n(d0),
                n(d1)
            ),
            &data,
        );
        let ext = ["false false", "true false", "false true", "true true"][rng.pick(4)];
        let domain = if (d0, d1) == (0.0, 1.0) {
            String::new()
        } else {
            format!(" /Domain [{} {}]", n(d0), n(d1))
        };
        let shading = if i % 4 == 3 {
            let (x0, y0) = (rng.range(20.0, 80.0), rng.range(20.0, 80.0));
            let r0 = rng.range(0.0, 15.0);
            let (x1, y1) = (x0 + rng.range(-10.0, 10.0), y0 + rng.range(-10.0, 10.0));
            let r1 = r0 + rng.range(20.0, 60.0);
            t3(
                CMYK,
                &format!(
                    "{} {} {} {} {} {}",
                    n(x0),
                    n(y0),
                    n(r0),
                    n(x1),
                    n(y1),
                    n(r1)
                ),
                ext,
                "6 0 R",
                &domain,
            )
        } else {
            let c: Vec<String> = (0..4).map(|_| n(rng.range(-20.0, 120.0))).collect();
            t2(CMYK, &c.join(" "), ext, "6 0 R", &domain)
        };
        let env = if rng.chance(0.4) { "/S1 gs" } else { "" };
        let ext_gs = if env.is_empty() {
            String::new()
        } else {
            format!(
                " /ExtGState << /S1 << /SM {} >> >>",
                n(rng.range(0.005, 0.2))
            )
        };
        out.push(branch(
            &format!("ос3-{i:03}"),
            sh_page("0 0 100 100", env, &shading, vec![f], &ext_gs),
            &DPIS,
        ));
    }
    out
}

/// Ц9: DeviceN на 9 или 10 красок одной табличной функцией `Order 1` с одним входом (n > 8),
/// случайные отсчёты (немонотонные выходы), `Size` 3…12; осевые и радиальные.
fn c9() -> Vec<Case> {
    let mut rng = Rng(SEED_C9);
    let mut out = Vec::new();
    for i in 0..20 {
        // 9 или 10 красок: при 11 и больше у `psdcmyk16` пластины расходятся с gs и без
        // табличной функции (замер, `measurements.md` §3; строка очереди). Генератор сменён
        // после первой сверки (было 9…12).
        let inks = 9 + rng.pick(2);
        let size = 3 + rng.pick(10) as u32;
        let names: Vec<String> = (0..inks).map(|j| format!("/C9i{i}x{j}")).collect();
        let data: Vec<u8> = (0..size as usize * inks)
            .map(|_| (rng.next() % 256) as u8)
            .collect();
        let range = vec!["0 1"; inks].join(" ");
        let f = stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [{size}] \
                 /BitsPerSample 8"
            ),
            &data,
        );
        let mut prog = String::from("{ ");
        for _ in 0..inks {
            prog.push_str("pop ");
        }
        prog.push_str("0 0 0 0 }");
        let alt = stream(
            &format!(
                "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                vec!["0 1"; inks].join(" ")
            ),
            prog.as_bytes(),
        );
        let space = format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" "));
        let ext = ["false false", "true false", "false true", "true true"][rng.pick(4)];
        let shading = if i % 3 == 2 {
            t3(&space, "50 50 5 55 52 45", ext, "6 0 R", "")
        } else {
            let c: Vec<String> = (0..4).map(|_| n(rng.range(-20.0, 120.0))).collect();
            t2(&space, &c.join(" "), ext, "6 0 R", "")
        };
        out.push(exact(
            &format!("ц9-{i:03}"),
            sh_page("0 0 100 100", "", &shading, vec![f, alt], ""),
            &DPIS,
        ));
    }
    out
}

/// Прочие виды `NotReady` Р2 (бриф S1-28, A3: «по 2 на прочие виды»): Ф3 (в том числе
/// кубика по одному входу из двух), С3 (сетки 4 и 6), Ц9-3 (осевой и радиальный), `Order 3`
/// с `Encode` не по умолчанию, паттерн с `Order 3`. Обычный режим — `NotReady`
/// «R9 приближённо», вид — в строке файла; «черновик» с gs не сверяется.
fn kinds() -> Vec<Case> {
    let cubic = |size: &[u32], extra: &str| {
        let count = size.iter().product::<u32>() as usize;
        let c: Vec<u8> = (0..count).map(|k| [0u8, 200, 90, 255, 30][k % 5]).collect();
        table_c(size, &c, &format!(" /Order 3{extra}"))
    };
    let dpis = [72, 300];
    let page =
        |shading: &str, function: Vec<u8>| sh_page("0 0 100 100", "", shading, vec![function], "");
    let axial = t2(CMYK, "10 0 90 0", "false false", "6 0 R", "");
    let radial = t3(CMYK, "50 50 5 55 52 45", "true true", "6 0 R", "");
    let mut out = vec![
        branch("вид-ф3-4x4", type1(cubic(&[4, 4], "")), &dpis),
        branch("вид-ф3-5x2", type1(cubic(&[5, 2], "")), &dpis),
    ];
    let tri = triangles(&[[
        ((20.0, 20.0), vec![0.0]),
        ((180.0, 20.0), vec![0.3]),
        ((100.0, 180.0), vec![1.0]),
    ]]);
    let patch = [Record {
        flag: Some(0),
        points: rect_points(20.0, 20.0, 180.0, 180.0),
        colors: vec![vec![0.0], vec![0.4], vec![1.0], vec![0.7]],
    }];
    let mesh_page = |kind: u8, records: &[Record], size: u32| {
        crate::meshes::sh_page(
            Mesh::with_function(kind, "6 0 R").stream(records),
            vec![cubic(&[size], "")],
        )
    };
    out.push(branch("вид-с3-тип4", mesh_page(4, &tri, 5), &dpis));
    out.push(branch("вид-с3-тип6", mesh_page(6, &patch, 6), &dpis));
    let names: Vec<String> = (0..9).map(|j| format!("/K93x{j}")).collect();
    let samples: Vec<u8> = (0..5 * 9).map(|k| [0u8, 200, 90, 255, 30][k % 5]).collect();
    let range = ["0 1"; 9].join(" ");
    let c93 = stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [5] /BitsPerSample 8 \
             /Order 3"
        ),
        &samples,
    );
    let alt = stream(
        &format!(
            "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
            ["0 1"; 9].join(" ")
        ),
        b"{ pop pop pop pop pop pop pop pop pop 0 0 0 0 }",
    );
    let space = format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" "));
    for (name, shading) in [
        (
            "вид-ц9-3-ос",
            t2(&space, "10 0 90 0", "false false", "6 0 R", ""),
        ),
        (
            "вид-ц9-3-рад",
            t3(&space, "50 50 5 55 52 45", "true true", "6 0 R", ""),
        ),
    ] {
        let pdf = sh_page(
            "0 0 100 100",
            "",
            &shading,
            vec![c93.clone(), alt.clone()],
            "",
        );
        out.push(branch(name, pdf, &dpis));
    }
    out.push(branch(
        "вид-encode-ос",
        page(&axial, cubic(&[5], " /Encode [0 3]")),
        &dpis,
    ));
    out.push(branch(
        "вид-encode-рад",
        page(&radial, cubic(&[6], " /Encode [5 0]")),
        &dpis,
    ));
    for (name, coords, size) in [("вид-пат-о3-ос", &axial, 5), ("вид-пат-о3-рад", &radial, 6)]
    {
        let shading = coords.replace("6 0 R", "7 0 R");
        let mut pdf = Pdf::new("0 0 100 100", "/Pattern cs /P0 scn 0 0 100 100 re f");
        pdf.resources = "/Pattern << /P0 5 0 R >>".into();
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
        pdf.objects.push(shading.into_bytes());
        pdf.objects.push(cubic(&[size], ""));
        out.push(branch(name, pdf.bytes(), &dpis));
    }
    out
}

/// Ревью диффа S1-28, п. 1 (`measurements.md` §14): сетка Indexed (тип 4, два сплошных
/// треугольника, таблица ревьюера). gs берёт байт как значение компоненты базы (b/255).
/// База Lab — по стандарту, `pdf.by_standard`, свой = gs двойника прямыми цветами в
/// `/Range` базы; ICCBased с `/Range` шире [0, 1] — как gs (b/255), `pdf.content`;
/// ICCBased с `/Range` уже [0, 1] и на Lab — `NotReady`; ICCBased без `/Range` —
/// контроль. Входы и ожидания — до сверки с gs.
fn indexed() -> Vec<Case> {
    use crate::common::SRGB;
    use crate::meshes::{indexed_pair, sh_page as mesh_page};
    let dpis = [72, 300];
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
    let mut out = Vec::new();
    for (name, range, a) in [
        ("инд-lab", "", (-100.0, 100.0)),
        (
            "инд-lab-128",
            " /Range [-128 127 -128 127]",
            (-128.0, 127.0),
        ),
    ] {
        let (shading, twin) = indexed_pair(&lab(range), &lab(range), &[(0.0, 100.0), a, a]);
        out.push(Case {
            expect: Expect::Standard {
                equivalent: mesh_page(twin, Vec::new()),
                window: crate::cases::WHOLE,
            },
            warning: Some("pdf.by_standard"),
            ..exact(name, mesh_page(shading, Vec::new()), &dpis)
        });
    }
    let unit = [(0.0, 1.0); 3];
    let icc = |range: &str| {
        let (shading, _) = indexed_pair("[/ICCBased 6 0 R]", "/DeviceRGB", &unit);
        let profile = if range.is_empty() {
            stream("/N 3", SRGB)
        } else {
            stream(&format!("/N 3 /Range [{range}]"), SRGB)
        };
        mesh_page(shading, vec![profile])
    };
    out.push(Case {
        warning: Some("pdf.content"),
        ..exact("инд-icc-шире", icc("0 2 0 2 0 2"), &dpis)
    });
    out.push(exact("инд-icc", icc(""), &dpis));
    out.push(branch(
        "инд-icc-узкий",
        icc("0.2 0.8 0.2 0.8 0.2 0.8"),
        &dpis,
    ));
    let (shading, _) = indexed_pair("[/ICCBased 6 0 R]", "/DeviceRGB", &unit);
    out.push(branch(
        "инд-icc-lab",
        mesh_page(
            shading,
            vec![stream("/N 3", &crate::random_r11::lab_profile())],
        ),
        &dpis,
    ));
    out
}

/// Ревью диффа S1-28, п. 2 (`measurements.md` §14): Lab с `/Range` не из 4 чисел — вход
/// битый, gs жалуется и не рисует; у нас — `NotReady` «R9 приближённо» (вид «Lab с битым
/// /Range»). Осевой случая 132, 72 dpi.
fn lab_broken() -> Vec<Case> {
    let f132 = lab_f("90 -60 40", "30 60 -40");
    [
        ("lab-range-2", "-50 50"),
        ("lab-range-5", "-50 50 -50 50 0"),
    ]
    .into_iter()
    .map(|(name, range)| {
        let space = format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
        let shading = t2(&space, "0 0 200 0", "false false", &f132, "");
        branch(
            name,
            sh_page("0 0 200 200", "", &shading, Vec::new(), ""),
            &[72],
        )
    })
    .collect()
}

/// ICCBased sRGB с `/Range [0 2 0 2 0 2]` (объект 6) и осевой с выходом за [0, 1] (Р4,
/// ICC шире); `range` — `/Range` функции двойника.
fn icc_wide_axial(range: &str) -> (String, Vec<u8>) {
    let f =
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0.2 1.6] /C1 [1.8 0.9 0] /N 1{range} >>");
    (
        t2("[/ICCBased 6 0 R]", "0 0 200 0", "false false", &f, ""),
        stream("/N 3 /Range [0 2 0 2 0 2]", crate::common::SRGB),
    )
}

/// Ревью диффа S1-28, пп. 3, 6: Lab (случай 132 и «один знак») и ICC шире — в мягкой маске
/// `/S /Luminosity` с группой `/CS /DeviceGray` и под компоновщиком (`/ca 0.5`,
/// `/BM /Multiply`, оба), 72 и 300 dpi. Lab — «совпал», ICC шире — свой = gs двойника
/// (`/Range [0 1 …]` у функции), `pdf.gs_limit`, в маске — `NotReady`; при 16 битах — те
/// же ожидания (метку 16 бит компоновщика S1-20 сняла S1-30, Р8). Входы и ожидания — до сверки
/// с gs (кроме ICC шире в маске).
fn composed() -> Vec<Case> {
    let dpis = [72, 300];
    let mb = "0 0 200 200";
    let f132 = lab_f("90 -60 40", "30 60 -40");
    let same_sign = lab_f("90 10 20", "30 60 70");
    let lab_axial = |f: &str| t2(LAB, "0 0 200 0", "false false", f, "");
    // Маска: форма 5 с группой DeviceGray рисует шейдинг 6; страница — K 100 % под маской.
    let masked = |shading: &str, extra: Vec<Vec<u8>>| {
        let mut pdf = Pdf::new(mb, "/M0 gs 0 0 0 1 k 0 0 200 200 re f");
        pdf.resources =
            "/ExtGState << /M0 << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency \
             /CS /DeviceGray >> /Resources << /Shading << /Sh0 6 0 R >> >>",
            b"/Sh0 sh",
        ));
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.objects.extend(extra);
        pdf.bytes()
    };
    let mut out = vec![
        exact("маска-л-132", masked(&lab_axial(&f132), Vec::new()), &dpis),
        exact(
            "маска-л-р2",
            masked(&lab_axial(&same_sign), Vec::new()),
            &dpis,
        ),
    ];
    // ICC шире в маске (профиль — объект 7): свой ≠ gs двойника (`measurements.md` §14) —
    // `NotReady` «R9 приближённо»; ожидание сменено после первой сверки (было `Standard`).
    let icc_masked = |range: &str| {
        let (shading, profile) = icc_wide_axial(range);
        masked(&shading.replace("6 0 R", "7 0 R"), vec![profile])
    };
    out.push(branch("маска-icc-шире", icc_masked(""), &dpis));
    for (name, ext) in [
        ("ca", "/ca 0.5"),
        ("bm", "/BM /Multiply"),
        ("ca-bm", "/ca 0.5 /BM /Multiply"),
    ] {
        let res = format!(" /ExtGState << /S1 << {ext} >> >>");
        out.push(exact(
            &format!("комп-{name}-л-132"),
            sh_page(mb, "/S1 gs", &lab_axial(&f132), Vec::new(), &res),
            &dpis,
        ));
        let icc_page = |range: &str| {
            let (shading, profile) = icc_wide_axial(range);
            sh_page(mb, "/S1 gs", &shading, vec![profile], &res)
        };
        out.push(Case {
            expect: Expect::Standard {
                equivalent: icc_page(" /Range [0 1 0 1 0 1]"),
                window: crate::cases::WHOLE,
            },
            warning: Some("pdf.gs_limit"),
            ..exact(&format!("комп-{name}-icc-шире"), icc_page(""), &dpis)
        });
    }
    out
}

/// Все случаи веток Р11.
pub fn all() -> Vec<Case> {
    let mut out = vec![os_r1()];
    out.extend(f_rows());
    out.extend(lab());
    out.extend(l_r4());
    out.push(lab_solid());
    out.extend(pattern_ext());
    out.extend(tints());
    out.extend(tones());
    out.extend(os3());
    out.extend(c9());
    out.extend(kinds());
    out.extend(indexed());
    out.extend(lab_broken());
    out.extend(composed());
    out.extend(crate::random_r11::all());
    out
}
