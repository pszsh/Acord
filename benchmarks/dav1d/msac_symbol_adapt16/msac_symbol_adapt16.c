#include "../msac.h"

typedef unsigned (*decode_symbol_adapt_fn)(MsacContext *s, uint16_t *cdf,
                                           size_t n_symbols);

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
        fold(symbols[s]);
        fold_context(&contexts[s], bufs[s]);
        for (int i = 0; i < 16; i++)
            fold(cdfs[s][i]);
    }
    return folded;
}
