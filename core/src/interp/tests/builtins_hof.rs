use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn map_user_fn_doubles() {
        let mut i = Interpreter::new();
        i.exec_line("fn double(x) {\n    return x * 2\n}").unwrap();
        let v = i.eval_expr_str("map([1, 2, 3], double)").unwrap();
        assert_eq!(v.display(), "[2, 4, 6]");
    }

    #[test]
    fn map_builtin_passthrough() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("map([-1, -4, 9], abs)").unwrap();
        assert_eq!(v.display(), "[1, 4, 9]");
    }

    #[test]
    fn each_returns_void() {
        let mut i = Interpreter::new();
        i.exec_line("fn noop(x) {\n    return x\n}").unwrap();
        let r = i.exec_line("each([1, 2, 3], noop)").unwrap();
        assert!(r.is_none());
    }

    #[test]
    fn fold_with_seed() {
        let mut i = Interpreter::new();
        i.exec_line("fn add(a, b) {\n    return a + b\n}").unwrap();
        let v = i.eval_expr_str("fold([1, 2, 3, 4], 10, add)").unwrap();
        assert_eq!(v.display(), "20");
    }

    #[test]
    fn fold_empty_returns_seed() {
        let mut i = Interpreter::new();
        i.exec_line("fn add(a, b) {\n    return a + b\n}").unwrap();
        let v = i.eval_expr_str("fold([], 42, add)").unwrap();
        assert_eq!(v.display(), "42");
    }

    #[test]
    fn reduce_left() {
        let mut i = Interpreter::new();
        i.exec_line("fn add(a, b) {\n    return a + b\n}").unwrap();
        let v = i.eval_expr_str("reduce([1, 2, 3, 4], add)").unwrap();
        assert_eq!(v.display(), "10");
    }

    #[test]
    fn reduce_empty_errors() {
        let mut i = Interpreter::new();
        i.exec_line("fn add(a, b) {\n    return a + b\n}").unwrap();
        assert!(i.eval_expr_str("reduce([], add)").is_err());
    }

    #[test]
    fn all_true_when_every_passes() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval_expr_str("all([1, 2, 3], pos)").unwrap();
        assert_eq!(v.display(), "true");
    }

    #[test]
    fn all_false_short_circuits() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval_expr_str("all([1, -2, 3], pos)").unwrap();
        assert_eq!(v.display(), "false");
    }

    #[test]
    fn all_empty_is_true() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval_expr_str("all([], pos)").unwrap();
        assert_eq!(v.display(), "true");
    }

    #[test]
    fn any_true_short_circuits() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval_expr_str("any([-1, -2, 3], pos)").unwrap();
        assert_eq!(v.display(), "true");
    }

    #[test]
    fn any_empty_is_false() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval_expr_str("any([], pos)").unwrap();
        assert_eq!(v.display(), "false");
    }

    #[test]
    fn filter_keeps_predicate_passes() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(i.eval_expr_str("filter([-1, 2, -3, 4], pos)").unwrap().display(), "[2, 4]");
    }

    #[test]
    fn find_returns_first_match_or_void() {
        let mut i = Interpreter::new();
        i.exec_line("fn big(x) {\n    return x > 5\n}").unwrap();
        assert_eq!(i.eval_expr_str("find([1, 6, 9], big)").unwrap().display(), "6");
        assert!(matches!(i.eval_expr_str("find([1, 2, 3], big)").unwrap(), Value::Void));
    }

    #[test]
    fn take_while_stops_at_first_false() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(i.eval_expr_str("take_while([1, 2, -3, 4], pos)").unwrap().display(), "[1, 2]");
    }

    #[test]
    fn skip_while_drops_leading_passes() {
        let mut i = Interpreter::new();
        i.exec_line("fn pos(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(i.eval_expr_str("skip_while([1, 2, -3, 4], pos)").unwrap().display(), "[-3, 4]");
    }

    #[test]
    fn inspect_returns_input_unchanged() {
        let mut i = Interpreter::new();
        i.exec_line("fn noop(x) {\n    return x\n}").unwrap();
        assert_eq!(i.eval_expr_str("inspect([1, 2, 3], noop)").unwrap().display(), "[1, 2, 3]");
    }

    #[test]
    fn flat_map_splats_array_results() {
        let mut i = Interpreter::new();
        i.exec_line("fn pair(x) {\n    return [x, x * 10]\n}").unwrap();
        assert_eq!(i.eval_expr_str("flat_map([1, 2, 3], pair)").unwrap().display(),
                   "[1, 10, 2, 20, 3, 30]");
    }

    #[test]
    fn scan_emits_running_accumulator() {
        let mut i = Interpreter::new();
        i.exec_line("fn add(a, b) {\n    return a + b\n}").unwrap();
        assert_eq!(i.eval_expr_str("scan([1, 2, 3, 4], 0, add)").unwrap().display(),
                   "[1, 3, 6, 10]");
    }
