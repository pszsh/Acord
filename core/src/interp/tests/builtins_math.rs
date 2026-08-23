use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn builtin_math_functions() {
        assert_eq!(eval_one("abs(-5)"), "5");
        assert_eq!(eval_one("floor(3.7)"), "3");
        assert_eq!(eval_one("ceil(3.2)"), "4");
        assert_eq!(eval_one("sqrt(16)"), "4");
    }

    #[test]
    fn two_arg_trig_atan2_and_hypot() {
        let mut i = Interpreter::new();
        // atan2(y, x): angle of (1, 1) is pi/4.
        let v = i.eval("atan2(1, 1)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, std::f64::consts::FRAC_PI_4)), _ => panic!() }
        // UFCS form mirrors the free call: y.atan2(x) == atan2(y, x).
        i.exec("let y = 1").unwrap();
        let v = i.eval("y.atan2(1)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, std::f64::consts::FRAC_PI_4)), _ => panic!() }
        // 3-4-5 triangle.
        let v = i.eval("hypot(3, 4)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 5.0));
        i.exec("let a = 3").unwrap();
        let v = i.eval("a.hypot(4)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 5.0));
    }

    #[test]
    fn atan2_and_hypot_require_two_args() {
        let mut i = Interpreter::new();
        assert!(i.eval("atan2(1)").is_err());
        assert!(i.eval("hypot(3)").is_err());
    }

    #[test]
    fn pow_with_optional_exponent() {
        let mut i = Interpreter::new();
        let v = i.eval("pow(2, 10)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 1024.0));
        // omitted exponent squares.
        let v = i.eval("pow(5)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 25.0));
        i.exec("let b = 5").unwrap();
        let v = i.eval("b.pow(3)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 125.0));
    }

    #[test]
    fn log_with_optional_base() {
        let mut i = Interpreter::new();
        // implicit base 10.
        let v = i.eval("log(1000)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 3.0)), _ => panic!() }
        // explicit base.
        let v = i.eval("log(8, 2)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 3.0)), _ => panic!() }
    }

    #[test]
    fn copysign_and_fmod_with_optional_second_arg() {
        let mut i = Interpreter::new();
        let v = i.eval("copysign(3, -1)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == -3.0));
        // omitted sign source defaults positive.
        let v = i.eval("copysign(-3)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 3.0));
        let v = i.eval("fmod(7, 3)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 1.0));
        // omitted divisor defaults to 1, yielding the fractional part.
        let v = i.eval("fmod(2.75)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 0.75)), _ => panic!() }
    }

    #[test]
    fn round_with_digits() {
        let mut i = Interpreter::new();
        let v = i.eval("round(1.23456, 2)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1.23)), _ => panic!() }
        let v = i.eval("round(1.23456, 4)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1.2346)), _ => panic!() }
        let v = i.eval("round(3.7)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 4.0));
    }

    #[test]
    fn ceil_with_digits() {
        let mut i = Interpreter::new();
        let v = i.eval("ceil(1.234, 1)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1.3)), _ => panic!() }
        let v = i.eval("ceil(1.01)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 2.0));
    }

    #[test]
    fn floor_with_digits() {
        let mut i = Interpreter::new();
        let v = i.eval("floor(1.999, 2)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1.99)), _ => panic!() }
        let v = i.eval("floor(1.9)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 1.0));
    }

    #[test]
    fn round_digits_must_be_integer() {
        let mut i = Interpreter::new();
        assert!(i.eval("round(3.14, 1.5)").is_err());
    }

    #[test]
    fn builtin_function_name_is_case_insensitive() {
        let mut i = Interpreter::new();
        i.register_table("t", vec![
            vec!["1".into(), "2".into()],
            vec!["3".into(), "4".into()],
        ]);
        i.set_current_table(Some("t"));
        for variant in ["sum(A1:B2)", "Sum(A1:B2)", "SUM(A1:B2)", "sUm(A1:B2)"] {
            let f = parse_formula(variant).unwrap();
            let v = i.eval_formula(&f).unwrap();
            assert!(matches!(v, Value::Number(n) if n == 10.0), "variant {variant}");
        }
    }
