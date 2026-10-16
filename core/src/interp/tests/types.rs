use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn is_keyword_basic() {
        assert_eq!(eval_one("true is bool"), "true");
        assert_eq!(eval_one("false is bool"), "true");
        assert_eq!(eval_one("\"hello\" is str"), "true");
        assert_eq!(eval_one("[1, 2, 3] is array"), "true");
        assert_eq!(eval_one("1 is int"), "true");
        assert_eq!(eval_one("1 is float"), "true");
        assert_eq!(eval_one("1.0 is int"), "true");
        assert_eq!(eval_one("1.5 is int"), "false");
        assert_eq!(eval_one("1.5 is float"), "true");
        assert_eq!(eval_one("1 is bool"), "false");
        assert_eq!(eval_one("true is int"), "false");
        assert_eq!(eval_one("\"42\" is int"), "false");
    }

    #[test]
    fn is_keyword_in_if() {
        let input = "let x: bool = 0\nlet r = false\nif (x is bool) {\n    r = true\n}\n/= r";
        assert_eq!(eval(input), "true");
    }

    #[test]
    fn is_keyword_combines_with_logic() {
        let input = "let x = 5\n/= x is int and x > 0";
        assert_eq!(eval(input), "true");
        let input2 = "let x = 5\n/= x is bool or x is int";
        assert_eq!(eval(input2), "true");
    }

    #[test]
    fn an_unrecognised_annotation_is_a_type_error_until_units_are_asked_for() {
        let mut i = Interpreter::new();
        let err = i.exec("let x: F = 22").unwrap_err();
        assert!(err.message.contains("unknown type"), "{}", err.message);
    }

    #[test]
    fn use_spice_turns_an_unrecognised_annotation_into_a_unit() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("let x: F = 22").unwrap();
        assert_eq!(i.eval("x").unwrap().display(), "22F");
    }

    #[test]
    fn use_si_turns_an_unrecognised_annotation_into_a_unit() {
        let mut i = Interpreter::new();
        i.exec("enable SI").unwrap();
        i.exec("let d: km = 5").unwrap();
        assert_eq!(i.eval("d").unwrap().display(), "5km");
    }

    #[test]
    fn a_function_parameter_annotation_follows_the_same_gate() {
        let mut i = Interpreter::new();
        i.exec("fn charge(c: F) { c }").unwrap();
        let err = i.eval("charge(22)").unwrap_err();
        assert!(err.message.contains("unknown type"), "{}", err.message);
    }

    #[test]
    fn a_refused_parameter_leaves_the_callers_variables_alone() {
        let mut i = Interpreter::new();
        i.exec("let a = 1\nfn f(a, b: int) {\n    return a\n}").unwrap();
        assert_eq!(i.eval("f(5, 2)").unwrap().display(), "5");
        assert_eq!(i.eval("f(5, 2.5)").unwrap_err().message, "f(): parameter 'b': cannot coerce number 2.5 to int");
        assert_eq!(i.eval("a").unwrap().display(), "1");
    }

    #[test]
    fn type_annotation_int_lossy_rejected() {
        let input = "let x: int = 3.7\n/= x";
        let result = eval(input);
        assert!(result.contains("error") || result.contains("lossy"), "should reject lossy: {}", result);
    }

    #[test]
    fn type_annotation_int_exact_accepted() {
        let input = "let x: int = 3.0\n/= x";
        assert_eq!(eval(input), "3");
    }

    #[test]
    fn type_stickiness_reassign_lossy_rejected() {
        let input = "let f: bool = 0\nf = 0.1\n/= f";
        let result = eval(input);
        assert!(result.contains("error") || result.contains("lossy") || result.contains("false"),
            "should reject lossy reassign: {}", result);
    }

    #[test]
    fn type_stickiness_reassign_clean_accepted() {
        let input = "let f: bool = 0\nf = 1\n/= f";
        assert_eq!(eval(input), "true");
    }

    #[test]
    fn type_stickiness_redeclare_changes_type() {
        let input = "let x: int = 3\nlet x: bool = 1\n/= x";
        assert_eq!(eval(input), "true");
    }

    #[test]
    fn type_annotation_bool_valid() {
        let input = "let x: bool = 1\n/= x";
        assert_eq!(eval(input), "true");
    }

    #[test]
    fn type_annotation_bool_zero() {
        let input = "let x: bool = 0\n/= x";
        assert_eq!(eval(input), "false");
    }

    #[test]
    fn type_annotation_bool_invalid() {
        let input = "let x: bool = 2\n/= x";
        let result = eval(input);
        assert!(result.contains("error"), "should error: {}", result);
    }

    #[test]
    fn type_annotation_str() {
        let input = "let x: str = \"hello\"\n/= x";
        assert_eq!(eval(input), "hello");
    }

    #[test]
    fn type_annotation_str_from_int_clean() {
        let input = "let x: str = 42\n/= x";
        assert_eq!(eval(input), "42");
    }

    #[test]
    fn type_annotation_str_from_float_clean() {
        let input = "let x: str = 3.14\n/= x";
        assert_eq!(eval(input), "3.14");
    }

    #[test]
    fn type_annotation_int_from_str_clean() {
        let input = "let x: int = \"42\"\n/= x";
        assert_eq!(eval(input), "42");
    }

    #[test]
    fn type_annotation_int_from_str_lossy_rejected() {
        let input = "let x: int = \"3.7\"\n/= x";
        let result = eval(input);
        assert!(result.contains("error") || result.contains("lossy"),
            "should reject: {}", result);
    }

    #[test]
    fn let_with_array_type_annotation() {
        let mut i = Interpreter::new();
        i.exec("let pos: arr = [1, 2, 3, 4]").unwrap();
        let v = i.get_var("pos").unwrap();
        assert!(matches!(v, Value::Array(_)));
    }

    #[test]
    fn let_array_type_aliases() {
        for ty in ["arr", "array", "vec", "list"] {
            let mut i = Interpreter::new();
            i.exec(&format!("let x: {} = [1, 2]", ty)).unwrap();
            assert!(matches!(i.get_var("x").unwrap(), Value::Array(_)),
                "alias {} failed", ty);
        }
    }

    #[test]
    fn fn_return_type_arr_accepts_array() {
        let mut i = Interpreter::new();
        i.exec("fn which(degree) -> arr {\n    return [0, 0]\n}").unwrap();
        let v = i.eval("which(5)").unwrap();
        match v {
            Value::Array(a) => assert_eq!(a.len(), 2),
            other => panic!("expected array, got {:?}", other),
        }
    }

    #[test]
    fn fn_return_type_array_aliases() {
        let mut i = Interpreter::new();
        for ty in ["arr", "array", "vec", "list"] {
            i.exec(&format!("fn f_{}() -> {} {{ return [1, 2, 3] }}", ty, ty)).unwrap();
            let v = i.eval(&format!("f_{}()", ty)).unwrap();
            assert!(matches!(v, Value::Array(_)), "{} return type rejected", ty);
        }
    }

    #[test]
    fn fn_return_type_null_accepts_void() {
        let mut i = Interpreter::new();
        i.exec("fn noop() -> null { }").unwrap();
        let v = i.eval("noop()").unwrap();
        assert!(matches!(v, Value::Void));
    }

    #[test]
    fn fn_return_type_struct_accepts_struct() {
        let mut i = Interpreter::new();
        i.exec("fn make() -> struct {\n    return {x: 1, y: 2}\n}").unwrap();
        let v = i.eval("make()").unwrap();
        assert!(matches!(v, Value::Struct(_)));
    }

    #[test]
    fn fn_param_type_wraps_arg_on_entry() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("fn f(c: F) { return c }").unwrap();
        let v = i.eval("f(5)").unwrap();
        assert_eq!(v.display(), "5F");
    }

    #[test]
    fn fn_return_type_overrides_algebra() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("fn ry(c: F, l: H) -> ohm { return l * c }").unwrap();
        let v = i.eval("ry(2, 3)").unwrap();
        assert_eq!(v.display(), "6ohm");
    }

    #[test]
    fn fn_return_type_tags_raw_result() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("fn square(x) -> V { x * x }").unwrap();
        let v = i.eval("square(4)").unwrap();
        assert_eq!(v.display(), "16V");
    }

    #[test]
    fn float_annotation_accepts_decimal() {
        let mut i = Interpreter::new();
        i.exec("let x: float = 0.25f").unwrap();
        assert_eq!(i.eval("x").unwrap().display(), "0.25");
    }
