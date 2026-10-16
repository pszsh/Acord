#include "../driver.h"
#include "../tables.h"

typedef struct Dav1dFilmGrainData {
    unsigned seed;
    int num_y_points;
    uint8_t y_points[14][2];
    int chroma_scaling_from_luma;
    int num_uv_points[2];
    uint8_t uv_points[2][10][2];
    int scaling_shift;
    int ar_coeff_lag;
    int8_t ar_coeffs_y[24];
    int8_t ar_coeffs_uv[2][25 + 3];
    uint64_t ar_coeff_shift;
    int grain_scale_shift;
    int uv_mult[2];
    int uv_luma_mult[2];
    int uv_offset[2];
    int overlap_flag;
    int clip_to_restricted_range;
} Dav1dFilmGrainData;

#define GRAIN_WIDTH 82
#define GRAIN_HEIGHT 73

typedef int8_t entry;

static inline int get_random_number(const int bits, unsigned *const state) {
    const int r = *state;
    unsigned bit = ((r >> 0) ^ (r >> 1) ^ (r >> 3) ^ (r >> 12)) & 1;
    *state = (r >> 1) | (bit << 15);

    return (*state >> (16 - bits)) & ((1 << bits) - 1);
}

static inline int round2(const int x, const uint64_t shift) {
    return (x + ((1 << shift) >> 1)) >> shift;
}

static void generate_grain_y_c(entry buf[][GRAIN_WIDTH],
                               const Dav1dFilmGrainData *const data
                               HIGHBD_DECL_SUFFIX)
{
    const int bitdepth_min_8 = bitdepth_from_max(bitdepth_max) - 8;
    unsigned seed = data->seed;
    const int shift = 4 - bitdepth_min_8 + data->grain_scale_shift;
    const int grain_ctr = 128 << bitdepth_min_8;
    const int grain_min = -grain_ctr, grain_max = grain_ctr - 1;

    for (int y = 0; y < GRAIN_HEIGHT; y++) {
        for (int x = 0; x < GRAIN_WIDTH; x++) {
            const int value = get_random_number(11, &seed);
            buf[y][x] = round2(dav1d_gaussian_sequence[ value ], shift);
        }
    }

    const int ar_pad = 3;
    const int ar_lag = data->ar_coeff_lag;

    for (int y = ar_pad; y < GRAIN_HEIGHT; y++) {
        for (int x = ar_pad; x < GRAIN_WIDTH - ar_pad; x++) {
            const int8_t *coeff = data->ar_coeffs_y;
            int sum = 0;
            for (int dy = -ar_lag; dy <= 0; dy++) {
                for (int dx = -ar_lag; dx <= ar_lag; dx++) {
                    if (!dx && !dy)
                        break;
                    sum += *(coeff++) * buf[y + dy][x + dx];
                }
            }

            const int grain = buf[y][x] + round2(sum, data->ar_coeff_shift);
            buf[y][x] = iclip(grain, grain_min, grain_max);
        }
    }
}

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
