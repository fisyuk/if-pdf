//! Шрифты бомб A8 и устойчивости A9 (бриф S1-18): правка таблиц sfnt, малый TrueType,
//! байткод TrueType с циклом, CID-keyed CFF с большими INDEX. Байткод и таблицы — по
//! спецификациям OpenType (`https://learn.microsoft.com/typography/opentype/spec/`:
//! `otff`, `glyf`, `loca`, `maxp`, `tt_instructions`) и Adobe TN 5176 (CFF).
#![allow(dead_code)]

/// Таблицы sfnt по каталогу: (тег, байты).
pub fn tables(data: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let u16_at = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
    let u32_at =
        |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    (0..usize::from(u16_at(4)))
        .map(|i| {
            let rec = 12 + 16 * i;
            let tag = [data[rec], data[rec + 1], data[rec + 2], data[rec + 3]];
            let at = u32_at(rec + 8) as usize;
            let len = u32_at(rec + 12) as usize;
            (tag, data[at..at + len].to_vec())
        })
        .collect()
}

/// Сборка sfnt (TrueType, 0x00010000): каталог по тегам, таблицы с выравниванием 4.
pub fn assemble(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut tables = tables.to_vec();
    tables.sort_by_key(|(tag, _)| *tag);
    let n = tables.len() as u16;
    let mut power = 1u16;
    let mut log = 0u16;
    while power * 2 <= n {
        power *= 2;
        log += 1;
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&(power * 16).to_be_bytes());
    out.extend_from_slice(&log.to_be_bytes());
    out.extend_from_slice(&(n * 16 - power * 16).to_be_bytes());
    let mut at = 12 + 16 * tables.len();
    let mut body = Vec::new();
    for (tag, data) in &tables {
        let sum = data.chunks(4).fold(0u32, |s, c| {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            s.wrapping_add(u32::from_be_bytes(w))
        });
        out.extend_from_slice(tag);
        out.extend_from_slice(&sum.to_be_bytes());
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        at = 12 + 16 * tables.len() + body.len();
    }
    out.extend_from_slice(&body);
    out
}

/// Таблица `tag` заменена (или добавлена).
pub fn with_table(data: &[u8], tag: &[u8; 4], bytes: Vec<u8>) -> Vec<u8> {
    let mut all: Vec<([u8; 4], Vec<u8>)> =
        tables(data).into_iter().filter(|(t, _)| t != tag).collect();
    all.push((*tag, bytes));
    assemble(&all)
}

/// `fpgm` с деревом вызовов (FreeType 2.15.0 ограничивает обратные переходы и
/// `LOOPCALL` числом точек и `cvt`, `ttinterp.c`, а `CALL` — нет): функция 0 — 50 пар
/// `PUSHB[0] 0`, `POP`; функция k = 1…3 — 10 пар `PUSHB[0] k − 1`, `CALL`; функция 4 —
/// `top` вызовов функции 3. Опкодов одного вызова функции 4 (с `ENDF`): 101 у функции 0,
/// 1 031, 10 331, 103 331 у 1–3, у 4 — `top` × 103 333 + 1; с [`CALL_ROOT`] — ещё 2.
pub fn call_tree(top: u8) -> Vec<u8> {
    let mut code = Vec::new();
    for k in 0u8..5 {
        code.extend_from_slice(&[0xB0, k, 0x2C]); // PUSHB[0] k, FDEF
        let (calls, callee) = match k {
            0 => (0, 0),
            4 => (top, 3),
            _ => (10, k - 1),
        };
        if k == 0 {
            for _ in 0..50 {
                code.extend_from_slice(&[0xB0, 0, 0x21]); // PUSHB[0] 0, POP
            }
        }
        for _ in 0..calls {
            code.extend_from_slice(&[0xB0, callee, 0x2B]); // PUSHB[0] callee, CALL
        }
        code.push(0x2D); // ENDF
    }
    code
}

/// Опкодов прогона [`CALL_ROOT`] при `top` вызовах функции 3.
pub fn call_tree_opcodes(top: u64) -> u64 {
    top * 103_333 + 1 + 2
}

/// Вызов корня дерева: `PUSHB[0] 4`, `CALL`.
pub const CALL_ROOT: [u8; 3] = [0xB0, 4, 0x2B];

/// Глифы `glyf` по `loca` (формат из `head`).
/// Таблицы sfnt: тег и байты.
type Tables = Vec<([u8; 4], Vec<u8>)>;

fn glyphs(data: &[u8]) -> (Vec<Vec<u8>>, Tables) {
    let all = tables(data);
    let get = |tag: &[u8; 4]| {
        all.iter()
            .find(|(t, _)| t == tag)
            .map(|(_, d)| d.clone())
            .unwrap()
    };
    let head = get(b"head");
    let loca = get(b"loca");
    let glyf = get(b"glyf");
    let long = i16::from_be_bytes([head[50], head[51]]) == 1;
    let offsets: Vec<usize> = if long {
        loca.chunks(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]) as usize)
            .collect()
    } else {
        loca.chunks(2)
            .map(|c| 2 * usize::from(u16::from_be_bytes([c[0], c[1]])))
            .collect()
    };
    let glyphs = offsets
        .windows(2)
        .map(|w| glyf[w[0]..w[1].max(w[0])].to_vec())
        .collect();
    (glyphs, all)
}

/// sfnt с новыми глифами: `glyf`, `loca` (длинный формат), `head`, `maxp.numGlyphs`.
fn with_glyphs(all: Vec<([u8; 4], Vec<u8>)>, glyphs: &[Vec<u8>]) -> Vec<u8> {
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for g in glyphs {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        glyf.extend_from_slice(g);
        while glyf.len() % 4 != 0 {
            glyf.push(0);
        }
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    let mut out: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for (tag, mut data) in all {
        match &tag {
            b"glyf" | b"loca" => continue,
            b"head" => data[50..52].copy_from_slice(&1i16.to_be_bytes()),
            b"maxp" => data[4..6].copy_from_slice(&(glyphs.len() as u16).to_be_bytes()),
            _ => {}
        }
        out.push((tag, data));
    }
    out.push((*b"glyf", glyf));
    out.push((*b"loca", loca));
    assemble(&out)
}

/// Простой глиф с другими инструкциями; составной и пустой — как есть.
fn reprogram(glyph: &[u8], program: &[u8]) -> Vec<u8> {
    if glyph.len() < 10 || i16::from_be_bytes([glyph[0], glyph[1]]) < 0 {
        return glyph.to_vec();
    }
    let contours = usize::from(u16::from_be_bytes([glyph[0], glyph[1]]));
    let at = 10 + 2 * contours;
    let len = usize::from(u16::from_be_bytes([glyph[at], glyph[at + 1]]));
    let mut out = glyph[..at].to_vec();
    out.extend_from_slice(&(program.len() as u16).to_be_bytes());
    out.extend_from_slice(program);
    out.extend_from_slice(&glyph[at + 2 + len..]);
    out
}

/// TrueType, у которого `fpgm` — дерево вызовов [`call_tree`] с `top` вызовами у
/// корня, а `prep` и все простые глифы зовут корень (бомба A8: «глиф и `prep` с циклом
/// до 10⁶ опкодов»). `maxp`: стек, функции и размер инструкций — с запасом.
pub fn looping(data: &[u8], top: u8) -> Vec<u8> {
    let (glyphs, all) = glyphs(data);
    let glyphs: Vec<Vec<u8>> = glyphs.iter().map(|g| reprogram(g, &CALL_ROOT)).collect();
    let all: Vec<([u8; 4], Vec<u8>)> = all
        .into_iter()
        .map(|(tag, mut d)| {
            match &tag {
                b"fpgm" => d = call_tree(top),
                b"prep" => d = CALL_ROOT.to_vec(),
                b"maxp" => {
                    // maxFunctionDefs, maxStackElements, maxSizeOfInstructions.
                    d[20..22].copy_from_slice(&16u16.to_be_bytes());
                    d[24..26].copy_from_slice(&256u16.to_be_bytes());
                    d[26..28].copy_from_slice(&4096u16.to_be_bytes());
                }
                _ => {}
            }
            (tag, d)
        })
        .collect();
    with_glyphs(all, &glyphs)
}

/// Как [`looping`], и глиф `gid` — составной из `parts` ссылок на глиф `part` (у каждой
/// части свой прогон байткода, бриф A8).
pub fn composite(data: &[u8], top: u8, gid: usize, part: u16, parts: usize) -> Vec<u8> {
    let looped = looping(data, top);
    let (mut glyphs, all) = glyphs(&looped);
    let mut g = Vec::new();
    g.extend_from_slice(&(-1i16).to_be_bytes());
    g.extend_from_slice(&[0, 0, 0, 0, 0x03, 0xE8, 0x03, 0xE8]); // рамка 0 0 1000 1000
    for k in 0..parts {
        // ARG_1_AND_2_ARE_WORDS | ARGS_ARE_XY_VALUES | MORE_COMPONENTS (кроме последней).
        let more = if k + 1 < parts { 0x0020 } else { 0 };
        g.extend_from_slice(&(0x0003u16 | more).to_be_bytes());
        g.extend_from_slice(&part.to_be_bytes());
        g.extend_from_slice(&[0, 0, 0, 0]);
    }
    glyphs[gid] = g;
    let all: Vec<([u8; 4], Vec<u8>)> = all
        .into_iter()
        .map(|(tag, mut d)| {
            if &tag == b"maxp" {
                // maxComponentElements, maxComponentDepth.
                let n = u16::try_from(parts).unwrap_or(u16::MAX);
                d[28..30].copy_from_slice(&n.to_be_bytes());
                d[30..32].copy_from_slice(&1u16.to_be_bytes());
            }
            (tag, d)
        })
        .collect();
    with_glyphs(all, &glyphs)
}

/// `maxp` 1.0 со всеми полями 65 535 (бриф A8).
pub fn maxp_all_max(data: &[u8]) -> Vec<u8> {
    let mut maxp = 0x0001_0000u32.to_be_bytes().to_vec();
    for _ in 0..14 {
        maxp.extend_from_slice(&u16::MAX.to_be_bytes());
    }
    with_table(data, b"maxp", maxp)
}

/// Малый TrueType (≈ 0,5 КиБ): глиф 0 пустой, глиф 1 — квадрат, код 65 подтаблицы (1,0)
/// формата 0 — глиф 1; без байткода. Для страниц со множеством программ.
pub fn tiny_truetype() -> Vec<u8> {
    let be16 = |v: i32| (v as u16).to_be_bytes();
    let mut head = Vec::new();
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // version
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // fontRevision
    head.extend_from_slice(&0u32.to_be_bytes()); // checkSumAdjustment
    head.extend_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    head.extend_from_slice(&be16(0)); // flags
    head.extend_from_slice(&be16(1000)); // unitsPerEm
    head.extend_from_slice(&[0; 16]); // created, modified
    for v in [0, 0, 1000, 1000] {
        head.extend_from_slice(&be16(v)); // xMin yMin xMax yMax
    }
    head.extend_from_slice(&be16(0)); // macStyle
    head.extend_from_slice(&be16(8)); // lowestRecPPEM
    head.extend_from_slice(&be16(2)); // fontDirectionHint
    head.extend_from_slice(&be16(1)); // indexToLocFormat: длинный
    head.extend_from_slice(&be16(0)); // glyphDataFormat
    let mut hhea = 0x0001_0000u32.to_be_bytes().to_vec();
    for v in [800, -200, 0, 1000, 0, 0, 1000, 1, 0, 0, 0, 0, 0, 0, 0, 2] {
        hhea.extend_from_slice(&be16(v));
    }
    let mut maxp = 0x0001_0000u32.to_be_bytes().to_vec();
    for v in [2, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0] {
        maxp.extend_from_slice(&be16(v));
    }
    let mut hmtx = Vec::new();
    for (advance, lsb) in [(500, 0), (1000, 100)] {
        hmtx.extend_from_slice(&be16(advance));
        hmtx.extend_from_slice(&be16(lsb));
    }
    // Квадрат (100, 0)–(900, 800): точки на кривой, приращения int16.
    let mut square = Vec::new();
    for v in [1, 100, 0, 900, 800, 3, 0] {
        square.extend_from_slice(&be16(v)); // контуров, рамка, конец контура, инструкций
    }
    square.extend_from_slice(&[1, 1, 1, 1]);
    for v in [100, 800, 0, -800, 0, 0, 800, 0] {
        square.extend_from_slice(&be16(v));
    }
    let mut loca = Vec::new();
    for v in [0u32, 0, square.len() as u32] {
        loca.extend_from_slice(&v.to_be_bytes());
    }
    let mut cmap = Vec::new();
    for v in [0, 1, 1, 0] {
        cmap.extend_from_slice(&be16(v)); // version, numTables, platform 1, encoding 0
    }
    cmap.extend_from_slice(&12u32.to_be_bytes());
    for v in [0, 262, 0] {
        cmap.extend_from_slice(&be16(v)); // формат 0, длина, язык
    }
    let mut ids = [0u8; 256];
    ids[65] = 1;
    cmap.extend_from_slice(&ids);
    let mut post = 0x0003_0000u32.to_be_bytes().to_vec();
    post.extend_from_slice(&[0; 28]);
    assemble(&[
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"maxp", maxp),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"glyf", square),
        (*b"cmap", cmap),
        (*b"post", post),
    ])
}

/// Число CFF (TN 5176, табл. 3): всегда 5 байт (оператор 29).
fn int5(out: &mut Vec<u8>, v: i32) {
    out.push(29);
    out.extend_from_slice(&v.to_be_bytes());
}

/// INDEX CFF с `offSize` 4.
fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    out.push(4);
    let mut at = 1u32;
    out.extend_from_slice(&at.to_be_bytes());
    for item in items {
        at += item.len() as u32;
        out.extend_from_slice(&at.to_be_bytes());
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

/// CID-keyed CFF (TN 5176) с `glyphs` глифами (глиф 0 пустой, прочие — квадрат), одним
/// Font DICT и локальными и глобальными подпрограммами по `subrs` штук. `beyond` —
/// последнее смещение INDEX `CharStrings` за концом данных (битая программа).
pub fn cid_cff(glyphs: u16, subrs: usize, beyond: bool) -> Vec<u8> {
    let square: Vec<u8> = vec![
        239, 239, 21, // 100 100 rmoveto
        248, 136, 6, // 500 hlineto
        248, 136, 7, // 500 vlineto
        252, 136, 6,  // -500 hlineto
        14, // endchar
    ];
    let charstrings: Vec<Vec<u8>> = (0..glyphs)
        .map(|g| if g == 0 { vec![14] } else { square.clone() })
        .collect();
    let subr: Vec<Vec<u8>> = (0..subrs).map(|_| vec![11]).collect(); // return
    let name = index(&[b"PdfeTestCid".to_vec()]);
    let strings = index(&[b"Adobe".to_vec(), b"Identity".to_vec()]);
    let global = index(&subr);
    // charset формата 2: CID 1…glyphs−1 одним отрезком.
    let mut charset = vec![2];
    charset.extend_from_slice(&1u16.to_be_bytes());
    charset.extend_from_slice(&(glyphs.saturating_sub(2)).to_be_bytes());
    // FDSelect формата 3: все глифы — FD 0.
    let mut fdselect = vec![3];
    fdselect.extend_from_slice(&1u16.to_be_bytes());
    fdselect.extend_from_slice(&0u16.to_be_bytes());
    fdselect.push(0);
    fdselect.extend_from_slice(&glyphs.to_be_bytes());
    let mut chars = index(&charstrings);
    if beyond && glyphs > 0 {
        // Последнее смещение — за концом данных.
        let last = 3 + 4 * usize::from(glyphs);
        chars[last..last + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    }
    let local = index(&subr);
    // Private: defaultWidthX 0; Subrs — сразу за Private.
    let private_len = 2 + 6;
    let mut private = vec![139, 20];
    int5(&mut private, private_len);
    private.push(19); // Subrs
    // Раскладка: заголовок, Name, Top DICT INDEX, String, Global Subr, charset,
    // FDSelect, CharStrings, FDArray, Private, Local Subrs. Top DICT — постоянной длины.
    let top_len = {
        let mut probe = Vec::new();
        top(&mut probe, 0, 0, 0, 0, glyphs);
        probe.len()
    };
    let header = 4;
    let top_index = 2 + 1 + 8 + top_len;
    let at_charset = header + name.len() + top_index + strings.len() + global.len();
    let at_fdselect = at_charset + charset.len();
    let at_chars = at_fdselect + fdselect.len();
    let at_fdarray = at_chars + chars.len();
    let mut fd = Vec::new();
    int5(&mut fd, private_len);
    let fdarray_len = 2 + 1 + 8 + fd.len() + 5 + 1;
    let at_private = at_fdarray + fdarray_len;
    int5(&mut fd, at_private as i32);
    fd.push(18); // Private
    let fdarray = index(&[fd]);
    assert_eq!(fdarray.len(), fdarray_len);
    let mut topdict = Vec::new();
    top(
        &mut topdict,
        at_charset as i32,
        at_fdselect as i32,
        at_chars as i32,
        at_fdarray as i32,
        glyphs,
    );
    let mut out = vec![1, 0, 4, 4];
    out.extend_from_slice(&name);
    out.extend_from_slice(&index(&[topdict]));
    out.extend_from_slice(&strings);
    out.extend_from_slice(&global);
    out.extend_from_slice(&charset);
    out.extend_from_slice(&fdselect);
    out.extend_from_slice(&chars);
    out.extend_from_slice(&fdarray);
    out.extend_from_slice(&private);
    out.extend_from_slice(&local);
    out
}

/// Top DICT CID-keyed CFF: ROS (Adobe-Identity-0), CIDCount, charset, FDSelect,
/// CharStrings, FDArray.
fn top(out: &mut Vec<u8>, charset: i32, fdselect: i32, chars: i32, fdarray: i32, glyphs: u16) {
    int5(out, 391);
    int5(out, 392);
    int5(out, 0);
    out.extend_from_slice(&[12, 30]); // ROS
    int5(out, i32::from(glyphs));
    out.extend_from_slice(&[12, 34]); // CIDCount
    int5(out, charset);
    out.push(15); // charset
    int5(out, fdselect);
    out.extend_from_slice(&[12, 37]); // FDSelect
    int5(out, chars);
    out.push(17); // CharStrings
    int5(out, fdarray);
    out.extend_from_slice(&[12, 36]); // FDArray
}

/// Глиф кода `code` по подтаблице `cmap` (3,1) формата 4 (OpenType, `cmap`).
pub fn gid_of(data: &[u8], code: u16) -> u16 {
    let all = tables(data);
    let cmap = &all.iter().find(|(t, _)| t == b"cmap").expect("cmap").1;
    let u16_at = |at: usize| u16::from_be_bytes([cmap[at], cmap[at + 1]]);
    let u32_at =
        |at: usize| u32::from_be_bytes([cmap[at], cmap[at + 1], cmap[at + 2], cmap[at + 3]]);
    let sub = (0..usize::from(u16_at(2)))
        .map(|i| 4 + 8 * i)
        .find(|&rec| (u16_at(rec), u16_at(rec + 2)) == (3, 1))
        .map(|rec| u32_at(rec + 4) as usize)
        .expect("(3,1)");
    assert_eq!(u16_at(sub), 4, "формат 4");
    let segs = usize::from(u16_at(sub + 6)) / 2;
    let ends = sub + 14;
    let starts = ends + 2 * segs + 2;
    let deltas = starts + 2 * segs;
    let ranges = deltas + 2 * segs;
    for i in 0..segs {
        if code > u16_at(ends + 2 * i) {
            continue;
        }
        let start = u16_at(starts + 2 * i);
        if code < start {
            return 0;
        }
        let delta = u16_at(deltas + 2 * i);
        let range = u16_at(ranges + 2 * i);
        if range == 0 {
            return code.wrapping_add(delta);
        }
        let at = ranges + 2 * i + usize::from(range) + 2 * usize::from(code - start);
        let gid = u16_at(at);
        return if gid == 0 { 0 } else { gid.wrapping_add(delta) };
    }
    0
}
