use super::ipred::{self, Z_ANGLES};
use super::tables::DR_INTRA_DERIVATIVE;
use super::Draw;

ipred::edge_filters!();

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
