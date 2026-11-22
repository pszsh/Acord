use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn variable_binding() {
        let input = "let x = 5\n/= x + 10";
        assert_eq!(eval(input), "15");
    }

    #[test]
    fn variable_reassignment() {
        let input = "let x = 5\nx = 10\n/= x";
        assert_eq!(eval(input), "10");
    }

    #[test]
    fn while_loop() {
        let input = "let i = 0\nlet sum = 0\nwhile (i < 10) {\n    sum = sum + i\n    i = i + 1\n}\n/= sum";
        assert_eq!(eval(input), "45");
    }

    #[test]
    fn a_configured_iteration_limit_stops_an_endless_loop() {
        let mut i = crate::interp::Interpreter::new();
        i.set_limits(crate::interp::limits::Limits { call_depth: None, iterations: Some(1000), number_digits: None });
        let ran = i.exec("let i = 0\nwhile (true) {\n    i = i + 1\n}").map(|_| ()).map_err(|e| e.to_string());
        assert_eq!(ran, Err("loop exceeded 1000 iterations".to_string()));
    }

    #[test]
    fn without_limits_a_loop_runs_as_long_as_it_is_written_to() {
        let input = "let i = 0\nwhile (i < 1500) {\n    i = i + 1\n}\n/= i";
        assert_eq!(eval(input), "1500");
    }

    #[test]
    fn if_true() {
        let input = "let x = 10\nif (x > 5) {\n    x = 100\n}\n/= x";
        assert_eq!(eval(input), "100");
    }

    #[test]
    fn if_false() {
        let input = "let x = 3\nif (x > 5) {\n    x = 100\n}\n/= x";
        assert_eq!(eval(input), "3");
    }

    #[test]
    fn if_else() {
        let input = "let x = 3\nif (x > 5) {\n    x = 100\n} else {\n    x = 0\n}\n/= x";
        assert_eq!(eval(input), "0");
    }

    #[test]
    fn if_else_chain() {
        let input = "\
let x = 5
let r = 0
if (x > 10) {
    r = 3
} else if (x > 3) {
    r = 2
} else {
    r = 1
}
/= r";
        assert_eq!(eval(input), "2");
    }

    #[test]
    fn if_without_parens() {
        let input = "let x = 10\nif x > 5 {\n    x = 100\n}\n/= x";
        assert_eq!(eval(input), "100");
    }

    #[test]
    fn for_loop_array() {
        let input = "let sum = 0\nfor x in [1, 2, 3, 4, 5] {\n    sum = sum + x\n}\n/= sum";
        assert_eq!(eval(input), "15");
    }

    #[test]
    fn for_loop_range() {
        let input = "let sum = 0\nfor i in 0..5 {\n    sum = sum + i\n}\n/= sum";
        assert_eq!(eval(input), "10");
    }

    #[test]
    fn for_loop_range_fn() {
        let input = "let sum = 0\nfor i in range(1, 6) {\n    sum = sum + i\n}\n/= sum";
        assert_eq!(eval(input), "15");
    }

    #[test]
    fn for_loop_does_not_leak_var() {
        let mut i = Interpreter::new();
        i.exec("let x = [1, 2, 3]").unwrap();
        i.exec("for x in 0..3 { let _ = x }").unwrap();
        let after = i.get_var("x").unwrap();
        assert!(matches!(after, Value::Array(_)), "for loop leaked: x is now {:?}", after);
    }

    #[test]
    fn for_loop_in_while_with_shadowing() {
        let mut i = Interpreter::new();
        i.exec("let pos = [10, 20, 30, 40]").unwrap();
        i.exec("let count = 0").unwrap();
        i.exec("let iters = 0").unwrap();
        i.exec("while iters < 2 {\n    for pos in 0..len(pos) {\n        count = count + 1\n    }\n    iters = iters + 1\n}").unwrap();
        let count = i.get_var("count").unwrap();
        assert!(matches!(count, Value::Number(n) if n == 8.0),
            "expected 8 inner iterations, got {:?}", count);
    }

    #[test]
    fn function_def_and_call() {
        let input = "fn add(a, b) {\n    a + b\n}\n/= add(3, 4)";
        assert_eq!(eval(input), "7");
    }

    #[test]
    fn function_calling_function() {
        let input = "fn double(x) {\n    x * 2\n}\nfn quad(x) {\n    double(double(x))\n}\n/= quad(5)";
        assert_eq!(eval(input), "20");
    }

    #[test]
    fn return_from_function() {
        let input = "\
fn first_positive(a, b) {
    if (a > 0) {
        return a
    }
    if (b > 0) {
        return b
    }
    return 0
}
/= first_positive(-1, 5)";
        assert_eq!(eval(input), "5");
    }

    #[test]
    fn return_early_from_loop() {
        let input = "\
fn find(arr, target) {
    for x in arr {
        if (x == target) {
            return x
        }
    }
    return -1
}
/= find([1, 2, 3, 4], 3)";
        assert_eq!(eval(input), "3");
    }

    #[test]
    fn complex_while_with_function() {
        let input = "\
fn fib(n) {
    let a = 0
    let b = 1
    let i = 0
    while (i < n) {
        let tmp = b
        b = a + b
        a = tmp
        i = i + 1
    }
    a
}
/= fib(10)";
        assert_eq!(eval(input), "55");
    }

    #[test]
    fn string_variable() {
        let input = "let x = \"hello\"\nlet y = \"world\"\n/= x + \" \" + y";
        assert_eq!(eval(input), "hello world");
    }

    #[test]
    fn fn_returning_array_round_trips() {
        let mut i = Interpreter::new();
        i.exec("fn dup(x) {\n    return [x, x]\n}").unwrap();
        assert_eq!(i.eval("dup(7)").unwrap().display(), "[7, 7]");
    }

    #[test]
    fn let_with_params_is_regular_fn_def() {
        let mut i = Interpreter::new();
        i.exec("let double(x) = x * 2").unwrap();
        assert!(i.fns.contains_key("double"));
        let v = i.eval("double(21)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 42.0));
    }

    #[test]
    fn deep_recursion_grows_stack_without_overflow() {
        let mut i = Interpreter::new();
        i.exec("fn rec(n) { if n <= 0 { return 0 } return n + rec(n - 1) }").unwrap();
        let v = i.eval("rec(800)").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 320400.0));
    }

    #[test]
    fn a_configured_depth_limit_stops_runaway_recursion() {
        let mut i = Interpreter::new();
        i.set_limits(crate::interp::limits::Limits { call_depth: Some(1000), iterations: None, number_digits: None });
        i.exec("fn loop_rec(n) { return loop_rec(n + 1) }").unwrap();
        let err = i.eval("loop_rec(0)").unwrap_err().to_string();
        assert_eq!(err, "maximum call depth exceeded");
    }

#[test]
fn a_chain_fifty_thousand_deep_is_evaluated_defined_held_in_a_closure_and_dropped_on_a_test_threads_stack() {
    let chain = format!("1{}", "+1".repeat(50_000));
    let mut i = Interpreter::new();
    let evaluated = i.eval(&chain).map(|v| v.display()).map_err(|e| e.to_string());
    i.exec(&format!("fn long() {{\n    return {chain}\n}}\nlet held = |x| x + {chain}")).map_err(|e| e.to_string()).expect("the chain defines a function and a closure");
    let called = i.eval("long() + held(1)").map(|v| v.display()).map_err(|e| e.to_string());
    let program = crate::interp::parse_program(&format!("fn copy() {{\n    return {chain}\n}}")).expect("the chain parses");
    let same = program.clone() == program;
    drop(program);
    drop(i);
    assert_eq!((evaluated, called, same), (Ok("50001".to_string()), Ok("100003".to_string()), true));
}

#[test]
fn an_expression_nested_two_thousand_deep_parses_and_evaluates_on_a_test_threads_stack() {
    let answer = |src: String| Interpreter::new().eval(&src).map(|v| v.display()).map_err(|e| e.to_string());
    let deep = 2000;
    assert_eq!(
        [answer(format!("{}1{}", "(".repeat(deep), ")".repeat(deep))), answer(format!("1{}", "+1".repeat(deep)))],
        [Ok("1".to_string()), Ok("2001".to_string())],
    );
}
