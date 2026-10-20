use super::ipred;

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_paeth(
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
    let topleft = edges[tl] as i32;
    let top = &edges[tl + 1..][..width];
    for y in 0..height {
        let left = edges[tl - (y + 1)] as i32;
        let dst = &mut dst[y * stride..][..width];
        for (d, &top) in dst.iter_mut().zip(top) {
            let top = top as i32;
            let base = left + top - topleft;
            let ldiff = (left - base).abs();
            let tdiff = (top - base).abs();
            let tldiff = (topleft - base).abs();
            *d = if ldiff <= tdiff && ldiff <= tldiff {
                left
            } else if tdiff <= tldiff {
                top
            } else {
                topleft
            } as u8;
        }
    }
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_paeth, ipred::no_angle, calls)
}
