//! T8 `dense_query_time` (brief S1-253): `edges` queries on a dense A4 page built here, timed.
//! Release only: `cargo test --release -p ifpdf-geometry --test timing -- --ignored --nocapture`.
mod support;

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ifpdf_geometry::{
    Answer, DEFAULT_BUDGET, Flow, Hit, Limits, Options, PageGeometry, Query, Region, StrokeAs,
};
use ifpdf_model::Document;

/// An A4 page with `content` and the font `F`, the spaces of page S1.
fn page(content: &str) -> Document {
    support::open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R \
             /Resources << /ColorSpace << {} >> \
             /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>",
            support::SPACES
        )
        .into_bytes(),
        support::stream("", content.as_bytes()),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>".to_vec(),
        support::stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ add 0 0 0 4 -1 roll }",
        ),
    ])
}

/// A closed path of 8 cubics: a circle of radius `r` around the origin, an arc of 45° each.
fn blob(r: f64) -> String {
    let k = 4.0 / 3.0 * (std::f64::consts::PI / 16.0).tan() * r;
    let at = |i: usize| {
        let a = i as f64 * std::f64::consts::FRAC_PI_4;
        ([r * a.cos(), r * a.sin()], [-a.sin(), a.cos()])
    };
    let mut out = format!("{:.2} 0 m", r);
    for i in 0..8 {
        let ((p, u), (q, v)) = (at(i), at(i + 1));
        let _ = write!(
            out,
            " {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
            p[0] + k * u[0],
            p[1] + k * u[1],
            q[0] - k * v[0],
            q[1] - k * v[1],
            q[0],
            q[1]
        );
    }
    out.push_str(" h");
    out
}

/// Text of `n` glyphs, deterministic.
fn letters(n: usize, from: usize) -> String {
    let words = b"lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor ";
    (0..n)
        .map(|i| words[(from + i) % words.len()] as char)
        .collect()
}

/// The dense page of T8: 20 000 fills of 8 cubics under 200 nested rectangle clips, 5 000
/// dashed strokes with round joins, 30 000 glyphs at 6 pt, a text clip of 500 glyphs over a
/// fill, a crossing hatch field and one stroked path of 10^5 segments across the page.
fn dense() -> String {
    let mut c = String::with_capacity(16 << 20);
    for i in 0..200 {
        let d = f64::from(i) * 0.02;
        let _ = writeln!(
            c,
            "q {d:.2} {d:.2} {:.2} {:.2} re W n",
            595.0 - 2.0 * d,
            842.0 - 2.0 * d
        );
    }
    let shape = blob(1.8);
    c.push_str("0.5 g\n");
    for j in 0..200 {
        for i in 0..100 {
            let (x, y) = (8.0 + f64::from(i) * 5.8, 8.0 + f64::from(j) * 4.1);
            let _ = writeln!(c, "q 1 0 0 1 {x:.2} {y:.2} cm {shape} f Q");
        }
    }
    c.push_str(&"Q\n".repeat(200));
    c.push_str("q /CX CS 1 SCN 0.4 w 1 j [1.5 1] 0 d\n");
    for j in 0..100 {
        for i in 0..50 {
            let (x, y) = (6.0 + f64::from(i) * 11.6, 6.0 + f64::from(j) * 8.3);
            let _ = writeln!(c, "q 1 0 0 1 {x:.2} {y:.2} cm 0 0 m 3 2 l 6 0 l 9 2 l S Q");
        }
    }
    c.push_str("Q\n");
    c.push_str("BT /F 6 Tf 4.1 TL 0 g 12 828 Td\n");
    for line in 0..200 {
        let _ = writeln!(c, "({}) Tj T*", letters(150, line * 7));
    }
    c.push_str("ET\n");
    // The text clip of 500 glyphs over a fill.
    c.push_str("q BT 7 Tr /F 18 Tf 20 TL 60 400 Td\n");
    for line in 0..10 {
        let _ = writeln!(c, "({}) Tj T*", letters(50, line * 11));
    }
    c.push_str("ET /CY cs 1 scn 40 180 520 250 re f Q\n");
    // The hatch: 100 bars at 45° and 100 at -45°, 0.5 pt wide, crossing in one fill.
    c.push_str("0.2 g\n");
    for i in 0..100 {
        let x = 300.0 + f64::from(i) * 2.5;
        let _ = write!(
            c,
            "{x:.1} 50 m {:.1} 300 l {:.1} 300 l {:.1} 50 l h ",
            x - 250.0,
            x - 249.5,
            x + 0.5
        );
        let _ = write!(
            c,
            "{:.1} 50 m {:.1} 300 l {:.1} 300 l {:.1} 50 l h ",
            x - 250.0,
            x,
            x + 0.5,
            x - 249.5
        );
    }
    c.push_str("f\n");
    // One path of 10^5 segments across the page.
    c.push_str("q 0.3 w 0 G 10 600 m\n");
    for i in 1..=100_000 {
        let x = 10.0 + f64::from(i) * 0.00575;
        let y = 600.0 + 4.0 * (x / 20.0 * std::f64::consts::TAU).sin();
        let _ = writeln!(c, "{x:.4} {y:.3} l");
    }
    c.push_str("S Q\n");
    c
}

/// A query of radius 8.5 pt (3 mm) at `center`, `t` = 0.05 pt.
fn circle(center: [f64; 2], budget: Option<u64>) -> Query {
    let mut query = Query::default();
    query.region = Region::Circle {
        center,
        radius: 8.5,
    };
    query.tolerance = 0.05;
    query.strokes = StrokeAs::Outline;
    query.budget = budget;
    query
}

fn run(geometry: &PageGeometry, query: &Query) -> (Answer, Duration) {
    let start = Instant::now();
    let answer = geometry
        .edges(query, &mut |_: Hit<'_>| Flow::Continue)
        .expect("a query");
    (answer, start.elapsed())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "timing: release only"]
fn dense_query_time() {
    let doc = page(&dense());
    let page1 = doc.page(1).expect("page 1").expect("page");
    let start = Instant::now();
    let geometry = PageGeometry::new(&doc, &page1, &Options::default()).expect("a walk");
    let prepare = start.elapsed();
    // 900 queries on a 30 x 30 grid over the page, 100 on a 10 x 10 grid in the text clip.
    let mut centers = Vec::new();
    for j in 0..30 {
        for i in 0..30 {
            centers.push([10.0 + f64::from(i) * 19.3, 10.0 + f64::from(j) * 28.0]);
        }
    }
    for j in 0..10 {
        for i in 0..10 {
            centers.push([70.0 + f64::from(i) * 45.0, 232.0 + f64::from(j) * 17.0]);
        }
    }
    let mut times = Vec::new();
    let mut works = Vec::new();
    let mut gave_up = 0;
    for center in &centers {
        let (answer, time) = run(&geometry, &circle(*center, Some(DEFAULT_BUDGET)));
        gave_up += usize::from(!matches!(answer, Answer::Done { .. }));
        times.push(time);
        works.push(answer.work());
    }
    times.sort();
    works.sort_unstable();
    let at = |q: usize| times[(times.len() * q).div_ceil(100) - 1];
    let work_p99 = works[(works.len() * 99).div_ceil(100) - 1];
    let work_max = works[works.len() - 1];
    println!(
        "T8 dense: prepare {:.0} ms; queries {}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms; work \
         p99 {work_p99}, max {work_max}; gave up {gave_up}",
        ms(prepare),
        centers.len(),
        ms(at(50)),
        ms(at(99)),
        ms(times[times.len() - 1]),
    );
    // The give-up query: one path of 4 x DEFAULT_BUDGET segments, all within the circle, on its
    // own page with `Limits::points` raised, and the interpreter's segments of open paths.
    let n = 4 * DEFAULT_BUDGET;
    let mut long = String::with_capacity(n as usize * 12);
    long.push_str("0 g 300 400 m\n");
    for i in 1..=n {
        let _ = writeln!(long, "{} {} l", 300 + i % 5, 400 + (i / 5) % 5);
    }
    long.push_str("h f\n");
    let doc2 = page(&long);
    let page2 = doc2.page(1).expect("page 1").expect("page");
    let mut options = Options::default();
    let mut limits = Limits::default();
    limits.points = 4 * n;
    limits.content.segments = 2 * n as usize;
    options.limits = limits;
    let big = PageGeometry::new(&doc2, &page2, &options).expect("a walk");
    let (answer, give_up) = run(&big, &circle([302.0, 402.0], Some(DEFAULT_BUDGET)));
    println!(
        "T8: prepare {:.0} ms; queries {}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms; work p99 \
         {work_p99}, max {work_max}; gave up {gave_up}; DEFAULT_BUDGET {DEFAULT_BUDGET}; the \
         give-up query ({n} segments): gave up {} after {:.3} ms, work {}",
        ms(prepare),
        centers.len(),
        ms(at(50)),
        ms(at(99)),
        ms(times[times.len() - 1]),
        matches!(answer, Answer::GaveUp { .. }),
        ms(give_up),
        answer.work()
    );
    assert_eq!(gave_up, 0, "no query gives up at DEFAULT_BUDGET");
    assert!(
        ms(at(99)) <= 8.0,
        "p99 {:.3} ms over 8 ms (half a 60 Hz frame)",
        ms(at(99))
    );
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
}
