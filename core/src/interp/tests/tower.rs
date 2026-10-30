use crate::interp::*;

    fn tower_interp() -> Interpreter {
        let mut interp = Interpreter::new();
        interp.switch(crate::interp::enables::BIGNUM, true);
        interp
    }

    #[test]
    fn f64_fast_path_unchanged() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("2 + 3").unwrap().display(), "5");
        assert_eq!(i.eval("10 / 4").unwrap().display(), "2.5");
        assert_eq!(i.eval("0.1 + 0.2 == 0.3").unwrap().display(), "false");
    }

    #[test]
    fn complex_i_squared_is_minus_one() {
        let mut i = tower_interp();
        assert_eq!(
            i.eval("complex(0, 1) * complex(0, 1) == -1").unwrap().display(),
            "true"
        );
    }

    #[test]
    fn bignum_power_is_exact() {
        let mut i = tower_interp();
        assert_eq!(
            i.eval("big(2) ^ 64").unwrap().display(),
            "18446744073709551616"
        );
    }

    #[test]
    fn a_power_past_two_billion_is_still_exact() {
        let mut i = tower_interp();
        assert_eq!(i.eval("big(-1) ^ 3000000001").unwrap().display(), "-1");
        assert_eq!(i.eval("big(-1) ^ 3000000000").unwrap().display(), "1");
    }

    #[test]
    fn rational_addition_is_exact() {
        let mut i = tower_interp();
        assert_eq!(i.eval("rational(1, 3) + rational(1, 6)").unwrap().display(), "1/2");
    }

    #[test]
    fn f64_promotes_on_mix() {
        let mut i = tower_interp();
        assert_eq!(i.eval("3 + big(1)").unwrap().display(), "4");
    }

    #[test]
    fn cross_rung_equality() {
        let mut i = tower_interp();
        assert_eq!(i.eval("big(5) == 5").unwrap().display(), "true");
        assert_eq!(i.eval("rational(1, 2) == 0.5").unwrap().display(), "true");
    }

    #[test]
    fn complex_cannot_be_ordered() {
        let mut i = tower_interp();
        assert!(i.eval("complex(1, 2) < complex(3, 4)").is_err());
    }

    #[test]
    fn sum_does_not_drop_bignums() {
        let mut i = tower_interp();
        assert_eq!(i.eval("sum([big(1), big(2), big(3)])").unwrap().display(), "6");
    }

    #[test]
    fn sum_of_bignums_stays_exact() {
        let mut i = tower_interp();
        assert_eq!(
            i.eval("sum([big(10) ^ 18, big(1)])").unwrap().display(),
            "1000000000000000001"
        );
        assert_eq!(i.eval("avg([big(1), big(2)])").unwrap().display(), "3/2");
        assert_eq!(i.eval("max([big(5), big(3), big(9)])").unwrap().display(), "9");
    }

    #[test]
    fn sort_bignums_orders_numerically() {
        let mut i = tower_interp();
        assert_eq!(i.eval("sort([big(9), big(100), big(2)])").unwrap().display(), "[2, 9, 100]");
        assert_eq!(i.eval("sort([big(100), 9, big(2)])").unwrap().display(), "[2, 9, 100]");
    }

    #[test]
    fn tower_transcendentals() {
        let mut i = tower_interp();
        assert_eq!(i.eval("pow(big(2), 10)").unwrap().display(), "1024");
        assert_eq!(i.eval("(ln(big(-1))) is complex").unwrap().display(), "true");
        assert_eq!(i.eval("sin(real(0))").unwrap().display(), "0");
        assert_eq!(i.eval("cos(real(0))").unwrap().display(), "1");
        assert_eq!(i.eval("(sin(real(1))) is real").unwrap().display(), "true");
        assert_eq!(i.eval("(log(big(1000), 10)) is real").unwrap().display(), "true");
    }

    #[test]
    fn tower_abs_floor_ceil_round() {
        let mut i = tower_interp();
        assert_eq!(i.eval("abs(big(-5))").unwrap().display(), "5");
        assert_eq!(i.eval("abs(rational(-1, 2))").unwrap().display(), "1/2");
        assert_eq!(i.eval("floor(rational(7, 2))").unwrap().display(), "3");
        assert_eq!(i.eval("ceil(rational(7, 2))").unwrap().display(), "4");
        assert_eq!(i.eval("round(rational(7, 3))").unwrap().display(), "2");
        assert_eq!(i.eval("floor(real(3.7))").unwrap().display(), "3");
    }

    #[test]
    fn complex_is_a_lazy_pair() {
        let mut i = tower_interp();
        assert_eq!(i.eval("(1;;2) * (3;;4)").unwrap().display(), "-5+10i");
        assert_eq!(i.eval("(2;;3) ^ 2").unwrap().display(), "-5+12i");
        assert_eq!(i.eval("big(2);;big(3)").unwrap().display(), "2+3i");
        assert_eq!(i.eval("(1;;2) / (1;;0)").unwrap().display(), "1+2i");
    }

    #[test]
    fn complex_arrays_are_two_arrays() {
        let mut i = tower_interp();
        assert_eq!(i.eval("[9,7,6];;[5,4,3]").unwrap().display(), "[9+5i, 7+4i, 6+3i]");
        assert_eq!(
            i.eval("([1,2];;[3,4]) + ([5,6];;[7,8])").unwrap().display(),
            "[6+10i, 8+12i]"
        );
        assert_eq!(i.eval("sqrt([9,16];;[0,0])").unwrap().display(), "[3, 4]");
        assert_eq!(i.eval("([9,7,6];;[5,4,3]).re").unwrap().display(), "[9, 7, 6]");
        assert_eq!(i.eval("([9,7,6];;[5,4,3]).im").unwrap().display(), "[5, 4, 3]");
        assert_eq!(i.eval("([9,7,6];;[5,4,3])[0]").unwrap().display(), "9+5i");
        assert_eq!(i.eval("(3;;4).re").unwrap().display(), "3");
        assert_eq!(i.eval("(3;;4).im").unwrap().display(), "4");
    }

    #[test]
    fn complex_annotation_binds_i() {
        let mut i = tower_interp();
        assert_eq!(i.exec("let z: complex = 3 + 4i\nz").unwrap().unwrap().display(), "3+4i");
        assert!(i.exec("let w = 3 + 4i\nw").is_err());
        assert_eq!(i.exec("let n: big = 5\nn is bigint").unwrap().unwrap().display(), "true");
        assert_eq!(i.exec("let c: complex = [1, 2, 3]\nc.im").unwrap().unwrap().display(), "[0, 0, 0]");
    }

    #[test]
    fn complex_pair_builds_complex() {
        let mut i = tower_interp();
        assert_eq!(i.eval("3;;4 == complex(3, 4)").unwrap().display(), "true");
        assert_eq!(i.eval("(0;;4) * (0;;4) == -16").unwrap().display(), "true");
        assert_eq!(i.exec("let z = 3;;4\nz").unwrap().unwrap().display(), "3+4i");
    }

    #[test]
    fn a_number_with_no_exact_value_is_refused_by_the_tower_and_never_read_as_zero() {
        let mut i = tower_interp();
        i.exec("let inf = 1e308f * 10f\nlet nan = inf - inf").expect("the floats are made");
        assert_eq!(
            [i.eval("sqrt(-inf)"), i.eval("sqrt(-4f)"), i.eval("distinct([0, nan, inf])"), i.eval("distinct([0, 0f])")]
                .map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
            [
                Err("-inf has no exact value and cannot enter the number tower".to_string()),
                Ok("2i".to_string()),
                Ok("[0, NaN, inf]".to_string()),
                Ok("[0]".to_string()),
            ],
        );
    }

    #[test]
    fn oversized_int_literal_is_exact() {
        let mut i = tower_interp();
        assert_eq!(
            i.eval("100000000000000000000 + 1").unwrap().display(),
            "100000000000000000001"
        );
    }

    #[test]
    fn small_int_literal_is_exact() {
        let mut i = tower_interp();
        assert_eq!(i.eval("2 + 3").unwrap().display(), "5");
        assert_eq!(i.eval("(2 + 3) is int").unwrap().display(), "true");
        assert_eq!(i.eval("(2 + 3) is float").unwrap().display(), "false");
    }

    #[test]
    fn is_checks_follow_the_rungs() {
        let mut i = tower_interp();
        assert_eq!(i.eval("big(5) is bigint").unwrap().display(), "true");
        assert_eq!(i.eval("big(5) is int").unwrap().display(), "true");
        assert_eq!(i.eval("big(5) is number").unwrap().display(), "true");
        assert_eq!(i.eval("5 is bigint").unwrap().display(), "true");
        assert_eq!(i.eval("rational(1, 2) is rational").unwrap().display(), "true");
        assert_eq!(i.eval("rational(1, 2) is number").unwrap().display(), "true");
        assert_eq!(i.eval("real(3.5) is real").unwrap().display(), "true");
        assert_eq!(i.eval("complex(1, 2) is complex").unwrap().display(), "true");
        assert_eq!(i.eval("complex(1, 2) is number").unwrap().display(), "true");
        assert_eq!(i.eval("5 is complex").unwrap().display(), "false");
    }

    #[test]
    fn exact_rational_roots() {
        let mut i = tower_interp();
        assert_eq!(i.eval("real(8) ^ (1 / 3) == 2").unwrap().display(), "true");
        assert_eq!(i.eval("real(8) ^ (2 / 3) == 4").unwrap().display(), "true");
        assert_eq!(i.eval("big(4) ^ (3 / 2) == 8").unwrap().display(), "true");
        assert_eq!(i.eval("(big(2) ^ 0.5) is real").unwrap().display(), "true");
    }

    #[test]
    fn sqrt_of_negatives_is_complex() {
        let mut i = tower_interp();
        assert_eq!(i.eval("sqrt(-16) == complex(0, 4)").unwrap().display(), "true");
        assert_eq!(i.eval("sqrt(real(-16)) == complex(0, 4)").unwrap().display(), "true");
        assert_eq!(i.eval("sqrt(complex(0, 2)) == complex(1, 1)").unwrap().display(), "true");
        assert_eq!(i.eval("sqrt(big(16)) == 4").unwrap().display(), "true");
        assert_eq!(i.eval("(real(-16) ^ 0.5) is complex").unwrap().display(), "true");
    }

    #[test]
    fn annotations_coerce_into_the_tower() {
        let mut i = tower_interp();
        assert_eq!(i.exec("let z: complex = 3\nz is complex").unwrap().unwrap().display(), "true");
        assert_eq!(i.exec("let n: bigint = 5\nn is bigint").unwrap().unwrap().display(), "true");
        assert_eq!(i.exec("let r: real = 0.5\nr is real").unwrap().unwrap().display(), "true");
    }

    #[test]
    fn f64_works_without_dashu() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("2 + 3").unwrap().display(), "5");
        assert_eq!(i.eval("sqrt(16)").unwrap().display(), "4");
        assert!(i.eval("sqrt(-16)").unwrap().display().contains("NaN"));
    }

    #[test]
    fn tower_requires_use_dashu() {
        let mut i = Interpreter::new();
        assert!(i.eval("big(2)").is_err());
        assert!(i.eval("complex(0, 1)").is_err());
        assert!(i.eval("rational(1, 2)").is_err());
    }

    fn exact_100_factorial() -> String {
        let mut acc = dashu::integer::IBig::from(1);
        for k in 2..=100u32 {
            acc *= dashu::integer::IBig::from(k);
        }
        acc.to_string()
    }

    const FACT: &str = "fn fact(k) {\n let acc = 1\n let i = 2\n while (i <= k) {\n acc = acc * i\n i = i + 1\n }\n return acc\n}\n";

    #[test]
    fn arithmetic_is_exact_past_f64() {
        let mut i = tower_interp();
        assert_eq!(i.exec("1/10 + 2/10 == 3/10").unwrap().unwrap().display(), "true");
        assert_eq!(i.exec("0.1 + 0.2 == 0.3").unwrap().unwrap().display(), "true");
        assert_eq!(i.exec("(1 / 3) * 3 == 1").unwrap().unwrap().display(), "true");
        assert_eq!(
            i.exec(&format!("{FACT}fact(100)")).unwrap().unwrap().display(),
            exact_100_factorial()
        );
    }

    #[test]
    fn powers_promote_instead_of_overflowing() {
        let mut i = tower_interp();
        assert_eq!(i.exec("len(\"\" + 10 ^ 999)").unwrap().unwrap().display(), "1000");
        assert_eq!(
            i.exec("let a = 1\nlet k = 0\nwhile (k < 30) {\na = a * 10\nk = k + 1\n}\na")
                .unwrap().unwrap().display(),
            "1000000000000000000000000000000"
        );
    }

    #[test]
    fn exact_values_sit_on_the_lowest_rung() {
        let mut i = tower_interp();
        assert_eq!(i.eval("4 / 2 == 2").unwrap().display(), "true");
        assert_eq!(i.eval("(4 / 2) is int").unwrap().display(), "true");
        assert_eq!(i.eval("(4 / 2) is rational").unwrap().display(), "false");
        assert_eq!(i.eval("big(2)").unwrap().display(), i.eval("2").unwrap().display());
    }

    #[test]
    fn roots_stay_exact_only_when_they_are() {
        let mut i = tower_interp();
        assert_eq!(i.eval("sqrt(4) == 2").unwrap().display(), "true");
        assert_eq!(i.eval("sqrt(4) is int").unwrap().display(), "true");
        assert_eq!(i.eval("sqrt(4 / 9) == 2 / 3").unwrap().display(), "true");
        assert_eq!(i.eval("sqrt(2) is real").unwrap().display(), "true");
    }

    #[test]
    fn inexact_operands_contaminate() {
        let mut i = tower_interp();
        assert_eq!(i.eval("(1 / 3 + 0.5f) is real").unwrap().display(), "true");
        assert_eq!(i.eval("(2 * sin(1)) is real").unwrap().display(), "true");
        assert_eq!(i.eval("(sqrt(2) * sqrt(2)) is real").unwrap().display(), "true");
        assert_eq!(i.eval("(1 / 3 + 0.5) is rational").unwrap().display(), "true");
    }

    #[test]
    fn decimal_literals_read_as_exact_rationals() {
        let mut i = tower_interp();
        assert_eq!(i.eval("0.1 is rational").unwrap().display(), "true");
        assert_eq!(i.eval("1.5e-3 == 3 / 2000").unwrap().display(), "true");
        assert_eq!(i.eval("len(\"\" + 1e300)").unwrap().display(), "301");
        assert_eq!(i.eval("9007199254740993").unwrap().display(), "9007199254740993");
        assert_eq!(i.eval("0.1f is float").unwrap().display(), "true");
    }

    #[test]
    fn strings_and_arrays_keep_their_own_plus() {
        let mut i = tower_interp();
        assert_eq!(i.eval("\"row \" + 5").unwrap().display(), "row 5");
        assert_eq!(i.eval("5 + \" items\"").unwrap().display(), "5 items");
        assert_eq!(i.eval("[1, 2] + 3").unwrap().display(), "[1, 2, 3]");
    }

    #[test]
    fn loops_and_indexing_read_the_same_on_both_paths() {
        let body = "let s = 0\nfor i in 0..5 { s = s + i }\nlet a = [10, 20, 30]\n\"\" + s + a[1] + a[-1] + (17 % 5) + sort([3,1,2])";
        let mut plain = Interpreter::new();
        let mut exact = Interpreter::new();
        assert_eq!(
            plain.exec(body).unwrap().unwrap().display(),
            exact.exec(&format!("enable bignum\n{body}")).unwrap().unwrap().display()
        );
    }

    #[test]
    fn loop_counters_are_exact_under_the_directive() {
        let mut i = tower_interp();
        assert_eq!(
            i.exec("let out = true\nfor k in 0..3 { out = out and (k is int) }\nout")
                .unwrap().unwrap().display(),
            "true"
        );
    }

    #[test]
    fn slash_annotation_asks_for_fractional_form() {
        let mut i = tower_interp();
        assert_eq!(i.exec("let x: / = 0.75\nx").unwrap().unwrap().display(), "3/4");
        assert_eq!(i.exec("let x: / = 1 / 3\nx").unwrap().unwrap().display(), "1/3");
        assert_eq!(i.exec("let x: / = 0.5f\nx").unwrap().unwrap().display(), "1/2");
        assert_eq!(i.exec("let x: / = 2\nx").unwrap().unwrap().display(), "2");
        assert_eq!(i.exec("let x: / = 0.75\nx is rational").unwrap().unwrap().display(), "true");
    }

    #[test]
    fn negative_slash_annotation_inverts_into_fractional_form() {
        let mut i = tower_interp();
        assert_eq!(i.exec("let x: -/ = 3\nx").unwrap().unwrap().display(), "1/3");
        assert_eq!(i.exec("let x: -/ = 3 / 4\nx").unwrap().unwrap().display(), "4/3");
        assert_eq!(i.exec("let x: -/ = 0.25\nx").unwrap().unwrap().display(), "4");
        assert_eq!(
            i.exec("let r: -/ = 1 / 220 + 1 / 470\nr").unwrap().unwrap().display(),
            "10340/69"
        );
        assert!(i.exec("let x: -/ = 0\nx").is_err());
    }

    #[test]
    fn slash_annotations_spell_out_as_words_too() {
        let mut i = tower_interp();
        for word in ["fraction", "frac", "ratio", "rational"] {
            assert_eq!(
                i.exec(&format!("let x: {word} = 0.75\nx")).unwrap().unwrap().display(),
                "3/4",
                "spelling {word}"
            );
        }
        for word in ["recip", "reciprocal", "inverse"] {
            assert_eq!(
                i.exec(&format!("let x: {word} = 4\nx")).unwrap().unwrap().display(),
                "1/4",
                "spelling {word}"
            );
        }
    }

    #[test]
    fn slash_annotations_work_on_params_and_returns() {
        let mut i = tower_interp();
        assert_eq!(
            i.exec("fn half(n: /) { return n / 2 }\nhalf(1)").unwrap().unwrap().display(),
            "1/2"
        );
        assert_eq!(
            i.exec("fn inv(n) -> -/ { return n }\ninv(8)").unwrap().unwrap().display(),
            "1/8"
        );
    }

    #[test]
    fn a_fraction_with_no_exact_form_is_refused() {
        let mut i = tower_interp();
        assert!(i.exec("let x: / = sin(1)\nx").is_err());
    }

    #[test]
    fn division_by_zero_errors_rather_than_yielding_infinity() {
        let mut i = tower_interp();
        assert!(i.eval("1 / 0").is_err());
        assert!(i.eval("1 / (2 - 2)").is_err());
    }

    #[test]
    fn without_the_directive_decimals_stay_floats_and_whole_numbers_stay_exact() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("0.1 + 0.2 == 0.3").unwrap().display(), "false");
        assert_eq!(i.eval("10 / 4").unwrap().display(), "2.5");
        assert_eq!(i.eval("0.1 is float").unwrap().display(), "true");
        assert_eq!(i.eval("2 ^ 53 + 1").unwrap().display(), "9007199254740993");
        assert_eq!(i.eval("0 - 2 ^ 53 - 1").unwrap().display(), "-9007199254740993");
        assert_eq!(i.eval("4294967297 * 4294967297").unwrap().display(), "18446744082299486209");
        assert_eq!(i.eval("3 ^ 40").unwrap().display(), "12157665459056928801");
        assert_eq!(i.eval("9007199254740993").unwrap().display(), "9007199254740993");
    }

    #[test]
    fn a_big_whole_number_that_does_not_divide_evenly_is_a_fraction_and_reads_back_as_one() {
        let mut i = Interpreter::new();
        let v = i.eval("(2 ^ 60 + 1) / 2").unwrap();
        let source = crate::interp::value_source(&v);
        assert_eq!(source.as_deref(), Some("1152921504606846977/2"));
        assert_eq!(i.eval("1152921504606846977/2").unwrap().display(), "1152921504606846977/2");
    }

    #[test]
    fn a_small_whole_number_that_does_not_divide_evenly_is_a_decimal() {
        let mut i = Interpreter::new();
        let v = i.eval("(2 ^ 50 + 1) / 2").unwrap();
        assert_eq!(crate::interp::value_source(&v).as_deref(), Some("562949953421312.5"));
    }

    #[test]
    fn a_fraction_has_its_numerator_and_denominator_as_n_and_m() {
        let mut i = Interpreter::new();
        i.exec("enable bignum\nlet frac = 62582073/8\nlet whole = 12").unwrap();
        let shown = |i: &mut Interpreter, src: &str| i.eval(src).map(|v| v.display()).map_err(|e| e.message);
        assert_eq!(shown(&mut i, "frac.n"), Ok("62582073".to_string()));
        assert_eq!(shown(&mut i, "frac.m"), Ok("8".to_string()));
        assert_eq!(shown(&mut i, "(frac + 1) % frac.m"), Ok("1/8".to_string()));
        assert_eq!(shown(&mut i, "whole.n"), Ok("12".to_string()));
        assert_eq!(shown(&mut i, "whole.m"), Ok("1".to_string()));
    }

    #[test]
    fn a_float_and_a_field_a_fraction_does_not_have_are_refused() {
        let mut i = Interpreter::new();
        i.exec("let x = 0.5\nlet frac = (2 ^ 60 + 1) / 2").unwrap();
        let shown = |i: &mut Interpreter, src: &str| i.eval(src).map(|v| v.display()).map_err(|e| e.message);
        assert_eq!(shown(&mut i, "x.n"), Err("cannot read field 'n' on number".to_string()));
        assert_eq!(shown(&mut i, "frac.q"), Err("a fraction has no field 'q'".to_string()));
        assert_eq!(shown(&mut i, "frac.m"), Ok("2".to_string()));
    }

    #[test]
    fn a_sum_of_whole_numbers_is_exact_even_where_a_running_total_passes_two_to_the_fifty_third() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("sum([2 ^ 53, 1])").unwrap().display(), "9007199254740993");
        assert_eq!(i.eval("sum([2 ^ 53, 1, 0 - 2 ^ 53])").unwrap().display(), "1");
        assert_eq!(i.eval("avg([2 ^ 53, 1, 0 - 2 ^ 53])").unwrap().display(), "0.3333333333");
    }

    #[test]
    fn under_enable_f64_a_sum_of_whole_numbers_rounds() {
        let mut i = Interpreter::new();
        i.exec("enable f64").unwrap();
        assert_eq!(i.eval("sum([2 ^ 53, 1])").unwrap().display(), "9007199254740992");
        assert_eq!(i.eval("sum([2 ^ 53, 1, 0 - 2 ^ 53])").unwrap().display(), "0");
        assert_eq!(i.eval("avg([2 ^ 53, 1, 0 - 2 ^ 53])").unwrap().display(), "0");
    }

    #[test]
    fn under_enable_f64_whole_numbers_past_two_to_the_fifty_third_round() {
        let mut i = Interpreter::new();
        i.exec("enable f64").unwrap();
        assert_eq!(i.eval("2 ^ 53 + 1").unwrap().display(), "9007199254740992");
        assert_eq!(i.eval("0 - 2 ^ 53 - 1").unwrap().display(), "-9007199254740992");
        assert_eq!(i.eval("4294967297 * 4294967297").unwrap().display(), "18446744082299486208");
        assert_eq!(i.eval("3 ^ 40").unwrap().display(), "12157665459056928768");
        assert_eq!(
            i.eval("9007199254740993").map(|v| v.display()).map_err(|e| e.message),
            Err("integer literal exceeds f64 precision — add `enable bignum` for exact bignums".to_string())
        );
    }

    #[test]
    fn use_dashu_directive_enables_tower() {
        let mut i = Interpreter::new();
        i.exec("enable bignum").unwrap();
        assert_eq!(i.exec("big(2) ^ 10").unwrap().unwrap().display(), "1024");

        let mut j = Interpreter::new();
        j.exec("enable complex").unwrap();
        assert_eq!(
            j.exec("complex(0, 1) * complex(0, 1) == -1").unwrap().unwrap().display(),
            "true"
        );
    }
