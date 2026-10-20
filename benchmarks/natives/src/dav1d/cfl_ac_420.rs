use std::hint::black_box;

use super::{Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;
const LUMA_STRIDE: usize = 32;

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn cfl_ac(ac: &mut [i16], ypx: &[u8], stride: usize, w_pad: usize, h_pad: usize, width: usize, height: usize, ss_hor: usize, ss_ver: usize) {
    assert!(w_pad * 4 < width);
    assert!(h_pad * 4 < height);
    let ac = &mut ac[..width * height];
    let rows = height - 4 * h_pad;
    let cols = width - 4 * w_pad;
    let shift = 1 + (ss_ver == 0) as u32 + (ss_hor == 0) as u32;
    for y in 0..rows {
        let row = &mut ac[y * width..][..width];
        let src = &ypx[(y * stride) << ss_ver..];
        for x in 0..cols {
            let mut ac_sum = src[x << ss_hor] as i32;
            if ss_hor != 0 {
                ac_sum += src[x * 2 + 1] as i32;
            }
            if ss_ver != 0 {
                ac_sum += src[(x << ss_hor) + stride] as i32;
                if ss_hor != 0 {
                    ac_sum += src[x * 2 + 1 + stride] as i32;
                }
            }
            row[x] = (ac_sum << shift) as i16;
        }
        for x in cols..width {
            row[x] = row[x - 1];
        }
    }
    for y in rows..height {
        ac.copy_within((y - 1) * width..y * width, y * width);
    }
    let log2sz = width.trailing_zeros() + height.trailing_zeros();
    let mut sum = (1 << log2sz) >> 1;
    for &a in ac.iter() {
        sum += a as i32;
    }
    sum >>= log2sz;
    for a in ac.iter_mut() {
        *a -= sum as i16;
    }
}

pub(crate) fn cfl_ac_420(ac: &mut [i16], ypx: &[u8], stride: usize, w_pad: usize, h_pad: usize, cw: usize, ch: usize) {
    cfl_ac(ac, ypx, stride, w_pad, h_pad, cw, ch, 1, 1);
}

type Kernel = fn(&mut [i16], &[u8], usize, usize, usize, usize, usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut luma = vec![[0u8; (H * 2) * LUMA_STRIDE]; SETS];
    let mut w_pads = [0usize; SETS];
    let mut h_pads = [0usize; SETS];
    for s in 0..SETS {
        w_pads[s] = (draw.next() % 4) as usize;
        h_pads[s] = (draw.next() % 4) as usize;
        for p in luma[s].iter_mut() {
            *p = (draw.next() % 256) as u8;
        }
    }
    let kernel = black_box(cfl_ac_420 as Kernel);
    let mut acs = vec![[0i16; W * H]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut acs[s], &luma[s], LUMA_STRIDE, w_pads[s], h_pads[s], W, H);
    }
    let mut fold = Fold::new();
    for ac in &acs {
        for &v in ac {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
