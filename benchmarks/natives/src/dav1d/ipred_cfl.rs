use std::hint::black_box;

use super::cdef::apply_sign;
use super::ipred::{self, H, W};
use super::{iclip_u8, Draw, Fold, SETS};

ipred::dc_gen_fn!();

#[inline(never)]
fn cfl_pred(dst: &mut [u8], stride: usize, width: usize, height: usize, dc: i32, ac: &[i16], alpha: i32) {
    for (y, ac) in ac[..width * height].chunks(width).enumerate() {
        let dst = &mut dst[y * stride..][..width];
        for (d, &a) in dst.iter_mut().zip(ac) {
            let diff = alpha * a as i32;
            *d = iclip_u8(dc + apply_sign(((diff.unsigned_abs() + 32) >> 6) as i32, diff)) as u8;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_cfl(dst: &mut [u8], stride: usize, edges: &[u8], tl: usize, width: usize, height: usize, ac: &[i16], alpha: i32) {
    let dc = dc_gen(edges, tl, width, height);
    cfl_pred(dst, stride, width, height, dc as i32, ac, alpha);
}

type Kernel = fn(&mut [u8], usize, &[u8], usize, usize, usize, &[i16], i32);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut edges = vec![[0u8; 257]; SETS];
    let mut acs = vec![[0i16; W * H]; SETS];
    let mut alphas = [0i32; SETS];
    for s in 0..SETS {
        let magnitude = (draw.next() & 15) + 1;
        alphas[s] = magnitude * (1 - (draw.next() & 2));
        for p in &mut edges[s][128 - H * 2..=128 + W * 2] {
            *p = (draw.next() % 256) as u8;
        }
        let mut luma_avg = (W * H) as i32 >> 1;
        for a in acs[s].iter_mut() {
            *a = (draw.next() & (0xff << 3)) as i16;
            luma_avg += *a as i32;
        }
        luma_avg /= (W * H) as i32;
        for a in acs[s].iter_mut() {
            *a -= luma_avg as i16;
        }
    }
    let kernel = black_box(ipred_cfl as Kernel);
    let mut dst = vec![[0u8; W * H]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &edges[s], 128, W, H, &acs[s], alphas[s]);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
