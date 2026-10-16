#include "../itx_add.h"

inv_txfm_fn(dct, dct, DCT_DCT, , 8, 8, 1)

PROGRAM(itx_dct_dct_8x8) {
    return itx_run(inv_txfm_add_dct_dct_8x8_c, 8, 8, calls);
}
