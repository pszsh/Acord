use super::Draw;

pub(crate) const CDEF_HAVE_LEFT: u32 = 1 << 0;
pub(crate) const CDEF_HAVE_RIGHT: u32 = 1 << 1;
pub(crate) const CDEF_HAVE_TOP: u32 = 1 << 2;
pub(crate) const CDEF_HAVE_BOTTOM: u32 = 1 << 3;

pub(crate) fn init_tmp(buf: &mut [u8], bitdepth_max: i32, draw: &mut Draw) {
    let fill_type = draw.next() & 7;
    for p in buf {
        *p = match fill_type {
            0 => draw.next() & 1,
            1 => bitdepth_max - (draw.next() & 1),
            _ => draw.next() & bitdepth_max,
        } as u8;
    }
}

pub(crate) fn ulog2(v: u32) -> i32 {
    31 ^ v.leading_zeros() as i32
}

pub(crate) fn apply_sign(v: i32, s: i32) -> i32 {
    if s < 0 {
        -v
    } else {
        v
    }
}
