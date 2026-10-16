use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn solve_macro_parses_comma() {
        let mut i = solve_interp();
        i.exec("let invsq = solve!(x, square)").unwrap();
        assert!(i.solved_fns.contains_key("invsq"));
        let def = &i.solved_fns["invsq"];
        assert_eq!(def.source_fn, "square");
        assert_eq!(def.solve_param_idx, 0);
        assert_eq!(def.new_params.len(), 1);
    }

    #[test]
    fn solve_macro_parses_from() {
        let mut i = solve_interp();
        i.exec("let invsq = solve!(x from square)").unwrap();
        let def = &i.solved_fns["invsq"];
        assert_eq!(def.source_fn, "square");
        assert_eq!(def.solve_param_idx, 0);
    }

    #[test]
    fn solve_macro_unknown_source_errors() {
        let mut i = Interpreter::new();
        let err = i.exec("let bad = solve!(x, nonexistent)").unwrap_err().to_string();
        assert!(err.contains("not defined"), "error was: {}", err);
    }

    #[test]
    fn solve_macro_unknown_var_errors() {
        let mut i = solve_interp();
        let err = i.exec("let bad = solve!(y, square)").unwrap_err().to_string();
        assert!(err.contains("not a parameter"), "error was: {}", err);
    }

    #[test]
    fn math_form_parses() {
        let mut i = solve_interp();
        i.exec("let invsq(out) = x where square(x) = out").unwrap();
        let def = &i.solved_fns["invsq"];
        assert_eq!(def.source_fn, "square");
        assert_eq!(def.solve_param_idx, 0);
        assert_eq!(def.new_params, vec!["out".to_string()]);
    }

    #[test]
    fn math_form_result_not_first_errors() {
        let mut i = solve_interp();
        let err = i.exec("let bad(x) = x where square(x) = out").unwrap_err().to_string();
        assert!(err.contains("first parameter"), "error was: {}", err);
    }

    #[test]
    fn math_form_mismatched_params_errors() {
        let mut i = Interpreter::new();
        i.exec("fn f(a, b) { a + b }").unwrap();
        let err = i.exec("let bad(out, c) = a where f(a, b) = out").unwrap_err().to_string();
        assert!(err.contains("parameters"), "error was: {}", err);
    }

    #[test]
    fn lc_tank_inversion() {
        let mut i = Interpreter::new();
        i.exec("fn f0(l, c) { 1 / (2 * pi * sqrt(l * c)) }").unwrap();
        i.exec("let lfreq = solve!(l, f0)").unwrap();
        let v = i.eval("lfreq(1000000, 1 / 1000000000)").unwrap();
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
        i.exec("fn f0(l, c) { 1 / (2 * pi * sqrt(l * c)) }").unwrap();
        i.exec("let a = solve!(l, f0)").unwrap();
        i.exec("let b(freq, c) = l where f0(l, c) = freq").unwrap();
        let av = i.eval("a(1000000, 1 / 1000000000)").unwrap();
        let bv = i.eval("b(1000000, 1 / 1000000000)").unwrap();
        let (an, bn) = match (av, bv) {
            (Value::Number(a), Value::Number(b)) => (a, b),
            _ => panic!("not numbers"),
        };
        assert!((an - bn).abs() < 1e-9, "macro {} vs math {}", an, bn);
    }

    #[test]
    fn non_convergent_errors() {
        let mut i = Interpreter::new();
        i.exec("fn flat(x) { 42 }").unwrap();
        i.exec("let inv = solve!(x, flat)").unwrap();
        let err = i.eval("inv(10)").unwrap_err().to_string();
        assert!(
            err.contains("flat derivative") || err.contains("did not converge"),
            "unexpected error: {}", err
        );
    }

    #[test]
    fn solve_macro_outside_let_errors() {
        let mut i = solve_interp();
        let err = i.eval("solve!(x, square)").unwrap_err().to_string();
        assert!(err.contains("right-hand side"), "error was: {}", err);
    }

    #[test]
    fn a_target_and_a_source_value_past_two_to_the_fifty_third_are_solved_for() {
        let mut i = Interpreter::new();
        i.exec("fn grow(x) { x * 2^60 }\nlet g = solve!(x, grow)").unwrap();
        assert_eq!(i.eval("g(2^61)").map(|v| v.display()).map_err(|e| e.message), Ok("2".to_string()));
    }

    #[test]
    fn a_target_that_is_not_a_number_is_refused() {
        let mut i = Interpreter::new();
        i.exec("fn grow(x) { x * 2^60 }\nlet g = solve!(x, grow)").unwrap();
        assert_eq!(
            i.eval("g(\"a\")").map(|v| v.display()).map_err(|e| e.message),
            Err("g() target must be a number, got a".to_string())
        );
    }

    #[test]
    fn solve_through_typed_source_fn() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("fn f0(l: H, c: F) -> Hz {\n    return 1 / ((2 * pi) * (sqrt(l * c)))\n}").unwrap();
        i.exec("let L_solved = solve!(l, f0)").unwrap();
        let v = i.eval("L_solved(2600, 1nF)").unwrap();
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
