mod a_function_hands_back_its_last_expression {
    use crate::interp::tests::expectation::session;

    #[test]
    fn the_return_word_is_never_required() {
        session()
            .given("fn double(x) {\n    x * 2\n}")
            .eval("double(5)")
            .is("10")
            .expect("the body's last expression is what the call evaluates to");

        session()
            .given("fn double(x) {\n    let d = x * 2\n}")
            .eval("double(5)")
            .is("<void>")
            .expect("a binding is not an expression, so nothing is handed back");
    }

    #[test]
    fn statements_before_it_still_run() {
        session()
            .given("fn stepped(x) {\n    let d = x * 2\n    d + 1\n}")
            .eval("stepped(5)")
            .is("11")
            .expect("only the last statement supplies the value; the rest are run for their effect");

        session()
            .given("fn stepped(x) {\n    d + 1\n    let d = x * 2\n}")
            .eval("stepped(5)")
            .fails("undefined variable 'd'")
            .expect("the order is the written order, so a value used before it is bound is an error");
    }

    #[test]
    fn an_explicit_return_still_wins_where_it_appears() {
        session()
            .given("fn early(x) {\n    if (x > 1) {\n        return 99\n    }\n    x\n}")
            .eval("early(5)")
            .is("99")
            .expect("a return leaves the function at once, before the trailing expression is reached");

        session()
            .given("fn early(x) {\n    if (x > 1) {\n        return 99\n    }\n    x\n}")
            .eval("early(0)")
            .is("0")
            .expect("when the return is not reached the trailing expression supplies the value");
    }

    mod including_when_that_expression_is_an_if {
        use crate::interp::tests::expectation::session;

        #[test]
        fn each_branch_supplies_the_value_from_its_own_last_expression() {
            session()
                .given("fn pick(x) {\n    if (x > 1) {\n        x * 10\n    } else {\n        x\n    }\n}")
                .eval("pick(5)")
                .is("50")
                .expect("the taken branch's last expression is the function's value");

            session()
                .given("fn pick(x) {\n    if (x > 1) {\n        x * 10\n    } else {\n        x\n    }\n}")
                .eval("pick(0)")
                .is("0")
                .expect("the other branch supplies it when that one is taken, and the two differ");
        }

        #[test]
        fn a_branch_that_binds_rather_than_evaluates_supplies_nothing() {
            session()
                .given("fn pick(x) {\n    if (x > 1) {\n        x * 10\n    } else {\n        let d = x\n    }\n}")
                .eval("pick(5)")
                .is("50")
                .expect("the branch that ends in an expression still hands its value back");

            session()
                .given("fn pick(x) {\n    if (x > 1) {\n        x * 10\n    } else {\n        let d = x\n    }\n}")
                .eval("pick(0)")
                .is("<void>")
                .expect("the branch that ends in a binding hands back nothing, branch by branch");
        }
    }
}
