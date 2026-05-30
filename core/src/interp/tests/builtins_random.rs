use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn rand_unit_range() {
        let mut i = Interpreter::new();
        i.exec_line("seed(42)").unwrap();
        for _ in 0..20 {
            let v = i.eval_expr_str("rand()").unwrap();
            match v {
                Value::Number(n) => assert!(n >= 0.0 && n < 1.0, "rand() = {}", n),
                _ => panic!("rand() should return Number"),
            }
        }
    }

    #[test]
    fn rand_integer_bound() {
        let mut i = Interpreter::new();
        i.exec_line("seed(7)").unwrap();
        for _ in 0..30 {
            let v = i.eval_expr_str("rand(10)").unwrap();
            match v {
                Value::Number(n) => assert!(n >= 0.0 && n < 10.0 && n == n.trunc()),
                _ => panic!(),
            }
        }
    }

    #[test]
    fn rand_lo_hi_range() {
        let mut i = Interpreter::new();
        i.exec_line("seed(99)").unwrap();
        for _ in 0..30 {
            let v = i.eval_expr_str("rand(5, 8)").unwrap();
            match v {
                Value::Number(n) => assert!(n >= 5.0 && n < 8.0),
                _ => panic!(),
            }
        }
    }

    #[test]
    fn rand_picks_from_array() {
        let mut i = Interpreter::new();
        i.exec_line("seed(1)").unwrap();
        let v = i.eval_expr_str("rand([10, 20, 30])").unwrap();
        match v {
            Value::Number(n) => assert!(n == 10.0 || n == 20.0 || n == 30.0),
            _ => panic!(),
        }
    }

    #[test]
    fn rand_seed_is_deterministic() {
        let mut a = Interpreter::new();
        a.exec_line("seed(12345)").unwrap();
        let va = a.eval_expr_str("rand()").unwrap();
        a.exec_line("seed(12345)").unwrap();
        let vb = a.eval_expr_str("rand()").unwrap();
        match (va, vb) {
            (Value::Number(x), Value::Number(y)) => assert_eq!(x.to_bits(), y.to_bits()),
            _ => panic!(),
        }
    }

    #[test]
    fn rand_method_call_on_array() {
        let mut i = Interpreter::new();
        i.exec_line("seed(3)").unwrap();
        let v = i.eval_expr_str("[1, 2, 3, 4, 5].rand()").unwrap();
        match v {
            Value::Number(n) => assert!((1.0..=5.0).contains(&n)),
            _ => panic!(),
        }
    }
