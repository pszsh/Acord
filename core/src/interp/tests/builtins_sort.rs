use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn infinities_and_nan_sort_by_value_beside_a_bignum_as_they_do_among_floats() {
        let mut i = Interpreter::new();
        i.exec("let inf = 1e308 * 10\nlet nan = inf - inf").expect("the floats are made");
        assert_eq!(
            [i.eval("sort([2^60, nan, 3, inf, -inf])"), i.eval("sort([2^52, nan, 3, inf, -inf])")]
                .map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [
                Ok("[-inf, 3, 1152921504606846976, inf, NaN]".to_string()),
                Ok("[-inf, 3, 4503599627370496, inf, NaN]".to_string()),
            ],
        );
    }

    #[test]
    fn quantities_sort_by_magnitude_in_one_unit() {
        let mut i = Interpreter::new();
        i.exec("enable spice").expect("spice enables");
        assert_eq!(
            [i.eval("sort([10V, 2V, 1V])"), i.eval("sort([10V, 2nF])")].map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [Ok("[1V, 2V, 10V]".to_string()), Err("sort() needs every value in the same unit".to_string())],
        );
    }

    #[test]
    fn sort_by_keeps_every_item_whatever_its_key() {
        let mut i = Interpreter::new();
        i.exec("let inf = 1e308 * 10\nlet keys = [3, inf - inf, 1]").expect("the keys are made");
        assert_eq!(
            [
                i.eval("sort_by([0, 1, 2], |k| keys[k])"),
                i.eval("sort_by([[2], [1], [3]], |a| a)"),
                i.eval("sort_by([0, 1, 2], |k| [3, 2, 1][k])"),
            ]
            .map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [Ok("[2, 0, 1]".to_string()), Ok("[[1], [2], [3]]".to_string()), Ok("[2, 1, 0]".to_string())],
        );
    }

    #[test]
    fn sort_numeric_ascending() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("sort([3, 1, 4, 1, 5, 9, 2, 6])").unwrap().display(),
                   "[1, 1, 2, 3, 4, 5, 6, 9]");
    }

    #[test]
    fn sort_by_user_key() {
        let mut i = Interpreter::new();
        i.exec("fn neg(x) {\n    return 0 - x\n}").unwrap();
        assert_eq!(i.eval("sort_by([1, 2, 3], neg)").unwrap().display(),
                   "[3, 2, 1]");
    }

    #[test]
    fn numbers_with_nan_among_them_sort_into_one_order_with_nan_after_every_number() {
        let sorted = |xs: &[f64]| {
            let mut items: Vec<Value> = xs.iter().map(|&x| Value::Number(x)).collect();
            crate::interp::builtins::sort::sort_values(&mut items).expect("numbers sort");
            items.iter().map(|v| match v {
                Value::Number(n) if n.is_nan() => "nan".to_string(),
                other => other.display(),
            }).collect::<Vec<_>>()
        };
        let mixed: Vec<f64> = (0..40).map(|k| match k % 5 {
            0 if k % 2 == 0 => f64::NAN,
            0 => -f64::NAN,
            r => f64::from(40 - k) + f64::from(r) / 10.0,
        }).collect();
        let shown = sorted(&mixed);
        let numbers: Vec<f64> = shown.iter().filter(|s| *s != "nan").map(|s| s.parse().expect("a number shows as a number")).collect();
        let ordered = numbers.windows(2).all(|w| w[0] <= w[1]);
        let nan_last = shown.iter().skip(numbers.len()).all(|s| s == "nan");
        assert_eq!((numbers.len(), ordered, nan_last), (32, true, true));
    }
