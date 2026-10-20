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
    fn a_struct_decl_names_a_type_and_binds_no_variable() {
        let mut i = Interpreter::new();
        i.exec("Struct Point { x, y }").unwrap();
        assert!(i.eval("Point").is_err());
        assert_eq!(i.struct_fields("Point").unwrap().len(), 2);
    }

    #[test]
    fn a_declared_struct_annotation_builds_an_instance() {
        let mut i = Interpreter::new();
        i.exec("Struct Point { x, y }").unwrap();
        i.exec("let p: Point = {x: 1, y: 2}").unwrap();
        assert_eq!(i.eval("p.x").unwrap().display(), "1");
        assert_eq!(i.eval("p.y").unwrap().display(), "2");
        assert_eq!(i.eval("p").unwrap().display(), "Point {x: 1, y: 2}");
    }

    #[test]
    fn instance_fields_are_writable() {
        let mut i = Interpreter::new();
        i.exec("Struct Point { x, y }").unwrap();
        i.exec("let p: Point = {x: 1, y: 2}").unwrap();
        i.exec("p.x = 5").unwrap();
        assert_eq!(i.eval("p.x").unwrap().display(), "5");
    }

    #[test]
    fn a_missing_field_is_rejected() {
        let mut i = Interpreter::new();
        i.exec("Struct Point { x, y }").unwrap();
        let err = i.exec("let p: Point = {x: 1}").unwrap_err();
        assert!(err.message.contains("missing field 'y'"), "{}", err.message);
    }

    #[test]
    fn an_undeclared_field_is_rejected() {
        let mut i = Interpreter::new();
        i.exec("Struct Point { x, y }").unwrap();
        let err = i.exec("let p: Point = {x: 1, y: 2, z: 3}").unwrap_err();
        assert!(err.message.contains("no field 'z'"), "{}", err.message);
    }

    #[test]
    fn declared_field_types_apply_to_the_instance() {
        let mut i = Interpreter::new();
        i.exec("Struct Mix { a, b: str, c }").unwrap();
        i.exec("let m: Mix = {a: 1, b: 2, c: 3}").unwrap();
        assert_eq!(i.eval("m.b is str").unwrap().display(), "true");
        assert_eq!(i.eval("m.a is str").unwrap().display(), "false");
    }

    #[test]
    fn a_lossy_field_value_is_rejected() {
        let mut i = Interpreter::new();
        i.exec("Struct Counted { n: int }").unwrap();
        let err = i.exec("let c: Counted = {n: 3.7}").unwrap_err();
        assert!(err.message.contains("Counted.n"), "{}", err.message);
    }

    #[test]
    fn struct_decl_empty() {
        let mut i = Interpreter::new();
        i.exec("Struct Empty {}").unwrap();
        i.exec("let e: Empty = {}").unwrap();
        assert_eq!(i.eval("e").unwrap().display(), "Empty {}");
    }

    #[test]
    fn struct_decl_typed_fields_accepted_multiline() {
        let mut i = Interpreter::new();
        i.exec("Struct OhmsLaw {\n    r: Ω,\n    i: A,\n    f: V,\n    p: W,\n}").unwrap();
        assert_eq!(i.struct_fields("OhmsLaw").unwrap().len(), 4);
    }

    #[test]
    fn struct_decl_with_spice_units_matches_original_report() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("Struct Rail {\n    ac: v,\n    dc: v,\n    z: Ω\n}").unwrap();
        i.exec("let r: Rail = {ac: 5, dc: 12, z: 50}").unwrap();
        assert_eq!(i.eval("r.ac").unwrap().display(), "5v");
        assert_eq!(i.eval("r.z").unwrap().display(), "50 Ω");
    }

    #[test]
    fn a_struct_type_travels_with_module_exports() {
        let mut lib = Interpreter::new();
        lib.exec("Struct Point { x, y }").unwrap();
        let exports = lib.exports();

        let mut app = Interpreter::new();
        app.import_all(&exports);
        app.exec("let p: Point = {x: 1, y: 2}").unwrap();
        assert_eq!(app.eval("p").unwrap().display(), "Point {x: 1, y: 2}");
    }

    #[test]
    fn a_struct_type_can_be_imported_by_name() {
        let mut lib = Interpreter::new();
        lib.exec("Struct Point { x, y }").unwrap();
        let exports = lib.exports();

        let mut app = Interpreter::new();
        assert!(app.import_item(&exports, "Point"));
        app.exec("let p: Point = {x: 1, y: 2}").unwrap();
        assert_eq!(app.eval("p.x").unwrap().display(), "1");
    }

    #[test]
    fn a_declared_struct_beats_a_unit_label_of_the_same_name() {
        let mut i = Interpreter::new();
        i.exec("enable spice").unwrap();
        i.exec("Struct F { n }").unwrap();
        i.exec("let a: F = {n: 1}").unwrap();
        assert_eq!(i.eval("a").unwrap().display(), "F {n: 1}");
    }

#[test]
fn a_struct_holding_itself_shows_the_repeat_as_dots_and_one_holding_another_shows_it_whole() {
    let shown = |src: &str| {
        let mut i = Interpreter::new();
        i.exec(src).expect("the program runs");
        i.eval("s").expect("s answers").display()
    };
    assert_eq!(
        [shown("let s = {a: 1}\ns.b = s"), shown("let t = {c: 2}\nlet s = {a: 1}\ns.b = t")],
        ["{a: 1, b: {...}}", "{a: 1, b: {c: 2}}"],
    );
}
