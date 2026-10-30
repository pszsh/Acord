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
        i.exec("let arr = [1, 2, 3]").unwrap();
        i.exec("arr[1] = 42").unwrap();
        assert_eq!(i.eval("arr").unwrap().display(), "[1, 42, 3]");
    }

    #[test]
    fn a_negative_slot_is_written_counting_from_the_end_as_it_is_read() {
        let mut i = Interpreter::new();
        i.exec("let arr = [1, 2, 3]").unwrap();
        i.exec("arr[-1] = 42").unwrap();
        assert_eq!(i.eval("arr").unwrap().display(), "[1, 2, 42]");
        assert_eq!(i.exec("arr[-4] = 7").map(|_| ()).map_err(|e| e.to_string()), Err("index -4 out of bounds (len 3)".to_string()));
        assert_eq!(i.eval("arr").unwrap().display(), "[1, 2, 42]");
    }

#[test]
fn an_index_or_a_range_bound_that_is_not_whole_is_refused() {
    let mut i = crate::interp::Interpreter::new();
    i.exec("let xs = [10, 20, 30]\nlet nan = sqrt(-1)").expect("the values are made");
    let shown = |i: &mut crate::interp::Interpreter, e: &str| i.eval(e).map(|v| v.display()).map_err(|e| e.to_string());
    assert_eq!(
        ["xs[1]", "xs[1.7]", "xs[nan]", "range(0, 2)", "range(0.5, 2)", "0..2.5"].map(|e| shown(&mut i, e)),
        [
            Ok("20".to_string()),
            Err("index must be a whole number, got 1.7".to_string()),
            Err("index must be a whole number, got NaN".to_string()),
            Ok("[0, 1]".to_string()),
            Err("range bounds must be whole numbers, got 0.5".to_string()),
            Err("range bounds must be whole numbers, got 2.5".to_string()),
        ],
    );
    assert_eq!(
        i.exec("xs[0.5] = 1").map(|_| ()).map_err(|e| e.to_string()),
        Err("index must be a whole number, got 0.5".to_string()),
    );
}
