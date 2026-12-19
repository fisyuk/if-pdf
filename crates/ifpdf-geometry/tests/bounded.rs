//! T7 `bounded` (brief S1-253): one test per code path of the bounds of `PageGeometry::new`,
//! `ink`, `edges` and `piece_info`.
mod support;

use ifpdf_geometry::{
    Answer, DEFAULT_BUDGET, Error, Flow, Hit, InkPaths, Options, PageGeometry, Query, Region, Ring,
    TreeOptions, Warning, piece_info,
};
use ifpdf_host::Cancel;
use ifpdf_model::Document;
use support::{open, s1, stream, with_content};

fn walk(doc: &Document, options: &Options) -> Result<PageGeometry, Error> {
    let page = doc.page(1).expect("page 1").expect("page");
    PageGeometry::new(doc, &page, options)
}

fn codes(warnings: &[Warning]) -> Vec<&'static str> {
    warnings.iter().map(|w| w.code).collect()
}

fn ask(geometry: &PageGeometry, query: &Query) -> Result<Answer, Error> {
    geometry.edges(query, &mut |_: Hit<'_>| Flow::Continue)
}

#[test]
fn limits_of_the_walk_and_of_ink() {
    let mut options = Options::default();
    options.limits.objects = 2;
    assert_eq!(
        walk(&s1(), &options).expect_err("objects").code(),
        "geometry.limit"
    );
    let mut options = Options::default();
    options.limits.points = 10;
    assert_eq!(
        walk(&s1(), &options).expect_err("points").code(),
        "geometry.limit"
    );
    let mut options = Options::default();
    options.limits.flattened = 10;
    let geometry = walk(&s1(), &options).expect("a walk");
    let error = geometry
        .ink(b"X", 0.1, &Cancel::new())
        .expect_err("flattened");
    assert_eq!(error.code(), "geometry.limit");
}

/// A page with a `/PieceInfo` of one entry.
fn piece_page() -> Document {
    open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] \
           /PieceInfo << /App << /Private 1 >> >> >>"
            .to_vec(),
    ])
}

#[test]
fn the_cancel_flag() {
    let cancel = Cancel::new();
    cancel.cancel();
    let mut options = Options::default();
    options.cancel = cancel.clone();
    assert_eq!(
        walk(&s1(), &options).expect_err("new").code(),
        "geometry.cancelled"
    );
    let geometry = walk(&s1(), &Options::default()).expect("a walk");
    let error = geometry.ink(b"X", 0.1, &cancel).expect_err("ink");
    assert_eq!(error.code(), "geometry.cancelled");
    let mut query = Query::default();
    query.cancel = cancel.clone();
    let error = ask(&geometry, &query).expect_err("edges");
    assert_eq!(error.code(), "geometry.cancelled");
    let doc = piece_page();
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = TreeOptions::default();
    options.cancel = cancel;
    let error = piece_info(&doc, &page, &options).expect_err("piece_info");
    assert_eq!(error.code(), "geometry.cancelled");
}

#[test]
fn tolerances() {
    let geometry = walk(&s1(), &Options::default()).expect("a walk");
    let doc = piece_page();
    let page = doc.page(1).expect("page 1").expect("page");
    for t in [0.0, -1.0, f64::NAN] {
        let error = geometry.ink(b"X", t, &Cancel::new()).expect_err("ink");
        assert_eq!(error.code(), "geometry.options", "ink at {t}");
        let mut options = TreeOptions::default();
        options.tolerance = t;
        let error = piece_info(&doc, &page, &options).expect_err("piece_info");
        assert_eq!(error.code(), "geometry.options", "piece_info at {t}");
        let mut query = Query::default();
        query.tolerance = t;
        let error = ask(&geometry, &query).expect_err("edges");
        assert_eq!(error.code(), "geometry.options", "edges at {t}");
    }
    // Below the floor: the larger side of /MediaBox (400 pt) / 2^20.
    let found = geometry.ink(b"X", 1e-9, &Cancel::new()).expect("ink");
    assert_eq!(found.tolerance, 400.0 / f64::from(1u32 << 20));
    assert_eq!(codes(&found.warnings), ["geometry.tolerance"]);
    let mut query = Query::default();
    query.tolerance = 1e-9;
    let mut tolerances = Vec::new();
    let answer = geometry
        .edges(&query, &mut |hit: Hit<'_>| {
            tolerances.push(hit.tolerance);
            Flow::Continue
        })
        .expect("edges");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    assert_eq!(codes(answer.warnings()), ["geometry.tolerance"]);
    assert!(
        tolerances
            .iter()
            .all(|t| *t >= 400.0 / f64::from(1u32 << 20))
    );
}

#[test]
fn query_regions_and_budget() {
    let geometry = walk(&s1(), &Options::default()).expect("a walk");
    let bad = [
        Region::Rect([10.0, 0.0, 5.0, 10.0]),
        Region::Rect([0.0, 10.0, 10.0, 5.0]),
        Region::Rect([0.0, 0.0, f64::INFINITY, 10.0]),
        Region::Circle {
            center: [10.0, 10.0],
            radius: -1.0,
        },
        Region::Circle {
            center: [10.0, 10.0],
            radius: f64::NAN,
        },
        Region::Circle {
            center: [f64::NAN, 10.0],
            radius: 1.0,
        },
    ];
    for region in bad {
        let mut query = Query::default();
        query.region = region;
        let error = ask(&geometry, &query).expect_err("a region");
        assert_eq!(error.code(), "geometry.options", "{region:?}");
    }
    let mut query = Query::default();
    query.budget = Some(1);
    let answer = ask(&geometry, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
    query.budget = None;
    let answer = ask(&geometry, &query).expect("edges");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    assert!(answer.work() > 1, "the page's work {}", answer.work());
    // Diff review B2: the stroker's dash pieces outside the query are charged. Ten lines of
    // `[0.001 0.001]` across the page, a small circle at their start, the default budget.
    let content: String = (0..10)
        .map(|k| {
            let y = 100.0 + 0.6 * f64::from(k);
            format!("q 0.5 w [0.001 0.001] 0 d 10 {y} m 390 {y} l S Q\n")
        })
        .collect();
    let fine = walk(&with_content(&content), &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Circle {
        center: [5.0, 103.0],
        radius: 5.2,
    };
    query.tolerance = 0.05;
    let answer = ask(&fine, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
    // Diff review B3: the flattening stops at the budget left. 2 000 closed cubics through the
    // circle's centre with control points 70 000 pt away, each about 1 800 steps near it.
    let mut content = String::from("q 1 0 0 1 200 150 cm\n");
    content.push_str(&"0 0 m 70000 70000 -70000 70000 0 0 c h\n".repeat(2_000));
    content.push_str("f Q\n");
    let loops = walk(&with_content(&content), &Options::default()).expect("a walk");
    query.region = Region::Circle {
        center: [200.0, 150.0],
        radius: 8.5,
    };
    let answer = ask(&loops, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
    assert!(
        answer.work() <= DEFAULT_BUDGET,
        "the work {}",
        answer.work()
    );
    // Diff review B5: a stroke whose matrix to the stroker passes single precision (a CTM of
    // 10^40) and a `Tr 1` text under a singular CTM give no outline, with one warning.
    let content = "q 1e20 0 0 1e20 0 0 cm 1e20 0 0 1e20 0 0 cm 1e-37 w /CX CS 1 SCN \
                   0 0 m 2e-38 2e-38 l S Q \
                   q 1 0 0 0 0 100 cm BT 1 Tr /F 24 Tf /CX CS 1 SCN (A) Tj ET Q";
    let unmade = walk(&with_content(content), &Options::default()).expect("a walk");
    assert_eq!(unmade.objects().len(), 2, "{:?}", unmade.objects());
    let answer = ask(&unmade, &Query::default()).expect("edges");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    assert_eq!(codes(answer.warnings()), ["geometry.content"]);
    assert!(
        answer.warnings()[0].text.starts_with("2 stroke"),
        "{:?}",
        answer.warnings()
    );
    // Diff review B6: the index's candidates are work. 10 000 small fills in the grid cell of a
    // small circle, none within its box, against a budget of 1 000.
    let content = format!("/CX cs 1 scn\n{}", "5 4 0.01 0.01 re f\n".repeat(10_000));
    let crowd = walk(&with_content(&content), &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Circle {
        center: [1.0, 1.0],
        radius: 0.1,
    };
    query.budget = Some(1_000);
    let answer = ask(&crowd, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
}

/// The content reading (gs mode) repairs a number in exponent form with `pdf.gs_repair`.
fn exponent_read(warnings: &[Warning]) -> bool {
    warnings
        .iter()
        .any(|w| w.code == "pdf.gs_repair" && w.text.starts_with("number in exponent form"))
}

/// Every edge of the rings.
fn edges(ring: &Ring) -> Vec<([f64; 2], [f64; 2])> {
    let mut out: Vec<_> = ring.points.windows(2).map(|w| (w[0], w[1])).collect();
    if ring.closed && ring.points.len() > 1 {
        out.push((ring.points[ring.points.len() - 1], ring.points[0]));
    }
    out
}

fn to_segment(p: [f64; 2], (a, b): ([f64; 2], [f64; 2])) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let s = if len == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, 1.0)
    };
    (p[0] - a[0] - s * dx).hypot(p[1] - a[1] - s * dy)
}

/// Every point of `from`'s edges, sampled every `t`, lies within `t` of `to`'s edges.
fn within(from: &[([f64; 2], [f64; 2])], to: &[([f64; 2], [f64; 2])], t: f64) -> bool {
    from.iter().all(|&(a, b)| {
        let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / t).ceil().max(1.0) as usize;
        (0..=n).all(|at| {
            let s = at as f64 / n as f64;
            let p = [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s];
            to.iter().any(|edge| to_segment(p, *edge) <= t)
        })
    })
}

/// The one area of ink `X` on a page of `content`, against the polygon `reference`: each boundary
/// within `t` of the other, sampled.
fn area_is(content: &str, reference: &[[f64; 2]]) -> InkPaths {
    let geometry = walk(&with_content(content), &Options::default()).expect("a walk");
    let t = 0.1;
    let found = geometry.ink(b"X", t, &Cancel::new()).expect("ink");
    assert_eq!(found.paths.len(), 1, "{content}");
    let area = &found.paths[0].area;
    assert_eq!(area.len(), 1, "{area:?}");
    assert!(area[0].holes.is_empty());
    let got = edges(&area[0].outer);
    let want: Vec<_> = reference
        .iter()
        .zip(reference.iter().cycle().skip(1))
        .map(|(a, b)| (*a, *b))
        .collect();
    assert!(within(&got, &want, t), "{content}: {area:?}");
    assert!(within(&want, &got, t), "{content}: {area:?}");
    assert!(
        exponent_read(geometry.warnings()),
        "{:?}",
        geometry.warnings()
    );
    found
}

#[test]
fn far_geometry_is_cut_to_the_working_box() {
    // A CTM overflowing to infinity: the object is dropped.
    let content = format!(
        "q {} /CX cs 1 scn 0 0 1 1 re f Q /CX cs 1 scn 10 10 5 5 re f",
        "1e38 0 0 1e38 0 0 cm ".repeat(9)
    );
    let geometry = walk(&with_content(&content), &Options::default()).expect("a walk");
    assert_eq!(geometry.objects().len(), 1);
    assert!(codes(geometry.warnings()).contains(&"geometry.content"));
    assert!(exponent_read(geometry.warnings()));
    // Diff review A5: a stroke at a point whose CTM (entries 10^180) overflows the reach: dropped.
    let content = format!(
        "q {} /CX CS 1 SCN 0 0 m 0 0 l S Q /CX cs 1 scn 10 10 5 5 re f",
        "1e15 0 0 1e15 0 0 cm ".repeat(12)
    );
    let geometry = walk(&with_content(&content), &Options::default()).expect("a walk");
    assert_eq!(geometry.objects().len(), 1, "{:?}", geometry.objects());
    assert!(codes(geometry.warnings()).contains(&"geometry.content"));
    // A far point: the part within W, the /MediaBox [0 0 400 300] grown by 400 on each side.
    let content = format!(
        "q {} /CX cs 1 scn 0 0 m 1 0 l 0 1 l h f Q",
        "1e38 0 0 1 0 0 cm ".repeat(8)
    );
    area_is(
        &content,
        &[[0.0, 0.0], [800.0, 0.0], [800.0, 1.0], [0.0, 1.0]],
    );
    // A small fill under a clip whose corners lie 10^9 pt away.
    area_is(
        "-1e9 -1e9 m 2e9 -1e9 l -1e9 2e9 l h W n /CX cs 1 scn 10 10 20 20 re f",
        &[[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]],
    );
    // A cubic with control points 10^12 pt away, its ends outside a 10 pt clip that it crosses
    // near x = 105: within the clip the area is x from 105 to 110.
    area_is(
        "100 100 10 10 re W n /CX cs 1 scn 105 95 m 105 1e12 115 1e12 115 95 c h f",
        &[
            [105.0, 100.0],
            [110.0, 100.0],
            [110.0, 110.0],
            [105.0, 110.0],
        ],
    );
    // Diff review A8: the same cubic in a form of /PieceInfo, flattened with no working box,
    // takes 2^20 steps: one `geometry.tolerance` warning for the call.
    let far = "105 95 m 105 1000000000000 115 1000000000000 115 95 c S";
    let doc = open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] \
           /PieceInfo << /App << /Private 4 0 R >> >> >>"
            .to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
            far.as_bytes(),
        ),
    ]);
    let page = doc.page(1).expect("page 1").expect("page");
    let found = piece_info(&doc, &page, &TreeOptions::default()).expect("a tree");
    assert_eq!(codes(&found.warnings), ["geometry.tolerance"]);
}

#[test]
fn broken_content_never_panics() {
    let doc = open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R \
           /Resources << /XObject << /Self 5 0 R >> >> >>"
            .to_vec(),
        stream(
            "",
            b"q q 0 0 10 10 re f Q Q Q Q foo 1 (x) re f /Self Do 5 5 m 9 9 l S",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 50 50] \
             /Resources << /XObject << /Self 5 0 R >> >>",
            b"0 0 5 5 re f /Self Do",
        ),
    ]);
    match walk(&doc, &Options::default()) {
        Ok(geometry) => {
            assert!(!geometry.warnings().is_empty());
            let _ = geometry.ink(b"Black", 0.1, &Cancel::new());
        }
        Err(error) => assert!(!error.code().is_empty()),
    }
}
