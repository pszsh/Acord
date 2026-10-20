#include "../lpf.h"

static void loop_filter_v_sb128uv_c(pixel *dst, const ptrdiff_t stride,
                                    const uint32_t *const vmask,
                                    const uint8_t (*l)[4], ptrdiff_t b4_stride,
                                    const Av1FilterLUT *lut, const int w
                                    HIGHBD_DECL_SUFFIX)
{
    const unsigned vm = vmask[0] | vmask[1];
    for (unsigned x = 1; vm & ~(x - 1); x <<= 1, dst += 4, l++) {
        if (vm & x) {
            const int L = l[0][0] ? l[0][0] : l[-b4_stride][0];
            if (!L) continue;
            const int H = L >> 4;
            const int E = lut->e[L], I = lut->i[L];
            const int idx = !!(vmask[1] & x);
            loop_filter(dst, E, I, H, 1, PXSTRIDE(stride), 4 + 2 * idx
                        HIGHBD_TAIL_SUFFIX);
        }
    }
}

#define LPF_BLKS 16
#define LPF_W (LPF_BLKS * 4)
#define LPF_H 16

static pixel blocks[SETS][LPF_H * LPF_W];
static pixel filtered[SETS][LPF_H * LPF_W];
static uint32_t vmasks[SETS][4];
static uint8_t levels[SETS][64][4];
static Av1FilterLUT luts[SETS];

PROGRAM(lpf_v_sb_uv) {
    begin();
    for (int s = 0; s < SETS; s++) {
        Av1FilterLUT *const lut = &luts[s];
        init_lut(lut);

        uint32_t *const vmask = vmasks[s];
        uint8_t (*const l)[4] = levels[s];
        for (int j = 0; j < LPF_BLKS; j++) {
            const int idx = draw() % 3;
            if (idx) vmask[idx - 1] |= 1U << j;
            l[j][0] = draw() & 63;
            l[j + 32][0] = draw() & 63;
        }
        for (int i = 0; i < 4 * LPF_BLKS; i++) {
            const int x = i >> 2;
            const int L = l[32 + x][0] ? l[32 + x][0] : l[x][0];
            init_lpf_border(blocks[s] + 8 * LPF_W + i, LPF_W, lut->e[L], lut->i[L], 0xff);
        }
    }
    const loopfilter_sb_fn volatile fn = loop_filter_v_sb128uv_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        memcpy(filtered[s], blocks[s], sizeof(blocks[s]));
        fn(filtered[s] + 8 * LPF_W, LPF_W, vmasks[s], (const uint8_t (*)[4]) &levels[s][32][0], 32, &luts[s], LPF_BLKS);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < LPF_H * LPF_W; i++)
            fold(filtered[s][i]);
    return folded;
}
