//! Выход буфера страницы устройства RGB или серого (бриф S1-71, П1, шаг 2; ISO 32000-2
//! §11.4.7): каналы на белом без перевода, буфер `/CS` группы страницы — на белом в своём
//! пространстве, затем перевод; при альфе — неумноженный цвет и альфа отдельно. Ожидания —
//! замеры gs `design.md` S1-71 (М10, М11, М17) и порядок «на белое, затем перевод» (М12).

use ifpdf_blend::{Convert, Ink, Layout, Mode, Rect, Source, Stack, Work};

const RGB: Layout = Layout {
    process: 3,
    spots: 0,
};

const GRAY: Layout = Layout {
    process: 1,
    spots: 0,
};

const CMYK: Layout = Layout {
    process: 4,
    spots: 0,
};

/// Нелинейный перевод CMYK → RGB: v → 255 − min(255, 2·c) по первым трём каналам; при
/// нём порядок «на белое, затем перевод» и обратный дают разное.
struct Clamp;

impl Convert for Clamp {
    fn convert(&mut self, from: u8, to: u8, src: &[u8], dst: &mut [u8]) {
        let (from, to) = (usize::from(from), usize::from(to));
        for (s, d) in src.chunks_exact(from).zip(dst.chunks_exact_mut(to)) {
            for (i, v) in d.iter_mut().enumerate() {
                let c = u16::from(s.get(i).copied().unwrap_or(0));
                *v = 255 - (2 * c).min(255) as u8;
            }
        }
    }
}

/// Перевод «среднее входа в каждый канал выхода»: 1 → 3 — серый в три канала, 3 → 1 —
/// среднее; отношение для переводов между аддитивными буферами.
struct Mean;

impl Convert for Mean {
    fn convert(&mut self, from: u8, to: u8, src: &[u8], dst: &mut [u8]) {
        let (from, to) = (usize::from(from), usize::from(to));
        for (s, d) in src.chunks_exact(from).zip(dst.chunks_exact_mut(to)) {
            let sum: usize = s.iter().map(|&v| usize::from(v)).sum();
            d.fill((sum / from) as u8);
        }
    }
}

fn work() -> Work {
    Work::new(1 << 30, 1 << 40)
}

/// Страница 2 × 1: левый пиксель залит `ink` с альфой `alpha`, правый пуст.
fn page(layout: Layout, ink: &[u8], alpha: u8, w: &mut Work) -> Stack {
    let mut stack = Stack::new(Rect::new(0, 0, 2, 1), layout, None, w).unwrap();
    let src = Source {
        ink: Ink::Const(ink),
        alpha,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };
    stack.mark(0, 0, 1, &src, w).unwrap();
    stack
}

fn pixel(planes: &[Vec<u8>], x: usize) -> Vec<u8> {
    planes.iter().map(|p| p[x]).collect()
}

/// М10, М17: буфер устройства — на белом без перевода; пустой пиксель — белый.
#[test]
fn device_buffer_on_white() {
    let mut w = work();
    let planes = page(RGB, &[255, 0, 0], 128, &mut w)
        .finish_device(3, None, false, &mut w)
        .unwrap();
    assert_eq!(planes.len(), 3);
    assert_eq!(pixel(&planes, 0), [255, 127, 127], "М10");
    assert_eq!(pixel(&planes, 1), [255, 255, 255], "М17");
}

/// М11, М17: с альфой каналы не кладутся на белое; пустой пиксель — (255, 255, 255, 0).
#[test]
fn device_buffer_with_alpha() {
    let mut w = work();
    let planes = page(RGB, &[255, 0, 0], 128, &mut w)
        .finish_device(3, None, true, &mut w)
        .unwrap();
    assert_eq!(planes.len(), 4);
    assert_eq!(pixel(&planes, 0), [255, 0, 0, 128], "М11");
    assert_eq!(pixel(&planes, 1), [255, 255, 255, 0], "М17");
}

/// М12, М13: буфер CMYK группы страницы — на белом в CMYK, затем перевод (обратный
/// порядок дал бы 127 в R); с альфой — перевод неумноженного цвета, пустой — белый.
#[test]
fn page_group_buffer_white_then_convert() {
    let mut w = work();
    let planes = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(3, Some(&mut Clamp), false, &mut w)
        .unwrap();
    let px = pixel(&planes, 0);
    assert!(
        (54..=56).contains(&px[0]),
        "на белое, затем перевод: {px:?}"
    );
    assert_eq!(px[1..], [255, 255]);
    assert_eq!(pixel(&planes, 1), [255, 255, 255]);
    let mut w = work();
    let planes = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(3, Some(&mut Clamp), true, &mut w)
        .unwrap();
    assert_eq!(pixel(&planes, 0), [0, 255, 255, 128]);
    assert_eq!(pixel(&planes, 1), [255, 255, 255, 0]);
}

/// Буфер не устройства без перевода — ошибка, не паника.
#[test]
fn page_group_buffer_without_convert_is_error() {
    let mut w = work();
    assert!(
        page(CMYK, &[200, 0, 0, 0], 255, &mut w)
            .finish_device(3, None, false, &mut w)
            .is_err()
    );
}

/// Шаг 2 п. 2: 1 → 1 без перевода — на белом, как канал RGB с тем же значением (М10).
#[test]
fn gray_device_buffer_on_white() {
    let mut w = work();
    let rgb = page(RGB, &[255, 0, 0], 128, &mut w)
        .finish_device(3, None, false, &mut w)
        .unwrap();
    let mut w = work();
    let gray = page(GRAY, &[0], 128, &mut w)
        .finish_device(1, None, false, &mut w)
        .unwrap();
    assert_eq!(gray.len(), 1);
    assert_eq!(pixel(&gray, 0), [pixel(&rgb, 0)[1]]);
    assert_eq!(pixel(&gray, 1), [255]);
}

/// Шаг 2 п. 2: 3 → 1 и 1 → 3 — на белом в своём пространстве, затем перевод: выход равен
/// переводу буфера, положенного на белое без перевода; пустой пиксель — белый.
#[test]
fn additive_buffers_white_then_convert() {
    for (layout, ink, to) in [(RGB, &[200u8, 40, 90][..], 1u8), (GRAY, &[60u8][..], 3)] {
        let mut w = work();
        let own = page(layout, ink, 128, &mut w)
            .finish_device(layout.process, None, false, &mut w)
            .unwrap();
        let mut w = work();
        let planes = page(layout, ink, 128, &mut w)
            .finish_device(to, Some(&mut Mean), false, &mut w)
            .unwrap();
        assert_eq!(planes.len(), usize::from(to));
        let src = pixel(&own, 0);
        let mut want = vec![0; usize::from(to)];
        Mean.convert(layout.process, to, &src, &mut want);
        assert_eq!(pixel(&planes, 0), want, "{} → {to}", layout.process);
        assert_eq!(pixel(&planes, 1), vec![255; usize::from(to)]);
    }
}

/// Шаг 2 п. 2: 4 → 1 — на белом в CMYK, затем перевод: как канал R перевода 4 → 3 (М12).
#[test]
fn cmyk_page_group_to_gray() {
    let mut w = work();
    let rgb = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(3, Some(&mut Clamp), false, &mut w)
        .unwrap();
    let mut w = work();
    let gray = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(1, Some(&mut Clamp), false, &mut w)
        .unwrap();
    assert_eq!(gray.len(), 1);
    assert_eq!(pixel(&gray, 0), [pixel(&rgb, 0)[0]]);
    assert_eq!(pixel(&gray, 1), [255]);
}
