mod a_newline_ends_a_statement {
    use crate::interp::tests::expectation::session;

    #[test]
    fn a_break_splits_what_would_otherwise_be_one_expression() {
        session()
            .given("let a = 1\n-a")
            .eval("a")
            .is("1")
            .expect("the break ends the let, so -a is a statement of its own and a stays 1");

        session()
            .given("let a = 1 -a")
            .eval("a")
            .fails("setup `let a = 1 -a` did not run: undefined variable 'a'")
            .expect("the same tokens on one line are one subtraction, reading a before it is bound");
    }

    mod unless_a_group_is_open {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_paren_carries_an_expression_across_lines() {
            session()
                .eval("(\n    1 + 2\n)")
                .is("3")
                .expect("an open paren already says where the expression ends");

            session()
                .eval("(\n    1\n    2\n)")
                .fails("expected RParen, got Number(2.0)")
                .expect("inside a group a break is whitespace, so two expressions run together");
        }

        #[test]
        fn a_call_takes_its_arguments_across_lines() {
            session()
                .given("fn bigger(a, b) {\n    if (a > b) { return a }\n    return b\n}")
                .eval("bigger(\n    4,\n    9\n)")
                .is("9")
                .expect("an argument list is a group, so each argument may sit on its own line");

            session()
                .given("fn bigger(a, b) {\n    if (a > b) { return a }\n    return b\n}")
                .eval("bigger(\n    4\n    9\n)")
                .fails("expected RParen, got Number(9.0)")
                .expect("the comma separates arguments, and the break does not stand in for it");
        }

        #[test]
        fn an_array_spans_lines_and_a_struct_literal_does_too() {
            session()
                .eval("[\n    1,\n    2\n].len()")
                .is("2")
                .expect("brackets bound the array, so its items may be written one per line");

            session()
                .eval("[\n    1\n    2\n]")
                .fails("expected RBracket, got Number(2.0)")
                .expect("inside the brackets a break is whitespace, so the items run together");
        }

        #[test]
        fn a_block_inside_a_group_keeps_its_own_breaks() {
            session()
                .given("fn twice(n) {\n    return n * 2\n}")
                .eval("[1, 2].map(|n| {\n    let d = twice(n)\n    -d\n    return d\n})")
                .is("[2, 4]")
                .expect("a block resets the group, so -d inside it is a statement and not a subtraction");

            session()
                .given("fn twice(n) {\n    return n * 2\n}")
                .eval("[1, 2].map(|n| {\n    let d = twice(n) -d\n    return d\n})")
                .fails("undefined variable 'd'")
                .expect("written on one line those same tokens are a subtraction, reading d before it is bound");
        }
    }

    mod unless_an_operator_is_owed_a_right_operand {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_line_ending_in_an_operator_continues_onto_the_next() {
            session()
                .eval("1 +\n    2")
                .is("3")
                .expect("the operator's own contract says something follows, so the break cannot end it");

            session()
                .given("let a = 1\n+ 2")
                .eval("a")
                .fails("setup `let a = 1\n+ 2` did not run: unexpected token: Plus")
                .expect("an operator at the start of a line is owed nothing and joins nothing");
        }

        #[test]
        fn an_equals_sign_is_owed_its_value() {
            session()
                .given("let a =\n    42")
                .eval("a")
                .is("42")
                .expect("the binding is incomplete at the break, so the value is taken from the next line");

            session()
                .given("let a = 42\n= 7")
                .eval("a")
                .fails("setup `let a = 42\n= 7` did not run: unexpected token: Eq")
                .expect("a complete binding does not reach across the break for a second value");
        }
    }

    mod unless_the_next_line_starts_with_a_dot {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_leading_dot_continues_the_chain_above_it() {
            session()
                .eval("[3, 1, 2]\n    .sort()\n    .len()")
                .is("3")
                .expect("a statement can never begin with a dot, so the dot must belong to the line above");

            session()
                .eval("\n    .len()")
                .fails("unexpected token: Dot")
                .expect("with no receiver above it the dot has nothing to continue, and says so");
        }
    }
}

mod a_semicolon_also_ends_a_statement {
    use crate::interp::tests::expectation::session;

    #[test]
    fn a_semicolon_is_permitted_and_never_required() {
        session()
            .given("let a = 1;\nlet b = 2;")
            .eval("a + b")
            .is("3")
            .expect("a semicolon at the end of a line closes the statement exactly as the break does");

        session()
            .given("let a = 1; ;\nlet b = 2")
            .eval("a + b")
            .is("3")
            .expect("a semicolon closing nothing is an empty statement, not an error");
    }

    #[test]
    fn whatever_follows_it_on_the_line_is_a_statement_of_its_own() {
        session()
            .given("let x = 5; let y = 6;")
            .eval("x + y")
            .is("11")
            .expect("two bindings on one line");

        session()
            .given("let r = 0\nr = 1; r = 5")
            .eval("r")
            .is("5")
            .expect("two assignments on one line");

        session()
            .given("enable complex\nlet z = 5; 6")
            .eval("z")
            .is("5")
            .expect("under the complex directive a single semicolon still ends the statement");
    }

    #[test]
    fn a_tail_after_it_is_what_a_body_hands_back() {
        session()
            .given("fn f(x) { let y = x; y * 2 }")
            .eval("f(3)")
            .is("6")
            .expect("the expression after the semicolon is the body's last statement");

        session()
            .given("fn f(x) { let y = x; let z = y * 2 }")
            .eval("f(3)")
            .is("<void>")
            .expect("a binding in that place hands back nothing");
    }

    mod and_a_doubled_one_is_the_complex_pair {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_pair_takes_whatever_expression_sits_on_either_side() {
            session()
                .eval("[9, 7];;[5, 4]")
                .is("[9+5i, 7+4i]")
                .expect("the operands are expressions, not only literals");

            session()
                .given("enable complex\nlet a = [9, 7]; [5, 4]")
                .eval("a")
                .is("[9, 7]")
                .expect("with one semicolon the second array is a statement of its own");
        }

        #[test]
        fn three_or_more_make_a_flat_array() {
            session()
                .eval("9;;7;;5;;4")
                .is("[9, 7, 5, 4]")
                .expect("past two operands the doubled semicolon lists them");

            session()
                .eval("9;;7")
                .is("9+7i")
                .expect("two operands are a complex number");
        }
    }
}
