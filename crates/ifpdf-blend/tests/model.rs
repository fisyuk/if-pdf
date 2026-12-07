//! Модель без рендера (A2 брифа S1-20): случаи §15 `research/27` и `sweeps.tsv` —
//! выход эталона gs 10.08.0 — как ожидание; отношения.

use ifpdf_blend::scene::{model, model_work, parse};
use ifpdf_blend::{GS_ERRORS, Rules};

/// Строки TSV без комментариев: поля через табуляцию.
fn rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split('\t').collect())
        .collect()
}

fn values(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|v| v.parse().expect("число"))
        .collect()
}

/// Случаи §15 (S1–S155 кроме O, MK, F1, Q, сцен выбивания с плашкой; SoftLight — с S1-49):
/// модель = ожидание §15. Строки с «-» — без ожидания (серый вне маски, профиль).
#[test]
fn scenes_15() {
    let text = include_str!("scenes.tsv");
    let mut bad = Vec::new();
    let mut n = 0;
    for r in rows(text) {
        let (id, scene, exp) = (r[0], r[1], r[2]);
        if exp == "-" {
            continue;
        }
        n += 1;
        let sc = parse(scene).unwrap_or_else(|e| panic!("{id}: {e}"));
        match model(&sc, &Rules::GS) {
            Ok(got) if got == values(exp) => {}
            Ok(got) => bad.push(format!("{id} {scene}: модель {got:?}, ожидание {exp}")),
            Err(e) => bad.push(format!("{id} {scene}: {e}")),
        }
    }
    assert!(n >= 200, "случаев {n}");
    assert!(
        bad.is_empty(),
        "{} из {n} не сошлись:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// `sweeps.tsv` (Р15): модель = gs на всех сценах.
#[test]
fn sweeps() {
    let text = include_str!("sweeps.tsv");
    let mut bad = Vec::new();
    let mut n = 0;
    for r in rows(text) {
        let (fam, scene, exp) = (r[0], r[2], r[3]);
        n += 1;
        let sc = parse(scene).unwrap_or_else(|e| panic!("{scene}: {e}"));
        match model(&sc, &Rules::GS) {
            Ok(got) if got == values(exp) => {}
            Ok(got) => bad.push(format!("{fam} {scene}: модель {got:?}, gs {exp}")),
            Err(e) => bad.push(format!("{fam} {scene}: {e}")),
        }
    }
    assert_eq!(n, 19456);
    let shown: Vec<_> = bad.iter().take(30).cloned().collect();
    assert!(
        bad.is_empty(),
        "{} из {n} не сошлись:\n{}",
        bad.len(),
        shown.join("\n")
    );
}

/// 8 бит (бриф S1-30, Р4): ошибки gs О1–О7 только 16-битные, а О8–О11 (текст, глифы
/// Type 3, обводка) в сценах модели не встречаются, поэтому `Rules::ENGINE` = `Rules::GS` —
/// на всех сценах `scenes.tsv` и `sweeps.tsv` и на сценах восьми наборов 16 бит
/// (в них условия О1–О7: оверпринт над полупрозрачным фоном, маски, `/Matte`, выбивание)
/// один выход и счёт ошибок 0.
///
/// S1-50 C8b: the engine takes the non-separable modes by ISO 32000-2 §11.3.5.3; a scene
/// with a C8 count of 0 still gives the gs output, a scene with a C8 count > 0 gives it with
/// the gs rule `luminosity_int` switched back on.
#[test]
fn d8_engine_is_gs() {
    let mut n = 0;
    let mut counted = 0;
    let mut bad = Vec::new();
    let back = Rules {
        luminosity_int: true,
        ..Rules::ENGINE
    };
    let sets16 = [
        include_str!("pairs16.tsv"),
        include_str!("random16.tsv"),
        include_str!("fast16.tsv"),
        include_str!("overprint16.tsv"),
        include_str!("masks16.tsv"),
        include_str!("ais16.tsv"),
        include_str!("fine16.tsv"),
        include_str!("probes16.tsv"),
    ];
    let scenes = rows(include_str!("scenes.tsv"))
        .into_iter()
        .map(|r| r[1])
        .chain(rows(include_str!("sweeps.tsv")).into_iter().map(|r| r[2]))
        .chain(sets16.into_iter().flat_map(rows).map(|r| r[3]));
    for scene in scenes {
        let Ok(sc) = parse(scene) else {
            continue;
        };
        n += 1;
        let c8 = model_work(&sc, &Rules::ENGINE).map_or(0, |(_, w)| w.luminosity_differs);
        let rules = if c8 > 0 {
            counted += 1;
            &back
        } else {
            &Rules::ENGINE
        };
        let gs = model_work(&sc, &Rules::GS).map(|(v, w)| (v, w.gs_differs));
        let engine = model_work(&sc, rules).map(|(v, w)| (v, w.gs_differs));
        match (gs, engine) {
            (Ok(a), Ok(b)) if a == b && b.1 == [0; GS_ERRORS] => {}
            (Err(_), Err(_)) => {}
            (a, b) => bad.push(format!("{scene}: GS {a:?}, ENGINE {b:?}")),
        }
    }
    assert!(n > 19_456 + 25_000, "сцен {n}");
    assert!(counted > 0, "no scene with a C8 count");
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(
        bad.is_empty(),
        "{} из {n}:\n{}",
        bad.len(),
        shown.join("\n")
    );
}

fn m(text: &str) -> Vec<u8> {
    model(&parse(text).expect("сцена"), &Rules::GS).expect("модель")
}

/// Отношения A2: изолированная группа из одного непрозрачного Normal-объекта =
/// объект; группа с `ca 0` = ничего; белая маска при `ca` 1 = без маски.
#[test]
fn relations() {
    for bg in ["X", "C", "cmyk[10 200 30 0]", "W"] {
        for obj in ["Z", "M", "K½", "cmyk[0 0 0 0]"] {
            assert_eq!(
                m(&format!("f({bg}); g[f({obj}); I]")),
                m(&format!("f({bg}); f({obj})")),
                "{bg} {obj}"
            );
            assert_eq!(
                m(&format!("f({bg}); g[f({obj}); I ca 0]")),
                m(&format!("f({bg})")),
                "{bg} {obj}"
            );
            assert_eq!(
                m(&format!("f({bg}); g[f({obj}); ¬I ca 0]")),
                m(&format!("f({bg})")),
                "{bg} {obj}"
            );
            for ca in ["1", "0.5", "0.3"] {
                assert_eq!(
                    m(&format!("f({bg}); s[f(G[255])]; g[f({obj}, ca {ca}); I]")),
                    m(&format!("f({bg}); g[f({obj}, ca {ca}); I]")),
                    "{bg} {obj} {ca}"
                );
            }
            assert_eq!(
                m(&format!("f({bg}); s[f(G[255])]; f({obj})")),
                m(&format!("f({bg}); f({obj})")),
                "{bg} {obj}"
            );
        }
    }
}

/// Пределы — до выделения и до работы (Р12): память не растёт, ошибка `Limit`.
#[test]
fn limits_before_allocation() {
    use ifpdf_blend::{Error, Ink, Layout, Mode, Params, Rect, Source, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let mut w = Work::new(1_000_000, u64::MAX);
    let r = Stack::new(Rect::new(0, 0, 1000, 1000), layout, None, &mut w);
    assert!(matches!(
        r,
        Err(Error::Limit {
            what: "memory",
            need: 5_000_000,
            ..
        })
    ));
    assert_eq!(w.memory, 0);
    let mut w = Work::new(u64::MAX, 10_000);
    let r = Stack::new(Rect::new(0, 0, 100, 100), layout, None, &mut w);
    assert!(matches!(r, Err(Error::Limit { what: "pixels", .. })));
    // Группа на всю страницу стоит только указателей строк, пока её не тронули.
    let mut w = Work::new(u64::MAX, u64::MAX);
    let page = Rect::new(0, 0, 1000, 1000);
    let mut st = Stack::new(page, layout, None, &mut w).expect("стек");
    let base = w.memory;
    let p = Params {
        isolated: false,
        knockout: true,
        alpha: 255,
        mode: Mode::Normal,
    };
    st.push_group(page, p, None, &mut w).expect("группа");
    assert!(w.memory - base < 100_000, "{}", w.memory - base);
    let ink = [255u8, 0, 0, 0];
    let src = Source {
        ink: Ink::Const(&ink),
        alpha: 128,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };
    w.memory_limit = w.memory + 1000;
    let r = st.mark(5, 0, 1000, &src, &mut w);
    assert!(
        matches!(r, Err(Error::Limit { what: "memory", .. })),
        "{r:?}"
    );
}

/// Готовая маска строится рядом с буфером построения (Р12: площадь рамки × 2 при
/// построении): память каждой строки — до выделения, пик держит оба буфера (ревью диффа
/// шага 4, п. 9). Без предела пик растёт на память готовой маски поверх буфера построения;
/// предел на байт меньше этого пика — `Limit` `memory`, и память не выходит за предел.
#[test]
fn mask_build_counts_both_buffers() {
    use ifpdf_blend::{Error, Ink, Layout, Mode, Rect, Source, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let page = Rect::new(0, 0, 100, 100);
    let gray = [200u8];
    let src = Source {
        ink: Ink::Const(&gray),
        alpha: 255,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };
    let table: [u8; 256] = core::array::from_fn(|i| i as u8);
    let build = |limit: Option<u64>| {
        let mut w = Work::new(u64::MAX, u64::MAX);
        let mut st = Stack::new(page, layout, None, &mut w).expect("стек");
        st.push_mask(page, None, &mut w).expect("маска");
        for y in 0..100 {
            st.mark(y, 0, 100, &src, &mut w).expect("строка");
        }
        let before = w.memory;
        if let Some(limit) = limit {
            w.memory_limit = limit;
        }
        let r = st.pop_mask(false, &table, &mut w);
        (r.map(|_| ()), w, before)
    };
    let (r, w, before) = build(None);
    assert!(r.is_ok(), "{:?}", r.err());
    // Готовая маска — не меньше байта на отсчёт рамки.
    assert!(w.peak >= before + 100 * 100, "пик {} при {before}", w.peak);
    let (r, w, _) = build(Some(w.peak - 1));
    assert!(
        matches!(r, Err(Error::Limit { what: "memory", .. })),
        "{:?}",
        r.err()
    );
    assert!(
        w.memory <= w.memory_limit,
        "{} > {}",
        w.memory,
        w.memory_limit
    );
}

/// Отказ ОС в памяти — `Limit` `memory`, а не обрыв процесса (Р12): буфер страницы
/// больше адресуемого при пределах `Work` без ограничений.
#[test]
fn os_refusal_is_memory_limit() {
    use ifpdf_blend::{Error, Layout, Rect, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let mut w = Work::new(u64::MAX, u64::MAX);
    let r = Stack::new(Rect::new(0, 0, u32::MAX, u32::MAX), layout, None, &mut w);
    assert!(
        matches!(r, Err(Error::Limit { what: "memory", .. })),
        "{:?}",
        r.err()
    );
}

/// Вложенность записи сцены: на пределе — разбор и модель, глубже (20 000 `g[`) —
/// `SceneError`, а не переполнение стека (промежуточное ревью диффа S1-20, п. 7).
#[test]
fn scene_nesting_is_limited() {
    use ifpdf_blend::scene::MAX_NESTING;
    let nested = |depth: usize| format!("{}f(K½){}", "g[".repeat(depth), "]".repeat(depth));
    assert_eq!(m(&nested(MAX_NESTING)), m("f(K½)"));
    for depth in [MAX_NESTING + 1, 20_000] {
        assert!(parse(&nested(depth)).is_err(), "{depth}");
    }
}

/// `/Matte` (§8.6, замер описателя): K 128 в изолированной группе с маской μ и
/// `/Matte [0 0 0 0]` — μ 64 → K 64, 128 → 128, 200 → 128 (предумножение на белое
/// снято); K 255 с `/Matte [0 0 0 1]` (m₈ 255) — как без `/Matte` при любом μ.
#[test]
fn matte_unpremultiplies_by_mask() {
    use ifpdf_blend::{Ink, Layout, Mask, Mode, Params, Rect, Source, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let page = Rect::new(0, 0, 1, 1);
    let table: [u8; 256] = core::array::from_fn(|i| i as u8);
    // Маска μ из серого g (Luminosity, чёрный фон) и K группы → K страницы.
    let render = |g: u8, k: u8, matte: Option<&[u8]>| -> (u8, u8) {
        let mut w = Work::new(u64::MAX, u64::MAX);
        let mut st = Stack::new(page, layout, None, &mut w).expect("стек");
        st.push_mask(page, None, &mut w).expect("маска");
        let gray = [g];
        let src = Source {
            ink: Ink::Const(&gray),
            alpha: 255,
            shape: 255,
            mode: Mode::Normal,
            overprint: None,
        };
        st.mark(0, 0, 1, &src, &mut w).expect("маска");
        let mask: Mask = st.pop_mask(false, &table, &mut w).expect("маска");
        let mu = mask.value(0, 0);
        let params = Params {
            isolated: true,
            knockout: false,
            alpha: 255,
            mode: Mode::Normal,
        };
        st.push_group(page, params, None, &mut w).expect("группа");
        let ink = [0, 0, 0, k];
        let src = Source {
            ink: Ink::Const(&ink),
            ..src
        };
        st.mark(0, 0, 1, &src, &mut w).expect("изображение");
        st.pop_group_matte(Some(&mask), matte, None, &mut w)
            .expect("составление");
        let planes = st.finish(None, &mut w).expect("вывод");
        (mu, planes[3][0])
    };
    let mut seen = Vec::new();
    for g in 0..=255u8 {
        let (mu, k) = render(g, 128, Some(&[0, 0, 0, 0]));
        if [64, 128, 200].contains(&mu) && !seen.contains(&mu) {
            seen.push(mu);
            let want = match mu {
                64 => 64,
                _ => 128,
            };
            assert_eq!(k, want, "μ {mu}");
        }
        assert_eq!(
            render(g, 255, Some(&[0, 0, 0, 255])),
            render(g, 255, None),
            "g {g}"
        );
    }
    assert_eq!(seen.len(), 3, "μ 64, 128, 200 не построены: {seen:?}");
}

/// Наборы сцен [`d8_engine_is_gs`]: имя и сцены.
fn scene_sets() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut sets = vec![
        (
            "scenes",
            rows(include_str!("scenes.tsv"))
                .into_iter()
                .map(|r| r[1])
                .collect(),
        ),
        (
            "sweeps",
            rows(include_str!("sweeps.tsv"))
                .into_iter()
                .map(|r| r[2])
                .collect(),
        ),
    ];
    for (name, text) in [
        ("pairs16", include_str!("pairs16.tsv")),
        ("random16", include_str!("random16.tsv")),
        ("fast16", include_str!("fast16.tsv")),
        ("overprint16", include_str!("overprint16.tsv")),
        ("masks16", include_str!("masks16.tsv")),
        ("ais16", include_str!("ais16.tsv")),
        ("fine16", include_str!("fine16.tsv")),
        ("probes16", include_str!("probes16.tsv")),
    ] {
        sets.push((name, rows(text).into_iter().map(|r| r[3]).collect()));
    }
    sets
}

/// T5 (а) Ц8а брифа S1-50-C8: 8 бит, неразделимые режимы по ISO 32000-2 §11.3.5.3
/// (`luminosity_int` выключено) на сценах [`d8_engine_is_gs`]. Выход, отличный от
/// [`Rules::GS`], — только при счёте Ц8 > 0; при счёте 0 выход и `gs_differs` — как у
/// `GS`. Сцены с другим выходом есть (иначе тест прошёл бы пусто).
#[test]
fn d8_iso_differs_only_by_c8() {
    let iso = Rules {
        luminosity_int: false,
        ..Rules::ENGINE
    };
    let mut bad = Vec::new();
    let (mut total, mut differ_all) = (0, 0);
    for (name, scenes) in scene_sets() {
        let (mut n, mut differ, mut counted) = (0, 0, 0);
        for scene in scenes {
            let Ok(sc) = parse(scene) else {
                continue;
            };
            n += 1;
            let gs = model_work(&sc, &Rules::GS);
            let own = model_work(&sc, &iso);
            match (gs, own) {
                (Ok((gv, gw)), Ok((v, w))) => {
                    if w.luminosity_differs > 0 {
                        counted += 1;
                    }
                    if v != gv {
                        differ += 1;
                        if w.luminosity_differs == 0 {
                            bad.push(format!(
                                "{scene}: отличие без счёта Ц8: GS {gv:?}, ISO {v:?}"
                            ));
                        }
                    } else if w.luminosity_differs == 0 && w.gs_differs != gw.gs_differs {
                        bad.push(format!(
                            "{scene}: gs_differs {:?} против {:?}",
                            w.gs_differs, gw.gs_differs
                        ));
                    }
                    if gw.luminosity_differs != 0 {
                        bad.push(format!(
                            "{scene}: счёт Ц8 в режиме gs {}",
                            gw.luminosity_differs
                        ));
                    }
                }
                (Err(_), Err(_)) => {}
                (a, b) => bad.push(format!("{scene}: GS {a:?}, ISO {b:?}")),
            }
        }
        println!("{name}: сцен {n}, выход ≠ GS {differ}, счёт Ц8 > 0 {counted}");
        total += n;
        differ_all += differ;
    }
    assert!(total > 19_456 + 25_000, "сцен {total}");
    assert!(differ_all > 0, "ни одна сцена не различает ISO и GS");
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(
        bad.is_empty(),
        "{} из {total}:\n{}",
        bad.len(),
        shown.join("\n")
    );
}
