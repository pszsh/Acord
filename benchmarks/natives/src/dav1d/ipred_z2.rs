use super::ipred::{self, Z_ANGLES};
use super::tables::DR_INTRA_DERIVATIVE;
use super::Draw;

const TOPLEFT: usize = 64;

ipred::edge_filters!();

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_z2(
    dst: &mut [u8],
    stride: usize,
    edges: &[u8],
    tl: usize,
    width: usize,
    height: usize,
    angle: i32,
    max_width: usize,
    max_height: usize,
) {
    let is_sm = (angle >> 9) & 0x1 != 0;
    let enable_intra_edge_filter = angle >> 10 != 0;
    let angle = angle & 511;
    assert!(angle > 90 && angle < 180);
    let (w, h) = (width as i32, height as i32);
    let mut dy = DR_INTRA_DERIVATIVE[((angle - 90) >> 1) as usize] as i32;
    let mut dx = DR_INTRA_DERIVATIVE[((180 - angle) >> 1) as usize] as i32;
    let upsample_left = enable_intra_edge_filter && get_upsample(w + h, 180 - angle, is_sm);
    let upsample_above = enable_intra_edge_filter && get_upsample(w + h, angle - 90, is_sm);
    let mut edge = [0u8; 64 + 64 + 1];
    if upsample_above {
        upsample_edge(&mut edge[TOPLEFT..], w + 1, &edges[tl..][..width + 1], 0);
        dx <<= 1;
    } else {
        let filter_strength = if enable_intra_edge_filter { get_filter_strength(w + h, angle - 90, is_sm) } else { 0 };
        if filter_strength != 0 {
            filter_edge(&mut edge[TOPLEFT + 1..], w, 0, max_width as i32, &edges[tl..][..width + 1], -1, filter_strength);
        } else {
            edge[TOPLEFT + 1..][..width].copy_from_slice(&edges[tl + 1..][..width]);
        }
    }
    if upsample_left {
        upsample_edge(&mut edge[TOPLEFT - 2 * height..], h + 1, &edges[tl - height..][..height + 1], 0);
        dy <<= 1;
    } else {
        let filter_strength = if enable_intra_edge_filter { get_filter_strength(w + h, 180 - angle, is_sm) } else { 0 };
        if filter_strength != 0 {
            filter_edge(&mut edge[TOPLEFT - height..], h, h - max_height as i32, h, &edges[tl - height..][..height + 1], 0, filter_strength);
        } else {
            edge[TOPLEFT - height..TOPLEFT].copy_from_slice(&edges[tl - height..tl]);
        }
    }
    edge[TOPLEFT] = edges[tl];
    let base_inc_x = 1 + upsample_above as usize;
    let left = TOPLEFT as i32 - (1 + upsample_left as i32);
    let top = &edge[TOPLEFT..];
    let mut xpos = ((1 + upsample_above as i32) << 6) - dx;
    for y in 0..height {
        let base_x = xpos >> 6;
        let frac_x = xpos & 0x3E;
        let dst = &mut dst[y * stride..][..width];
        let split = if base_x >= 0 { 0 } else { ((-base_x) as usize).div_ceil(base_inc_x).min(width) };
        let (from_left, from_top) = dst.split_at_mut(split);
        let mut ypos = ((y as i32) << (6 + upsample_left as i32)) - dy;
        for d in from_left {
            let base_y = ypos >> 6;
            assert!(base_y >= -(1 + upsample_left as i32));
            let frac_y = ypos & 0x3E;
            let at = (left - base_y) as usize;
            *d = ((edge[at] as i32 * (64 - frac_y) + edge[at - 1] as i32 * frac_y + 32) >> 6) as u8;
            ypos -= dy;
        }
        if let Some(last) = from_top.len().checked_sub(1) {
            let start = (base_x + (base_inc_x * split) as i32) as usize;
            let row = &top[start..][..last * base_inc_x + 2];
            let blend = |a: u8, b: u8| ((a as i32 * (64 - frac_x) + b as i32 * frac_x + 32) >> 6) as u8;
            match upsample_above {
                false => from_top.iter_mut().zip(row.windows(2)).for_each(|(d, p)| *d = blend(p[0], p[1])),
                true => from_top.iter_mut().zip(row.as_chunks::<2>().0).for_each(|(d, p)| *d = blend(p[0], p[1])),
            }
        }
        xpos -= dx;
    }
}

fn z2_angle(draw: &mut Draw) -> i32 {
    let angle = 90 + Z_ANGLES[(draw.next() % 27) as usize];
    angle | (draw.next() & 0x600)
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_z2, z2_angle, calls)
}
