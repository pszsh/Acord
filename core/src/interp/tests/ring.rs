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
    fn ring_rejects_a_second_argument() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        let e = i.eval("ring(false, 5)").unwrap_err();
        assert!(e.to_string().contains("ring(8)"), "{e:?}");
    }

    #[test]
    fn ring_names_its_forms_when_given_the_wrong_shape() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        let e = i.eval("ring(\"eight\")").unwrap_err();
        assert!(e.to_string().contains("[length, width]"), "{e:?}");
    }

    #[test]
    fn push_fills_ring_in_order() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(3)").unwrap();
        i.exec("buf.push([1, 2, 3].map(|x| x * 2))").unwrap();
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[2, 4, 6]");
    }

    #[test]
    fn push_overwrites_oldest_when_full() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(3)").unwrap();
        i.exec("buf.push([1, 2, 3])").unwrap();
        i.exec("buf.push([4, 5])").unwrap();
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[3, 4, 5]");
    }

    #[test]
    fn push_accepts_a_bare_scalar() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(3)").unwrap();
        i.exec("buf.push(7)").unwrap();
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[7]");
    }

    #[test]
    fn push_rejects_a_run_wider_than_the_ring() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(0)").unwrap();
        assert!(i.exec("buf.push([1])").is_err());
    }

    #[test]
    fn a_ring_and_a_chain_work_together_in_one_function() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let ringer = ring(8)").unwrap();
        i.exec(
            "fn main() {\n    \
             let numbers = [10, 20, 30]\n    \
             ringer.push(numbers.iter().filter(|n| n > 10).map(|n| n * 2))\n    \
             return peek(ringer)\n\
             }",
        )
        .unwrap();
        assert_eq!(i.eval("main()").unwrap().display(), "[40, 60]");
    }

    #[test]
    fn iter_walks_an_array_in_a_for_loop() {
        let mut i = Interpreter::new();
        i.exec("let total = 0").unwrap();
        i.exec("for n in [1, 2, 3].iter() {\n    total = total + n\n}").unwrap();
        assert_eq!(i.eval("total").unwrap().display(), "6");
    }

    #[test]
    fn iter_on_a_ring_snapshots_it() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(5)").unwrap();
        i.exec("buf.push([1, 2, 3])").unwrap();
        assert_eq!(i.eval("buf.iter().map(|n| n * 10)").unwrap().display(), "[10, 20, 30]");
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
        i.exec("let buf = ring!(5)").unwrap();
        i.exec("buf.push([1, 2, 3])").unwrap();
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[1, 2, 3]");
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[1, 2, 3]");
    }

    #[test]
    fn peek_with_count_returns_tail() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(5)").unwrap();
        i.exec("buf.push([1, 2, 3, 4, 5])").unwrap();
        assert_eq!(i.eval("peek(buf, 3)").unwrap().display(), "[3, 4, 5]");
        assert_eq!(i.eval("peek(buf, 99)").unwrap().display(), "[1, 2, 3, 4, 5]");
        assert_eq!(i.eval("peek(buf, 0)").unwrap().display(), "[]");
    }

    #[test]
    fn peek_does_not_consume_between_pushes() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(3)").unwrap();
        i.exec("buf.push([1, 2, 3].map(|x| x * 10))").unwrap();
        i.eval("peek(buf)").unwrap();
        i.exec("buf.push([4].map(|x| x * 10))").unwrap();
        assert_eq!(i.eval("peek(buf)").unwrap().display(), "[20, 30, 40]");
    }

    #[test]
    fn history_matches_peek_semantics() {
        let mut i = Interpreter::new();
        i.exec("use ring").unwrap();
        i.exec("let buf = ring!(5)").unwrap();
        i.exec("buf.push([1, 2, 3])").unwrap();
        assert_eq!(i.eval("history(buf)").unwrap().display(), "[1, 2, 3]");
        assert_eq!(i.eval("history(buf, 2)").unwrap().display(), "[2, 3]");
    }
