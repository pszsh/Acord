#include "../msac.h"

static unsigned dav1d_msac_decode_bool_adapt_c(MsacContext *const s,
                                               uint16_t *const cdf)
{
    const unsigned bit = dav1d_msac_decode_bool(s, *cdf);

    if (s->allow_update_cdf) {
        const unsigned count = cdf[1];
        const int rate = 4 + (count >> 4);
        if (bit)
            cdf[0] += (32768 - cdf[0]) >> rate;
        else
            cdf[0] -= cdf[0] >> rate;
        cdf[1] = count + (count < 32);
    }

    return bit;
}

typedef unsigned (*decode_bool_adapt_fn)(MsacContext *s, uint16_t *cdf);

static uint8_t bufs[SETS][BUF_SIZE];
static uint16_t cdfs[SETS][2];
static MsacContext contexts[SETS];
static unsigned bits[SETS];

PROGRAM(msac_bool_adapt) {
    begin();
    for (int s = 0; s < SETS; s++) {
        for (int i = 0; i < BUF_SIZE; i++)
            bufs[s][i] = draw();
        dav1d_msac_init(&contexts[s], bufs[s], BUF_SIZE, 0);
        cdfs[s][0] = draw() % 32767 + 1;
        cdfs[s][1] = 0;
    }
    const decode_bool_adapt_fn volatile fn = dav1d_msac_decode_bool_adapt_c;
    for (int c = 0; c < calls; c++) {
        const int s = c % SETS;
        bits[s] = fn(&contexts[s], cdfs[s]);
    }
    for (int s = 0; s < SETS; s++) {
        fold(bits[s]);
        fold_context(&contexts[s], bufs[s]);
        fold(cdfs[s][0]);
        fold(cdfs[s][1]);
    }
    return folded;
}
