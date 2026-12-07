//! A7 `ifpdf-icc`: устойчивость и бюджеты. Без паники и без падения процесса;
//! итог — `Ok` или `Err`. Тест с пиком RSS — `#[ignore]`: его гоняют по одному
//! на бинарнике `--release` под `/usr/bin/time -l` (бриф S1-23, A7).

use super::{FLAG_SETS, FOGRA39, PAIRS, SRGB, XorShift, fixture, input, profile, run};
use crate::{ErrorKind, Intent, Limits, Model, Options, Precalc, Profile, Transform};

const DEFAULT_NO_BPC: Options = Options {
    intent: Intent::RelativeColorimetric,
    black_point_compensation: false,
    precalc: Precalc::Default,
};

/// Профиль (если открылся) → преобразование → `apply` на малом входе.
fn exercise(bytes: &[u8], model: Model, dst: &Profile, dst_model: Model) -> bool {
    let limits = Limits::default();
    let Ok(p) = Profile::from_bytes(bytes, &limits) else {
        return false;
    };
    let Ok(t) = Transform::new(&p, model, dst, dst_model, &DEFAULT_NO_BPC, &limits) else {
        return false;
    };
    let data: Vec<u16> = (0..256 * model.channels())
        .map(|i| (i * 257 % 65536) as u16)
        .collect();
    let mut out = vec![0u16; 256 * dst_model.channels()];
    t.apply(&data, &mut out).unwrap();
    true
}

#[test]
fn every_prefix_is_ok_or_err() {
    let lab = Profile::lab_d50();
    for (name, model) in [("sGrey-v4.icc", Model::Gray), ("sRGB.icc", Model::Rgb)] {
        let bytes = fixture(name);
        let mut built = 0;
        for len in 0..bytes.len() {
            built += usize::from(exercise(&bytes[..len], model, &lab, Model::Lab));
        }
        eprintln!(
            "every_prefix_is_ok_or_err: {name} — {built} из {} префиксов дали преобразование",
            bytes.len()
        );
    }
}

#[test]
fn byte_replacements_do_not_crash() {
    let files = [
        (fixture("sGrey-v4.icc"), Model::Gray),
        (fixture("sRGB.icc"), Model::Rgb),
    ];
    let fogra = profile(FOGRA39);
    let built = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for worker in 0..8u64 {
            let (files, fogra, built) = (&files, &fogra, &built);
            s.spawn(move || {
                let mut rng = XorShift(0x1CC0_BADD_A7A0_0000 + worker);
                for i in 0..250 {
                    let (bytes, model) = &files[i % 2];
                    let mut bytes = bytes.clone();
                    let at = (rng.next() % bytes.len() as u64) as usize;
                    bytes[at] = (rng.next() >> 56) as u8;
                    if exercise(&bytes, *model, fogra, Model::Cmyk) {
                        built.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            });
        }
    });
    eprintln!(
        "byte_replacements_do_not_crash: 2000 замен, преобразований {}",
        built.into_inner()
    );
}

/// Профили удаляются сразу после `Transform::new`, до `apply` и `drop`:
/// выходы равны выходам с живыми профилями (Р1; откат — прежняя схема).
#[test]
fn profiles_dropped_after_new() {
    for pair in &PAIRS {
        let data = input(pair.src_model);
        for flags in FLAG_SETS {
            let options = Options {
                intent: Intent::RelativeColorimetric,
                black_point_compensation: flags.1,
                precalc: flags.0,
            };
            let limits = Limits::default();
            let t = {
                let src = profile(pair.src);
                let dst = profile(pair.dst);
                Transform::new(
                    &src,
                    pair.src_model,
                    &dst,
                    pair.dst_model,
                    &options,
                    &limits,
                )
                .unwrap()
            };
            let mut out =
                vec![0u16; data.len() / pair.src_model.channels() * pair.dst_model.channels()];
            t.apply(&data, &mut out).unwrap();
            drop(t);
            assert_eq!(
                out,
                run(pair, &options, &limits, &data),
                "{} {flags:?}",
                pair.name
            );
        }
    }
}

/// FOGRA39→Lab D50 при 1 МиБ: копия профиля (1 052 608 байт) лежит в
/// контексте преобразования — `Limit`.
#[test]
fn profile_copy_counts_in_transform_budget() {
    let limits = Limits {
        max_memory: 1 << 20,
        ..Limits::default()
    };
    let fogra = Profile::from_bytes(&fixture("ISOcoated_v2_bas.ICC"), &Limits::default()).unwrap();
    let options = Options {
        precalc: Precalc::Default,
        black_point_compensation: false,
        ..Options::default()
    };
    let err = Transform::new(
        &fogra,
        Model::Cmyk,
        &Profile::lab_d50(),
        Model::Lab,
        &options,
        &limits,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
}

/// Профиль ICC v2 `prtr` CMYK→Lab с одним тегом A2B0 типа `mft2` (lut16):
/// 4 входа, 3 выхода, сетка `grid`; входные таблицы (по 2 значения) есть,
/// CLUT и выходных таблиц нет (З6).
fn empty_lut16_profile(grid: u8) -> Vec<u8> {
    let mut tag = Vec::new();
    tag.extend_from_slice(b"mft2");
    tag.extend_from_slice(&[0; 4]);
    tag.extend_from_slice(&[4, 3, grid, 0]);
    for i in 0..9 {
        let v: u32 = if i % 4 == 0 { 0x0001_0000 } else { 0 };
        tag.extend_from_slice(&v.to_be_bytes());
    }
    tag.extend_from_slice(&2u16.to_be_bytes());
    tag.extend_from_slice(&2u16.to_be_bytes());
    for _ in 0..4 {
        tag.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF]);
    }
    let offset = 128 + 4 + 12;
    let size = offset + tag.len();
    let mut p = vec![0u8; 128];
    p[0..4].copy_from_slice(&u32::try_from(size).unwrap().to_be_bytes());
    p[8..12].copy_from_slice(&0x0210_0000u32.to_be_bytes());
    p[12..16].copy_from_slice(b"prtr");
    p[16..20].copy_from_slice(b"CMYK");
    p[20..24].copy_from_slice(b"Lab ");
    p[36..40].copy_from_slice(b"acsp");
    // Освещение D50 в s15Fixed16: 0,9642; 1,0; 0,8249.
    p[68..72].copy_from_slice(&0x0000_F6D6u32.to_be_bytes());
    p[72..76].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    p[76..80].copy_from_slice(&0x0000_D32Du32.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(b"A2B0");
    p.extend_from_slice(&u32::try_from(offset).unwrap().to_be_bytes());
    p.extend_from_slice(&u32::try_from(tag.len()).unwrap().to_be_bytes());
    p.extend_from_slice(&tag);
    p
}

/// `lut16` с сеткой 85 без данных (CLUT заявлен на 313 МБ): `Err`, пик RSS < 64 МБ.
#[test]
#[ignore = "пик RSS: бинарник --release под /usr/bin/time -l"]
fn bomb_lut16_without_data_is_err() {
    let bytes = empty_lut16_profile(85);
    let lab = Profile::lab_d50();
    let result = Profile::from_bytes(&bytes, &Limits::default()).and_then(|p| {
        Transform::new(
            &p,
            Model::Cmyk,
            &lab,
            Model::Lab,
            &DEFAULT_NO_BPC,
            &Limits::default(),
        )
    });
    let err = result.unwrap_err();
    eprintln!("bomb_lut16_without_data_is_err: {err}");
}

/// FOGRA39→FOGRA39 `High`: при 1 МиБ — `Limit`, при бюджете по умолчанию — `Ok`.
#[test]
fn transform_budget_limits_creation() {
    let fogra = profile(FOGRA39);
    let options = Options {
        black_point_compensation: false,
        ..Options::default()
    };
    let small = Limits {
        max_memory: 1 << 20,
        ..Limits::default()
    };
    let err =
        Transform::new(&fogra, Model::Cmyk, &fogra, Model::Cmyk, &options, &small).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    Transform::new(
        &fogra,
        Model::Cmyk,
        &fogra,
        Model::Cmyk,
        &options,
        &Limits::default(),
    )
    .unwrap();
}

/// FOGRA39→FOGRA39 `High`+BPC при 4 МиБ: плагин отказал, а lcms2 собрал
/// преобразование с другим выходом (З9) — фасад отвечает `Limit`.
#[test]
fn refused_allocation_is_limit_even_if_built() {
    let fogra = profile(FOGRA39);
    let options = Options::default();
    let limits = Limits {
        max_memory: 4 << 20,
        ..Limits::default()
    };
    match Transform::new(&fogra, Model::Cmyk, &fogra, Model::Cmyk, &options, &limits) {
        Err(e) => assert_eq!(e.kind, ErrorKind::Limit, "{e}"),
        Ok(t) => {
            let pair = &PAIRS[2];
            let data = input(Model::Cmyk);
            let mut out = vec![0u16; data.len()];
            t.apply(&data, &mut out).unwrap();
            let full = run(pair, &options, &Limits::default(), &data);
            panic!(
                "Ok вместо Limit; выход {} выходу при бюджете по умолчанию",
                if out == full {
                    "равен"
                } else {
                    "не равен"
                }
            );
        }
    }
}

/// `Transform::memory()` = m: m ≤ бюджета; у FOGRA39→FOGRA39 `High` m не
/// меньше CLUT 23⁴·4·2 = 2 238 728 байт (З9); с бюджетом m − 1 — `Limit`.
#[test]
fn transform_memory_is_live_pool() {
    let limits = Limits::default();
    let options = Options::default();
    for pair in &PAIRS {
        let src = profile(pair.src);
        let dst = profile(pair.dst);
        let t = Transform::new(
            &src,
            pair.src_model,
            &dst,
            pair.dst_model,
            &options,
            &limits,
        )
        .unwrap();
        let m = t.memory();
        assert!(m > 0 && m <= limits.max_memory, "{}: {m}", pair.name);
        if pair.name == "fogra39-fogra39" {
            assert!(m >= 23usize.pow(4) * 4 * 2, "{}: {m}", pair.name);
        }
        let tight = Limits {
            max_memory: m - 1,
            ..limits
        };
        let err = Transform::new(&src, pair.src_model, &dst, pair.dst_model, &options, &tight)
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit, "{}: {err}", pair.name);
        eprintln!("transform_memory_is_live_pool: {} — {m} байт", pair.name);
    }
}

#[test]
fn long_profile_is_limit_before_lcms() {
    let limits = Limits {
        max_profile_bytes: 1000,
        ..Limits::default()
    };
    let err = Profile::from_bytes(&fixture("sRGB.icc"), &limits).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert!(err.message.contains("exceeds the limit"), "{err}");
}

#[test]
fn bad_calls_are_usage() {
    let zero = Limits {
        max_memory: 0,
        ..Limits::default()
    };
    let srgb = fixture("sRGB.icc");
    assert_eq!(
        Profile::from_bytes(&srgb, &zero).unwrap_err().kind,
        ErrorKind::Usage
    );
    let p = profile(SRGB);
    let lab = Profile::lab_d50();
    let options = Options::default();
    let err = Transform::new(&p, Model::Rgb, &lab, Model::Lab, &options, &zero).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Usage);
    // Модель не согласна с профилем: cmsERROR_COLORSPACE_CHECK.
    let err = Transform::new(
        &p,
        Model::Cmyk,
        &lab,
        Model::Lab,
        &options,
        &Limits::default(),
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Usage, "{err}");
    // Длины буферов.
    let t = Transform::new(
        &p,
        Model::Rgb,
        &lab,
        Model::Lab,
        &options,
        &Limits::default(),
    )
    .unwrap();
    let mut out = vec![0u16; 6];
    assert_eq!(
        t.apply(&[0; 5], &mut out).unwrap_err().kind,
        ErrorKind::Usage
    );
    assert_eq!(
        t.apply(&[0; 9], &mut out).unwrap_err().kind,
        ErrorKind::Usage
    );
    t.apply(&[0; 6], &mut out).unwrap();
}

/// Ревью диффа, п. 2: при малом бюджете lcms2 2.19.1 получает `NULL` в
/// выделениях без проверки (`cmserr.c:592`, `cmslut.c:352`) и падал (SIGSEGV
/// при 3 979 и 38 362 байт). Резерв плагина для мелких запросов закрывает эти
/// места: на каждом бюджете 1…64 КиБ итог — `Ok` или `Limit`.
#[test]
fn small_budgets_are_ok_or_limit() {
    const TOP: usize = 64 << 10;
    const WORKERS: usize = 8;
    let srgb = fixture("sRGB.icc");
    let src = profile(SRGB);
    let lab = Profile::lab_d50();
    let option_sets = [Options::default(), DEFAULT_NO_BPC];
    let counts = std::sync::Mutex::new([0usize; 3]);
    std::thread::scope(|s| {
        for worker in 0..WORKERS {
            let (srgb, src, lab, option_sets, counts) = (&srgb, &src, &lab, &option_sets, &counts);
            s.spawn(move || {
                let mut local = [0usize; 3];
                for budget in (1 + worker..=TOP).step_by(WORKERS) {
                    let limits = Limits {
                        max_memory: budget,
                        ..Limits::default()
                    };
                    match Profile::from_bytes(srgb, &limits) {
                        Ok(_) => local[0] += 1,
                        Err(e) => assert_eq!(e.kind, ErrorKind::Limit, "from_bytes, {budget}: {e}"),
                    }
                    for options in option_sets {
                        match Transform::new(src, Model::Rgb, lab, Model::Lab, options, &limits) {
                            Ok(_) => local[1] += 1,
                            Err(e) => {
                                assert_eq!(
                                    e.kind,
                                    ErrorKind::Limit,
                                    "sRGB → Lab D50, {budget}: {e}"
                                );
                                local[2] += 1;
                            }
                        }
                    }
                }
                let mut all = counts.lock().unwrap();
                for (a, l) in all.iter_mut().zip(local) {
                    *a += l;
                }
            });
        }
    });
    let [profiles, built, refused] = *counts.lock().unwrap();
    eprintln!(
        "small_budgets_are_ok_or_limit: профиль открылся при {profiles} бюджетах из {TOP}; \
         преобразований {built}, отказов Limit {refused}"
    );
}
