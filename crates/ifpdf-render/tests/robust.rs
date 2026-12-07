//! A6: устойчивость (бриф S1-14). Без паники, итог — `Ok` или `Err`.

mod common;

use common::robust::*;
use common::*;
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Error, Options, render};

/// Рендер первой страницы: открытие и рендер могут отказать, но не упасть.
fn exercise(bytes: &[u8], options: &Options) -> Option<Result<String, String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    Some(
        render(&doc, &page, options)
            .map(|r| plates_hash(&to_gsref(&r.plates)))
            .map_err(|e| e.code().to_string()),
    )
}

/// 100 000 случайных путей: по 10 на страницу 20 × 20 pt, разрешения 72 и 150.
/// Страницы с обводкой рисуются (бриф S1-24, Р12: до неё — `NotReady`): `Ok`, предел
/// рендера или ошибка интерпретатора.
#[test]
fn random_paths() {
    let mut rng = Lcg(0x5114_a6a6);
    let (mut ok, mut stroked) = (0, 0);
    for k in 0..10_000 {
        let mut content = String::new();
        let mut stroke = false;
        for _ in 0..10 {
            let path = random_path(&mut rng);
            stroke |= ["S ", "s ", "B ", "B* ", "b ", "b* "]
                .iter()
                .any(|op| path.ends_with(&format!(" {op}")));
            content.push_str("q ");
            content.push_str(&path);
            content.push_str("Q ");
        }
        let mut options = common::gs_options(if k % 2 == 0 { 72 } else { 150 });
        // Каждая четвёртая — «черновиком».
        options.draft = k % 4 == 3;
        let bytes = Pdf::new("0 0 20 20", &content).bytes();
        let result = exercise(&bytes, &options).expect("файл открывается");
        match result {
            Ok(_) => {
                ok += 1;
                stroked += usize::from(stroke);
            }
            Err(code) if stroke => {
                assert!(
                    code == "render.not_ready"
                        || code == "render.limit"
                        || code.starts_with("pdf."),
                    "{code}"
                );
            }
            Err(_) => {}
        }
    }
    eprintln!("отрисовано {ok}, из них с обводкой {stroked}");
    assert!(
        ok > 1000 && stroked > 500,
        "отрисовано {ok}, с обводкой {stroked}"
    );
}

/// Замены байта распакованного содержимого: 10 000 позиций на файл у пяти файлов
/// синтетики.
#[test]
fn byte_replacements() {
    let files = BYTE_FILES;
    let mut rng = Lcg(0x5114_b17e);
    for content in files {
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = BYTE_RESOURCES.into();
        for _ in 0..10_000 {
            let mut mutated = pdf.clone();
            let at = rng.below(mutated.content.len() as u64) as usize;
            mutated.content[at] = REPLACEMENTS[rng.below(6) as usize];
            let _ = exercise(&mutated.bytes(), &common::gs_options(72));
        }
    }
}

/// «Черновик» `prod-1…3` при 72 и 300 dpi — `Ok`, два прогона одинаковы, пластины по
/// составу как у gs (бриф S1-15, A4). Нужен `corpus-private/prod/`.
#[test]
#[ignore]
fn draft_of_prod_files() {
    let root = gsref::cli::main_checkout()
        .expect("основная копия")
        .join("corpus-private/prod");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .expect("corpus-private/prod")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "pdf"))
        .collect();
    files.sort();
    assert!(!files.is_empty());
    let cache = cache();
    for (k, path) in files.iter().enumerate() {
        let bytes = std::fs::read(path).unwrap();
        let doc = open(&bytes);
        for dpi in [72, 300] {
            let mut o = common::gs_options(dpi);
            o.draft = true;
            for number in 1..=doc.page_count() {
                let page = doc.page(number).unwrap().unwrap();
                let a = render(&doc, &page, &o);
                let b = render(&doc, &page, &o);
                let (a, b) = match (a, b) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(Error::Limit { what, .. }), _) => {
                        panic!("prod-{}: стр. {number}, {dpi} dpi: предел {what}", k + 1)
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        panic!("prod-{}: стр. {number}, {dpi} dpi: {}", k + 1, e.code())
                    }
                };
                assert_eq!(
                    plates_hash(&to_gsref(&a.plates)),
                    plates_hash(&to_gsref(&b.plates)),
                    "prod-{}: стр. {number}, {dpi} dpi",
                    k + 1
                );
                // Бриф S1-15, A4: пластины плашек по составу как у gs (`tiffsep`, рецепт
                // эталона; эталон — по одному процессу gs, из кеша `gsref`). Имена — только
                // в сравнении, в выводе — счёт.
                let ours: Vec<Vec<u8>> = to_gsref(&a.plates)
                    .plates
                    .iter()
                    .map(|p| p.name.clone())
                    .collect();
                let input = gsref::Input {
                    path: path.clone(),
                    label: Some(format!("prod-{}", k + 1)),
                    sha256: gsref::sha256(&bytes),
                    tags: Vec::new(),
                };
                let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, dpi);
                recipe.profiles = Some(Set::Gsref.recipe());
                let (reference, complaint) =
                    gsref::reference(&cache, &input, number as u32, &recipe).unwrap_or_else(|e| {
                        panic!(
                            "prod-{}: стр. {number}, {dpi} dpi: нет эталона {e:?}",
                            k + 1
                        )
                    });
                let theirs: Vec<Vec<u8>> =
                    reference.plates.iter().map(|p| p.name.clone()).collect();
                assert_eq!(
                    ours,
                    theirs,
                    "prod-{}: стр. {number}, {dpi} dpi: пластины не как у gs",
                    k + 1
                );
                eprintln!(
                    "prod-{}: стр. {number}, {dpi} dpi — Ok, пропущено задач {}, пластин {} как \
                     у gs (жалоба gs: {complaint})",
                    k + 1,
                    a.skipped.len(),
                    ours.len()
                );
            }
        }
    }
}

// ---------- A6 (бриф S1-15): случайные пространства ----------

/// 3 000 страниц по четыре случайных пространства (имена DeviceN, базы Indexed,
/// вложенные запасные), заливки случайным числом компонент, оверпринт и намерения;
/// каждая четвёртая — «черновиком». Без паники: итог `Ok` или `Err`.
#[test]
fn random_spaces() {
    let mut rng = Lcg(0x5115_a6c5);
    let (mut ok, mut refused) = (0, 0);
    for k in 0..3_000 {
        let mut objects = Vec::new();
        let mut spaces = String::new();
        let mut content = String::new();
        for i in 0..4 {
            let (space, n) = random_space(&mut rng, &mut objects, 0);
            spaces.push_str(&format!("/X{i} {space} "));
            let count = if rng.below(6) == 0 {
                rng.below(10) as usize
            } else {
                n
            };
            let tones: Vec<String> = (0..count).map(|_| tone_of(&mut rng)).collect();
            if rng.below(4) == 0 {
                content.push_str("/OP gs ");
            }
            if rng.below(6) == 0 {
                content.push_str(["/Perceptual ri ", "/Saturation ri "][rng.below(2) as usize]);
            }
            let op = ["scn", "sc"][rng.below(2) as usize];
            content.push_str(&format!(
                "/X{i} cs {} {op} {} 0 5 5 re f ",
                tones.join(" "),
                5 * i
            ));
        }
        let mut pdf = Pdf::new("0 0 20 20", &content);
        pdf.resources = format!(
            "/ColorSpace << {spaces}>> /ExtGState << /OP << /OP true /op true /OPM 1 >> >>"
        );
        pdf.objects = objects;
        let mut options = common::gs_options(72);
        options.draft = k % 4 == 3;
        match exercise(&pdf.bytes(), &options) {
            Some(Ok(_)) => ok += 1,
            Some(Err(_)) => refused += 1,
            None => {}
        }
    }
    eprintln!("случайные пространства: Ok {ok}, отказов {refused}");
    assert!(ok > 300 && refused > 300, "Ok {ok}, отказов {refused}");
}
