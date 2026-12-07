//! A4: библиотека с gs. Синтетика строится здесь, кеш и хранилище входов — во временной
//! папке. Вне macOS и при `PDFE_GSREF_SKIP=1` тесты пропускаются со строкой в stderr.
mod common;

use std::fs;
use std::process::Command;

use common::*;
use gsref::read::{self, Gray};
use gsref::{
    COMPOSITE, Cache, Device, Options, Recipe, RefError, Rendered, Samples, Thresholds, Verdict,
    compare, reference, reference_full,
};

fn plate<'a>(rendered: &'a Rendered, name: &[u8]) -> &'a Samples {
    &rendered
        .plates
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("нет пластины {}", String::from_utf8_lossy(name)))
        .ink
}

fn names(rendered: &Rendered) -> Vec<Vec<u8>> {
    rendered.plates.iter().map(|p| p.name.clone()).collect()
}

fn no_reference(result: Result<(Rendered, bool), RefError>) -> &'static str {
    match result {
        Err(RefError::NoReference { code, .. }) => code,
        Err(RefError::Cache(e)) => panic!("ошибка кеша: {e}"),
        Ok(_) => panic!("эталон построен"),
    }
}

const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// З1: суффиксы, `Yellow` как процессная, `%`, `/`, UTF-8.
#[test]
fn spot_names() {
    if !gs_ready("spot_names") {
        return;
    }
    let temp = Temp::new("names");
    let spots: [&[u8]; 8] = [
        b"PANTONE 185 C",
        b"Die",
        b"Yellow",
        b"a/b",
        "Ä".as_bytes(),
        b"Cut%1",
        b"BLACK",
        b"cyan",
    ];
    let mut content = String::from("0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n");
    for k in 0..spots.len() {
        content.push_str(&spot_rect(k, 0.5, 40 + 7 * k as u32, 0, 7, 100));
    }
    let input = input(&temp, "spots", &pdf(&[&content], 100, 100, &spots));
    let cache = cache(&temp, Options::default());
    let (rendered, complaint) =
        reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    assert!(!complaint);
    let mut expected: Vec<Vec<u8>> = PROCESS.iter().map(|p| p.to_vec()).collect();
    for spot in spots.iter().filter(|s| **s != b"Yellow") {
        expected.push(spot.to_vec());
    }
    assert_eq!(names(&rendered), expected);
    // Плашка `Yellow` легла на процессную: тон 0,5 даёт краску на пластине Yellow.
    let Samples::U8(yellow) = plate(&rendered, b"Yellow") else {
        panic!()
    };
    assert!(yellow.contains(&128) || yellow.contains(&127));
    // Суффиксы в именах файлов: `BLACK` — номер 5, `cyan` — номер 6.
    let dir = cache.entry_dir(&input, 1, &Recipe::new(Device::Tiffsep, 72));
    for file in [
        "p1(BLACK5).tif",
        "p1(cyan6).tif",
        "p1(a%2Fb).tif",
        "p1(%C3%84).tif",
        "p1(Cut%251).tif",
    ] {
        assert!(dir.join(file).is_file(), "{file}");
    }
}

/// `YELLOW`/`YELLOW0` и `Die`/`DIE` — том без учёта регистра теряет пластину: `gs.inks`.
#[test]
fn case_collisions() {
    if !gs_ready("case_collisions") {
        return;
    }
    let temp = Temp::new("collide");
    let cache = cache(&temp, Options::default());
    for (name, spots) in [
        ("yellow", [b"YELLOW".as_slice(), b"YELLOW0"]),
        ("die", [b"Die".as_slice(), b"DIE"]),
    ] {
        let content = format!(
            "{}{}",
            spot_rect(0, 1.0, 0, 0, 10, 10),
            spot_rect(1, 1.0, 20, 0, 10, 10)
        );
        let input = input(&temp, name, &pdf(&[&content], 50, 50, &spots));
        let result = reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72));
        assert_eq!(no_reference(result), "gs.inks", "{name}");
    }
}

/// Плашки с `"` и переводом строки в имени и с хвостом записи `%%SeparationColor` в
/// имени — список разобран верно, пластины найдены (З1).
#[test]
fn quote_and_newline_in_name() {
    if !gs_ready("quote_and_newline_in_name") {
        return;
    }
    let temp = Temp::new("quote");
    let first: &[u8] = b"a\"b\nc";
    let second: &[u8] = b"x\" 100% ink = 0 0 0 0 CMYK";
    let content = format!(
        "{}{}",
        spot_rect(0, 1.0, 0, 0, 10, 10),
        spot_rect(1, 0.5, 20, 0, 10, 10)
    );
    let input = input(&temp, "quote", &pdf(&[&content], 50, 50, &[first, second]));
    let cache = cache(&temp, Options::default());
    let (rendered, _) = reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    let mut expected: Vec<Vec<u8>> = PROCESS.iter().map(|p| p.to_vec()).collect();
    expected.push(first.to_vec());
    expected.push(second.to_vec());
    assert_eq!(names(&rendered), expected);
    let Samples::U8(ink) = plate(&rendered, first) else {
        panic!()
    };
    assert_eq!(ink.iter().filter(|&&v| v == 255).count(), 100);
    let Samples::U8(ink) = plate(&rendered, second) else {
        panic!()
    };
    assert_eq!(ink.iter().filter(|&&v| v == 128 || v == 127).count(), 100);
}

/// Имя из 50 букв `Ж`: имя файла длиннее 255 байт — `gs.error`, не кешируется.
#[test]
fn long_name_is_error() {
    if !gs_ready("long_name_is_error") {
        return;
    }
    let temp = Temp::new("long");
    let name = "Ж".repeat(50);
    let input = input(
        &temp,
        "long",
        &pdf(
            &[&spot_rect(0, 1.0, 0, 0, 10, 10)],
            50,
            50,
            &[name.as_bytes()],
        ),
    );
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    assert_eq!(
        no_reference(reference(&cache, &input, 1, &recipe)),
        "gs.error"
    );
    assert!(!cache.entry_dir(&input, 1, &recipe).exists());
    assert_eq!(
        no_reference(reference(&cache, &input, 1, &recipe)),
        "gs.error"
    );
    assert_eq!(cache.stats().gs_runs, 2);
}

fn many_spots(temp: &Temp, count: usize) -> gsref::Input {
    let names: Vec<String> = (1..=count).map(|k| format!("S{k}")).collect();
    let refs: Vec<&[u8]> = names.iter().map(|n| n.as_bytes()).collect();
    let mut content = String::new();
    for k in 0..count {
        content.push_str(&spot_rect(
            k,
            1.0,
            (k as u32 % 10) * 10,
            (k as u32 / 10) * 10,
            10,
            10,
        ));
    }
    input(
        temp,
        &format!("spots{count}"),
        &pdf(&[&content], 100, 100, &refs),
    )
}

/// 11 нарисованных плашек — 11 пластин; 61 — `gs.spots` (предел `-dMaxSpots=60`).
#[test]
fn spot_limit() {
    if !gs_ready("spot_limit") {
        return;
    }
    let temp = Temp::new("limit");
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let (eleven, _) = reference(&cache, &many_spots(&temp, 11), 1, &recipe).unwrap();
    assert_eq!(eleven.plates.len(), 4 + 11);
    for k in 1..=11 {
        let Samples::U8(ink) = plate(&eleven, format!("S{k}").as_bytes()) else {
            panic!()
        };
        assert_eq!(ink.iter().filter(|&&v| v == 255).count(), 100, "S{k}");
    }
    let sixty_one = many_spots(&temp, 61);
    assert_eq!(
        no_reference(reference(&cache, &sixty_one, 1, &recipe)),
        "gs.spots"
    );
    let wide = Recipe::new(Device::Psdcmyk16, 72);
    assert_eq!(
        no_reference(reference(&cache, &sixty_one, 1, &wide)),
        "gs.spots"
    );
}

/// Страница 5 из 2 — `gs.nopage`; ширина 524 293 pt — `gs.exit`. Оба кешируются и
/// читаются без запуска gs.
#[test]
fn stable_refusals_are_cached() {
    if !gs_ready("stable_refusals_are_cached") {
        return;
    }
    let temp = Temp::new("refusals");
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let two = input(
        &temp,
        "two",
        &pdf(
            &["0 0 0 1 k 0 0 5 5 re f\n", "0 1 0 0 k 0 0 5 5 re f\n"],
            50,
            50,
            &[],
        ),
    );
    let wide = input(
        &temp,
        "wide",
        &pdf(&["0 0 0 1 k 0 0 5 5 re f\n"], 524_293, 10, &[]),
    );
    assert_eq!(
        no_reference(reference(&cache, &two, 5, &recipe)),
        "gs.nopage"
    );
    assert_eq!(
        no_reference(reference(&cache, &wide, 1, &recipe)),
        "gs.exit"
    );
    assert_eq!(cache.stats().gs_runs, 2);
    assert_eq!(
        no_reference(reference(&cache, &two, 5, &recipe)),
        "gs.nopage"
    );
    assert_eq!(
        no_reference(reference(&cache, &wide, 1, &recipe)),
        "gs.exit"
    );
    assert_eq!(cache.stats().gs_runs, 2);
    assert_eq!(cache.stats().hits, 2);
    // В записи отказа — только index.txt.
    let dir = cache.entry_dir(&two, 5, &recipe);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert!(dir.join("index.txt").is_file());
}

/// PSD: плашка объявлена в `/Resources` страницы, но не нарисована — канал с пустым
/// именем пропускается.
#[test]
fn psd_declared_spot_is_skipped() {
    if !gs_ready("psd_declared_spot_is_skipped") {
        return;
    }
    let temp = Temp::new("psd");
    let input = input(
        &temp,
        "declared",
        &pdf(
            &[&spot_rect(0, 0.5, 0, 0, 10, 10)],
            50,
            50,
            &[b"Die", b"Unused"],
        ),
    );
    let cache = cache(&temp, Options::default());
    let (rendered, _) = reference(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    let mut expected: Vec<Vec<u8>> = PROCESS.iter().map(|p| p.to_vec()).collect();
    expected.push(b"Die".to_vec());
    assert_eq!(names(&rendered), expected);
    // Плашка 0,5: в файле 32768 (З3), краска 65535 − 32768.
    let Samples::U16(die) = plate(&rendered, b"Die") else {
        panic!()
    };
    assert_eq!(die.iter().filter(|&&v| v == 32767).count(), 100);
    // В кеше — `p1.psd.gz` и index.txt.
    let dir = cache.entry_dir(&input, 1, &Recipe::new(Device::Psdcmyk16, 72));
    assert!(dir.join("p1.psd.gz").is_file() && !dir.join("p1.psd").exists());
    // Повторное чтение из кеша даёт тот же растр.
    let (again, _) = reference(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    assert_eq!(again, rendered);
    assert_eq!(cache.stats().hits, 1);
}

/// Рампа З3: `tiffsep` = `psdcmyk16 >> 8` по каждой пластине — два читателя согласны.
#[test]
fn ramp_eight_equals_sixteen_shifted() {
    if !gs_ready("ramp_eight_equals_sixteen_shifted") {
        return;
    }
    let temp = Temp::new("ramp");
    let mut content = String::new();
    for i in 0..300 {
        content.push_str(&format!(
            "{:.6} 0 0 0 k {i} 0 1 50 re f\n",
            i as f64 / 299.0
        ));
    }
    for i in 0..300 {
        content.push_str(&format!(
            "/CS0 cs {:.6} scn {i} 50 1 50 re f\n",
            i as f64 / 299.0
        ));
    }
    let input = input(&temp, "ramp", &pdf(&[&content], 300, 100, &[b"Die"]));
    let cache = cache(&temp, Options::default());
    let (eight, _) = reference(&cache, &input, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    let (sixteen, _) = reference(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    assert_eq!(names(&eight), names(&sixteen));
    assert_eq!((eight.width, eight.height), (sixteen.width, sixteen.height));
    for name in names(&eight) {
        let (Samples::U8(a), Samples::U16(b)) = (plate(&eight, &name), plate(&sixteen, &name))
        else {
            panic!()
        };
        let shifted: Vec<u8> = b.iter().map(|&v| (v >> 8) as u8).collect();
        assert_eq!(a, &shifted, "{}", String::from_utf8_lossy(&name));
    }
    // Рампа не пустая: 300 разных тонов на Cyan.
    let Samples::U8(cyan) = plate(&eight, b"Cyan") else {
        panic!()
    };
    let mut tones = cyan.clone();
    tones.sort();
    tones.dedup();
    assert!(tones.len() > 200);
}

/// LZW `tiffsep` = `-sCompression=none` на той же странице.
#[test]
fn lzw_equals_uncompressed() {
    if !gs_ready("lzw_equals_uncompressed") {
        return;
    }
    let temp = Temp::new("lzw");
    let mut content =
        String::from("0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n0 0 0 1 K 3 w 0 0 m 100 100 l S\n");
    content.push_str(&spot_rect(0, 0.3, 50, 10, 30, 70));
    let input = input(&temp, "lzw", &pdf(&[&content], 100, 100, &[b"Die"]));
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 150);
    let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
    let raw = temp.path("raw");
    fs::create_dir_all(&raw).unwrap();
    let status = Command::new(GS)
        .args(recipe.gs_args())
        .args(["-dFirstPage=1", "-dLastPage=1", "-sCompression=none"])
        .arg(format!("-sOutputFile={}/p%d.tif", raw.display()))
        .arg(&input.path)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(status.status.success());
    for (file, name) in [
        ("p1(Cyan).tif", b"Cyan".as_slice()),
        ("p1(Black).tif", b"Black"),
        ("p1(Die).tif", b"Die"),
    ] {
        let Gray { ink, .. } = read::tiff(&fs::read(raw.join(file)).unwrap(), 1 << 30).unwrap();
        assert_eq!(&ink, plate(&rendered, name), "{file}");
    }
}

/// Два построения в два кеша побайтно равны; у пластины нет тега 306 (`DateTime`);
/// в `p<N>` — только файлы gs и `index.txt`.
#[test]
fn builds_repeat_byte_for_byte() {
    if !gs_ready("builds_repeat_byte_for_byte") {
        return;
    }
    let temp = Temp::new("repeat");
    let content = format!(
        "0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n{}",
        spot_rect(0, 0.7, 50, 0, 10, 100)
    );
    let input = input(&temp, "repeat", &pdf(&[&content], 100, 100, &[b"Die"]));
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let first = Cache::open_in(&temp, "one");
    let second = Cache::open_in(&temp, "two");
    reference(&first, &input, 1, &recipe).unwrap();
    reference(&second, &input, 1, &recipe).unwrap();
    let a = first.entry_dir(&input, 1, &recipe);
    let b = second.entry_dir(&input, 1, &recipe);
    let mut listing: Vec<String> = fs::read_dir(&a)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    listing.sort();
    assert_eq!(
        listing,
        [
            "index.txt",
            "p1(Black).tif",
            "p1(Cyan).tif",
            "p1(Die).tif",
            "p1(Magenta).tif",
            "p1(Yellow).tif",
            "p1.tif"
        ]
    );
    for name in &listing {
        assert!(a.join(name).is_file());
        assert_eq!(
            fs::read(a.join(name)).unwrap(),
            fs::read(b.join(name)).unwrap(),
            "{name}"
        );
        if name.ends_with(".tif") {
            let tags = read::tiff_tag_ids(&fs::read(a.join(name)).unwrap()).unwrap();
            assert!(!tags.contains(&306), "{name}: тег DateTime");
        }
    }
    // Во временной папке кеша ничего не осталось.
    assert_eq!(fs::read_dir(temp.path("one/tmp")).unwrap().count(), 0);
}

trait OpenIn {
    fn open_in(temp: &Temp, name: &str) -> Self;
}

impl OpenIn for gsref::Cache {
    fn open_in(temp: &Temp, name: &str) -> Self {
        gsref::Cache::open(
            &temp.path(name),
            std::path::Path::new(GS),
            Options::default(),
        )
        .unwrap()
    }
}

/// Невстроенный `Arial` = `Helvetica`: держит `-dNONATIVEFONTMAP` (З5). `Times-Roman`
/// даёт другой растр — сравнение не слепое.
#[test]
fn unembedded_fonts_use_gs_substitutes() {
    if !gs_ready("unembedded_fonts_use_gs_substitutes") {
        return;
    }
    let temp = Temp::new("fonts");
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let black = |base: &str| {
        let input = input(&temp, base, &font_pdf(base));
        let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
        plate(&rendered, b"Black").clone()
    };
    let helvetica = black("Helvetica");
    assert_eq!(black("Arial"), helvetica);
    assert_ne!(black("Times-Roman"), helvetica);
}

/// `broken_info.pdf`: эталон есть, жалоба gs — да; `Producer` в кеш не попадает.
#[test]
fn complaint_without_text() {
    if !gs_ready("complaint_without_text") {
        return;
    }
    let temp = Temp::new("info");
    let input = input(&temp, "broken", &broken_info_pdf());
    let cache = cache(&temp, Options::default());
    for device in [Device::Tiffsep, Device::Psdcmyk16, Device::Png16m] {
        let (_, complaint) = reference(&cache, &input, 1, &Recipe::new(device, 72)).unwrap();
        assert!(complaint, "{device:?}");
    }
    let clean = input_clean(&temp);
    let (_, complaint) = reference(&cache, &clean, 1, &Recipe::new(Device::Tiffsep, 72)).unwrap();
    assert!(!complaint);
    for word in ["producer", "secret", "title"] {
        assert_eq!(any_file_contains(&temp.path("cache"), word), None, "{word}");
    }
}

fn input_clean(temp: &Temp) -> gsref::Input {
    input(
        temp,
        "clean",
        &pdf(&["0 0 0 1 k 10 10 20 20 re f\n"], 100, 100, &[]),
    )
}

/// После `--rebuild` подменённый `index.txt` заменён; без него — прочитан как есть.
#[test]
fn rebuild_replaces_entry() {
    if !gs_ready("rebuild_replaces_entry") {
        return;
    }
    let temp = Temp::new("rebuild");
    let input = input_clean(&temp);
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let cache = cache(&temp, Options::default());
    reference(&cache, &input, 1, &recipe).unwrap();
    let index = cache.entry_dir(&input, 1, &recipe).join("index.txt");
    let original = fs::read_to_string(&index).unwrap();
    assert!(original.contains("complaint=0"));
    fs::write(&index, original.replace("complaint=0", "complaint=1")).unwrap();
    let (_, complaint) = reference(&cache, &input, 1, &recipe).unwrap();
    assert!(complaint, "без --rebuild запись читается как есть");
    let rebuild = common::cache(
        &temp,
        Options {
            rebuild: true,
            ..Options::default()
        },
    );
    let (_, complaint) = reference(&rebuild, &input, 1, &recipe).unwrap();
    assert!(!complaint);
    // После `--rebuild` во временной папке кеша не остаётся ни `old`, ни её родителя.
    assert_eq!(fs::read_dir(temp.path("cache/tmp")).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(&index).unwrap(), original);
    assert_eq!(rebuild.stats().gs_runs, 1);
    // Подменённый файл пластины — ошибка кеша, не «нет эталона».
    let black = cache.entry_dir(&input, 1, &recipe).join("p1(Black).tif");
    let mut bytes = fs::read(&black).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(&black, bytes).unwrap();
    assert!(matches!(
        reference(&cache, &input, 1, &recipe),
        Err(RefError::Cache(_))
    ));
}

/// Папка убитого прогона с тем же pid (`tmp/<pid>-<n>/out/p1(Stale).tif`) не подменяет
/// эталон: временная папка всегда создаётся пустой.
#[test]
fn stale_scratch_is_not_reused() {
    if !gs_ready("stale_scratch_is_not_reused") {
        return;
    }
    let temp = Temp::new("stale");
    let input = input_clean(&temp);
    let cache = cache(&temp, Options::default());
    for n in 0..32 {
        let out = temp.path(&format!("cache/tmp/{}-{n}/out", std::process::id()));
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("p1(Stale).tif"), b"stale").unwrap();
    }
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
    assert_eq!(names(&rendered), PROCESS.map(|p| p.to_vec()));
    let dir = cache.entry_dir(&input, 1, &recipe);
    assert!(!dir.join("p1(Stale).tif").exists());
}

/// Случайные многоугольники A4 (часть с кривыми), как `research/21` §1.7: 32-битный
/// линейный конгруэнтный датчик с зерном `seed`.
fn band_page(seed: u32) -> String {
    let mut state = seed;
    let mut next = move |range: f64| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(state >> 8) / f64::from(1u32 << 24) * range
    };
    let mut content = String::from("0 0 0 1 k\n");
    for polygon in 0..8 {
        let vertices = 3 + (next(8.0) as usize);
        content.push_str(&format!("{:.3} {:.3} m\n", next(595.0), next(842.0)));
        for _ in 1..vertices {
            if polygon % 2 == 0 {
                content.push_str(&format!(
                    "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
                    next(595.0),
                    next(842.0),
                    next(595.0),
                    next(842.0),
                    next(595.0),
                    next(842.0)
                ));
            } else {
                content.push_str(&format!("{:.3} {:.3} l\n", next(595.0), next(842.0)));
            }
        }
        content.push_str(if polygon % 3 == 0 { "h f*\n" } else { "h f\n" });
    }
    content
}

/// Р13 брифа S1-14: страница A4 при 300 dpi больше 10⁷ байт. Без `-dMaxBitmap` gs
/// рисует её полосами — растр иной, чем у рецепта; с ключом рецепта (2·10⁹ — кадр
/// A4 300 dpi, 0,56 ГБ, в нём целиком) и 10¹⁶ — один проход, растры равны.
#[test]
fn max_bitmap_draws_one_pass() {
    if !gs_ready("max_bitmap_draws_one_pass") {
        return;
    }
    let temp = Temp::new("bands");
    let input = input(&temp, "bands", &pdf(&[&band_page(3)], 595, 842, &[]));
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 300);
    assert!(
        recipe
            .gs_args()
            .iter()
            .any(|a| a == gsref::recipe::MAX_BITMAP)
    );
    let (rendered, _) = reference(&cache, &input, 1, &recipe).unwrap();
    let black = |key: Option<&str>| {
        let out = temp.path(&format!("raw-{}", key.unwrap_or("none")));
        fs::create_dir_all(&out).unwrap();
        let mut args: Vec<String> = recipe
            .gs_args()
            .into_iter()
            .filter(|a| a != gsref::recipe::MAX_BITMAP)
            .collect();
        args.extend(key.map(str::to_string));
        let status = Command::new(GS)
            .args(args)
            .args(["-dFirstPage=1", "-dLastPage=1"])
            .arg(format!("-sOutputFile={}/p%d.tif", out.display()))
            .arg(&input.path)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(status.status.success());
        read::tiff(&fs::read(out.join("p1(Black).tif")).unwrap(), 1 << 30)
            .unwrap()
            .ink
    };
    let one_pass = plate(&rendered, b"Black");
    assert_eq!(&black(Some("-dMaxBitmap=10000000000000000")), one_pass);
    let banded = black(None);
    let (Samples::U8(a), Samples::U8(b)) = (&banded, one_pass) else {
        panic!()
    };
    let differ = a.iter().zip(b).filter(|(x, y)| x != y).count();
    assert!(differ > 0, "полосы не изменили растр");
    eprintln!("max_bitmap_draws_one_pass: полосы — {differ} отсчётов иначе");
}

/// Сторона, которую прогон звать не должен.
struct Never;

impl gsref::side::Side for Never {
    fn name(&self) -> String {
        "never".into()
    }

    fn render(
        &self,
        _: &gsref::Input,
        _: u32,
        _: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        panic!("сторону не зовут: эталон gs полосами")
    }
}

/// Ревью диффа S1-18 шага 4, Н5: страница 4 000 × 4 000 pt при 72 dpi у `psdcmyk16` —
/// кадр 4 000² × 64 × 2 = 2,048·10⁹ байт больше `-dMaxBitmap`: gs рисует полосами,
/// прогон даёт итог «gs полосами» и сторону не зовёт. В отчёте — своя строка, «нет
/// эталона» — 0 (короткое повторное ревью, Н5).
#[test]
fn banded_reference_is_not_compared() {
    if !gs_ready("banded_reference_is_not_compared") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Outcome, Plan, execute};
    let temp = Temp::new("banded");
    let source = temp.path("src/big.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        &source,
        pdf(&["0 0 0 1 k 10 10 10 10 re f\n"], 4000, 4000, &[]),
    )
    .unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("big".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Psdcmyk16, 72)];
    assert!(Device::Psdcmyk16.banded(4000, 4000));
    let thresholds = gsref::Thresholds::default();
    let plan = Plan {
        cache: &cache,
        store: &store,
        rows: &rows,
        recipes: &recipes,
        side: Some(&Never),
        thresholds: &thresholds,
        jobs: 1,
        progress: None,
    };
    let pages = execute(&plan).unwrap();
    assert_eq!(pages[0].dpis[0].outcome, Outcome::Banded);
    assert_eq!(pages[0].dpis[0].verdict(), Some(gsref::Verdict::Banded));
    let meta = gsref::report::Meta {
        command: "run",
        side: Some("never".into()),
        manifest: [0; 32],
        warnings: Vec::new(),
        recipes: &recipes,
        thresholds: &thresholds,
        settings: serde_json::Map::new(),
    };
    let md = gsref::report::markdown(&meta, &pages, &gsref::report::Timing::default());
    assert!(md.contains("| gs полосами | 1 |\n"), "{md}");
    assert!(md.contains("| нет эталона | 0 |\n"), "{md}");
    assert!(
        md.contains("| gs полосами | `gs.bands @ 72 dpi` | 1 |\n"),
        "{md}"
    );
}

/// Сторона «эталон + 5 на Cyan» в квадрате 10 × 10 pt; `mask` — со своей маской на квадрате.
struct Plus5<'a> {
    cache: &'a Cache,
    mask: bool,
}

impl Plus5<'_> {
    fn raster(&self, input: &gsref::Input, page: u32, recipe: &Recipe) -> Rendered {
        let (mut rendered, _) = reference(self.cache, input, page, recipe).unwrap();
        let Some(Samples::U8(cyan)) = rendered
            .plates
            .iter_mut()
            .find(|p| p.name == b"Cyan")
            .map(|p| &mut p.ink)
        else {
            panic!("нет Cyan")
        };
        for v in cyan.iter_mut().filter(|v| **v > 0) {
            *v += 5;
        }
        rendered
    }
}

impl gsref::side::Side for Plus5<'_> {
    fn name(&self) -> String {
        "plus5".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        Ok(self.raster(input, page, recipe))
    }

    fn render_smooth(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>), gsref::side::Refusal> {
        let rendered = self.raster(input, page, recipe);
        if !self.mask {
            return Ok((rendered, None));
        }
        let mut smooth = gsref::Smooth::new(rendered.width, rendered.height);
        let Some(Samples::U8(cyan)) = rendered
            .plates
            .iter()
            .find(|p| p.name == b"Cyan")
            .map(|p| &p.ink)
        else {
            panic!("нет Cyan")
        };
        for (i, _) in cyan.iter().enumerate().filter(|(_, v)| **v > 0) {
            let (x, y) = (i as u32 % rendered.width, i as u32 / rendered.width);
            smooth.set(x, y, Some(gsref::Source::Shade));
        }
        Ok((rendered, Some(smooth)))
    }
}

/// S1-19, Р12: маска стороны доходит до сравнения в прогоне (`run::execute`). Квадрат
/// Cyan 0,5 с +5: с маской — «плавный цвет», «совпал с допуском»; без маски — настоящее.
#[test]
fn smooth_mask_reaches_compare() {
    if !gs_ready("smooth_mask_reaches_compare") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Outcome, Plan, execute};
    let temp = Temp::new("smooth");
    let source = temp.path("src/square.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        &source,
        pdf(&["0.5 0 0 0 k 10 10 10 10 re f\n"], 30, 30, &[]),
    )
    .unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("square".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Tiffsep, 72)];
    let thresholds = gsref::Thresholds::default();
    let outcome = |mask: bool| {
        let side = Plus5 {
            cache: &cache,
            mask,
        };
        let plan = Plan {
            cache: &cache,
            store: &store,
            rows: &rows,
            recipes: &recipes,
            side: Some(&side),
            thresholds: &thresholds,
            jobs: 1,
            progress: None,
        };
        let pages = execute(&plan).unwrap();
        match &pages[0].dpis[0].outcome {
            Outcome::Compared(results) => results.clone(),
            other => panic!("{other:?}"),
        }
    };
    let masked = outcome(true);
    let cyan = masked.units.iter().find(|u| u.name == b"Cyan").unwrap();
    assert_eq!(cyan.smooth.len(), 1);
    assert_eq!((cyan.smooth[0].smooth, cyan.real), (100, 0));
    assert_eq!(masked.verdict(), gsref::Verdict::Tolerance);
    let plain = outcome(false);
    let cyan = plain.units.iter().find(|u| u.name == b"Cyan").unwrap();
    assert!(cyan.smooth.is_empty() && cyan.real > 0);
    assert_eq!(plain.verdict(), gsref::Verdict::Divergence);
}

/// Р14 (S1-16): `reference_full` у `tiffsep` даёт композит `p1.tif` и числа
/// `%%SeparationColor`; из кеша — те же; `reference` и `psdcmyk16` композита не дают.
/// Те же файлы gs, разложенные стороной `dir` (`p.tif` — композит), совпадают с эталоном
/// и в единице `CMYK`.
#[test]
fn composite_and_colors_from_tiffsep() {
    if !gs_ready("composite_and_colors_from_tiffsep") {
        return;
    }
    let temp = Temp::new("composite");
    let mut content = String::from("0.2 0.4 0.6 0.8 k 0 0 40 100 re f\n");
    content.push_str(&spot_rect(0, 0.5, 30, 10, 40, 60));
    content.push_str(&spot_rect(1, 1.0, 60, 30, 30, 60));
    let spots: [&[u8]; 2] = [b"Die", b"Varnish"];
    let input = input(&temp, "composite", &pdf(&[&content], 100, 100, &spots));
    let cache = cache(&temp, Options::default());
    let recipe = Recipe::new(Device::Tiffsep, 72);
    let (plain, _) = reference(&cache, &input, 1, &recipe).unwrap();
    assert_eq!(plain.composite, None);
    let (full, _) = reference_full(&cache, &input, 1, &recipe).unwrap();
    assert_eq!(cache.stats().gs_runs, 1, "второй вызов — из кеша");
    assert_eq!(full.plates, plain.plates);
    let composite = full.composite.clone().expect("композит tiffsep");
    assert_eq!(
        (composite.width, composite.height),
        (full.width, full.height)
    );
    // Запасное обеих плашек — C1 [0 0.5 1 0]: число = ⌊⌊c·65535⌋·32760/65535 + ½⌋ (FACTS,
    // S1-16, З1).
    let frac = |c: f64| {
        let u = (c * 65535.0).floor();
        (u * 32760.0 / 65535.0 + 0.5).floor() as u16
    };
    let want = [frac(0.0), frac(0.5), frac(1.0), frac(0.0)];
    assert_eq!(composite.colors, vec![want; 2]);
    let dir = cache.entry_dir(&input, 1, &recipe);
    let index = fs::read_to_string(dir.join("index.txt")).unwrap();
    let line = format!("color {} {} {} {}\n", want[0], want[1], want[2], want[3]);
    assert_eq!(index.matches(&line).count(), 2, "{index}");
    // Новый кеш на тех же файлах: композит и числа читаются из index.txt.
    let again = Cache::open(
        &temp.path("cache"),
        std::path::Path::new(GS),
        Options::default(),
    )
    .unwrap();
    let (cached, _) = reference_full(&again, &input, 1, &recipe).unwrap();
    assert_eq!(again.stats().gs_runs, 0);
    assert_eq!(cached, full);
    // psdcmyk16 композита не даёт.
    let (psd, _) = reference_full(&cache, &input, 1, &Recipe::new(Device::Psdcmyk16, 72)).unwrap();
    assert_eq!(psd.composite, None);

    // Сторона `dir` из тех же файлов gs.
    let side = gsref::side::DirSide {
        root: temp.path("side"),
        max_pixels: 1 << 30,
    };
    let page = side.page_dir(&input, 1, &recipe);
    fs::create_dir_all(&page).unwrap();
    for (from, to) in [
        ("p1(Cyan).tif", "p(Cyan).tif"),
        ("p1(Magenta).tif", "p(Magenta).tif"),
        ("p1(Yellow).tif", "p(Yellow).tif"),
        ("p1(Black).tif", "p(Black).tif"),
        ("p1(Die).tif", "s1(Die).tif"),
        ("p1(Varnish).tif", "s2(Varnish).tif"),
        ("p1.tif", "p.tif"),
    ] {
        fs::copy(dir.join(from), page.join(to)).unwrap();
    }
    use gsref::side::Side;
    let rendered = side.render(&input, 1, &recipe).unwrap();
    assert_eq!(
        rendered.composite.as_ref().map(|c| &c.cmyk),
        Some(&composite.cmyk)
    );
    let results = compare(&rendered, &full, &Thresholds::default());
    let last = results.units.last().unwrap();
    assert_eq!(last.name, COMPOSITE);
    assert_eq!(last.diff, 0);
    assert_eq!(results.verdict(), Verdict::Match);
    // Тот же композит на один пиксель тяжелее — единица `CMYK` видит разницу.
    let mut heavier = rendered.clone();
    if let Some(c) = heavier.composite.as_mut() {
        let k = c.cmyk[3];
        c.cmyk[3] = if k < 128 { k + 40 } else { k - 40 };
    }
    let results = compare(&heavier, &full, &Thresholds::default());
    assert_eq!(results.units.last().unwrap().diff, 1);
}

/// Страница 220 × 40 с текстом «Hamburg» невстроенным CID-шрифтом (`UniJIS-UCS2-H`,
/// Adobe-Japan1, CIDFontType0 без программы).
fn cid_pdf() -> Vec<u8> {
    let content = b"BT /F1 24 Tf 5 10 Td <00480061006D0062007500720067> Tj ET";
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content);
    stream.extend_from_slice(b"\nendstream");
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 220 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream,
        b"<< /Type /Font /Subtype /Type0 /BaseFont /PDFETestGothic-W5-UniJIS-UCS2-H /Encoding /UniJIS-UCS2-H /DescendantFonts [6 0 R] >>".to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /PDFETestGothic-W5 /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >> /FontDescriptor 7 0 R /DW 600 >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /PDFETestGothic-W5 /Flags 4 /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>".to_vec(),
    ];
    assemble(&objects, "/Root 1 0 R", 0)
}

/// TTF подстановки CID в тесте — Liberation Sans карты движка (gs берёт у подстановки CID
/// только TrueType; знаки «Hamburg» в ней есть).
const CID_TTF: &[u8] =
    include_bytes!("../../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");

/// Сторона «двойник»: рендер — эталон gs с TTF подстановки CID (`poke` — один пиксель
/// пластины Black сдвинут на 1); в воротах — байты TTF (`twin`; без них — откат А6
/// «двойник снят») и имя CID-шрифта.
struct CidTwin<'a> {
    cache: &'a Cache,
    poke: bool,
    twin: bool,
}

impl CidTwin<'_> {
    fn raster(&self, input: &gsref::Input, page: u32, recipe: &Recipe) -> Rendered {
        let mut twin = recipe.clone();
        twin.cid_font = Some(gsref::fonts::CidFont::new(CID_TTF.into()));
        let (mut rendered, _) = reference_full(self.cache, input, page, &twin).unwrap();
        if self.poke {
            let black = rendered
                .plates
                .iter_mut()
                .find(|p| p.name == b"Black")
                .unwrap();
            let Samples::U8(ink) = &mut black.ink else {
                panic!("не 8 бит")
            };
            ink[0] = ink[0].wrapping_add(1);
        }
        rendered
    }
}

impl gsref::side::Side for CidTwin<'_> {
    fn name(&self) -> String {
        "cid-twin".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        Ok(self.raster(input, page, recipe))
    }

    fn render_standard(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>, gsref::side::ByStandard), gsref::side::Refusal>
    {
        let gate = gsref::side::ByStandard {
            cid_font: self.twin.then(|| CID_TTF.into()),
            cid_fonts: vec!["PDFETestGothic-W5".into()],
            ..Default::default()
        };
        Ok((self.raster(input, page, recipe), None, gate))
    }
}

/// Бриф S1-41, А5 (вторая часть), Р8: страница с подстановкой невстроенного CID-шрифта,
/// рендер стороны побайтно равен двойнику (gs с тем же TTF, `-sCIDFSubstFont`) — итог «по
/// решению»; та же страница с рендером, сдвинутым на 1 пиксель, — итог сравнения с
/// двойником. Двойник отличается от основного эталона (gs подставляет свой шрифт), его
/// ключ — другой; отчёт — раздел «По решению» с именем шрифта, `report.json` — код. Откат
/// А6 «двойник снят» (сторона не отдаёт байты TTF): двойника нет — итог основного сравнения.
#[test]
fn cid_twin_decision() {
    if !gs_ready("cid_twin_decision") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Plan, execute};
    let temp = Temp::new("cid-twin");
    let source = temp.path("src/cid.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, cid_pdf()).unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("cid".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Tiffsep, 72)];
    let thresholds = Thresholds::default();
    let run = |side: &CidTwin<'_>| {
        let plan = Plan {
            cache: &cache,
            store: &store,
            rows: &rows,
            recipes: &recipes,
            side: Some(side),
            thresholds: &thresholds,
            jobs: 1,
            progress: None,
        };
        execute(&plan).unwrap()
    };
    let exact = CidTwin {
        cache: &cache,
        poke: false,
        twin: true,
    };
    let pages = run(&exact);
    let dpi = &pages[0].dpis[0];
    assert_eq!(dpi.twin, Some(Verdict::Match), "{dpi:?}");
    assert!(dpi.twin_cid);
    assert_eq!(dpi.twin_refusal, None);
    // Основной эталон — gs со своей подстановкой: сторона с ним не равна.
    let gsref::run::Outcome::Compared(main) = &dpi.outcome else {
        panic!("не сравнено: {dpi:?}")
    };
    assert_ne!(main.verdict(), Verdict::Match);
    assert_eq!(pages[0].verdict(), Some(Verdict::Decision));
    let mut twin = recipes[0].clone();
    twin.cid_font = Some(gsref::fonts::CidFont::new(CID_TTF.into()));
    assert_ne!(twin.key(), recipes[0].key());

    let meta = gsref::report::Meta {
        command: "run",
        side: Some("cid-twin".into()),
        manifest: [0; 32],
        warnings: Vec::new(),
        recipes: &recipes,
        thresholds: &thresholds,
        settings: serde_json::Map::new(),
    };
    let md = gsref::report::markdown(&meta, &pages, &gsref::report::Timing::default());
    assert!(md.contains("| по решению | 1 |\n"), "{md}");
    let section = md.split("## По решению").nth(1).unwrap();
    assert!(
        section.contains("| cid | 1 | 72 | /PDFETestGothic-W5 |"),
        "{md}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&gsref::report::json(&meta, &pages)).unwrap();
    assert_eq!(json["pages"][0]["verdict"], "decision");
    assert_eq!(json["pages"][0]["dpi"][0]["twin_cid"], true);

    // Рендер стороны сдвинут на 1 пиксель — итог сравнения с двойником.
    let poked = CidTwin {
        cache: &cache,
        poke: true,
        twin: true,
    };
    let input = store_input(&store, &rows[0]);
    let expected = compare(
        &poked.raster(&input, 1, &recipes[0]),
        &side_twin(&cache, &input),
        &thresholds,
    )
    .verdict();
    assert_ne!(expected, Verdict::Match);
    let pages = run(&poked);
    assert_eq!(pages[0].dpis[0].twin, Some(expected));
    assert_eq!(pages[0].verdict(), Some(expected));

    // Откат А6 «двойник снят»: тот же рендер стороны без байтов TTF — итог основного
    // сравнения (у штампов — «расхождение»), не «по решению».
    let off = CidTwin {
        cache: &cache,
        poke: false,
        twin: false,
    };
    let pages = run(&off);
    let dpi = &pages[0].dpis[0];
    assert_eq!((dpi.twin, dpi.twin_cid), (None, false), "{dpi:?}");
    assert_eq!(pages[0].verdict(), Some(main.verdict()));
    assert_ne!(pages[0].verdict(), Some(Verdict::Decision));
}

/// Страница 160 × 60 с невстроенными `/Type1 /ZapfDingbats` (код 0x22) и `/Type1 /Symbol`
/// (коды 0x61, 0xE2) без программ, 40 pt.
fn symbol_pdf() -> Vec<u8> {
    let content = b"BT /F1 40 Tf 5 15 Td <22> Tj /F2 40 Tf <61E2> Tj ET";
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content);
    stream.extend_from_slice(b"\nendstream");
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 160 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> >>".to_vec(),
        stream,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Symbol >>".to_vec(),
    ];
    assemble(&objects, "/Root 1 0 R", 0)
}

/// Программы Type 1 символьной подстановки движка (бриф S1-74, П1) — в порядке
/// `ifpdf_content::substitute::SYMBOLIC`.
const SYMBOL_PFA: &[u8] = include_bytes!("../../ifpdf-font/fonts/symbol/PDFESymbol-Regular.pfa");
const DINGBATS_PFA: &[u8] =
    include_bytes!("../../ifpdf-font/fonts/symbol/PDFEDingbats-Regular.pfa");

fn symbol_fonts() -> Vec<gsref::fonts::SymbolFont> {
    vec![
        gsref::fonts::SymbolFont::new("Symbol", SYMBOL_PFA.into()),
        gsref::fonts::SymbolFont::new("ZapfDingbats", DINGBATS_PFA.into()),
    ]
}

/// Сторона «символьный двойник»: рендер — эталон gs с символьными шрифтами в карте (у
/// рецепта без карты — сам эталон рецепта); `poke` — один пиксель пластины Black сдвинут
/// на 1; в воротах — список символьных шрифтов (`list`; без него — откат «сторона без
/// списка»).
struct SymbolTwin<'a> {
    cache: &'a Cache,
    poke: bool,
    list: bool,
}

impl SymbolTwin<'_> {
    fn raster(&self, input: &gsref::Input, page: u32, recipe: &Recipe) -> Rendered {
        let mut twin = recipe.clone();
        if twin.fonts {
            twin.symbol_fonts = symbol_fonts();
        }
        let (mut rendered, _) = reference_full(self.cache, input, page, &twin).unwrap();
        if self.poke {
            let black = rendered
                .plates
                .iter_mut()
                .find(|p| p.name == b"Black")
                .unwrap();
            let Samples::U8(ink) = &mut black.ink else {
                panic!("не 8 бит")
            };
            ink[0] = ink[0].wrapping_add(1);
        }
        rendered
    }
}

impl gsref::side::Side for SymbolTwin<'_> {
    fn name(&self) -> String {
        "symbol-twin".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, gsref::side::Refusal> {
        Ok(self.raster(input, page, recipe))
    }

    fn render_standard(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<gsref::Smooth>, gsref::side::ByStandard), gsref::side::Refusal>
    {
        let gate = gsref::side::ByStandard {
            symbol_fonts: match self.list {
                true => symbol_fonts(),
                false => Vec::new(),
            },
            ..Default::default()
        };
        Ok((self.raster(input, page, recipe), None, gate))
    }
}

/// Бриф S1-74, П2, Р1–Р2: страница с невстроенными Symbol и ZapfDingbats, рендер стороны
/// побайтно равен двойнику (gs с программами Type 1 движка в карте) — итог «по решению»,
/// в отчёте — имена карты и признак двойника; рендер, сдвинутый на 1 пиксель, — итог
/// сравнения с двойником, строка во второй таблице раздела. Сторона без списка — итог
/// основного сравнения. Рецепт без карты со списком стороны — двойника нет, ошибки нет.
#[test]
fn symbol_twin_decision() {
    if !gs_ready("symbol_twin_decision") {
        return;
    }
    use gsref::inputs::{Row, Store};
    use gsref::run::{Plan, execute};
    let temp = Temp::new("symbol-twin");
    let source = temp.path("src/sym.pdf");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, symbol_pdf()).unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = [Row {
        line: 1,
        path: source,
        label: Some("sym".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    let cache = cache(&temp, Options::default());
    let recipes = [Recipe::new(Device::Tiffsep, 72)];
    assert!(recipes[0].fonts);
    let thresholds = Thresholds::default();
    let run = |side: &SymbolTwin<'_>, recipes: &[Recipe]| {
        let plan = Plan {
            cache: &cache,
            store: &store,
            rows: &rows,
            recipes,
            side: Some(side),
            thresholds: &thresholds,
            jobs: 1,
            progress: None,
        };
        execute(&plan).unwrap()
    };
    let report = |pages: &[gsref::run::PageResult], recipes: &[Recipe]| {
        let meta = gsref::report::Meta {
            command: "run",
            side: Some("symbol-twin".into()),
            manifest: [0; 32],
            warnings: Vec::new(),
            recipes,
            thresholds: &thresholds,
            settings: serde_json::Map::new(),
        };
        let md = gsref::report::markdown(&meta, pages, &gsref::report::Timing::default());
        let json: serde_json::Value =
            serde_json::from_str(&gsref::report::json(&meta, pages)).unwrap();
        (md, json)
    };
    let exact = SymbolTwin {
        cache: &cache,
        poke: false,
        list: true,
    };
    let pages = run(&exact, &recipes);
    let dpi = &pages[0].dpis[0];
    assert_eq!(dpi.twin, Some(Verdict::Match), "{dpi:?}");
    assert!(dpi.twin_symbol && !dpi.twin_cid, "{dpi:?}");
    assert_eq!(dpi.twin_refusal, None);
    assert_eq!(dpi.symbol_fonts, ["Symbol", "ZapfDingbats"]);
    // Основной эталон — gs с картой Liberation: сторона с ним не равна.
    let gsref::run::Outcome::Compared(main) = &dpi.outcome else {
        panic!("не сравнено: {dpi:?}")
    };
    let main = main.verdict();
    assert_ne!(main, Verdict::Match);
    assert_eq!(pages[0].verdict(), Some(Verdict::Decision));
    let (md, json) = report(&pages, &recipes);
    assert!(md.contains("| по решению | 1 |\n"), "{md}");
    let section = md.split("## По решению").nth(1).unwrap();
    let first = section.split("с другим итогом").next().unwrap();
    assert!(
        first.contains("| sym | 1 | 72 | /Symbol, /ZapfDingbats |"),
        "{md}"
    );
    assert_eq!(json["pages"][0]["verdict"], "decision");
    let entry = &json["pages"][0]["dpi"][0];
    assert_eq!(
        entry["symbol_fonts"],
        serde_json::json!(["Symbol", "ZapfDingbats"])
    );
    assert_eq!(entry["twin_symbol"], true);

    // Рендер стороны сдвинут на 1 пиксель — итог сравнения с двойником, строка во второй
    // таблице раздела.
    let poked = SymbolTwin {
        cache: &cache,
        poke: true,
        list: true,
    };
    let input = store_input(&store, &rows[0]);
    let mut twin = recipes[0].clone();
    twin.symbol_fonts = symbol_fonts();
    let expected = compare(
        &poked.raster(&input, 1, &recipes[0]),
        &reference_full(&cache, &input, 1, &twin).unwrap().0,
        &thresholds,
    )
    .verdict();
    assert_ne!(expected, Verdict::Match);
    let pages = run(&poked, &recipes);
    assert_eq!(pages[0].dpis[0].twin, Some(expected));
    assert_eq!(pages[0].verdict(), Some(expected));
    let (md, _) = report(&pages, &recipes);
    let section = md.split("## По решению").nth(1).unwrap();
    let other = section.split("с другим итогом").nth(1).unwrap();
    assert!(
        other.contains("| sym | 1 | 72 | /Symbol, /ZapfDingbats | "),
        "{md}"
    );

    // Откат «сторона без списка»: тот же рендер — итог основного сравнения.
    let off = SymbolTwin {
        cache: &cache,
        poke: false,
        list: false,
    };
    let pages = run(&off, &recipes);
    let dpi = &pages[0].dpis[0];
    assert_eq!((dpi.twin, dpi.twin_symbol), (None, false), "{dpi:?}");
    assert_eq!(pages[0].verdict(), Some(main));
    assert_ne!(pages[0].verdict(), Some(Verdict::Decision));

    // Рецепт без карты, сторона со списком: двойника с символьными шрифтами нет (его не
    // примет `Recipe::check`), ошибки нет, итог основного сравнения.
    let mut plain = Recipe::new(Device::Tiffsep, 72);
    plain.fonts = false;
    let plain = [plain];
    let pages = run(&poked, &plain);
    let dpi = &pages[0].dpis[0];
    assert_eq!(
        (dpi.twin, dpi.twin_symbol, dpi.twin_refusal),
        (None, false, None),
        "{dpi:?}"
    );
    let gsref::run::Outcome::Compared(main) = &dpi.outcome else {
        panic!("не сравнено: {dpi:?}")
    };
    assert_ne!(main.verdict(), Verdict::Match);
    assert_eq!(pages[0].verdict(), Some(main.verdict()));
}

fn store_input(store: &gsref::inputs::Store, row: &gsref::inputs::Row) -> gsref::Input {
    match store.resolve(row).unwrap() {
        gsref::inputs::Resolved::Ready(input) => input,
        gsref::inputs::Resolved::Changed { .. } => unreachable!(),
    }
}

/// Эталон-двойник страницы `input` (рецепт `tiffsep` 72 с TTF подстановки CID).
fn side_twin(cache: &Cache, input: &gsref::Input) -> Rendered {
    let mut recipe = Recipe::new(Device::Tiffsep, 72);
    recipe.cid_font = Some(gsref::fonts::CidFont::new(CID_TTF.into()));
    reference_full(cache, input, 1, &recipe).unwrap().0
}
