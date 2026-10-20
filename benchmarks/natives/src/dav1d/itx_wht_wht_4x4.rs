use super::itx::{self, inv_wht4_1d, TMP};
use super::iclip_u8;

pub(crate) fn inv_txfm_add_wht_wht_4x4(dst: &mut [u8], stride: usize, coeff: &mut [i16], _eob: usize, _tmp: &mut [i32; TMP]) {
    let coeff = &mut coeff[..4 * 4];
    let mut tmp = [0i32; 4 * 4];
    for (y, c) in tmp.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        for (x, c) in c.iter_mut().enumerate() {
            *c = coeff[y + x * 4] as i32 >> 2;
        }
        inv_wht4_1d(c, 1);
    }
    coeff.fill(0);
    for x in 0..4 {
        inv_wht4_1d(&mut tmp[x..], 4);
    }
    for (y, c) in tmp.as_chunks::<4>().0.iter().enumerate() {
        for (d, &c) in dst[y * stride..][..4].iter_mut().zip(c) {
            *d = iclip_u8(*d as i32 + c) as u8;
        }
    }
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    itx::run(inv_txfm_add_wht_wht_4x4, 4, 4, calls)
}
