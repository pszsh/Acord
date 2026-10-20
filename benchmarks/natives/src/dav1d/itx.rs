use std::hint::black_box;

use super::tables::{SCAN_16X16, SCAN_4X4, SCAN_8X8};
use super::{iclip, iclip_u8, Draw, Fold, SETS};

pub(crate) type Itx1d = fn(&mut [i32], usize, i32, i32);

pub(crate) trait Transform {
    const W: usize;
    const H: usize;
    const SHIFT: u32;
    const HAS_DCONLY: bool;
    const FIRST: Itx1d;
    const SECOND: Itx1d;
    const LAST_NONZERO_COL_FROM_EOB: &'static [u8];
}

const fn last_nonzero_col_from_eob<const N: usize>(scan: &[u16; N], w: usize, h: usize) -> [u8; N] {
    let mut table = [0u8; N];
    let mut max_col = 0;
    let mut n = 0;
    while n < w * h {
        let rcx = scan[n] as usize & (h - 1);
        if rcx > max_col {
            max_col = rcx;
        }
        table[n] = max_col as u8;
        n += 1;
    }
    table
}

pub(crate) static LAST_NONZERO_COL_FROM_EOB_4X4: [u8; 16] = last_nonzero_col_from_eob(&SCAN_4X4, 4, 4);
pub(crate) static LAST_NONZERO_COL_FROM_EOB_8X8: [u8; 64] = last_nonzero_col_from_eob(&SCAN_8X8, 8, 8);
pub(crate) static LAST_NONZERO_COL_FROM_EOB_16X16: [u8; 256] = last_nonzero_col_from_eob(&SCAN_16X16, 16, 16);

#[inline(never)]
fn inv_dct4_1d_internal(c: &mut [i32], stride: usize, min: i32, max: i32, tx64: bool) {
    let clip = |v: i32| iclip(v, min, max);
    let (in0, in1) = (c[0], c[stride]);
    let (t0, t1, t2, t3);
    if tx64 {
        t0 = (in0 * 181 + 128) >> 8;
        t1 = t0;
        t2 = (in1 * 1567 + 2048) >> 12;
        t3 = (in1 * 3784 + 2048) >> 12;
    } else {
        let (in2, in3) = (c[2 * stride], c[3 * stride]);
        t0 = ((in0 + in2) * 181 + 128) >> 8;
        t1 = ((in0 - in2) * 181 + 128) >> 8;
        t2 = ((in1 * 1567 - in3 * (3784 - 4096) + 2048) >> 12) - in3;
        t3 = ((in1 * (3784 - 4096) + in3 * 1567 + 2048) >> 12) + in1;
    }
    c[0] = clip(t0 + t3);
    c[stride] = clip(t1 + t2);
    c[2 * stride] = clip(t1 - t2);
    c[3 * stride] = clip(t0 - t3);
}

#[inline(never)]
fn inv_dct8_1d_internal(c: &mut [i32], stride: usize, min: i32, max: i32, tx64: bool) {
    let clip = |v: i32| iclip(v, min, max);
    inv_dct4_1d_internal(c, stride << 1, min, max, tx64);
    let (in1, in3) = (c[stride], c[3 * stride]);
    let (t4a, mut t5a, mut t6a, t7a);
    if tx64 {
        t4a = (in1 * 799 + 2048) >> 12;
        t5a = (in3 * -2276 + 2048) >> 12;
        t6a = (in3 * 3406 + 2048) >> 12;
        t7a = (in1 * 4017 + 2048) >> 12;
    } else {
        let (in5, in7) = (c[5 * stride], c[7 * stride]);
        t4a = ((in1 * 799 - in7 * (4017 - 4096) + 2048) >> 12) - in7;
        t5a = (in5 * 1703 - in3 * 1138 + 1024) >> 11;
        t6a = (in5 * 1138 + in3 * 1703 + 1024) >> 11;
        t7a = ((in1 * (4017 - 4096) + in7 * 799 + 2048) >> 12) + in1;
    }
    let t4 = clip(t4a + t5a);
    t5a = clip(t4a - t5a);
    let t7 = clip(t7a + t6a);
    t6a = clip(t7a - t6a);
    let t5 = ((t6a - t5a) * 181 + 128) >> 8;
    let t6 = ((t6a + t5a) * 181 + 128) >> 8;
    let (t0, t1, t2, t3) = (c[0], c[2 * stride], c[4 * stride], c[6 * stride]);
    c[0] = clip(t0 + t7);
    c[stride] = clip(t1 + t6);
    c[2 * stride] = clip(t2 + t5);
    c[3 * stride] = clip(t3 + t4);
    c[4 * stride] = clip(t3 - t4);
    c[5 * stride] = clip(t2 - t5);
    c[6 * stride] = clip(t1 - t6);
    c[7 * stride] = clip(t0 - t7);
}

pub(crate) fn inv_dct8_1d(c: &mut [i32], stride: usize, min: i32, max: i32) {
    inv_dct8_1d_internal(c, stride, min, max, false);
}

#[inline(never)]
fn inv_dct16_1d_internal(c: &mut [i32], stride: usize, min: i32, max: i32, tx64: bool) {
    let clip = |v: i32| iclip(v, min, max);
    inv_dct8_1d_internal(c, stride << 1, min, max, tx64);
    let (in1, in3) = (c[stride], c[3 * stride]);
    let (in5, in7) = (c[5 * stride], c[7 * stride]);
    let (t8a, t9a, t10a, t11a, t12a, t13a, t14a, t15a);
    if tx64 {
        t8a = (in1 * 401 + 2048) >> 12;
        t9a = (in7 * -2598 + 2048) >> 12;
        t10a = (in5 * 1931 + 2048) >> 12;
        t11a = (in3 * -1189 + 2048) >> 12;
        t12a = (in3 * 3920 + 2048) >> 12;
        t13a = (in5 * 3612 + 2048) >> 12;
        t14a = (in7 * 3166 + 2048) >> 12;
        t15a = (in1 * 4076 + 2048) >> 12;
    } else {
        let (in9, in11) = (c[9 * stride], c[11 * stride]);
        let (in13, in15) = (c[13 * stride], c[15 * stride]);
        t8a = ((in1 * 401 - in15 * (4076 - 4096) + 2048) >> 12) - in15;
        t9a = (in9 * 1583 - in7 * 1299 + 1024) >> 11;
        t10a = ((in5 * 1931 - in11 * (3612 - 4096) + 2048) >> 12) - in11;
        t11a = ((in13 * (3920 - 4096) - in3 * 1189 + 2048) >> 12) + in13;
        t12a = ((in13 * 1189 + in3 * (3920 - 4096) + 2048) >> 12) + in3;
        t13a = ((in5 * (3612 - 4096) + in11 * 1931 + 2048) >> 12) + in5;
        t14a = (in9 * 1299 + in7 * 1583 + 1024) >> 11;
        t15a = ((in1 * (4076 - 4096) + in15 * 401 + 2048) >> 12) + in1;
    }
    let t8 = clip(t8a + t9a);
    let t9 = clip(t8a - t9a);
    let t10 = clip(t11a - t10a);
    let t11 = clip(t11a + t10a);
    let t12 = clip(t12a + t13a);
    let t13 = clip(t12a - t13a);
    let t14 = clip(t15a - t14a);
    let t15 = clip(t15a + t14a);

    let t9a = ((t14 * 1567 - t9 * (3784 - 4096) + 2048) >> 12) - t9;
    let t14a = ((t14 * (3784 - 4096) + t9 * 1567 + 2048) >> 12) + t14;
    let t10a = ((-(t13 * (3784 - 4096) + t10 * 1567) + 2048) >> 12) - t13;
    let t13a = ((t13 * 1567 - t10 * (3784 - 4096) + 2048) >> 12) - t10;

    let t8a = clip(t8 + t11);
    let t9 = clip(t9a + t10a);
    let t10 = clip(t9a - t10a);
    let t11a = clip(t8 - t11);
    let t12a = clip(t15 - t12);
    let t13 = clip(t14a - t13a);
    let t14 = clip(t14a + t13a);
    let t15a = clip(t15 + t12);

    let t10a = ((t13 - t10) * 181 + 128) >> 8;
    let t13a = ((t13 + t10) * 181 + 128) >> 8;
    let t11 = ((t12a - t11a) * 181 + 128) >> 8;
    let t12 = ((t12a + t11a) * 181 + 128) >> 8;

    let (t0, t1, t2, t3) = (c[0], c[2 * stride], c[4 * stride], c[6 * stride]);
    let (t4, t5, t6, t7) = (c[8 * stride], c[10 * stride], c[12 * stride], c[14 * stride]);
    c[0] = clip(t0 + t15a);
    c[stride] = clip(t1 + t14);
    c[2 * stride] = clip(t2 + t13a);
    c[3 * stride] = clip(t3 + t12);
    c[4 * stride] = clip(t4 + t11);
    c[5 * stride] = clip(t5 + t10a);
    c[6 * stride] = clip(t6 + t9);
    c[7 * stride] = clip(t7 + t8a);
    c[8 * stride] = clip(t7 - t8a);
    c[9 * stride] = clip(t6 - t9);
    c[10 * stride] = clip(t5 - t10a);
    c[11 * stride] = clip(t4 - t11);
    c[12 * stride] = clip(t3 - t12);
    c[13 * stride] = clip(t2 - t13a);
    c[14 * stride] = clip(t1 - t14);
    c[15 * stride] = clip(t0 - t15a);
}

pub(crate) fn inv_dct16_1d(c: &mut [i32], stride: usize, min: i32, max: i32) {
    inv_dct16_1d_internal(c, stride, min, max, false);
}

pub(crate) fn inv_wht4_1d(c: &mut [i32], stride: usize) {
    let (in0, in1) = (c[0], c[stride]);
    let (in2, in3) = (c[2 * stride], c[3 * stride]);
    let t0 = in0 + in1;
    let t2 = in2 - in3;
    let t4 = (t0 - t2) >> 1;
    let t3 = t4 - in3;
    let t1 = t4 - in1;
    c[0] = t0 - t3;
    c[stride] = t3;
    c[2 * stride] = t1;
    c[3 * stride] = t2 + t1;
}

#[inline(never)]
fn inv_adst4_1d_internal(c: &mut [i32], stride: usize) {
    let (in0, in1, in2, in3) = (c[0], c[stride], c[2 * stride], c[3 * stride]);
    c[0] = ((1321 * in0 + (3803 - 4096) * in2 + (2482 - 4096) * in3 + (3344 - 4096) * in1 + 2048) >> 12)
        + in2
        + in3
        + in1;
    c[stride] = (((2482 - 4096) * in0 - 1321 * in2 - (3803 - 4096) * in3 + (3344 - 4096) * in1 + 2048) >> 12)
        + in0
        - in3
        + in1;
    c[2 * stride] = (209 * (in0 - in2 + in3) + 128) >> 8;
    c[3 * stride] = (((3803 - 4096) * in0 + (2482 - 4096) * in2 - 1321 * in3 - (3344 - 4096) * in1 + 2048) >> 12)
        + in0
        + in2
        - in1;
}

pub(crate) fn inv_adst4_1d(c: &mut [i32], stride: usize, _min: i32, _max: i32) {
    inv_adst4_1d_internal(c, stride);
}

#[inline(never)]
pub(crate) fn inv_txfm_add<T: Transform>(dst: &mut [u8], stride: usize, coeff: &mut [i16], eob: usize, tmp: &mut [i32; TMP]) {
    let (w, h) = (T::W, T::H);
    let is_rect2 = w * 2 == h || h * 2 == w;
    let rnd = (1 << T::SHIFT) >> 1;
    if eob < T::HAS_DCONLY as usize {
        let mut dc = coeff[0] as i32;
        coeff[0] = 0;
        if is_rect2 {
            dc = (dc * 181 + 128) >> 8;
        }
        dc = (dc * 181 + 128) >> 8;
        dc = (dc + rnd) >> T::SHIFT;
        dc = (dc * 181 + 128 + 2048) >> 12;
        for y in 0..h {
            for d in &mut dst[y * stride..][..w] {
                *d = iclip_u8(*d as i32 + dc) as u8;
            }
        }
        return;
    }
    let (sh, sw) = (h.min(32), w.min(32));
    let coeff = &mut coeff[..sw * sh];
    let row_clip_min = i16::MIN as i32;
    let col_clip_min = i16::MIN as i32;
    let row_clip_max = !row_clip_min;
    let col_clip_max = !col_clip_min;
    let tmp = &mut tmp[..w * sh];
    let last_nonzero_col = T::LAST_NONZERO_COL_FROM_EOB[eob] as usize;
    assert!(last_nonzero_col < sh);
    let (filled, zeroed) = tmp.split_at_mut((last_nonzero_col + 1) * w);
    for (y, c) in filled.chunks_exact_mut(w).enumerate() {
        if is_rect2 {
            for (x, c) in c[..sw].iter_mut().enumerate() {
                *c = (coeff[y + x * sh] as i32 * 181 + 128) >> 8;
            }
        } else {
            for (x, c) in c[..sw].iter_mut().enumerate() {
                *c = coeff[y + x * sh] as i32;
            }
        }
        T::FIRST(c, 1, row_clip_min, row_clip_max);
    }
    zeroed.fill(0);
    coeff.fill(0);
    for t in tmp.iter_mut() {
        *t = iclip((*t + rnd) >> T::SHIFT, col_clip_min, col_clip_max);
    }
    for x in 0..w {
        T::SECOND(&mut tmp[x..], w, col_clip_min, col_clip_max);
    }
    for (y, c) in tmp.chunks_exact(w).enumerate() {
        for (d, &c) in dst[y * stride..][..w].iter_mut().zip(c) {
            *d = iclip_u8(*d as i32 + ((c + 8) >> 4)) as u8;
        }
    }
}

pub(crate) const TMP: usize = 16 * 16;
const AREA: usize = 16 * 16;

pub(crate) type Kernel = fn(&mut [u8], usize, &mut [i16], usize, &mut [i32; TMP]);

pub(crate) fn run(kernel: Kernel, w: usize, h: usize, calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut blocks = vec![[0u8; AREA]; SETS];
    let mut coefficients = vec![[0i16; AREA]; SETS];
    for (block, coeff) in blocks.iter_mut().zip(coefficients.iter_mut()) {
        for p in &mut block[..w * h] {
            *p = (draw.next() % 256) as u8;
        }
        for c in &mut coeff[..w * h] {
            *c = (draw.next() % 128 - 64) as i16;
        }
    }
    let kernel = black_box(kernel);
    let mut tmp = [0i32; TMP];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut blocks[s], w, &mut coefficients[s], w * h - 1, &mut tmp);
    }
    let mut fold = Fold::new();
    for block in &blocks {
        for &v in &block[..w * h] {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
