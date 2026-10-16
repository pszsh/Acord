pub(crate) mod avg;
mod cdef;
pub(crate) mod cdef_dir;
pub(crate) mod cdef_filter_8x8;
pub(crate) mod emu_edge;
pub(crate) mod gen_grain_y_ar3;
mod ipred;
pub(crate) mod ipred_dc;
pub(crate) mod ipred_filter;
pub(crate) mod ipred_paeth;
pub(crate) mod ipred_smooth;
pub(crate) mod ipred_z1;
mod itx;
pub(crate) mod itx_adst_adst_4x4;
pub(crate) mod itx_dct_dct_8x8;
pub(crate) mod lpf_h_sb_y;
pub(crate) mod mask;
pub(crate) mod mc_8tap;
pub(crate) mod mc_bilinear;
pub(crate) mod msac_symbol_adapt16;
mod tables;
pub(crate) mod w_avg;
pub(crate) mod warp;
pub(crate) mod wiener_7tap;

macro_rules! from_c {
    ($($wrapper:ident = $symbol:ident),* $(,)?) => {
        unsafe extern "C" {
            $(fn $symbol(calls: i32) -> u32;)*
        }
        $(pub(crate) fn $wrapper(calls: usize) -> Vec<u8> {
            shown(unsafe { $symbol(calls as i32) })
        })*
    };
}

from_c!(
    avg_c = avg_run,
    w_avg_c = w_avg_run,
    mask_c = mask_run,
    mc_8tap_c = mc_8tap_run,
    mc_bilinear_c = mc_bilinear_run,
    warp_c = warp_run,
    emu_edge_c = emu_edge_run,
    ipred_dc_c = ipred_dc_run,
    ipred_paeth_c = ipred_paeth_run,
    ipred_smooth_c = ipred_smooth_run,
    ipred_z1_c = ipred_z1_run,
    ipred_filter_c = ipred_filter_run,
    itx_dct_dct_8x8_c = itx_dct_dct_8x8_run,
    itx_adst_adst_4x4_c = itx_adst_adst_4x4_run,
    lpf_h_sb_y_c = lpf_h_sb_y_run,
    cdef_dir_c = cdef_dir_run,
    cdef_filter_8x8_c = cdef_filter_8x8_run,
    wiener_7tap_c = wiener_7tap_run,
    msac_symbol_adapt16_c = msac_symbol_adapt16_run,
    gen_grain_y_ar3_c = gen_grain_y_ar3_run,
);

fn shown(sum: u32) -> Vec<u8> {
    format!("{sum}\n").into_bytes()
}

pub(crate) const SETS: usize = 64;

pub(crate) struct Draw(i32);

impl Draw {
    pub(crate) fn new() -> Self {
        Draw(42)
    }

    pub(crate) fn next(&mut self) -> i32 {
        self.0 = (self.0 * 3877 + 29573) % 139968;
        self.0
    }
}

pub(crate) struct Fold(u32);

impl Fold {
    pub(crate) fn new() -> Self {
        Fold(0)
    }

    pub(crate) fn add(&mut self, v: i32) {
        self.0 = self.0.wrapping_mul(31).wrapping_add(v as u32) & 0x7fffffff;
    }

    pub(crate) fn shown(&self) -> Vec<u8> {
        shown(self.0)
    }
}

pub(crate) fn iclip(v: i32, min: i32, max: i32) -> i32 {
    debug_assert!(min <= max);
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

pub(crate) fn iclip_u8(v: i32) -> i32 {
    v.clamp(0, 255)
}
