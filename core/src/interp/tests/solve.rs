use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn solve_macro_parses_comma() {
        let mut i = solve_interp();
        i.exec_line("let invsq = solve!(x, square)").unwrap();
        assert!(i.solved_fns.contains_key("invsq"));
        let def = &i.solved_fns["invsq"];
        assert_eq!(def.source_fn, "square");
        assert_eq!(def.solve_param_idx, 0);
        assert_eq!(def.new_params.len(), 1);
    }

    #[test]
    fn solve_macro_parses_from() {
        let mut i = solve_interp();
        i.exec_line("let invsq = solve!(x from square)").unwrap();
        let def = &i.solved_fns["invsq"];
        assert_eq!(def.source_fn, "square");
        assert_eq!(def.solve_param_idx, 0);
    }

    #[test]
    fn solve_macro_unknown_source_errors() {
        let mut i = Interpreter::new();
        let err = i.exec_line("let bad = solve!(x, nonexistent)").unwrap_err();
        assert!(err.contains("not defined"), "error was: {}", err);
    }

    #[test]
    fn solve_macro_unknown_var_errors() {
        let mut i = solve_interp();
        let err = i.exec_line("let bad = solve!(y, square)").unwrap_err();
        assert!(err.contains("not a parameter"), "error was: {}", err);
    }

    #[test]
    fn math_form_parses() {
        let mut i = solve_interp();
        i.exec_line("let invsq(out) = x where square(x) = out").unwrap();
        let def = &i.solved_fns["invsq"];
        assert_eq!(def.source_fn, "square");
        assert_eq!(def.solve_param_idx, 0);
        assert_eq!(def.new_params, vec!["out".to_string()]);
    }

    #[test]
    fn math_form_result_not_first_errors() {
        let mut i = solve_interp();
        let err = i.exec_line("let bad(x) = x where square(x) = out").unwrap_err();
        assert!(err.contains("first parameter"), "error was: {}", err);
    }

    #[test]
    fn math_form_mismatched_params_errors() {
        let mut i = Interpreter::new();
        i.exec_line("fn f(a, b) { a + b }").unwrap();
        let err = i.exec_line("let bad(out, c) = a where f(a, b) = out").unwrap_err();
        assert!(err.contains("parameters"), "error was: {}", err);
    }

    #[test]
    fn lc_tank_inversion() {
        let mut i = Interpreter::new();
        i.exec_line("fn f0(l, c) { 1 / (2 * pi * sqrt(l * c)) }").unwrap();
        i.exec_line("let lfreq = solve!(l, f0)").unwrap();
        let v = i.eval_expr_str("lfreq(1000000, 1 / 1000000000)").unwrap();
        let got = match v { Value::Number(n) => n, _ => panic!("not a number") };
        let pi = std::f64::consts::PI;
        let f = 1_000_000.0f64;
        let c = 1e-9;
        let want = 1.0 / (4.0 * pi * pi * f * f * c);
        assert!((got - want).abs() / want < 1e-6, "got {}, want {}", got, want);
    }

    #[test]
    fn math_form_and_macro_agree() {
        let mut i = Interpreter::new();
        i.exec_line("fn f0(l, c) { 1 / (2 * pi * sqrt(l * c)) }").unwrap();
        i.exec_line("let a = solve!(l, f0)").unwrap();
        i.exec_line("let b(freq, c) = l where f0(l, c) = freq").unwrap();
        let av = i.eval_expr_str("a(1000000, 1 / 1000000000)").unwrap();
        let bv = i.eval_expr_str("b(1000000, 1 / 1000000000)").unwrap();
        let (an, bn) = match (av, bv) {
            (Value::Number(a), Value::Number(b)) => (a, b),
            _ => panic!("not numbers"),
        };
        assert!((an - bn).abs() < 1e-9, "macro {} vs math {}", an, bn);
    }

    #[test]
    fn non_convergent_errors() {
        let mut i = Interpreter::new();
        i.exec_line("fn flat(x) { 42 }").unwrap();
        i.exec_line("let inv = solve!(x, flat)").unwrap();
        let err = i.eval_expr_str("inv(10)").unwrap_err();
        assert!(
            err.contains("flat derivative") || err.contains("did not converge"),
            "unexpected error: {}", err
        );
    }

    #[test]
    fn solve_macro_outside_let_errors() {
        let mut i = solve_interp();
        let err = i.eval_expr_str("solve!(x, square)").unwrap_err();
        assert!(err.contains("right-hand side"), "error was: {}", err);
    }

    #[test]
    fn solve_through_typed_source_fn() {
        let mut i = Interpreter::new();
        i.exec_line("use spice").unwrap();
        i.exec_line("fn f0(l: H, c: F) -> Hz {\n    return 1 / ((2 * pi) * (sqrt(l * c)))\n}").unwrap();
        i.exec_line("let L_solved = solve!(l, f0)").unwrap();
        let v = i.eval_expr_str("L_solved(2600, 1nF)").unwrap();
        let n = match v {
            Value::Number(n) => n,
            Value::Array(ref a) if a.len() == 2 => match &a[0] {
                Value::Number(n) => *n,
                _ => panic!(),
            },
            _ => panic!("unexpected shape"),
        };
        let pi = std::f64::consts::PI;
        let want = 1.0 / (4.0 * pi * pi * 2600.0 * 2600.0 * 1e-9);
        assert!((n - want).abs() / want < 1e-6, "got {}, want {}", n, want);
    }
