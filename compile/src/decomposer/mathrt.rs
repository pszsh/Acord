use super::strrt::RtSym;

extern "C" fn pow(base: f64, exp: f64) -> f64 {
    acord_core::interp::pow_f64(base, exp)
}

pub fn symbols() -> Vec<RtSym> {
    vec![RtSym {
        name: "acord_pow",
        ptr: pow as *const u8,
        int_params: 0,
        float_params: 2,
        returns_int: false,
    }]
}
