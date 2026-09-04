use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn map_user_fn_doubles() {
        let mut i = Interpreter::new();
        i.exec("fn double(x) {\n    return x * 2\n}").unwrap();
        let v = i.eval("map([1, 2, 3], double)").unwrap();
        assert_eq!(v.display(), "[2, 4, 6]");
    }

    #[test]
    fn map_builtin_passthrough() {
        let mut i = Interpreter::new();
        let v = i.eval("map([-1, -4, 9], abs)").unwrap();
        assert_eq!(v.display(), "[1, 4, 9]");
    }

    #[test]
    fn each_returns_void() {
        let mut i = Interpreter::new();
        i.exec("fn noop(x) {\n    return x\n}").unwrap();
        let r = i.exec("each([1, 2, 3], noop)").unwrap();
        assert!(r.is_none());
    }

    #[test]
    fn fold_with_seed() {
        let mut i = Interpreter::new();
        i.exec("fn add(a, b) {\n    return a + b\n}").unwrap();
        let v = i.eval("fold([1, 2, 3, 4], 10, add)").unwrap();
        assert_eq!(v.display(), "20");
    }

    #[test]
    fn fold_empty_returns_seed() {
        let mut i = Interpreter::new();
        i.exec("fn add(a, b) {\n    return a + b\n}").unwrap();
        let v = i.eval("fold([], 42, add)").unwrap();
        assert_eq!(v.display(), "42");
    }

    #[test]
    fn reduce_left() {
        let mut i = Interpreter::new();
        i.exec("fn add(a, b) {\n    return a + b\n}").unwrap();
        let v = i.eval("reduce([1, 2, 3, 4], add)").unwrap();
        assert_eq!(v.display(), "10");
    }

    #[test]
    fn reduce_empty_errors() {
        let mut i = Interpreter::new();
        i.exec("fn add(a, b) {\n    return a + b\n}").unwrap();
        assert!(i.eval("reduce([], add)").is_err());
    }

    #[test]
    fn all_true_when_every_passes() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval("all([1, 2, 3], pos)").unwrap();
        assert_eq!(v.display(), "true");
    }

    #[test]
    fn all_false_short_circuits() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval("all([1, -2, 3], pos)").unwrap();
        assert_eq!(v.display(), "false");
    }

    #[test]
    fn all_empty_is_true() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval("all([], pos)").unwrap();
        assert_eq!(v.display(), "true");
    }

    #[test]
    fn any_true_short_circuits() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval("any([-1, -2, 3], pos)").unwrap();
        assert_eq!(v.display(), "true");
    }

    #[test]
    fn any_empty_is_false() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        let v = i.eval("any([], pos)").unwrap();
        assert_eq!(v.display(), "false");
    }

    #[test]
    fn filter_keeps_predicate_passes() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(i.eval("filter([-1, 2, -3, 4], pos)").unwrap().display(), "[2, 4]");
    }

    #[test]
    fn find_returns_first_match_or_void() {
        let mut i = Interpreter::new();
        i.exec("fn big(x) {\n    return x > 5\n}").unwrap();
        assert_eq!(i.eval("find([1, 6, 9], big)").unwrap().display(), "6");
        assert!(matches!(i.eval("find([1, 2, 3], big)").unwrap(), Value::Void));
    }

    #[test]
    fn take_while_stops_at_first_false() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(i.eval("take_while([1, 2, -3, 4], pos)").unwrap().display(), "[1, 2]");
    }

    #[test]
    fn skip_while_drops_leading_passes() {
        let mut i = Interpreter::new();
        i.exec("fn pos(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(i.eval("skip_while([1, 2, -3, 4], pos)").unwrap().display(), "[-3, 4]");
    }

    #[test]
    fn inspect_returns_input_unchanged() {
        let mut i = Interpreter::new();
        i.exec("fn noop(x) {\n    return x\n}").unwrap();
        assert_eq!(i.eval("inspect([1, 2, 3], noop)").unwrap().display(), "[1, 2, 3]");
    }

    #[test]
    fn flat_map_splats_array_results() {
        let mut i = Interpreter::new();
        i.exec("fn pair(x) {\n    return [x, x * 10]\n}").unwrap();
        assert_eq!(i.eval("flat_map([1, 2, 3], pair)").unwrap().display(),
                   "[1, 10, 2, 20, 3, 30]");
    }

    #[test]
    fn scan_emits_running_accumulator() {
        let mut i = Interpreter::new();
        i.exec("fn add(a, b) {\n    return a + b\n}").unwrap();
        assert_eq!(i.eval("scan([1, 2, 3, 4], 0, add)").unwrap().display(),
                   "[1, 3, 6, 10]");
    }

    #[test]
    fn named_fn_works_in_method_position() {
        let mut i = Interpreter::new();
        i.exec("fn double(x) {\n    return x * 2\n}").unwrap();
        let v = i.eval("[1, 2, 3].map(double)").unwrap();
        assert_eq!(v.display(), "[2, 4, 6]");
    }

    #[test]
    fn named_fns_chain_in_method_position() {
        let mut i = Interpreter::new();
        i.exec("fn double(x) {\n    return x * 2\n}").unwrap();
        i.exec("fn big(x) {\n    return x > 2\n}").unwrap();
        let v = i.eval("[1, 2, 3].filter(big).map(double)").unwrap();
        assert_eq!(v.display(), "[6]");
    }

    #[test]
    fn lambda_maps() {
        let mut i = Interpreter::new();
        let v = i.eval("[1, 2, 3].map(|n| n * 2)").unwrap();
        assert_eq!(v.display(), "[2, 4, 6]");
    }

    #[test]
    fn lambda_chain_from_iter() {
        let mut i = Interpreter::new();
        let v = i.eval("[10, 20, 30].iter().filter(|n| n > 10).map(|n| n * 2)").unwrap();
        assert_eq!(v.display(), "[40, 60]");
    }

    #[test]
    fn lambda_reduces() {
        let mut i = Interpreter::new();
        let v = i.eval("[1, 2, 3, 4].reduce(|a, b| a + b)").unwrap();
        assert_eq!(v.display(), "10");
    }

    #[test]
    fn lambda_captures_enclosing_scope() {
        let mut i = Interpreter::new();
        i.exec("let lim = 15").unwrap();
        let v = i.eval("[10, 20, 30].filter(|n| n > lim)").unwrap();
        assert_eq!(v.display(), "[20, 30]");
    }

    #[test]
    fn lambda_captures_function_locals() {
        let mut i = Interpreter::new();
        i.exec("fn over(xs, lim) {\n    return xs.filter(|n| n > lim)\n}").unwrap();
        assert_eq!(i.eval("over([1, 5, 9], 4)").unwrap().display(), "[5, 9]");
    }

    #[test]
    fn lambda_takes_a_block_body() {
        let mut i = Interpreter::new();
        let v = i.eval("[1, 2, 3].map(|n| {\n    let d = n * 2\n    return d + 1\n})").unwrap();
        assert_eq!(v.display(), "[3, 5, 7]");
    }

    #[test]
    fn builtin_name_is_a_function_value() {
        let mut i = Interpreter::new();
        let v = i.eval("[-1, -4, 9].map(abs)").unwrap();
        assert_eq!(v.display(), "[1, 4, 9]");
    }

    #[test]
    fn lambda_sorts_by_key() {
        let mut i = Interpreter::new();
        let v = i.eval("[3, 1, 2].sort_by(|n| 0 - n)").unwrap();
        assert_eq!(v.display(), "[3, 2, 1]");
    }

    #[test]
    fn lambda_flat_maps_then_maps() {
        let mut i = Interpreter::new();
        let v = i.eval("[[1, 2], [3]].flat_map(|a| a).map(|n| n * 10)").unwrap();
        assert_eq!(v.display(), "[10, 20, 30]");
    }

    #[test]
    fn lambda_arity_mismatch_is_reported() {
        let mut i = Interpreter::new();
        let e = i.eval("[1, 2].map(|a, b| a + b)").unwrap_err();
        assert!(e.to_string().contains("expects 2 arguments"), "{e:?}");
    }

    #[test]
    fn non_function_in_fn_slot_is_reported() {
        let mut i = Interpreter::new();
        let e = i.eval("[1, 2].map(3)").unwrap_err();
        assert!(e.to_string().contains("must be a function"), "{e:?}");
    }

    #[test]
    fn lambda_is_a_value_that_can_be_bound() {
        let mut i = Interpreter::new();
        i.exec("let twice = |n| n * 2").unwrap();
        assert_eq!(i.eval("[1, 2, 3].map(twice)").unwrap().display(), "[2, 4, 6]");
    }

    #[test]
    fn a_bound_closure_can_be_called_directly() {
        let mut i = Interpreter::new();
        i.exec("let g = |n| n * 2").unwrap();
        assert_eq!(i.eval("g(5)").unwrap().display(), "10");
    }

    #[test]
    fn a_stray_pipe_is_still_reported() {
        let mut i = Interpreter::new();
        let e = i.eval("1 | 2").unwrap_err();
        assert!(e.to_string().contains("did you mean '||'"), "{e:?}");
    }

    #[test]
    fn a_closure_round_trips_through_spit() {
        let mut i = Interpreter::new();
        i.exec("fn f(xs) {\n    return xs.map(|n| n * 2)\n}").unwrap();
        assert_eq!(
            i.eval("f.spit()").unwrap().display(),
            "fn f(xs) {\n    return xs.map(|n| n * 2)\n}"
        );
    }

    #[test]
    fn a_closure_displays_as_its_parameter_list() {
        let mut i = Interpreter::new();
        i.exec("let g = |n| n * 2").unwrap();
        assert_eq!(i.eval("g").unwrap().display(), "|n|");
    }

    #[test]
    fn lambda_each_returns_void() {
        let mut i = Interpreter::new();
        assert!(matches!(i.eval("[1, 2].each(|n| n)").unwrap(), Value::Void));
    }
