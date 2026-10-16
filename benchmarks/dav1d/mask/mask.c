#include "../driver.h"

static void mask_c(pixel *dst, const ptrdiff_t dst_stride,
                   const int16_t *tmp1, const int16_t *tmp2, const int w, int h,
                   const uint8_t *mask HIGHBD_DECL_SUFFIX)
{
    const int intermediate_bits = get_intermediate_bits(bitdepth_max);
    const int sh = intermediate_bits + 6;
    const int rnd = (32 << intermediate_bits) + PREP_BIAS * 64;
    do {
        for (int x = 0; x < w; x++)
            dst[x] = iclip_pixel((tmp1[x] * mask[x] +
                                  tmp2[x] * (64 - mask[x]) + rnd) >> sh);

        tmp1 += w;
        tmp2 += w;
        mask += w;
        dst += PXSTRIDE(dst_stride);
    } while (--h);
}


#define W 16
#define H 16

static int16_t tmp1[SETS][W * H], tmp2[SETS][W * H];
static uint8_t masks[SETS][W * H];
static pixel dst[SETS][W * H];

PROGRAM(mask) {
    begin();
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++) {
            tmp1[s][i] = draw() % 14345 - 5132;
            tmp2[s][i] = draw() % 14345 - 5132;
            masks[s][i] = draw() % 65;
        }
    void (*volatile const fn)(pixel *, ptrdiff_t, const int16_t *, const int16_t *, int, int, const uint8_t *) = mask_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(dst[s], W, tmp1[s], tmp2[s], W, H, masks[s]);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++)
            fold(dst[s][i]);
    return folded;
}
