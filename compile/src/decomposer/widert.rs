use super::strrt::{intern, RtSym};

pub const REM: i64 = 0;
pub const EXACT: i64 = 1;
pub const FLOOR: i64 = 2;
pub const CEIL: i64 = 3;

pub fn joined(lo: i64, hi: i64) -> i128 {
    ((hi as i128) << 64) | (lo as u64 as i128)
}

fn put(out: *mut u8, v: i128) {
    unsafe { (out as *mut i128).write_unaligned(v) }
}

fn quotient(code: i64, a: i128, b: i128) -> Option<i128> {
    if code == REM {
        return Some(a.wrapping_rem(b));
    }
    let q = a.checked_div(b)?;
    let r = a - q * b;
    Some(match code {
        FLOOR if r != 0 && (r < 0) != (b < 0) => q - 1,
        CEIL if r != 0 && (r < 0) == (b < 0) => q + 1,
        _ => q,
    })
}

extern "C" fn wide_mul(alo: i64, ahi: i64, blo: i64, bhi: i64, out: *mut u8) -> i64 {
    match joined(alo, ahi).checked_mul(joined(blo, bhi)) {
        Some(p) => {
            put(out, p);
            0
        }
        None => 1,
    }
}

extern "C" fn wide_div(code: i64, alo: i64, ahi: i64, blo: i64, bhi: i64, out: *mut u8) -> i64 {
    match quotient(code, joined(alo, ahi), joined(blo, bhi)) {
        Some(q) => {
            put(out, q);
            0
        }
        None => 1,
    }
}

fn power(base: i128, exponent: i128) -> Option<i128> {
    match (base, exponent) {
        (_, e) if e < 0 => None,
        (_, 0) => Some(1),
        (0 | 1, _) => Some(base),
        (-1, e) => Some(if e % 2 == 0 { 1 } else { -1 }),
        (b, e) => u32::try_from(e).ok().and_then(|e| b.checked_pow(e)),
    }
}

extern "C" fn wide_pow(blo: i64, bhi: i64, elo: i64, ehi: i64, out: *mut u8) -> i64 {
    match power(joined(blo, bhi), joined(elo, ehi)) {
        Some(p) => {
            put(out, p);
            0
        }
        None => 1,
    }
}

extern "C" fn wide_float(lo: i64, hi: i64) -> f64 {
    joined(lo, hi) as f64
}

extern "C" fn wide_str(lo: i64, hi: i64) -> i64 {
    intern(joined(lo, hi).to_string())
}

extern "C" fn str_int(n: i64) -> i64 {
    intern(n.to_string())
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_wide_mul", ptr: wide_mul as *const u8, int_params: 5, float_params: 0, returns_int: true },
        RtSym { name: "acord_wide_div", ptr: wide_div as *const u8, int_params: 6, float_params: 0, returns_int: true },
        RtSym { name: "acord_wide_pow", ptr: wide_pow as *const u8, int_params: 5, float_params: 0, returns_int: true },
        RtSym { name: "acord_wide_float", ptr: wide_float as *const u8, int_params: 2, float_params: 0, returns_int: false },
        RtSym { name: "acord_wide_str", ptr: wide_str as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_int", ptr: str_int as *const u8, int_params: 1, float_params: 0, returns_int: true },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_and_ceiling_division_round_toward_their_side() {
        assert_eq!(quotient(FLOOR, -7, 2), Some(-4));
        assert_eq!(quotient(FLOOR, 7, 2), Some(3));
        assert_eq!(quotient(CEIL, -7, 2), Some(-3));
        assert_eq!(quotient(CEIL, 7, 2), Some(4));
    }

    #[test]
    fn a_power_that_fits_in_two_slots_is_exact_and_one_past_them_overflows() {
        assert_eq!(power(-2, 127), Some(i128::MIN));
        assert_eq!(power(2, 127), None);
        assert_eq!((power(0, 0), power(0, 9), power(-1, 1 << 100), power(-1, (1 << 100) + 1)), (Some(1), Some(0), Some(1), Some(-1)));
        assert_eq!(power(3, -1), None);
    }

    #[test]
    fn the_lowest_value_over_minus_one_overflows_and_its_remainder_does_not() {
        assert_eq!(quotient(EXACT, i128::MIN, -1), None);
        assert_eq!(quotient(REM, i128::MIN, -1), Some(0));
    }
}
