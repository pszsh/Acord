use std::hint::black_box;

use super::tables::OBMC_MASKS;
use super::{Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;

pub(crate) fn blend_h(dst: &mut [u8], dst_stride: usize, tmp: &[u8], w: usize, h: usize) {
    let rows = (h * 3) >> 2;
    let masks = &OBMC_MASKS[h..][..rows];
    let tmp = &tmp[..w * rows];
    for ((dst, tmp), &m) in dst.chunks_mut(dst_stride).zip(tmp.chunks_exact(w)).zip(masks) {
        let m = m as i32;
        let dst = &mut dst[..w];
        for (d, &t) in dst.iter_mut().zip(tmp) {
            *d = ((*d as i32 * (64 - m) + t as i32 * m + 32) >> 6) as u8;
        }
    }
}

type Kernel = fn(&mut [u8], usize, &[u8], usize, usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut tmp = vec![[0u8; W * H]; SETS];
    let mut dst = vec![[0u8; W * H]; SETS];
    for s in 0..SETS {
        for i in 0..W * H {
            tmp[s][i] = (draw.next() % 256) as u8;
            dst[s][i] = (draw.next() % 256) as u8;
        }
    }
    let kernel = black_box(blend_h as Kernel);
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &tmp[s], W, H);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
