#include "../fg.h"

typedef void (*generate_grain_y_fn)(entry buf[][GRAIN_WIDTH], const Dav1dFilmGrainData *data);

static entry grains[SETS][GRAIN_HEIGHT][GRAIN_WIDTH];
static Dav1dFilmGrainData fg_data[SETS];

PROGRAM(gen_grain_y_ar3) {
    begin();
    for (int s = 0; s < SETS; s++) {
        Dav1dFilmGrainData *const data = &fg_data[s];
        data->seed = draw() & 0xFFFF;
        data->grain_scale_shift = draw() & 3;
        data->ar_coeff_shift = (draw() & 3) + 6;
        data->ar_coeff_lag = 3;
        const int num_y_pos = 2 * data->ar_coeff_lag * (data->ar_coeff_lag + 1);
        for (int n = 0; n < num_y_pos; n++)
            data->ar_coeffs_y[n] = (draw() & 0xff) - 128;
    }
    const generate_grain_y_fn volatile fn = generate_grain_y_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(grains[s], &fg_data[s]);
    }
    for (int s = 0; s < SETS; s++)
        for (int y = 0; y < GRAIN_HEIGHT; y++)
            for (int x = 0; x < GRAIN_WIDTH; x++)
                fold(grains[s][y][x]);
    return folded;
}
