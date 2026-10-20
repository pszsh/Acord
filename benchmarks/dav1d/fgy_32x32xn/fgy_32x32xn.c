#include "../fg.h"

static void fgy_32x32xn_c(pixel *const dst_row, const pixel *const src_row,
                          const ptrdiff_t stride,
                          const Dav1dFilmGrainData *const data, const size_t pw,
                          const uint8_t scaling[SCALING_SIZE],
                          const entry grain_lut[][GRAIN_WIDTH],
                          const int bh, const int row_num HIGHBD_DECL_SUFFIX)
{
    const int rows = 1 + (data->overlap_flag && row_num > 0);
    const int bitdepth_min_8 = bitdepth_from_max(bitdepth_max) - 8;
    const int grain_ctr = 128 << bitdepth_min_8;
    const int grain_min = -grain_ctr, grain_max = grain_ctr - 1;

    int min_value, max_value;
    if (data->clip_to_restricted_range) {
        min_value = 16 << bitdepth_min_8;
        max_value = 235 << bitdepth_min_8;
    } else {
        min_value = 0;
        max_value = BITDEPTH_MAX;
    }

    unsigned seed[2];
    for (int i = 0; i < rows; i++) {
        seed[i] = data->seed;
        seed[i] ^= (((row_num - i) * 37  + 178) & 0xFF) << 8;
        seed[i] ^= (((row_num - i) * 173 + 105) & 0xFF);
    }

    assert(stride % (FG_BLOCK_SIZE * sizeof(pixel)) == 0);

    int offsets[2][2];

    for (unsigned bx = 0; bx < pw; bx += FG_BLOCK_SIZE) {
        const int bw = imin(FG_BLOCK_SIZE, (int) pw - bx);

        if (data->overlap_flag && bx) {
            for (int i = 0; i < rows; i++)
                offsets[1][i] = offsets[0][i];
        }

        for (int i = 0; i < rows; i++)
            offsets[0][i] = get_random_number(8, &seed[i]);

        const int ystart = data->overlap_flag && row_num ? imin(2, bh) : 0;
        const int xstart = data->overlap_flag && bx      ? imin(2, bw) : 0;

        static const int w[2][2] = { { 27, 17 }, { 17, 27 } };

#define add_noise_y(x, y, grain)                                                  \
        const pixel *const src = src_row + (y) * PXSTRIDE(stride) + (x) + bx;     \
        pixel *const dst = dst_row + (y) * PXSTRIDE(stride) + (x) + bx;           \
        const int noise = round2(scaling[ *src ] * (grain), data->scaling_shift); \
        *dst = iclip(*src + noise, min_value, max_value);

        for (int y = ystart; y < bh; y++) {
            for (int x = xstart; x < bw; x++) {
                int grain = sample_lut(grain_lut, offsets, 0, 0, 0, 0, x, y);
                add_noise_y(x, y, grain);
            }

            for (int x = 0; x < xstart; x++) {
                int grain = sample_lut(grain_lut, offsets, 0, 0, 0, 0, x, y);
                int old   = sample_lut(grain_lut, offsets, 0, 0, 1, 0, x, y);
                grain = round2(old * w[x][0] + grain * w[x][1], 5);
                grain = iclip(grain, grain_min, grain_max);
                add_noise_y(x, y, grain);
            }
        }

        for (int y = 0; y < ystart; y++) {
            for (int x = xstart; x < bw; x++) {
                int grain = sample_lut(grain_lut, offsets, 0, 0, 0, 0, x, y);
                int old   = sample_lut(grain_lut, offsets, 0, 0, 0, 1, x, y);
                grain = round2(old * w[y][0] + grain * w[y][1], 5);
                grain = iclip(grain, grain_min, grain_max);
                add_noise_y(x, y, grain);
            }

            for (int x = 0; x < xstart; x++) {
                int top = sample_lut(grain_lut, offsets, 0, 0, 0, 1, x, y);
                int old = sample_lut(grain_lut, offsets, 0, 0, 1, 1, x, y);
                top = round2(old * w[x][0] + top * w[x][1], 5);
                top = iclip(top, grain_min, grain_max);

                int grain = sample_lut(grain_lut, offsets, 0, 0, 0, 0, x, y);
                old = sample_lut(grain_lut, offsets, 0, 0, 1, 0, x, y);
                grain = round2(old * w[x][0] + grain * w[x][1], 5);
                grain = iclip(grain, grain_min, grain_max);

                grain = round2(top * w[y][0] + grain * w[y][1], 5);
                grain = iclip(grain, grain_min, grain_max);
                add_noise_y(x, y, grain);
            }
        }
    }
}

#define FG_STRIDE 128
#define FG_ROWS 32
#define FG_PW 64

typedef void (*fgy_fn)(pixel *, const pixel *, ptrdiff_t, const Dav1dFilmGrainData *, size_t,
                       const uint8_t *, const entry (*)[GRAIN_WIDTH], int, int);

static entry grain_luts[SETS][GRAIN_HEIGHT + 1][GRAIN_WIDTH];
static uint8_t scalings[SETS][SCALING_SIZE];
static Dav1dFilmGrainData fg_data[SETS];
static pixel srcs[SETS][FG_ROWS * FG_STRIDE];
static pixel dsts[SETS][FG_ROWS * FG_STRIDE];

PROGRAM(fgy_32x32xn) {
    begin();
    for (int s = 0; s < SETS; s++) {
        Dav1dFilmGrainData *const data = &fg_data[s];
        data->seed = draw() & 0xFFFF;
        data->grain_scale_shift = draw() & 3;
        data->ar_coeff_shift = (draw() & 3) + 6;
        data->ar_coeff_lag = draw() & 3;
        const int num_y_pos = 2 * data->ar_coeff_lag * (data->ar_coeff_lag + 1);
        for (int n = 0; n < num_y_pos; n++)
            data->ar_coeffs_y[n] = (draw() & 0xff) - 128;
        generate_grain_y_c(grain_luts[s], data);

        data->num_y_points = 2 + (draw() % 13);
        draw_points(data->y_points, data->num_y_points, scalings[s]);

        data->clip_to_restricted_range = draw() & 1;
        data->scaling_shift = (draw() & 3) + 8;
        data->overlap_flag = 1;
        for (int i = 0; i < FG_ROWS * FG_STRIDE; i++)
            srcs[s][i] = draw() & 0xff;
    }
    const fgy_fn volatile fn = fgy_32x32xn_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(dsts[s], srcs[s], FG_STRIDE, &fg_data[s], FG_PW, scalings[s],
           (const entry (*)[GRAIN_WIDTH]) grain_luts[s], FG_ROWS, 1);
    }
    for (int s = 0; s < SETS; s++)
        for (int y = 0; y < FG_ROWS; y++)
            for (int x = 0; x < FG_PW; x++)
                fold(dsts[s][y * FG_STRIDE + x]);
    return folded;
}
