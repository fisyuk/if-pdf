# Фикстуры шрифтов S1-18

Производные Liberation Sans 2.1.5 (SIL OFL 1.1, текст — `OFL.txt`) для правил
текста (бриф S1-18, Р15). Пишет `docs/tasks/S1-18/method/fixtures.py`
(fontTools 4.55.3 в venv, `python3 -I`); выход побайтно повторяем, суммы —
`SHA256SUMS`. Имена — `PdfeTest…`, без Reserved Font Name «Liberation»,
«Arimo», «Tinos», «Cousine»; у `tricky.ttf` семейство `DFKaiShu` из списка
«хитрых» шрифтов FreeType.

| Файл | Что |
|---|---|
| `pdfetest-sans.ttf` | подмножество Liberation Sans (ASCII, Latin-1, €, кириллица) с байткодом |
| `lib30.ttf`, `lib31.ttf`, `lib10.ttf` | только cmap (3,0) (F020…F07E и 0x42 → Z), только (3,1), только (1,0) |
| `libpost.ttf` | глиф «A» назван в `post` `myglyph` |
| `f1-nobytecode.ttf`, `f2-prep7.ttf`, `f3-prep8.ttf` | без байткода; `prep` 7 и 8 байт |
| `e15-glyph-0x28.ttf`, `e15-glyph-pop.ttf`, `e15-prep-0x28.ttf` | ошибки байткода в глифе «o» и в `prep` |
| `tricky.ttf` | «хитрый» TrueType |
| `nocmap.ttf`, `nohmtx.ttf`, `noloca.ttf`, `fewhmetrics.ttf` | без `cmap`; без `hhea`/`hmtx`; без `loca`; `numberOfHMetrics` < `numGlyphs` |
| `dots.ttf` | без байткода; глиф «A» — 4 000 одноточечных контуров на сетке 100 × 40 с шагом 10 (бомба текстовой обтравки) |
| `t1.pfb`, `t1-matrix.pfb` | Type 1: встроенная кодировка 65 → B, без «Q», глифы `Zhe` и `uni00c0`; FontMatrix 0,001 и [0,0005 0 0,0001 0,0005 0 0] |
| `t1-dagger.pfb` | Type 1: глифы `A` и `dagger`, встроенная кодировка 0x41 → A, 0xB2 → dagger |
| `cff-nomatrix.cff`, `type1c-2048.cff` | голый CFF без FontMatrix; Type1C с FontMatrix 1/2048 |
| `cid-fdarray.cff` | CID-keyed CFF без FontMatrix в Top DICT, FDArray из двух словарей; CID = GID Liberation Sans |
| `otf-cff.otf`, `otf-cid.otf` | OpenType-CFF с теми же CFF |
