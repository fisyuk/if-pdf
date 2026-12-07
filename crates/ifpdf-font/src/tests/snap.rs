//! S1-70, снимок (`docs/tasks/S1-70/design.md` §3): разложение масштаба для FreeType
//! (`research/25` §4.3) чёрным ящиком. Входы пишет генератор с закреплённым зерном в
//! `$SNAP_IN`, переходник `run` даёт выход строкой в `$SNAP_OUT`. Оба теста — `#[ignore]`,
//! запуск — `cargo test --release -p ifpdf-font -- --ignored --exact tests::snap::…`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use crate::scale;

/// Splitmix64: закреплённое зерно — те же входы.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn dir(var: &str) -> PathBuf {
    PathBuf::from(std::env::var(var).unwrap_or_else(|_| panic!("нет {var}")))
}

/// Вход: матрица (16.16), разрешение, единиц на кегль. Запись — 38 байт LE.
type Input = ([i64; 4], u32, u16);

fn encode(out: &mut Vec<u8>, (m, dpi, upem): Input) {
    for v in m {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&dpi.to_le_bytes());
    out.extend_from_slice(&upem.to_le_bytes());
}

fn decode(bytes: &[u8]) -> Vec<Input> {
    bytes
        .as_chunks::<38>()
        .0
        .iter()
        .map(|r| {
            let i = |k: usize| i64::from_le_bytes(r[8 * k..8 * k + 8].try_into().unwrap());
            let dpi = u32::from_le_bytes(r[32..36].try_into().unwrap());
            let upem = u16::from_le_bytes(r[36..38].try_into().unwrap());
            ([i(0), i(1), i(2), i(3)], dpi, upem)
        })
        .collect()
}

/// Переходник снимка: вход → выход строкой.
fn run((m, dpi, upem): Input) -> String {
    let s = scale::decompose(m, dpi, upem);
    format!("{} {} {} {:?}", s.size, s.xr, s.yr, s.matrix)
}

/// Элемент матрицы в `i32`: особые значения, любое `i32`, случайный порядок величины.
fn element(g: &mut Rng) -> i64 {
    const SPECIAL: [i64; 14] = [
        0,
        1,
        -1,
        16,
        -16,
        16384,
        65536,
        -65536,
        1 << 20,
        1000 << 16,
        i32::MAX as i64,
        -(i32::MAX as i64),
        i32::MIN as i64,
        i32::MAX as i64 - 1,
    ];
    match g.below(4) {
        0 => SPECIAL[g.below(SPECIAL.len() as u64) as usize],
        1 => g.next() as u32 as i32 as i64,
        _ => {
            let v = (g.next() >> (33 + g.below(31))) as i64;
            if g.below(2) == 0 { v } else { -v }
        }
    }
}

fn matrix(g: &mut Rng) -> [i64; 4] {
    let mut m = [element(g), element(g), element(g), element(g)];
    match g.below(8) {
        // Равные по модулю.
        0 => m[3] = if g.below(2) == 0 { m[0] } else { -m[0] },
        1 => m[1] = if g.below(2) == 0 { m[0] } else { -m[0] },
        // Вырожденные: равные строки, нулевая строка или столбец, диагональ.
        2 => m = [m[0], m[1], m[0], m[1]],
        3 => m[g.below(4) as usize] = 0,
        4 => m = [m[0], 0, 0, m[3]],
        5 => m = [0, m[1], m[2], 0],
        _ => {}
    }
    m
}

fn dpi(g: &mut Rng) -> u32 {
    const LIST: [u32; 8] = [1, 72, 96, 150, 300, 600, 1200, 2400];
    if g.below(2) == 0 {
        LIST[g.below(8) as usize]
    } else {
        1 + g.below(4800) as u32
    }
}

fn upem(g: &mut Rng) -> u16 {
    const LIST: [u16; 7] = [1, 16, 1000, 1024, 2048, 4096, 65535];
    if g.below(2) == 0 {
        LIST[g.below(7) as usize]
    } else {
        1 + g.below(65535) as u16
    }
}

/// Генератор: `decompose.bin` — 10⁶ входов достижимой области, `decompose_wild.bin` —
/// 10⁵ вне её (элементы вне `i32`, `dpi` 0 и сверх 4800, `upem` 0).
#[test]
#[ignore]
fn snap_decompose_inputs() {
    let out = dir("SNAP_IN");
    fs::create_dir_all(&out).unwrap();
    let mut g = Rng(0x5170_0002);
    let mut bytes = Vec::new();
    for _ in 0..1_000_000 {
        encode(&mut bytes, (matrix(&mut g), dpi(&mut g), upem(&mut g)));
    }
    fs::write(out.join("decompose.bin"), &bytes).unwrap();
    bytes.clear();
    for _ in 0..100_000 {
        let mut m = matrix(&mut g);
        for v in &mut m {
            match g.below(3) {
                0 => *v = g.next() as i64,
                1 => *v = (*v).saturating_mul(1 + g.below(4) as i64) + g.below(3) as i64 - 1,
                _ => {}
            }
        }
        let d = match g.below(3) {
            0 => 0,
            1 => 4801 + g.below(u32::MAX as u64 - 4801) as u32,
            _ => dpi(&mut g),
        };
        let u = if g.below(3) == 0 { 0 } else { upem(&mut g) };
        encode(&mut bytes, (m, d, u));
    }
    fs::write(out.join("decompose_wild.bin"), &bytes).unwrap();
}

/// Выход: строка на вход (`panic` — паника) для каждого файла входов, какой есть.
#[test]
#[ignore]
fn snap_decompose() {
    let (input, output) = (dir("SNAP_IN"), dir("SNAP_OUT"));
    fs::create_dir_all(&output).unwrap();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    for name in ["decompose", "decompose_wild"] {
        let Ok(bytes) = fs::read(input.join(format!("{name}.bin"))) else {
            continue;
        };
        let mut out =
            std::io::BufWriter::new(fs::File::create(output.join(format!("{name}.txt"))).unwrap());
        for case in decode(&bytes) {
            let line = std::panic::catch_unwind(|| run(case)).unwrap_or_else(|_| "panic".into());
            writeln!(out, "{line}").unwrap();
        }
    }
    std::panic::set_hook(hook);
}
