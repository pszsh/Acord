use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn struct_literal_and_field_read() {
        let mut i = Interpreter::new();
        i.exec_line("let p = {x: 1, y: 2}").unwrap();
        assert_eq!(i.eval_expr_str("p.x").unwrap().display(), "1");
        assert_eq!(i.eval_expr_str("p.y").unwrap().display(), "2");
    }

    #[test]
    fn struct_field_write() {
        let mut i = Interpreter::new();
        i.exec_line("let p = {x: 1, y: 2}").unwrap();
        i.exec_line("p.x = 99").unwrap();
        assert_eq!(i.eval_expr_str("p.x").unwrap().display(), "99");
    }

    #[test]
    fn struct_nested_field_write() {
        let mut i = Interpreter::new();
        i.exec_line("let n = {pos: {x: 1, y: 2}, r: 5}").unwrap();
        i.exec_line("n.pos.x = 42").unwrap();
        assert_eq!(i.eval_expr_str("n.pos.x").unwrap().display(), "42");
        assert_eq!(i.eval_expr_str("n.r").unwrap().display(), "5");
    }

    #[test]
    fn struct_in_array_field_mutates_through_index() {
        let mut i = Interpreter::new();
        i.exec_line("let nodes = [{x: 1, r: 10}, {x: 2, r: 20}]").unwrap();
        i.exec_line("nodes[1].r = 99").unwrap();
        assert_eq!(i.eval_expr_str("nodes[1].r").unwrap().display(), "99");
        assert_eq!(i.eval_expr_str("nodes[0].r").unwrap().display(), "10");
    }

    #[test]
    fn struct_field_unknown_errors() {
        let mut i = Interpreter::new();
        i.exec_line("let p = {x: 1}").unwrap();
        assert!(i.eval_expr_str("p.missing").is_err());
    }

    #[test]
    fn struct_display_formats_in_order() {
        let mut i = Interpreter::new();
        let v = i.eval_expr_str("{name: \"a\", value: 5}").unwrap();
        assert_eq!(v.display(), "{name: \"a\", value: 5}");
    }
