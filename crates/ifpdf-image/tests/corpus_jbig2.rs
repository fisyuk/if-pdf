//! Регионы JBIG2 корпуса против площади страницы (повторное ревью правок части 1,
//! находка 1; правило — сумма площадей generic region не больше 4 площадей страницы):
//! каждый поток `/JBIG2Decode` файлов списка стенда и PDF из `corpus-private/` — свой
//! разбор заголовков сегментов (T.88 §7.2) и итог `ifpdf_image::scan`. Корпус без потоков
//! JBIG2 — не отказ: счёт в stderr. The corpus is `corpus-private` of the main checkout
//! (S1-82), its `s117` is not walked. Streams are written under the first 16 hex digits
//! of their SHA-256 into `PDFE_JBIG2_OUT`, else `<copy>/target/tmp/corpus_jbig2`
//! (`CARGO_TARGET_TMPDIR`); the output path goes to stderr, run with `-- --no-capture` to
//! see it. `cargo clean` and removing the worktree erase `target/`: for long runs set
//! `PDFE_JBIG2_OUT` outside it. The former layout —
//! `PDFE_JBIG2_OUT=<main checkout>/corpus-private/s117/jbig2`. Corpus file names are
//! written nowhere. `#[ignore]`: нужен корпус. `cargo test --release -p ifpdf-image --test
//! corpus_jbig2 -- --ignored --nocapture`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Entry, File, Limits, ObjId, Object};
use sha2::{Digest, Sha256};

/// Corpus root (S1-82): `corpus-private` of the main checkout, resolved like the former
/// literal path (the folder is a link), so walked paths and list paths compare as before.
fn corpus() -> &'static Path {
    static CORPUS: OnceLock<PathBuf> = OnceLock::new();
    CORPUS.get_or_init(|| {
        let root = gsref::cli::main_checkout()
            .expect("main checkout")
            .join("corpus-private");
        std::fs::canonicalize(&root).unwrap_or(root)
    })
}

/// Output folder (S1-82): `PDFE_JBIG2_OUT`, else `<copy>/target/tmp/corpus_jbig2`.
fn out_dir() -> PathBuf {
    std::env::var_os("PDFE_JBIG2_OUT").map_or_else(
        || Path::new(env!("CARGO_TARGET_TMPDIR")).join("corpus_jbig2"),
        PathBuf::from,
    )
}
/// Правило `jbig2::scan`: сумма площадей generic region — не больше 4 площадей страницы
/// (решение координатора, k = 4).
const PAGES: u64 = 4;
/// Свои выгрузки задачи — не корпус: `s117` of [`corpus`] (a walk boundary, not output).
fn out_root() -> PathBuf {
    corpus().join("s117")
}

/// Слова путей, которые сессии проекта не открывают (`CLAUDE.md`, «Чистый чёрный ящик»).
const CLOSED: [&str; 5] = [
    "esko",
    "automation engine",
    "artioscad",
    "packedge",
    "pilot",
];

fn closed(path: &str) -> bool {
    let lower = path.to_lowercase();
    CLOSED.iter().any(|word| lower.contains(word))
}

fn pdfs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let out_root = out_root();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.starts_with(&out_root) || closed(&path.to_string_lossy()) {
            continue;
        }
        if path.is_dir() {
            pdfs(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
}

fn data_of(file: &File, object: &Object) -> Option<Vec<u8>> {
    let Object::Ref(id) = object else {
        return None;
    };
    let parsed = file.get(*id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let mut data = Vec::new();
    let mut work = Work::new(1 << 30);
    file.decode(stream, 1 << 30, &mut work, |b| data.extend_from_slice(b))
        .ok()?;
    Some(data)
}

/// Данные до кодека и `/JBIG2Globals` каждого потока `/JBIG2Decode` файла.
fn jbig2_streams(bytes: Vec<u8>) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
    let Ok(file) = File::open(Bytes::from(bytes), &Limits::default()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (&num, entry) in &file.index().entries {
        let r#gen = match entry {
            Entry::Direct { r#gen, .. } => *r#gen,
            Entry::Packed { .. } => 0,
            _ => continue,
        };
        let Ok(Some(parsed)) = file.get(ObjId { num, r#gen }) else {
            continue;
        };
        let Body::Stream(stream) = &parsed.body else {
            continue;
        };
        let mut data = Vec::new();
        let mut work = Work::new(1 << 30);
        let Ok(decoded) = file.decode(stream, 1 << 30, &mut work, |b| data.extend_from_slice(b))
        else {
            continue;
        };
        let Some(codec) = decoded.image else {
            continue;
        };
        if codec.name.as_bytes() != b"JBIG2Decode" {
            continue;
        }
        let globals = codec
            .params
            .as_ref()
            .and_then(|p| p.get(b"JBIG2Globals"))
            .and_then(|o| data_of(&file, o));
        out.push((data, globals));
    }
    out
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Виды сегментов и стороны у тех, что несут сведения о регионе или странице (T.88
/// §7.2, §7.4.1, §7.4.8); разбор до неизвестной длины или обрыва.
fn segments(data: &[u8]) -> Vec<(u8, Option<(u64, u64)>)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(number) = be32(data, pos) {
        let (Some(&flags), Some(&refer)) = (data.get(pos + 4), data.get(pos + 5)) else {
            break;
        };
        let mut at = pos + 5;
        let count = match refer >> 5 {
            7 => {
                let Some(long) = be32(data, at) else {
                    break;
                };
                let count = (long & 0x1fff_ffff) as usize;
                at += 4 + (count + 1).div_ceil(8);
                count
            }
            5 | 6 => break,
            short => {
                at += 1;
                usize::from(short)
            }
        };
        let size = match number {
            0..=256 => 1,
            257..=65_536 => 2,
            _ => 4,
        };
        at += count * size + if flags & 0x40 != 0 { 4 } else { 1 };
        let Some(length) = be32(data, at) else {
            break;
        };
        at += 4;
        let kind = flags & 0x3f;
        let region = matches!(
            kind,
            4 | 6 | 7 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 | 48
        );
        let sides = if region {
            be32(data, at)
                .zip(be32(data, at + 4))
                .map(|(w, h)| (u64::from(w), u64::from(h)))
        } else {
            None
        };
        out.push((kind, sides));
        if length == u32::MAX {
            break;
        }
        pos = at + length as usize;
    }
    out
}

/// Итог одного потока: площадь страницы, сумма площадей generic region (36, 38, 39) и
/// всех регионов.
#[derive(Default)]
struct Areas {
    page: Option<u64>,
    generic: u64,
    all: u64,
}

fn areas(data: &[u8]) -> Areas {
    let mut areas = Areas::default();
    for (kind, sides) in segments(data) {
        let Some((w, h)) = sides else {
            continue;
        };
        match kind {
            48 => {
                areas.page.get_or_insert(w * h);
            }
            36 | 38 | 39 => {
                areas.generic += w * h;
                areas.all += w * h;
            }
            _ => areas.all += w * h,
        }
    }
    areas
}

#[test]
#[ignore]
fn corpus_jbig2_regions_within_page_area() {
    let mut paths: Vec<PathBuf> = std::fs::read_to_string(corpus().join("s112/stand_list.txt"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| PathBuf::from(l.split_once('\t').map_or(l, |(path, _)| path)))
        .collect();
    pdfs(corpus(), &mut paths);
    paths.sort();
    paths.dedup();
    paths.retain(|p| !closed(&p.to_string_lossy()));
    let out = out_dir();
    eprintln!("corpus_jbig2: output {}", out.display());
    std::fs::create_dir_all(&out).unwrap();

    // Потоки по сумме: данные, глобальные и число вхождений.
    type Found = (Vec<u8>, Option<Vec<u8>>, usize);
    let mut streams: BTreeMap<String, Found> = BTreeMap::new();
    let (mut named, mut files, mut total) = (0usize, 0usize, 0usize);
    for path in &paths {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        // Имя кодека в байтах файла (не только в `/Filter` потока).
        named += usize::from(bytes.windows(12).any(|w| w == b"/JBIG2Decode"));
        let found = jbig2_streams(bytes);
        if found.is_empty() {
            continue;
        }
        files += 1;
        total += found.len();
        for (data, globals) in found {
            let mut hasher = Sha256::new();
            hasher.update(&data);
            if let Some(g) = &globals {
                hasher.update(g);
            }
            let name: String = hasher.finalize()[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let target = out.join(format!("{name}.jb2"));
            if !target.exists() {
                std::fs::write(&target, &data).unwrap();
                if let Some(g) = &globals {
                    std::fs::write(out.join(format!("{name}.globals")), g).unwrap();
                }
            }
            streams.entry(name).or_insert((data, globals, 0)).2 += 1;
        }
    }
    eprintln!(
        "corpus_jbig2: файлов {} просмотрено, с именем /JBIG2Decode {named}, с потоками \
         JBIG2 {files}, потоков {total}, разных {}",
        paths.len(),
        streams.len()
    );

    let mut kinds: BTreeMap<u8, usize> = BTreeMap::new();
    let mut verdicts: BTreeMap<String, usize> = BTreeMap::new();
    let (mut generic_over, mut rule_over, mut all_over, mut max_ratio) =
        (0usize, 0usize, 0usize, 0f64);
    for (name, (data, globals, count)) in &streams {
        for (kind, _) in segments(data)
            .into_iter()
            .chain(globals.iter().flat_map(|g| segments(g)))
        {
            *kinds.entry(kind).or_default() += count;
        }
        let verdict = match ifpdf_image::scan(data) {
            Ok(_) => "Ok".to_string(),
            Err(error) => {
                let text = error.to_string();
                text.split(':').take(2).collect::<Vec<_>>().join(":")
            }
        };
        *verdicts.entry(verdict).or_default() += count;
        let areas = areas(data);
        if let Some(page) = areas.page.filter(|&p| p > 0) {
            max_ratio = max_ratio.max(areas.all as f64 / page as f64);
            if areas.generic > page {
                generic_over += count;
                eprintln!("{name}: generic {} > страница {page}", areas.generic);
            }
            if areas.generic > PAGES * page {
                rule_over += count;
            }
            if areas.all > page {
                all_over += count;
            }
        }
    }
    eprintln!("corpus_jbig2: виды сегментов (вхождения) {kinds:?}");
    eprintln!("corpus_jbig2: scan {verdicts:?}");
    eprintln!(
        "corpus_jbig2: сумма generic region > страницы — {generic_over}, > {PAGES} страниц \
         (правило) — {rule_over}, всех регионов > страницы — {all_over}; наибольшее \
         отношение суммы всех регионов к странице {max_ratio:.3}"
    );
    // Для сравнения — фикстуры `hayro-jbig2/tests` (М5): у них сумма бывает больше.
    let mut names: Vec<_> =
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "jb2"))
            .collect();
    names.sort();
    let mut over = Vec::new();
    for path in &names {
        let areas = areas(&std::fs::read(path).unwrap());
        if let Some(page) = areas.page
            && areas.generic > page
        {
            over.push(format!(
                "{} ({:.3})",
                path.file_stem().unwrap().to_string_lossy(),
                areas.generic as f64 / page as f64
            ));
        }
    }
    eprintln!(
        "фикстуры: {} из {} — сумма generic region больше страницы: {}",
        over.len(),
        names.len(),
        over.join(", ")
    );
    assert_eq!(
        rule_over, 0,
        "потоки, где сумма generic region больше {PAGES} площадей страницы"
    );
}
