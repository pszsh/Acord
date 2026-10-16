use super::tables::FILTER_INTRA_TAPS;
use super::{iclip_u8, ipred, Draw};

fn filter_fn(flt_ptr: &[i8], p: [i32; 7]) -> i32 {
    flt_ptr[0] as i32 * p[0]
        + flt_ptr[8] as i32 * p[1]
        + flt_ptr[16] as i32 * p[2]
        + flt_ptr[24] as i32 * p[3]
        + flt_ptr[32] as i32 * p[4]
        + flt_ptr[40] as i32 * p[5]
        + flt_ptr[48] as i32 * p[6]
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_filter(
    dst: &mut [u8],
    stride: usize,
    edges: &[u8],
    tl: usize,
    width: usize,
    height: usize,
    filt_idx: i32,
    _max_width: usize,
    _max_height: usize,
) {
    let filt_idx = filt_idx & 511;
    assert!(filt_idx < 5);
    let filter = &FILTER_INTRA_TAPS[filt_idx as usize];
    let mut topleft = edges[tl];
    let mut top = &edges[tl + 1..][..width];
    let pairs = dst[..height * stride].chunks_exact_mut(2 * stride);
    for (rows, left_pair) in pairs.zip(edges[tl - height..tl].rchunks_exact(2)) {
        let (upper, lower) = rows.split_at_mut(stride);
        let (upper, lower) = (&mut upper[..width], &mut lower[..width]);
        let (mut corner, mut left, mut left_below) = (topleft, left_pair[1], left_pair[0]);
        let blocks = upper.chunks_exact_mut(4).zip(lower.chunks_exact_mut(4));
        for ((upper, lower), top) in blocks.zip(top.chunks_exact(4)) {
            let p = [
                i32::from(corner),
                i32::from(top[0]),
                i32::from(top[1]),
                i32::from(top[2]),
                i32::from(top[3]),
                i32::from(left),
                i32::from(left_below),
            ];
            let mut flt_ptr = &filter[..];
            for row in [&mut *upper, &mut *lower] {
                for xx in row {
                    *xx = iclip_u8((filter_fn(flt_ptr, p) + 8) >> 4) as u8;
                    flt_ptr = &flt_ptr[1..];
                }
            }
            corner = top[3];
            (left, left_below) = (upper[3], lower[3]);
        }
        topleft = left_pair[0];
        top = lower;
    }
}

fn filter_index(draw: &mut Draw) -> i32 {
    let index = draw.next() % 5;
    index | (draw.next() & !511)
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_filter, filter_index, calls)
}
