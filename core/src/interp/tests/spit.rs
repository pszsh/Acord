use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn spit_number() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("spit(3.5)").unwrap().display(), "3.5");
        assert_eq!(i.eval("spit(5)").unwrap().display(), "5");
        assert_eq!(i.eval("spit(2.0)").unwrap().display(), "2");
    }

    #[test]
    fn spit_string_quotes_and_escapes() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("spit(\"hi\")").unwrap().display(), "\"hi\"");
        assert_eq!(i.eval("spit(\"a\\nb\")").unwrap().display(), "\"a\\nb\"");
    }

    #[test]
    fn spit_array_recurses() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("spit([1, 2, 3])").unwrap().display(), "[1, 2, 3]");
        assert_eq!(i.eval("spit([1, \"x\", true])").unwrap().display(), "[1, \"x\", true]");
    }

    #[test]
    fn spit_struct_sorted_keys() {
        let mut i = Interpreter::new();
        i.exec("let p = {b: 2, a: 1}").unwrap();
        assert_eq!(i.eval("spit(p)").unwrap().display(), "{a: 1, b: 2}");
    }

    #[test]
    fn spit_struct_skips_type_tag() {
        let mut i = Interpreter::new();
        i.exec("let p = {__type: \"T\", a: 1}").unwrap();
        assert_eq!(i.eval("spit(p)").unwrap().display(), "{a: 1}");
    }

    #[test]
    fn spit_user_fn_reconstructs_source() {
        let mut i = Interpreter::new();
        i.exec("fn f(x) { return x * 2 + 1 }").unwrap();
        let expected = "fn f(x) {\n    return x * 2 + 1\n}";
        assert_eq!(i.eval("spit(f)").unwrap().display(), expected);
    }

    #[test]
    fn spit_user_fn_preserves_precedence_parens() {
        let mut i = Interpreter::new();
        i.exec("fn g(a, b, c) { return (a + b) * c }").unwrap();
        let expected = "fn g(a, b, c) {\n    return (a + b) * c\n}";
        assert_eq!(i.eval("spit(g)").unwrap().display(), expected);
    }

    #[test]
    fn spit_method_form_on_value() {
        let mut i = Interpreter::new();
        i.exec("let v = [1, 2]").unwrap();
        assert_eq!(i.eval("v.spit()").unwrap().display(), "[1, 2]");
    }

    #[test]
    fn spit_method_form_on_fn() {
        let mut i = Interpreter::new();
        i.exec("fn f(x) { return x + 1 }").unwrap();
        let expected = "fn f(x) {\n    return x + 1\n}";
        assert_eq!(i.eval("f.spit()").unwrap().display(), expected);
    }

    #[test]
    fn the_cord_qualified_spit_reads_a_definition_by_name() {
        let mut i = Interpreter::new();
        i.exec("fn f(x) { return x + 1 }").unwrap();
        assert_eq!(i.eval("cord::spit(f)").unwrap().display(), "fn f(x) {\n    return x + 1\n}");
        assert_eq!(i.eval("cord::spit(5)").unwrap().display(), "5");
    }

    #[test]
    fn spit_solved_fn_shows_rearranged_source() {
        let mut i = Interpreter::new();
        i.exec("fn ohms_pow(I, V) { return I * V }").unwrap();
        i.exec("let ohms_volt = solve!(V, ohms_pow)").unwrap();
        let expected = "fn ohms_volt(ohms_pow, I) {\n    return ohms_pow / I\n}";
        assert_eq!(i.eval("spit(ohms_volt)").unwrap().display(), expected);
    }

    #[test]
    fn spit_solved_fn_falls_back_when_unsolvable() {
        let mut i = Interpreter::new();
        i.exec("fn f(x) { return x + sin(x) }").unwrap();
        i.exec("let g = solve!(x, f)").unwrap();
        assert_eq!(i.eval("spit(g)").unwrap().display(), "let g = solve!(x, f)");
    }

    #[test]
    fn spit_spice_value_prepends_guard() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("let c = 1nF").unwrap();
        let s = i.eval("spit(c)").unwrap().display();
        assert!(s.starts_with("enable spice\n"), "got: {}", s);
        assert!(s.trim_end().ends_with("F"), "got: {}", s);
    }

    #[test]
    fn spit_output_is_inert() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval("spit(\"let z = 5\")").unwrap().display(), "\"let z = 5\"");
        assert!(i.eval("z").is_err());
    }

    #[test]
    fn spit_requires_one_argument() {
        let mut i = Interpreter::new();
        assert!(i.eval("spit()").is_err());
        assert!(i.eval("spit(1, 2)").is_err());
    }
