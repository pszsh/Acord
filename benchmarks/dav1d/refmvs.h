#pragma once

#include "driver.h"
#include "tables.h"

#define PACKED(...) __VA_ARGS__ __attribute__((__packed__))

#define INVALID_MV 0x80008000
#define INVALID_REF2CUR (-32)
#define N_BS_SIZES 22

typedef union mv {
    struct {
        int16_t y, x;
    };
    uint32_t n;
} mv;

PACKED(typedef struct refmvs_temporal_block {
    mv mv;
    uint8_t ref;
}) refmvs_temporal_block;

PACKED(typedef union refmvs_refpair {
    int8_t ref[2];
    uint16_t pair;
}) ALIGN(refmvs_refpair, 2);

typedef union refmvs_mvpair {
    mv mv[2];
    uint64_t n;
} refmvs_mvpair;

PACKED(typedef struct refmvs_block {
    refmvs_mvpair mv;
    refmvs_refpair ref;
    uint8_t bs, mf;
}) ALIGN(refmvs_block, 4);

static inline int gen_mv(const int total_bits, int spel_bits) {
    int bits = draw() & ((1 << spel_bits) - 1);
    do {
        bits |= (draw() & 1) << spel_bits;
    } while (draw() & 1 && ++spel_bits < total_bits);
    return draw() & 1 ? -bits : bits;
}

static void fold_temporal(const refmvs_temporal_block *const rb) {
    fold(rb->mv.y);
    fold(rb->mv.x);
    fold(rb->ref);
}
