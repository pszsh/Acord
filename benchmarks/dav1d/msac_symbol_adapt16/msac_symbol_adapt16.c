#include "../driver.h"

typedef size_t ec_win;

typedef struct MsacContext {
    const uint8_t *buf_pos;
    const uint8_t *buf_end;
    ec_win dif;
    unsigned rng;
    int cnt;
    int allow_update_cdf;
} MsacContext;

#define EC_PROB_SHIFT 6
#define EC_MIN_PROB 4

#define EC_WIN_SIZE (sizeof(ec_win) << 3)

static inline void ctx_refill(MsacContext *const s) {
    const uint8_t *buf_pos = s->buf_pos;
    const uint8_t *buf_end = s->buf_end;
    int c = EC_WIN_SIZE - s->cnt - 24;
    ec_win dif = s->dif;
    do {
        if (buf_pos >= buf_end) {
            dif |= ~(~(ec_win)0xff << c);
            break;
        }
        dif |= (ec_win)(*buf_pos++ ^ 0xff) << c;
        c -= 8;
    } while (c >= 0);
    s->dif = dif;
    s->cnt = EC_WIN_SIZE - c - 24;
    s->buf_pos = buf_pos;
}

static inline void ctx_norm(MsacContext *const s, const ec_win dif,
                            const unsigned rng)
{
    const int d = 15 ^ (31 ^ clz(rng));
    const int cnt = s->cnt;
    assert(rng <= 65535U);
    s->dif = dif << d;
    s->rng = rng << d;
    s->cnt = cnt - d;
    if ((unsigned)cnt < (unsigned)d)
        ctx_refill(s);
}

unsigned dav1d_msac_decode_symbol_adapt_c(MsacContext *const s,
                                          uint16_t *const cdf,
                                          const size_t n_symbols)
{
    const unsigned c = s->dif >> (EC_WIN_SIZE - 16), r = s->rng >> 8;
    unsigned u, v = s->rng, val = -1;

    assert(n_symbols <= 15);
    assert(cdf[n_symbols] <= 32);

    do {
        val++;
        u = v;
        v = r * (cdf[val] >> EC_PROB_SHIFT);
        v >>= 7 - EC_PROB_SHIFT;
        v += EC_MIN_PROB * ((unsigned)n_symbols - val);
    } while (c < v);

    assert(u <= s->rng);

    ctx_norm(s, s->dif - ((ec_win)v << (EC_WIN_SIZE - 16)), u - v);

    if (s->allow_update_cdf) {
        const unsigned count = cdf[n_symbols];
        const unsigned rate = 4 + (count >> 4) + (n_symbols > 2);
        unsigned i;
        for (i = 0; i < val; i++)
            cdf[i] += (32768 - cdf[i]) >> rate;
        for (; i < n_symbols; i++)
            cdf[i] -= cdf[i] >> rate;
        cdf[n_symbols] = count + (count < 32);
    }

    return val;
}

void dav1d_msac_init(MsacContext *const s, const uint8_t *const data,
                     const size_t sz, const int disable_cdf_update_flag)
{
    s->buf_pos = data;
    s->buf_end = data + sz;
    s->dif = 0;
    s->rng = 0x8000;
    s->cnt = -15;
    s->allow_update_cdf = !disable_cdf_update_flag;
    ctx_refill(s);
}

static void randomize_cdf(uint16_t *const cdf, const int n) {
    int i;
    for (i = 15; i > n; i--)
        cdf[i] = 0;
    cdf[i] = 0;
    do {
        cdf[i - 1] = cdf[i] + draw() % (32768 - cdf[i] - i) + 1;
    } while (--i > 0);
}

typedef unsigned (*decode_symbol_adapt_fn)(MsacContext *s, uint16_t *cdf,
                                           size_t n_symbols);

#define BUF_SIZE 128
#define N_SYMBOLS 15

static uint8_t bufs[SETS][BUF_SIZE];
static uint16_t cdfs[SETS][16];
static MsacContext contexts[SETS];
static unsigned symbols[SETS];

PROGRAM(msac_symbol_adapt16) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < BUF_SIZE; i++)
            bufs[s][i] = draw();
        dav1d_msac_init(&contexts[s], bufs[s], BUF_SIZE, 0);
        randomize_cdf(cdfs[s], N_SYMBOLS);
    }
    const decode_symbol_adapt_fn volatile fn = dav1d_msac_decode_symbol_adapt_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        symbols[s] = fn(&contexts[s], cdfs[s], N_SYMBOLS);
    }
    for (int s = 0; s < SETS; s++) {
        const MsacContext *const ctx = &contexts[s];
        fold(symbols[s]);
        fold((int) (ctx->buf_pos - bufs[s]));
        fold((int) (ctx->dif >> 32));
        fold((int) (ctx->dif & 0xffffffff));
        fold(ctx->rng);
        fold(ctx->cnt);
        for (int i = 0; i < 16; i++)
            fold(cdfs[s][i]);
    }
    return folded;
}
