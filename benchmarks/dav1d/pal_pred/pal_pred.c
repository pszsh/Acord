#include "../driver.h"

static void pal_pred_c(pixel *dst, const ptrdiff_t stride,
                       const pixel *const pal, const uint8_t *idx,
                       const int w, const int h)
{
    for (int y = 0; y < h; y++) {
        for (int x = 0; x < w; x += 2) {
            const int i = *idx++;
            assert(!(i & 0x88));
            dst[x + 0] = pal[i & 7];
            dst[x + 1] = pal[i >> 4];
        }
        dst += PXSTRIDE(stride);
    }
}


#define W 16
#define H 16

static pixel pals[SETS][8];
static uint8_t idxs[SETS][W * H / 2];
static pixel dst[SETS][W * H];

PROGRAM(pal_pred) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < 8; i++)
            pals[s][i] = draw() % 256;
        for (int i = 0; i < W * H / 2; i++)
            idxs[s][i] = draw() & 0x77;
    }
    void (*volatile const fn)(pixel *, ptrdiff_t, const pixel *, const uint8_t *, int, int) = pal_pred_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(dst[s], W, pals[s], idxs[s], W, H);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++)
            fold(dst[s][i]);
    return folded;
}
