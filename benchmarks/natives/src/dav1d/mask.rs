use std::hint::black_box;

use super::{iclip_u8, Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;

pub(crate) fn mask(dst: &mut [u8], dst_stride: usize, tmp1: &[i16], tmp2: &[i16], w: usize, h: usize, mask: &[u8]) {
    let intermediate_bits = 4;
    let sh = intermediate_bits + 6;
    let rnd = 32 << intermediate_bits;
    let tmp1 = &tmp1[..w * h];
    let tmp2 = &tmp2[..w * h];
    let mask = &mask[..w * h];
    let rows = tmp1.chunks_exact(w).zip(tmp2.chunks_exact(w)).zip(mask.chunks_exact(w));
    for (y, ((tmp1, tmp2), mask)) in rows.enumerate() {
        let dst = &mut dst[y * dst_stride..][..w];
        for (((d, &a), &b), &m) in dst.iter_mut().zip(tmp1).zip(tmp2).zip(mask) {
            *d = iclip_u8((a as i32 * m as i32 + b as i32 * (64 - m as i32) + rnd) >> sh) as u8;
        }
    }
}

type Kernel = fn(&mut [u8], usize, &[i16], &[i16], usize, usize, &[u8]);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut tmp1 = vec![[0i16; W * H]; SETS];
    let mut tmp2 = vec![[0i16; W * H]; SETS];
    let mut masks = vec![[0u8; W * H]; SETS];
    let mut dst = vec![[0u8; W * H]; SETS];
    for s in 0..SETS {
        for i in 0..W * H {
            tmp1[s][i] = (draw.next() % 14345 - 5132) as i16;
            tmp2[s][i] = (draw.next() % 14345 - 5132) as i16;
            masks[s][i] = (draw.next() % 65) as u8;
        }
    }
    let kernel = black_box(mask as Kernel);
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &tmp1[s], &tmp2[s], W, H, &masks[s]);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
