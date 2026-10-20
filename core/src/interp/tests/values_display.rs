use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn pi_constant() {
        let r = eval_one("pi");
        assert!(r.starts_with("3.14159"), "expected pi, got: {}", r);
        let r2 = eval_one("pi * 2");
        assert!(r2.starts_with("6.283185"), "expected 2π, got: {}", r2);
    }

    #[test]
    fn pi_can_be_shadowed_by_let() {
        let input = "let pi = 3\n/= pi";
        assert_eq!(eval(input), "3");
    }

    #[test]
    fn strip_operator_bool_to_number() {
        assert_eq!(eval_one("~true"), "1");
        assert_eq!(eval_one("~false"), "0");
    }

    #[test]
    fn strip_operator_bridges_bool_and_number() {
        let input = "let this: bool = 0\nlet that: int = 0\n/= ~this == ~that";
        assert_eq!(eval(input), "true");
    }

    #[test]
    fn strip_operator_number_is_noop() {
        assert_eq!(eval_one("~5"), "5");
        assert_eq!(eval_one("~3.14"), "3.14");
        assert_eq!(eval_one("~-5"), "-5");
    }

    #[test]
    fn strip_operator_str_is_noop() {
        assert_eq!(eval_one("~\"hello\""), "hello");
    }

    #[test]
    fn arrays() {
        assert_eq!(eval_one("[1, 2, 3]"), "[1, 2, 3]");
        assert_eq!(eval_one("[1, \"two\", true]"), "[1, \"two\", true]");
        assert_eq!(eval_one("[]"), "[]");
    }

    #[test]
    fn empty_array() {
        assert_eq!(eval_one("len([])"), "0");
    }

    #[test]
    fn display_array_with_string_label_uses_array_form() {
        let v = Value::Array(vec![Value::Number(135.0), Value::Str("A+".into())]);
        assert_eq!(v.display(), "[135, \"A+\"]");
    }

    #[test]
    fn a_fraction_below_a_tenth_keeps_ten_significant_digits_and_one_above_keeps_ten_decimals() {
        let mu_0 = 4.0 * std::f64::consts::PI * 1e-7;
        assert_eq!([format_number(8.854187812e-12), format_number(mu_0)], ["0.000000000008854187812", "0.000001256637061"]);
        assert_eq!([format_number(1.0 / 3.0), format_number(std::f64::consts::PI)], ["0.3333333333", "3.1415926536"]);
        assert_eq!(eval("/= \"eps \" + 8.854187812e-12"), "eps 0.000000000008854187812");
    }

    #[test]
    fn display_spice_value_uses_unit_form() {
        let v = Value::Spice(crate::interp::value::Mag::Float(1e-9), "F".into());
        assert_eq!(v.display(), "1nF");
    }

    #[test]
    fn spice_literal_is_distinct_from_array_literal() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let spice = i.eval("1nF").unwrap();
        let arr = i.eval(r#"[1, "nF"]"#).unwrap();
        assert!(matches!(spice, Value::Spice(_, _)));
        assert!(matches!(arr, Value::Array(_)));
        assert_ne!(spice.display(), arr.display());
    }
