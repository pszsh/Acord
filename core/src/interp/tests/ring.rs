use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn ring_requires_use_ring() {
        let mut i = Interpreter::new();
        assert!(i.eval("ring(4)").is_err());
    }

    #[test]
    fn ring_flat_single_arg() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        let r = i.eval("ring(4)").unwrap();
        match r {
            Value::Ring(buf) => {
                let b = buf.borrow();
                assert_eq!(b.volume, 4);
                assert!(b.shape.is_none());
                assert_eq!(b.slots.len(), 4);
            }
            _ => panic!("expected ring"),
        }
    }

    #[test]
    fn ring_rect_from_pair() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        let r = i.eval("ring([3, 4])").unwrap();
        match r {
            Value::Ring(buf) => {
                let b = buf.borrow();
                assert_eq!(b.volume, 12);
                assert_eq!(b.shape, Some((3, 4)));
            }
            _ => panic!("expected ring"),
        }
    }

    #[test]
    fn ring_bang_sugar_parses() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        let r = i.eval("ring!(4)").unwrap();
        match r {
            Value::Ring(buf) => assert_eq!(buf.borrow().volume, 4),
            _ => panic!("expected ring"),
        }
    }

    #[test]
    fn ring_false_volume_form() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        let r = i.eval("ring(false, 5)").unwrap();
        match r {
            Value::Ring(buf) => {
                let b = buf.borrow();
                assert_eq!(b.volume, 5);
                assert!(b.shape.is_none());
            }
            _ => panic!("expected ring"),
        }
    }

    #[test]
    fn iter_fills_ring_in_order() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("fn double(x) {\n    return x * 2\n}").unwrap();
        i.exec("let buf = ring!(3)").unwrap();
        i.exec("iter([1, 2, 3], double, buf)").unwrap();
        let v = i.eval("buf").unwrap();
        assert!(v.display().contains("2") && v.display().contains("4") && v.display().contains("6"));
    }

    #[test]
    fn iter_overwrites_oldest_when_full() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("fn id(x) {\n    return x\n}").unwrap();
        i.exec("let buf = ring!(3)").unwrap();
        i.exec("iter([1, 2, 3, 4, 5], id, buf)").unwrap();
        let v = i.eval("buf").unwrap();
        let s = v.display();
        // expect [3, 4, 5]
        assert!(s.contains("3") && s.contains("4") && s.contains("5"));
        assert!(!s.contains("1, 2"));
    }

    #[test]
    fn iter_rejects_push_into_zero_volume() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("fn id(x) {\n    return x\n}").unwrap();
        i.exec("let buf = ring!(0)").unwrap();
        assert!(i.exec("iter([1], id, buf)").is_err());
    }

    #[test]
    fn peek_requires_use_ring() {
        let mut i = Interpreter::new();
        i.exec("let buf = 1").unwrap();
        assert!(i.eval("peek(buf)").is_err());
    }

    #[test]
    fn peek_clones_full_ring() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("fn id(x) {\n    return x\n}").unwrap();
        i.exec("let buf = ring!(5)").unwrap();
        i.exec("iter([1, 2, 3], id, buf)").unwrap();
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[1, 2, 3]");
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[1, 2, 3]");
    }

    #[test]
    fn peek_with_count_returns_tail() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("fn id(x) {\n    return x\n}").unwrap();
        i.exec("let buf = ring!(5)").unwrap();
        i.exec("iter([1, 2, 3, 4, 5], id, buf)").unwrap();
        assert_eq!(i.eval("peek(buf, 3)").unwrap().display(), "[3, 4, 5]");
        assert_eq!(i.eval("peek(buf, 99)").unwrap().display(), "[1, 2, 3, 4, 5]");
        assert_eq!(i.eval("peek(buf, 0)").unwrap().display(), "[]");
    }

    #[test]
    fn peek_does_not_consume_during_iter() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("fn step(x) {\n    return x * 10\n}").unwrap();
        i.exec("let buf = ring!(3)").unwrap();
        i.exec("iter([1, 2, 3], step, buf)").unwrap();
        i.eval("peek(buf)").unwrap();
        i.exec("iter([4], step, buf)").unwrap();
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[20, 30, 40]");
    }

    #[test]
    fn history_matches_peek_semantics() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("fn id(x) {\n    return x\n}").unwrap();
        i.exec("let buf = ring!(5)").unwrap();
        i.exec("iter([1, 2, 3], id, buf)").unwrap();
        assert_eq!(i.eval("history(buf)").unwrap().display(), "[1, 2, 3]");
        assert_eq!(i.eval("history(buf, 2)").unwrap().display(), "[2, 3]");
    }
