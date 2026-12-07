//! Случаи A3 S1-19 типов 1, 4–7: `research/26` §17 (74–112, 122, 134, 166–169) по
//! легенде «Сеточные данные» и двойники Р12 (та же геометрия сплошными цветами), и
//! страницы без шейдинга (M у gs). Поток сетки пишется как в `method/shlib.py`: числа
//! старшим битом вперёд, каждая вершина и каждый патч — с границы байта, код —
//! `round((v − D0)/(D1 − D0)·(2^bits − 1))` (половина — к чётному, как в Python).

use crate::cases::{Case, Expect};
use crate::common::{Pdf, stream};

/// Запись чисел старшим битом вперёд.
#[derive(Default)]
pub struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    pub fn put(&mut self, value: u64, bits: u32) {
        for k in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((value >> k) & 1) as u32;
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                self.acc = 0;
                self.n = 0;
            }
        }
    }

    pub fn align(&mut self) {
        if self.n > 0 {
            self.out.push((self.acc << (8 - self.n)) as u8);
            self.acc = 0;
            self.n = 0;
        }
    }

    pub fn data(mut self) -> Vec<u8> {
        self.align();
        self.out
    }
}

/// Координаты: `Decode [0 255.99609375]` при 16 битах — код 256·x (§17).
pub const XY: (f64, f64) = (0.0, 255.99609375);

pub fn code(v: f64, d0: f64, d1: f64, bits: u32) -> u64 {
    let top = ((1u64 << bits) - 1) as f64;
    ((v - d0) / (d1 - d0) * top)
        .round_ties_even()
        .clamp(0.0, top) as u64
}

/// Точка и цвет вершины.
pub type Vx = ((f64, f64), Vec<f64>);

/// Запись сетки: у типов 4, 6, 7 — флаг, точки, цвета; у типа 5 флага нет.
#[derive(Clone)]
pub struct Record {
    pub flag: Option<u64>,
    pub points: Vec<(f64, f64)>,
    pub colors: Vec<Vec<f64>>,
}

/// Параметры потока сетки.
#[derive(Clone)]
pub struct Mesh {
    pub kind: u8,
    pub space: String,
    pub bpc: u32,
    pub bpcm: u32,
    pub bpf: u32,
    pub cdec: Vec<(f64, f64)>,
    pub function: String,
    pub extra: String,
    /// `Decode` координат (x и y — одна пара).
    pub xy: (f64, f64),
}

impl Mesh {
    /// Сетка CMYK без функции, 16/16/8.
    pub fn cmyk(kind: u8) -> Mesh {
        Mesh {
            kind,
            space: "/DeviceCMYK".into(),
            bpc: 16,
            bpcm: 16,
            bpf: 8,
            cdec: vec![(0.0, 1.0); 4],
            function: String::new(),
            extra: String::new(),
            xy: XY,
        }
    }

    /// С функцией: одна компонента `t`, `Decode` `[0 1]`.
    pub fn with_function(kind: u8, function: &str) -> Mesh {
        Mesh {
            cdec: vec![(0.0, 1.0)],
            function: function.into(),
            ..Mesh::cmyk(kind)
        }
    }

    /// Поток сетки (объект) по записям.
    pub fn stream(&self, records: &[Record]) -> Vec<u8> {
        let mut w = Bits::default();
        for r in records {
            if matches!(self.kind, 6 | 7) {
                if let Some(flag) = r.flag {
                    w.put(flag, self.bpf);
                }
                for &(x, y) in &r.points {
                    w.put(code(x, self.xy.0, self.xy.1, self.bpc), self.bpc);
                    w.put(code(y, self.xy.0, self.xy.1, self.bpc), self.bpc);
                }
                for color in &r.colors {
                    for (&c, &(d0, d1)) in color.iter().zip(&self.cdec) {
                        w.put(code(c, d0, d1, self.bpcm), self.bpcm);
                    }
                }
                w.align();
            } else {
                for (&(x, y), color) in r.points.iter().zip(&r.colors) {
                    if let Some(flag) = r.flag
                        && self.kind == 4
                    {
                        w.put(flag, self.bpf);
                    }
                    w.put(code(x, self.xy.0, self.xy.1, self.bpc), self.bpc);
                    w.put(code(y, self.xy.0, self.xy.1, self.bpc), self.bpc);
                    for (&c, &(d0, d1)) in color.iter().zip(&self.cdec) {
                        w.put(code(c, d0, d1, self.bpcm), self.bpcm);
                    }
                    w.align();
                }
            }
        }
        let mut decode = vec![self.xy.0, self.xy.1, self.xy.0, self.xy.1];
        for &(d0, d1) in &self.cdec {
            decode.push(d0);
            decode.push(d1);
        }
        let decode: Vec<String> = decode.iter().map(|v| num(*v)).collect();
        let mut d = format!(
            "/ShadingType {} /ColorSpace {} /BitsPerCoordinate {} /BitsPerComponent {} \
             /Decode [{}]",
            self.kind,
            self.space,
            self.bpc,
            self.bpcm,
            decode.join(" ")
        );
        if self.kind != 5 {
            d.push_str(&format!(" /BitsPerFlag {}", self.bpf));
        }
        if !self.function.is_empty() {
            d.push_str(&format!(" /Function {}", self.function));
        }
        d.push_str(&self.extra);
        stream(&d, &w.data())
    }
}

/// Число как в `shlib.num`: целое — без точки, иначе `repr` Python.
pub fn num(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Тип 4: каждый треугольник — флаг 0 и три вершины.
pub fn triangles(list: &[[Vx; 3]]) -> Vec<Record> {
    list.iter()
        .flat_map(|tri| {
            tri.iter().map(|(p, c)| Record {
                flag: Some(0),
                points: vec![*p],
                colors: vec![c.clone()],
            })
        })
        .collect()
}

/// 12 граничных точек прямоугольного патча (§17, 99–106): от (x0, y0) вверх по левой
/// стороне, по верху, вниз по правой, назад по низу; контрольные — на третях.
pub fn rect_points(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(f64, f64)> {
    let c = [(x0, y0), (x0, y1), (x1, y1), (x1, y0)];
    let mut out = Vec::new();
    for i in 0..4 {
        let (a, b) = (c[i], c[(i + 1) % 4]);
        for k in 0..3 {
            let k = k as f64;
            out.push((a.0 + (b.0 - a.0) * k / 3.0, a.1 + (b.1 - a.1) * k / 3.0));
        }
    }
    out
}

/// Внутренние точки типа 7 прямоугольника (⅓,⅓), (⅓,⅔), (⅔,⅔), (⅔,⅓) — в этом порядке.
pub fn rect_inner(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(f64, f64)> {
    let at = |u: f64, v: f64| (x0 + (x1 - x0) * u, y0 + (y1 - y0) * v);
    vec![
        at(1.0 / 3.0, 1.0 / 3.0),
        at(1.0 / 3.0, 2.0 / 3.0),
        at(2.0 / 3.0, 2.0 / 3.0),
        at(2.0 / 3.0, 1.0 / 3.0),
    ]
}

/// (C, M) → CMYK.
pub fn cm(c: f64, m: f64) -> Vec<f64> {
    vec![c, m, 0.0, 0.0]
}

/// Сплошные цвета двойников (Р12): у каждого патча или треугольника свой, ненулевой.
pub const SOLID: [[f64; 4]; 6] = [
    [0.6, 0.0, 0.0, 0.0],
    [0.0, 0.6, 0.0, 0.0],
    [0.0, 0.0, 0.6, 0.0],
    [0.4, 0.4, 0.0, 0.0],
    [0.0, 0.4, 0.4, 0.0],
    [0.4, 0.0, 0.4, 0.0],
];

/// Двойник сетки: та же геометрия, `/DeviceCMYK` без функции, по цвету `SOLID` на
/// элемент: у записи с флагом 0 (у типа 4 — у треугольника из трёх записей с флагом 0)
/// — новый, у продолжения и у типа 5 — цвет соседа.
pub fn twin(mesh: &Mesh, records: &[Record]) -> Vec<u8> {
    let plain = Mesh {
        space: "/DeviceCMYK".into(),
        cdec: vec![(0.0, 1.0); 4],
        function: String::new(),
        bpcm: 16,
        ..Mesh::cmyk(mesh.kind)
    };
    let plain = Mesh {
        bpc: mesh.bpc,
        bpf: mesh.bpf,
        extra: mesh.extra.clone(),
        xy: mesh.xy,
        ..plain
    };
    let mut k = 0usize;
    let mut pending = 0usize;
    let mut out = Vec::new();
    for r in records {
        let fresh = match (mesh.kind, r.flag) {
            (5, _) => out.is_empty(),
            (4, Some(0)) => {
                // Три записи с флагом 0 — один треугольник.
                let start = pending == 0;
                pending = (pending + 1) % 3;
                start
            }
            (_, Some(0)) => true,
            _ => false,
        };
        if fresh && !out.is_empty() {
            k += 1;
        }
        let color = SOLID[k % SOLID.len()].to_vec();
        out.push(Record {
            flag: r.flag,
            points: r.points.clone(),
            colors: r.colors.iter().map(|_| color.clone()).collect(),
        });
    }
    plain.stream(&out)
}

/// Таблица Indexed ревью диффа S1-28, п. 1: три записи по 3 байта.
pub const INDEXED_TABLE: [u8; 9] = [0x80, 0x00, 0xFF, 0xC0, 0xFF, 0x00, 0x40, 0x80, 0x80];

/// Ревью диффа S1-28, п. 1 (`docs/tasks/S1-28/method/r11.py`, `indexed-mesh`): тип 4, два
/// сплошных треугольника с индексами 0 и 1 — поток сетки Indexed над `base` с таблицей
/// [`INDEXED_TABLE`] и поток двойника прямыми цветами в `twin_space`: байт b записи — код
/// 8 бит при `Decode` `twin_decode` (значение d0 + b·(d1 − d0)/255).
pub fn indexed_pair(
    base: &str,
    twin_space: &str,
    twin_decode: &[(f64, f64)],
) -> (Vec<u8>, Vec<u8>) {
    let tris = [
        [(10.0, 10.0), (190.0, 10.0), (10.0, 190.0)],
        [(190.0, 30.0), (190.0, 190.0), (30.0, 190.0)],
    ];
    let records = |colors: [Vec<f64>; 2]| {
        let list: Vec<[Vx; 3]> = tris
            .iter()
            .zip(&colors)
            .map(|(tri, c)| tri.map(|p| (p, c.clone())))
            .collect();
        triangles(&list)
    };
    let hex: String = INDEXED_TABLE.iter().map(|b| format!("{b:02X}")).collect();
    let indexed = Mesh {
        space: format!("[/Indexed {base} 2 <{hex}>]"),
        bpcm: 8,
        cdec: vec![(0.0, 255.0)],
        ..Mesh::cmyk(4)
    };
    let entry = |k: usize| -> Vec<f64> {
        INDEXED_TABLE[3 * k..3 * k + 3]
            .iter()
            .zip(twin_decode)
            .map(|(&b, &(d0, d1))| d0 + f64::from(b) * (d1 - d0) / 255.0)
            .collect()
    };
    let direct = Mesh {
        space: twin_space.into(),
        bpcm: 8,
        cdec: twin_decode.to_vec(),
        ..Mesh::cmyk(4)
    };
    (
        indexed.stream(&records([vec![0.0], vec![1.0]])),
        direct.stream(&records([entry(0), entry(1)])),
    )
}

/// Страница сетки: шейдинг — объект 5, `/Sh0 sh`.
pub fn sh_page(shading: Vec<u8>, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 200 200", "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(shading);
    pdf.objects.extend(objects);
    pdf.bytes()
}

/// Пустая страница (M у gs: где страница двойника от неё отличается).
pub fn blank() -> Vec<u8> {
    Pdf::new("0 0 200 200", "").bytes()
}

fn smooth(
    name: String,
    dpi: u32,
    pdf: Vec<u8>,
    twin: Vec<u8>,
    built: Option<(&'static str, &'static str)>,
) -> Case {
    Case {
        name,
        pdf,
        dpis: vec![dpi],
        expect: Expect::Smooth {
            twin,
            blank: blank(),
        },
        warning: None,
        built,
        sixteen: None,
        draft: false,
    }
}

/// Функция типа 1 случаев 74–79: тип 4 с двумя входами (объект 6).
fn ps2(program: &str) -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    )
}

const XY_X: &str = "{ 2 copy mul 3 1 roll pop 0 0 }";
const SINES: &str = "{ 360 mul sin 1 add 2 div exch 360 mul cos 1 add 2 div 0 0 }";
/// Постоянная функция двойника типа 1.
const CONST2: &str = "{ pop pop 0.6 0 0 0 }";

fn t1(domain: &str, matrix: &str) -> Vec<u8> {
    format!(
        "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [{domain}] /Matrix [{matrix}] \
         /Function 6 0 R >>"
    )
    .into_bytes()
}

/// Случаи §17 типов 1, 4–7.
pub fn research26() -> Vec<Case> {
    let mut out = Vec::new();
    // 74–79: тип 1.
    for (n, dpi, program, domain, matrix, plate, sha) in [
        (
            74,
            72,
            XY_X,
            "0 1 0 1",
            "180 0 0 180 10 10",
            "Cyan",
            "e0e43313a003",
        ),
        (
            75,
            72,
            SINES,
            "0 1 0 1",
            "180 0 0 180 10 10",
            "Magenta",
            "81242fabf5ca",
        ),
        (
            76,
            300,
            XY_X,
            "0 1 0 1",
            "180 0 0 180 10 10",
            "Cyan",
            "ad507f490b7f",
        ),
        (
            77,
            300,
            SINES,
            "0 1 0 1",
            "180 0 0 180 10 10",
            "Magenta",
            "9426c3d39d4b",
        ),
        (
            78,
            72,
            XY_X,
            "0.25 0.75 0 1",
            "180 0 0 180 10 10",
            "Cyan",
            "fa4604d32bc5",
        ),
        (
            79,
            300,
            XY_X,
            "0 1 0 1",
            "120 80 -80 120 100 10",
            "Cyan",
            "8641efd651d3",
        ),
    ] {
        let pdf = sh_page(t1(domain, matrix), vec![ps2(program)]);
        let twin = sh_page(t1(domain, matrix), vec![ps2(CONST2)]);
        out.push(smooth(
            format!("r26-{n:03}"),
            dpi,
            pdf,
            twin,
            Some((plate, sha)),
        ));
    }
    let tri =
        |a: (f64, f64), b: (f64, f64), c: (f64, f64), ca: Vec<f64>, cb: Vec<f64>, cc: Vec<f64>| {
            [(a, ca), (b, cb), (c, cc)]
        };
    let mesh_case = |n: u32, dpi: u32, mesh: &Mesh, records: &[Record], plate, sha| {
        let pdf = sh_page(mesh.stream(records), Vec::new());
        let twin = sh_page(twin(mesh, records), Vec::new());
        smooth(format!("r26-{n:03}"), dpi, pdf, twin, Some((plate, sha)))
    };
    // 80–83: треугольник (20,20) (180,30) (100,180).
    let direct = triangles(&[tri(
        (20.0, 20.0),
        (180.0, 30.0),
        (100.0, 180.0),
        cm(0.0, 1.0),
        cm(1.0, 0.2),
        cm(0.5, 0.0),
    )]);
    let fn2 = triangles(&[tri(
        (20.0, 20.0),
        (180.0, 30.0),
        (100.0, 180.0),
        vec![0.0],
        vec![1.0],
        vec![0.5],
    )]);
    let fmesh = Mesh::with_function(4, crate::cases::FN2);
    out.push(mesh_case(
        80,
        72,
        &Mesh::cmyk(4),
        &direct,
        "Cyan",
        "c90236dcdd60",
    ));
    out.push(mesh_case(81, 72, &fmesh, &fn2, "Cyan", "4fdbab7c4079"));
    out.push(mesh_case(
        82,
        300,
        &Mesh::cmyk(4),
        &direct,
        "Cyan",
        "0bf03e455110",
    ));
    out.push(mesh_case(83, 300, &fmesh, &fn2, "Cyan", "4a90e480f139"));
    // 84–86: два треугольника x0…x1 × 40…160, C = 0,5.
    for (n, x0, x1, sha) in [
        (84, 50.0, 150.0, "3de5317206a7"),
        (85, 50.3, 150.6, "8fa8ddb27c69"),
        (86, 49.9, 150.1, "4f9cf74c2e7e"),
    ] {
        let c = || cm(0.5, 0.0);
        let r = triangles(&[
            tri((x0, 40.0), (x1, 40.0), (x1, 160.0), c(), c(), c()),
            tri((x0, 40.0), (x1, 160.0), (x0, 160.0), c(), c(), c()),
        ]);
        out.push(mesh_case(n, 72, &Mesh::cmyk(4), &r, "Cyan", sha));
    }
    // 87: горизонтальное верхнее ребро на целом y.
    let c = || cm(0.5, 0.0);
    let r = triangles(&[tri(
        (50.0, 160.0),
        (150.0, 160.0),
        (100.0, 40.0),
        c(),
        c(),
        c(),
    )]);
    out.push(mesh_case(
        87,
        72,
        &Mesh::cmyk(4),
        &r,
        "Cyan",
        "1f5f3a313852",
    ));
    // 88: перекрытие треугольников.
    let r = triangles(&[
        tri(
            (20.0, 20.0),
            (180.0, 20.0),
            (100.0, 180.0),
            cm(1.0, 0.0),
            cm(1.0, 0.0),
            cm(1.0, 0.0),
        ),
        tri(
            (20.0, 180.0),
            (180.0, 180.0),
            (100.0, 20.0),
            cm(0.0, 1.0),
            cm(0.0, 1.0),
            cm(0.0, 1.0),
        ),
    ]);
    out.push(mesh_case(
        88,
        72,
        &Mesh::cmyk(4),
        &r,
        "Magenta",
        "3fbf86abff0b",
    ));
    // 89, 90: продолжение флагом 1 и 2.
    for (n, flag, sha) in [(89, 1, "551bda9d6cd8"), (90, 2, "67ab1cad44b2")] {
        let mut r = triangles(&[tri(
            (20.0, 20.0),
            (180.0, 20.0),
            (100.0, 100.0),
            cm(0.2, 0.0),
            cm(0.2, 0.0),
            cm(0.2, 0.0),
        )]);
        r.push(Record {
            flag: Some(flag),
            points: vec![(100.0, 180.0)],
            colors: vec![cm(0.6, 0.0)],
        });
        out.push(mesh_case(n, 72, &Mesh::cmyk(4), &r, "Cyan", sha));
    }
    // 92–95: разрядность координат.
    for (n, bpc, sha) in [
        (92, 32, "f16a8ecdaada"),
        (93, 24, "f16a8ecdaada"),
        (94, 12, "e2ff0b6cdd9f"),
        (95, 8, "48c083840eb0"),
    ] {
        let r = triangles(&[tri(
            (20.0, 20.0),
            (180.0, 20.0),
            (100.0, 100.0),
            cm(0.2, 0.0),
            cm(0.6, 0.0),
            cm(0.9, 0.0),
        )]);
        let m = Mesh {
            bpc,
            ..Mesh::cmyk(4)
        };
        out.push(mesh_case(n, 72, &m, &r, "Cyan", sha));
    }
    // 96: 4 бита на компоненту.
    let r = triangles(&[tri(
        (20.0, 20.0),
        (180.0, 20.0),
        (100.0, 180.0),
        cm(0.0, 0.0),
        cm(1.0, 0.0),
        cm(1.0, 1.0),
    )]);
    let m = Mesh {
        bpcm: 4,
        ..Mesh::cmyk(4)
    };
    out.push(mesh_case(96, 72, &m, &r, "Cyan", "23b72b556f00"));
    // 97, 98: решётка 3×3, строки снизу вверх.
    let mut lattice = Vec::new();
    for j in 0..3 {
        let mut points = Vec::new();
        let mut colors = Vec::new();
        for i in 0..3 {
            points.push((20.0 + 80.0 * i as f64, 20.0 + 80.0 * j as f64));
            colors.push(cm(
                ((7 * i + 3 * j) % 5) as f64 / 4.0,
                ((3 * i + 5 * j) % 4) as f64 / 3.0,
            ));
        }
        lattice.push(Record {
            flag: None,
            points,
            colors,
        });
    }
    let m5 = Mesh {
        extra: " /VerticesPerRow 3".into(),
        ..Mesh::cmyk(5)
    };
    out.push(mesh_case(97, 72, &m5, &lattice, "Cyan", "4f0e4d9cf2b9"));
    out.push(mesh_case(98, 300, &m5, &lattice, "Magenta", "af820d932315"));
    // 99–106: прямоугольный патч 20…180.
    let rect = rect_points(20.0, 20.0, 180.0, 180.0);
    let inner = rect_inner(20.0, 20.0, 180.0, 180.0);
    let bilinear = vec![cm(0.0, 0.0), cm(1.0, 0.0), cm(1.0, 1.0), cm(0.0, 1.0)];
    let tvals = vec![vec![0.0], vec![0.5], vec![1.0], vec![0.25]];
    let patch = |kind: u8, colors: &Vec<Vec<f64>>| {
        let mut points = rect.clone();
        if kind == 7 {
            points.extend(inner.iter().copied());
        }
        vec![Record {
            flag: Some(0),
            points,
            colors: colors.clone(),
        }]
    };
    for (n, dpi, kind, f, sha) in [
        (99, 72, 6, "", "fb35fc3fdfb4"),
        (100, 72, 7, "", "fb35fc3fdfb4"),
        (101, 72, 6, crate::cases::FN2, "eaf044fc2370"),
        (102, 72, 6, crate::cases::FST, "6e9a1058ae05"),
        (103, 300, 6, "", "62de442b97e5"),
        (104, 300, 7, "", "62de442b97e5"),
        (105, 300, 6, crate::cases::FN2, "cec49f0a1674"),
        (106, 300, 6, crate::cases::FST, "da23cc6b61ae"),
    ] {
        let (m, colors) = if f.is_empty() {
            (Mesh::cmyk(kind), &bilinear)
        } else {
            (Mesh::with_function(kind, f), &tvals)
        };
        out.push(mesh_case(n, dpi, &m, &patch(kind, colors), "Cyan", sha));
    }
    // 107, 108: патч x0…x1 × 40…160, C = 0,5.
    for (n, x0, x1, sha) in [
        (107, 50.0, 150.0, "3de5317206a7"),
        (108, 50.3, 150.6, "8fa8ddb27c69"),
    ] {
        let r = vec![Record {
            flag: Some(0),
            points: rect_points(x0, 40.0, x1, 160.0),
            colors: vec![cm(0.5, 0.0); 4],
        }];
        out.push(mesh_case(n, 72, &Mesh::cmyk(6), &r, "Cyan", sha));
    }
    // 109: два патча, позже — сверху.
    let r = vec![
        Record {
            flag: Some(0),
            points: rect_points(20.0, 20.0, 140.0, 140.0),
            colors: vec![cm(1.0, 0.0); 4],
        },
        Record {
            flag: Some(0),
            points: rect_points(60.0, 60.0, 180.0, 180.0),
            colors: vec![cm(0.0, 1.0); 4],
        },
    ];
    out.push(mesh_case(
        109,
        72,
        &Mesh::cmyk(6),
        &r,
        "Magenta",
        "3d03c2c96818",
    ));
    // 110: сложенный патч.
    let folded = [
        (20.0, 20.0),
        (20.0, 73.0),
        (20.0, 127.0),
        (20.0, 180.0),
        (200.0, 180.0),
        (200.0, 180.0),
        (60.0, 180.0),
        (60.0, 127.0),
        (60.0, 73.0),
        (60.0, 20.0),
        (200.0, 20.0),
        (200.0, 20.0),
    ];
    let r = vec![Record {
        flag: Some(0),
        points: folded.to_vec(),
        colors: vec![cm(0.0, 0.0), cm(0.0, 0.0), cm(1.0, 0.0), cm(1.0, 0.0)],
    }];
    out.push(mesh_case(
        110,
        72,
        &Mesh::cmyk(6),
        &r,
        "Cyan",
        "4ded0697cc62",
    ));
    // 111: кривые края.
    let curved = [
        (40.0, 40.0),
        (20.0, 90.0),
        (20.0, 130.0),
        (40.0, 180.0),
        (90.0, 200.0),
        (130.0, 200.0),
        (180.0, 180.0),
        (200.0, 130.0),
        (200.0, 90.0),
        (180.0, 40.0),
        (130.0, 20.0),
        (90.0, 20.0),
    ];
    let r = vec![Record {
        flag: Some(0),
        points: curved.to_vec(),
        colors: bilinear.clone(),
    }];
    out.push(mesh_case(
        111,
        300,
        &Mesh::cmyk(6),
        &r,
        "Cyan",
        "a7f429ed9ead",
    ));
    // 112: патч 20…100 × 20…180, затем флаг 2.
    let r = vec![
        Record {
            flag: Some(0),
            points: rect_points(20.0, 20.0, 100.0, 180.0),
            colors: bilinear.clone(),
        },
        Record {
            flag: Some(2),
            points: vec![
                (127.0, 180.0),
                (153.0, 180.0),
                (180.0, 180.0),
                (180.0, 127.0),
                (180.0, 73.0),
                (180.0, 20.0),
                (153.0, 20.0),
                (127.0, 20.0),
            ],
            colors: vec![cm(1.0, 0.5), cm(0.0, 0.5)],
        },
    ];
    out.push(mesh_case(
        112,
        72,
        &Mesh::cmyk(6),
        &r,
        "Cyan",
        "baec3ab77432",
    ));
    // 122: паттерн с сеткой типа 4 (как 80), заливка `re f`.
    {
        let shading = Mesh::cmyk(4).stream(&direct);
        let twin_shading = twin(&Mesh::cmyk(4), &direct);
        let page = |shading: Vec<u8>| {
            let mut pdf = Pdf::new("0 0 200 200", "/Pattern cs /P0 scn 0 0 200 200 re f");
            pdf.resources = "/Pattern << /P0 5 0 R >>".into();
            pdf.objects
                .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
            pdf.objects.push(shading);
            pdf.bytes()
        };
        out.push(smooth(
            "r26-122".into(),
            72,
            page(shading),
            page(twin_shading),
            Some(("Cyan", "c90236dcdd60")),
        ));
    }
    // 134: Indexed, индекс 8 бит, `Decode` индекса `[0 255]`.
    {
        let m = Mesh {
            space: "[/Indexed /DeviceCMYK 2 <00000000 FF000000 00FF0000>]".into(),
            bpcm: 8,
            cdec: vec![(0.0, 255.0)],
            ..Mesh::cmyk(4)
        };
        let r = triangles(&[tri(
            (20.0, 20.0),
            (180.0, 20.0),
            (100.0, 180.0),
            vec![0.0],
            vec![1.0],
            vec![2.0],
        )]);
        out.push(mesh_case(134, 72, &m, &r, "Cyan", "9df10ab889cb"));
    }
    // 166: функция FL, `t` вне области функции (`Decode` t `[0 2]`).
    {
        let m = Mesh {
            cdec: vec![(0.0, 2.0)],
            ..Mesh::with_function(4, crate::cases::FL)
        };
        let r = triangles(&[tri(
            (20.0, 20.0),
            (180.0, 20.0),
            (100.0, 180.0),
            vec![0.0],
            vec![1.0],
            vec![2.0],
        )]);
        out.push(mesh_case(166, 72, &m, &r, "Cyan", "ddaef7afb874"));
    }
    // 167–169: первый флаг ≠ 0 — отказ всегда (Р8); «черновик» с gs не сверяется.
    let rec = |flag: u64, p: (f64, f64), c: f64| Record {
        flag: Some(flag),
        points: vec![p],
        colors: vec![cm(c, 0.0)],
    };
    for (n, records) in [
        (167, vec![rec(1, (100.0, 180.0), 0.6)]),
        (
            168,
            vec![
                rec(1, (20.0, 20.0), 0.2),
                rec(0, (180.0, 20.0), 0.6),
                rec(0, (100.0, 100.0), 0.9),
            ],
        ),
        (
            169,
            vec![
                rec(1, (100.0, 180.0), 0.6),
                rec(0, (20.0, 20.0), 0.2),
                rec(0, (180.0, 20.0), 0.6),
                rec(0, (100.0, 100.0), 0.9),
            ],
        ),
    ] {
        out.push(Case {
            name: format!("r26-{n:03}"),
            pdf: sh_page(Mesh::cmyk(4).stream(&records), Vec::new()),
            dpis: vec![72],
            expect: Expect::NotReady("Ilya"),
            warning: None,
            built: None,
            sixteen: None,
            draft: false,
        });
    }
    // 91: `BitsPerFlag 1` — жалоба gs (Р8), «черновик» = gs (пусто).
    {
        let r = triangles(&[tri(
            (20.0, 20.0),
            (180.0, 20.0),
            (100.0, 100.0),
            cm(0.2, 0.0),
            cm(0.2, 0.0),
            cm(0.2, 0.0),
        )]);
        let m = Mesh {
            bpf: 1,
            ..Mesh::cmyk(4)
        };
        out.push(Case {
            name: "r26-091".into(),
            pdf: sh_page(m.stream(&r), Vec::new()),
            dpis: vec![72],
            expect: Expect::NotReady("Ilya"),
            warning: None,
            built: Some(("Cyan", "e7e2dcff542d")),
            sixteen: None,
            draft: true,
        });
    }
    out
}

/// Случаи ревью диффа части 3, пп. 7, 8 (`measurements.md`, «Ревью диффа части 3»; замер
/// gs 10.08.0): `/Background` у Indexed — индекс (`trunc`, зажат в [0, hival]); неверный
/// `/Background` (не массив, короче числа компонент, не число среди первых) — шейдинг не
/// рисуется (`pdf.content`); тип 1 с необратимой `/Matrix` и перевёрнутым `/Domain` —
/// пусто, как gs. Под шейдингом — жёлтая подложка: фон с индексом 0 её закрывает.
pub fn review() -> Vec<Case> {
    let indexed = Mesh {
        space: "[/Indexed /DeviceCMYK 2 <00000000 FF000000 00FF0000>]".into(),
        bpc: 8,
        bpcm: 8,
        cdec: vec![(0.0, 255.0)],
        xy: (0.0, 255.0),
        ..Mesh::cmyk(4)
    };
    let cmyk = Mesh {
        bpc: 8,
        bpcm: 8,
        xy: (0.0, 255.0),
        ..Mesh::cmyk(4)
    };
    let tri_of = |c: Vec<f64>| {
        triangles(&[[
            ((20.0, 20.0), c.clone()),
            ((180.0, 20.0), c.clone()),
            ((100.0, 180.0), c),
        ]])
    };
    let under = "0 0 1 0 k 0 0 200 200 re f ";
    // Паттерн-заливка всей страницы (паттерн — объект 5, шейдинг — 6) или `sh`.
    let pattern = |shading: Vec<u8>| {
        let mut pdf = Pdf::new(
            "0 0 200 200",
            &format!("{under}/Pattern cs /P0 scn 0 0 200 200 re f"),
        );
        pdf.resources = "/Pattern << /P0 5 0 R >>".into();
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
        pdf.objects.push(shading);
        pdf.bytes()
    };
    let sh = |shading: Vec<u8>| {
        let mut pdf = Pdf::new("0 0 200 200", &format!("{under}/Sh0 sh"));
        pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
        pdf.objects.push(shading);
        pdf.bytes()
    };
    let with = |m: &Mesh, background: &str| Mesh {
        extra: format!(" /Background {background}"),
        ..m.clone()
    };
    let case = |name: &str, pdf: Vec<u8>, warning: Option<&'static str>| Case {
        name: format!("рв-{name}"),
        pdf,
        dpis: vec![72],
        expect: Expect::Match,
        warning,
        built: None,
        sixteen: None,
        draft: false,
    };
    let content = Some("pdf.content");
    let one = tri_of(vec![1.0]);
    let cyan = tri_of(vec![1.0, 0.0, 0.0, 0.0]);
    let mut out = vec![
        // Indexed: индекс 2; 4 > hival — 2; 1,5 — 1; −1 — 0 (закрывает подложку); три числа
        // — первое.
        case("idx-2", pattern(with(&indexed, "[2]").stream(&one)), None),
        case("idx-4", pattern(with(&indexed, "[4]").stream(&one)), None),
        case(
            "idx-1.5",
            pattern(with(&indexed, "[1.5]").stream(&one)),
            None,
        ),
        case(
            "idx-neg",
            pattern(with(&indexed, "[-1]").stream(&one)),
            None,
        ),
        case(
            "idx-3num",
            pattern(with(&indexed, "[2 0 1]").stream(&one)),
            None,
        ),
        case(
            "idx-empty",
            pattern(with(&indexed, "[]").stream(&one)),
            content,
        ),
        case(
            "idx-sh-name",
            sh(with(&indexed, "/Foo").stream(&one)),
            content,
        ),
        // DeviceCMYK: короче четырёх и не число среди первых — не рисуется; хвост — любой.
        case(
            "cmyk-sh-3",
            sh(with(&cmyk, "[0 1 0]").stream(&cyan)),
            content,
        ),
        case(
            "cmyk-mixed",
            pattern(with(&cmyk, "[0 /a 1 0]").stream(&cyan)),
            content,
        ),
        case(
            "cmyk-tail",
            pattern(with(&cmyk, "[0 1 0 0 /a]").stream(&cyan)),
            None,
        ),
    ];
    // Тип 2 с коротким `/Background` — тоже не рисуется.
    out.push(case(
        "axial-sh-3",
        sh(
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [50 0 150 0] /Function \
             << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0 0] /N 1 >> \
             /Background [0 1 0] >>"
                .to_vec(),
        ),
        content,
    ));
    // Тип 1: необратимая `/Matrix` (строки равны) и перевёрнутый `/Domain` — пусто.
    let functional = |extra: &str| {
        let mut pdf = Pdf::new("0 0 200 200", &format!("{under}/Sh0 sh"));
        pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
        pdf.objects.push(
            format!("<< /ShadingType 1 /ColorSpace /DeviceCMYK /Function 6 0 R {extra} >>")
                .into_bytes(),
        );
        pdf.objects.push(stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 0 }",
        ));
        pdf.bytes()
    };
    out.push(case(
        "t1-plain",
        functional("/Matrix [180 0 0 180 10 10]"),
        None,
    ));
    out.push(case(
        "t1-matrix-row",
        functional("/Matrix [180 0 180 0 10 10]"),
        None,
    ));
    out.push(case(
        "t1-domain-x",
        functional("/Domain [1 0 0 1] /Matrix [180 0 0 180 10 10]"),
        None,
    ));
    out
}
