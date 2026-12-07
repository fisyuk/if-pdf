//! Сверка с выходом gs 10.08.0 (бриф S1-56, П1, шаг 5): размеры и отсчёты понижения —
//! против фикстур `tests/fixtures/downsample/` (всегда); фикстуры — против живого gs, если
//! `gsref` нашёл эталонную сборку (иначе пропуск с сообщением). Входы и формат —
//! `examples/gs_fixtures.rs` (модуль `synth`).

#[allow(dead_code)]
#[path = "../examples/gs_fixtures.rs"]
mod example;

use example::synth::{self, Fixture};
use ifpdf_image::Limits;
use ifpdf_image::resample::{Kind, Resampler, plan, ppi};

fn fixtures() -> Vec<(String, Fixture)> {
    let mut out: Vec<(String, Fixture)> = std::fs::read_dir(synth::folder())
        .expect("папка фикстур")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".fix") && !name.starts_with("dct_"))
        .map(|name| {
            let bytes = std::fs::read(synth::folder().join(&name)).expect("фикстура");
            (name, Fixture::parse(&bytes).expect("шапка фикстуры"))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn kind(name: &str) -> Kind {
    match name {
        "Subsample" => Kind::Subsample,
        "Average" => Kind::Average,
        _ => Kind::Bicubic,
    }
}

/// Наш итог по случаю фикстуры: размер и отсчёты.
fn ours(fixture: &Fixture) -> (u32, u32, Vec<u8>) {
    let case: Vec<&str> = fixture
        .field("случай")
        .expect("случай")
        .split(' ')
        .collect();
    let input = synth::input(case[0]).expect("вход");
    assert_eq!(
        Some(input.sha256().as_str()),
        fixture.field("вход sha256"),
        "вход {} не тот, что у фикстуры",
        case[0]
    );
    let side: f64 = case[1].parse().expect("сторона");
    let threshold: f64 = case[3].parse().expect("порог");
    let (w, h) = (input.width, input.height);
    let size = plan(
        w,
        h,
        ppi(synth::matrix(side), w, h),
        72.0,
        threshold,
        kind(case[2]),
    )
    .expect("понижается");
    let n = input.space.components();
    let mut resampler =
        Resampler::new(w, h, n, 8, &size, None, &Limits::default()).expect("фильтр");
    let mut out = Vec::new();
    for row in input.pixels.chunks(w as usize * usize::from(n)) {
        resampler
            .push(row, &mut |_, r| out.extend_from_slice(r))
            .expect("строка");
    }
    resampler.finish().expect("все строки");
    let (ow, oh, _) = resampler.output();
    (ow, oh, out)
}

/// Размеры — как у gs на всех случаях; отсчёты: Subsample, Average и Bicubic — побайтно
/// (δ = 0: описание `research/24` §10.5–§10.7 точное).
#[test]
fn downsample_matches_gs() {
    let all = fixtures();
    assert!(all.len() >= 60, "фикстур {}", all.len());
    let mut worst = 0u8;
    for (name, fixture) in &all {
        let out: Vec<u32> = fixture
            .field("выход")
            .expect("выход")
            .split(' ')
            .take(4)
            .map(|v| v.parse().expect("число"))
            .collect();
        let (w, h, samples) = ours(fixture);
        assert_eq!((w, h), (out[0], out[1]), "{name}: размер");
        assert_eq!(samples.len(), fixture.data.len(), "{name}: длина");
        let delta = samples
            .iter()
            .zip(&fixture.data)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        worst = worst.max(delta);
        assert_eq!(delta, 0, "{name}: наибольшее |Δ| {delta}");
    }
    println!("фикстур {}, наибольшее |Δ| {worst}", all.len());
}

/// Фикстуры — тот же выход, что у живого gs 10.08.0 сейчас (если gs найден): выборка
/// понижения, все DCT и выбор фильтра (`auto.txt`, `auto_low.txt`).
#[test]
fn fixtures_match_live_gs() {
    let gs = match synth::reference_gs() {
        Ok(gs) => gs,
        Err(error) => {
            println!("пропуск живой сверки: эталонный gs не найден или не тот: {error}");
            return;
        }
    };
    let dir = std::env::temp_dir().join(format!("s156-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("папка");
    // Выборка: по случаю на тип и по нецелому f — сверка того, что фикстуры не устарели.
    for case in synth::cases().iter().step_by(7) {
        let fresh = synth::downsample(&gs, &dir, case).expect("gs");
        let stored = std::fs::read(synth::folder().join(case.file())).expect("фикстура");
        assert_eq!(
            Fixture::parse(&stored).as_ref(),
            Some(&fresh),
            "{}",
            case.file()
        );
    }
    for name in synth::DCT {
        let fresh = synth::dct(&gs, &dir, name).expect("gs");
        let stored =
            std::fs::read(synth::folder().join(format!("dct_{name}.fix"))).expect("фикстура");
        assert_eq!(Fixture::parse(&stored).as_ref(), Some(&fresh), "dct_{name}");
    }
    let auto = std::fs::read_to_string(synth::folder().join("auto.txt")).expect("auto.txt");
    for name in synth::AUTO {
        let fresh = synth::auto(&gs, &dir, name).expect("gs");
        assert!(auto.lines().any(|l| l == fresh), "auto.txt: {fresh}");
    }
    let low = std::fs::read_to_string(synth::folder().join("auto_low.txt")).expect("auto_low.txt");
    for name in synth::AUTO_LOW {
        let fresh = synth::auto_low(&gs, &dir, name).expect("gs");
        assert!(low.lines().any(|l| l == fresh), "auto_low.txt: {fresh}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
