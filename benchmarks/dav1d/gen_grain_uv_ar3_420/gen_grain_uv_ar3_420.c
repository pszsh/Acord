#include "../fg.h"

typedef void (*generate_grain_uv_fn)(entry buf[][GRAIN_WIDTH], const entry buf_y[][GRAIN_WIDTH],
                                     const Dav1dFilmGrainData *data, intptr_t uv);

static entry luma_grains[SETS][GRAIN_HEIGHT][GRAIN_WIDTH];
static entry grains[SETS][GRAIN_HEIGHT][GRAIN_WIDTH];
static Dav1dFilmGrainData fg_data[SETS];
static int planes[SETS];

PROGRAM(gen_grain_uv_ar3_420) {
    begin();
    for (int s = 0; s < SETS; s++) {
        Dav1dFilmGrainData *const data = &fg_data[s];
        data->seed = draw() & 0xFFFF;
        data->num_y_points = draw() & 1;
        data->grain_scale_shift = draw() & 3;
        data->ar_coeff_shift = (draw() & 3) + 6;
        data->ar_coeff_lag = 3;
        const int num_y_pos = 2 * data->ar_coeff_lag * (data->ar_coeff_lag + 1);
        for (int n = 0; n < num_y_pos; n++)
            data->ar_coeffs_y[n] = (draw() & 0xff) - 128;
        generate_grain_y_c(luma_grains[s], data);

        const int uv = draw() & 1;
        planes[s] = uv;
        const int num_uv_pos = num_y_pos + !!data->num_y_points;
        for (int n = 0; n < num_uv_pos; n++)
            data->ar_coeffs_uv[uv][n] = (draw() & 0xff) - 128;
        if (!data->num_y_points)
            data->ar_coeffs_uv[uv][num_uv_pos] = 0;
    }
    const generate_grain_uv_fn volatile fn = generate_grain_uv_420_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(grains[s], (const entry (*)[GRAIN_WIDTH]) luma_grains[s], &fg_data[s], planes[s]);
    }
    for (int s = 0; s < SETS; s++)
        for (int y = 0; y < SUB_GRAIN_HEIGHT; y++)
            for (int x = 0; x < SUB_GRAIN_WIDTH; x++)
                fold(grains[s][y][x]);
    return folded;
}
