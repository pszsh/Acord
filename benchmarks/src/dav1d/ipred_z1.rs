use super::tables::DR_INTRA_DERIVATIVE;
use super::{iclip, iclip_u8, ipred, Draw};

const Z_ANGLES: [i32; 27] = [3, 6, 9, 14, 17, 20, 23, 26, 29, 32, 36, 39, 42, 45, 48, 51, 54, 58, 61, 64, 67, 70, 73, 76, 81, 84, 87];

#[inline(never)]
fn get_filter_strength(wh: i32, angle: i32, is_sm: bool) -> i32 {
    if is_sm {
        if wh <= 8 {
            if angle >= 64 {
                return 2;
            }
            if angle >= 40 {
                return 1;
            }
        } else if wh <= 16 {
            if angle >= 48 {
                return 2;
            }
            if angle >= 20 {
                return 1;
            }
        } else if wh <= 24 {
            if angle >= 4 {
                return 3;
            }
        } else {
            return 3;
        }
    } else if wh <= 8 {
        if angle >= 56 {
            return 1;
        }
    } else if wh <= 16 {
        if angle >= 40 {
            return 1;
        }
    } else if wh <= 24 {
        if angle >= 32 {
            return 3;
        }
        if angle >= 16 {
            return 2;
        }
        if angle >= 8 {
            return 1;
        }
    } else if wh <= 32 {
        if angle >= 32 {
            return 3;
        }
        if angle >= 4 {
            return 2;
        }
        return 1;
    } else {
        return 3;
    }
    0
}

fn at(input: &[u8], i: i32, from: i32) -> i32 {
    input[(iclip(i, from, from + input.len() as i32 - 1) - from) as usize] as i32
}

#[inline(never)]
fn filter_edge(out: &mut [u8], sz: i32, lim_from: i32, lim_to: i32, input: &[u8], from: i32, strength: i32) {
    const KERNEL: [[i32; 5]; 3] = [[0, 4, 8, 4, 0], [0, 5, 6, 5, 0], [2, 4, 4, 4, 2]];
    assert!(strength > 0);
    let mut i = 0;
    while i < sz.min(lim_from) {
        out[i as usize] = at(input, i, from) as u8;
        i += 1;
    }
    while i < lim_to.min(sz) {
        let mut s = 0;
        for (j, &k) in KERNEL[(strength - 1) as usize].iter().enumerate() {
            s += at(input, i - 2 + j as i32, from) * k;
        }
        out[i as usize] = ((s + 8) >> 4) as u8;
        i += 1;
    }
    while i < sz {
        out[i as usize] = at(input, i, from) as u8;
        i += 1;
    }
}

fn get_upsample(wh: i32, angle: i32, is_sm: bool) -> bool {
    angle < 40 && wh <= 16 >> is_sm as i32
}

#[inline(never)]
fn upsample_edge(out: &mut [u8], hsz: i32, input: &[u8], from: i32) {
    const KERNEL: [i32; 4] = [-1, 9, 9, -1];
    let mut i = 0;
    while i < hsz - 1 {
        out[(i * 2) as usize] = at(input, i, from) as u8;
        let mut s = 0;
        for (j, &k) in KERNEL.iter().enumerate() {
            s += at(input, i + j as i32 - 1, from) * k;
        }
        out[(i * 2 + 1) as usize] = iclip_u8((s + 8) >> 4) as u8;
        i += 1;
    }
    out[(i * 2) as usize] = at(input, i, from) as u8;
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_z1(
    dst: &mut [u8],
    stride: usize,
    edges: &[u8],
    tl: usize,
    width: usize,
    height: usize,
    angle: i32,
    _max_width: usize,
    _max_height: usize,
) {
    let is_sm = (angle >> 9) & 0x1 != 0;
    let enable_intra_edge_filter = angle >> 10 != 0;
    let angle = angle & 511;
    assert!(angle < 90);
    let (w, h) = (width as i32, height as i32);
    let mut dx = DR_INTRA_DERIVATIVE[(angle >> 1) as usize] as i32;
    let mut top_out = [0u8; 64 + 64];
    let edge = &edges[tl..][..(1 + w + w.min(h)) as usize];
    let upsample_above = enable_intra_edge_filter && get_upsample(w + h, 90 - angle, is_sm);
    let (top, max_base_x): (&[u8], i32) = if upsample_above {
        upsample_edge(&mut top_out, w + h, edge, -1);
        dx <<= 1;
        (&top_out, 2 * (w + h) - 2)
    } else {
        let filter_strength = if enable_intra_edge_filter { get_filter_strength(w + h, 90 - angle, is_sm) } else { 0 };
        if filter_strength != 0 {
            filter_edge(&mut top_out, w + h, 0, w + h, edge, -1, filter_strength);
            (&top_out, w + h - 1)
        } else {
            (&edges[tl + 1..], w + w.min(h) - 1)
        }
    };
    let max_base_x = max_base_x as usize;
    let top = &top[..=max_base_x];
    let base_inc = 1 + upsample_above as usize;
    let dx = dx as usize;
    let mut xpos = dx;
    for y in 0..height {
        let frac = (xpos & 0x3E) as i32;
        let dst = &mut dst[y * stride..][..width];
        let mut base = xpos >> 6;
        for x in 0..width {
            if base < max_base_x {
                let v = top[base] as i32 * (64 - frac) + top[base + 1] as i32 * frac;
                dst[x] = ((v + 32) >> 6) as u8;
            } else {
                dst[x..].fill(top[max_base_x]);
                break;
            }
            base += base_inc;
        }
        xpos += dx;
    }
}

fn z1_angle(draw: &mut Draw) -> i32 {
    let angle = Z_ANGLES[(draw.next() % 27) as usize];
    angle | (draw.next() & 0x600)
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_z1, z1_angle, calls)
}
