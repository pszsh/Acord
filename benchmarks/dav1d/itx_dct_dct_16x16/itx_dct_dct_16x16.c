#include "../itx_add.h"

inv_txfm_fn(dct, dct, DCT_DCT, , 16, 16, 2)

PROGRAM(itx_dct_dct_16x16) {
    return itx_run(inv_txfm_add_dct_dct_16x16_c, 16, 16, calls);
}
