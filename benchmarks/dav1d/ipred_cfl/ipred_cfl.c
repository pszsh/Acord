#include "../ipred_dc.h"

static NOINLINE void
cfl_pred(pixel *dst, const ptrdiff_t stride,
         const int width, const int height, const int dc,
         const int16_t *ac, const int alpha HIGHBD_DECL_SUFFIX)
{
    for (int y = 0; y < height; y++) {
        for (int x = 0; x < width; x++) {
            const int diff = alpha * ac[x];
            dst[x] = iclip_pixel(dc + apply_sign((abs(diff) + 32) >> 6, diff));
        }
        ac += width;
        dst += PXSTRIDE(stride);
    }
}

static void ipred_cfl_c(pixel *dst, const ptrdiff_t stride,
                        const pixel *const topleft,
                        const int width, const int height,
                        const int16_t *ac, const int alpha
                        HIGHBD_DECL_SUFFIX)
{
    const unsigned dc = dc_gen(topleft, width, height);
    cfl_pred(dst, stride, width, height, dc, ac, alpha HIGHBD_TAIL_SUFFIX);
}


static int16_t acs[SETS][IPRED_W * IPRED_H];
static int alphas[SETS];

PROGRAM(ipred_cfl) {
    begin();
    for (int s = 0; s < SETS; s++) {
        const int magnitude = (draw() & 15) + 1;
        alphas[s] = magnitude * (1 - (draw() & 2));
        for (int i = -IPRED_H * 2; i <= IPRED_W * 2; i++)
            edges[s][128 + i] = draw() % 256;
        int luma_avg = IPRED_W * IPRED_H >> 1;
        for (int i = 0; i < IPRED_W * IPRED_H; i++)
            luma_avg += acs[s][i] = draw() & (0xff << 3);
        luma_avg /= IPRED_W * IPRED_H;
        for (int i = 0; i < IPRED_W * IPRED_H; i++)
            acs[s][i] -= luma_avg;
    }
    void (*volatile const fn)(pixel *, ptrdiff_t, const pixel *, int, int, const int16_t *, int) = ipred_cfl_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(predicted[s], IPRED_W, edges[s] + 128, IPRED_W, IPRED_H, acs[s], alphas[s]);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < IPRED_W * IPRED_H; i++)
            fold(predicted[s][i]);
    return folded;
}
