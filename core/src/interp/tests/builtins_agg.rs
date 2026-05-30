use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn sum_on_literal_array() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("sum([1, 2, 3, 4])").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 10.0));
    }

    #[test]
    fn sum_on_range() {
        let mut i = Interpreter::new();
        i.register_table("t", vec![
            vec!["1".into(), "2".into()],
            vec!["3".into(), "4".into()],
        ]);
        let v = i.eval_expr_str("sum(@t:A1:B2)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 10.0));
    }

    #[test]
    fn sum_skips_non_numeric() {
        let mut i = Interpreter::new();
        i.register_table("t", vec![
            vec!["label".into(), "3".into()],
            vec!["10".into(), "hello".into()],
        ]);
        let v = i.eval_expr_str("sum(@t)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 13.0));
    }

    #[test]
    fn avg_basic() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("avg([2, 4, 6])").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 4.0));
    }

    #[test]
    fn avg_on_empty_errors() {
        let mut i = Interpreter::new();
        assert!(i.eval_expr_str("avg([])").is_err());
    }

    #[test]
    fn min_and_max() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("min([5, 2, 8, 1, 9])").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 1.0));
        let v = i.eval_expr_str("max([5, 2, 8, 1, 9])").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 9.0));
    }

    #[test]
    fn count_on_mixed_range() {
        let mut i = Interpreter::new();
        i.register_table("t", vec![
            vec!["1".into(), "2".into(), "hello".into()],
            vec!["3".into(), "".into(),  "4".into()],
        ]);
        let v = i.eval_expr_str("count(@t)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 4.0));
    }

    #[test]
    fn std_devp_matches_formula() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("std_devp([2, 4, 4, 4, 5, 5, 7, 9])").unwrap();
        match v {
            Value::Number(n) => assert!(approx(n, 2.0), "got {}", n),
            _ => panic!("not a number"),
        }
    }

    #[test]
    fn std_devs_differs_from_std_devp() {
        let mut i = Interpreter::new();
        let p = match i.eval_expr_str("std_devp([1, 2, 3, 4])").unwrap() {
            Value::Number(n) => n,
            _ => panic!(),
        };
        let s = match i.eval_expr_str("std_devs([1, 2, 3, 4])").unwrap() {
            Value::Number(n) => n,
            _ => panic!(),
        };
        assert!(s > p, "sample ({}) should exceed population ({})", s, p);
    }

    #[test]
    fn std_devs_needs_two_values() {
        let mut i = Interpreter::new();
        assert!(i.eval_expr_str("std_devs([5])").is_err());
    }

    #[test]
    fn aggregate_rejects_zero_or_many_args() {
        let mut i = Interpreter::new();
        assert!(i.eval_expr_str("sum()").is_err());
        assert!(i.eval_expr_str("avg(1, 2)").is_err());
    }
