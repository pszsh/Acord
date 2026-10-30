#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn error_undefined_variable() {
        let result = eval("/= undefined_var");
        assert!(result.contains("error"), "should error: {}", result);
        assert!(result.contains("undefined variable"), "{}", result);
    }

    #[test]
    fn error_recovery() {
        let input = "let x = bad_var\nlet y = 5\n/= y";
        let result = eval(input);
        assert!(result.contains("5"), "should recover and eval y: {}", result);
    }

    #[test]
    fn error_undefined_function() {
        let result = eval("/= nope(1, 2)");
        assert!(result.contains("error"), "should error: {}", result);
    }

    #[test]
    fn multiple_evals() {
        let input = "let a = 3\n/= a\nlet b = 7\n/= a + b";
        assert_eq!(eval(input), "3, 10");
    }

#[test]
fn panic_fails_with_its_own_message_and_with_none_says_it_was_explicit() {
    assert_eq!(eval_one("panic!(\"out of range\")"), "error: out of range");
    assert_eq!(eval_one("panic!()"), "error: explicit panic");
}

#[test]
fn assert_fails_with_its_condition_or_its_message_and_a_true_one_passes() {
    assert_eq!(eval_one("assert!(1 > 2)"), "error: assertion failed: 1 > 2");
    assert_eq!(eval_one("assert!(1 > 2, \"too small\")"), "error: too small");
    assert_eq!(eval_one("[assert!(2 > 1), 5][1]"), "5");
}

#[test]
fn assert_eq_shows_both_values_when_they_differ_and_passes_when_they_are_equal() {
    assert_eq!(eval_one("assert_eq!(1, 2)"), "error: assertion `left == right` failed (left: 1, right: 2)");
    assert_eq!(eval_one("assert_eq!(\"a\", \"b\", \"names differ\")"), "error: names differ (left: \"a\", right: \"b\")");
    assert_eq!(eval_one("[assert_eq!([1, 2], [1, 2]), 5][1]"), "5");
}
