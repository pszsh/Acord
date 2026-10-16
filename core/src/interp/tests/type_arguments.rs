mod parse_program {
    use crate::interp::tests::expectation::source;

    #[test]
    fn a_path_carries_the_type_arguments_written_after_it() {
        source("crate::lib::first::<f64>(xs)")
            .unparses_to("crate::lib::first::<f64>(xs)")
            .expect("a turbofish survives the parse and comes back where it was written");

        source("crate::lib::first::<>(xs)")
            .fails_to_parse("'::<>' needs at least one type")
            .expect("an empty turbofish names nothing and must not parse as a bare path");
    }

    mod from_a_path_carries_the_type_arguments_written_after_it {
        use crate::interp::tests::expectation::source;

        #[test]
        fn a_type_argument_may_itself_be_generic() {
            source("crate::lib::first::<Vec<f64>>(xs)")
                .unparses_to("crate::lib::first::<Vec<f64>>(xs)")
                .expect("nesting is kept whole, so the inner brackets reach rustc intact");

            source("crate::lib::first::<Vec<f64>(xs)")
                .fails_to_parse("expected a type name inside '::<...>'")
                .expect("an unclosed inner bracket swallows the call and must be refused");
        }

        #[test]
        fn only_a_top_level_comma_starts_another_type_argument() {
            source("crate::lib::pair::<String, f64>(a, b)")
                .unparses_to("crate::lib::pair::<String, f64>(a, b)")
                .expect("two arguments at the top level stay two arguments");

            source("crate::lib::pair::<Map<String, f64>>(a, b)")
                .unparses_to("crate::lib::pair::<Map<String, f64>>(a, b)")
                .expect("a comma nested inside one argument does not split it into two");
        }

        #[test]
        fn a_type_argument_needs_a_signature_that_is_not_already_known() {
            source("Vec3::splat::<f64>(1)")
                .fails_to_parse(
                    "a type argument names a foreign signature, which only a 'crate::' path has",
                )
                .expect("a call whose signature the interpreter already holds has nothing to name");

            source("Vec3::splat(1)")
                .unparses_to("Vec3::splat(1)")
                .expect("the same call keeps its own shape once it stops naming one");
        }

        #[test]
        fn a_path_without_a_turbofish_prints_no_brackets() {
            source("crate::lib::first(xs)")
                .unparses_to("crate::lib::first(xs)")
                .expect("the empty type-argument list adds nothing to the printed path");

            source("crate::lib::first::<f64>(xs)")
                .unparses_to("crate::lib::first::<f64>(xs)")
                .expect("and a path that has one prints it, so the two are distinguishable");
        }
    }
}

