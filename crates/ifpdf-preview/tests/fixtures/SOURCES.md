# Фикстуры `ifpdf-preview`

`basic.pdf` — синтетическая страница PDF 1.7 размером 20 × 10 пунктов с красным прямоугольником `[2 2 4 4]` в потоке `/Contents`. Собрана для S1-3, сторонних ресурсов нет. Используется в тестах операции и CLI.

`lcms8.tsv` — фикстура A4 S1-21 (замер З4, `docs/tasks/S1-21/method/z4.py --fixture`): 4 096 случайных CMYK 8 бит и узлы 5⁴, выход lcms 2.19.1 (Homebrew `little-cms2`, MIT) `TYPE_CMYK_8 → TYPE_RGB_8` от `ISOcoated_v2_bas.ICC` к `sRGB.icc`, Relative, флаги `HIGHRESPRECALC | BLACKPOINTCOMPENSATION`. Строка — `c m y k<TAB>r g b`.
