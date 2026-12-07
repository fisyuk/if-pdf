//! К9 — основа `pdfwrite` против gs (бриф S1-47, П2): число страниц, их порядок и боксы
//! выхода равны выходу gs; оба выхода читает `ifpdf-info`. Случаи: один вход,
//! `-dFirstPage`/`-dLastPage`, `-sPageList`, два входа, повтор входа со своими
//! страницами, `%d`, `-dUseTrimBox`, `-dNoUserUnit`. Наш выход сверяется и с ожиданием
//! по построению синтетики (размер страницы `i` входа известен), так что без gs (не
//! macOS, `PDFE_GSREF_SKIP=1`) тест проверяет нас по ожиданию. gs — путём и манифестом
//! `gsref`. Рендер и нетронутые объекты на синтетике — `pdfwrite_base.rs`; на публичном
//! корпусе — `corpus_k9` (`#[ignore]`).

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use common::{bin, boxes_pdf, call, dir, open, plates, raws, sizes_pdf};
use ifpdf_model::{ObjId, Object};

/// gs стендов: тот же путь, что у `gsref`.
const GS: &str = gsref::manifest::DEFAULT_GS;

/// gs проверяется только на macOS (путь и манифест `gsref`).
fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: сверка с gs пропущена — gs только на macOS");
    }
    skip
}

/// Страница выхода по `ifpdf-info`: видимый размер (CropBox × `/UserUnit`, при 90 и 270 —
/// стороны местами), поворот, действующие боксы относительно начала MediaBox (Media,
/// Crop, Bleed, Trim, Art) и `/UserUnit`.
#[derive(Clone, Debug)]
struct Sheet {
    size: [f64; 2],
    rotate: u16,
    boxes: [[f64; 4]; 5],
    unit: f64,
}

/// Страницы файла по порядку номеров.
fn sheets(bytes: &[u8]) -> Vec<Sheet> {
    let doc = open(bytes);
    let data = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())
        .expect("ifpdf-info")
        .data;
    let mut out: Vec<(u32, Sheet)> = Vec::new();
    for group in &data.pages {
        let size = group.size.expect("размер страницы");
        let b = group.boxes.as_ref().expect("боксы");
        let (x, y) = (b.media[0], b.media[1]);
        let rel = |r: [f64; 4]| [r[0] - x, r[1] - y, r[2] - x, r[3] - y];
        let sheet = Sheet {
            size,
            rotate: group.rotate.unwrap_or(0),
            boxes: [b.media, b.crop, b.bleed, b.trim, b.art].map(rel),
            unit: group.user_unit.unwrap_or(1.0),
        };
        for [first, last] in &group.numbers {
            for n in *first..=*last {
                out.push((n, sheet.clone()));
            }
        }
    }
    out.sort_by_key(|(n, _)| *n);
    assert_eq!(out.len(), data.page_count as usize, "группы страниц");
    out.into_iter().map(|(_, s)| s).collect()
}

/// Равны с допуском 0,01 pt: gs пишет боксы с округлением (корпус: MediaBox `595.28` при
/// CropBox `595.276`, `141.73` при `141.732` во входе).
fn near(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

/// Боксы, повёрнутые по часовой на `angle` (как `/Rotate`, ISO 32000-2 §7.7.3.3);
/// начало координат — у MediaBox, `boxes[0]` — MediaBox.
fn turn(boxes: &[[f64; 4]; 5], angle: u16) -> [[f64; 4]; 5] {
    let [_, _, w, h] = boxes[0];
    let point = |x: f64, y: f64| match angle % 360 {
        90 => (y, w - x),
        180 => (w - x, h - y),
        270 => (h - y, x),
        _ => (x, y),
    };
    boxes.map(|[x1, y1, x2, y2]| {
        let ((a, b), (c, d)) = (point(x1, y1), point(x2, y2));
        [a.min(c), b.min(d), a.max(c), b.max(d)]
    })
}

/// Страницы равны: видимый размер и боксы. Поворот страницы gs впечатывает в
/// содержимое и снимает `/Rotate` (замер П2, шаг 0, P2-D `rot`, и с
/// `-dAutoRotatePages=/None`), мы оставляем `/Rotate` (принцип 1) — наши боксы
/// сверяются после поворота на разницу `/Rotate` (ревью диффа П2, п. 5). `turned`
/// (корпус): страница, которую gs повернул сверх `/Rotate` (по направлению текста) —
/// равна после поворота наших боксов ещё на 90 или 270, в счёт; без `turned` — расхождение.
fn agree(gs: &[Sheet], ours: &[Sheet], mut turned: Option<&mut usize>) -> Result<(), String> {
    if gs.len() != ours.len() {
        return Err(format!("страниц: gs {}, наших {}", gs.len(), ours.len()));
    }
    for (k, (g, o)) in gs.iter().zip(ours).enumerate() {
        let delta = (o.rotate + 360 - g.rotate % 360) % 360;
        let boxes = |extra: u16| {
            g.boxes
                .iter()
                .zip(&turn(&o.boxes, delta + extra))
                .all(|(a, b)| near(a, b))
        };
        let same = if near(&g.size, &o.size) && boxes(0) {
            true
        } else if let Some(count) = turned.as_deref_mut()
            && near(&g.size, &[o.size[1], o.size[0]])
            && (boxes(90) || boxes(270))
        {
            *count += 1;
            true
        } else {
            false
        };
        if !same {
            return Err(format!("стр. {}: gs {g:?}, наша {o:?}", k + 1));
        }
    }
    Ok(())
}

/// Сознательное отличие `-dUse<Box>Box` у страницы без бокса (ревью диффа П2, п. 6): мы
/// оставляем CropBox — видимый размер по CropBox; gs оставляет размер MediaBox, режет
/// содержимое по CropBox и снимает его (`measurements.md`, «Посадка П2», `bleedart`).
/// Наша страница «как у gs» — CropBox и боксы от него равны MediaBox; `None` — CropBox
/// нашей страницы и так равен MediaBox.
fn without_crop(o: &Sheet) -> Option<Sheet> {
    let media = o.boxes[0];
    if near(&o.boxes[1], &media) {
        return None;
    }
    let (w, h) = (
        (media[2] - media[0]) * o.unit,
        (media[3] - media[1]) * o.unit,
    );
    Some(Sheet {
        size: if o.rotate % 180 == 90 { [h, w] } else { [w, h] },
        rotate: o.rotate,
        boxes: [media; 5],
        unit: o.unit,
    })
}

/// Страницы входа без TrimBox или с TrimBox нулевой площади — те, у которых
/// `-dUseTrimBox` нашего CLI оставляет CropBox (`src/pdfwrite/mod.rs`, `boxes`); только
/// они сверяются с gs через [`without_crop`] (повторное ревью П2, решение 2).
fn trimless(doc: &ifpdf_model::Document) -> Vec<bool> {
    (1..=doc.page_count())
        .map(|n| {
            doc.page(n)
                .and_then(|p| p.ok())
                .and_then(|p| p.declared(ifpdf_model::BoxKind::Trim).ok())
                .and_then(|d| d.value)
                .is_none_or(|c| c.0[0] == c.0[2] || c.0[1] == c.0[3])
        })
        .collect()
}

/// Случай: аргументы после `-o <выход>` (входы — имена в папке теста), выход (`%d` —
/// файл на страницу) и видимые размеры страниц выхода по построению синтетики.
struct Case {
    name: &'static str,
    args: &'static [&'static str],
    out: &'static str,
    sizes: &'static [[f64; 2]],
    /// Сознательное отличие: страницы без бокса `-dUse<Box>Box` сверяются с gs через
    /// [`without_crop`].
    crop_kept: bool,
}

const A: [[f64; 2]; 4] = [[100.0, 50.0], [110.0, 60.0], [120.0, 70.0], [130.0, 80.0]];
const B: [[f64; 2]; 2] = [[200.0, 100.0], [210.0, 110.0]];

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "один вход",
            args: &["a.pdf"],
            out: "x.pdf",
            sizes: &A,
            crop_kept: false,
        },
        Case {
            name: "FirstPage/LastPage",
            args: &["-dFirstPage=2", "-dLastPage=3", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[1], A[2]],
            crop_kept: false,
        },
        Case {
            name: "PageList",
            args: &["-sPageList=1,3,4", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[0], A[2], A[3]],
            crop_kept: false,
        },
        Case {
            name: "два входа",
            args: &["a.pdf", "b.pdf"],
            out: "x.pdf",
            sizes: &[A[0], A[1], A[2], A[3], B[0], B[1]],
            crop_kept: false,
        },
        Case {
            name: "повтор входа со своими страницами",
            args: &["-sPageList=3", "a.pdf", "-sPageList=1,2", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[2], A[0], A[1]],
            crop_kept: false,
        },
        Case {
            name: "%d",
            args: &["a.pdf", "-sPageList=2", "b.pdf"],
            out: "p%d.pdf",
            sizes: &[A[0], A[1], A[2], A[3], B[1]],
            crop_kept: false,
        },
        // boxes: TrimBox 160 × 160; off: TrimBox 160 × 160 вне начала координат; rot:
        // TrimBox 160 × 80 и `/Rotate 90` — видимо 80 × 160.
        Case {
            name: "UseTrimBox",
            args: &["-dUseTrimBox", "boxes.pdf", "off.pdf", "rot.pdf"],
            out: "x.pdf",
            sizes: &[[160.0, 160.0], [160.0, 160.0], [80.0, 160.0]],
            crop_kept: false,
        },
        // `/UserUnit 2` у страницы 72 × 36: видимо 144 × 72, с ключом — 72 × 36.
        Case {
            name: "NoUserUnit",
            args: &["-dNoUserUnit", "uu.pdf"],
            out: "x.pdf",
            sizes: &[[72.0, 36.0]],
            crop_kept: false,
        },
        Case {
            name: "UserUnit без ключа",
            args: &["uu.pdf"],
            out: "x.pdf",
            sizes: &[[144.0, 72.0]],
            crop_kept: false,
        },
        // Без TrimBox (ревью диффа П2, п. 6): у нас CropBox остаётся — видимо 190 × 190;
        // gs — 200 × 200 (MediaBox), содержимое обрезано по CropBox. Отличие записано.
        Case {
            name: "UseTrimBox без TrimBox",
            args: &["-dUseTrimBox", "croponly.pdf"],
            out: "x.pdf",
            sizes: &[[190.0, 190.0]],
            crop_kept: true,
        },
    ]
}

fn synth(d: &Path) {
    let all = "/CropBox [5 5 195 195] /BleedBox [10 10 190 190] /TrimBox [20 20 180 180] \
               /ArtBox [30 30 170 170]";
    let size = |s: &[[f64; 2]]| -> Vec<(u32, u32)> {
        s.iter().map(|[w, h]| (*w as u32, *h as u32)).collect()
    };
    let files = [
        ("a.pdf", sizes_pdf(&size(&A))),
        ("b.pdf", sizes_pdf(&size(&B))),
        ("boxes.pdf", boxes_pdf("0 0 200 200", all)),
        (
            "off.pdf",
            boxes_pdf("100 50 300 250", "/TrimBox [120 70 280 230]"),
        ),
        (
            "rot.pdf",
            boxes_pdf("0 0 200 200", "/TrimBox [20 20 180 100] /Rotate 90"),
        ),
        ("uu.pdf", boxes_pdf("0 0 72 36", "/UserUnit 2")),
        (
            "croponly.pdf",
            boxes_pdf("0 0 200 200", "/CropBox [5 5 195 195]"),
        ),
    ];
    for (name, bytes) in files {
        std::fs::write(d.join(name), bytes).expect("синтетика");
    }
}

/// Запуск `program [gs] -q -sDEVICE=pdfwrite -o <sub>/<out> args…` в папке `d`; итог —
/// файлы выхода по порядку страниц (`%d` — по номеру) или код и stderr.
fn try_produce(
    program: &Path,
    d: &Path,
    sub: &str,
    case: &Case,
) -> Result<Vec<Vec<u8>>, (Option<i32>, String)> {
    let folder = d.join(sub);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("папка выхода");
    let target = format!("{sub}/{}", case.out);
    // gs и наш бинарник — одной командной строкой (бриф П4).
    let mut args = vec!["-q", "-sDEVICE=pdfwrite", "-o", &target];
    args.extend_from_slice(case.args);
    let o = call(program, &args, d);
    if o.status.code() != Some(0) {
        return Err((
            o.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        ));
    }
    Ok(if case.out.contains("%d") {
        (1..)
            .map(|n| folder.join(case.out.replace("%d", &n.to_string())))
            .take_while(|p| p.exists())
            .map(|p| std::fs::read(p).expect("выход"))
            .collect()
    } else {
        vec![std::fs::read(folder.join(case.out)).expect("выход")]
    })
}

/// [`try_produce`] с кодом 0.
fn produce(program: &Path, d: &Path, sub: &str, case: &Case) -> Vec<Vec<u8>> {
    try_produce(program, d, sub, case).unwrap_or_else(|(code, text)| {
        panic!("{} {}: код {code:?}: {text}", program.display(), case.name)
    })
}

fn all_sheets(files: &[Vec<u8>]) -> Vec<Sheet> {
    files.iter().flat_map(|f| sheets(f)).collect()
}

/// К9 на синтетике шага 0.
#[test]
fn k9_synthetic() {
    let d = dir("k9");
    synth(&d);
    let gs = !without_gs("k9_synthetic");
    if gs {
        gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    }
    for case in cases() {
        let ours = produce(&bin(), &d, "o", &case);
        // Детерминизм (принцип 5): второй запуск — те же байты.
        assert_eq!(
            ours,
            produce(&bin(), &d, "o", &case),
            "{}: два запуска",
            case.name
        );
        let mine = all_sheets(&ours);
        let sizes: Vec<[f64; 2]> = mine.iter().map(|s| s.size).collect();
        assert!(
            sizes.len() == case.sizes.len()
                && sizes.iter().zip(case.sizes).all(|(a, b)| near(a, b)),
            "{}: размеры {sizes:?}, ожидание {:?}",
            case.name,
            case.sizes
        );
        if case.out.contains("%d") {
            assert_eq!(ours.len(), case.sizes.len(), "{}: файлов", case.name);
        }
        if gs {
            let theirs = produce(Path::new(GS), &d, "g", &case);
            assert_eq!(theirs.len(), ours.len(), "{}: файлов gs", case.name);
            let compared: Vec<Sheet> = if case.crop_kept {
                let kept: Vec<Sheet> = mine.iter().filter_map(without_crop).collect();
                assert_eq!(kept.len(), mine.len(), "{}: CropBox не остался", case.name);
                kept
            } else {
                mine.clone()
            };
            if let Err(e) = agree(&all_sheets(&theirs), &compared, None) {
                panic!("{}: {e}", case.name);
            }
        }
    }
}

/// Файлы публичного корпуса: `PDFE_S147_CORPUS` — папка (по умолчанию `corpus-private/web`
/// основной копии, вне git: родитель `git rev-parse --path-format=absolute
/// --git-common-dir`, как в `tests/proof_k8.rs`), `*.pdf` рекурсивно; имена — только в
/// stderr.
fn corpus() -> Vec<PathBuf> {
    let root = std::env::var_os("PDFE_S147_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            gsref::cli::main_checkout()
                .expect("main checkout")
                .join("corpus-private/web")
        });
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Ссылки значения на объекты `ids`.
fn refers(object: &Object, ids: &[ObjId]) -> bool {
    match object {
        Object::Ref(id) => ids.contains(id),
        Object::Array(items) => items.iter().any(|i| refers(i, ids)),
        Object::Dict(dict) => dict.iter().any(|(_, v)| refers(v, ids)),
        _ => false,
    }
}

/// К9 на публичном корпусе (ревью диффа П2, п. 5): копия, одна страница
/// (`-dFirstPage=2 -dLastPage=2` при двух и более страницах) и `-dUseTrimBox`; у нас и у
/// gs — `-dAutoRotatePages=/None` (без поворота по тексту). Страницы и боксы как у gs
/// (наши — после поворота на `/Rotate`; страница без TrimBox или с TrimBox нулевой
/// площади — через [`without_crop`], в счёт: он равен числу таких страниц входа, у
/// которых CropBox не равен MediaBox; страница с TrimBox — напрямую); рендер страницы выхода равен рендеру той же страницы входа (при
/// `-dUseTrimBox` — входа с `page_box: Trim`); объекты выхода — прежние байты, кроме
/// дерева страниц и объектов, ссылавшихся на удалённые страницы (путь (А)); два запуска —
/// одни байты. Вход, который не открывает модель, — пропуск; отказ нашего CLI (код 1) —
/// отдельный счёт, должен быть пуст (TrimBox без площади в MediaBox — свой счёт); выход
/// gs, который не читает наша модель, — в счёт, не ошибка.
/// `cargo test -p ifpdf --test pdfwrite_gs -- --ignored corpus_k9`.
#[test]
#[ignore]
fn corpus_k9() {
    let gs = !without_gs("corpus_k9");
    if gs {
        gsref::manifest::verify(Path::new(GS)).expect("манифест gs");
    }
    let d = dir("k9-corpus");
    let options = ifpdf_render::Options::default();
    let mut trim_options = ifpdf_render::Options::default();
    trim_options.page_box = ifpdf_model::BoxKind::Trim;
    let (mut checked, mut skipped, mut unrendered) = (0usize, 0usize, 0usize);
    let (mut compared, mut gs_unread, mut gs_failed, mut turned) = (0usize, 0usize, 0usize, 0usize);
    let (mut crop_kept, mut crop_expected, mut no_area) = (0usize, 0usize, 0usize);
    let mut refused: Vec<String> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    const NONE: &str = "-dAutoRotatePages=/None";
    for (index, path) in corpus().iter().enumerate() {
        let label = format!("#{index} {}", path.display());
        let input = std::fs::read(path).expect("вход");
        std::fs::write(d.join("in.pdf"), &input).expect("копия входа");
        let Some(count) = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(input.clone()),
            &ifpdf_model::Limits::default(),
        )
        .ok()
        .map(|doc| doc.page_count()) else {
            eprintln!("{label}: вход не открывается — пропуск");
            skipped += 1;
            continue;
        };
        let mut runs: Vec<(&str, &[&str], usize)> = vec![("копия", &[NONE, "in.pdf"], 1)];
        if count >= 2 {
            runs.push((
                "стр. 2",
                &[NONE, "-dFirstPage=2", "-dLastPage=2", "in.pdf"],
                2,
            ));
        }
        runs.push(("UseTrimBox", &[NONE, "-dUseTrimBox", "in.pdf"], 1));
        for (name, args, first) in runs {
            let trim = name == "UseTrimBox";
            let case = Case {
                name,
                args,
                out: "x.pdf",
                sizes: &[],
                crop_kept: trim,
            };
            let ours = match try_produce(&bin(), &d, "o", &case) {
                Ok(files) => files.into_iter().next().expect("выход"),
                Err((code, text)) => {
                    let first_line = text.lines().next().unwrap_or("").to_owned();
                    if code == Some(1) && trim && first_line.contains("has no area inside MediaBox")
                    {
                        eprintln!("{label} {name}: TrimBox без площади в MediaBox — отказ");
                        no_area += 1;
                    } else if code == Some(1) {
                        refused.push(format!("{label} {name}: {first_line}"));
                    } else {
                        failures.push(format!("{label} {name}: код {code:?}: {first_line}"));
                    }
                    continue;
                }
            };
            checked += 1;
            let again = produce(&bin(), &d, "o", &case).remove(0);
            if again != ours {
                failures.push(format!("{label} {name}: два запуска — разные байты"));
            }
            let Ok(mine) = catch_unwind(AssertUnwindSafe(|| sheets(&ours))) else {
                failures.push(format!("{label} {name}: наш выход не читается"));
                continue;
            };
            if gs {
                match try_produce(Path::new(GS), &d, "g", &case) {
                    // Выход gs, который не читает наша модель, — без сверки боксов, в счёт.
                    Ok(theirs) => match catch_unwind(AssertUnwindSafe(|| all_sheets(&theirs))) {
                        Ok(theirs) => {
                            compared += 1;
                            // Страницы входа без TrimBox: CropBox ≠ MediaBox — путь от входа
                            // к ожидаемому числу `without_crop`.
                            let (bare, input_sheets) = if trim {
                                let src = open(&input);
                                (trimless(&src), catch_unwind(|| sheets(&input)).ok())
                            } else {
                                (Vec::new(), None)
                            };
                            if let Some(input_sheets) = &input_sheets {
                                crop_expected += input_sheets
                                    .iter()
                                    .zip(&bare)
                                    .filter(|(i, b)| **b && !near(&i.boxes[1], &i.boxes[0]))
                                    .count();
                            }
                            let ours_as_gs: Vec<Sheet> = mine
                                .iter()
                                .enumerate()
                                .map(|(k, o)| {
                                    let bare = bare.get(first - 1 + k).copied().unwrap_or(false);
                                    match without_crop(o).filter(|_| trim && bare) {
                                        Some(sheet) => {
                                            if input_sheets.is_some() {
                                                crop_kept += 1;
                                            }
                                            sheet
                                        }
                                        None => o.clone(),
                                    }
                                })
                                .collect();
                            if let Err(e) = agree(&theirs, &ours_as_gs, Some(&mut turned)) {
                                failures.push(format!("{label} {name}: {e}"));
                            }
                        }
                        Err(_) => {
                            eprintln!("{label} {name}: выход gs не читается — без сверки боксов");
                            gs_unread += 1;
                        }
                    },
                    Err((code, _)) => {
                        eprintln!("{label} {name}: gs отказал ({code:?}) — без сверки боксов");
                        gs_failed += 1;
                    }
                }
            }
            // Рендер страниц выхода = рендер тех же страниц входа (при `-dUseTrimBox` —
            // по TrimBox).
            let input_options = if trim { &trim_options } else { &options };
            for k in 0..mine.len() {
                let at = catch_unwind(AssertUnwindSafe(|| {
                    plates(&input, first + k, input_options)
                }));
                let Ok(want) = at else {
                    unrendered += 1;
                    continue;
                };
                let got = catch_unwind(AssertUnwindSafe(|| plates(&ours, k + 1, &options)));
                if got.ok() != Some(want) {
                    failures.push(format!("{label} {name}: рендер стр. {}", first + k));
                }
            }
            // Нетронутые объекты: прежние байты, кроме дерева страниц и ссылавшихся на
            // удалённые страницы.
            let (before, after) = (raws(&input), raws(&ours));
            let (src, out) = (open(&input), open(&ours));
            let kept: Vec<ObjId> = (1..=out.page_count())
                .filter_map(|n| out.page(n).and_then(|p| p.ok()).and_then(|p| p.id()))
                .collect();
            let removed: Vec<ObjId> = (1..=src.page_count())
                .filter_map(|n| src.page(n).and_then(|p| p.ok()).and_then(|p| p.id()))
                .filter(|id| !kept.contains(id))
                .collect();
            for (number, raw) in &after {
                let Some(old) = before.get(number) else {
                    continue;
                };
                if old == raw {
                    continue;
                }
                let id = ObjId::new(*number, 0);
                let value = src.value(id).ok().flatten();
                let tree = value.as_ref().and_then(|v| v.dict()).is_some_and(|dict| {
                    matches!(dict.get(b"Type"), Some(Object::Name(n))
                        if matches!(n.as_bytes(), b"Page" | b"Pages"))
                });
                let dropped = value
                    .as_ref()
                    .is_some_and(|v| match (v.object(), v.stream()) {
                        (Some(object), _) => refers(object, &removed),
                        (None, Some(stream)) => {
                            stream.dict.iter().any(|(_, x)| refers(x, &removed))
                        }
                        (None, None) => false,
                    });
                if !tree && !dropped {
                    failures.push(format!("{label} {name}: объект {number} изменён"));
                }
            }
        }
    }
    eprintln!(
        "corpus_k9: проверено {checked}, пропущено входов {skipped}, отказов CLI {}, TrimBox \
         без площади {no_area}, без рендера входа {unrendered}; сверено с gs {compared}, выход \
         gs не читается {gs_unread}, gs отказал {gs_failed}; страниц без TrimBox (CropBox \
         остался) {crop_kept} из {crop_expected} по входу, страниц с поворотом gs сверх \
         /Rotate {turned}",
        refused.len()
    );
    assert!(checked > 0, "корпус пуст");
    assert!(refused.is_empty(), "отказы CLI:\n{}", refused.join("\n"));
    // С `-dAutoRotatePages=/None` gs сверх `/Rotate` не поворачивает (прогон правок П2).
    assert_eq!(turned, 0, "страниц с поворотом gs сверх /Rotate");
    // CropBox остаётся ровно у страниц без TrimBox (или с нулевым), где он не равен
    // MediaBox (повторное ревью П2, решение 2).
    assert_eq!(crop_kept, crop_expected, "страниц без TrimBox с CropBox");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
