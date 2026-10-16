use super::ipred;
use super::tables::SM_WEIGHTS;

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_smooth(
    dst: &mut [u8],
    stride: usize,
    edges: &[u8],
    tl: usize,
    width: usize,
    height: usize,
    _angle: i32,
    _max_width: usize,
    _max_height: usize,
) {
    let weights_hor = &SM_WEIGHTS[width..][..width];
    let weights_ver = &SM_WEIGHTS[height..][..height];
    let right = edges[tl + width] as i32;
    let bottom = edges[tl - height] as i32;
    let top = &edges[tl + 1..][..width];
    for (y, &wv) in weights_ver.iter().enumerate() {
        let left = edges[tl - (1 + y)] as i32;
        let wv = wv as i32;
        let dst = &mut dst[y * stride..][..width];
        for ((d, &top), &wh) in dst.iter_mut().zip(top).zip(weights_hor) {
            let wh = wh as i32;
            let pred = wv * top as i32 + (256 - wv) * bottom + wh * left + (256 - wh) * right;
            *d = ((pred + 256) >> 9) as u8;
        }
    }
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_smooth, ipred::no_angle, calls)
}
