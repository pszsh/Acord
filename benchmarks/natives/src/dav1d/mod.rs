pub(crate) mod avg;
pub(crate) mod blend;
pub(crate) mod blend_h;
mod cdef;
pub(crate) mod cdef_dir;
pub(crate) mod cdef_filter_8x8;
pub(crate) mod cfl_ac_420;
pub(crate) mod emu_edge;
mod fg;
pub(crate) mod fguv_32x32xn_420;
pub(crate) mod fgy_32x32xn;
pub(crate) mod gen_grain_uv_ar3_420;
pub(crate) mod gen_grain_y_ar3;
mod ipred;
pub(crate) mod ipred_cfl;
pub(crate) mod ipred_dc;
pub(crate) mod ipred_filter;
pub(crate) mod ipred_paeth;
pub(crate) mod ipred_smooth;
pub(crate) mod ipred_z1;
pub(crate) mod ipred_z2;
pub(crate) mod ipred_z3;
mod itx;
pub(crate) mod itx_adst_adst_4x4;
pub(crate) mod itx_dct_dct_16x16;
pub(crate) mod itx_dct_dct_8x8;
pub(crate) mod itx_wht_wht_4x4;
pub(crate) mod load_tmvs;
mod lpf;
pub(crate) mod lpf_h_sb_y;
pub(crate) mod lpf_v_sb_uv;
mod lr;
pub(crate) mod mask;
pub(crate) mod mc_8tap;
pub(crate) mod mc_bilinear;
mod msac;
pub(crate) mod msac_bool_adapt;
pub(crate) mod msac_hi_tok;
pub(crate) mod msac_symbol_adapt16;
pub(crate) mod pal_pred;
mod refmvs;
pub(crate) mod save_tmvs;
pub(crate) mod sgr_5x5;
pub(crate) mod splat_mv;
mod tables;
pub(crate) mod w_avg;
pub(crate) mod w_mask_420;
pub(crate) mod warp;
pub(crate) mod wiener_7tap;

macro_rules! runs {
    ($($program:ident),* $(,)?) => {
        $(pub fn $program(calls: usize) -> Vec<u8> {
            $program::run(calls)
        })*
    };
}

runs!(
    avg,
    w_avg,
    mask,
    mc_8tap,
    mc_bilinear,
    warp,
    emu_edge,
    ipred_dc,
    ipred_paeth,
    ipred_smooth,
    ipred_z1,
    ipred_filter,
    itx_dct_dct_8x8,
    itx_adst_adst_4x4,
    lpf_h_sb_y,
    cdef_dir,
    cdef_filter_8x8,
    wiener_7tap,
    msac_symbol_adapt16,
    gen_grain_y_ar3,
    blend,
    blend_h,
    w_mask_420,
    ipred_z2,
    ipred_z3,
    ipred_cfl,
    cfl_ac_420,
    pal_pred,
    itx_dct_dct_16x16,
    itx_wht_wht_4x4,
    lpf_v_sb_uv,
    sgr_5x5,
    fgy_32x32xn,
    fguv_32x32xn_420,
    gen_grain_uv_ar3_420,
    msac_bool_adapt,
    msac_hi_tok,
    splat_mv,
    save_tmvs,
    load_tmvs,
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
