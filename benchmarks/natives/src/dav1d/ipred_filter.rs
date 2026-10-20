use super::tables::FILTER_INTRA_TAPS;
use super::{iclip_u8, ipred, Draw};

fn filter_fn(filter: &[i8; 64], at: usize, p: [i32; 7]) -> i32 {
    filter[at] as i32 * p[0]
        + filter[at + 8] as i32 * p[1]
        + filter[at + 16] as i32 * p[2]
        + filter[at + 24] as i32 * p[3]
        + filter[at + 32] as i32 * p[4]
        + filter[at + 40] as i32 * p[5]
        + filter[at + 48] as i32 * p[6]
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
        let (upper_row, lower_row) = rows.split_at_mut(stride);
        let (upper_row, lower_row) = (&mut upper_row[..width], &mut lower_row[..width]);
        let (mut corner, mut left, mut left_below) = (topleft, left_pair[1], left_pair[0]);
        let blocks = upper_row.as_chunks_mut::<4>().0.iter_mut().zip(lower_row.as_chunks_mut::<4>().0);
        for ((upper, lower), top) in blocks.zip(top.as_chunks::<4>().0) {
            let p = [
                i32::from(corner),
                i32::from(top[0]),
                i32::from(top[1]),
                i32::from(top[2]),
                i32::from(top[3]),
                i32::from(left),
                i32::from(left_below),
            ];
            for (yy, row) in [&mut *upper, &mut *lower].into_iter().enumerate() {
                for (xx, px) in row.iter_mut().enumerate() {
                    *px = iclip_u8((filter_fn(filter, yy * 4 + xx, p) + 8) >> 4) as u8;
                }
            }
            corner = top[3];
            (left, left_below) = (upper[3], lower[3]);
        }
        topleft = left_pair[0];
        top = lower_row;
    }
}

fn filter_index(draw: &mut Draw) -> i32 {
    let index = draw.next() % 5;
    index | (draw.next() & !511)
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_filter, filter_index, calls)
}
