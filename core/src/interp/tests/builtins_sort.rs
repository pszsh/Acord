use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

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
