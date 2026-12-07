# Sources of the test files

The files here were made for the engine's tests by the project's scripts.

| Files | How they were made |
|---|---|
| `dct_*.jpg` | progressive, arithmetic-coded, restart-interval and RGB-without-YCbCr JPEG files of a smooth synthetic pattern with deterministic noise, compressed by `cjpeg` (libjpeg-turbo) |
| `jpx_gray8_8192x4096.jp2` | an 8192 × 4096 8-bit grey image, every sample 128, encoded by `opj_compress` (OpenJPEG) with its defaults |
| `s173_p2/*.pdf` | synthetic PDF scenes of text painted with patterns, written by the scripts |
| `s173_p3/*.pdf` | synthetic PDF scenes of forms without `/Resources`, written by the scripts |
