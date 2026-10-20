use super::itx::{self, inv_dct8_1d, inv_txfm_add, Itx1d, Transform, LAST_NONZERO_COL_FROM_EOB_8X8};

struct DctDct8x8;

impl Transform for DctDct8x8 {
    const W: usize = 8;
    const H: usize = 8;
    const SHIFT: u32 = 1;
    const HAS_DCONLY: bool = true;
    const FIRST: Itx1d = inv_dct8_1d;
    const SECOND: Itx1d = inv_dct8_1d;
    const LAST_NONZERO_COL_FROM_EOB: &'static [u8] = &LAST_NONZERO_COL_FROM_EOB_8X8;
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    itx::run(inv_txfm_add::<DctDct8x8>, 8, 8, calls)
}
