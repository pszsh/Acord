use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn struct_literal_and_field_read() {
        let mut i = Interpreter::new();
        i.exec("let p = {x: 1, y: 2}").unwrap();
        assert_eq!(i.eval("p.x").unwrap().display(), "1");
        assert_eq!(i.eval("p.y").unwrap().display(), "2");
    }

    #[test]
    fn struct_field_write() {
        let mut i = Interpreter::new();
        i.exec("let p = {x: 1, y: 2}").unwrap();
        i.exec("p.x = 99").unwrap();
        assert_eq!(i.eval("p.x").unwrap().display(), "99");
    }

    #[test]
    fn struct_nested_field_write() {
        let mut i = Interpreter::new();
        i.exec("let n = {pos: {x: 1, y: 2}, r: 5}").unwrap();
        i.exec("n.pos.x = 42").unwrap();
        assert_eq!(i.eval("n.pos.x").unwrap().display(), "42");
        assert_eq!(i.eval("n.r").unwrap().display(), "5");
    }

    #[test]
    fn struct_in_array_field_mutates_through_index() {
        let mut i = Interpreter::new();
        i.exec("let nodes = [{x: 1, r: 10}, {x: 2, r: 20}]").unwrap();
        i.exec("nodes[1].r = 99").unwrap();
        assert_eq!(i.eval("nodes[1].r").unwrap().display(), "99");
        assert_eq!(i.eval("nodes[0].r").unwrap().display(), "10");
    }

    #[test]
    fn struct_field_unknown_errors() {
        let mut i = Interpreter::new();
        i.exec("let p = {x: 1}").unwrap();
        assert!(i.eval("p.missing").is_err());
    }

    #[test]
    fn struct_display_formats_in_order() {
        let mut i = Interpreter::new();
        let v = i.eval("{name: \"a\", value: 5}").unwrap();
        assert_eq!(v.display(), "{name: \"a\", value: 5}");
    }

    #[test]
    fn struct_decl_binds_struct_with_declared_fields() {
        let mut i = Interpreter::new();
        i.exec("Struct Point { x, y }").unwrap();
        assert_eq!(i.eval("Point is struct").unwrap().display(), "true");
        assert!(i.eval("Point.x").is_ok());
        assert!(i.eval("Point.y").is_ok());
        assert!(i.eval("Point.z").is_err());
    }

    #[test]
    fn struct_decl_fields_writable_and_readable() {
        let mut i = Interpreter::new();
        i.exec("Struct Point { x, y }").unwrap();
        i.exec("Point.x = 5").unwrap();
        i.exec("Point.y = 7").unwrap();
        assert_eq!(i.eval("Point.x").unwrap().display(), "5");
        assert_eq!(i.eval("Point.y").unwrap().display(), "7");
    }

    #[test]
    fn struct_decl_typed_fields_accepted_multiline() {
        let mut i = Interpreter::new();
        i.exec("Struct OhmsLaw {\n    r: Ω,\n    i: A,\n    f: V,\n    p: W,\n}").unwrap();
        assert_eq!(i.eval("OhmsLaw is struct").unwrap().display(), "true");
        assert!(i.eval("OhmsLaw.r").is_ok());
        assert!(i.eval("OhmsLaw.p").is_ok());
    }

    #[test]
    fn struct_decl_mixed_typed_and_untyped_fields() {
        let mut i = Interpreter::new();
        i.exec("Struct Mix { a, b: float, c }").unwrap();
        assert!(i.eval("Mix.a").is_ok());
        assert!(i.eval("Mix.b").is_ok());
        assert!(i.eval("Mix.c").is_ok());
    }

    #[test]
    fn struct_decl_empty() {
        let mut i = Interpreter::new();
        i.exec("Struct Empty {}").unwrap();
        assert_eq!(i.eval("Empty is struct").unwrap().display(), "true");
    }

    #[test]
    fn struct_decl_with_spice_units_matches_original_report() {
        let mut i = Interpreter::new();
        i.exec("use spice").unwrap();
        i.exec("Struct x {\n    ac: v,\n    dc: v,\n    z: Ω\n}").unwrap();
        assert_eq!(i.eval("x is struct").unwrap().display(), "true");
        assert!(i.eval("x.ac").is_ok());
        assert!(i.eval("x.z").is_ok());
    }
