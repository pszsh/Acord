use std::hint::black_box;

use super::{Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;

pub(crate) fn pal_pred(dst: &mut [u8], stride: usize, pal: &[u8; 8], idx: &[u8], w: usize, h: usize) {
    let idx = &idx[..w * h / 2];
    for (y, idx) in idx.chunks_exact(w / 2).enumerate() {
        let dst = &mut dst[y * stride..][..w];
        for (d, &i) in dst.as_chunks_mut::<2>().0.iter_mut().zip(idx) {
            assert!(i & 0x88 == 0);
            d[0] = pal[(i & 7) as usize];
            d[1] = pal[(i >> 4) as usize];
        }
    }
}

type Kernel = fn(&mut [u8], usize, &[u8; 8], &[u8], usize, usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut pals = [[0u8; 8]; SETS];
    let mut idxs = vec![[0u8; W * H / 2]; SETS];
    for (pal, idx) in pals.iter_mut().zip(idxs.iter_mut()) {
        for p in pal.iter_mut() {
            *p = (draw.next() % 256) as u8;
        }
        for i in idx.iter_mut() {
            *i = (draw.next() & 0x77) as u8;
        }
    }
    let kernel = black_box(pal_pred as Kernel);
    let mut dst = vec![[0u8; W * H]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &pals[s], &idxs[s], W, H);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
