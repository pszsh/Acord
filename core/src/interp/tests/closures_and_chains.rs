mod parse_lambda {
    use crate::interp::tests::expectation::session;

    #[test]
    fn a_closure_literal_is_a_value() {
        session()
            .eval("|n| n * 2")
            .is("|n|")
            .expect("a closure literal evaluates to a function value");

        session()
            .eval("1 | 2")
            .fails("unexpected '|', did you mean '||'?")
            .expect("a lone pipe is not a closure, and must not be swallowed silently");
    }

    mod from_a_closure_literal_is_a_value {
        use crate::interp::tests::expectation::session;

        #[test]
        fn parameters_are_kept_in_the_order_written() {
            session()
                .eval("|a, b| a + b")
                .is("|a, b|")
                .expect("every parameter survives, in order");

            session()
                .eval("|a b| a")
                .fails("expected ',' or '|' in closure parameters, got Ident(\"b\")")
                .expect("the comma is what separates parameters, not adjacency");
        }

        #[test]
        fn one_tree_prints_one_way_however_it_was_written() {
            session()
                .given("fn f(xs) {\n    return xs.map(|n|n*2)\n}")
                .eval("f.spit()")
                .is("fn f(xs) {\n    return xs.map(|n| n * 2)\n}")
                .expect("cramped source comes back spaced, so the printer walks the tree");

            session()
                .given("fn f(xs) {\n    return xs.map(|n| {\n        return n * 2\n    })\n}")
                .eval("f.spit()")
                .is("fn f(xs) {\n    return xs.map(|n| n * 2)\n}")
                .expect("a block around one return is the same tree, and converges on one printing");
        }
    }
}

mod apply_fn {
    use crate::interp::tests::expectation::session;

    #[test]
    fn a_function_value_is_applied_to_its_arguments() {
        session()
            .given("fn double(x) {\n    return x * 2\n}")
            .given("let g = double")
            .eval("g(5)")
            .is("10")
            .expect("a variable holding a function value is callable");

        session()
            .given("let h = 3")
            .eval("h(5)")
            .fails("undefined function 'h'")
            .expect("a variable holding anything else is not callable");
    }

    mod from_a_function_value_is_applied_to_its_arguments {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_builtin_name_is_a_function_value_too() {
            session()
                .given("let g = abs")
                .eval("g(-4)")
                .is("4")
                .expect("a builtin's name resolves to a function value");

            session()
                .eval("nope")
                .fails("undefined variable 'nope'")
                .expect("a name that names nothing stays undefined");
        }

        #[test]
        fn a_closure_is_applied_the_same_way_as_a_name() {
            session()
                .given("let g = |n| n * 2")
                .eval("g(5)")
                .is("10")
                .expect("a closure reaches the same application path as a named function");

            session()
                .given("let g = |a, b| a + b")
                .eval("g(5)")
                .fails("closure |a, b| expects 2 arguments, got 1")
                .expect("a closure's parameter count is checked at application");
        }

        #[test]
        fn a_higher_order_builtin_applies_in_method_position() {
            session()
                .given("fn double(x) {\n    return x * 2\n}")
                .eval("[1, 2, 3].map(double)")
                .is("[2, 4, 6]")
                .expect("a function value passes through the method-call receiver rewrite");

            session()
                .eval("[1, 2, 3].map(3)")
                .fails("map() second argument must be a function: a closure like `|x| x * 2`, or the name of a fn (got number)")
                .expect("the function slot is checked, not blindly substituted");
        }
    }

    mod from_a_closure_is_applied_the_same_way_as_a_name {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_closure_reads_the_scope_it_was_written_in() {
            session()
                .given("let lim = 15")
                .given("let over = |n| n > lim")
                .eval("over(20)")
                .is("true")
                .expect("the closure body resolves a name from its enclosing scope");

            session()
                .given("let lim = 15")
                .given("let over = |n| n > lim")
                .eval("over(10)")
                .is("false")
                .expect("that name is genuinely compared, not ignored");
        }

        #[test]
        fn a_block_body_yields_its_return_or_else_its_last_expression() {
            session()
                .eval("[1, 2, 3].map(|n| {\n    let d = n * 2\n    return d + 1\n})")
                .is("[3, 5, 7]")
                .expect("a block body runs its statements and hands back its return");

            session()
                .eval("[1, 2, 3].map(|n| {\n    let d = n * 2\n    d + 1\n})")
                .is("[3, 5, 7]")
                .expect("the last expression is the value, so the return word is never required");

            session()
                .eval("[1, 2, 3].map(|n| {\n    let d = n * 2\n})")
                .is("[null, null, null]")
                .expect("a binding is not an expression, so a body ending in one hands back nothing");
        }
    }

    mod from_a_closure_reads_the_scope_it_was_written_in {
        use crate::interp::tests::expectation::session;

        #[test]
        fn the_captured_scope_is_a_snapshot_not_a_live_view() {
            session()
                .given("let lim = 15")
                .given("let over = |n| n > lim")
                .given("lim = 100")
                .eval("over(20)")
                .is("true")
                .expect("the closure answers from the scope as it stood when written");

            session()
                .given("let lim = 15")
                .given("let over = |n| n > lim")
                .given("lim = 100")
                .eval("20 > lim")
                .is("false")
                .expect("the outer binding really did change, so the closure ignored it");
        }

        #[test]
        fn a_closure_inside_a_function_reads_its_locals() {
            session()
                .given("fn over(xs, lim) {\n    xs.filter(|n| n > lim)\n}")
                .eval("over([1, 5, 9], 4)")
                .is("[5, 9]")
                .expect("the parameter `lim` is in scope for the closure written inside the body");

            session()
                .given("fn over(xs, lim) {\n    xs.filter(|n| n > lim)\n}")
                .eval("over([1, 5, 9], 6)")
                .is("[9]")
                .expect("a different argument changes the answer, so the local is really read");
        }
    }

    mod from_a_higher_order_builtin_applies_in_method_position {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_chain_feeds_each_result_into_the_next_call() {
            session()
                .eval("[10, 20, 30].iter().filter(|n| n > 10).map(|n| n * 2)")
                .is("[40, 60]")
                .expect("filter runs before map, and map receives what filter kept");

            session()
                .eval("[10, 20, 30].iter().map(|n| n * 2).filter(|n| n > 10)")
                .is("[20, 40, 60]")
                .expect("swapping the order changes the answer, so order is load-bearing");
        }

        #[test]
        fn each_runs_for_its_effect_and_hands_back_nothing() {
            session()
                .eval("[1, 2].each(|n| n)")
                .is("<void>")
                .expect("each discards what the closure returns");

            session()
                .eval("[1, 2].map(|n| n)")
                .is("[1, 2]")
                .expect("the same closure under map is kept, so each really does discard");
        }

        #[test]
        fn sort_by_orders_by_the_key_the_closure_gives() {
            session()
                .eval("[3, 1, 2].sort_by(|n| 0 - n)")
                .is("[3, 2, 1]")
                .expect("a negated key sorts descending");

            session()
                .eval("[3, 1, 2].sort_by(|n| n)")
                .is("[1, 2, 3]")
                .expect("the plain key sorts ascending, so the closure's key is what decides");
        }

        #[test]
        fn flat_map_joins_what_each_call_returns() {
            session()
                .eval("[[1, 2], [3]].flat_map(|a| a)")
                .is("[1, 2, 3]")
                .expect("the arrays the closure returns are joined into one");

            session()
                .eval("[[1, 2], [3]].map(|a| a)")
                .is("[[1, 2], [3]]")
                .expect("map keeps them nested, so the joining is flat_map's own");
        }

        #[test]
        fn reduce_folds_from_the_left() {
            session()
                .eval("[1, 2, 3, 4].reduce(|a, b| a + b)")
                .is("10")
                .expect("each result is carried into the next call");

            session()
                .eval("[1, 2, 3, 4].reduce(|a, b| a - b)")
                .is("-8")
                .expect("((1 - 2) - 3) - 4, so the fold starts at the left");
        }

        #[test]
        fn a_chain_inside_a_function_fills_a_ring_outside_it() {
            session()
                .given("enable ring")
                .given("let ringer = ring(8)")
                .given("fn main() {\n    let numbers = [10, 20, 30]\n    ringer.push(numbers.iter().filter(|n| n > 10).map(|n| n * 2))\n    return peek(ringer)\n}")
                .eval("main()")
                .is("[40, 60]")
                .expect("the chain's result is what the ring receives");

            session()
                .given("enable ring")
                .given("let ringer = ring(8)")
                .given("fn main() {\n    let numbers = [10, 20, 30]\n    ringer.push(numbers.iter().filter(|n| n > 20).map(|n| n * 2))\n    return peek(ringer)\n}")
                .eval("main()")
                .is("[60]")
                .expect("a different filter fills the ring differently");
        }
    }
}

mod call_iter {
    use crate::interp::tests::expectation::session;

    #[test]
    fn iter_hands_back_the_array_it_was_given() {
        session()
            .eval("[1, 2, 3].iter()")
            .is("[1, 2, 3]")
            .expect("iter opens a chain over an array");

        session()
            .eval("\"abc\".iter()")
            .fails("iter() expects an array or a ring, got str")
            .expect("iter refuses what it cannot walk");
    }

    mod from_iter_hands_back_the_array_it_was_given {
        use crate::interp::tests::expectation::session;

        #[test]
        fn iter_reads_a_rings_contents() {
            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .eval("buf.iter()")
                .is("[1, 2, 3]")
                .expect("iter over a ring yields what the ring holds");

            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .eval("buf.iter()")
                .is("[]")
                .expect("an empty ring yields nothing, so the contents are being read");
        }

        #[test]
        fn iter_drives_a_for_loop() {
            session()
                .given("let total = 0")
                .given("for n in [1, 2, 3].iter() {\n    total = total + n\n}")
                .eval("total")
                .is("6")
                .expect("the loop body runs once per element");

            session()
                .given("let total = 0")
                .given("for n in [].iter() {\n    total = total + n\n}")
                .eval("total")
                .is("0")
                .expect("with no elements the body never runs");
        }
    }

    mod from_iter_reads_a_rings_contents {
        use crate::interp::tests::expectation::session;

        #[test]
        fn the_snapshot_detaches_from_the_ring() {
            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .given("let snap = buf.iter()")
                .given("buf.push(4)")
                .eval("snap")
                .is("[1, 2, 3]")
                .expect("a taken snapshot does not follow later pushes");

            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .given("let snap = buf.iter()")
                .given("buf.push(4)")
                .eval("buf.iter()")
                .is("[1, 2, 3, 4]")
                .expect("the ring itself did move on, so the snapshot was a copy");
        }
    }
}

mod scope {
    use crate::interp::Interpreter;

    fn answers(src: &str, calls: &[&str]) -> Vec<Result<String, String>> {
        let mut i = Interpreter::new();
        i.exec(src).expect("the source defines");
        calls.iter().map(|c| i.eval(c).map(|v| v.display()).map_err(|e| e.to_string())).collect()
    }

    const CALLED: &str = "let g = 1\nfn show() {\n    return x\n}\nfn outer() {\n    let x = 5\n    return show()\n}\nfn global() {\n    return g\n}\nfn shadowed() {\n    let g = 7\n    return global()\n}";

    #[test]
    fn a_function_sees_the_globals_and_never_its_callers_variables() {
        assert_eq!(
            answers(CALLED, &["outer()", "shadowed()", "global()"]),
            [Err("undefined variable 'x'".to_string()), Ok("1".to_string()), Ok("1".to_string())],
        );
        assert_eq!(answers(&format!("{CALLED}\nlet x = 3"), &["show()", "outer()"]), [Ok("3".to_string()), Ok("3".to_string())]);
    }

    #[test]
    fn a_nested_fn_is_gone_when_its_maker_returns_and_what_it_shadowed_comes_back() {
        let src = "fn inner() {\n    return 1\n}\nfn maker() {\n    fn inner() {\n        return 2\n    }\n    return inner()\n}\nfn only() {\n    fn made() {\n        return 3\n    }\n    return made()\n}";
        assert_eq!(
            answers(src, &["maker()", "inner()", "only()", "made()"]),
            [Ok("2".to_string()), Ok("1".to_string()), Ok("3".to_string()), Err("undefined function 'made'".to_string())],
        );
    }

    #[test]
    fn a_nested_fn_reading_its_makers_variable_is_refused_and_a_closure_captures_it() {
        assert_eq!(
            answers("fn maker(a) {\n    fn inner() {\n        return a\n    }\n    return inner()\n}", &["maker(1)"]),
            [Err("fn 'inner' cannot read 'a' from the function around it; use a closure, which captures it".to_string())],
        );
        assert_eq!(
            answers("fn maker(a) {\n    let inner = |k| a + k\n    return inner(0)\n}", &["maker(1)"]),
            [Ok("1".to_string())],
        );
        assert_eq!(
            answers("let g = 2\nfn maker(a) {\n    fn inner() {\n        return g\n    }\n    return inner()\n}", &["maker(1)"]),
            [Ok("2".to_string())],
        );
    }
}

