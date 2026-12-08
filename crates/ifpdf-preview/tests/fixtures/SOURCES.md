# Fixtures of `ifpdf-preview`

`basic.pdf` — a synthetic PDF 1.7 page of 20 × 10 points with a red rectangle `[2 2 4 4]` in the `/Contents` stream. Built for S1-3, no third-party resources. Used in the tests of the operation and of the CLI.

`lcms8.tsv` — fixture A4 of S1-21 (measurement Z4, `docs/tasks/S1-21/method/z4.py --fixture`): 4 096 random 8-bit CMYK values and the nodes 5⁴, output of lcms 2.19.1 (Homebrew `little-cms2`, MIT) `TYPE_CMYK_8 → TYPE_RGB_8` from `ISOcoated_v2_bas.ICC` to `sRGB.icc`, Relative, flags `HIGHRESPRECALC | BLACKPOINTCOMPENSATION`. A line is `c m y k<TAB>r g b`.
