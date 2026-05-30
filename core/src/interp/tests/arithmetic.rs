use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn basic_arithmetic() {
        assert_eq!(eval_one("2 + 3"), "5");
        assert_eq!(eval_one("10 - 4"), "6");
        assert_eq!(eval_one("3 * 7"), "21");
        assert_eq!(eval_one("15 / 3"), "5");
        assert_eq!(eval_one("2 ^ 10"), "1024");
        assert_eq!(eval_one("10 % 3"), "1");
    }

    #[test]
    fn string_literals() {
        assert_eq!(eval_one("\"hello\""), "hello");
        assert_eq!(eval_one("\"hello\" + \" \" + \"world\""), "hello world");
    }

    #[test]
    fn string_concatenation_mixed() {
        assert_eq!(eval_one("\"val: \" + 42"), "val: 42");
        assert_eq!(eval_one("100 + \" items\""), "100 items");
    }

    #[test]
    fn boolean_literals() {
        assert_eq!(eval_one("true"), "true");
        assert_eq!(eval_one("false"), "false");
    }

    #[test]
    fn comparison_operators() {
        assert_eq!(eval_one("1 < 2"), "true");
        assert_eq!(eval_one("2 > 3"), "false");
        assert_eq!(eval_one("5 == 5"), "true");
        assert_eq!(eval_one("5 != 3"), "true");
        assert_eq!(eval_one("3 <= 3"), "true");
        assert_eq!(eval_one("4 >= 5"), "false");
    }

    #[test]
    fn logical_operators() {
        assert_eq!(eval_one("true && false"), "false");
        assert_eq!(eval_one("true || false"), "true");
        assert_eq!(eval_one("!true"), "false");
        assert_eq!(eval_one("!false"), "true");
    }

    #[test]
    fn logical_operators_keyword_forms() {
        assert_eq!(eval_one("true and false"), "false");
        assert_eq!(eval_one("true or false"), "true");
        assert_eq!(eval_one("not true"), "false");
        assert_eq!(eval_one("not false"), "true");
    }

    #[test]
    fn logical_operators_mixed_forms() {
        assert_eq!(eval_one("true and not false"), "true");
        assert_eq!(eval_one("(true or false) and not false"), "true");
        assert_eq!(eval_one("!(true or true)"), "false");
        assert_eq!(eval_one("not (false or false)"), "true");
    }

    #[test]
    fn nested_expressions() {
        assert_eq!(eval_one("(2 + 3) * (4 - 1)"), "15");
        assert_eq!(eval_one("2 * (3 + 4 * 5)"), "46");
    }

    #[test]
    fn division_by_zero() {
        let result = eval_one("1 / 0");
        assert!(result.contains("error"), "should error on div by zero: {}", result);
    }

    #[test]
    fn negative_numbers() {
        assert_eq!(eval_one("-5"), "-5");
        assert_eq!(eval_one("-3 + 7"), "4");
        assert_eq!(eval_one("10 + -3"), "7");
    }

    #[test]
    fn implicit_mul_number_times_ident() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("2pi").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 2.0 * std::f64::consts::PI)), _ => panic!() }
    }

    #[test]
    fn implicit_mul_number_times_paren() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("2(3 + 4)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 14.0));
    }

    #[test]
    fn implicit_mul_with_user_var() {
        let mut i = Interpreter::new();
        i.exec_line("let n = 2").unwrap();
        let v = i.eval_expr_str("2n").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 4.0));
    }

    #[test]
    fn implicit_mul_only_fires_adjacent() {
        let mut i = Interpreter::new();
        let v_adj = i.eval_expr_str("2pi").unwrap();
        let v_space = i.eval_expr_str("2 pi").unwrap();
        match (v_adj, v_space) {
            (Value::Number(a), Value::Number(b)) => {
                assert!(approx(a, 2.0 * std::f64::consts::PI));
                assert_eq!(b, 2.0);
            }
            _ => panic!("unexpected shapes"),
        }
    }

    #[test]
    fn scientific_notation_lowercase() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("1e-9").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1e-9)), _ => panic!() }
    }

    #[test]
    fn scientific_notation_uppercase_and_plus() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("2E+3").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 2000.0));
    }

    #[test]
    fn scientific_notation_negative_literal() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("-1e3").unwrap();
        assert!(matches!(v, Value::Number(n) if n == -1000.0));
    }

    #[test]
    fn add_str_plus_array_stringifies() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str(r#""Diff: " + [1, 2]"#).unwrap();
        match v {
            Value::Str(s) => assert_eq!(s, "Diff: [1, 2]"),
            _ => panic!("expected Str, got {:?}", v),
        }
    }

    #[test]
    fn add_array_plus_str_stringifies() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str(r#"[1, 2] + " items""#).unwrap();
        match v {
            Value::Str(s) => assert_eq!(s, "[1, 2] items"),
            _ => panic!(),
        }
    }

    #[test]
    fn add_array_plus_array_concats() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("[1, 2] + [3, 4]").unwrap();
        match v {
            Value::Array(a) => assert_eq!(a.len(), 4),
            _ => panic!(),
        }
    }

    #[test]
    fn add_array_plus_number_appends() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("[1, 2] + 3").unwrap();
        match v {
            Value::Array(a) => assert_eq!(a.len(), 3),
            _ => panic!(),
        }
    }

    #[test]
    fn add_chains_str_array_str() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str(r#""Diff: " + [10, 20] + " + Sum: " + [30, 40]"#).unwrap();
        match v {
            Value::Str(s) => assert_eq!(s, "Diff: [10, 20] + Sum: [30, 40]"),
            _ => panic!(),
        }
    }

    #[test]
    fn float_suffix_literal() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("0.1f").unwrap().display(), "0.1");
        assert_eq!(i.eval_expr_str("1f + 2f").unwrap().display(), "3");
        assert_eq!(i.eval_expr_str("0.5F * 4F").unwrap().display(), "2");
    }
