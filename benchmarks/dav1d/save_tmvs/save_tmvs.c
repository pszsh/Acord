#include "../refmvs.h"

static void save_tmvs_c(refmvs_temporal_block *rp, const ptrdiff_t stride,
                        refmvs_block *const *const rr,
                        const uint8_t *const ref_sign,
                        const int col_end8, const int row_end8,
                        const int col_start8, const int row_start8)
{
    for (int y = row_start8; y < row_end8; y++) {
        const refmvs_block *const b = rr[(y & 15) * 2];

        for (int x = col_start8; x < col_end8;) {
            const refmvs_block *const cand_b = &b[x * 2 + 1];
            const int bw8 = (dav1d_block_dimensions[cand_b->bs][0] + 1) >> 1;

            if (cand_b->ref.ref[1] > 0 && ref_sign[cand_b->ref.ref[1] - 1] &&
                (abs(cand_b->mv.mv[1].y) | abs(cand_b->mv.mv[1].x)) < 4096)
            {
                const refmvs_temporal_block tmv = {
                    .mv = cand_b->mv.mv[1],
                    .ref = cand_b->ref.ref[1],
                };
                for (int n = 0; n < bw8; n++, x++)
                    rp[x] = tmv;
            } else if (cand_b->ref.ref[0] > 0 && ref_sign[cand_b->ref.ref[0] - 1] &&
                       (abs(cand_b->mv.mv[0].y) | abs(cand_b->mv.mv[0].x)) < 4096)
            {
                const refmvs_temporal_block tmv = {
                    .mv = cand_b->mv.mv[0],
                    .ref = cand_b->ref.ref[0],
                };
                for (int n = 0; n < bw8; n++, x++)
                    rp[x] = tmv;
            } else {
                memset(&rp[x], 0, bw8 * sizeof(*rp));
                x += bw8;
            }
        }
        rp += stride;
    }
}

#define COLS 128
#define ROWS 16

typedef void (*save_tmvs_fn)(refmvs_temporal_block *, ptrdiff_t, refmvs_block *const *,
                             const uint8_t *, int, int, int, int);

static refmvs_block blocks[SETS][ROWS][COLS * 2];
static refmvs_block *rows[SETS][31];
static uint8_t ref_signs[SETS][7];
static refmvs_temporal_block saved[SETS][ROWS * COLS];

PROGRAM(save_tmvs) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < ROWS; i++)
            rows[s][i * 2] = blocks[s][i];
        for (int i = 0; i < 7; i++)
            ref_signs[s][i] = draw() & 1;
        for (int i = 0; i < ROWS; i++)
            for (int j = 0; j < COLS;) {
                int bs = draw() % N_BS_SIZES;
                while (j + ((dav1d_block_dimensions[bs][0] + 1) >> 1) > COLS)
                    bs++;
                refmvs_block *const b = &blocks[s][i][j * 2 + 1];
                b->mv.mv[0].x = gen_mv(14, 10);
                b->mv.mv[0].y = gen_mv(14, 10);
                b->mv.mv[1].x = gen_mv(14, 10);
                b->mv.mv[1].y = gen_mv(14, 10);
                b->ref.ref[0] = (draw() % 9) - 1;
                b->ref.ref[1] = (draw() % 9) - 1;
                b->bs = bs;
                j += (dav1d_block_dimensions[bs][0] + 1) >> 1;
            }
    }
    const save_tmvs_fn volatile fn = save_tmvs_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(saved[s], COLS, (refmvs_block *const *) rows[s], ref_signs[s], COLS, ROWS, 0, 0);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < ROWS * COLS; i++)
            fold_temporal(&saved[s][i]);
    return folded;
}
