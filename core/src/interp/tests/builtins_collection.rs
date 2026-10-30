#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn len_function() {
        assert_eq!(eval_one("len(\"hello\")"), "5");
        assert_eq!(eval_one("len([1, 2, 3])"), "3");
    }

    #[test]
    fn push_builtin() {
        let input = "let arr = [1, 2]\nlet arr = push(arr, 3)\n/= arr";
        assert_eq!(eval(input), "[1, 2, 3]");
    }

    fn ran(i: &mut crate::interp::Interpreter, src: &str, shown: &str) -> Result<String, String> {
        i.exec(src).map_err(|e| e.message)?;
        i.eval(shown).map(|v| v.display()).map_err(|e| e.message)
    }

    #[test]
    fn a_push_into_its_own_array_reads_the_pushed_value_before_the_push() {
        let mut i = crate::interp::Interpreter::new();
        assert_eq!(ran(&mut i, "let a = [7]\nlet k = 0\nwhile k < 3 {\n    a = push(a, len(a))\n    k = k + 1\n}", "a"), Ok("[7, 1, 2, 3]".to_string()));
        assert_eq!(ran(&mut i, "let b = [7]\nlet c = b\nb = push(b, 8)", "[b, c]"), Ok("[[7, 8], [7]]".to_string()));
    }

    #[test]
    fn a_push_into_its_own_array_goes_to_a_host_push_when_there_is_one() {
        let mut i = crate::interp::Interpreter::new();
        i.register_builtin("push", |_, _| Ok(crate::interp::Value::Str("hosted".into())));
        assert_eq!(ran(&mut i, "let a = [7]\na = push(a, 8)", "a"), Ok("hosted".to_string()));
    }

    #[test]
    fn a_push_into_what_is_not_an_array_still_refuses() {
        let mut i = crate::interp::Interpreter::new();
        assert_eq!(ran(&mut i, "let a = 5\na = push(a, 8)", "a"), Err("push() expects an array or a ring as first argument".to_string()));
        assert_eq!(ran(&mut i, "let s: array = [1]\ns = push(s, 2)", "s"), Ok("[1, 2]".to_string()));
    }

    #[test]
    fn range_expression() {
        assert_eq!(eval_one("0..5"), "[0, 1, 2, 3, 4]");
    }

#[test]
fn the_length_of_text_counts_the_characters_its_index_reaches() {
    let mut i = crate::interp::Interpreter::new();
    assert_eq!(
        [i.eval("len(\"héllo\")"), i.eval("\"héllo\"[len(\"héllo\") - 1]"), i.eval("len(\"hello\")")]
            .map(|v| v.map(|v| v.display()).map_err(|e| e.to_string())),
        [Ok("5".to_string()), Ok("o".to_string()), Ok("5".to_string())],
    );
}
