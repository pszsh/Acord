mod call_ring {
    use crate::interp::tests::expectation::session;

    #[test]
    fn a_volume_makes_an_empty_buffer() {
        session()
            .given("enable ring")
            .eval("ring(3)")
            .is("ring()")
            .expect("a volume builds a buffer holding nothing yet");

        session()
            .eval("ring(3)")
            .fails("ring(): enable with `enable ring`")
            .expect("without the directive there is no ring to build");
    }

    mod from_a_volume_makes_an_empty_buffer {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_pair_makes_a_rectangle() {
            session()
                .given("enable ring")
                .eval("ring([3, 4])")
                .is("ring [3x4]()")
                .expect("a pair carries a shape alongside the volume");

            session()
                .given("enable ring")
                .eval("ring(12)")
                .is("ring()")
                .expect("the same volume as a bare number carries no shape");
        }

        #[test]
        fn a_wrong_argument_names_both_forms() {
            session()
                .given("enable ring")
                .eval("ring(\"eight\")")
                .fails("ring() takes one argument: a volume like `ring(8)`, or `[length, width]` like `ring([3, 4])`, got str")
                .expect("an unusable argument is told what would have worked");

            session()
                .given("enable ring")
                .eval("ring(8)")
                .is("ring()")
                .expect("the form the message names is the form that works");
        }

        #[test]
        fn a_second_argument_is_refused() {
            session()
                .given("enable ring")
                .eval("ring(false, 5)")
                .fails("ring() takes one argument: a volume like `ring(8)`, or `[length, width]` like `ring([3, 4])`, got 2 arguments")
                .expect("there is no two-argument form");

            session()
                .given("enable ring")
                .eval("ring(5)")
                .is("ring()")
                .expect("the same volume alone is accepted, so the count is what was refused");
        }

        #[test]
        fn the_bang_form_passes_its_argument_through() {
            session()
                .given("enable ring")
                .eval("ring!(4)")
                .is("ring()")
                .expect("ring! reaches the same construction");

            session()
                .given("enable ring")
                .eval("ring!([3, 4])")
                .is("ring [3x4]()")
                .expect("ring! carries a pair through too, so it is not a fixed alias");
        }

        #[test]
        fn pushing_fills_the_buffer_in_order() {
            session()
                .given("enable ring")
                .given("let buf = ring(3)")
                .given("buf.push([1, 2, 3])")
                .eval("peek(buf)")
                .is("[1, 2, 3]")
                .expect("a pushed run lands in the order it was written");

            session()
                .given("enable ring")
                .given("let buf = ring(3)")
                .eval("peek(buf)")
                .is("[]")
                .expect("before the push there is nothing, so the push is what filled it");
        }
    }

    mod from_pushing_fills_the_buffer_in_order {
        use crate::interp::tests::expectation::session;

        #[test]
        fn the_oldest_is_evicted_once_the_volume_is_reached() {
            session()
                .given("enable ring")
                .given("let buf = ring(3)")
                .given("buf.push([1, 2, 3])")
                .given("buf.push([4, 5])")
                .eval("peek(buf)")
                .is("[3, 4, 5]")
                .expect("a later push pushes the oldest out once the buffer is full");

            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .given("buf.push([4, 5])")
                .eval("peek(buf)")
                .is("[1, 2, 3, 4, 5]")
                .expect("the same two pushes into a wider buffer lose nothing, so volume caused the loss");
        }

        #[test]
        fn a_run_wider_than_the_buffer_is_refused_outright() {
            session()
                .given("enable ring")
                .given("let buf = ring(0)")
                .eval("buf.push([1])")
                .fails("ring buffer push of 1 items exceeds volume 0, pick a wider buffer or split the run")
                .expect("a run that cannot fit at all is an error, not a silent drop");

            session()
                .given("enable ring")
                .given("let buf = ring(1)")
                .given("buf.push([1])")
                .eval("peek(buf)")
                .is("[1]")
                .expect("one more slot and the same run lands, so width was the refusal");
        }

        #[test]
        fn a_bare_value_pushes_as_a_single_item() {
            session()
                .given("enable ring")
                .given("let buf = ring(3)")
                .given("buf.push(7)")
                .eval("peek(buf)")
                .is("[7]")
                .expect("a scalar becomes exactly one entry");

            session()
                .given("enable ring")
                .given("let buf = ring(3)")
                .given("buf.push([7, 8])")
                .eval("peek(buf)")
                .is("[7, 8]")
                .expect("an array spreads, so the argument's shape decides the run length");
        }

        #[test]
        fn peek_reads_without_consuming() {
            session()
                .given("enable ring")
                .given("let buf = ring(3)")
                .given("buf.push([1, 2, 3])")
                .given("peek(buf)")
                .eval("peek(buf)")
                .is("[1, 2, 3]")
                .expect("reading twice reads the same thing");

            session()
                .given("enable ring")
                .given("let buf = ring(3)")
                .given("buf.push([1, 2, 3])")
                .given("peek(buf)")
                .given("buf.push(4)")
                .eval("peek(buf)")
                .is("[2, 3, 4]")
                .expect("a later push does move it, so peek reports live state");
        }
    }

    mod from_peek_reads_without_consuming {
        use crate::interp::tests::expectation::session;

        #[test]
        fn a_count_takes_the_newest_end() {
            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .eval("peek(buf, 2)")
                .is("[2, 3]")
                .expect("a count returns the tail, not the head");

            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .eval("peek(buf, 99)")
                .is("[1, 2, 3]")
                .expect("a count past the end clamps instead of failing or padding");
        }

        #[test]
        fn history_reads_the_same_way_as_peek() {
            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .eval("history(buf)")
                .is("[1, 2, 3]")
                .expect("history reads the whole buffer like peek does");

            session()
                .given("enable ring")
                .given("let buf = ring(5)")
                .given("buf.push([1, 2, 3])")
                .eval("history(buf, 1)")
                .is("[3]")
                .expect("history honours a count the same way, so it is not a fixed dump");
        }
    }
}

#[test]
fn a_ring_holding_itself_shows_the_repeat_as_dots_and_one_holding_a_number_shows_it() {
    let shown = |pushed: &str| {
        let mut i = crate::interp::Interpreter::new();
        i.exec(&format!("enable ring\nlet r = ring(3)\nr.push({pushed})")).expect("the program runs");
        i.eval("r").expect("r answers").display()
    };
    assert_eq!([shown("r"), shown("7")], ["ring(ring(...))", "ring(7)"]);
}

#[test]
fn a_ring_is_refused_past_the_iteration_limit_or_past_what_memory_can_hold() {
    let made = |volume: &str, iterations: Option<usize>| {
        let mut i = crate::interp::Interpreter::new();
        i.set_limits(crate::interp::limits::Limits { call_depth: None, iterations, number_digits: None });
        i.exec("enable ring").expect("rings are enabled");
        i.eval(&format!("ring({volume})")).map(|v| v.display()).map_err(|e| e.to_string())
    };
    assert_eq!(
        [made("10", Some(10)), made("11", Some(10)), made("1e18", None)],
        [Ok("ring()".to_string()), Err("ring too large (11 slots)".to_string()), Err("ring too large (1000000000000000000 slots)".to_string())],
    );
}
