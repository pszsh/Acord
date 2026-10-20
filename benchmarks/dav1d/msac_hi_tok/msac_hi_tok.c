#include "../msac.h"

static unsigned dav1d_msac_decode_hi_tok_c(MsacContext *const s, uint16_t *const cdf) {
    unsigned tok_br = dav1d_msac_decode_symbol_adapt4(s, cdf, 3);
    unsigned tok = 3 + tok_br;
    if (tok_br == 3) {
        tok_br = dav1d_msac_decode_symbol_adapt4(s, cdf, 3);
        tok = 6 + tok_br;
        if (tok_br == 3) {
            tok_br = dav1d_msac_decode_symbol_adapt4(s, cdf, 3);
            tok = 9 + tok_br;
            if (tok_br == 3)
                tok = 12 + dav1d_msac_decode_symbol_adapt4(s, cdf, 3);
        }
    }
    return tok;
}

typedef unsigned (*decode_hi_tok_fn)(MsacContext *s, uint16_t *cdf);

static uint8_t bufs[SETS][BUF_SIZE];
static uint16_t cdfs[SETS][16];
static MsacContext contexts[SETS];
static unsigned tokens[SETS];

PROGRAM(msac_hi_tok) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < BUF_SIZE; i++)
            bufs[s][i] = draw();
        dav1d_msac_init(&contexts[s], bufs[s], BUF_SIZE, 0);
        randomize_cdf(cdfs[s], 3);
    }
    const decode_hi_tok_fn volatile fn = dav1d_msac_decode_hi_tok_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        tokens[s] = fn(&contexts[s], cdfs[s]);
    }
    for (int s = 0; s < SETS; s++) {
        fold(tokens[s]);
        fold_context(&contexts[s], bufs[s]);
        for (int i = 0; i < 16; i++)
            fold(cdfs[s][i]);
    }
    return folded;
}
