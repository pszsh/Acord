use crate::interp::*;
use crate::interp::value::Mag;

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
        i.exec("enable spice").unwrap();
        let v = i.eval("100n").unwrap();
        let (n, u) = match v {
            Value::Spice(n, u) => (n.to_f64(), u),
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
        i.exec("enable spice").unwrap();
        let v = i.eval("100nF").unwrap();
        assert_eq!(v.display(), "100nF");
    }

    #[test]
    fn spice_unit_only_no_prefix() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("80Hz").unwrap();
        assert_eq!(v.display(), "80HZ");
    }

    #[test]
    fn spice_micro_sign() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("10µF").unwrap();
        assert_eq!(v.display(), "10µF");
    }

    #[test]
    fn spice_arithmetic_preserves_unit() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("100nF + 1nF").unwrap();
        assert_eq!(v.display(), "101nF");
    }

    #[test]
    fn spice_cross_magnitude_renormalization() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("2500nF").unwrap();
        assert_eq!(v.display(), "2.5µF");
    }

    #[test]
    fn spice_scalar_op_preserves_unit() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("100nF * 2").unwrap();
        assert_eq!(v.display(), "200nF");
    }

    #[test]
    fn spice_unrecognized_suffix_falls_back_to_implicit_mul() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("2pi").unwrap();
        match v { Value::Number(n) => assert!(approx(n, 2.0 * std::f64::consts::PI)), _ => panic!() }
    }

    #[test]
    fn spice_display_small_value() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("0.5nF").unwrap();
        assert_eq!(v.display(), "500pF");
    }

    #[test]
    fn spice_large_prefixes_case_sensitive() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let mut scale = |src: &str| match i.eval(src).unwrap() {
            Value::Spice(n, _) => n.to_f64(),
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
        i.exec("enable spice").unwrap();
        let v = i.eval("-100nF").unwrap();
        assert_eq!(v.display(), "-100nF");
    }

    #[test]
    fn spice_plain_number_display_unchanged() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("1 + 1").unwrap();
        assert_eq!(v.display(), "2");
    }

    #[test]
    fn unit_mul_different_labels_concatenates() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("let a = 2F").unwrap();
        i.exec("let b = 3H").unwrap();
        let v = i.eval("a * b").unwrap();
        assert_eq!(v.display(), "6 F·H");
    }

    #[test]
    fn unit_div_cancels_to_plain_number() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("6F / 3F").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 2.0));
    }

    #[test]
    fn unit_div_different_labels() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("6F / 2H").unwrap();
        assert_eq!(v.display(), "3 F/H");
    }

    #[test]
    fn unit_add_mismatched_strips() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("1F + 2H").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 3.0));
    }

    #[test]
    fn unit_add_same_label_preserves() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let v = i.eval("1F + 2F").unwrap();
        assert_eq!(v.display(), "3F");
    }

    #[test]
    fn unit_annotation_on_let() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("let x: F = 22n").unwrap();
        let v = i.eval("x").unwrap();
        assert_eq!(v.display(), "22nF");
    }

    #[test]
    fn unit_annotation_overrides_rhs_unit() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("let x: F = 22nH").unwrap();
        assert_eq!(i.eval("x").unwrap().display(), "22nF");
    }

    #[test]
    fn unit_annotation_wraps_plain_number() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("let x: H = 5").unwrap();
        assert_eq!(i.eval("x").unwrap().display(), "5H");
    }

    #[test]
    fn si_off_by_default() {
        let mut i = Interpreter::new();
        assert!(i.eval("2km").is_err());
    }

    #[test]
    fn si_enables_metric_units() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        assert_eq!(i.eval("2km").unwrap().display(), "2km");
        assert_eq!(i.eval("2cm - 3mm").unwrap().display(), "17mm");
    }

    #[test]
    fn si_bare_symbol_is_the_unit_not_a_spice_prefix() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        match i.eval("5m").unwrap() {
            Value::Spice(n, u) => {
                assert!(approx(n.to_f64(), 5.0), "5m must be five metres, got {}", n.to_f64());
                assert_eq!(u, "m");
            }
            other => panic!("expected a spice quantity, got {:?}", other),
        }
        match i.eval("9.8N").unwrap() {
            Value::Spice(n, u) => {
                assert!(approx(n.to_f64(), 9.8), "9.8N must be 9.8 newtons, got {}", n.to_f64());
                assert_eq!(u, "N");
            }
            other => panic!("expected a spice quantity, got {:?}", other),
        }
    }

    #[test]
    fn si_derived_and_prefixed_units_display() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        assert_eq!(i.eval("5kN").unwrap().display(), "5kN");
        assert_eq!(i.eval("100kPa").unwrap().display(), "100kPa");
        assert_eq!(i.eval("2.5kg").unwrap().display(), "2.5kg");
    }

    #[test]
    fn si_conversions_render_in_metric() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        assert_eq!(i.eval("1inch").unwrap().display(), "25.4mm");
    }

    #[test]
    fn si_metric_alias_is_equivalent() {
        let mut i = Interpreter::new();
        i.exec("enable metric").unwrap();
        assert_eq!(i.eval("3km").unwrap().display(), "3km");
    }

    #[test]
    fn si_user_binding_shadows_a_unit() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        i.exec("let m = 5").unwrap();
        assert_eq!(i.eval("m").unwrap().display(), "5");
    }

    #[test]
    fn spice_display_upscales_large_magnitudes() {
        assert_eq!(Value::Spice(Mag::Float(2000.0), "m".into()).display(), "2km");
        assert_eq!(Value::Spice(Mag::Float(4.7e6), "ohm".into()).display(), "4.7Mohm");
    }

    #[test]
    fn spice_micro_and_nano_use_proper_si_signs() {
        assert_eq!(Value::Spice(Mag::Float(5e-6), "m".into()).display(), "5µm");
        assert_eq!(Value::Spice(Mag::Float(3e-9), "m".into()).display(), "3nm");
        assert_eq!(Value::Spice(Mag::Float(2.2e-6), "F".into()).display(), "2.2µF");
    }

    #[test]
    fn spice_milliohm_and_megaohm_are_distinguishable() {
        assert_eq!(Value::Spice(Mag::Float(5e-3), "ohm".into()).display(), "5mohm");
        assert_eq!(Value::Spice(Mag::Float(5e6), "ohm".into()).display(), "5Mohm");
    }

    #[test]
    fn si_celsius_converts_to_kelvin() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        let mut k = |src: &str| match i.eval(src).unwrap() {
            Value::Spice(n, u) => {
                assert_eq!(u, "K", "temperature must land in kelvin");
                n.to_f64()
            }
            other => panic!("expected kelvin, got {:?}", other),
        };
        assert!(approx(k("0degC"), 273.15));
        assert!(approx(k("100degC"), 373.15));
        assert!(approx(k("20degC"), 293.15));
    }

    #[test]
    fn si_fahrenheit_converts_to_kelvin() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        let mut k = |src: &str| match i.eval(src).unwrap() {
            Value::Spice(n, u) => {
                assert_eq!(u, "K");
                n.to_f64()
            }
            other => panic!("expected kelvin, got {:?}", other),
        };
        assert!(approx(k("32degF"), 273.15));
        assert!(approx(k("212degF"), 373.15));
        assert!(approx(k("68degF"), 293.15));
    }

    #[test]
    fn si_temperature_scales_interoperate() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        match i.eval("100degC - 212degF").unwrap() {
            Value::Spice(n, u) => {
                assert!(approx(n.to_f64(), 0.0), "100C and 212F are the same temperature, got {}", n.to_f64());
                assert_eq!(u, "K");
            }
            Value::Number(n) => assert!(approx(n, 0.0), "got {}", n),
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn spice_lc_tank_use_case() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("fn L(f, c) {\n    let b = (2 * pi * f)\n    return 1 / ((b*b) * c)\n}").unwrap();
        let v = i.eval("L(2600, 1nF)").unwrap();
        let n = match v {
            Value::Number(n) => n,
            Value::Spice(n, _) => n.to_f64(),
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

    #[test]
    fn si_negative_temperatures_and_the_minus_40_crossover() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        let c = match i.eval("-40degC").unwrap() {
            Value::Spice(n, _) => n.to_f64(),
            o => panic!("{:?}", o),
        };
        let f = match i.eval("-40degF").unwrap() {
            Value::Spice(n, _) => n.to_f64(),
            o => panic!("{:?}", o),
        };
        assert!(approx(c, 233.15), "-40C -> {}", c);
        assert!(approx(f, 233.15), "-40F -> {}", f);
    }
