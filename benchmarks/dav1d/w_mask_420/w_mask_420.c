#include "../driver.h"

static void w_mask_c(pixel *dst, const ptrdiff_t dst_stride,
                     const int16_t *tmp1, const int16_t *tmp2, const int w, int h,
                     uint8_t *mask, const int sign,
                     const int ss_hor, const int ss_ver HIGHBD_DECL_SUFFIX)
{
    const int intermediate_bits = get_intermediate_bits(bitdepth_max);
    const int bitdepth = bitdepth_from_max(bitdepth_max);
    const int sh = intermediate_bits + 6;
    const int rnd = (32 << intermediate_bits) + PREP_BIAS * 64;
    const int mask_sh = bitdepth + intermediate_bits - 4;
    const int mask_rnd = 1 << (mask_sh - 5);
    do {
        for (int x = 0; x < w; x++) {
            const int tmpdiff = tmp1[x] - tmp2[x];
            const int m = imin(38 + ((abs(tmpdiff) + mask_rnd) >> mask_sh), 64);
            dst[x] = iclip_pixel((tmpdiff * m + tmp2[x] * 64 + rnd) >> sh);

            if (ss_hor) {
                x++;

                const int tmpdiff = tmp1[x] - tmp2[x];
                const int n = imin(38 + ((abs(tmpdiff) + mask_rnd) >> mask_sh), 64);
                dst[x] = iclip_pixel((tmpdiff * n + tmp2[x] * 64 + rnd) >> sh);

                if (h & ss_ver) {
                    mask[x >> 1] = (m + n + mask[x >> 1] + 2 - sign) >> 2;
                } else if (ss_ver) {
                    mask[x >> 1] = m + n;
                } else {
                    mask[x >> 1] = (m + n + 1 - sign) >> 1;
                }
            } else {
                mask[x] = m;
            }
        }

        tmp1 += w;
        tmp2 += w;
        dst += PXSTRIDE(dst_stride);
        if (!ss_ver || (h & 1)) mask += w >> ss_hor;
    } while (--h);
}

static void w_mask_420_c(pixel *const dst, const ptrdiff_t dst_stride,
                         const int16_t *const tmp1, const int16_t *const tmp2,
                         const int w, const int h, uint8_t *mask,
                         const int sign HIGHBD_DECL_SUFFIX)
{
    w_mask_c(dst, dst_stride, tmp1, tmp2, w, h, mask, sign, 1, 1
             HIGHBD_TAIL_SUFFIX);
}


#define W 16
#define H 16

static int16_t tmp1[SETS][W * H], tmp2[SETS][W * H];
static int signs[SETS];
static pixel dst[SETS][W * H];
static uint8_t masks[SETS][(W / 2) * (H / 2)];

PROGRAM(w_mask_420) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < W * H; i++) {
            tmp1[s][i] = draw() % 14345 - 5132;
            tmp2[s][i] = draw() % 14345 - 5132;
        }
        signs[s] = draw() % 2;
    }
    void (*volatile const fn)(pixel *, ptrdiff_t, const int16_t *, const int16_t *, int, int, uint8_t *, int) = w_mask_420_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(dst[s], W, tmp1[s], tmp2[s], W, H, masks[s], signs[s]);
    }
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < W * H; i++)
            fold(dst[s][i]);
        for (int i = 0; i < (W / 2) * (H / 2); i++)
            fold(masks[s][i]);
    }
    return folded;
}
