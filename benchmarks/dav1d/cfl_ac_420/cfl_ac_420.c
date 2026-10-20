#include "../driver.h"

static NOINLINE void
cfl_ac_c(int16_t *ac, const pixel *ypx, const ptrdiff_t stride,
         const int w_pad, const int h_pad, const int width, const int height,
         const int ss_hor, const int ss_ver)
{
    int y, x;
    int16_t *const ac_orig = ac;

    assert(w_pad >= 0 && w_pad * 4 < width);
    assert(h_pad >= 0 && h_pad * 4 < height);

    for (y = 0; y < height - 4 * h_pad; y++) {
        for (x = 0; x < width - 4 * w_pad; x++) {
            int ac_sum = ypx[x << ss_hor];
            if (ss_hor) ac_sum += ypx[x * 2 + 1];
            if (ss_ver) {
                ac_sum += ypx[(x << ss_hor) + PXSTRIDE(stride)];
                if (ss_hor) ac_sum += ypx[x * 2 + 1 + PXSTRIDE(stride)];
            }
            ac[x] = ac_sum << (1 + !ss_ver + !ss_hor);
        }
        for (; x < width; x++)
            ac[x] = ac[x - 1];
        ac += width;
        ypx += PXSTRIDE(stride) << ss_ver;
    }
    for (; y < height; y++) {
        memcpy(ac, &ac[-width], width * sizeof(*ac));
        ac += width;
    }

    const int log2sz = ctz(width) + ctz(height);
    int sum = (1 << log2sz) >> 1;
    for (ac = ac_orig, y = 0; y < height; y++) {
        for (x = 0; x < width; x++)
            sum += ac[x];
        ac += width;
    }
    sum >>= log2sz;

    for (ac = ac_orig, y = 0; y < height; y++) {
        for (x = 0; x < width; x++)
            ac[x] -= sum;
        ac += width;
    }
}

static void cfl_ac_420_c(int16_t *const ac, const pixel *const ypx,
                         const ptrdiff_t stride, const int w_pad,
                         const int h_pad, const int cw, const int ch)
{
    cfl_ac_c(ac, ypx, stride, w_pad, h_pad, cw, ch, 1, 1);
}


#define W 16
#define H 16
#define LUMA_STRIDE 32

static pixel luma[SETS][(H * 2) * LUMA_STRIDE];
static int w_pads[SETS], h_pads[SETS];
static int16_t acs[SETS][W * H];

PROGRAM(cfl_ac_420) {
    begin();
    for (int s = 0; s < SETS; s++) {
        w_pads[s] = draw() % 4;
        h_pads[s] = draw() % 4;
        for (int i = 0; i < (H * 2) * LUMA_STRIDE; i++)
            luma[s][i] = draw() % 256;
    }
    void (*volatile const fn)(int16_t *, const pixel *, ptrdiff_t, int, int, int, int) = cfl_ac_420_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(acs[s], luma[s], LUMA_STRIDE, w_pads[s], h_pads[s], W, H);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++)
            fold(acs[s][i]);
    return folded;
}
