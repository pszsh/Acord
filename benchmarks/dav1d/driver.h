#pragma once

#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef uint8_t pixel;
typedef int16_t coef;
#define PXSTRIDE(x) (x)
#define iclip_pixel iclip_u8
#define HIGHBD_DECL_SUFFIX
#define HIGHBD_CALL_SUFFIX
#define HIGHBD_TAIL_SUFFIX
#define bitdepth_from_max(x) 8
#define BITDEPTH_MAX 0xff
#define get_intermediate_bits(bitdepth_max) 4
#define PREP_BIAS 0
#define BITDEPTH 8
#define NOINLINE __attribute__((noinline))
#define pixel_copy memcpy
#define pixel_set memset

static inline int imax(const int a, const int b) {
    return a > b ? a : b;
}

static inline int imin(const int a, const int b) {
    return a < b ? a : b;
}

static inline unsigned umin(const unsigned a, const unsigned b) {
    return a < b ? a : b;
}

static inline int ctz(const unsigned int mask) {
    return __builtin_ctz(mask);
}

static inline int clz(const unsigned int mask) {
    return __builtin_clz(mask);
}

static inline int apply_sign(const int v, const int s) {
    return s < 0 ? -v : v;
}

static inline int ulog2(const unsigned v) {
    return 31 ^ clz(v);
}

static inline int iclip(const int v, const int min, const int max) {
    return v < min ? min : v > max ? max : v;
}

static inline int iclip_u8(const int v) {
    return iclip(v, 0, 255);
}

#define SETS 64

static int drawn = 42;

static int draw(void) {
    drawn = (drawn * 3877 + 29573) % 139968;
    return drawn;
}

static uint32_t folded = 0;

static void fold(const int v) {
    folded = (folded * 31u + (uint32_t)v) & 0x7fffffff;
}

static int calls_asked(const int argc, char *const *const argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: %s <calls>\n", argv[0]);
        exit(2);
    }
    return atoi(argv[1]);
}

static void begin(void) {
    drawn = 42;
    folded = 0;
}

#ifdef ACORD_LIBRARY
#define PROGRAM(name) uint32_t name##_run(const int calls)
#else
#define PROGRAM(name) \
    static uint32_t name##_run(int calls); \
    int main(int argc, char **argv) { \
        printf("%u\n", name##_run(calls_asked(argc, argv))); \
        return 0; \
    } \
    static uint32_t name##_run(const int calls)
#endif
