#include "../refmvs.h"

static void splat_mv_c(refmvs_block **rr, const refmvs_block *const rmv,
                       const int bx4, const int bw4, int bh4)
{
    do {
        refmvs_block *const r = *rr++ + bx4;
        for (int x = 0; x < bw4; x++)
            r[x] = *rmv;
    } while (--bh4);
}

#define W 16
#define H 16

typedef void (*splat_mv_fn)(refmvs_block **, const refmvs_block *, int, int, int);

static refmvs_block blocks[SETS][W * H];
static refmvs_block *rows[SETS][H];
static refmvs_block splatted[SETS];

PROGRAM(splat_mv) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < H; i++)
            rows[s][i] = &blocks[s][i * W];
        refmvs_block *const b = &splatted[s];
        b->mv.mv[0].y = draw() % 65536 - 32768;
        b->mv.mv[0].x = draw() % 65536 - 32768;
        b->mv.mv[1].y = draw() % 65536 - 32768;
        b->mv.mv[1].x = draw() % 65536 - 32768;
        b->ref.ref[0] = draw() % 9 - 1;
        b->ref.ref[1] = draw() % 9 - 1;
        b->bs = draw() % N_BS_SIZES;
        b->mf = draw() % 4;
    }
    const splat_mv_fn volatile fn = splat_mv_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(rows[s], &splatted[s], 0, W, H);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < W * H; i++) {
            const refmvs_block *const b = &blocks[s][i];
            fold(b->mv.mv[0].y);
            fold(b->mv.mv[0].x);
            fold(b->mv.mv[1].y);
            fold(b->mv.mv[1].x);
            fold(b->ref.ref[0]);
            fold(b->ref.ref[1]);
            fold(b->bs);
            fold(b->mf);
        }
    return folded;
}
