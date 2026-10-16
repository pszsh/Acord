use crate::interp::ast::{Expr, Stmt};
use crate::interp::cas::{solve_expr, CasError};
use crate::interp::parse_program;
use crate::interp::unparse;
use crate::interp::value::Value;
use crate::interp::Interpreter;

fn body(src: &str) -> Expr {
    match parse_program(src).unwrap().into_iter().next().unwrap() {
        Stmt::ExprStmt(e) => e,
        other => panic!("expected expr stmt, got {:?}", other),
    }
}

fn solved_str(src: &str, var: &str, result: &str) -> String {
    let e = solve_expr(&body(src), var, result).expect("solve failed");
    unparse::expr(&e).unwrap()
}

fn eval_num(src: &str, bindings: &[(&str, f64)]) -> f64 {
    let mut i = Interpreter::new();
    i.switch(crate::interp::enables::BIGNUM, true);
    for (k, v) in bindings {
        i.set_var(k, Value::Number(*v));
    }
    let v = i.eval(src).unwrap();
    v.as_f64()
        .unwrap_or_else(|| panic!("expected number from `{}`, got {}", src, v.display()))
}

fn re_im(v: &Value) -> (f64, f64) {
    use crate::interp::value::Num;
    match v {
        Value::Number(n) => (*n, 0.0),
        Value::Big(Num::Complex(re, im)) => {
            (crate::interp::value::scalar_of(re), crate::interp::value::scalar_of(im))
        }
        Value::Big(n) => (n.to_f64(), 0.0),
        other => panic!("not numeric: {}", other.display()),
    }
}

fn produces_root(forward: &str, others: &[(&str, f64)], var_val: f64) -> bool {
    let inv = solve_expr(&body(forward), "x", "__r").expect("solve failed");
    let inv_src = unparse::expr(&inv).unwrap();
    let mut fwd = vec![("x", var_val)];
    fwd.extend_from_slice(others);
    let r = eval_num(forward, &fwd);

    let mut i = Interpreter::new();
    i.switch(crate::interp::enables::BIGNUM, true);
    for (k, v) in others {
        i.set_var(k, Value::Number(*v));
    }
    i.set_var("__r", Value::Number(r));
    let root = i.eval(&inv_src).unwrap();
    i.set_var("x", root);
    let (re, im) = re_im(&i.eval(forward).unwrap());
    ((re - r).powi(2) + im * im).sqrt() < 1e-6
}

fn inverts(forward: &str, var: &str, others: &[(&str, f64)], var_val: f64) -> bool {
    let inv = solve_expr(&body(forward), var, "__r").expect("solve failed");
    let inv_src = unparse::expr(&inv).unwrap();

    let mut fwd = vec![(var, var_val)];
    fwd.extend_from_slice(others);
    let r = eval_num(forward, &fwd);

    let mut back = vec![("__r", r)];
    back.extend_from_slice(others);
    let est = eval_num(&inv_src, &back);
    (est - var_val).abs() < 1e-9
}

#[test]
fn ohms_current_exact() {
    assert_eq!(solved_str("i * r", "i", "v"), "v / r");
}

#[test]
fn ohms_resistance_exact() {
    assert_eq!(solved_str("i * r", "r", "v"), "v / i");
}

#[test]
fn power_voltage_exact() {
    assert_eq!(solved_str("i * v", "v", "p"), "p / i");
}

#[test]
fn square_root_exact() {
    assert_eq!(solved_str("x ^ 2", "x", "a"), "sqrt(a)");
}

#[test]
fn sqrt_inverse_exact() {
    assert_eq!(solved_str("sqrt(x)", "x", "a"), "a ^ 2");
}

#[test]
fn ohms_current_num() {
    assert!(inverts("i * r", "i", &[("r", 4.0)], 3.0));
}

#[test]
fn affine_num() {
    assert!(inverts("m * x + b", "x", &[("m", 2.0), ("b", 5.0)], 7.0));
}

#[test]
fn subtraction_num() {
    assert!(inverts("a - x", "x", &[("a", 10.0)], 3.0));
}

#[test]
fn division_num() {
    assert!(inverts("a / x", "x", &[("a", 12.0)], 4.0));
}

#[test]
fn square_num() {
    assert!(inverts("x ^ 2", "x", &[], 5.0));
}

#[test]
fn cube_num() {
    assert!(inverts("x ^ 3", "x", &[], 2.0));
}

#[test]
fn nested_single_occurrence_num() {
    assert!(inverts("2 * sqrt(x) + 1", "x", &[], 9.0));
}

#[test]
fn exp_base_num() {
    assert!(inverts("2 ^ x", "x", &[], 5.0));
}

#[test]
fn log10_num() {
    assert!(inverts("log(x)", "x", &[], 100.0));
}

#[test]
fn sin_principal_num() {
    assert!(inverts("sin(x)", "x", &[], 0.5));
}

#[test]
fn collect_like_terms_num() {
    assert!(inverts("2 * x + 3 * x - 1", "x", &[], 3.0));
}

#[test]
fn linear_multi_occurrence_num() {
    assert!(inverts("x * y + x", "x", &[("y", 3.0)], 4.0));
}

#[test]
fn linear_multi_occurrence_exact() {
    assert_eq!(solved_str("x * y + x", "x", "r"), "r / (1 + y)");
}

#[test]
fn quadratic_num() {
    assert!(inverts("x ^ 2 + b * x + c", "x", &[("b", 3.0), ("c", 5.0)], 2.0));
}

#[test]
fn parallel_resistors_num() {
    assert!(inverts("(r1 * x) / (r1 + x)", "x", &[("r1", 6.0)], 3.0));
}

#[test]
fn resonant_frequency_num() {
    assert!(inverts("1 / (2 * pi * sqrt(l * c))", "l", &[("c", 0.000001)], 0.001));
}

#[test]
fn transcendental_mix_errors() {
    assert!(matches!(
        solve_expr(&body("x + sin(x)"), "x", "r"),
        Err(CasError::NoClosedForm(_))
    ));
}

#[test]
fn degree_too_high_errors() {
    assert!(matches!(
        solve_expr(&body("x ^ 5 - x"), "x", "r"),
        Err(CasError::DegreeTooHigh(_))
    ));
}

#[test]
fn cubic_depressed_num() {
    assert!(inverts("x ^ 3 + x", "x", &[], 2.0));
    assert!(inverts("x ^ 3 + x", "x", &[], -2.0));
}

#[test]
fn cubic_with_coeffs_num() {
    assert!(inverts("x ^ 3 + 2 * x + 1", "x", &[], 1.5));
    assert!(inverts("2 * x ^ 3 + 3 * x + c", "x", &[("c", 1.0)], 2.0));
}

#[test]
fn cubic_with_quadratic_term_num() {
    assert!(inverts("x ^ 3 + 2 * x ^ 2 + 5 * x", "x", &[], 1.0));
}

#[test]
fn cubic_casus_irreducibilis_has_closed_form() {
    assert!(solve_expr(&body("x ^ 3 - x"), "x", "r").is_ok());
}

#[test]
fn quartic_biquadratic_num() {
    assert!(produces_root("x ^ 4 - 5 * x ^ 2", &[], 2.0));
    assert!(produces_root("x ^ 4 + 3 * x ^ 2", &[], 1.5));
}

#[test]
fn quartic_ferrari_num() {
    assert!(produces_root("x ^ 4 + x ^ 2 + x", &[], 1.0));
    assert!(produces_root("x ^ 4 + 2 * x ^ 3 + x", &[], 1.0));
}

#[test]
fn quintic_still_too_high() {
    assert!(matches!(
        solve_expr(&body("x ^ 5 + x"), "x", "r"),
        Err(CasError::DegreeTooHigh(5))
    ));
}

#[test]
fn cubic_casus_irreducibilis_num() {
    let inv = solve_expr(&body("x ^ 3 - x"), "x", "__r").expect("solve failed");
    let inv_src = unparse::expr(&inv).unwrap();
    let r = 0.2;
    let mut i = Interpreter::new();
    i.switch(crate::interp::enables::BIGNUM, true);
    i.set_var("__r", Value::Number(r));
    let root = crate::interp::value::scalar_of(&i.eval(&inv_src).unwrap());
    let check = root * root * root - root;
    assert!((check - r).abs() < 1e-6, "root {} gives {}, want {}", root, check, r);
}

#[test]
fn not_present_errors() {
    assert!(matches!(
        solve_expr(&body("a + b"), "x", "r"),
        Err(CasError::NotPresent(_))
    ));
}

#[test]
fn ln_inverts_via_e_power() {
    assert!(inverts("ln(x)", "x", &[], 5.0));
}

#[test]
fn ln_inverse_is_e_power() {
    assert_eq!(solved_str("ln(x)", "x", "a"), "e ^ a");
}

#[test]
fn power_var_in_both_errors() {
    assert!(solve_expr(&body("x ^ x"), "x", "r").is_err());
}

#[test]
fn mod_is_opaque_no_closed_form() {
    assert!(matches!(
        solve_expr(&body("x % 3"), "x", "r"),
        Err(CasError::NoClosedForm(_))
    ));
}
