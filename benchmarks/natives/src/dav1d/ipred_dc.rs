use super::ipred;

ipred::dc_gen_fn!();

#[inline(never)]
fn splat_dc(dst: &mut [u8], stride: usize, width: usize, height: usize, dc: u32) {
    assert!(dc <= 0xff);
    if width > 4 {
        let dc_n = (dc as u64 * 0x0101010101010101).to_ne_bytes();
        for y in 0..height {
            for x in dst[y * stride..][..width].chunks_exact_mut(dc_n.len()) {
                x.copy_from_slice(&dc_n);
            }
        }
    } else {
        let dc_n = (dc * 0x01010101).to_ne_bytes();
        for y in 0..height {
            for x in dst[y * stride..][..width].chunks_exact_mut(dc_n.len()) {
                x.copy_from_slice(&dc_n);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ipred_dc(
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
    splat_dc(dst, stride, width, height, dc_gen(edges, tl, width, height));
}

pub(crate) fn run(calls: usize) -> Vec<u8> {
    ipred::run(ipred_dc, ipred::no_angle, calls)
}
