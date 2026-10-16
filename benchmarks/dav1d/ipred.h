#pragma once

#include "driver.h"

#if BITDEPTH == 8
#define MULTIPLIER_1x2 0x5556
#define MULTIPLIER_1x4 0x3334
#define BASE_SHIFT 16
#else
#define MULTIPLIER_1x2 0xAAAB
#define MULTIPLIER_1x4 0x6667
#define BASE_SHIFT 17
#endif

#define IPRED_W 8
#define IPRED_H 8

typedef void (*ipred_fn)(pixel *, ptrdiff_t, const pixel *, int, int, int, int, int);

static pixel edges[SETS][257];
static int angles[SETS];
static pixel predicted[SETS][IPRED_W * IPRED_H];

static uint32_t ipred_run(const ipred_fn kernel, int (*const angle)(void), const int calls) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = -IPRED_H * 2; i <= IPRED_W * 2; i++)
            edges[s][128 + i] = draw() % 256;
        angles[s] = angle();
    }
    const ipred_fn volatile fn = kernel;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(predicted[s], IPRED_W, edges[s] + 128, IPRED_W, IPRED_H, angles[s], IPRED_W, IPRED_H);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < IPRED_W * IPRED_H; i++)
            fold(predicted[s][i]);
    return folded;
}

static int no_angle(void) {
    return 0;
}
