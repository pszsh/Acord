#include "../itx_add.h"

inv_txfm_fn(adst, adst, ADST_ADST, , 4, 4, 0)

PROGRAM(itx_adst_adst_4x4) {
    return itx_run(inv_txfm_add_adst_adst_4x4_c, 4, 4, calls);
}
