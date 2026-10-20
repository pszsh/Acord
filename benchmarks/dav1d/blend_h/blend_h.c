#include "../driver.h"
#include "../tables.h"

#define blend_px(a, b, m) (((a * (64 - m) + b * m) + 32) >> 6)
static void blend_h_c(pixel *dst, const ptrdiff_t dst_stride, const pixel *tmp,
                      const int w, int h)
{
    const uint8_t *mask = &dav1d_obmc_masks[h];
    h = (h * 3) >> 2;
    do {
        const int m = *mask++;
        for (int x = 0; x < w; x++) {
            dst[x] = blend_px(dst[x], tmp[x], m);
        }
        dst += PXSTRIDE(dst_stride);
        tmp += w;
    } while (--h);
}


#define W 16
#define H 16

static pixel tmp[SETS][W * H];
static pixel dst[SETS][W * H];

PROGRAM(blend_h) {
    begin();
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++) {
            tmp[s][i] = draw() % 256;
            dst[s][i] = draw() % 256;
        }
    void (*volatile const fn)(pixel *, ptrdiff_t, const pixel *, int, int) = blend_h_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(dst[s], W, tmp[s], W, H);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++)
            fold(dst[s][i]);
    return folded;
}
