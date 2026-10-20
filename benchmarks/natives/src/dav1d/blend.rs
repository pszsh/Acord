use std::hint::black_box;

use super::{Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;

pub(crate) fn blend(dst: &mut [u8], dst_stride: usize, tmp: &[u8], w: usize, h: usize, mask: &[u8]) {
    let tmp = &tmp[..w * h];
    let mask = &mask[..w * h];
    for (y, (tmp, mask)) in tmp.chunks_exact(w).zip(mask.chunks_exact(w)).enumerate() {
        let dst = &mut dst[y * dst_stride..][..w];
        for ((d, &t), &m) in dst.iter_mut().zip(tmp).zip(mask) {
            let (a, b, m) = (*d as i32, t as i32, m as i32);
            *d = ((a * (64 - m) + b * m + 32) >> 6) as u8;
        }
    }
}

type Kernel = fn(&mut [u8], usize, &[u8], usize, usize, &[u8]);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut tmp = vec![[0u8; W * H]; SETS];
    let mut masks = vec![[0u8; W * H]; SETS];
    let mut dst = vec![[0u8; W * H]; SETS];
    for s in 0..SETS {
        for i in 0..W * H {
            tmp[s][i] = (draw.next() % 256) as u8;
            masks[s][i] = (draw.next() % 65) as u8;
            dst[s][i] = (draw.next() % 256) as u8;
        }
    }
    let kernel = black_box(blend as Kernel);
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &tmp[s], W, H, &masks[s]);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
