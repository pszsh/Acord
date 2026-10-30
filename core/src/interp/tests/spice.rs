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
        assert_eq!(v.display(), "80Hz");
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
        assert!(approx(scale("100MHz"), 1e8));
        assert!(approx(scale("100mHz"), 0.1));
        assert!(approx(scale("2bHz"), 2e9));
        assert!(approx(scale("2BHz"), 2e9));
        assert!(approx(scale("3THz"), 3e12));
        assert!(approx(scale("3tHz"), 3e12));
        assert!(approx(scale("5PHz"), 5e15));
        assert!(approx(scale("5pHz"), 5e-12));
    }

    #[test]
    fn spice_prefixes_reach_quecto_and_quetta() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let mut scale = |src: &str| match i.eval(src).unwrap() {
            Value::Spice(n, _) => n.to_f64(),
            other => panic!("expected a spice value, got {:?}", other),
        };
        let small = ["2q", "2r", "2y", "2z", "2a", "2f"].map(&mut scale);
        assert_eq!(small, [2e-30, 2e-27, 2e-24, 2e-21, 2e-18, 2e-15]);
        let large = ["2G", "2E", "2Z", "2Y", "2ronna", "2Q"].map(&mut scale);
        assert_eq!(large, [2e9, 2e18, 2e21, 2e24, 2e27, 2e30]);
        assert!(matches!(i.eval("2E5").unwrap(), Value::Number(n) if n == 2e5), "2E5 is an exponent, not exa");
        let shown = [2e-30, 2e-27, 2e-21, 2e-18, 2e18, 2e27, 2e30, 2e33].map(|n| Value::Spice(Mag::Float(n), "F".into()).display());
        assert_eq!(shown, ["2qF", "2rF", "2zF", "2aF", "2EF", "2ronnaF", "2QF", "2000QF"]);
    }

    #[test]
    fn spice_r_alone_stays_ohms_ronna_takes_its_full_name_and_lowercase_f_is_femto() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let mut parts = |src: &str| match i.eval(src).unwrap() {
            Value::Spice(n, unit) => (n.to_f64(), unit),
            other => panic!("expected a spice value, got {:?}", other),
        };
        let parsed = ["10R", "3ronnaF", "1f", "1F", "3fF"].map(&mut parts);
        let fixed = |n: f64, unit: &str| (n, unit.to_string());
        assert_eq!(parsed, [fixed(10.0, "R"), fixed(3.0 * 1e27, "F"), fixed(1e-15, ""), fixed(1.0, "F"), fixed(3.0 * 1e-15, "F")]);
    }

    #[test]
    fn spice_units_are_read_in_the_case_they_are_written() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        let mut parts = |src: &str| match i.eval(src).unwrap() {
            Value::Spice(n, unit) => (n.to_f64(), unit),
            other => panic!("expected a spice value, got {:?}", other),
        };
        let read = ["1M", "1m", "1MHz", "1mHz", "2kohm", "2kΩ", "1fF"].map(&mut parts);
        let fixed = |n: f64, unit: &str| (n, unit.to_string());
        assert_eq!(read, [fixed(1e6, ""), fixed(1e-3, ""), fixed(1e6, "Hz"), fixed(1e-3, "Hz"), fixed(2e3, "ohm"), fixed(2e3, "Ω"), fixed(1e-15, "F")]);
        let refused = ["1mhz", "1MHZ", "2kOHM", "1ff"].map(|src| i.eval(src).map(|v| v.display()).map_err(|e| e.to_string()));
        let undefined = |name: &str| Err(format!("undefined variable '{name}'"));
        assert_eq!(refused, [undefined("mhz"), undefined("MHZ"), undefined("kOHM"), undefined("ff")]);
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
    fn unit_add_mismatched_is_refused() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        assert_eq!(i.eval("1F + 2H").map(|v| v.display()).map_err(|e| e.to_string()), Err("F and H are different units".to_string()));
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

#[test]
fn aggregates_of_quantities_keep_their_unit_and_count_them() {
    let mut i = Interpreter::new();
    i.exec("enable spice").expect("spice enables");
    let shown = |i: &mut Interpreter, e: &str| i.eval(e).map(|v| v.display()).map_err(|e| e.to_string());
    assert_eq!(
        ["sum([1nF, 2nF])", "avg([1V, 3V])", "min([3V, 1V])", "max([3V, 1V])", "count([1V, 2V])", "std_devp([1V, 3V])", "std_devp([1V, 3nF])", "sum([1, 2])"]
            .map(|e| shown(&mut i, e)),
        [
            Ok("3nF".to_string()),
            Ok("2V".to_string()),
            Ok("1V".to_string()),
            Ok("3V".to_string()),
            Ok("2".to_string()),
            Ok("1V".to_string()),
            Err("std_devp() needs every value in the same unit".to_string()),
            Ok("3".to_string()),
        ],
    );
}

#[test]
fn quantities_in_different_units_are_neither_added_nor_ordered_nor_equal() {
    let mut i = Interpreter::new();
    i.exec("enable spice").expect("spice enables");
    let shown = |i: &mut Interpreter, e: &str| i.eval(e).map(|v| v.display()).map_err(|e| e.to_string());
    assert_eq!(
        ["1nF + 2V", "1nF < 2V", "2V - 1nF", "1nF + 2nF", "1V == 1F", "1nF + 2"].map(|e| shown(&mut i, e)),
        [
            Err("F and V are different units".to_string()),
            Err("F and V are different units".to_string()),
            Err("V and F are different units".to_string()),
            Ok("3nF".to_string()),
            Ok("false".to_string()),
            Ok("2.000000001F".to_string()),
        ],
    );
}

