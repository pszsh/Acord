use std::hint::black_box;

use super::{iclip_u8, Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;

pub(crate) fn avg(dst: &mut [u8], dst_stride: usize, tmp1: &[i16], tmp2: &[i16], w: usize, h: usize) {
    let intermediate_bits = 4;
    let sh = intermediate_bits + 1;
    let rnd = 1 << intermediate_bits;
    let tmp1 = &tmp1[..w * h];
    let tmp2 = &tmp2[..w * h];
    for (y, (tmp1, tmp2)) in tmp1.chunks_exact(w).zip(tmp2.chunks_exact(w)).enumerate() {
        let dst = &mut dst[y * dst_stride..][..w];
        for ((d, &a), &b) in dst.iter_mut().zip(tmp1).zip(tmp2) {
            *d = iclip_u8((a as i32 + b as i32 + rnd) >> sh) as u8;
        }
    }
}

type Kernel = fn(&mut [u8], usize, &[i16], &[i16], usize, usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut tmp1 = vec![[0i16; W * H]; SETS];
    let mut tmp2 = vec![[0i16; W * H]; SETS];
    let mut dst = vec![[0u8; W * H]; SETS];
    for s in 0..SETS {
        for i in 0..W * H {
            tmp1[s][i] = (draw.next() % 14345 - 5132) as i16;
            tmp2[s][i] = (draw.next() % 14345 - 5132) as i16;
        }
    }
    let kernel = black_box(avg as Kernel);
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &tmp1[s], &tmp2[s], W, H);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
