use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn take_caps_at_length() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("take([1, 2, 3], 2)").unwrap().display(), "[1, 2]");
        assert_eq!(i.eval_expr_str("take([1, 2, 3], 10)").unwrap().display(), "[1, 2, 3]");
    }

    #[test]
    fn skip_drops_n() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("skip([1, 2, 3, 4], 2)").unwrap().display(), "[3, 4]");
        assert_eq!(i.eval_expr_str("drop([1, 2, 3, 4], 1)").unwrap().display(), "[2, 3, 4]");
    }

    #[test]
    fn chunk_partitions_remainder_in_tail() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("chunk([1, 2, 3, 4, 5], 2)").unwrap().display(),
                   "[[1, 2], [3, 4], [5]]");
    }

    #[test]
    fn window_slides_one_at_a_time() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("window([1, 2, 3, 4], 2)").unwrap().display(),
                   "[[1, 2], [2, 3], [3, 4]]");
        assert_eq!(i.eval_expr_str("window([1, 2], 5)").unwrap().display(), "[]");
    }

    #[test]
    fn zip_anchors_on_left_and_pads_right() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("zip([1, 2, 3], [10, 20, 30])").unwrap().display(),
                   "[[1, 10], [2, 20], [3, 30]]");
        assert_eq!(i.eval_expr_str("zip([1, 2, 3], [10])").unwrap().display(),
                   "[[1, 10], [2, null], [3, null]]");

        assert_eq!(i.eval_expr_str("zip([1], [10, 20, 30])").unwrap().display(),
                   "[[1, 10]]");
    }

    #[test]
    fn flatten_one_level() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("flatten([[1, 2], [3], [4, 5]])").unwrap().display(),
                   "[1, 2, 3, 4, 5]");
    }

    #[test]
    fn distinct_preserves_first_occurrence() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("distinct([3, 1, 4, 1, 5, 9, 2, 6, 5])").unwrap().display(),
                   "[3, 1, 4, 5, 9, 2, 6]");
    }

    #[test]
    fn delta_pairwise_differences() {
        let mut i = Interpreter::new();
        assert_eq!(i.eval_expr_str("delta([1, 3, 6, 10])").unwrap().display(), "[2, 3, 4]");
        assert_eq!(i.eval_expr_str("delta([5])").unwrap().display(), "[]");
    }
