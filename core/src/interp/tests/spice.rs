use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn spice_off_by_default() {
        let mut i = Interpreter::new();
        assert!(i.eval("100n").is_err());
    }

    #[test]
    fn spice_prefix_only() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("100n").unwrap();
        let (n, u) = match v {
            Value::Spice(n, u) => (n, u),
            Value::Array(a) if a.len() == 2 => match (&a[0], &a[1]) {
                (Value::Number(n), Value::Str(u)) => (*n, u.clone()),
                _ => panic!("not spice-shaped"),
            },
            _ => panic!("not an array"),
        };
        assert!(approx(n, 1e-7));
        assert_eq!(u, "");
    }

    #[test]
    fn spice_prefix_with_unit() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("100nF").unwrap();
        assert_eq!(v.display(), "100NF");
    }

    #[test]
    fn spice_unit_only_no_prefix() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("80Hz").unwrap();
        assert_eq!(v.display(), "80HZ");
    }

    #[test]
    fn spice_micro_sign() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("10µF").unwrap();
        assert_eq!(v.display(), "10UF");
    }

    #[test]
    fn spice_arithmetic_preserves_unit() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("100nF + 1nF").unwrap();
        assert_eq!(v.display(), "101NF");
    }

    #[test]
    fn spice_cross_magnitude_renormalization() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("2500nF").unwrap();
        assert_eq!(v.display(), "2.5UF");
    }

    #[test]
    fn spice_scalar_op_preserves_unit() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("100nF * 2").unwrap();
        assert_eq!(v.display(), "200NF");
    }

    #[test]
    fn spice_unrecognized_suffix_falls_back_to_implicit_mul() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("2pi").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 2.0 * std::f64::consts::PI)), _ => panic!() }
    }

    #[test]
    fn spice_display_small_value() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("0.5nF").unwrap();
        assert_eq!(v.display(), "500pF");
    }

    #[test]
    fn spice_large_prefixes_case_sensitive() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let mut scale = |src: &str| match i.eval(src).unwrap() {
            Value::Spice(n, _) => n,
            Value::Number(n) => n,
            other => panic!("expected scalar, got {:?}", other),
        };
        assert!(approx(scale("100kHz"), 1e5));
        assert!(approx(scale("100KHz"), 1e5));
        assert!(approx(scale("100Mhz"), 1e8));
        assert!(approx(scale("100mhz"), 0.1));
        assert!(approx(scale("2bHz"), 2e9));
        assert!(approx(scale("2BHz"), 2e9));
        assert!(approx(scale("3THz"), 3e12));
        assert!(approx(scale("3tHz"), 3e12));
        assert!(approx(scale("5PHz"), 5e15));
        assert!(approx(scale("5pHz"), 5e-12));
    }

    #[test]
    fn spice_negative_literal() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("-100nF").unwrap();
        assert_eq!(v.display(), "-100NF");
    }

    #[test]
    fn spice_plain_number_display_unchanged() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("1 + 1").unwrap();
        assert_eq!(v.display(), "2");
    }

    #[test]
    fn unit_mul_different_labels_concatenates() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        i.exec("let a = 2F").unwrap();
        i.exec("let b = 3H").unwrap();
        let v = i.eval("a * b").unwrap();
        assert_eq!(v.display(), "6 F·H");
    }

    #[test]
    fn unit_div_cancels_to_plain_number() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("6F / 3F").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 2.0));
    }

    #[test]
    fn unit_div_different_labels() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("6F / 2H").unwrap();
        assert_eq!(v.display(), "3 F/H");
    }

    #[test]
    fn unit_add_mismatched_strips() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("1F + 2H").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 3.0));
    }

    #[test]
    fn unit_add_same_label_preserves() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        let v = i.eval("1F + 2F").unwrap();
        assert_eq!(v.display(), "3F");
    }

    #[test]
    fn unit_annotation_on_let() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        i.exec("let x: F = 22n").unwrap();
        let v = i.eval("x").unwrap();
        assert_eq!(v.display(), "22NF");
    }

    #[test]
    fn unit_annotation_overrides_rhs_unit() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        i.exec("let x: F = 22nH").unwrap();
        assert_eq!(i.eval("x").unwrap().display(), "22NF");
    }

    #[test]
    fn unit_annotation_wraps_plain_number() {
        let mut i = Interpreter::new();
        i.exec("let x: H = 5").unwrap();
        assert_eq!(i.eval("x").unwrap().display(), "5H");
    }

    #[test]
    fn spice_lc_tank_use_case() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        i.exec("fn L(f, c) {\n    let b = (2 * pi * f)\n    return 1 / ((b*b) * c)\n}").unwrap();
        let v = i.eval("L(2600, 1nF)").unwrap();
        let n = match v {
            Value::Number(n) => n,
            Value::Spice(n, _) => n,
            Value::Array(ref a) if a.len() == 2 => match &a[0] {
                Value::Number(n) => *n,
                _ => panic!("not numeric"),
            },
            _ => panic!("unexpected shape"),
        };
        let pi = std::f64::consts::PI;
        let want = 1.0 / (4.0 * pi * pi * 2600.0 * 2600.0 * 1e-9);
        assert!((n - want).abs() / want < 1e-6, "got {}, want {}", n, want);
    }
