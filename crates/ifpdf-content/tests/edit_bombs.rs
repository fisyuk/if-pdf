//! Бомбы A7 части 3б (бриф S1-26): `taken_names` на 1 000 вложенных и 10⁴ общих формах;
//! по ревью диффа посадки 2 — план изоляции и `Rewrite` на 270 страницах по 1 МиБ
//! (бюджет распаковки на страницу и на поток); по ревью безопасности посадки 2 — цепочка
//! 10⁵ вложенных форм, 1 000 потоков по 1 МиБ в одном `Rewrite`, повторы с разными
//! ответами у страниц. Бомбы надпечатки (`place`) — в продукте, `pdfe-overlay/tests/
//! bombs.rs` (бриф S1-62, П-Д2). Только release, по одной:
//! `cargo test --release -p ifpdf-content --test edit_bombs -- --ignored --exact <имя>`;
//! пик памяти — `/usr/bin/time -l` на бинарнике теста с тем же фильтром.
use std::time::Instant;

use ifpdf_content::edit::{Rewrite, Scope, plan_pages, taken_names};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_cos::testing::zlib;
use ifpdf_model::{Bytes, Document, EditOptions, Limits};
use ifpdf_model::{ErrorKind, ObjId};

/// PDF 1.7 из тел объектов 1…n по порядку (номер = место + 1); тело пишется прямо в
/// выход, без промежуточных копий.
fn file(count: u32, body: impl Fn(u32, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::with_capacity(count as usize);
    for number in 1..=count {
        offsets.push(out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        body(number, &mut out);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", count + 1).as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            count + 1
        )
        .as_bytes(),
    );
    out
}

fn stream_into(out: &mut Vec<u8>, dict: &str, data: &[u8]) {
    out.extend_from_slice(format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
}

fn open(bytes: Vec<u8>) -> Document {
    let limits = Limits {
        entries: 200_000,
        ..Limits::default()
    };
    Document::open(Bytes::from(bytes), &limits).expect("файл открывается")
}

/// Документ из `pages` страниц под одним узлом: 1 каталог, 2 узел, 3… страницы
/// (словарь — `page(k)`), дальше `rest` объектов (`body(номер, k)`, k с 0).
fn many(
    pages: u32,
    rest: u32,
    page: impl Fn(u32) -> String,
    body: impl Fn(u32, u32, &mut Vec<u8>),
) -> Vec<u8> {
    file(2 + pages + rest, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => {
            out.extend_from_slice(b"<< /Type /Pages /Kids [");
            for k in 0..pages {
                out.extend_from_slice(format!("{} 0 R ", 3 + k).as_bytes());
            }
            out.extend_from_slice(format!("] /Count {pages} >>").as_bytes());
        }
        n if n < 3 + pages => out.extend_from_slice(page(n - 3).as_bytes()),
        n => body(n, n - 3 - pages, out),
    })
}

/// 270 страниц по 1 МиБ своего содержимого (вместе больше 256 МиБ бюджета распаковки):
/// план изоляции с занятыми именами (как у надпечатки сверху) и одни занятые имена (как
/// снизу) на все страницы одним вызовом и `Rewrite` с правкой в каждой части одним
/// `apply` — `Ok`: бюджет — на страницу и на поток, как у интерпретатора (ревью диффа
/// посадки 2, п. 1). Файл — без сжатия (283 МБ), пределы разбора документа —
/// `file_bytes` 1 ГиБ. Тот же случай с `place` — в продукте (бриф S1-62, П-Д2).
#[test]
#[ignore = "бомба A7: release, по одной"]
fn plan_and_rewrite_on_270_pages_of_1_mib() {
    const PAGES: u32 = 270;
    const UNIT: &[u8] = b"0 0 10 10 re f\n";
    let data = UNIT.repeat((1 << 20) / UNIT.len() + 1);
    let bytes = many(
        PAGES,
        PAGES,
        |k| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
                 /Contents {} 0 R >>",
                3 + PAGES + k
            )
        },
        |_, _, out| stream_into(out, "", &data),
    );
    let limits = Limits {
        entries: 200_000,
        file_bytes: 1 << 30,
        ..Limits::default()
    };
    let pages: Vec<usize> = (1..=PAGES as usize).collect();
    let doc = Document::open(Bytes::from(bytes.clone()), &limits).unwrap();
    for isolate in [true, false] {
        let start = Instant::now();
        let plans = plan_pages(&doc, &pages, isolate, true).unwrap();
        println!(
            "plan-270x1mib-{isolate}\t{:.3} с",
            start.elapsed().as_secs_f64()
        );
        assert_eq!(plans.len(), PAGES as usize);
    }
    let mut doc = Document::open(Bytes::from(bytes), &limits).unwrap();
    let mut rewrite = Rewrite::new();
    for k in 0..PAGES {
        rewrite.insert(Scope::Object, part(3 + PAGES + k, 0), b"q Q".to_vec());
    }
    let start = Instant::now();
    let done = rewrite.apply(&mut doc, &EditOptions::default()).unwrap();
    println!("rewrite-270x1mib\t{:.3} с", start.elapsed().as_secs_f64());
    assert_eq!(done.streams.len(), PAGES as usize);
}

/// `taken_names` страницы с цепочкой из 1 000 вложенных форм и 10⁴ общих форм ≤ 1 с.
#[test]
#[ignore = "бомба A7: release, по одной"]
fn taken_names_nested_and_shared() {
    const CHAIN: u32 = 1_000;
    const SHARED: u32 = 10_000;
    // 1 каталог, 2 узел, 3 и 4 страницы, 5 содержимое, 6 ресурсы общих форм,
    // 7…1006 цепочка, 1007…11006 общие формы.
    let chain = |k: u32| 7 + k;
    let shared = |k: u32| 7 + CHAIN + k;
    let bytes = file(6 + CHAIN + SHARED, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        3 | 4 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources 6 0 R \
              /Contents 5 0 R >>",
        ),
        5 => {
            let mut data = b"/C0 Do".to_vec();
            for k in 0..SHARED {
                data.extend_from_slice(format!(" /S{k} Do").as_bytes());
            }
            stream_into(out, "", &data);
        }
        6 => {
            out.extend_from_slice(format!("<< /XObject << /C0 {} 0 R", chain(0)).as_bytes());
            for k in 0..SHARED {
                out.extend_from_slice(format!(" /S{k} {} 0 R", shared(k)).as_bytes());
            }
            out.extend_from_slice(b" >> >>");
        }
        n if n < shared(0) => {
            let k = n - chain(0);
            let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
            if k + 1 < CHAIN {
                stream_into(
                    out,
                    &format!(
                        "{form} /Resources << /XObject << /N {} 0 R >> >>",
                        chain(k + 1)
                    ),
                    b"/N Do",
                );
            } else {
                // Последняя форма цепочки — без своих ресурсов: имя берёт у страницы.
                stream_into(out, form, b"/Deep 12 Tf");
            }
        }
        n => {
            let k = n - shared(0);
            stream_into(
                out,
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
                format!("/G{k} gs").as_bytes(),
            );
        }
    });
    let doc = open(bytes);
    let start = Instant::now();
    let taken = taken_names(&doc, &[1, 2]).unwrap();
    let spent = start.elapsed().as_secs_f64();
    println!("taken-names-nested\t{spent:.3} с\tимён {}", taken.len());
    assert!(taken.iter().any(|(_, name)| name.as_bytes() == b"Deep"));
    assert!(spent <= 1.0, "{spent} с");
}

fn part(id: u32, offset: usize) -> Pos {
    Pos {
        stream: StreamRef::Contents {
            part: 0,
            id: ObjId::new(id, 0),
        },
        offset: offset as u64,
    }
}

/// Одна страница с содержимым `data` (объект 4).
fn one_page(data: &[u8]) -> Vec<u8> {
    file(4, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
              /Contents 4 0 R >>",
        ),
        _ => stream_into(out, "", data),
    })
}

/// `Rewrite` с 10⁶ правок в одном потоке ≤ 2 с.
#[test]
#[ignore = "бомба A7: release, по одной"]
fn rewrite_million_edits() {
    const UNIT: &[u8] = b"0 g\n";
    let data = UNIT.repeat(1_000_000);
    let mut doc = open(one_page(&data));
    let mut rewrite = Rewrite::new();
    for k in (0..1_000_000).rev() {
        rewrite.insert(Scope::Object, part(4, k * UNIT.len()), b" ".to_vec());
    }
    let start = Instant::now();
    let done = rewrite.apply(&mut doc, &EditOptions::default()).unwrap();
    let spent = start.elapsed().as_secs_f64();
    println!("rewrite-1e6\t{spent:.3} с");
    assert_eq!(done.streams.len(), 1);
    assert!(spent <= 2.0, "{spent} с");
}

/// `Scope::Page` на каждой из 10 000 страниц одним `apply` ≤ 2 с (индекс — раз).
#[test]
#[ignore = "бомба A7: release, по одной"]
fn rewrite_page_scope_on_10000_pages() {
    const PAGES: u32 = 10_000;
    let bytes = file(2 + 2 * PAGES, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => {
            out.extend_from_slice(b"<< /Type /Pages /Kids [");
            for page in 0..PAGES {
                out.extend_from_slice(format!("{} 0 R ", 3 + page).as_bytes());
            }
            out.extend_from_slice(format!("] /Count {PAGES} >>").as_bytes());
        }
        n if n < 3 + PAGES => out.extend_from_slice(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
                 /Contents {} 0 R >>",
                n + PAGES
            )
            .as_bytes(),
        ),
        _ => stream_into(out, "", b"1 0 0 rg 0 0 1 1 re f"),
    });
    let mut doc = open(bytes);
    let mut rewrite = Rewrite::new();
    for page in 1..=PAGES {
        let id = 3 + PAGES + page - 1;
        rewrite.replace(
            Scope::Page(page as usize),
            Span {
                from: part(id, 0),
                to: part(id, 8),
            },
            b"0 0 0 1 k".to_vec(),
        );
    }
    let start = Instant::now();
    let done = rewrite.apply(&mut doc, &EditOptions::default()).unwrap();
    let spent = start.elapsed().as_secs_f64();
    println!("rewrite-page-10000\t{spent:.3} с");
    assert_eq!(done.streams.len(), PAGES as usize);
    assert!(spent <= 2.0, "{spent} с");
}

/// Правка, раздувающая поток сверх `file_bytes`, — `Limit`, документ прежний.
#[test]
#[ignore = "бомба A7: release, по одной"]
fn rewrite_over_file_bytes() {
    let mut doc = open(one_page(b"0 g"));
    let limit = Limits::default().file_bytes;
    let mut rewrite = Rewrite::new();
    rewrite.insert(Scope::Object, part(4, 3), vec![b' '; limit + 1]);
    let start = Instant::now();
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    println!("rewrite-over-limit\t{:.3} с", start.elapsed().as_secs_f64());
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(doc.store().changed().count(), 0);
}

/// Цепочка из 10⁵ вложенных форм: `taken_names` и план изоляции с занятыми именами —
/// `Limit` (глубже `Limits::depth`), без паники и переполнения стека (ревью безопасности
/// посадки 2, п. 3). Тот же случай с `place` — в продукте (бриф S1-62, П-Д2).
#[test]
#[ignore = "бомба A7: release, по одной"]
fn chain_of_100000_forms() {
    const CHAIN: u32 = 100_000;
    // 1 каталог, 2 узел, 3 страница, 4 содержимое, 5… цепочка.
    let bytes = file(4 + CHAIN, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject \
              << /C 5 0 R >> >> /Contents 4 0 R >>",
        ),
        4 => stream_into(out, "", b"/C Do"),
        n => {
            let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
            if n < 4 + CHAIN {
                stream_into(
                    out,
                    &format!("{form} /Resources << /XObject << /N {} 0 R >> >>", n + 1),
                    b"/N Do",
                );
            } else {
                stream_into(out, form, b"/Deep 12 Tf");
            }
        }
    });
    let doc = Document::open(
        Bytes::from(bytes),
        &Limits {
            entries: 200_000,
            ..Limits::default()
        },
    )
    .unwrap();
    let start = Instant::now();
    let taken = taken_names(&doc, &[1]).map(|_| ()).map_err(|e| e.kind);
    let planned = plan_pages(&doc, &[1], true, true)
        .map(|_| ())
        .map_err(|e| e.kind);
    println!(
        "chain-100000\t{:.3} с\t{taken:?} {planned:?}",
        start.elapsed().as_secs_f64()
    );
    assert_eq!(taken, Err(ErrorKind::Limit));
    assert_eq!(planned, Err(ErrorKind::Limit));
}

/// 1 000 потоков по 1 МиБ распакованных (Flate) с правкой в каждом одним `apply`:
/// распакованное освобождается поток за потоком, новые данные вызова — не больше
/// `file_bytes` (256 МиБ): `Limit`, документ прежний; пик памяти — снаружи (ревью
/// безопасности посадки 2, п. 1).
#[test]
#[ignore = "бомба A7: release, по одной"]
fn rewrite_1000_streams_of_1_mib() {
    const PAGES: u32 = 1_000;
    const UNIT: &[u8] = b"0 0 10 10 re f\n";
    let packed = zlib(&UNIT.repeat((1 << 20) / UNIT.len() + 1));
    let bytes = many(
        PAGES,
        PAGES,
        |k| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
                 /Contents {} 0 R >>",
                3 + PAGES + k
            )
        },
        |_, _, out| stream_into(out, "/Filter /FlateDecode", &packed),
    );
    let mut doc = open(bytes);
    let mut rewrite = Rewrite::new();
    for k in 0..PAGES {
        rewrite.insert(Scope::Object, part(3 + PAGES + k, 0), b"q Q".to_vec());
    }
    let start = Instant::now();
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    println!(
        "rewrite-1000x1mib\t{:.3} с\t{}",
        start.elapsed().as_secs_f64(),
        error.message
    );
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("new data of the call"),
        "{}",
        error.message
    );
    assert_eq!(doc.store().changed().count(), 0);
}

/// Общая форма без своих ресурсов в 1 МиБ с десятью встроенными изображениями
/// `/CS /CSk`, у каждой из 1 024 страниц свой набор `/CSk` (1 или 3 компоненты): ответы
/// у страниц разные, форма читается заново — повторы из общего бюджета вызова, сверх
/// 256 МиБ — `Limit` (ревью безопасности посадки 2, п. 2).
#[test]
#[ignore = "бомба A7: release, по одной"]
fn repeated_reads_with_other_answers_are_bounded() {
    const PAGES: u32 = 1_024;
    const UNIT: &[u8] = b"0 0 1 1 re f\n";
    let mut big = Vec::new();
    for k in 0..10 {
        big.extend_from_slice(format!("BI /W 1 /H 1 /CS /CS{k} /BPC 8 ID abc EI\n").as_bytes());
    }
    while big.len() < 1 << 20 {
        big.extend_from_slice(UNIT);
    }
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    // 3…1026 страницы, 1027 форма, 1028… содержимое.
    let shared = 3 + PAGES;
    let bytes = many(
        PAGES,
        1 + PAGES,
        |k| {
            let spaces: Vec<String> = (0..10)
                .map(|bit| {
                    let space = if k >> bit & 1 == 1 { rgb } else { gray };
                    format!("/CS{bit} {space}")
                })
                .collect();
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject \
                 << /X1 {shared} 0 R >> /ColorSpace << {} >> >> /Contents {} 0 R >>",
                spaces.join(" "),
                shared + 1 + k
            )
        },
        |_, k, out| match k {
            0 => stream_into(
                out,
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                &big,
            ),
            _ => stream_into(out, "", b"/X1 Do"),
        },
    );
    let doc = open(bytes);
    let pages: Vec<usize> = (1..=PAGES as usize).collect();
    let start = Instant::now();
    let error = taken_names(&doc, &pages).unwrap_err();
    println!(
        "repeated-reads\t{:.3} с\t{}",
        start.elapsed().as_secs_f64(),
        error.message
    );
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("shared-stream re-read"),
        "{}",
        error.message
    );
    // Те же страницы по одной — без отказа: повторов в одном вызове нет.
    assert!(taken_names(&doc, &[1]).is_ok() && taken_names(&doc, &[PAGES as usize]).is_ok());
}

/// Поиск имени пространства у вызывающих через цепочку из 1 000 форм (ревью безопасности
/// посадки 2, п. 4): одно имя `/CS0` у 100 000 встроенных изображений самой глубокой
/// формы — итог запоминается на кадрах, ≤ 1 с; 20 000 разных имён, которых нет нигде, —
/// каждое проходит всю цепочку, шагов больше 2^22 — `Limit`.
#[test]
#[ignore = "бомба A7: release, по одной"]
fn lookups_through_a_deep_chain() {
    const CHAIN: u32 = 1_000;
    let build = |inner: &[u8]| {
        file(4 + CHAIN, |number, out| match number {
            1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
            2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            3 => out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << \
                  /ColorSpace << /CS0 /DeviceGray >> /XObject << /C 5 0 R >> >> \
                  /Contents 4 0 R >>",
            ),
            4 => stream_into(out, "", b"/C Do"),
            n => {
                let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
                if n < 4 + CHAIN {
                    stream_into(
                        out,
                        &format!("{form} /Resources << /XObject << /N {} 0 R >> >>", n + 1),
                        b"/N Do",
                    );
                } else {
                    stream_into(out, &format!("{form} /Resources << >>"), inner);
                }
            }
        })
    };
    let mut same = Vec::new();
    for _ in 0..100_000 {
        same.extend_from_slice(b"BI /W 1 /H 1 /CS /CS0 /BPC 8 ID x EI\n");
    }
    let doc = open(build(&same));
    let start = Instant::now();
    let taken = taken_names(&doc, &[1]);
    let spent = start.elapsed().as_secs_f64();
    println!(
        "lookups-same-name\t{spent:.3} с\t{:?}",
        taken.as_ref().map(|t| t.len()).map_err(|e| e.kind)
    );
    assert!(taken.is_ok() && spent <= 1.0, "{spent} с");
    let mut distinct = Vec::new();
    for k in 0..20_000 {
        distinct.extend_from_slice(format!("BI /W 1 /H 1 /CS /N{k} /BPC 8 ID x EI\n").as_bytes());
    }
    let doc = open(build(&distinct));
    let start = Instant::now();
    let error = taken_names(&doc, &[1]).unwrap_err();
    println!(
        "lookups-distinct-names\t{:.3} с\t{}",
        start.elapsed().as_secs_f64(),
        error.message
    );
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("step limit exceeded in the search"),
        "{}",
        error.message
    );
}
