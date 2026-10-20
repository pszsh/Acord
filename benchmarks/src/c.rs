macro_rules! from_c {
    ($($program:ident = $symbol:ident),* $(,)?) => {
        unsafe extern "C" {
            $(fn $symbol(calls: i32) -> u32;)*
        }
        $(pub(crate) fn $program(calls: usize) -> Vec<u8> {
            shown(unsafe { $symbol(calls as i32) })
        })*
    };
}

from_c!(
    avg = avg_run,
    w_avg = w_avg_run,
    mask = mask_run,
    mc_8tap = mc_8tap_run,
    mc_bilinear = mc_bilinear_run,
    warp = warp_run,
    emu_edge = emu_edge_run,
    ipred_dc = ipred_dc_run,
    ipred_paeth = ipred_paeth_run,
    ipred_smooth = ipred_smooth_run,
    ipred_z1 = ipred_z1_run,
    ipred_filter = ipred_filter_run,
    itx_dct_dct_8x8 = itx_dct_dct_8x8_run,
    itx_adst_adst_4x4 = itx_adst_adst_4x4_run,
    lpf_h_sb_y = lpf_h_sb_y_run,
    cdef_dir = cdef_dir_run,
    cdef_filter_8x8 = cdef_filter_8x8_run,
    wiener_7tap = wiener_7tap_run,
    msac_symbol_adapt16 = msac_symbol_adapt16_run,
    gen_grain_y_ar3 = gen_grain_y_ar3_run,
    blend = blend_run,
    blend_h = blend_h_run,
    w_mask_420 = w_mask_420_run,
    ipred_z2 = ipred_z2_run,
    ipred_z3 = ipred_z3_run,
    ipred_cfl = ipred_cfl_run,
    cfl_ac_420 = cfl_ac_420_run,
    pal_pred = pal_pred_run,
    itx_dct_dct_16x16 = itx_dct_dct_16x16_run,
    itx_wht_wht_4x4 = itx_wht_wht_4x4_run,
    lpf_v_sb_uv = lpf_v_sb_uv_run,
    sgr_5x5 = sgr_5x5_run,
    fgy_32x32xn = fgy_32x32xn_run,
    fguv_32x32xn_420 = fguv_32x32xn_420_run,
    gen_grain_uv_ar3_420 = gen_grain_uv_ar3_420_run,
    msac_bool_adapt = msac_bool_adapt_run,
    msac_hi_tok = msac_hi_tok_run,
    splat_mv = splat_mv_run,
    save_tmvs = save_tmvs_run,
    load_tmvs = load_tmvs_run,
);

fn shown(sum: u32) -> Vec<u8> {
    format!("{sum}\n").into_bytes()
}
