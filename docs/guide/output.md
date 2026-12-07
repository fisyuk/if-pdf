# Output files and determinism

This page describes the files that each output device writes: the file format, the
colour and number of channels, the bits per sample, the compression, the file names and
what the file records about itself. The [full help](cli-help.txt) gives the class of
every switch on every device, and the [command line](cli.md) page explains the classes.
Where the engine writes something other than Ghostscript, the help and the
[compatibility](compatibility.md) page say so; this page does not repeat it.

## Rules for every device

The output is named with `-o <name>` or `-sOutputFile=<name>`; `-` writes to standard
output. A number in the name (`%d`, `%0Nd`, `%Nd`, `%ld` or `%x`; `%%` for a percent
sign) is replaced by the number of the output page, counted from 1 across all inputs of
the command line.

Without a number in the name, a device that writes TIFF or PSD takes one page only: more
pages are an `output.template` error before anything is rendered, on standard output as
well. The other devices write the pages one after another into the same file, or to
standard output. TIFF devices cannot write to standard output (`output.stdout`): the
file is finished by going back to its header.

When a run fails, the files it has written are removed.

Raster devices render at `-r<dpi>`. The CMYK devices also take a fractional resolution
and one value per axis (`-r100.5`, `-r150x300`); the RGB and gray devices take one whole
number for both axes. Without `-r` the devices render at 72 dpi, and `inkcov` and
`ink_cov` at 75 dpi. The raster covers the MediaBox,
or the box chosen with `-dUseCropBox`, `-dUseTrimBox`, `-dUseBleedBox` or `-dUseArtBox`.

## CMYK devices

These devices separate each selected page into plates and build the CMYK image from
them; the PSD devices write the plates themselves as channels. Colour is converted with
the built-in profiles unless switches name others; the help lists those switches.

### `tiffsep`

For each page, a CMYK composite and one plate per ink: the four process inks always,
and every spot ink the page uses.

- The composite has the name of the output page. A plate adds the ink name in
  parentheses before the extension: `sep1.tif` gives `sep1(Cyan).tif`,
  `sep1(Magenta).tif`, `sep1(Yellow).tif`, `sep1(Black).tif` and, for a spot ink named
  Orange, `sep1(Orange).tif`. A name that does not end in `.tif` or `.tiff` gets
  `(<ink>).tif` added at the end.
- In a plate name, bytes of the ink name outside printable ASCII and the characters
  `/`, `%`, `:` and `\` are written as `%` and two hexadecimal digits.
- A spot ink whose name differs only in case from a process ink or from another spot ink
  of the page gets a number after its name, so that no plate overwrites another on a
  file system that ignores case: `Gold` and `GOLD` give `sep1(Gold).tif` and
  `sep1(GOLD0).tif`.
- A plate is a TIFF with one 8-bit channel. Full ink is stored as 0 and no ink as 255,
  so the plate looks like a film: ink is dark.
- The composite is a CMYK TIFF with four 8-bit channels; each spot plate is added to it
  through the CMYK equivalent of the ink. It carries no ICC profile.
- Compression is LZW; `-sCompression=none` writes the files uncompressed.
- Each file records its resolution in dpi.
- More than one page needs a number in the output name.

```sh
# page 1 as a composite and five plates: four process inks and the spot ink Orange
if-pdf-engine -q -sDEVICE=tiffsep -r72 -o sep%d.tif input.pdf
```

### `tiff32nc`

- One CMYK TIFF per page, four 8-bit channels, without plates. Spot colours are drawn
  through their alternate colour space.
- The files are uncompressed; `-sCompression=lzw` writes LZW.
- The file carries the output profile as its ICC profile: the built-in print profile,
  the profile given with `-sOutputICCProfile`, or the output intent profile with
  `-dUsePDFX3Profile`. It records its resolution in dpi.
- More than one page needs a number in the output name.

```sh
# page 1 as one CMYK TIFF with LZW compression
if-pdf-engine -q -sDEVICE=tiff32nc -r72 -sCompression=lzw -o cmyk%d.tif input.pdf
```

### `tiffscaled32`

- The file of `tiff32nc` with `-dDownScaleFactor` applied (see Downscaling below):
  compression, profile, resolution and names as on `tiff32nc`. Without the switch, or
  with `-dDownScaleFactor=1`, it writes the same bytes as `tiff32nc`.

```sh
# page 1 rendered at 144 dpi and reduced to 72 dpi
if-pdf-engine -q -sDEVICE=tiffscaled32 -r144 -dDownScaleFactor=2 -o cmyk%d.tif input.pdf
```

### `tiff64nc`

- One CMYK TIFF per page, four 16-bit channels, without plates. Spot colours are drawn
  through their alternate colour space.
- The files are uncompressed; `-sCompression=lzw` writes LZW.
- The file carries the output profile, as on `tiff32nc`, and records its resolution in
  dpi.
- More than one page needs a number in the output name.

### `pamcmyk32`

- One CMYK image per page in the Netpbm PAM format: a text header (`P7`, the width and
  height, `DEPTH 4`, `MAXVAL 255`, `TUPLTYPE CMYK`, `ENDHDR`), then four 8-bit samples
  per pixel, row by row, where 255 is full ink. There is no compression.
- The header has no comment line, and the file records no resolution.
- Spot colours are drawn through their alternate colour space.
- Without a number in the output name, the images of all pages follow each other in one
  file or on standard output.

```sh
# page 1 as a PAM image
if-pdf-engine -q -sDEVICE=pamcmyk32 -r72 -o page%d.pam input.pdf
```

### `psdcmyk` and `psdcmyk16`

- One Photoshop (PSD) file per page with a channel per plate: cyan, magenta, yellow and
  black, then one channel for every spot ink the page uses, in ascending byte order of
  the ink names. `psdcmyk` writes 8 bits per channel, `psdcmyk16` 16 bits.
- Full ink is stored as 0 and no ink as 255, or 65535 on `psdcmyk16`.
- The file records the name of each spot channel and its display colour, taken from the
  CMYK equivalent of the ink.
- The file is uncompressed; `-sCompression` has no effect.
- The file carries the output profile, as on `tiff32nc`, and records its resolution in
  dpi.
- More than one page needs a number in the output name, also on standard output; a
  single page can go to standard output.
- A side over 30 000 pixels, more than 52 spot inks or an ink name longer than 255 bytes
  is refused with `separate.size` before anything is rendered.

```sh
# page 1 as a PSD file with five channels: four process inks and the spot ink Orange
if-pdf-engine -q -sDEVICE=psdcmyk -r72 -o page%d.psd input.pdf
```

### `jpegcmyk`

- One CMYK JPEG per page with four 8-bit components, none of them subsampled, without
  plates. Spot colours are drawn through their alternate colour space.
- Full ink is stored as 0 and no ink as 255. The file has an Adobe segment that marks
  the colours as not transformed, and no JFIF segment.
- The quality is set as on `jpeg`; `-sCompression` has no effect.
- The file carries the output profile, as on `tiff32nc`, and records no resolution.
- Without a number in the output name, the JPEG files of all pages follow each other in
  one file or on standard output.

### `inkcov` and `ink_cov`

- Text: one line per page with four numbers for cyan, magenta, yellow and black, each
  eight characters wide with five decimals, followed by ` CMYK OK`.
- `inkcov` gives the share of pixels where the ink is not zero, from 0 to 1. `ink_cov`
  gives the mean ink amount in percent, from 0 to 100.
- The numbers are counted on the CMYK image of the page at the resolution of the run;
  spot colours are drawn through their alternate colour space.
- Without a number in the output name, the lines of all pages go into one file or to
  standard output; with a number, each page has its own file.

```sh
# ink coverage of each page, one line per page, into a text file
if-pdf-engine -q -sDEVICE=inkcov -o coverage.txt input.pdf
```

### Downscaling

`-dDownScaleFactor=N` on `tiffsep`, `tiffscaled32`, `psdcmyk` and `psdcmyk16` renders
the page at the resolution of `-r` and reduces each block of N × N pixels to one pixel.

- Each ink of the output pixel is the sum of the ink over the block, plus half of N²
  rounded down, divided by N² and rounded down; 8 and 16 bits alike. Pixels on the right
  and bottom edges that do not fill a block are dropped.
- Spot plates are reduced the same way, and the composite is built from the reduced
  plates.
- N is a whole number from 1 to 8 written as one (`2`, not `2.0`), and the resolution
  divided by N is at least 1 on both axes; otherwise the run stops with `switch.value`,
  exit code 1, before anything is written. A page narrower or lower than N pixels stops
  with `separate.size`.
- TIFF files record the resolution divided by N. A PSD file records the resolution
  multiplied by the output side and divided by the rendered side, so the physical size
  of the rendered page is kept.
- With N = 1 the files are the same as without the switch.
- On `jpegcmyk` only N = 1 is taken; 2 to 8 stop with `switch.unsupported`, because gs
  reduces the page there otherwise than on `tiffscaled32`, in a way not yet measured.
- On `tiff32nc`, `tiff64nc`, `pamcmyk32`, `inkcov` and `ink_cov` the switch has no
  effect at any value, as in gs.

## RGB and gray devices

Without `-difPDFProof` the RGB and gray devices draw the page in the colour space of the
device, as ISO 32000-2 describes it (8.6.4.1, 10.2): DeviceRGB stays as it is on RGB
devices, other colour goes through ICC profiles to the device profile, overprint is not
applied (8.6.7). The device profile is `-sOutputICCProfile` (an RGB profile on RGB devices,
a gray one on gray devices), by default the engine's sRGB or sGrey; `-sDefaultRGBProfile`,
`-sDefaultGrayProfile` and `-sDefaultCMYKProfile` give the source profiles of the device
spaces, and `-dBlackPtComp=0` turns black point compensation off. The files carry the
device profile (see each device below).

With `-difPDFProof` before the first input the same devices write a print proof instead:
the page is separated into plates, the plates are combined into CMYK, and the CMYK is
converted through the print profile to sRGB, or to sGrey on the gray devices. Text and
graphics share one anti-aliasing setting, the larger of `-dTextAlphaBits` and
`-dGraphicsAlphaBits`; without these switches it is 1 (none), and 4 on `pngalpha`.

PNG and JPEG files record the resolution: PNG in pixels per metre, JPEG as its density
in dots per inch. Without a number in the output name, the PNG or JPEG files of all
pages follow each other in one file or on standard output.

### `png16m`

PNG with three 8-bit channels (RGB) on a white background. With the built-in sRGB the file
has an `sRGB` chunk (relative colorimetric) and the `gAMA` chunk PNG recommends with it;
with `-sOutputICCProfile` it has an `iCCP` chunk with that profile, named after the switch
value.

```sh
# every page in the device colour space
if-pdf-engine -q -sDEVICE=png16m -r72 -o page%d.png input.pdf
# page 1 as a print proof in PNG
if-pdf-engine -q -sDEVICE=png16m -difPDFProof -r72 -o proof%d.png input.pdf
```

### `pngalpha`

PNG with four 8-bit channels (RGB and alpha): where the page has nothing drawn, the
image is transparent. The colour profile as on `png16m`.

### `png16malpha`

The same file as `pngalpha`; only the default anti-aliasing differs (see above).

### `jpeg`

JPEG with three colour components, the colour channels subsampled by two in both
directions. The quality is `-dJPEGQ` from 1 to 100; 0 or no switch gives 75. The colour
profile is embedded in APP2 `ICC_PROFILE` markers.

### `tiff24nc`

TIFF with three 8-bit channels (RGB). The files are uncompressed; `-sCompression=lzw`
writes LZW. The file carries the device profile (sRGB by default) and records its
resolution in dpi. More
than one page needs a number in the output name.

### `pnggray`

PNG with one 8-bit gray channel and an `iCCP` chunk with the gray profile, named
`sGrey-v4.icc` by default or after the `-sOutputICCProfile` value.

### `jpeggray`

JPEG with one component. The quality is set as on `jpeg`. The gray profile is embedded
in APP2 `ICC_PROFILE` markers.

### `tiffgray`

TIFF with one 8-bit gray channel where 255 is white. Compression is as on `tiff24nc`.
The file carries the device profile (sGrey by default) and records its resolution in
dpi. More than one
page needs a number in the output name.

## PDF output

### `pdfwrite`

- Writes a complete new PDF file.
- Without switches that change content, the selected pages are copied: every object of
  the input is written with the same bytes, and the PDF version of the input is kept.
- When pages are left out or several inputs are joined, objects that nothing in the
  output refers to are not written.
- `-dCompatibilityLevel` sets the version of the output, from 1.3 to 1.7, or 2. A
  version below that of the input is reached by changing the document: transparency is
  flattened below 1.4, to a CMYK output profile, and optional content is resolved below
  1.5, its hidden content removed; what the version cannot carry stops the run with
  `version.lower`. Below 1.5 the file has a cross-reference table. `2` writes the PDF 2.0
  header and changes nothing else; a graphics state with transfer functions stops the
  run with `version.lower`.
- With `-dWriteObjStms=false` and `-dWriteXRefStm=false` the file has a cross-reference
  table and no object streams; without them the layout of the input is kept.
- `-dPDFX=1` and `=3` write PDF 1.3 with transparency flattened, `=4` writes PDF 1.6. A
  page without a TrimBox gets one equal to its visible area (the CropBox within the
  MediaBox), and under `=3` and `=4` a BleedBox too; transfer functions are removed. The
  output intent comes from a pdfmark definition file given as an input. `=4` writes the
  PDF/X-4 claim when the written file passes the PDF/X-4 check; `=1` and `=3` write only
  the claim of the definition file's `/DOCINFO`.
- With a number in the output name, each page is its own PDF; `-` writes to standard
  output.
- The help lists the rest: what happens to references to pages that are left out, to
  outlines when inputs are joined, and to dates, `/ID` and `/Rotate`.

```sh
# copy the pages of input.pdf into a new file
if-pdf-engine -q -sDEVICE=pdfwrite -o copy.pdf input.pdf
```

## No output

### `nullpage`

Reads and draws the selected pages and writes nothing; `-dNODISPLAY` selects it as well.

## Devices that are not supported

The devices on the `not supported:` line of the [help](cli-help.txt), and any other
name, are refused with `device.unsupported` and exit code 1.

## Large TIFF files

A TIFF file is written as BigTIFF, with 64-bit offsets, when the largest size the file
could have exceeds 4 GiB minus one byte. That size is worked out before writing from the
raster size, the channels, the bits, the compression and the embedded profile, never
from the content, so the same page and switches always give the same choice. A reader
of such a file must support BigTIFF.

## Colour profiles in files

`tiff32nc`, `tiffscaled32`, `tiff64nc`, `psdcmyk`, `psdcmyk16` and `jpegcmyk` carry the
output profile. The RGB and gray devices carry the profile of their pixels: TIFF files
as their ICC profile tag, JPEG files in APP2 markers, PNG files in an `iCCP` chunk, or
with the built-in sRGB as an `sRGB` chunk. `tiffsep` and `pamcmyk32` carry no profile.

## Determinism

The same build of the engine, the same input and the same switches give the same bytes
in every output file and the same standard output. TIFF files have no software or date
tags, PAM files no comment line, PNG files no time or text chunks, and `pdfwrite` writes
no new dates, `/ID` or XMP. The tests run every example on these guide pages twice and
compare the files and the standard output byte for byte.

Output of another build, for example on another operating system or processor, is not
promised to be the same bytes.
