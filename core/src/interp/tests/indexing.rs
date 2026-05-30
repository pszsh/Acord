use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn array_index() {
        assert_eq!(eval_one("[10, 20, 30][1]"), "20");
    }

    #[test]
    fn array_index_variable() {
        let input = "let arr = [10, 20, 30]\n/= arr[2]";
        assert_eq!(eval(input), "30");
    }

    #[test]
    fn array_negative_index() {
        assert_eq!(eval_one("[10, 20, 30][-1]"), "30");
    }

    #[test]
    fn string_index() {
        assert_eq!(eval_one("\"hello\"[0]"), "h");
    }

    #[test]
    fn array_index_out_of_bounds() {
        let result = eval_one("[1, 2][5]");
        assert!(result.contains("error"), "should error: {}", result);
    }

    #[test]
    fn array_slot_assignment() {
        let mut i = Interpreter::new();
        i.exec_line("let arr = [1, 2, 3]").unwrap();
        i.exec_line("arr[1] = 42").unwrap();
        assert_eq!(i.eval_expr_str("arr").unwrap().display(), "[1, 42, 3]");
    }
