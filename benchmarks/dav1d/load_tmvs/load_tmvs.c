#include "../refmvs.h"

typedef struct refmvs_frame {
    int iw8, ih8;
    uint8_t mfmv_ref[3];
    int8_t mfmv_ref2cur[3];
    uint8_t mfmv_ref2ref[3][7];
    int n_mfmvs;
    refmvs_temporal_block *const *rp_ref;
    refmvs_temporal_block *rp_proj;
    ptrdiff_t rp_stride;
    int n_tile_threads;
} refmvs_frame;

static inline mv mv_projection(const mv mv, const int num, const int den) {
    static const uint16_t div_mult[32] = {
           0, 16384, 8192, 5461, 4096, 3276, 2730, 2340,
        2048,  1820, 1638, 1489, 1365, 1260, 1170, 1092,
        1024,   963,  910,  862,  819,  780,  744,  712,
         682,   655,  630,  606,  585,  564,  546,  528
    };
    assert(den > 0 && den < 32);
    assert(num > -32 && num < 32);
    const int frac = num * div_mult[den];
    const int y = mv.y * frac, x = mv.x * frac;
    return (union mv) {
        .y = iclip((y + 8192 + (y >> 31)) >> 14, -0x3fff, 0x3fff),
        .x = iclip((x + 8192 + (x >> 31)) >> 14, -0x3fff, 0x3fff)
    };
}

static void load_tmvs_c(const refmvs_frame *const rf, int tile_row_idx,
                        const int col_start8, const int col_end8,
                        const int row_start8, int row_end8)
{
    if (rf->n_tile_threads == 1) tile_row_idx = 0;
    assert(row_start8 >= 0);
    assert((unsigned) (row_end8 - row_start8) <= 16U);
    row_end8 = imin(row_end8, rf->ih8);
    const int col_start8i = imax(col_start8 - 8, 0);
    const int col_end8i = imin(col_end8 + 8, rf->iw8);

    const ptrdiff_t stride = rf->rp_stride;
    refmvs_temporal_block *rp_proj =
        &rf->rp_proj[16 * stride * tile_row_idx + (row_start8 & 15) * stride];
    for (int y = row_start8; y < row_end8; y++) {
        for (int x = col_start8; x < col_end8; x++)
            rp_proj[x].mv.n = INVALID_MV;
        rp_proj += stride;
    }

    rp_proj = &rf->rp_proj[16 * stride * tile_row_idx];
    for (int n = 0; n < rf->n_mfmvs; n++) {
        const int ref2cur = rf->mfmv_ref2cur[n];
        if (ref2cur == INVALID_REF2CUR) continue;

        const int ref = rf->mfmv_ref[n];
        const int ref_sign = ref - 4;
        const refmvs_temporal_block *r = &rf->rp_ref[ref][row_start8 * stride];
        for (int y = row_start8; y < row_end8; y++) {
            const int y_sb_align = y & ~7;
            const int y_proj_start = imax(y_sb_align, row_start8);
            const int y_proj_end = imin(y_sb_align + 8, row_end8);
            for (int x = col_start8i; x < col_end8i; x++) {
                const refmvs_temporal_block *rb = &r[x];
                const int b_ref = rb->ref;
                if (!b_ref) continue;
                const int ref2ref = rf->mfmv_ref2ref[n][b_ref - 1];
                if (!ref2ref) continue;
                const mv b_mv = rb->mv;
                const mv offset = mv_projection(b_mv, ref2cur, ref2ref);
                int pos_x = x + apply_sign(abs(offset.x) >> 6,
                                           offset.x ^ ref_sign);
                const int pos_y = y + apply_sign(abs(offset.y) >> 6,
                                                 offset.y ^ ref_sign);
                if (pos_y >= y_proj_start && pos_y < y_proj_end) {
                    const ptrdiff_t pos = (pos_y & 15) * stride;
                    for (;;) {
                        const int x_sb_align = x & ~7;
                        if (pos_x >= imax(x_sb_align - 8, col_start8) &&
                            pos_x < imin(x_sb_align + 16, col_end8))
                        {
                            rp_proj[pos + pos_x].mv = rb->mv;
                            rp_proj[pos + pos_x].ref = ref2ref;
                        }
                        if (++x >= col_end8i) break;
                        rb++;
                        if (rb->ref != b_ref || rb->mv.n != b_mv.n) break;
                        pos_x++;
                    }
                } else {
                    for (;;) {
                        if (++x >= col_end8i) break;
                        rb++;
                        if (rb->ref != b_ref || rb->mv.n != b_mv.n) break;
                    }
                }
                x--;
            }
            r += stride;
        }
    }
}

static inline int get_min_mv_val(const int idx) {
    if      (idx <= 9)  return idx;
    else if (idx <= 18) return (idx - 9) * 10;
    else if (idx <= 27) return (idx - 18) * 100;
    else if (idx <= 36) return (idx - 27) * 1000;
    else                return (idx - 36) * 10000;
}

static int wide_draw(void) {
    const int high = draw() % 32768;
    return high * 32768 + draw() % 32768;
}

static inline void gen_tmv(refmvs_temporal_block *const rb, const uint8_t *const ref2ref) {
    rb->ref = draw() % 7;
    if (!rb->ref) return;
    static const int x_prob[] = {
        26447556, 6800591, 3708783,  2198592, 1635940, 1145901, 1052602, 1261759,
         1099739,  755108, 6075404,  4355916, 3254908, 2897157, 2273676, 2154432,
         1937436, 1694818, 1466863, 10203087, 5241546, 3328819, 2187483, 1458997,
         1030842,  806863,  587219,   525024, 1858953,  422368,  114626,   16992
    };
    static const int y_prob[] = {
        33845001, 7591218,  6425971, 4115838, 4032161, 2515962, 2614601, 2343656,
         2898897, 1397254, 10125350, 5124449, 3232914, 2185499, 1608775, 1342585,
          980208,  795714,   649665, 3369250, 1298716,  486002,  279588,  235990,
          110318,   89372,    66895,   46980,  153322,   32960,    4500,     389
    };
    const int prob = wide_draw() % 100000000;
    int acc = 0;
    for (unsigned i = 0; i < 32; i++) {
        acc += x_prob[i];
        if (prob < acc) {
            const int min = get_min_mv_val(i);
            const int max = get_min_mv_val(i + 1);
            const int val = min + draw() % (max - min);
            rb->mv.x = iclip(val * ref2ref[rb->ref], -(1 << 15), (1 << 15) - 1);
            break;
        }
    }
    acc = 0;
    for (unsigned i = 0; i < 32; i++) {
        acc += y_prob[i];
        if (prob < acc) {
            const int min = get_min_mv_val(i);
            const int max = get_min_mv_val(i + 1);
            const int val = min + draw() % (max - min);
            rb->mv.y = iclip(val * ref2ref[rb->ref], -(1 << 15), (1 << 15) - 1);
            break;
        }
    }
}

static inline int get_ref2cur(void) {
    const int prob = draw() % 100;
    static const uint8_t ref2cur[11] = { 35, 55, 67, 73, 78, 83, 84, 87, 90, 93, 100 };
    for (int i = 0; i < 11; i++)
        if (prob < ref2cur[i])
            return draw() & 1 ? -(i + 1) : i + 1;
    return 0;
}

static inline int get_seqlen(void) {
    int len = 0, max_len;
    const int prob = draw() % 100000;

    if      (prob < 25000) len = 1;
    else if (prob < 63000) len = 2;
    else if (prob < 65500) len = 3;
    else if (prob < 84500) len = 4;
    else if (prob < 88000) max_len = 7;
    else if (prob < 93500) len = 8;
    else if (prob < 95500) max_len = 15;
    else if (prob < 97370) len = 16;
    else if (prob < 98230) max_len = 31;
    else if (prob < 98630) len = 32;
    else if (prob < 98810) max_len = 47;
    else if (prob < 99010) len = 48;
    else if (prob < 99077) max_len = 63;
    else if (prob < 99242) len = 64;
    else if (prob < 99720) max_len = 239;
    else                   len = 240;

    if (!len) len = 1 + draw() % max_len;
    return len;
}

#define IW8 240
#define IH8 63
#define ROWS 16
#define N_MFMVS 3

typedef void (*load_tmvs_fn)(const refmvs_frame *, int, int, int, int, int);

static refmvs_temporal_block refs[SETS][N_MFMVS][ROWS * IW8];
static refmvs_temporal_block *ref_rows[SETS][7];
static refmvs_temporal_block projected[SETS][ROWS * IW8];
static refmvs_frame frames[SETS];

PROGRAM(load_tmvs) {
    begin();
    for (int s = 0; s < SETS; s++) {
        refmvs_frame *const rf = &frames[s];
        rf->iw8 = IW8;
        rf->ih8 = IH8;
        rf->rp_stride = IW8;
        rf->n_mfmvs = N_MFMVS;
        rf->n_tile_threads = 1;
        rf->rp_ref = ref_rows[s];
        rf->rp_proj = projected[s];
        for (int n = 0; n < N_MFMVS; n++) {
            rf->mfmv_ref[n] = draw() % 7;
            rf->mfmv_ref2cur[n] = get_ref2cur();
            for (int r = 0; r < 7; r++)
                rf->mfmv_ref2ref[n][r] = draw() & 31;
        }
        for (int n = 0; n < N_MFMVS; n++)
            if (!ref_rows[s][rf->mfmv_ref[n]])
                ref_rows[s][rf->mfmv_ref[n]] = refs[s][n];
        for (int n = 0; n < N_MFMVS; n++) {
            refmvs_temporal_block *const rp_ref = ref_rows[s][rf->mfmv_ref[n]];
            for (int i = 0; i < ROWS; i++)
                for (int j = 0; j < IW8;) {
                    refmvs_temporal_block rb;
                    gen_tmv(&rb, rf->mfmv_ref2ref[n]);
                    for (int k = get_seqlen(); k && j < IW8; k--, j++)
                        rp_ref[i * IW8 + j] = rb;
                }
        }
        for (int n = 0; n < N_MFMVS; n++) {
            rf->mfmv_ref2cur[n] = 1;
            for (int r = 0; r < 7; r++)
                rf->mfmv_ref2ref[n][r] = 1;
        }
    }
    const load_tmvs_fn volatile fn = load_tmvs_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        fn(&frames[s], 0, 0, IW8, 0, ROWS);
    }
    for (int s = 0; s < SETS; s++)
        for (int i = 0; i < ROWS * IW8; i++)
            fold_temporal(&projected[s][i]);
    return folded;
}
