use super::{iclip_u8, Draw};

pub(crate) struct Av1FilterLut {
    pub(crate) e: [u8; 64],
    pub(crate) i: [u8; 64],
}

macro_rules! loop_filter_fn {
    () => {
        #[allow(clippy::too_many_arguments)]
        #[inline(never)]
        fn loop_filter<const WD: i32>(dst: &mut [u8], at: usize, e: i32, i: i32, h: i32, stridea: usize, strideb: usize) {
            let wd = WD;
            let reach = if WD >= 16 { 7 } else if WD >= 8 { 4 } else if WD >= 6 { 3 } else { 2 };
            let bitdepth_min_8 = 0;
            let f = 1 << bitdepth_min_8;
            let e = e << bitdepth_min_8;
            let i = i << bitdepth_min_8;
            let h = h << bitdepth_min_8;
            for row in 0..4 {
                let at = at + row * stridea;
                let dst = &mut dst[at - reach * strideb..][..(2 * reach - 1) * strideb + 1];
                let ix = |k: isize| (reach as isize + k) as usize * strideb;
                let (mut p6, mut p5, mut p4, mut p3, mut p2) = (0, 0, 0, 0, 0);
                let (p1, p0) = (dst[ix(-2)] as i32, dst[ix(-1)] as i32);
                let (q0, q1) = (dst[ix(0)] as i32, dst[ix(1)] as i32);
                let (mut q2, mut q3, mut q4, mut q5, mut q6) = (0, 0, 0, 0, 0);
                let mut fm = (p1 - p0).abs() <= i && (q1 - q0).abs() <= i && (p0 - q0).abs() * 2 + ((p1 - q1).abs() >> 1) <= e;
                if wd > 4 {
                    p2 = dst[ix(-3)] as i32;
                    q2 = dst[ix(2)] as i32;
                    fm &= (p2 - p1).abs() <= i && (q2 - q1).abs() <= i;
                    if wd > 6 {
                        p3 = dst[ix(-4)] as i32;
                        q3 = dst[ix(3)] as i32;
                        fm &= (p3 - p2).abs() <= i && (q3 - q2).abs() <= i;
                    }
                }
                if !fm {
                    continue;
                }
                let mut flat8out = false;
                if wd >= 16 {
                    p6 = dst[ix(-7)] as i32;
                    p5 = dst[ix(-6)] as i32;
                    p4 = dst[ix(-5)] as i32;
                    q4 = dst[ix(4)] as i32;
                    q5 = dst[ix(5)] as i32;
                    q6 = dst[ix(6)] as i32;
                    flat8out = (p6 - p0).abs() <= f
                        && (p5 - p0).abs() <= f
                        && (p4 - p0).abs() <= f
                        && (q4 - q0).abs() <= f
                        && (q5 - q0).abs() <= f
                        && (q6 - q0).abs() <= f;
                }
                let mut flat8in = false;
                if wd >= 6 {
                    flat8in = (p2 - p0).abs() <= f && (p1 - p0).abs() <= f && (q1 - q0).abs() <= f && (q2 - q0).abs() <= f;
                }
                if wd >= 8 {
                    flat8in &= (p3 - p0).abs() <= f && (q3 - q0).abs() <= f;
                }
                if wd >= 16 && (flat8out & flat8in) {
                    dst[ix(-6)] = ((p6 + p6 + p6 + p6 + p6 + p6 * 2 + p5 * 2 + p4 * 2 + p3 + p2 + p1 + p0 + q0 + 8) >> 4) as u8;
                    dst[ix(-5)] = ((p6 + p6 + p6 + p6 + p6 + p5 * 2 + p4 * 2 + p3 * 2 + p2 + p1 + p0 + q0 + q1 + 8) >> 4) as u8;
                    dst[ix(-4)] = ((p6 + p6 + p6 + p6 + p5 + p4 * 2 + p3 * 2 + p2 * 2 + p1 + p0 + q0 + q1 + q2 + 8) >> 4) as u8;
                    dst[ix(-3)] = ((p6 + p6 + p6 + p5 + p4 + p3 * 2 + p2 * 2 + p1 * 2 + p0 + q0 + q1 + q2 + q3 + 8) >> 4) as u8;
                    dst[ix(-2)] = ((p6 + p6 + p5 + p4 + p3 + p2 * 2 + p1 * 2 + p0 * 2 + q0 + q1 + q2 + q3 + q4 + 8) >> 4) as u8;
                    dst[ix(-1)] = ((p6 + p5 + p4 + p3 + p2 + p1 * 2 + p0 * 2 + q0 * 2 + q1 + q2 + q3 + q4 + q5 + 8) >> 4) as u8;
                    dst[ix(0)] = ((p5 + p4 + p3 + p2 + p1 + p0 * 2 + q0 * 2 + q1 * 2 + q2 + q3 + q4 + q5 + q6 + 8) >> 4) as u8;
                    dst[ix(1)] = ((p4 + p3 + p2 + p1 + p0 + q0 * 2 + q1 * 2 + q2 * 2 + q3 + q4 + q5 + q6 + q6 + 8) >> 4) as u8;
                    dst[ix(2)] = ((p3 + p2 + p1 + p0 + q0 + q1 * 2 + q2 * 2 + q3 * 2 + q4 + q5 + q6 + q6 + q6 + 8) >> 4) as u8;
                    dst[ix(3)] = ((p2 + p1 + p0 + q0 + q1 + q2 * 2 + q3 * 2 + q4 * 2 + q5 + q6 + q6 + q6 + q6 + 8) >> 4) as u8;
                    dst[ix(4)] = ((p1 + p0 + q0 + q1 + q2 + q3 * 2 + q4 * 2 + q5 * 2 + q6 + q6 + q6 + q6 + q6 + 8) >> 4) as u8;
                    dst[ix(5)] = ((p0 + q0 + q1 + q2 + q3 + q4 * 2 + q5 * 2 + q6 * 2 + q6 + q6 + q6 + q6 + q6 + 8) >> 4) as u8;
                } else if wd >= 8 && flat8in {
                    dst[ix(-3)] = ((p3 + p3 + p3 + 2 * p2 + p1 + p0 + q0 + 4) >> 3) as u8;
                    dst[ix(-2)] = ((p3 + p3 + p2 + 2 * p1 + p0 + q0 + q1 + 4) >> 3) as u8;
                    dst[ix(-1)] = ((p3 + p2 + p1 + 2 * p0 + q0 + q1 + q2 + 4) >> 3) as u8;
                    dst[ix(0)] = ((p2 + p1 + p0 + 2 * q0 + q1 + q2 + q3 + 4) >> 3) as u8;
                    dst[ix(1)] = ((p1 + p0 + q0 + 2 * q1 + q2 + q3 + q3 + 4) >> 3) as u8;
                    dst[ix(2)] = ((p0 + q0 + q1 + 2 * q2 + q3 + q3 + q3 + 4) >> 3) as u8;
                } else if wd == 6 && flat8in {
                    dst[ix(-2)] = ((p2 + 2 * p2 + 2 * p1 + 2 * p0 + q0 + 4) >> 3) as u8;
                    dst[ix(-1)] = ((p2 + 2 * p1 + 2 * p0 + 2 * q0 + q1 + 4) >> 3) as u8;
                    dst[ix(0)] = ((p1 + 2 * p0 + 2 * q0 + 2 * q1 + q2 + 4) >> 3) as u8;
                    dst[ix(1)] = ((p0 + 2 * q0 + 2 * q1 + 2 * q2 + q2 + 4) >> 3) as u8;
                } else {
                    let hev = (p1 - p0).abs() > h || (q1 - q0).abs() > h;
                    let iclip_diff = |v: i32| $crate::dav1d::iclip(v, -128 * (1 << bitdepth_min_8), 128 * (1 << bitdepth_min_8) - 1);
                    if hev {
                        let mut f = iclip_diff(p1 - q1);
                        f = iclip_diff(3 * (q0 - p0) + f);
                        let f1 = (f + 4).min((128 << bitdepth_min_8) - 1) >> 3;
                        let f2 = (f + 3).min((128 << bitdepth_min_8) - 1) >> 3;
                        dst[ix(-1)] = $crate::dav1d::iclip_u8(p0 + f2) as u8;
                        dst[ix(0)] = $crate::dav1d::iclip_u8(q0 - f1) as u8;
                    } else {
                        let f = iclip_diff(3 * (q0 - p0));
                        let f1 = (f + 4).min((128 << bitdepth_min_8) - 1) >> 3;
                        let f2 = (f + 3).min((128 << bitdepth_min_8) - 1) >> 3;
                        dst[ix(-1)] = $crate::dav1d::iclip_u8(p0 + f2) as u8;
                        dst[ix(0)] = $crate::dav1d::iclip_u8(q0 - f1) as u8;
                        let f = (f1 + 1) >> 1;
                        dst[ix(-2)] = $crate::dav1d::iclip_u8(p1 + f) as u8;
                        dst[ix(1)] = $crate::dav1d::iclip_u8(q1 - f) as u8;
                    }
                }
            }
        }
    };
}

pub(crate) use loop_filter_fn;

pub(crate) fn init_lpf_border(dst: &mut [u8], at: usize, stride: usize, e: i32, i: i32, bitdepth_max: i32, draw: &mut Draw) {
    let bitdepth_min_8 = 0;
    let f = 1 << bitdepth_min_8;
    let e = e << bitdepth_min_8;
    let i = i << bitdepth_min_8;
    let ix = |k: isize| at.wrapping_add_signed(k * stride as isize);
    let filter_type = draw.next() % 4;
    let edge_diff = draw.next() % ((e + 2) * 4) - 2 * (e + 2);
    match filter_type {
        0 => {
            for k in -8..8 {
                dst[ix(k)] = (draw.next() & bitdepth_max) as u8;
            }
        }
        1 => {
            dst[ix(-8)] = (draw.next() & bitdepth_max) as u8;
            dst[ix(7)] = (draw.next() & bitdepth_max) as u8;
            dst[ix(0)] = (draw.next() & bitdepth_max) as u8;
            dst[ix(-1)] = iclip_u8(dst[ix(0)] as i32 + edge_diff) as u8;
            for k in 1..7 {
                dst[ix(-(1 + k))] = iclip_u8(dst[ix(-1)] as i32 + draw.next() % (2 * (f + 1)) - (f + 1)) as u8;
                dst[ix(k)] = iclip_u8(dst[ix(0)] as i32 + draw.next() % (2 * (f + 1)) - (f + 1)) as u8;
            }
        }
        2 => {
            for k in 4..8 {
                dst[ix(-(1 + k))] = (draw.next() & bitdepth_max) as u8;
                dst[ix(k)] = (draw.next() & bitdepth_max) as u8;
            }
            dst[ix(0)] = (draw.next() & bitdepth_max) as u8;
            dst[ix(-1)] = iclip_u8(dst[ix(0)] as i32 + edge_diff) as u8;
            for k in 1..4 {
                dst[ix(-(1 + k))] = iclip_u8(dst[ix(-1)] as i32 + draw.next() % (2 * (f + 1)) - (f + 1)) as u8;
                dst[ix(k)] = iclip_u8(dst[ix(0)] as i32 + draw.next() % (2 * (f + 1)) - (f + 1)) as u8;
            }
        }
        _ => {
            for k in 4..8 {
                dst[ix(-(1 + k))] = (draw.next() & bitdepth_max) as u8;
                dst[ix(k)] = (draw.next() & bitdepth_max) as u8;
            }
            dst[ix(0)] = (draw.next() & bitdepth_max) as u8;
            dst[ix(-1)] = iclip_u8(dst[ix(0)] as i32 + edge_diff) as u8;
            for k in 1..4 {
                dst[ix(-(1 + k))] = iclip_u8(dst[ix(-k)] as i32 + draw.next() % (2 * (i + 1)) - (i + 1)) as u8;
                dst[ix(k)] = iclip_u8(dst[ix(k - 1)] as i32 + draw.next() % (2 * (i + 1)) - (i + 1)) as u8;
            }
        }
    }
}

pub(crate) fn init_lut(draw: &mut Draw) -> Av1FilterLut {
    let sharp = draw.next() & 7;
    let mut lut = Av1FilterLut { e: [0; 64], i: [0; 64] };
    for level in 0..64 {
        let mut limit = level;
        if sharp > 0 {
            limit >>= (sharp + 3) >> 2;
            limit = limit.min(9 - sharp);
        }
        limit = limit.max(1);
        lut.i[level as usize] = limit as u8;
        lut.e[level as usize] = (2 * (level + 2) + limit) as u8;
    }
    lut
}
