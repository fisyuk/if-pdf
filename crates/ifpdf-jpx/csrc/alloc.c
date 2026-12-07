/*
 * Счётный распределитель OpenJPEG вместо opj_malloc.c (бриф S1-17, Р13).
 *
 * Девять функций opj_malloc.h. Каждый блок — malloc(size + 48): перед
 * указателем пользователя лежат исходный указатель malloc и размер. Обычный
 * блок выровнен на 16, «aligned» — на 16, «aligned_32» — на 32; освобождение
 * у всех одно, поэтому смешение opj_free и opj_aligned_free безопасно.
 *
 * Счётчик и бюджет — поток-локальные: при MUTEX_stub OpenJPEG работает в
 * вызывающем потоке. Превышение бюджета — NULL (OpenJPEG отдаёт ошибку) и
 * флаг для фасада: тот различает «нет памяти по бюджету» и прочие ошибки.
 */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* Как opj_malloc.c: в этом файле malloc и free нужны самому распределителю. */
#define OPJ_SKIP_POISON
#include "opj_malloc.h"

#if defined(_MSC_VER)
#define PDFE_TLS __declspec(thread)
#else
#define PDFE_TLS __thread
#endif

#define PDFE_HEADER 16u
#define PDFE_SLACK 48u

static PDFE_TLS uint64_t pdfe_used;
static PDFE_TLS uint64_t pdfe_peak;
static PDFE_TLS uint64_t pdfe_budget;
static PDFE_TLS int pdfe_over;

void pdfe_jpx_alloc_begin(uint64_t budget)
{
    pdfe_used = 0;
    pdfe_peak = 0;
    pdfe_budget = budget;
    pdfe_over = 0;
}

uint64_t pdfe_jpx_alloc_used(void)
{
    return pdfe_used;
}

uint64_t pdfe_jpx_alloc_peak(void)
{
    return pdfe_peak;
}

int pdfe_jpx_alloc_over(void)
{
    return pdfe_over;
}

static void *pdfe_alloc(size_t size, size_t align, int zero)
{
    uint64_t need;
    unsigned char *raw;
    uintptr_t user;
    if (size > SIZE_MAX - PDFE_SLACK) {
        pdfe_over = 1;
        return NULL;
    }
    need = (uint64_t)size;
    if (need > pdfe_budget || pdfe_used > pdfe_budget - need) {
        pdfe_over = 1;
        return NULL;
    }
    raw = (unsigned char *)(zero ? calloc(1, size + PDFE_SLACK) : malloc(size + PDFE_SLACK));
    if (raw == NULL) {
        return NULL;
    }
    user = ((uintptr_t)raw + PDFE_HEADER + (align - 1)) & ~(uintptr_t)(align - 1);
    ((void **)user)[-2] = raw;
    ((size_t *)user)[-1] = size;
    pdfe_used += need;
    if (pdfe_used > pdfe_peak) {
        pdfe_peak = pdfe_used;
    }
    return (void *)user;
}

static size_t pdfe_size(void *ptr)
{
    return ((size_t *)ptr)[-1];
}

static void pdfe_release(void *ptr)
{
    if (ptr == NULL) {
        return;
    }
    /* Блок другого сеанса этого потока: счётчик не уходит ниже нуля. */
    pdfe_used -= pdfe_used < (uint64_t)pdfe_size(ptr) ? pdfe_used : (uint64_t)pdfe_size(ptr);
    free(((void **)ptr)[-2]);
}

static void *pdfe_realloc(void *ptr, size_t size, size_t align)
{
    void *next;
    size_t old;
    if (ptr == NULL) {
        return size == 0 ? NULL : pdfe_alloc(size, align, 0);
    }
    if (size == 0) {
        /* Как opj_malloc.c: блок не освобождается. */
        return NULL;
    }
    old = pdfe_size(ptr);
    next = pdfe_alloc(size, align, 0);
    if (next == NULL) {
        return NULL;
    }
    memcpy(next, ptr, old < size ? old : size);
    pdfe_release(ptr);
    return next;
}

void *opj_malloc(size_t size)
{
    if (size == 0) {
        return NULL;
    }
    return pdfe_alloc(size, 16, 0);
}

void *opj_calloc(size_t num, size_t size)
{
    if (num == 0 || size == 0) {
        return NULL;
    }
    if (num > SIZE_MAX / size) {
        pdfe_over = 1;
        return NULL;
    }
    return pdfe_alloc(num * size, 16, 1);
}

void *opj_aligned_malloc(size_t size)
{
    if (size == 0) {
        return NULL;
    }
    return pdfe_alloc(size, 16, 0);
}

void *opj_aligned_realloc(void *ptr, size_t size)
{
    return pdfe_realloc(ptr, size, 16);
}

void *opj_aligned_32_malloc(size_t size)
{
    if (size == 0) {
        return NULL;
    }
    return pdfe_alloc(size, 32, 0);
}

void *opj_aligned_32_realloc(void *ptr, size_t size)
{
    return pdfe_realloc(ptr, size, 32);
}

void opj_aligned_free(void *ptr)
{
    pdfe_release(ptr);
}

void *opj_realloc(void *ptr, size_t size)
{
    return pdfe_realloc(ptr, size, 16);
}

void opj_free(void *ptr)
{
    pdfe_release(ptr);
}
