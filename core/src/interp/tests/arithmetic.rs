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
        let v = i.eval("2pi").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 2.0 * std::f64::consts::PI)), _ => panic!() }
    }

    #[test]
    fn implicit_mul_number_times_paren() {
        let mut i = Interpreter::new();
        let v = i.eval("2(3 + 4)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 14.0));
    }

    #[test]
    fn implicit_mul_with_user_var() {
        let mut i = Interpreter::new();
        i.exec("let n = 2").unwrap();
        let v = i.eval("2n").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 4.0));
    }

    #[test]
    fn implicit_mul_only_fires_adjacent() {
        let mut i = Interpreter::new();
        let v_adj = i.eval("2pi").unwrap();
        let v_space = i.eval("2 pi").map_err(|d| d.message);
        match v_adj {
            Value::Number(a) => assert!(approx(a, 2.0 * std::f64::consts::PI)),
            _ => panic!("unexpected shapes"),
        }
        assert_eq!(v_space.map(|v| v.display()), Err("unexpected token: `pi`".to_string()));
    }

    #[test]
    fn scientific_notation_lowercase() {
        let mut i = Interpreter::new();
        let v = i.eval("1e-9").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 1e-9)), _ => panic!() }
    }

    #[test]
    fn scientific_notation_uppercase_and_plus() {
        let mut i = Interpreter::new();
        let v = i.eval("2E+3").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 2000.0));
    }

    #[test]
    fn scientific_notation_negative_literal() {
        let mut i = Interpreter::new();
        let v = i.eval("-1e3").unwrap();
        assert!(matches!(v, Value::Number(n) if n == -1000.0));
    }

    #[test]
    fn a_literal_with_an_exponent_is_rounded_once() {
        let mut i = Interpreter::new();
        assert_eq!(
            [i.eval("2.2e-5 == 0.000022"), i.eval("2.2e-5 == 0.0000220001")].map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [Ok("true".to_string()), Ok("false".to_string())],
        );
    }

    #[test]
    fn a_literal_past_the_largest_number_is_refused() {
        let mut i = Interpreter::new();
        assert_eq!(
            [i.eval("1e99999999999"), i.eval("1e400"), i.eval("1e308 > 1e307")].map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [
                Err("number out of range: 1e99999999999".to_string()),
                Err("number out of range: 1e400".to_string()),
                Ok("true".to_string()),
            ],
        );
        assert_eq!(i.eval("1e-99999999999").map(|v| v.display()).map_err(|e| e.to_string()), Ok("0".to_string()));
    }

    #[test]
    fn an_exact_literal_with_an_exponent_past_reading_is_refused() {
        let mut i = Interpreter::new();
        i.switch(crate::interp::enables::BIGNUM, true);
        assert_eq!(
            [i.eval("1e99999999999"), i.eval("1e30")].map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [Err("number out of range: 1e99999999999".to_string()), Ok("1000000000000000000000000000000".to_string())],
        );
    }

    #[test]
    fn a_whole_literal_is_a_bignum_exactly_where_a_computed_whole_number_is() {
        let mut i = Interpreter::new();
        assert_eq!(
            [i.eval("9007199254740992 / 3"), i.eval("2^53 / 3"), i.eval("9007199254740993 / 3")]
                .map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [Ok("3002399751580330.5".to_string()), Ok("3002399751580330.5".to_string()), Ok("3002399751580331".to_string())],
        );
    }

    #[test]
    fn a_remainder_by_zero_fails_as_a_division_by_zero_does() {
        let shown = |exact: bool, e: &str| {
            let mut i = Interpreter::new();
            i.switch(crate::interp::enables::BIGNUM, exact);
            i.eval(e).map(|v| v.display()).map_err(|e| e.to_string())
        };
        assert_eq!(
            [shown(false, "7 % 0"), shown(false, "7.5 % 0"), shown(true, "7 % 0"), shown(false, "7 % 2"), shown(false, "7 / 0")],
            [
                Err("modulo by zero".to_string()),
                Err("modulo by zero".to_string()),
                Err("modulo by zero".to_string()),
                Ok("1".to_string()),
                Err("division by zero".to_string()),
            ],
        );
    }

    #[test]
    fn add_str_plus_array_stringifies() {
        let mut i = Interpreter::new();
        let v = i.eval(r#""Diff: " + [1, 2]"#).unwrap();
        match v {
            Value::Str(s) => assert_eq!(s, "Diff: [1, 2]"),
            _ => panic!("expected Str, got {:?}", v),
        }
    }

    #[test]
    fn add_array_plus_str_stringifies() {
        let mut i = Interpreter::new();
        let v = i.eval(r#"[1, 2] + " items""#).unwrap();
        match v {
            Value::Str(s) => assert_eq!(s, "[1, 2] items"),
            _ => panic!(),
        }
    }

    #[test]
    fn add_array_plus_array_concats() {
        let mut i = Interpreter::new();
        let v = i.eval("[1, 2] + [3, 4]").unwrap();
        match v {
            Value::Array(a) => assert_eq!(a.len(), 4),
            _ => panic!(),
        }
    }

    #[test]
    fn add_array_plus_number_appends() {
        let mut i = Interpreter::new();
        let v = i.eval("[1, 2] + 3").unwrap();
        match v {
            Value::Array(a) => assert_eq!(a.len(), 3),
            _ => panic!(),
        }
    }

    #[test]
    fn add_chains_str_array_str() {
        let mut i = Interpreter::new();
        let v = i.eval(r#""Diff: " + [10, 20] + " + Sum: " + [30, 40]"#).unwrap();
        match v {
            Value::Str(s) => assert_eq!(s, "Diff: [10, 20] + Sum: [30, 40]"),
            _ => panic!(),
        }
    }

    #[test]
    fn float_suffix_literal() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("0.1f").unwrap().display(), "0.1");
        assert_eq!(i.eval("1f + 2f").unwrap().display(), "3");
        assert_eq!(i.eval("0.5F * 4F").unwrap().display(), "2");
    }
