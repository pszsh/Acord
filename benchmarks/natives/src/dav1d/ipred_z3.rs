use super::ipred::{self, Z_ANGLES};
use super::tables::DR_INTRA_DERIVATIVE;
use super::Draw;

ipred::edge_filters!();

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_z3(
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
    assert!(angle > 180);
    let (w, h) = (width as i32, height as i32);
    let mut dy = DR_INTRA_DERIVATIVE[((270 - angle) >> 1) as usize] as usize;
    let mut left_out = [0u8; 64 + 64];
    let from = (w - h).max(0);
    let input = &edges[tl - (w + h) as usize + from as usize..][..(w + h + 1 - from) as usize];
    let upsample_left = enable_intra_edge_filter && get_upsample(w + h, angle - 180, is_sm);
    let (left, max_base_y) = if upsample_left {
        upsample_edge(&mut left_out, w + h, input, from);
        dy <<= 1;
        (&left_out[..], 2 * (width + height) - 2)
    } else {
        let filter_strength = if enable_intra_edge_filter { get_filter_strength(w + h, angle - 180, is_sm) } else { 0 };
        if filter_strength != 0 {
            filter_edge(&mut left_out, w + h, 0, w + h, input, from, filter_strength);
            (&left_out[..], width + height - 1)
        } else {
            let max_base_y = height + width.min(height) - 1;
            (&edges[tl - 1 - max_base_y..], max_base_y)
        }
    };
    let left = &left[..=max_base_y];
    let base_inc = 1 + upsample_left as usize;
    let mut ypos = dy;
    for x in 0..width {
        let frac = (ypos & 0x3E) as i32;
        let mut base = ypos >> 6;
        let mut y = 0;
        while y < height {
            if base < max_base_y {
                let at = max_base_y - base;
                let v = left[at] as i32 * (64 - frac) + left[at - 1] as i32 * frac;
                dst[y * stride + x] = ((v + 32) >> 6) as u8;
            } else {
                let fill = left[0];
                while y < height {
                    dst[y * stride + x] = fill;
                    y += 1;
                }
                break;
            }
            y += 1;
            base += base_inc;
        }
        ypos += dy;
    }
}

fn z3_angle(draw: &mut Draw) -> i32 {
    let angle = 180 + Z_ANGLES[(draw.next() % 27) as usize];
    angle | (draw.next() & 0x600)
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_z3, z3_angle, calls)
}
