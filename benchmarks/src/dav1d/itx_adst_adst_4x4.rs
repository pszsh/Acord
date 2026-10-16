use super::itx::{self, inv_adst4_1d, inv_txfm_add, Itx1d, Transform, LAST_NONZERO_COL_FROM_EOB_4X4};

struct AdstAdst4x4;

impl Transform for AdstAdst4x4 {
    const W: usize = 4;
    const H: usize = 4;
    const SHIFT: u32 = 0;
    const HAS_DCONLY: bool = false;
    const FIRST: Itx1d = inv_adst4_1d;
    const SECOND: Itx1d = inv_adst4_1d;
    const LAST_NONZERO_COL_FROM_EOB: &'static [u8] = &LAST_NONZERO_COL_FROM_EOB_4X4;
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    itx::run(inv_txfm_add::<AdstAdst4x4>, 4, 4, calls)
}
