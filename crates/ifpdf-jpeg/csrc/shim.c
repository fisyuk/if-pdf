/*
 * Прослойка ifpdf-jpeg над libjpeg-turbo 3.2.1 (бриф S1-23, пп. 8 и 10) —
 * единственное, что зовёт Rust. Глобального изменяемого состояния нет.
 *
 * Ошибки libjpeg: своя error_exit форматирует сообщение и делает longjmp к
 * setjmp в той же функции прослойки, которая вызвала libjpeg. Между setjmp и
 * longjmp нет кадров Rust, обратных вызовов в Rust нет. После ошибки объект
 * libjpeg уничтожается (jpeg_destroy_*).
 *
 * Разжатие идёт по шагам (бриф, п. 10): заголовок и размеры выхода, затем
 * Rust проверяет точность и размер, затем jpeg_start_decompress, затем Rust
 * выделяет буфер, затем строки. Каждый шаг — своя функция со своим setjmp.
 */

#include <limits.h>
#include <setjmp.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define JPEG_INTERNALS /* jpegint.h: cinfo->master->lossless */
#include "jpeglib.h"

/* Раскладка Report в src/ffi.rs зашита числом 200 (ревью диффа, п. 5).
   Проверка препроцессором, а не _Static_assert: MSVC в режиме C без /std:c11
   его не знает. */
#if JMSG_LENGTH_MAX != 200
#error "JMSG_LENGTH_MAX != 200: update MSG in src/ffi.rs"
#endif

/* Предел выхода сжатия: размер отдаётся в unsigned long (jpeg_mem_dest,
   term_mem_destination, jdatadst.c:196), на Windows это 32 бита, и выход
   больше ULONG_MAX обрезался бы молча (ревью диффа, п. 5). */
#if ULONG_MAX < SIZE_MAX
#define PDFE_JPEG_OUT_CAP ((size_t)ULONG_MAX)
#else
#define PDFE_JPEG_OUT_CAP SIZE_MAX
#endif

/* Виды итога; те же числа в src/ffi.rs. */
#define PDFE_JPEG_OK 0
#define PDFE_JPEG_MALFORMED 1
#define PDFE_JPEG_UNSUPPORTED 2
#define PDFE_JPEG_LIMIT 3
#define PDFE_JPEG_USAGE 4

/* Цвета; те же числа в src/ffi.rs. */
#define PDFE_COLOR_UNKNOWN 0
#define PDFE_COLOR_GRAY 1
#define PDFE_COLOR_YCBCR 2
#define PDFE_COLOR_RGB 3
#define PDFE_COLOR_CMYK 4
#define PDFE_COLOR_YCCK 5

#define PDFE_WARNINGS 16

typedef struct {
  int32_t kind;
  int32_t msg_code;
  char message[JMSG_LENGTH_MAX];
  uint64_t warning_count;
  int32_t warnings_stored;
  char warnings[PDFE_WARNINGS][JMSG_LENGTH_MAX];
  /* Коды всех предупреждений (msg_code, бит на код 0…255): обрыв gs различает кодом
     JWRN_JPEG_EOF, а не текстом (бриф S1-17, Р10). */
  uint64_t warning_codes[4];
} pdfe_jpeg_report;

typedef struct {
  uint32_t width;
  uint32_t height;
  int32_t components;
  int32_t precision;
  int32_t color;
  int32_t jfif;
  int32_t adobe;
  int32_t adobe_transform;
  int32_t progressive;
  int32_t arithmetic;
  int32_t lossless;
  uint32_t out_width;
  uint32_t out_height;
  int32_t out_components;
  int32_t out_color;
} pdfe_jpeg_header;

typedef struct {
  struct jpeg_error_mgr pub; /* первым: cinfo->err указывает сюда */
  jmp_buf jump;
  int limit_hit; /* свой предел прослойки: сканы или размер выхода */
  pdfe_jpeg_report *report;
} pdfe_jpeg_error;

typedef struct {
  struct jpeg_progress_mgr pub; /* первым: cinfo->progress указывает сюда */
  pdfe_jpeg_error *err;
  unsigned int max_scans;
} pdfe_jpeg_progress;

/* ---- ошибки и предупреждения -------------------------------------------- */

static void on_error_exit(j_common_ptr cinfo) {
  pdfe_jpeg_error *err = (pdfe_jpeg_error *)cinfo->err;
  err->report->msg_code = err->pub.msg_code;
  (*err->pub.format_message)(cinfo, err->report->message);
  longjmp(err->jump, 1);
}

static void on_emit_message(j_common_ptr cinfo, int level) {
  pdfe_jpeg_error *err = (pdfe_jpeg_error *)cinfo->err;
  pdfe_jpeg_report *report = err->report;
  if (level != -1) return; /* трассировка не нужна */
  err->pub.num_warnings++;
  report->warning_count++;
  if (err->pub.msg_code >= 0 && err->pub.msg_code < 256)
    report->warning_codes[err->pub.msg_code / 64] |= (uint64_t)1 << (err->pub.msg_code % 64);
  if (report->warnings_stored < PDFE_WARNINGS) {
    (*err->pub.format_message)(cinfo, report->warnings[report->warnings_stored]);
    report->warnings_stored++;
  }
}

static void on_output_message(j_common_ptr cinfo) { (void)cinfo; }

/* Предел сканов — как -maxscans у djpeg (cdjpeg.c, progress_monitor). */
static void on_progress(j_common_ptr cinfo) {
  pdfe_jpeg_progress *progress = (pdfe_jpeg_progress *)cinfo->progress;
  pdfe_jpeg_error *err = progress->err;
  int scan;
  if (!cinfo->is_decompressor) return;
  scan = ((j_decompress_ptr)cinfo)->input_scan_number;
  if (scan > 0 && (unsigned int)scan > progress->max_scans) {
    err->limit_hit = 1;
    err->report->msg_code = -1;
    snprintf(err->report->message, JMSG_LENGTH_MAX,
             "Scan number %d exceeds maximum scans (%u)", scan, progress->max_scans);
    longjmp(err->jump, 1);
  }
}

static void error_init(j_common_ptr cinfo_unused, pdfe_jpeg_error *err,
                       pdfe_jpeg_report *report) {
  (void)cinfo_unused;
  jpeg_std_error(&err->pub);
  err->pub.error_exit = on_error_exit;
  err->pub.emit_message = on_emit_message;
  err->pub.output_message = on_output_message;
  err->limit_hit = 0;
  err->report = report;
}

/* Вид итога по коду ошибки libjpeg (бриф, п. 10). */
static int32_t classify(const pdfe_jpeg_error *err) {
  if (err->limit_hit) return PDFE_JPEG_LIMIT;
  switch (err->pub.msg_code) {
  case JERR_OUT_OF_MEMORY:
  case JERR_NO_BACKING_STORE:
    return PDFE_JPEG_LIMIT;
  case JERR_IMAGE_TOO_BIG:
  case JERR_BAD_PRECISION:
  case JERR_NOT_COMPILED: /* JERR_ARITH_NOTIMPL есть только при JPEG_LIB_VERSION < 70 */
  /* Перевод цвета, которого libjpeg не умеет; в lossless — любой, кроме
     RGB → RGB (jdcolor.c:716). Ревью диффа, п. 3. */
  case JERR_CONVERSION_NOTIMPL:
  case JERR_SOF_UNSUPPORTED: /* SOF неизвестного процесса (jdmarker.c:1033) */
    return PDFE_JPEG_UNSUPPORTED;
  default:
    return PDFE_JPEG_MALFORMED;
  }
}

static void report_reset(pdfe_jpeg_report *report) { memset(report, 0, sizeof *report); }

static void usage(pdfe_jpeg_report *report, const char *message) {
  report->kind = PDFE_JPEG_USAGE;
  report->msg_code = 0;
  snprintf(report->message, JMSG_LENGTH_MAX, "%s", message);
}

static int32_t color_code(J_COLOR_SPACE space) {
  switch (space) {
  case JCS_GRAYSCALE: return PDFE_COLOR_GRAY;
  case JCS_YCbCr: return PDFE_COLOR_YCBCR;
  case JCS_RGB: return PDFE_COLOR_RGB;
  case JCS_CMYK: return PDFE_COLOR_CMYK;
  case JCS_YCCK: return PDFE_COLOR_YCCK;
  default: return PDFE_COLOR_UNKNOWN;
  }
}

/* Выходной цвет по цвету файла — как default_decompress_parms (jdapimin.c):
   серый → серый, YCbCr и RGB → RGB, CMYK и YCCK → CMYK, прочее — без
   преобразования. */
static J_COLOR_SPACE out_space(J_COLOR_SPACE space) {
  switch (space) {
  case JCS_GRAYSCALE: return JCS_GRAYSCALE;
  case JCS_YCbCr:
  case JCS_RGB: return JCS_RGB;
  case JCS_CMYK:
  case JCS_YCCK: return JCS_CMYK;
  default: return JCS_UNKNOWN;
  }
}

/* ---- разжатие ----------------------------------------------------------- */

typedef struct {
  struct jpeg_decompress_struct cinfo;
  pdfe_jpeg_error err;
  pdfe_jpeg_progress progress;
  int alive;
  int started;
} pdfe_jpeg_decoder;

pdfe_jpeg_decoder *pdfe_jpeg_decoder_new(void) {
  pdfe_jpeg_decoder *d = (pdfe_jpeg_decoder *)calloc(1, sizeof *d);
  return d;
}

void pdfe_jpeg_decoder_free(pdfe_jpeg_decoder *d) {
  if (d == NULL) return;
  if (d->alive) jpeg_destroy_decompress(&d->cinfo);
  free(d);
}

static int32_t decoder_failed(pdfe_jpeg_decoder *d, pdfe_jpeg_report *report) {
  report->kind = classify(&d->err);
  jpeg_destroy_decompress(&d->cinfo);
  d->alive = 0;
  return report->kind;
}

/* Заголовок, цвет и размеры выхода. color — PDFE_COLOR_*, −1 — догадка
   libjpeg. Явный цвет ставится после jpeg_read_header и до
   jpeg_calc_output_dimensions. */
int32_t pdfe_jpeg_decoder_header(pdfe_jpeg_decoder *d, const uint8_t *data,
                                 unsigned long len, long max_memory,
                                 unsigned int max_scans, int32_t color,
                                 pdfe_jpeg_header *header, pdfe_jpeg_report *report) {
  J_COLOR_SPACE space;
  int need;

  memset(header, 0, sizeof *header);
  if (d->alive) {
    usage(report, "decoder already used");
    return report->kind;
  }
  error_init(NULL, &d->err, report);
  d->cinfo.err = &d->err.pub;
  if (setjmp(d->err.jump)) {
    if (d->alive) return decoder_failed(d, report);
    report->kind = classify(&d->err);
    return report->kind;
  }
  jpeg_create_decompress(&d->cinfo);
  d->alive = 1;
  d->progress.pub.progress_monitor = on_progress;
  d->progress.err = &d->err;
  d->progress.max_scans = max_scans;
  d->cinfo.progress = &d->progress.pub;
  d->cinfo.mem->max_memory_to_use = max_memory;
  jpeg_mem_src(&d->cinfo, data, len);
  (void)jpeg_read_header(&d->cinfo, TRUE);

  header->width = d->cinfo.image_width;
  header->height = d->cinfo.image_height;
  header->components = d->cinfo.num_components;
  header->precision = d->cinfo.data_precision;
  header->color = color_code(d->cinfo.jpeg_color_space);
  header->jfif = d->cinfo.saw_JFIF_marker ? 1 : 0;
  header->adobe = d->cinfo.saw_Adobe_marker ? 1 : 0;
  header->adobe_transform = d->cinfo.Adobe_transform;
  header->progressive = d->cinfo.progressive_mode ? 1 : 0;
  header->arithmetic = d->cinfo.arith_code ? 1 : 0;
  header->lossless = d->cinfo.master->lossless ? 1 : 0;

  if (color >= 0) {
    switch (color) {
    case PDFE_COLOR_GRAY: space = JCS_GRAYSCALE; need = 1; break;
    case PDFE_COLOR_YCBCR: space = JCS_YCbCr; need = 3; break;
    case PDFE_COLOR_RGB: space = JCS_RGB; need = 3; break;
    case PDFE_COLOR_CMYK: space = JCS_CMYK; need = 4; break;
    case PDFE_COLOR_YCCK: space = JCS_YCCK; need = 4; break;
    default: space = JCS_UNKNOWN; need = 0; break;
    }
    if (need == 0 || need != d->cinfo.num_components) {
      jpeg_destroy_decompress(&d->cinfo);
      d->alive = 0;
      usage(report, "color does not match the number of components");
      return report->kind;
    }
    d->cinfo.jpeg_color_space = space;
  }
  d->cinfo.out_color_space = out_space(d->cinfo.jpeg_color_space);
  d->cinfo.dct_method = JDCT_ISLOW;
  d->cinfo.do_fancy_upsampling = TRUE;
  jpeg_calc_output_dimensions(&d->cinfo);

  header->out_width = d->cinfo.output_width;
  header->out_height = d->cinfo.output_height;
  header->out_components = d->cinfo.output_components;
  header->out_color = color_code(d->cinfo.out_color_space);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* jpeg_start_decompress: многосканный файл читается целиком в буфер
   коэффициентов под max_memory_to_use. */
int32_t pdfe_jpeg_decoder_start(pdfe_jpeg_decoder *d, pdfe_jpeg_report *report) {
  if (!d->alive || d->started) {
    usage(report, "decoder is not ready to start");
    return report->kind;
  }
  d->err.report = report;
  if (setjmp(d->err.jump)) return decoder_failed(d, report);
  (void)jpeg_start_decompress(&d->cinfo);
  d->started = 1;
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* Строки сверху вниз без выравнивания в out (ровно len байт), затем
   jpeg_finish_decompress. */
int32_t pdfe_jpeg_decoder_read(pdfe_jpeg_decoder *d, uint8_t *out, size_t len,
                               pdfe_jpeg_report *report) {
  size_t stride;
  JSAMPROW row;

  if (!d->alive || !d->started) {
    usage(report, "decoder is not started");
    return report->kind;
  }
  stride = (size_t)d->cinfo.output_width * (size_t)d->cinfo.output_components;
  if (len != stride * (size_t)d->cinfo.output_height) {
    usage(report, "output buffer size does not match the image");
    return report->kind;
  }
  d->err.report = report;
  if (setjmp(d->err.jump)) return decoder_failed(d, report);
  while (d->cinfo.output_scanline < d->cinfo.output_height) {
    row = out + (size_t)d->cinfo.output_scanline * stride;
    (void)jpeg_read_scanlines(&d->cinfo, &row, 1);
  }
  (void)jpeg_finish_decompress(&d->cinfo);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* ---- сжатие ------------------------------------------------------------- */

typedef struct {
  struct jpeg_compress_struct cinfo; /* первым: grow_output находит по нему всё */
  pdfe_jpeg_error err;
  unsigned char *buffer;
  unsigned long size;
  int dest_ready;   /* jpeg_mem_dest отработал: term_destination можно звать */
  size_t out_size;  /* размер буфера jpeg_mem_dest */
  size_t out_cap;   /* предел размера буфера */
  boolean (*grow)(j_compress_ptr); /* empty_output_buffer из jpeg_mem_dest */
} pdfe_jpeg_encoder;

/* Рост буфера выхода. jpeg_mem_dest удваивает буфер (jdatadst.c:142); если
   удвоенный превысит out_cap — отказ «предел» до выделения. */
static boolean grow_output(j_compress_ptr cinfo) {
  pdfe_jpeg_encoder *e = (pdfe_jpeg_encoder *)cinfo;
  if (e->out_size > e->out_cap / 2) {
    e->err.limit_hit = 1;
    e->err.report->msg_code = -1;
    snprintf(e->err.report->message, JMSG_LENGTH_MAX,
             "JPEG output exceeds %lu bytes", (unsigned long)e->out_cap);
    longjmp(e->err.jump, 1);
  }
  if (!(*e->grow)(cinfo)) return FALSE;
  /* Буфер был полон: новое свободное место — прирост размера. */
  e->out_size += cinfo->dest->free_in_buffer;
  return TRUE;
}

/* Параметры сжатия — общие у pdfe_jpeg_encode и потокового кодера (бриф S1-36, Р5):
   одни настройки — одни байты. */
static void encoder_params(j_compress_ptr cinfo, uint32_t width, uint32_t height,
                           J_COLOR_SPACE in_space, int components, int32_t quality, int h,
                           int v, int32_t ycc, uint32_t dpi) {
  int ci;
  cinfo->image_width = width;
  cinfo->image_height = height;
  cinfo->input_components = components;
  cinfo->in_color_space = in_space;
  jpeg_set_defaults(cinfo);
  if (ycc == 0 && in_space == JCS_RGB) jpeg_set_colorspace(cinfo, JCS_RGB);
  if (ycc == 1 && in_space == JCS_CMYK) jpeg_set_colorspace(cinfo, JCS_YCCK);
  if (ycc == 1 && in_space == JCS_RGB) jpeg_set_colorspace(cinfo, JCS_YCbCr);
  if (ycc == 0 && in_space == JCS_CMYK) jpeg_set_colorspace(cinfo, JCS_CMYK);
  jpeg_set_quality(cinfo, quality, TRUE);
  if (cinfo->jpeg_color_space == JCS_YCbCr || cinfo->jpeg_color_space == JCS_YCCK) {
    for (ci = 0; ci < cinfo->num_components; ci++) {
      int luma = ci == 0 || (ci == 3 && cinfo->jpeg_color_space == JCS_YCCK);
      cinfo->comp_info[ci].h_samp_factor = luma ? h : 1;
      cinfo->comp_info[ci].v_samp_factor = luma ? v : 1;
    }
  }
  if (dpi != 0) {
    cinfo->density_unit = 1;
    cinfo->X_density = (UINT16)dpi;
    cinfo->Y_density = (UINT16)dpi;
  }
}

/* Профиль ICC маркерами APP2 ICC_PROFILE (ICC.1:2022, прил. B.4; бриф S1-78, П1):
   после jpeg_start_compress, до первой строки — сразу за маркерами JFIF/Adobe. icc_len 0 —
   маркеров нет, байты прежние. Длину (не больше 255 кусков) проверяет Rust. */
static void write_icc(j_compress_ptr cinfo, const uint8_t *icc, size_t icc_len) {
  if (icc != NULL && icc_len > 0)
    jpeg_write_icc_profile(cinfo, (const JOCTET *)icc, (unsigned int)icc_len);
}

/* pixels: 0 — серый, 1 — RGB, 2 — CMYK. subsampling: 0 — 4:4:4, 1 — 4:2:2,
   2 — 4:2:0. ycc: −1 — по умолчанию, 0 — без YCC, 1 — YCbCr/YCCK. dpi: 0 —
   плотность по умолчанию (1:1 без единиц). Только для тестов (API фасада их
   не ставит): progressive — jpeg_simple_progression, как cjpeg -progressive;
   lossless — jpeg_enable_lossless(1, 0), как cjpeg -lossless 1; out_cap —
   предел размера выхода меньше PDFE_JPEG_OUT_CAP (0 — PDFE_JPEG_OUT_CAP).
   Буфер *out освобождает pdfe_jpeg_buffer_free. Проверки аргументов — в Rust. */
int32_t pdfe_jpeg_encode(const uint8_t *data, uint32_t width, uint32_t height,
                         int32_t pixels, int32_t quality, int32_t subsampling,
                         int32_t ycc, uint32_t dpi, int32_t progressive,
                         int32_t lossless, size_t out_cap, const uint8_t *icc,
                         size_t icc_len, uint8_t **out, size_t *out_len,
                         pdfe_jpeg_report *report) {
  pdfe_jpeg_encoder *e;
  J_COLOR_SPACE in_space;
  int components, h, v;
  size_t stride;
  JSAMPROW row;
  int32_t kind;

  *out = NULL;
  *out_len = 0;
  report_reset(report);
  switch (pixels) {
  case 0: in_space = JCS_GRAYSCALE; components = 1; break;
  case 1: in_space = JCS_RGB; components = 3; break;
  case 2: in_space = JCS_CMYK; components = 4; break;
  default: usage(report, "unknown pixel layout"); return report->kind;
  }
  switch (subsampling) {
  case 0: h = 1; v = 1; break;
  case 1: h = 2; v = 1; break;
  case 2: h = 2; v = 2; break;
  default: usage(report, "unknown subsampling"); return report->kind;
  }

  e = (pdfe_jpeg_encoder *)calloc(1, sizeof *e);
  if (e == NULL) {
    report->kind = PDFE_JPEG_LIMIT;
    snprintf(report->message, JMSG_LENGTH_MAX, "out of memory");
    return report->kind;
  }
  e->out_cap = PDFE_JPEG_OUT_CAP;
  if (out_cap != 0 && out_cap < e->out_cap) e->out_cap = out_cap;
  error_init(NULL, &e->err, report);
  e->cinfo.err = &e->err.pub;
  if (setjmp(e->err.jump)) {
    kind = classify(&e->err);
    /* Рост буфера освобождает прежний (empty_mem_output_buffer,
       jdatadst.c:150), а адрес нового попадает в e->buffer только через
       term_destination (term_mem_destination, jdatadst.c:195), которую путь
       ошибки сам не зовёт. Без этого вызова free ниже освобождал бы уже
       освобождённый блок (ревью диффа, п. 1: отказ malloc при росте до
       16 384 байт, шум 256×256 RGB q100 — процесс падал с кодом 133). */
    if (e->dest_ready) (*e->cinfo.dest->term_destination)(&e->cinfo);
    jpeg_destroy_compress(&e->cinfo);
    free(e->buffer);
    free(e);
    report->kind = kind;
    return kind;
  }
  jpeg_create_compress(&e->cinfo);
  jpeg_mem_dest(&e->cinfo, &e->buffer, &e->size);
  e->dest_ready = 1;
  e->out_size = e->cinfo.dest->free_in_buffer; /* пустой буфер: весь свободен */
  e->grow = e->cinfo.dest->empty_output_buffer;
  e->cinfo.dest->empty_output_buffer = grow_output;
  encoder_params(&e->cinfo, width, height, in_space, components, quality, h, v, ycc, dpi);
  if (progressive) jpeg_simple_progression(&e->cinfo);
  if (lossless) jpeg_enable_lossless(&e->cinfo, 1, 0);
  jpeg_start_compress(&e->cinfo, TRUE);
  write_icc(&e->cinfo, icc, icc_len);
  stride = (size_t)width * (size_t)components;
  while (e->cinfo.next_scanline < e->cinfo.image_height) {
    row = (JSAMPROW)(data + (size_t)e->cinfo.next_scanline * stride);
    (void)jpeg_write_scanlines(&e->cinfo, &row, 1);
  }
  jpeg_finish_compress(&e->cinfo);
  jpeg_destroy_compress(&e->cinfo);
  *out = e->buffer;
  *out_len = (size_t)e->size;
  free(e);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* ---- сжатие строками (бриф S1-36, Р5) ------------------------------------ */

/* Приёмник байтов: кусок на 64 КиБ, полный кусок и хвост при завершении — в
   накопитель pending, который Rust забирает после каждого вызова
   (pdfe_jpeg_stream_take, pdfe_jpeg_stream_clear). Байты потока от размера куска не
   зависят: libjpeg только пишет в приёмник. */
#define PDFE_JPEG_CHUNK 65536

typedef struct {
  struct jpeg_compress_struct cinfo; /* первым: обратные вызовы находят по нему всё */
  pdfe_jpeg_error err;
  struct jpeg_destination_mgr dest;
  JOCTET chunk[PDFE_JPEG_CHUNK];
  unsigned char *pending;
  size_t len;
  size_t cap;
  int created; /* jpeg_create_compress отработал */
  int dead;    /* была ошибка: состояние libjpeg не годно */
} pdfe_jpeg_stream;

/* Дописать n байт куска в накопитель; не хватило памяти — ошибка libjpeg. */
static void stream_append(pdfe_jpeg_stream *s, size_t n) {
  if (n > s->cap - s->len) {
    size_t want = s->cap ? s->cap : PDFE_JPEG_CHUNK;
    unsigned char *grown;
    while (want - s->len < n) {
      if (want > SIZE_MAX / 2) ERREXIT(&s->cinfo, JERR_OUT_OF_MEMORY);
      want *= 2;
    }
    grown = (unsigned char *)realloc(s->pending, want);
    if (grown == NULL) ERREXIT(&s->cinfo, JERR_OUT_OF_MEMORY);
    s->pending = grown;
    s->cap = want;
  }
  memcpy(s->pending + s->len, s->chunk, n);
  s->len += n;
}

static void stream_init_destination(j_compress_ptr cinfo) {
  pdfe_jpeg_stream *s = (pdfe_jpeg_stream *)cinfo;
  s->dest.next_output_byte = s->chunk;
  s->dest.free_in_buffer = PDFE_JPEG_CHUNK;
}

/* Кусок полон целиком (free_in_buffer не смотрится — так велит libjpeg.txt). */
static boolean stream_empty_output_buffer(j_compress_ptr cinfo) {
  pdfe_jpeg_stream *s = (pdfe_jpeg_stream *)cinfo;
  stream_append(s, PDFE_JPEG_CHUNK);
  s->dest.next_output_byte = s->chunk;
  s->dest.free_in_buffer = PDFE_JPEG_CHUNK;
  return TRUE;
}

static void stream_term_destination(j_compress_ptr cinfo) {
  pdfe_jpeg_stream *s = (pdfe_jpeg_stream *)cinfo;
  stream_append(s, PDFE_JPEG_CHUNK - s->dest.free_in_buffer);
  s->dest.next_output_byte = s->chunk;
  s->dest.free_in_buffer = PDFE_JPEG_CHUNK;
}

pdfe_jpeg_stream *pdfe_jpeg_stream_new(void) {
  return (pdfe_jpeg_stream *)calloc(1, sizeof(pdfe_jpeg_stream));
}

void pdfe_jpeg_stream_free(pdfe_jpeg_stream *s) {
  if (s == NULL) return;
  if (s->created) jpeg_destroy_compress(&s->cinfo);
  free(s->pending);
  free(s);
}

/* Ошибка libjpeg внутри вызова: вид — в report, кодер больше не годен. */
static int32_t stream_failed(pdfe_jpeg_stream *s, pdfe_jpeg_report *report) {
  s->dead = 1;
  report->kind = classify(&s->err);
  return report->kind;
}

/* Начало сжатия: те же параметры, что pdfe_jpeg_encode (без progressive и lossless),
   маркеры начала — в накопитель. */
int32_t pdfe_jpeg_stream_start(pdfe_jpeg_stream *s, uint32_t width, uint32_t height,
                               int32_t pixels, int32_t quality, int32_t subsampling,
                               int32_t ycc, uint32_t dpi, const uint8_t *icc,
                               size_t icc_len, pdfe_jpeg_report *report) {
  J_COLOR_SPACE in_space;
  int components, h, v;

  report_reset(report);
  if (s->created || s->dead) {
    usage(report, "stream already started");
    return report->kind;
  }
  switch (pixels) {
  case 0: in_space = JCS_GRAYSCALE; components = 1; break;
  case 1: in_space = JCS_RGB; components = 3; break;
  case 2: in_space = JCS_CMYK; components = 4; break;
  default: usage(report, "unknown pixel layout"); return report->kind;
  }
  switch (subsampling) {
  case 0: h = 1; v = 1; break;
  case 1: h = 2; v = 1; break;
  case 2: h = 2; v = 2; break;
  default: usage(report, "unknown subsampling"); return report->kind;
  }
  error_init(NULL, &s->err, report);
  s->cinfo.err = &s->err.pub;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  jpeg_create_compress(&s->cinfo);
  s->created = 1;
  s->dest.init_destination = stream_init_destination;
  s->dest.empty_output_buffer = stream_empty_output_buffer;
  s->dest.term_destination = stream_term_destination;
  s->cinfo.dest = &s->dest;
  encoder_params(&s->cinfo, width, height, in_space, components, quality, h, v, ycc, dpi);
  jpeg_start_compress(&s->cinfo, TRUE);
  write_icc(&s->cinfo, icc, icc_len);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* Начало сжатия с масштабом таблиц (бриф S1-56, Т7; как DCT gs pdfwrite, research/24
   §10.10.2): таблицы Annex K × scale/100 с force_baseline (jpeg_set_linear_quality,
   libjpeg.txt), выборка h×v у компонент 0 и 3 и 1×1 у прочих при любом пространстве,
   маркер Adobe без JFIF. Пространство по ycc — как у pdfe_jpeg_stream_start; плотности
   нет (её пишет только JFIF). */
int32_t pdfe_jpeg_stream_start_scaled(pdfe_jpeg_stream *s, uint32_t width, uint32_t height,
                                      int32_t pixels, int32_t scale, int32_t subsampling,
                                      int32_t ycc, pdfe_jpeg_report *report) {
  J_COLOR_SPACE in_space;
  int components, h, v, ci;

  report_reset(report);
  if (s->created || s->dead) {
    usage(report, "stream already started");
    return report->kind;
  }
  switch (pixels) {
  case 0: in_space = JCS_GRAYSCALE; components = 1; break;
  case 1: in_space = JCS_RGB; components = 3; break;
  case 2: in_space = JCS_CMYK; components = 4; break;
  default: usage(report, "unknown pixel layout"); return report->kind;
  }
  switch (subsampling) {
  case 0: h = 1; v = 1; break;
  case 1: h = 2; v = 1; break;
  case 2: h = 2; v = 2; break;
  default: usage(report, "unknown subsampling"); return report->kind;
  }
  error_init(NULL, &s->err, report);
  s->cinfo.err = &s->err.pub;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  jpeg_create_compress(&s->cinfo);
  s->created = 1;
  s->dest.init_destination = stream_init_destination;
  s->dest.empty_output_buffer = stream_empty_output_buffer;
  s->dest.term_destination = stream_term_destination;
  s->cinfo.dest = &s->dest;
  encoder_params(&s->cinfo, width, height, in_space, components, 75, 1, 1, ycc, 0);
  jpeg_set_linear_quality(&s->cinfo, scale, TRUE);
  for (ci = 0; ci < s->cinfo.num_components; ci++) {
    int full = ci == 0 || ci == 3;
    s->cinfo.comp_info[ci].h_samp_factor = full ? h : 1;
    s->cinfo.comp_info[ci].v_samp_factor = full ? v : 1;
  }
  s->cinfo.write_JFIF_header = FALSE;
  s->cinfo.write_Adobe_marker = TRUE;
  jpeg_start_compress(&s->cinfo, TRUE);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* rows строк по width × компоненты байт подряд; строк не больше оставшихся (проверено в
   Rust). */
int32_t pdfe_jpeg_stream_write(pdfe_jpeg_stream *s, const uint8_t *data, uint32_t rows,
                               pdfe_jpeg_report *report) {
  size_t stride;
  uint32_t i;
  JSAMPROW row;

  report_reset(report);
  if (!s->created || s->dead) {
    usage(report, "stream is not started");
    return report->kind;
  }
  s->err.report = report;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  stride = (size_t)s->cinfo.image_width * (size_t)s->cinfo.input_components;
  for (i = 0; i < rows && s->cinfo.next_scanline < s->cinfo.image_height; i++) {
    row = (JSAMPROW)(data + (size_t)i * stride);
    (void)jpeg_write_scanlines(&s->cinfo, &row, 1);
  }
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

int32_t pdfe_jpeg_stream_finish(pdfe_jpeg_stream *s, pdfe_jpeg_report *report) {
  report_reset(report);
  if (!s->created || s->dead) {
    usage(report, "stream is not started");
    return report->kind;
  }
  s->err.report = report;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  jpeg_finish_compress(&s->cinfo);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* Накопленные байты: указатель живёт до следующего вызова кодера. */
void pdfe_jpeg_stream_take(const pdfe_jpeg_stream *s, const uint8_t **out, size_t *len) {
  *out = s->pending;
  *len = s->len;
}

void pdfe_jpeg_stream_clear(pdfe_jpeg_stream *s) { s->len = 0; }

void pdfe_jpeg_buffer_free(uint8_t *buffer) { free(buffer); }

/* Код предупреждения «Premature end of JPEG file» этой сборки libjpeg-turbo. */
int32_t pdfe_jpeg_warning_eof(void) { return JWRN_JPEG_EOF; }
