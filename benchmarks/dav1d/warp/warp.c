#include "../driver.h"
#include "../tables.h"

#define FILTER_WARP_RND(src, x, F, stride, sh) \
    ((F[0] * src[x - 3 * stride] + \
      F[1] * src[x - 2 * stride] + \
      F[2] * src[x - 1 * stride] + \
      F[3] * src[x + 0 * stride] + \
      F[4] * src[x + 1 * stride] + \
      F[5] * src[x + 2 * stride] + \
      F[6] * src[x + 3 * stride] + \
      F[7] * src[x + 4 * stride] + \
      ((1 << (sh)) >> 1)) >> (sh))

#define FILTER_WARP_CLIP(src, x, F, stride, sh) \
    iclip_pixel(FILTER_WARP_RND(src, x, F, stride, sh))

static void warp_affine_8x8_c(pixel *dst, const ptrdiff_t dst_stride,
                              const pixel *src, const ptrdiff_t src_stride,
                              const int16_t *const abcd, int mx, int my
                              HIGHBD_DECL_SUFFIX)
{
    const int intermediate_bits = get_intermediate_bits(bitdepth_max);
    int16_t mid[15 * 8], *mid_ptr = mid;

    src -= 3 * PXSTRIDE(src_stride);
    for (int y = 0; y < 15; y++, mx += abcd[1]) {
        for (int x = 0, tmx = mx; x < 8; x++, tmx += abcd[0]) {
            const int8_t *const filter =
                dav1d_mc_warp_filter[64 + ((tmx + 512) >> 10)];

            mid_ptr[x] = FILTER_WARP_RND(src, x, filter, 1,
                                         7 - intermediate_bits);
        }
        src += PXSTRIDE(src_stride);
        mid_ptr += 8;
    }

    mid_ptr = &mid[3 * 8];
    for (int y = 0; y < 8; y++, my += abcd[3]) {
        for (int x = 0, tmy = my; x < 8; x++, tmy += abcd[2]) {
            const int8_t *const filter =
                dav1d_mc_warp_filter[64 + ((tmy + 512) >> 10)];

            dst[x] = FILTER_WARP_CLIP(mid_ptr, x, filter, 8,
                                      7 + intermediate_bits);
        }
        mid_ptr += 8;
        dst += PXSTRIDE(dst_stride);
    }
}

#define SRC_STRIDE 15

static pixel src[SETS][15 * 15];
static int16_t abcd[SETS][4];
static int mx[SETS], my[SETS];
static pixel dst[SETS][8 * 8];

PROGRAM(warp) {
    begin();
    for (int s = 0; s < SETS; s++) {
        mx[s] = draw() % 8192 - 2560;
        my[s] = draw() % 8192 - 2560;
        for (int i = 0; i < 4; i++)
            abcd[s][i] = draw() % 8192 - 2560;
        for (int i = 0; i < 15 * 15; i++)
            src[s][i] = draw() % 256;
    }
    void (*volatile const fn)(pixel *, ptrdiff_t, const pixel *, ptrdiff_t, const int16_t *, int, int) = warp_affine_8x8_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(dst[s], 8, src[s] + 15 * 3 + 3, SRC_STRIDE, abcd[s], mx[s], my[s]);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < 8 * 8; i++)
            fold(dst[s][i]);
    return folded;
}
