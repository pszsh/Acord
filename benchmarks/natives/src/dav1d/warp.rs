use std::hint::black_box;

use super::tables::MC_WARP_FILTER;
use super::{iclip_u8, Draw, Fold, SETS};

const SRC_STRIDE: usize = 15;

#[inline(always)]
fn taps8(f: &[i8; 8], px: &[u8; 8]) -> i32 {
    let mut sum = 0;
    for (&tap, &p) in f.iter().zip(px) {
        sum += tap as i32 * p as i32;
    }
    sum
}

#[inline(always)]
fn filter(position: i32) -> &'static [i8; 8] {
    &MC_WARP_FILTER[(64 + ((position + 512) >> 10)) as usize]
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn warp_affine_8x8(
    dst: &mut [u8],
    dst_stride: usize,
    src: &[u8],
    src_at: usize,
    src_stride: usize,
    abcd: &[i16; 4],
    mut mx: i32,
    mut my: i32,
) {
    let intermediate_bits = 4;
    let mut mid = [0i16; 15 * 8];
    let sh = 7 - intermediate_bits;
    for (y, mid) in mid.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let row = &src[src_at + y * src_stride - 3 * src_stride - 3..][..15];
        let mut tmx = mx;
        for (m, px) in mid.iter_mut().zip(row.windows(8)) {
            let px: &[u8; 8] = px.try_into().expect("a window holds eight pixels");
            *m = ((taps8(filter(tmx), px) + ((1 << sh) >> 1)) >> sh) as i16;
            tmx += abcd[0] as i32;
        }
        mx += abcd[1] as i32;
    }
    let sh = 7 + intermediate_bits;
    for y in 0..8 {
        let dst = &mut dst[y * dst_stride..][..8];
        let mut tmy = my;
        for (x, d) in dst.iter_mut().enumerate() {
            let f = filter(tmy);
            let mut sum = 0;
            for (k, &tap) in f.iter().enumerate() {
                sum += tap as i32 * mid[(y + k) * 8 + x] as i32;
            }
            *d = iclip_u8((sum + ((1 << sh) >> 1)) >> sh) as u8;
            tmy += abcd[2] as i32;
        }
        my += abcd[3] as i32;
    }
}

type Kernel = fn(&mut [u8], usize, &[u8], usize, usize, &[i16; 4], i32, i32);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut src = vec![[0u8; 15 * 15]; SETS];
    let mut abcd = [[0i16; 4]; SETS];
    let mut mx = [0i32; SETS];
    let mut my = [0i32; SETS];
    let mut dst = vec![[0u8; 8 * 8]; SETS];
    for s in 0..SETS {
        mx[s] = draw.next() % 8192 - 2560;
        my[s] = draw.next() % 8192 - 2560;
        for a in abcd[s].iter_mut() {
            *a = (draw.next() % 8192 - 2560) as i16;
        }
        for p in src[s].iter_mut() {
            *p = (draw.next() % 256) as u8;
        }
    }
    let kernel = black_box(warp_affine_8x8 as Kernel);
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], 8, &src[s], 15 * 3 + 3, SRC_STRIDE, &abcd[s], mx[s], my[s]);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
