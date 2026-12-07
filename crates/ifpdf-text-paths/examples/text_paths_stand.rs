//! Стенд П1 S1-55 (бриф, шаг 7; проверка (г)): перевод файлов корпуса в памяти, отказ —
//! кодом, иначе пластины `ifpdf-render` исходника и выхода на 72 dpi по всем страницам (у
//! страниц `prod` с глифами мельче 10 pt — и на 300 dpi), строение (шрифтов в выходе —
//! столько, сколько назвал `Report`), время и размер; `gs -dNoOutputFonts` — время и размер
//! отчётом, его выход — пол отношения (г) на страницах выше порога (решение 2 координатора
//! по второй остановке П1, `review.md`).
//!
//! Запуск: `cargo run -p ifpdf-text-paths --example text_paths_stand -- <список> <выход>
//! <папка gs>`; список — строки «группа<TAB>путь» (`pub`, `web`, `prod`); выход —
//! `<выход>.files.tsv` (строка на файл) и `<выход>.pages.tsv` (строка на страницу
//! переведённого файла); папка gs — временная (`mktemp -d`), файл gs в ней удаляется после
//! каждого входа. Готовые файлы при перезапуске пропускаются. Метка `prod` — имя файла без
//! пути и расширения (`bN-NN`, `prod-N`); имён шрифтов, красок и `/Info` в выходе нет.
//! `S155_E300_PAGES=<файл>` — ещё и 300 dpi на страницах из файла (строки «группа<TAB>файл
//! <TAB>страница…», как `<выход>.fail.tsv` сводки): перепроверка страниц, не прошедших
//! отношение на 72 dpi. `S155_REPORT_ONLY=1` — только перевод, запись и строение (без gs и
//! пластин).
//!
//! Оба вызова gs (`-dNoOutputFonts` и растр) — с картой движка (бриф П3, п. 1):
//! `-dNONATIVEFONTMAP -sFONTMAP=<карта> --permit-file-read=<папка карты>/`, карта —
//! `gsref::fonts::prepare(<папка gs>)`. `S155_NO_MAP=1` — без карты, как до П3 (растр без трёх
//! ключей, `-dNoOutputFonts` — только с `-dNONATIVEFONTMAP`): замер «карта применилась».
//!
//! П5 (бриф, п. 4): у страниц с текстом — три растра gs на 72 dpi (исходник, наш выход, выход
//! gs; по вызову на файл, `-sPageList`) и столбцы `<выход>.pages.tsv` после отметки: A =
//! E(исходник, наш), B = E(исходник, выход gs), C = E(наш, выход gs) («?» — нет растра или
//! размеры разные), признаки `t3r7`, `std`, `unemb`, `hidden` ([`Marks`]); у файла —
//! `kept_appearances`. E(наш, выход gs) на 72 dpi — столбец C (отметки `og72` нет).
//! `S155_KEEP=<папка>` — наш выход и выход gs каждого файла остаются в папке (снимки, п. 6).
#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_content::{
    Flow, Font, FontKind, Interpreter, Options as ContentOptions, Paint, PaintKind, Sink,
};
use ifpdf_font::{Fonts, Library, Limits as FontLimits};
use ifpdf_model::{Body, Bytes, Document, Limits, Object, SaveOptions};
use ifpdf_text_paths::{Invisible, Limits as TextLimits, TextPaths, Unembedded, codes, run};
use support::{Plate, shift, try_plates};

/// Предел gs на файл.
const GS_TIMEOUT: Duration = Duration::from_secs(300);

/// Ключи карты движка для gs (`-sFONTMAP`, `--permit-file-read`); пусто — без карты.
static MAP: OnceLock<Vec<String>> = OnceLock::new();

fn map_args() -> &'static [String] {
    MAP.get().map_or(&[], Vec::as_slice)
}

/// Признаки страницы исходника (П1, П5 п. 4): есть показ; tricky-шрифт у показа; глиф мельче
/// 10 pt (кегль по Trm); Type 3 в режиме 7 (`t3r7`); прочие случаи «по стандарту» (`std`):
/// режимы 2, 6, 7, режим 3 с показом после него, обводка при `Tz` ≠ 100 или с пунктиром, `Tm`
/// с поворотом или скосом; показ невстроенного шрифта (`unemb`); показ с `visible` = false
/// (`hidden`).
#[derive(Clone, Copy, Default)]
struct Marks {
    text: bool,
    tricky: bool,
    small: bool,
    t3r7: bool,
    std: bool,
    unemb: bool,
    hidden: bool,
}

struct Flags<'d, 'l> {
    fonts: Fonts<'d, 'l>,
    marks: Marks,
    /// Был показ в режиме 3.
    mode3: bool,
}

impl Sink for Flags<'_, '_> {
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        let m = &mut self.marks;
        m.text = true;
        if self.fonts.is_tricky(font).unwrap_or(false) {
            m.tricky = true;
        }
        if glyphs
            .iter()
            .filter_map(|g| g.matrix)
            .any(|t| t.exact[2].hypot(t.exact[3]) < 10.0)
        {
            m.small = true;
        }
        let text = &paint.state.text;
        let mode = text.render;
        let tm = &text.matrix.exact;
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        if matches!(font.kind, FontKind::Type3) && mode == 7 {
            m.t3r7 = true;
        }
        if matches!(mode, 2 | 6 | 7)
            || self.mode3 && mode != 3
            || stroke && (text.scale != 100.0 || !paint.state.line.dash.array.is_empty())
            || tm[1] != 0.0
            || tm[2] != 0.0
        {
            m.std = true;
        }
        if mode == 3 {
            self.mode3 = true;
        }
        if !font.embedded {
            m.unemb = true;
        }
        if !paint.visible {
            m.hidden = true;
        }
        Flow::Continue
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, _hidden: bool) -> Option<f64> {
        self.fonts.metrics(font, code).ok().map(|m| m.advance)
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let p = self.fonts.program(font).ok()?;
        match p.format {
            ifpdf_font::Format::Type1 | ifpdf_font::Format::Cff if !p.cid => {
                Some([p.matrix[0] as f32, p.matrix[1] as f32])
            }
            _ => None,
        }
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }
}

/// Признаки страниц исходника; страница, которую прогон не прошёл, — с текстом (мерится).
fn flags(doc: &Document, library: &Library) -> Vec<Marks> {
    let mut out = Vec::new();
    let interp = Interpreter::new(
        doc,
        ContentOptions {
            annotations: true,
            ..ContentOptions::default()
        },
    )
    .ok()
    .map(|i| i.value);
    for n in 1..=doc.page_count() {
        let mut f = Marks {
            text: true,
            ..Marks::default()
        };
        if let (Some(interp), Some(Ok(page)), Ok(fonts)) = (
            interp.as_ref(),
            doc.page(n),
            Fonts::new(doc, library, &FontLimits::default()),
        ) {
            let mut s = Flags {
                fonts,
                marks: Marks::default(),
                mode3: false,
            };
            if interp.run(&page, &mut s).is_ok() {
                f = s.marks;
            }
        }
        out.push(f);
    }
    out
}

/// Наибольшая глубина `q` в содержимом страниц.
fn q_depth(doc: &Document) -> usize {
    let mut far = 0;
    for n in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(n) else {
            continue;
        };
        let Ok(ops) = operators(doc, OpTarget::Page(&page)) else {
            continue;
        };
        let mut d = 0usize;
        for o in &ops {
            match o.name.as_slice() {
                b"q" => {
                    d += 1;
                    far = far.max(d);
                }
                b"Q" => d = d.saturating_sub(1),
                _ => {}
            }
        }
    }
    far
}

/// Словарей шрифтов верхнего уровня (`/Type /Font`, кроме потомков Type0) среди живых
/// объектов.
fn fonts_in(doc: &Document) -> usize {
    support::live(doc)
        .into_iter()
        .filter(
            |id| match doc.get(*id).ok().flatten().map(|p| p.body.clone()) {
                Some(Body::Object(Object::Dict(d))) => {
                    d.get(b"Type").and_then(Object::as_name) == Some(b"Font")
                        && !matches!(
                            d.get(b"Subtype").and_then(Object::as_name),
                            Some(b"CIDFontType0" | b"CIDFontType2")
                        )
                }
                _ => false,
            },
        )
        .count()
}

/// E двух страниц по всем пластинам; отказ рендера или разные наборы пластин — текстом.
fn edge(a: &Document, pa: usize, b: &Document, pb: usize, dpi: u32) -> Result<u32, String> {
    let x: Vec<Plate> = try_plates(a, pa, dpi).map_err(|e| format!("рендер a: {e}"))?;
    let y: Vec<Plate> = try_plates(b, pb, dpi).map_err(|e| format!("рендер b: {e}"))?;
    let names = |p: &[Plate]| p.iter().map(|(n, ..)| n.clone()).collect::<Vec<_>>();
    if names(&x) != names(&y) {
        return Err("наборы пластин".into());
    }
    let mut far = 0;
    for ((_, sa, w, h), (_, sb, ..)) in x.iter().zip(&y) {
        far = far.max(shift(sa, sb, *w, *h).1);
    }
    Ok(far)
}

/// Ожидание gs с пределом [`GS_TIMEOUT`]: код («timeout» — по пределу).
fn wait(child: std::io::Result<std::process::Child>, start: Instant) -> String {
    let Ok(mut child) = child else {
        return "spawn".into();
    };
    loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.code().map_or("signal".into(), |c| c.to_string()),
            Ok(None) if start.elapsed() > GS_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break "timeout".into();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break "wait".into(),
        }
    }
}

/// `gs -dNoOutputFonts`: время (мс), размер, код («timeout» — по пределу).
fn gs(input: &str, out: &Path) -> (u128, u64, String) {
    let _ = std::fs::remove_file(out);
    let start = Instant::now();
    let child = Command::new("gs")
        .args([
            "-q",
            "-dNOPAUSE",
            "-dBATCH",
            "-dSAFER",
            "-dNONATIVEFONTMAP",
            "-sDEVICE=pdfwrite",
            "-dNoOutputFonts",
        ])
        .args(map_args())
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let status = wait(child, start);
    let ms = start.elapsed().as_millis();
    let size = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    (ms, size, status)
}

/// Ключи растра gs (`pgmraw`, серый) с картой движка.
fn raster_cmd(dpi: u32) -> Command {
    let mut c = Command::new("gs");
    c.args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=pgmraw"])
        .args(if map_args().is_empty() {
            &[][..]
        } else {
            &["-dNONATIVEFONTMAP"][..]
        })
        .args(map_args())
        .arg(format!("-r{dpi}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// Растр gs страницы `page` файла `input`: отсчёты (чернила — 255 − серый), ширина, высота.
fn gs_raster(input: &Path, page: usize, dpi: u32, out: &Path) -> Result<Plate, String> {
    let status = raster_cmd(dpi)
        .arg(format!("-dFirstPage={page}"))
        .arg(format!("-dLastPage={page}"))
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(input)
        .status()
        .map_err(|_| "gs: запуск".to_string())?;
    if !status.success() {
        return Err("gs: растр".into());
    }
    let plate = read_pgm(out);
    let _ = std::fs::remove_file(out);
    plate
}

/// Растры gs страниц `list` (`-sPageList`) файла `input` на 72 dpi одним вызовом (П5 п. 4):
/// `<dir>/<tag><k>.pgm`, k — порядковый номер в списке с 1 (`measurements.md`, «Посадка 5»);
/// предел — [`GS_TIMEOUT`], как у `-dNoOutputFonts`. Код gs ≠ 0 — текстом.
fn gs_rasters(input: &Path, list: &str, dir: &Path, tag: &str) -> Result<(), String> {
    let start = Instant::now();
    let child = raster_cmd(72)
        .arg(format!("-sPageList={list}"))
        .arg(format!("-sOutputFile={}/{tag}%d.pgm", dir.display()))
        .arg(input)
        .spawn();
    match wait(child, start).as_str() {
        "0" => Ok(()),
        code => Err(format!("gs {tag}: {code}")),
    }
}

/// `pgmraw`: отсчёты (чернила — 255 − серый), ширина, высота.
fn read_pgm(path: &Path) -> Result<Plate, String> {
    let b = std::fs::read(path).map_err(|_| "gs: нет растра".to_string())?;
    // P5, ширина, высота, наибольшее; строки «# …» — комментарии (gs пишет свой).
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 && i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) == Some(&b'#') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let j = i;
        while i < b.len() && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&b[j..i]).into_owned());
    }
    let (w, h): (usize, usize) = match (fields.get(1), fields.get(2)) {
        (Some(w), Some(h)) => (w.parse().unwrap_or(0), h.parse().unwrap_or(0)),
        _ => (0, 0),
    };
    if w == 0 || h == 0 {
        return Err("gs: заголовок".into());
    }
    let data = b.get(i + 1..i + 1 + w * h).ok_or("gs: короткий растр")?;
    Ok(("gray".into(), data.iter().map(|v| 255 - v).collect(), w, h))
}

/// E двух растров gs; разные размеры — текстом.
fn pgm_edge(a: &Path, b: &Path) -> Result<u32, String> {
    let (a, b) = (read_pgm(a)?, read_pgm(b)?);
    if (a.2, a.3) != (b.2, b.3) {
        return Err("gs: размеры растров".into());
    }
    Ok(shift(&a.1, &b.1, a.2, a.3).1)
}

/// Список страниц для `-sPageList`: отрезки «a-b» через запятую.
fn page_list(pages: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < pages.len() {
        let mut j = i;
        while j + 1 < pages.len() && pages[j + 1] == pages[j] + 1 {
            j += 1;
        }
        out.push(if i == j {
            pages[i].to_string()
        } else {
            format!("{}-{}", pages[i], pages[j])
        });
        i = j + 1;
    }
    out.join(",")
}

/// E растров gs двух файлов на странице `page`.
fn gs_edge(one: &Path, two: &Path, page: usize, dpi: u32, tmp: &Path) -> Result<u32, String> {
    let a = gs_raster(one, page, dpi, &tmp.join("a.pgm"))?;
    let b = gs_raster(two, page, dpi, &tmp.join("b.pgm"))?;
    if (a.2, a.3) != (b.2, b.3) {
        return Err("gs: размеры растров".into());
    }
    Ok(shift(&a.1, &b.1, a.2, a.3).1)
}

/// Текст отказа — без имён (краски, шрифты): до первой скобки или кавычки.
fn plain(note: &str) -> String {
    note.split(['(', '[', '{', '"'])
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn open(bytes: Vec<u8>) -> Option<Document> {
    Document::open(Bytes::from(bytes), &Limits::default()).ok()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (list, out, gs_dir) = (&args[1], &args[2], Path::new(&args[3]));
    let report_only = std::env::var_os("S155_REPORT_ONLY").is_some();
    if !report_only && std::env::var_os("S155_NO_MAP").is_none() {
        let (map, _) = gsref::fonts::prepare(gs_dir).expect("карта gsref");
        let dir = map.parent().expect("папка карты");
        MAP.set(vec![
            format!("-sFONTMAP={}", map.display()),
            format!("--permit-file-read={}/", dir.display()),
        ])
        .expect("карта один раз");
    }
    let recheck: BTreeSet<(String, usize)> = std::env::var("S155_E300_PAGES")
        .ok()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut it = l.split('\t').skip(1);
            Some((it.next()?.to_string(), it.next()?.parse().ok()?))
        })
        .collect();
    let files_path = format!("{out}.files.tsv");
    let pages_path = format!("{out}.pages.tsv");
    let done: BTreeSet<String> = std::fs::read_to_string(&files_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split('\t').nth(1).map(str::to_string))
        .collect();
    let append = |p: &str| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap()
    };
    let (mut files, mut pages) = (append(&files_path), append(&pages_path));
    let library = Library::new(&FontLimits::default().freetype).unwrap();
    let plan = TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    };
    let gs_out = gs_dir.join("gs.pdf");
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let Some((group, path)) = line.split_once('\t') else {
            continue;
        };
        let label = if group == "prod" {
            Path::new(path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            path.to_string()
        };
        if done.contains(&label) {
            continue;
        }
        let mut f: Vec<String> = Vec::new();
        let input = std::fs::read(path).unwrap_or_default();
        f.push(format!("in_bytes={}", input.len()));
        let (Some(src), Some(mut doc)) = (open(input.clone()), open(input)) else {
            writeln!(files, "{group}\t{label}\topen_error").unwrap();
            continue;
        };
        let start = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            run(&mut doc, &plan, &TextLimits::default())
        }));
        f.push(format!("run_ms={}", start.elapsed().as_millis()));
        let report = match result {
            Err(_) => {
                writeln!(files, "{group}\t{label}\tpanic\t{}", f.join("\t")).unwrap();
                continue;
            }
            Ok(Err(e)) => {
                // Код и первое место (страница), без текста: в тексте могут быть имена.
                let page = e.places.first().map_or(0, |p| p.page);
                f.push(format!("page={page}"));
                // Причина отказа — у кодов, чей текст без имён шрифтов, до первого «/».
                if matches!(e.code, codes::NOT_READY | codes::LIMIT | codes::CONTEXT) {
                    let why = plain(&e.text);
                    f.push(format!(
                        "why={}",
                        why.split('/').next().unwrap_or("").trim()
                    ));
                }
                writeln!(files, "{group}\t{label}\t{}\t{}", e.code, f.join("\t")).unwrap();
                continue;
            }
            Ok(Ok(r)) => r,
        };
        // Перевод без изменений документ не трогает (обход «после» не запускался).
        if report.reachable == 0 {
            writeln!(files, "{group}\t{label}\tno_text\t{}", f.join("\t")).unwrap();
            continue;
        }
        let save = Instant::now();
        let saved = match catch_unwind(AssertUnwindSafe(|| doc.save(&SaveOptions::default()))) {
            Ok(Ok(s)) => s.bytes.to_vec(),
            _ => {
                writeln!(files, "{group}\t{label}\tsave_error\t{}", f.join("\t")).unwrap();
                continue;
            }
        };
        f.push(format!("save_ms={}", save.elapsed().as_millis()));
        f.push(format!("out_bytes={}", saved.len()));
        let ours = gs_dir.join("ours.pdf");
        let _ = std::fs::write(&ours, &saved);
        let Some(outdoc) = open(saved) else {
            writeln!(files, "{group}\t{label}\treopen_error\t{}", f.join("\t")).unwrap();
            continue;
        };
        f.push(format!("shows={}", report.shows));
        f.push(format!("forms={}", report.forms));
        f.push(format!("in_place={}", report.in_place));
        f.push(format!("freed={}", report.freed));
        f.push(format!("fonts_remain={}", report.fonts_remain.len()));
        f.push(format!("fonts_out={}", fonts_in(&outdoc)));
        f.push(format!("kept_appearances={}", report.kept_appearances));
        f.push(format!("q_in={}", q_depth(&src)));
        f.push(format!("q_out={}", q_depth(&outdoc)));
        // Причины оставшихся шрифтов (`Report::fonts_remain`, Р7): постоянные строки, без имён.
        let mut why: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, w) in &report.fonts_remain {
            *why.entry(*w).or_default() += 1;
        }
        let why: Vec<String> = why.iter().map(|(w, n)| format!("{w}:{n}")).collect();
        f.push(format!("remain_why={}", why.join("|")));
        if report_only {
            writeln!(files, "{group}\t{label}\tok\t{}", f.join("\t")).unwrap();
            continue;
        }
        let (gs_ms, gs_bytes, gs_status) = gs(path, &gs_out);
        f.push(format!("gs_ms={gs_ms}"));
        f.push(format!("gs_bytes={gs_bytes}"));
        f.push(format!("gs_status={gs_status}"));
        let gsdoc = if gs_status == "0" {
            std::fs::read(&gs_out).ok().and_then(open)
        } else {
            None
        };
        let marks = flags(&src, &library);
        let n = src.page_count();
        let same_pages = gsdoc.as_ref().is_some_and(|g| g.page_count() == n);
        let mark = |p: usize| {
            marks.get(p - 1).copied().unwrap_or(Marks {
                text: true,
                ..Marks::default()
            })
        };
        // Три растра gs страниц с текстом (П5 п. 4): исходник, наш выход, выход gs; по вызову
        // на файл, номер растра — порядковый.
        let text_pages: Vec<usize> = (1..=n).filter(|&p| mark(p).text).collect();
        let rdir = gs_dir.join("r");
        let _ = std::fs::remove_dir_all(&rdir);
        let _ = std::fs::create_dir_all(&rdir);
        let list = page_list(&text_pages);
        let r_src = gs_rasters(Path::new(path), &list, &rdir, "s");
        let r_ours = gs_rasters(&ours, &list, &rdir, "o");
        let r_gs = if same_pages {
            gs_rasters(&gs_out, &list, &rdir, "g")
        } else {
            Err("gs: нет выхода или другое число страниц".into())
        };
        let ordinal: BTreeMap<usize, usize> = text_pages
            .iter()
            .enumerate()
            .map(|(k, &p)| (p, k + 1))
            .collect();
        for p in 1..=n {
            let m = mark(p);
            let (text, tricky, small) = (m.text, m.tricky, m.small);
            let small = small && group == "prod" || recheck.contains(&(label.clone(), p));
            let mut row = vec![
                group.to_string(),
                label.clone(),
                p.to_string(),
                String::new(),
                "-".into(),
                "-".into(),
                "-".into(),
                u8::from(tricky).to_string(),
                u8::from(small).to_string(),
                String::new(),
                "-".into(),
                "-".into(),
                "-".into(),
                u8::from(m.t3r7).to_string(),
                u8::from(m.std).to_string(),
                u8::from(m.unemb).to_string(),
                u8::from(m.hidden).to_string(),
            ];
            let mut note = Vec::new();
            let measure = |dpi: u32| {
                catch_unwind(AssertUnwindSafe(|| edge(&src, p, &outdoc, p, dpi)))
                    .unwrap_or_else(|_| Err("паника рендера".into()))
            };
            // Пол (г): E(исходник, выход gs) рендером `ifpdf-render`; выход gs, который он не
            // рисует (например, запасное ICCBased Lab у Separation), — растрами gs обеих
            // сторон (`pgmraw`, метка «g»).
            let floor = |dpi: u32, note: &mut Vec<String>| -> String {
                let Some(g) = gsdoc.as_ref().filter(|_| same_pages) else {
                    note.push("gs: нет выхода или другое число страниц".into());
                    return "?".into();
                };
                match catch_unwind(AssertUnwindSafe(|| edge(&src, p, g, p, dpi))) {
                    Ok(Ok(v)) => v.to_string(),
                    _ => match gs_edge(Path::new(path), &gs_out, p, dpi, gs_dir) {
                        Ok(v) => format!("g{v}"),
                        Err(e) => {
                            note.push(e);
                            "?".into()
                        }
                    },
                }
            };
            if !text {
                row[3] = "-".into();
                writeln!(pages, "{}", row.join("\t")).unwrap();
                continue;
            }
            // A = E(исходник, наш), B = E(исходник, выход gs), C = E(наш, выход gs) растрами gs,
            // 72 dpi; нет растра или размеры разные — «?» и отметка.
            let k = ordinal[&p];
            let ras = |r: &Result<(), String>, tag: &str| {
                r.clone().map(|()| rdir.join(format!("{tag}{k}.pgm")))
            };
            let (s_, o_, g_) = (ras(&r_src, "s"), ras(&r_ours, "o"), ras(&r_gs, "g"));
            for (col, x, y) in [(10, &s_, &o_), (11, &s_, &g_), (12, &o_, &g_)] {
                match (x, y) {
                    (Ok(x), Ok(y)) => match pgm_edge(x, y) {
                        Ok(v) => row[col] = v.to_string(),
                        Err(e) => {
                            row[col] = "?".into();
                            note.push(e);
                        }
                    },
                    (Err(e), _) | (_, Err(e)) => {
                        row[col] = "?".into();
                        note.push(e.clone());
                    }
                }
            }
            note.dedup();
            match measure(72) {
                Ok(e) => {
                    row[3] = e.to_string();
                    if e > 2 {
                        row[5] = floor(72, &mut note);
                    }
                }
                Err(e) => {
                    row[3] = "err".into();
                    note.push(e);
                }
            }
            if small {
                match measure(300) {
                    Ok(e) => {
                        row[4] = e.to_string();
                        if e > 4 {
                            row[6] = floor(300, &mut note);
                            if let Ok(v) = gs_edge(&ours, &gs_out, p, 300, gs_dir) {
                                note.push(format!("og300={v}"));
                            }
                        }
                    }
                    Err(e) => {
                        row[4] = "err".into();
                        note.push(e);
                    }
                }
            }
            row[9] = note.iter().map(|n| plain(n)).collect::<Vec<_>>().join(";");
            writeln!(pages, "{}", row.join("\t")).unwrap();
        }
        let _ = std::fs::remove_dir_all(&rdir);
        // Снимки П5 (п. 6): `S155_KEEP=<папка>` — наш выход и выход gs остаются в ней.
        if let Some(keep) = std::env::var_os("S155_KEEP") {
            let name = label.replace(['/', ' '], "_");
            let keep = Path::new(&keep);
            let _ = std::fs::copy(&ours, keep.join(format!("{name}.ours.pdf")));
            let _ = std::fs::copy(&gs_out, keep.join(format!("{name}.gs.pdf")));
        }
        let _ = std::fs::remove_file(&gs_out);
        let _ = std::fs::remove_file(&ours);
        writeln!(files, "{group}\t{label}\tok\t{}", f.join("\t")).unwrap();
    }
}
