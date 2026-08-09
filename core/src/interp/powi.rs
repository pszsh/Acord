pub(crate) const MAX_COMPENSATED_EXPONENT: f64 = 1024.0;

pub fn integer_exponent(exp: f64) -> Option<u32> {
    if !exp.is_finite() || exp.fract() != 0.0 || !(0.0..=MAX_COMPENSATED_EXPONENT).contains(&exp) {
        return None;
    }
    Some(exp as u32)
}

#[inline]
fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    (p, a.mul_add(b, -p))
}

pub(crate) fn compensated_powi(x: f64, n: u32) -> f64 {
    let (mut acc, mut acc_err) = (1.0f64, 0.0f64);
    let (mut sq, mut sq_err) = (x, 0.0f64);
    let mut k = n;
    while k > 0 {
        if k & 1 == 1 {
            let (p, e) = two_prod(acc, sq);
            acc_err = e + (acc * sq_err + acc_err * sq);
            acc = p;
        }
        k >>= 1;
        if k > 0 {
            let (p, e) = two_prod(sq, sq);
            sq_err = e + 2.0 * sq * sq_err;
            sq = p;
        }
    }
    let mag = acc.abs();
    match mag > 0.0 && mag < f64::INFINITY {
        true => acc + acc_err,
        false => acc,
    }
}

pub fn pow_f64(base: f64, exp: f64) -> f64 {
    match integer_exponent(exp) {
        Some(n) => compensated_powi(base, n),
        None => base.powf(exp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_exponents_agree_with_powf() {
        for x in [0.0f64, -0.0, 1.0, -1.0, 3.0, 0.5, -2.25, 1e150, 1e-150] {
            for n in [0u32, 1, 2] {
                assert_eq!(
                    compensated_powi(x, n).to_bits(),
                    x.powf(n as f64).to_bits(),
                    "x={x} n={n}"
                );
            }
        }
    }

    #[test]
    fn special_values_are_preserved() {
        for n in [1u32, 2, 3, 7, 8] {
            assert_eq!(compensated_powi(f64::INFINITY, n), f64::INFINITY);
            assert!(compensated_powi(f64::NAN, n).is_nan());
            assert_eq!(compensated_powi(0.0, n).to_bits(), 0.0f64.to_bits());
        }
        assert_eq!(compensated_powi(-0.0, 3).to_bits(), (-0.0f64).to_bits());
        assert_eq!(compensated_powi(-0.0, 2).to_bits(), 0.0f64.to_bits());
        assert_eq!(compensated_powi(f64::NEG_INFINITY, 3), f64::NEG_INFINITY);
        assert_eq!(compensated_powi(f64::NEG_INFINITY, 2), f64::INFINITY);
    }

    #[test]
    fn beats_powf_against_exact_integer_truth() {
        let (mut ours, mut libm, mut cases) = (0u32, 0u32, 0u32);
        for n in [3u32, 4, 8, 16] {
            let mut x = 2u128;
            while x < 200_000 {
                if let Some(p) = x.checked_pow(n) {
                    if p < (1u128 << 120) {
                        let truth = p as f64;
                        cases += 1;
                        if compensated_powi(x as f64, n).to_bits() != truth.to_bits() {
                            ours += 1;
                        }
                        if (x as f64).powf(n as f64).to_bits() != truth.to_bits() {
                            libm += 1;
                        }
                    }
                }
                x += 1 + (x / 97);
            }
        }
        assert!(cases > 1000, "expected a meaningful sample, got {cases}");
        assert_eq!(ours, 0, "compensated powi was not correctly rounded");
        assert!(libm > 0, "expected libm powf to be less accurate on some case");
    }

    #[test]
    fn non_integer_exponents_defer_to_powf() {
        assert_eq!(integer_exponent(2.5), None);
        assert_eq!(integer_exponent(-3.0), None);
        assert_eq!(integer_exponent(f64::NAN), None);
        assert_eq!(pow_f64(9.0, 0.5).to_bits(), 9.0f64.powf(0.5).to_bits());
        assert_eq!(pow_f64(2.0, -3.0).to_bits(), 2.0f64.powf(-3.0).to_bits());
    }
}
