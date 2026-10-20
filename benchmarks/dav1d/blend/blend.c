#include "../driver.h"

#define blend_px(a, b, m) (((a * (64 - m) + b * m) + 32) >> 6)
static void blend_c(pixel *dst, const ptrdiff_t dst_stride, const pixel *tmp,
                    const int w, int h, const uint8_t *mask)
{
    do {
        for (int x = 0; x < w; x++) {
            dst[x] = blend_px(dst[x], tmp[x], mask[x]);
        }
        dst += PXSTRIDE(dst_stride);
        tmp += w;
        mask += w;
    } while (--h);
}


#define W 16
#define H 16

static pixel tmp[SETS][W * H];
static uint8_t masks[SETS][W * H];
static pixel dst[SETS][W * H];

PROGRAM(blend) {
    begin();
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++) {
            tmp[s][i] = draw() % 256;
            masks[s][i] = draw() % 65;
            dst[s][i] = draw() % 256;
        }
    void (*volatile const fn)(pixel *, ptrdiff_t, const pixel *, int, int, const uint8_t *) = blend_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(dst[s], W, tmp[s], W, H, masks[s]);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++)
            fold(dst[s][i]);
    return folded;
}
