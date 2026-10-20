use std::hint::black_box;

use super::{iclip_u8, Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;
const SRC_STRIDE: usize = 32;
const SRC_ROWS: usize = H + 1;
const MID: usize = 128 * 129;

#[inline(always)]
fn filter_bilin(a: i32, b: i32, mxy: i32) -> i32 {
    16 * a + mxy * (b - a)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn put_bilin(
    dst: &mut [u8],
    dst_stride: usize,
    src: &[u8],
    src_stride: usize,
    w: usize,
    h: usize,
    mx: i32,
    my: i32,
    mid: &mut [i16; MID],
) {
    let intermediate_bits = 4;
    let intermediate_rnd = (1 << intermediate_bits) >> 1;
    match (mx != 0, my != 0) {
        (true, true) => {
            let sh = 4 - intermediate_bits;
            for y in 0..h + 1 {
                let row = &src[y * src_stride..][..w + 1];
                let mid = &mut mid[y * 128..][..w];
                for ((m, &a), &b) in mid.iter_mut().zip(&row[..w]).zip(&row[1..]) {
                    *m = ((filter_bilin(a as i32, b as i32, mx) + ((1 << sh) >> 1)) >> sh) as i16;
                }
            }
            let sh = 4 + intermediate_bits;
            for y in 0..h {
                let dst = &mut dst[y * dst_stride..][..w];
                let above = &mid[y * 128..][..w];
                let below = &mid[(y + 1) * 128..][..w];
                for ((d, &a), &b) in dst.iter_mut().zip(above).zip(below) {
                    *d = iclip_u8((filter_bilin(a as i32, b as i32, my) + ((1 << sh) >> 1)) >> sh) as u8;
                }
            }
        }
        (true, false) => {
            let sh = 4 - intermediate_bits;
            for y in 0..h {
                let row = &src[y * src_stride..][..w + 1];
                let dst = &mut dst[y * dst_stride..][..w];
                for ((d, &a), &b) in dst.iter_mut().zip(&row[..w]).zip(&row[1..]) {
                    let px = (filter_bilin(a as i32, b as i32, mx) + ((1 << sh) >> 1)) >> sh;
                    *d = iclip_u8((px + intermediate_rnd) >> intermediate_bits) as u8;
                }
            }
        }
        (false, true) => {
            for y in 0..h {
                let above = &src[y * src_stride..][..w];
                let below = &src[(y + 1) * src_stride..][..w];
                let dst = &mut dst[y * dst_stride..][..w];
                for ((d, &a), &b) in dst.iter_mut().zip(above).zip(below) {
                    *d = iclip_u8((filter_bilin(a as i32, b as i32, my) + 8) >> 4) as u8;
                }
            }
        }
        (false, false) => {
            for y in 0..h {
                dst[y * dst_stride..][..w].copy_from_slice(&src[y * src_stride..][..w]);
            }
        }
    }
}

type Kernel = fn(&mut [u8], usize, &[u8], usize, usize, usize, i32, i32, &mut [i16; MID]);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut src = vec![[0u8; SRC_ROWS * SRC_STRIDE]; SETS];
    let mut mx = [0i32; SETS];
    let mut my = [0i32; SETS];
    let mut dst = vec![[0u8; W * H]; SETS];
    for s in 0..SETS {
        for p in src[s].iter_mut() {
            *p = (draw.next() % 256) as u8;
        }
        mx[s] = draw.next() % 15 + 1;
        my[s] = draw.next() % 15 + 1;
    }
    let mut mid = Box::new([0i16; MID]);
    let kernel = black_box(put_bilin as Kernel);
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &src[s], SRC_STRIDE, W, H, mx[s], my[s], &mut mid);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
