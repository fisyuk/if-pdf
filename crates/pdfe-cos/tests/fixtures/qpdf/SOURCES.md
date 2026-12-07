# Фикстуры qpdf

Шесть тестовых файлов проекта qpdf, без изменений. Скачаны координатором 2026-11-24 с разрешения Ильи (`docs/DECISIONS.md`, список — `docs/research/12_s0-5_public_pdfs.md`); в git — по строке таблицы решений `docs/DECISIONS.md` «Размещение тестовых PDF S0-5 — по допущению…» (`origin/main`, коммит `b4d4c9e`). `sample-form.pdf` сюда не входит: в нём встроено подмножество шрифта Arial (Monotype), на которое Apache-2.0 qpdf не распространяется; он остаётся в `corpus-private/pdf/qpdf/`.

- Источник: https://github.com/qpdf/qpdf, коммит `4eba95899886e851cc41d76886483b347612f2a8`, папка `qpdf/qtest/qpdf/`.
- Лицензия: Apache-2.0 (https://api.github.com/repos/qpdf/qpdf/license; `README.md` qpdf, раздел «Copyright, License»; отдельной оговорки о тестовых файлах нет — `docs/research/12_s0-5_public_pdfs.md`); копия текста — `LICENSE-APACHE` рядом (взята из `hayro-syntax` 0.9.0 без загрузки, текст лицензии тот же).
- qpdf notice (Apache-2.0 §4(d)): https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/NOTICE.md checked: it concerns qpdf's library and its qtest test driver, not these six files.
- Правообладатель по `README.md` qpdf: 2005–2021 Jay Berkenbilt, 2022–2026 Jay Berkenbilt and Manfred Holger.
- `.gitattributes` рядом (`*.pdf binary`): без него клон с `core.autocrlf=true` меняет переводы строк, смещения xref съезжают, а hayro молча чинит файл.

| Файл | Байт | sha256 | URL |
|---|---|---|---|
| `bad-xref.pdf` | 819 | `5895dfedf978f600b12e29643617dbb111869b60526d957878e349571e1467d1` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/bad-xref.pdf |
| `damaged-stream.pdf` | 77635 | `91e119f2db2e9f738f696ddacea90498d460b0afda0fcdf71bb6281fc5085819` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/damaged-stream.pdf |
| `form-xobjects-some-resources1.pdf` | 4862 | `360d6901240cf766731c8c24faed8c5d159f83d9949c71500595f7f0c4b6ba67` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/form-xobjects-some-resources1.pdf |
| `hybrid-xref.pdf` | 16902 | `df1ae8b9cb2378aaeda6fdc11146dd37328737fd050941390d2c6bd188eea0e4` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/hybrid-xref.pdf |
| `incremental-1.pdf` | 1423 | `5f9c43d3f201d8e9ea77aa162bf4eb527c563f9db3626a736455e003cf5baaf3` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/incremental-1.pdf |
| `nested-form-xobjects.pdf` | 5487 | `4ff6786aec0e72f714ef3f3f84075ee94cad81b78efa4b310f7df9cb1096d78b` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/nested-form-xobjects.pdf |
