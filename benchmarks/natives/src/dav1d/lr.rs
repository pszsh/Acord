use super::Draw;

pub(crate) const LR_HAVE_LEFT: u32 = 1 << 0;
pub(crate) const LR_HAVE_RIGHT: u32 = 1 << 1;
pub(crate) const LR_HAVE_TOP: u32 = 1 << 2;
pub(crate) const LR_HAVE_BOTTOM: u32 = 1 << 3;

pub(crate) const LR_W: usize = 256;
pub(crate) const LR_H: usize = 64;
pub(crate) const LR_STRIDE: usize = LR_W + 8;

pub(crate) fn init_tmp(buf: &mut [u8], stride: usize, w: usize, h: usize, bitdepth_max: i32, draw: &mut Draw) {
    let noise_mask = bitdepth_max >> 4;
    let x_off = draw.next() & 7;
    let y_off = draw.next() & 7;
    for y in 0..h {
        for (x, b) in buf[y * stride..][..w].iter_mut().enumerate() {
            let pattern = if ((x as i32 + x_off) ^ (y as i32 + y_off)) & 8 != 0 { bitdepth_max } else { 0 };
            *b = (pattern ^ (draw.next() & noise_mask)) as u8;
        }
    }
}
