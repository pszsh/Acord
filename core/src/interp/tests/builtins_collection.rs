use crate::interp::*;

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

    #[test]
    fn range_expression() {
        assert_eq!(eval_one("0..5"), "[0, 1, 2, 3, 4]");
    }
