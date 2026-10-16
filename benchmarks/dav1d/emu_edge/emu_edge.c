#include "../driver.h"

static void emu_edge_c(const intptr_t bw, const intptr_t bh,
                       const intptr_t iw, const intptr_t ih,
                       const intptr_t x, const intptr_t y,
                       pixel *dst, const ptrdiff_t dst_stride,
                       const pixel *ref, const ptrdiff_t ref_stride)
{
    // find offset in reference of visible block to copy
    ref += iclip((int) y, 0, (int) ih - 1) * PXSTRIDE(ref_stride) +
           iclip((int) x, 0, (int) iw - 1);

    // number of pixels to extend (left, right, top, bottom)
    const int left_ext = iclip((int) -x, 0, (int) bw - 1);
    const int right_ext = iclip((int) (x + bw - iw), 0, (int) bw - 1);
    assert(left_ext + right_ext < bw);
    const int top_ext = iclip((int) -y, 0, (int) bh - 1);
    const int bottom_ext = iclip((int) (y + bh - ih), 0, (int) bh - 1);
    assert(top_ext + bottom_ext < bh);

    // copy visible portion first
    pixel *blk = dst + top_ext * PXSTRIDE(dst_stride);
    const int center_w = (int) (bw - left_ext - right_ext);
    const int center_h = (int) (bh - top_ext - bottom_ext);
    for (int y = 0; y < center_h; y++) {
        pixel_copy(blk + left_ext, ref, center_w);
        // extend left edge for this line
        if (left_ext)
            pixel_set(blk, blk[left_ext], left_ext);
        // extend right edge for this line
        if (right_ext)
            pixel_set(blk + left_ext + center_w, blk[left_ext + center_w - 1],
                      right_ext);
        ref += PXSTRIDE(ref_stride);
        blk += PXSTRIDE(dst_stride);
    }

    // copy top
    blk = dst + top_ext * PXSTRIDE(dst_stride);
    for (int y = 0; y < top_ext; y++) {
        pixel_copy(dst, blk, bw);
        dst += PXSTRIDE(dst_stride);
    }

    // copy bottom
    dst += center_h * PXSTRIDE(dst_stride);
    for (int y = 0; y < bottom_ext; y++) {
        pixel_copy(dst, &dst[-PXSTRIDE(dst_stride)], bw);
        dst += PXSTRIDE(dst_stride);
    }
}

enum EdgeFlags {
    HAVE_TOP = 1,
    HAVE_BOTTOM = 2,
    HAVE_LEFT = 4,
    HAVE_RIGHT = 8,
};

#define BW 23
#define BH 23
#define DST_STRIDE 32

static pixel ref[160 * 160];
static int at_x[SETS], at_y[SETS], image_w[SETS], image_h[SETS];
static pixel dst[SETS][BH * DST_STRIDE];

static void place(const int edge, const int have1, const int have2, const int b, int *const image, int *const pos) {
    *image = edge & (have1 | have2) ? 160 : 1 + draw() % (b - 2);
    switch (edge & (have1 | have2)) {
    case 0:
        *pos = -(1 + draw() % (b - *image - 1));
        break;
    default:
        if ((edge & (have1 | have2)) == (have1 | have2))
            *pos = draw() % (*image - b + 1);
        else if (edge & have1)
            *pos = (*image - b) + 1 + draw() % (b - 1);
        else
            *pos = -(1 + draw() % (b - 1));
    }
}

PROGRAM(emu_edge) {
    begin();
    for (int i = 0; i < 160 * 160; i++)
        ref[i] = draw() % 256;
    for (int s = 0; s < SETS; s++) {
        const int edge = 1 << (s % 4);
        place(edge, HAVE_LEFT, HAVE_RIGHT, BW, &image_w[s], &at_x[s]);
        place(edge, HAVE_TOP, HAVE_BOTTOM, BH, &image_h[s], &at_y[s]);
    }
    void (*volatile const fn)(intptr_t, intptr_t, intptr_t, intptr_t, intptr_t, intptr_t, pixel *, ptrdiff_t, const pixel *, ptrdiff_t) = emu_edge_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(BW, BH, image_w[s], image_h[s], at_x[s], at_y[s], dst[s], DST_STRIDE, ref, 160);
    }
    for (int s = 0; s < SETS; s++)
        for (int y = 0; y < BH; y++)
            for (int x = 0; x < BW; x++)
                fold(dst[s][y * DST_STRIDE + x]);
    return folded;
}
