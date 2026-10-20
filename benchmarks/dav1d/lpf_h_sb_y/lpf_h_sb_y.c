#include "../lpf.h"

static void loop_filter_h_sb128y_c(pixel *dst, const ptrdiff_t stride,
                                   const uint32_t *const vmask,
                                   const uint8_t (*l)[4], ptrdiff_t b4_stride,
                                   const Av1FilterLUT *lut, const int h
                                   HIGHBD_DECL_SUFFIX)
{
    const unsigned vm = vmask[0] | vmask[1] | vmask[2];
    for (unsigned y = 1; vm & ~(y - 1);
         y <<= 1, dst += 4 * PXSTRIDE(stride), l += b4_stride)
    {
        if (vm & y) {
            const int L = l[0][0] ? l[0][0] : l[-1][0];
            if (!L) continue;
            const int H = L >> 4;
            const int E = lut->e[L], I = lut->i[L];
            const int idx = (vmask[2] & y) ? 2 : !!(vmask[1] & y);
            loop_filter(dst, E, I, H, PXSTRIDE(stride), 1, 4 << idx
                        HIGHBD_TAIL_SUFFIX);
        }
    }
}

#define LPF_BLKS 32
#define LPF_W 16
#define LPF_H (LPF_BLKS * 4)

static pixel blocks[SETS][LPF_H * LPF_W];
static pixel filtered[SETS][LPF_H * LPF_W];
static uint32_t vmasks[SETS][4];
static uint8_t levels[SETS][LPF_BLKS * 2][4];
static Av1FilterLUT luts[SETS];

PROGRAM(lpf_h_sb_y) {
    begin();
    for (int s = 0; s < SETS; s++) {
        Av1FilterLUT *const lut = &luts[s];
        init_lut(lut);

        uint32_t *const vmask = vmasks[s];
        uint8_t (*const l)[4] = levels[s];
        for (int j = 0; j < LPF_BLKS; j++) {
            const int idx = draw() % 4;
            if (idx) vmask[idx - 1] |= 1U << j;
            l[j * 2][0] = draw() & 63;
            l[j * 2 + 1][0] = draw() & 63;
        }
        for (int i = 0; i < 4 * LPF_BLKS; i++) {
            const int x = i >> 2;
            const int L = l[2 * x + 1][0] ? l[2 * x + 1][0] : l[2 * x][0];
            init_lpf_border(blocks[s] + 8 + i * LPF_W, 1, lut->e[L], lut->i[L], 0xff);
        }
    }
    const loopfilter_sb_fn volatile fn = loop_filter_h_sb128y_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        memcpy(filtered[s], blocks[s], sizeof(blocks[s]));
        fn(filtered[s] + 8, LPF_W, vmasks[s], (const uint8_t (*)[4]) &levels[s][1][0], 2, &luts[s], LPF_BLKS);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < LPF_H * LPF_W; i++)
            fold(filtered[s][i]);
    return folded;
}
