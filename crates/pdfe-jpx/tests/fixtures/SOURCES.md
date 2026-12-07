# Sources of the test files

The files here were made for the engine's tests by the project's scripts: synthetic raw
samples, code streams encoded from them by `opj_compress` (OpenJPEG), and JP2 boxes
(ITU-T T.800, Annex I) written by the scripts around the code streams. `gray8_raw.j2k`
is a bare code stream without boxes.

`jp2h.tsv` is the reference: for each file, what the OpenJPEG library (`libopenjp2`
2.5.4) reads and decodes (colour space, profile, components and a hash of their
samples), written by a small C program of the project.
