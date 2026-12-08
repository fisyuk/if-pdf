/*
 * The ifpdf-freetype shim over FreeType 2.15.0 (brief S1-18, R3, R4) —
 * the only thing Rust calls. There is no global mutable state: all
 * state is in the library structure, which FreeType reaches through
 * FT_Memory->user.
 *
 * Library: FT_New_Library with its own FT_Memory, modules from its own
 * ftmodule.h (FT_Add_Default_Modules), the TrueType debug hook before the first face,
 * then interpreter-version 35. FT_Set_Default_Properties is not called
 * (research/25 §2).
 *
 * Memory: a 16-byte header with the size precedes a block; the sum of live bytes and
 * a single allocation are within the budget, otherwise NULL and the call limit flag.
 * The counters of live bytes and of the peak are atomic.
 *
 * Bytecode: the debug hook replaces the interpreter (TT_New_Context takes
 * debug_hooks[FT_DEBUG_HOOK_TRUETYPE], ttinterp.c). The hook runs the program
 * through TT_RunIns one instruction at a time (instruction_trap), as ttdebug does. All
 * the preparation of a run in 2.15.0 is in TT_Run_Context before the interpreter call; in
 * TT_RunIns only the instruction counter is local; its limit
 * TT_CONFIG_OPTION_MAX_RUNNABLE_OPCODES the hook repeats itself, by a check before
 * the instruction, as TT_RunIns does. The hook counts runs and instructions per call and per
 * library; budget exhausted — the limit flag and the error Execution_Too_Long.
 *
 * Call result: if the limit flag (memory or opcodes) was raised even once — LIMIT, whatever
 * FreeType returned.
 */

#include <limits.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <ft2build.h>
#include FT_FREETYPE_H
#include FT_MODULE_H
#include FT_DRIVER_H
#include FT_OUTLINE_H
#include FT_TRUETYPE_TABLES_H
#include FT_FONT_FORMATS_H

#include "ttinterp.h"

/* Call results; the same numbers in src/ffi.rs. */
#define PDFE_FT_OK 0
#define PDFE_FT_MALFORMED 1
#define PDFE_FT_LOAD 2
#define PDFE_FT_LIMIT 3
#define PDFE_FT_USAGE 4

/* Outline segment kinds; the same numbers in src/ffi.rs. */
#define PDFE_FT_MOVE 0
#define PDFE_FT_LINE 1
#define PDFE_FT_CONIC 2
#define PDFE_FT_CUBIC 3

/* ---- atomic operations: compiler built-ins ---------------- */

#if defined(__GNUC__) || defined(__clang__)

static size_t atomic_load_size(volatile size_t *p) {
  return __atomic_load_n(p, __ATOMIC_SEQ_CST);
}
static int atomic_cas_size(volatile size_t *p, size_t expected, size_t desired) {
  return __atomic_compare_exchange_n(p, &expected, desired, 0, __ATOMIC_SEQ_CST,
                                     __ATOMIC_SEQ_CST);
}
static void atomic_sub_size(volatile size_t *p, size_t v) {
  (void)__atomic_fetch_sub(p, v, __ATOMIC_SEQ_CST);
}

#elif defined(_MSC_VER)

#include <intrin.h>

#if defined(_WIN64)
static size_t atomic_load_size(volatile size_t *p) {
  return (size_t)_InterlockedCompareExchange64((volatile __int64 *)p, 0, 0);
}
static int atomic_cas_size(volatile size_t *p, size_t expected, size_t desired) {
  return (size_t)_InterlockedCompareExchange64((volatile __int64 *)p,
                                               (__int64)desired,
                                               (__int64)expected) == expected;
}
static void atomic_sub_size(volatile size_t *p, size_t v) {
  (void)_InterlockedExchangeAdd64((volatile __int64 *)p, -(__int64)v);
}
#else
static size_t atomic_load_size(volatile size_t *p) {
  return (size_t)_InterlockedCompareExchange((volatile long *)p, 0, 0);
}
static int atomic_cas_size(volatile size_t *p, size_t expected, size_t desired) {
  return (size_t)_InterlockedCompareExchange((volatile long *)p, (long)desired,
                                             (long)expected) == expected;
}
static void atomic_sub_size(volatile size_t *p, size_t v) {
  (void)_InterlockedExchangeAdd((volatile long *)p, -(long)v);
}
#endif

#else
#error "ifpdf-freetype: GCC, Clang or MSVC atomic builtins are required"
#endif

/* ---- library state ---------------------------------------------- */

typedef struct {
  size_t budget;
  volatile size_t live;
  volatile size_t peak;
  int limit;                    /* memory budget refused in the current call */
  int opcode_limit;             /* opcode budget exhausted in the current call */
  int stepping;                 /* 1 — the hook runs instruction by instruction */
  uint64_t call_opcode_budget;  /* opcodes per call */
  uint64_t opcode_budget;       /* opcodes per library */
  uint64_t call_opcodes;
  uint64_t call_runs;
  uint64_t opcodes;
  uint64_t runs;
} pdfe_ft_state;

typedef struct {
  pdfe_ft_state st;
  struct FT_MemoryRec_ memory;
  FT_Library library;
} pdfe_ft_library;

typedef struct {
  FT_Face face;
  pdfe_ft_library *lib;
} pdfe_ft_face;

typedef struct {
  int32_t code;
  char text[128];
} pdfe_ft_error;

typedef struct {
  size_t live;
  size_t peak;
  uint64_t opcodes;
  uint64_t runs;
  uint64_t call_opcodes;
  uint64_t call_runs;
} pdfe_ft_stats;

typedef struct {
  int64_t num_glyphs;
  int64_t face_flags;
  int64_t bbox[4];
  int32_t units_per_em;
  int32_t num_charmaps;
  char format[32];
} pdfe_ft_info;

typedef struct {
  int64_t cbox[4];
  int64_t linear_hori_advance;
  int64_t linear_vert_advance;
  int64_t advance[2];
  int64_t metrics[8];
  int32_t format;
  int32_t n_points;
  int32_t n_contours;
} pdfe_ft_loaded;

typedef struct {
  int32_t kind;
  int64_t points[6];
} pdfe_ft_segment;

typedef struct {
  int32_t left;
  int32_t top;
  uint32_t width;
  uint32_t rows;
  int32_t pitch;
} pdfe_ft_bitmap;

/* ---- memory -------------------------------------------------------------- */

#define HEADER 16

typedef char header_fits_in_16_bytes[(sizeof(size_t) <= HEADER) ? 1 : -1];

static void note_peak(pdfe_ft_state *st, size_t live) {
  for (;;) {
    size_t peak = atomic_load_size(&st->peak);
    if (live <= peak || atomic_cas_size(&st->peak, peak, live)) return;
  }
}

static int reserve(pdfe_ft_state *st, size_t size) {
  for (;;) {
    size_t live = atomic_load_size(&st->live);
    if (size > st->budget || live > st->budget - size) {
      st->limit = 1;
      return 0;
    }
    if (atomic_cas_size(&st->live, live, live + size)) {
      note_peak(st, live + size);
      return 1;
    }
  }
}

static void *state_alloc(pdfe_ft_state *st, size_t size) {
  unsigned char *raw;

  if (size == 0) return NULL;
  if (size > SIZE_MAX - HEADER) {
    st->limit = 1;
    return NULL;
  }
  if (!reserve(st, size)) return NULL;
  raw = (unsigned char *)malloc(HEADER + size);
  if (raw == NULL) {
    atomic_sub_size(&st->live, size);
    st->limit = 1;
    return NULL;
  }
  memcpy(raw, &size, sizeof size);
  return raw + HEADER;
}

static size_t block_size(void *ptr) {
  size_t size;
  memcpy(&size, (unsigned char *)ptr - HEADER, sizeof size);
  return size;
}

static void *mem_alloc(FT_Memory memory, long size) {
  if (size <= 0) return NULL;
  return state_alloc((pdfe_ft_state *)memory->user, (size_t)size);
}

static void mem_free(FT_Memory memory, void *block) {
  pdfe_ft_state *st = (pdfe_ft_state *)memory->user;
  if (block == NULL) return;
  atomic_sub_size(&st->live, block_size(block));
  free((unsigned char *)block - HEADER);
}

static void *mem_realloc(FT_Memory memory, long cur_size, long new_size,
                         void *block) {
  void *fresh;
  size_t old;
  (void)cur_size;

  if (block == NULL) return mem_alloc(memory, new_size);
  if (new_size <= 0) return NULL;
  old = block_size(block);
  fresh = state_alloc((pdfe_ft_state *)memory->user, (size_t)new_size);
  if (fresh == NULL) return NULL;
  memcpy(fresh, block, old < (size_t)new_size ? old : (size_t)new_size);
  mem_free(memory, block);
  return fresh;
}

/* ---- bytecode hook --------------------------------------------------------- */

static FT_Error pdfe_ft_hook(void *arg) {
  TT_ExecContext exc = (TT_ExecContext)arg;
  pdfe_ft_state *st = (pdfe_ft_state *)exc->memory->user;
  unsigned long count = 0;
  FT_Error error;

  st->call_runs++;
  st->runs++;
  if (!st->stepping) return TT_RunIns(exc);

  exc->instruction_trap = TRUE;
  for (;;) {
    /* The TT_RunIns limit per run: the check comes before the instruction. */
    if (++count > TT_CONFIG_OPTION_MAX_RUNNABLE_OPCODES) {
      exc->error = FT_ERR(Execution_Too_Long);
      return exc->error;
    }
    if (st->call_opcodes >= st->call_opcode_budget ||
        st->opcodes >= st->opcode_budget) {
      st->opcode_limit = 1;
      exc->error = FT_ERR(Execution_Too_Long);
      return exc->error;
    }
    st->call_opcodes++;
    st->opcodes++;
    error = TT_RunIns(exc);
    if (error) return error;
    /* After the last instruction of the program TT_RunIns would return success. */
    if (exc->IP >= exc->codeSize) return FT_Err_Ok;
  }
}

/* ---- errors --------------------------------------------------------------- */

static const char *error_text(FT_Error code) {
  switch (code) {
#undef FTERRORS_H_
#undef FT_ERR_PREFIX
#define FT_ERR_PREFIX FT_Err_
#define FT_ERRORDEF(e, v, s) \
  case v:                    \
    return s;
#define FT_ERROR_START_LIST
#define FT_ERROR_END_LIST
#include FT_ERRORS_H
  default:
    return "unknown error";
  }
}

static void set_error(pdfe_ft_error *err, FT_Error code) {
  const char *text = error_text(code);
  size_t n = strlen(text);
  memset(err, 0, sizeof *err);
  err->code = (int32_t)code;
  if (n >= sizeof err->text) n = sizeof err->text - 1;
  memcpy(err->text, text, n);
}

static void begin(pdfe_ft_state *st) {
  st->limit = 0;
  st->opcode_limit = 0;
  st->call_opcodes = 0;
  st->call_runs = 0;
}

/* Call result: the limit flag is raised — LIMIT, otherwise kind on an error. */
static int finish(pdfe_ft_state *st, FT_Error error, int kind,
                  pdfe_ft_error *err) {
  if (st->limit || st->opcode_limit) {
    set_error(err, error ? error : FT_Err_Out_Of_Memory);
    return PDFE_FT_LIMIT;
  }
  if (error) {
    set_error(err, error);
    return kind;
  }
  return PDFE_FT_OK;
}

/* ---- library ------------------------------------------------------------ */

int pdfe_ft_library_new(size_t budget, uint64_t call_opcodes, uint64_t opcodes,
                        int stepping, pdfe_ft_library **out,
                        pdfe_ft_error *err) {
  pdfe_ft_library *lib;
  FT_Error error;
  FT_UInt version = TT_INTERPRETER_VERSION_35;
  int status;

  *out = NULL;
  memset(err, 0, sizeof *err);
  lib = (pdfe_ft_library *)calloc(1, sizeof *lib);
  if (lib == NULL) {
    set_error(err, FT_Err_Out_Of_Memory);
    return PDFE_FT_LIMIT;
  }
  lib->st.budget = budget;
  lib->st.call_opcode_budget = call_opcodes;
  lib->st.opcode_budget = opcodes;
  lib->st.stepping = stepping;
  lib->memory.user = &lib->st;
  lib->memory.alloc = mem_alloc;
  lib->memory.free = mem_free;
  lib->memory.realloc = mem_realloc;

  begin(&lib->st);
  error = FT_New_Library(&lib->memory, &lib->library);
  if (!error) {
    FT_Add_Default_Modules(lib->library);
    FT_Set_Debug_Hook(lib->library, FT_DEBUG_HOOK_TRUETYPE, pdfe_ft_hook);
    error = FT_Property_Set(lib->library, "truetype", "interpreter-version",
                            &version);
  }
  status = finish(&lib->st, error, PDFE_FT_USAGE, err);
  if (status != PDFE_FT_OK) {
    if (lib->library != NULL) FT_Done_Library(lib->library);
    free(lib);
    return status;
  }
  *out = lib;
  return PDFE_FT_OK;
}

void pdfe_ft_library_done(pdfe_ft_library *lib) {
  if (lib == NULL) return;
  FT_Done_Library(lib->library);
  free(lib);
}

void pdfe_ft_library_stats(const pdfe_ft_library *lib, pdfe_ft_stats *out) {
  out->live = atomic_load_size((volatile size_t *)&lib->st.live);
  out->peak = atomic_load_size((volatile size_t *)&lib->st.peak);
  out->opcodes = lib->st.opcodes;
  out->runs = lib->st.runs;
  out->call_opcodes = lib->st.call_opcodes;
  out->call_runs = lib->st.call_runs;
}

void pdfe_ft_library_version(const pdfe_ft_library *lib, int32_t out[3]) {
  FT_Int major = 0, minor = 0, patch = 0;
  FT_Library_Version(lib->library, &major, &minor, &patch);
  out[0] = major;
  out[1] = minor;
  out[2] = patch;
}

/* ---- face ----------------------------------------------------------------- */

int pdfe_ft_face_new(pdfe_ft_library *lib, const uint8_t *bytes, size_t len,
                     pdfe_ft_face **out, pdfe_ft_error *err) {
  pdfe_ft_face *face;
  FT_Error error;
  int status;

  *out = NULL;
  memset(err, 0, sizeof *err);
  if (len > (size_t)LONG_MAX) {
    set_error(err, FT_Err_Invalid_Argument);
    return PDFE_FT_USAGE;
  }
  face = (pdfe_ft_face *)calloc(1, sizeof *face);
  if (face == NULL) {
    set_error(err, FT_Err_Out_Of_Memory);
    return PDFE_FT_LIMIT;
  }
  face->lib = lib;
  begin(&lib->st);
  error = FT_New_Memory_Face(lib->library, (const FT_Byte *)bytes, (FT_Long)len,
                             0, &face->face);
  status = finish(&lib->st, error, PDFE_FT_MALFORMED, err);
  if (status != PDFE_FT_OK) {
    if (face->face != NULL) FT_Done_Face(face->face);
    free(face);
    return status;
  }
  *out = face;
  return PDFE_FT_OK;
}

void pdfe_ft_face_done(pdfe_ft_face *face) {
  if (face == NULL) return;
  FT_Done_Face(face->face);
  free(face);
}

void pdfe_ft_face_info(const pdfe_ft_face *face, pdfe_ft_info *out) {
  FT_Face f = face->face;
  const char *format = FT_Get_Font_Format(f);
  size_t n;

  memset(out, 0, sizeof *out);
  out->num_glyphs = f->num_glyphs;
  out->face_flags = f->face_flags;
  out->bbox[0] = f->bbox.xMin;
  out->bbox[1] = f->bbox.yMin;
  out->bbox[2] = f->bbox.xMax;
  out->bbox[3] = f->bbox.yMax;
  out->units_per_em = f->units_per_EM;
  out->num_charmaps = f->num_charmaps;
  if (format != NULL) {
    n = strlen(format);
    if (n >= sizeof out->format) n = sizeof out->format - 1;
    memcpy(out->format, format, n);
  }
}

void pdfe_ft_face_untrick(pdfe_ft_face *face) {
  face->face->face_flags &= ~(FT_Long)FT_FACE_FLAG_TRICKY;
}

int pdfe_ft_charmap(const pdfe_ft_face *face, int32_t index, int32_t out[3]) {
  FT_CharMap map;
  if (index < 0 || index >= face->face->num_charmaps) return PDFE_FT_USAGE;
  map = face->face->charmaps[index];
  out[0] = map->platform_id;
  out[1] = map->encoding_id;
  out[2] = (int32_t)map->encoding;
  return PDFE_FT_OK;
}

int32_t pdfe_ft_charmap_selected(const pdfe_ft_face *face) {
  FT_Int i;
  for (i = 0; i < face->face->num_charmaps; i++)
    if (face->face->charmaps[i] == face->face->charmap) return i;
  return -1;
}

int pdfe_ft_select_charmap(pdfe_ft_face *face, int32_t index,
                           pdfe_ft_error *err) {
  FT_Error error;
  memset(err, 0, sizeof *err);
  if (index < 0 || index >= face->face->num_charmaps) {
    set_error(err, FT_Err_Invalid_CharMap_Handle);
    return PDFE_FT_USAGE;
  }
  begin(&face->lib->st);
  error = FT_Set_Charmap(face->face, face->face->charmaps[index]);
  return finish(&face->lib->st, error, PDFE_FT_USAGE, err);
}

/* Lookups on a face are also under begin/finish: FreeType loads tables lazily (the names
 * `post` of TrueType — at the first FT_Get_Name_Index or FT_Get_Glyph_Name), and
 * a memory budget refusal gives LIMIT, not 'no glyph' (diff review S1-18, item 8). */
int pdfe_ft_char_index(pdfe_ft_face *face, uint32_t code, uint32_t *out,
                       pdfe_ft_error *err) {
  memset(err, 0, sizeof *err);
  begin(&face->lib->st);
  *out = FT_Get_Char_Index(face->face, code);
  return finish(&face->lib->st, 0, PDFE_FT_USAGE, err);
}

int pdfe_ft_name_index(pdfe_ft_face *face, const char *name, uint32_t *out,
                       pdfe_ft_error *err) {
  memset(err, 0, sizeof *err);
  begin(&face->lib->st);
  *out = FT_Get_Name_Index(face->face, name);
  return finish(&face->lib->st, 0, PDFE_FT_USAGE, err);
}

/* Glyph name in buf (with a terminating zero); *found = 0 — no name. */
int pdfe_ft_glyph_name(pdfe_ft_face *face, uint32_t gid, char *buf,
                       uint32_t len, int *found, pdfe_ft_error *err) {
  FT_Error error;
  int status;
  memset(err, 0, sizeof *err);
  *found = 0;
  if (len == 0 || !FT_HAS_GLYPH_NAMES(face->face)) return PDFE_FT_OK;
  buf[0] = '\0';
  begin(&face->lib->st);
  error = FT_Get_Glyph_Name(face->face, gid, buf, len);
  status = finish(&face->lib->st, 0, PDFE_FT_USAGE, err);
  if (status != PDFE_FT_OK) return status;
  *found = error == 0 && buf[0] != '\0';
  return PDFE_FT_OK;
}

/* Length of the sfnt table by tag; *out = -1 — no such table. */
int pdfe_ft_sfnt_table(pdfe_ft_face *face, uint32_t tag, int64_t *out,
                       pdfe_ft_error *err) {
  FT_ULong length = 0;
  FT_Error error;
  int status;
  memset(err, 0, sizeof *err);
  begin(&face->lib->st);
  error = FT_Load_Sfnt_Table(face->face, tag, 0, NULL, &length);
  status = finish(&face->lib->st, 0, PDFE_FT_USAGE, err);
  *out = error != 0 ? -1 : (int64_t)length;
  return status;
}

int pdfe_ft_set_size(pdfe_ft_face *face, int64_t width, int64_t height,
                     uint32_t xres, uint32_t yres, pdfe_ft_error *err) {
  FT_Error error;
  memset(err, 0, sizeof *err);
  begin(&face->lib->st);
  error = FT_Set_Char_Size(face->face, (FT_F26Dot6)width, (FT_F26Dot6)height,
                           xres, yres);
  return finish(&face->lib->st, error, PDFE_FT_LOAD, err);
}

void pdfe_ft_set_transform(pdfe_ft_face *face, const int64_t m[4]) {
  FT_Matrix matrix;
  matrix.xx = (FT_Fixed)m[0];
  matrix.xy = (FT_Fixed)m[1];
  matrix.yx = (FT_Fixed)m[2];
  matrix.yy = (FT_Fixed)m[3];
  FT_Set_Transform(face->face, &matrix, NULL);
}

int pdfe_ft_load(pdfe_ft_face *face, uint32_t gid, int32_t flags,
                 pdfe_ft_loaded *out, pdfe_ft_error *err) {
  FT_Error error;
  FT_GlyphSlot slot = face->face->glyph;
  FT_BBox cbox;
  int status;

  memset(out, 0, sizeof *out);
  memset(err, 0, sizeof *err);
  begin(&face->lib->st);
  error = FT_Load_Glyph(face->face, gid, (FT_Int32)flags);
  status = finish(&face->lib->st, error, PDFE_FT_LOAD, err);
  if (status != PDFE_FT_OK) return status;

  out->format = (int32_t)slot->format;
  out->linear_hori_advance = slot->linearHoriAdvance;
  out->linear_vert_advance = slot->linearVertAdvance;
  out->advance[0] = slot->advance.x;
  out->advance[1] = slot->advance.y;
  out->metrics[0] = slot->metrics.width;
  out->metrics[1] = slot->metrics.height;
  out->metrics[2] = slot->metrics.horiBearingX;
  out->metrics[3] = slot->metrics.horiBearingY;
  out->metrics[4] = slot->metrics.horiAdvance;
  out->metrics[5] = slot->metrics.vertBearingX;
  out->metrics[6] = slot->metrics.vertBearingY;
  out->metrics[7] = slot->metrics.vertAdvance;
  if (slot->format == FT_GLYPH_FORMAT_OUTLINE) {
    FT_Outline_Get_CBox(&slot->outline, &cbox);
    out->cbox[0] = cbox.xMin;
    out->cbox[1] = cbox.yMin;
    out->cbox[2] = cbox.xMax;
    out->cbox[3] = cbox.yMax;
    out->n_points = slot->outline.n_points;
    out->n_contours = slot->outline.n_contours;
  }
  return PDFE_FT_OK;
}

/* ---- outline ------------------------------------------------------------------ */

typedef struct {
  pdfe_ft_segment *buf;
  size_t cap;
  size_t len;
} segment_sink;

static int push(segment_sink *sink, int kind, const FT_Vector *a,
                const FT_Vector *b, const FT_Vector *c) {
  pdfe_ft_segment *s;
  if (sink->len >= sink->cap) return 1;
  s = &sink->buf[sink->len++];
  memset(s, 0, sizeof *s);
  s->kind = kind;
  if (a != NULL) {
    s->points[0] = a->x;
    s->points[1] = a->y;
  }
  if (b != NULL) {
    s->points[2] = b->x;
    s->points[3] = b->y;
  }
  if (c != NULL) {
    s->points[4] = c->x;
    s->points[5] = c->y;
  }
  return 0;
}

static int on_move(const FT_Vector *to, void *user) {
  return push((segment_sink *)user, PDFE_FT_MOVE, to, NULL, NULL);
}
static int on_line(const FT_Vector *to, void *user) {
  return push((segment_sink *)user, PDFE_FT_LINE, to, NULL, NULL);
}
static int on_conic(const FT_Vector *control, const FT_Vector *to, void *user) {
  return push((segment_sink *)user, PDFE_FT_CONIC, control, to, NULL);
}
static int on_cubic(const FT_Vector *c1, const FT_Vector *c2,
                    const FT_Vector *to, void *user) {
  return push((segment_sink *)user, PDFE_FT_CUBIC, c1, c2, to);
}

/* The outline segments of the slot in buf; *len is the count. A buf overflow — USAGE. */
int pdfe_ft_outline(pdfe_ft_face *face, pdfe_ft_segment *buf, size_t cap,
                    size_t *len, pdfe_ft_error *err) {
  FT_Outline_Funcs funcs;
  segment_sink sink;
  FT_Error error;
  FT_GlyphSlot slot = face->face->glyph;

  memset(err, 0, sizeof *err);
  *len = 0;
  if (slot->format != FT_GLYPH_FORMAT_OUTLINE) {
    set_error(err, FT_Err_Invalid_Glyph_Format);
    return PDFE_FT_USAGE;
  }
  funcs.move_to = on_move;
  funcs.line_to = on_line;
  funcs.conic_to = on_conic;
  funcs.cubic_to = on_cubic;
  funcs.shift = 0;
  funcs.delta = 0;
  sink.buf = buf;
  sink.cap = cap;
  sink.len = 0;
  begin(&face->lib->st);
  error = FT_Outline_Decompose(&slot->outline, &funcs, &sink);
  if (error == 1 && sink.len >= sink.cap) {
    set_error(err, FT_Err_Array_Too_Large);
    return PDFE_FT_USAGE;
  }
  *len = sink.len;
  return finish(&face->lib->st, error, PDFE_FT_LOAD, err);
}

/* ---- bitmap -------------------------------------------------------------------- */

/* FT_Render_Glyph(MONO) with x_ppem = y_ppem = ppem substituted for the duration of the call
   (research/25 §6.3). */
int pdfe_ft_render_mono(pdfe_ft_face *face, uint16_t ppem, pdfe_ft_bitmap *out,
                        pdfe_ft_error *err) {
  FT_Face f = face->face;
  FT_GlyphSlot slot = f->glyph;
  FT_UShort x_ppem, y_ppem;
  FT_Error error;
  int status;

  memset(out, 0, sizeof *out);
  memset(err, 0, sizeof *err);
  if (slot->format != FT_GLYPH_FORMAT_OUTLINE || f->size == NULL) {
    set_error(err, FT_Err_Invalid_Glyph_Format);
    return PDFE_FT_USAGE;
  }
  begin(&face->lib->st);
  x_ppem = f->size->metrics.x_ppem;
  y_ppem = f->size->metrics.y_ppem;
  f->size->metrics.x_ppem = ppem;
  f->size->metrics.y_ppem = ppem;
  error = FT_Render_Glyph(slot, FT_RENDER_MODE_MONO);
  f->size->metrics.x_ppem = x_ppem;
  f->size->metrics.y_ppem = y_ppem;
  status = finish(&face->lib->st, error, PDFE_FT_LOAD, err);
  if (status != PDFE_FT_OK) return status;
  out->left = slot->bitmap_left;
  out->top = slot->bitmap_top;
  out->width = slot->bitmap.width;
  out->rows = slot->bitmap.rows;
  out->pitch = slot->bitmap.pitch;
  return PDFE_FT_OK;
}

/* Copy of the slot bitmap by rows from top to bottom, |pitch| bytes per row. */
int pdfe_ft_bitmap_copy(const pdfe_ft_face *face, uint8_t *buf, size_t len) {
  FT_GlyphSlot slot = face->face->glyph;
  const FT_Bitmap *bm = &slot->bitmap;
  size_t row_bytes = (size_t)(bm->pitch < 0 ? -bm->pitch : bm->pitch);
  unsigned int row;

  if (slot->format != FT_GLYPH_FORMAT_BITMAP) return PDFE_FT_USAGE;
  if (len != row_bytes * bm->rows) return PDFE_FT_USAGE;
  if (len == 0) return PDFE_FT_OK;
  for (row = 0; row < bm->rows; row++) {
    const unsigned char *src = bm->pitch >= 0
                                   ? bm->buffer + (size_t)row * row_bytes
                                   : bm->buffer + (size_t)(bm->rows - 1 - row) * row_bytes;
    memcpy(buf + (size_t)row * row_bytes, src, row_bytes);
  }
  return PDFE_FT_OK;
}

/* ---- FreeType arithmetic ---------------------------------------------------- */

void pdfe_ft_matrix_multiply(const int64_t a[4], int64_t b[4]) {
  FT_Matrix ma, mb;
  ma.xx = (FT_Fixed)a[0];
  ma.xy = (FT_Fixed)a[1];
  ma.yx = (FT_Fixed)a[2];
  ma.yy = (FT_Fixed)a[3];
  mb.xx = (FT_Fixed)b[0];
  mb.xy = (FT_Fixed)b[1];
  mb.yx = (FT_Fixed)b[2];
  mb.yy = (FT_Fixed)b[3];
  FT_Matrix_Multiply(&ma, &mb);
  b[0] = mb.xx;
  b[1] = mb.xy;
  b[2] = mb.yx;
  b[3] = mb.yy;
}

int64_t pdfe_ft_mul_fix(int64_t a, int64_t b) {
  return FT_MulFix((FT_Long)a, (FT_Long)b);
}

int32_t pdfe_ft_long_bits(void) { return (int32_t)(sizeof(FT_Long) * CHAR_BIT); }

/* ---- structure layouts for the Homebrew side in tests ---------------------- */

#define PDFE_FT_LAYOUT 24

void pdfe_ft_layout(uint64_t out[PDFE_FT_LAYOUT]) {
  out[0] = sizeof(FT_FaceRec);
  out[1] = offsetof(FT_FaceRec, num_glyphs);
  out[2] = offsetof(FT_FaceRec, face_flags);
  out[3] = offsetof(FT_FaceRec, num_charmaps);
  out[4] = offsetof(FT_FaceRec, charmaps);
  out[5] = offsetof(FT_FaceRec, bbox);
  out[6] = offsetof(FT_FaceRec, units_per_EM);
  out[7] = offsetof(FT_FaceRec, glyph);
  out[8] = offsetof(FT_FaceRec, size);
  out[9] = offsetof(FT_FaceRec, charmap);
  out[10] = sizeof(FT_GlyphSlotRec);
  out[11] = offsetof(FT_GlyphSlotRec, metrics);
  out[12] = offsetof(FT_GlyphSlotRec, linearHoriAdvance);
  out[13] = offsetof(FT_GlyphSlotRec, linearVertAdvance);
  out[14] = offsetof(FT_GlyphSlotRec, advance);
  out[15] = offsetof(FT_GlyphSlotRec, format);
  out[16] = offsetof(FT_GlyphSlotRec, bitmap);
  out[17] = offsetof(FT_GlyphSlotRec, bitmap_left);
  out[18] = offsetof(FT_GlyphSlotRec, bitmap_top);
  out[19] = offsetof(FT_GlyphSlotRec, outline);
  out[20] = offsetof(FT_SizeRec, metrics);
  out[21] = sizeof(FT_Bitmap);
  out[22] = sizeof(FT_Outline);
  out[23] = sizeof(FT_CharMapRec);
}
