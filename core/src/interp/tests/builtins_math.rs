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
    fn round_with_digits() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("round(3.14159, 2)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 3.14)), _ => panic!() }
        let v = i.eval_expr_str("round(3.14159, 4)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 3.1416)), _ => panic!() }
        let v = i.eval_expr_str("round(3.7)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 4.0));
    }

    #[test]
    fn ceil_with_digits() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("ceil(1.234, 1)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1.3)), _ => panic!() }
        let v = i.eval_expr_str("ceil(1.01)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 2.0));
    }

    #[test]
    fn floor_with_digits() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("floor(1.999, 2)").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1.99)), _ => panic!() }
        let v = i.eval_expr_str("floor(1.9)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 1.0));
    }

    #[test]
    fn round_digits_must_be_integer() {
        let mut i = Interpreter::new();
        assert!(i.eval_expr_str("round(3.14, 1.5)").is_err());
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
