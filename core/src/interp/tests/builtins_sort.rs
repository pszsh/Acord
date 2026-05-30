use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn sort_numeric_ascending() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("sort([3, 1, 4, 1, 5, 9, 2, 6])").unwrap().display(),
                   "[1, 1, 2, 3, 4, 5, 6, 9]");
    }

    #[test]
    fn sort_by_user_key() {
        let mut i = Interpreter::new();
        i.exec_line("fn neg(x) {\n    return 0 - x\n}").unwrap();
        assert_eq!(i.eval_expr_str("sort_by([1, 2, 3], neg)").unwrap().display(),
                   "[3, 2, 1]");
    }
