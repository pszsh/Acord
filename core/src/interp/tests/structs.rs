use std::rc::Rc;

use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;
use crate::interp::tests::expectation::session;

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
        assert_eq!(i.eval("r.z").unwrap().display(), "50Ω");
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
fn a_struct_given_itself_holds_a_copy_that_is_written_apart_from_it() {
    session()
        .given("let s = {a: 1}")
        .given("s.b = s")
        .eval("s")
        .is("{a: 1, b: {a: 1}}")
        .expect("s.b is the struct s was before the write");

    session()
        .given("let s = {a: 1}")
        .given("s.b = s")
        .given("s.b.a = 7")
        .eval("s")
        .is("{a: 1, b: {a: 7}}")
        .expect("a write through s.b leaves s.a");
}

#[test]
fn a_struct_bound_to_a_second_name_is_written_through_that_name_alone() {
    session()
        .given("let p = {x: 1}")
        .given("let q = p")
        .given("q.x = 2")
        .eval("[p.x, q.x]")
        .is("[1, 2]")
        .expect("writing q leaves p");

    session()
        .given("let p = {x: 1}")
        .given("let q = p")
        .given("p.x = 2")
        .eval("[p.x, q.x]")
        .is("[2, 1]")
        .expect("writing p leaves q");
}

#[test]
fn an_array_of_structs_bound_to_a_second_name_is_written_through_that_name_alone() {
    session()
        .given("let nodes = [{r: 1}, {r: 2}]")
        .given("let b = nodes")
        .given("b[0].r = 5")
        .eval("[nodes[0].r, b[0].r]")
        .is("[1, 5]")
        .expect("writing b's element leaves nodes");

    session()
        .given("let nodes = [{r: 1}, {r: 2}]")
        .given("let b = nodes")
        .given("nodes[0].r = 5")
        .eval("[nodes[0].r, b[0].r]")
        .is("[5, 1]")
        .expect("writing nodes' element leaves b");
}

#[test]
fn an_index_after_a_field_writes_the_array_the_field_holds() {
    session()
        .given("let p = {items: [1, 2]}")
        .given("p.items[0] = 9")
        .eval("p")
        .is("{items: [9, 2]}")
        .expect("the field's array takes the write");

    session()
        .given("let p = {items: 3}")
        .given("p.items[0] = 9")
        .eval("p")
        .fails("setup `p.items[0] = 9` did not run: cannot index into number")
        .expect("a field holding a number takes no index");
}

type Store = Rc<std::cell::RefCell<std::collections::BTreeMap<(u64, String), Value>>>;

fn stored(kind: &str, store: &Store, inner: Option<Kind<u64>>) -> Kind<u64> {
    let read = store.clone();
    let write = store.clone();
    KindBuilder::<u64>::new(kind)
        .any_field(move |object, field| {
            let id = *object.borrow::<u64>()?;
            match (&inner, field) {
                (Some(mesh), "mesh") => Some(mesh.make(id + 10)),
                _ => read.borrow().get(&(id, field.to_string())).cloned(),
            }
        })
        .any_set(move |object, field, value| {
            if field == "mesh" {
                return Some(Err("mesh is not writable".to_string()));
            }
            let id = *object.borrow::<u64>()?;
            write.borrow_mut().insert((id, field.to_string()), value);
            Some(Ok(()))
        })
        .build()
}

struct Scene {
    body: Kind<u64>,
}

impl Names for Scene {
    fn ident(&self, _i: &Interpreter, name: &str) -> Option<Result<Value, String>> {
        (name == "ctl").then(|| Ok(self.body.make(3)))
    }
    fn qualified(&self, _i: &Interpreter, base: &str, segment: &str) -> Option<Result<Value, String>> {
        (base == "scene" && segment == "body").then(|| Ok(self.body.make(1)))
    }
}

fn scene() -> Interpreter {
    let store = Store::default();
    let mesh = stored("mesh", &store, None);
    let body = stored("body", &store, Some(mesh));
    let mut i = Interpreter::new();
    i.extend(Extension::new("scene").names(Scene { body })).expect("the scene extension is added");
    i
}

#[test]
fn a_scene_object_is_written_through_its_path_and_through_a_second_name() {
    let mut i = scene();
    i.exec("scene::body.x = 4").expect("a write through the path runs");
    assert_eq!(i.eval("scene::body.x").map(|v| v.display()), Ok("4".to_string()));
    i.exec("let m = scene::body\nm.x = 5").expect("a write through a second name runs");
    assert_eq!(i.eval("scene::body.x").map(|v| v.display()), Ok("5".to_string()));
}

#[test]
fn a_name_an_extension_declares_is_written_through_and_a_name_nothing_declares_is_not() {
    let mut i = scene();
    i.exec("ctl.n = 1\nfn bump() {\n    ctl.n = ctl.n + 1\n}\nbump()").expect("writes through a declared name run");
    assert_eq!(i.eval("ctl.n").map(|v| v.display()), Ok("2".to_string()));
    assert_eq!(i.exec("other.n = 1").map(|_| ()).map_err(|e| e.to_string()), Err("undefined variable 'other'".to_string()));
}

#[test]
fn a_write_inside_an_object_held_by_an_object_goes_to_the_inner_one() {
    let mut i = scene();
    i.exec("scene::body.mesh.q = 8").expect("the inner object takes the write");
    assert_eq!(i.eval("scene::body.mesh.q").map(|v| v.display()), Ok("8".to_string()));
    assert_eq!(
        i.exec("scene::body.mesh = 8").map(|_| ()).map_err(|e| e.to_string()),
        Err("mesh is not writable".to_string()),
    );
}

#[test]
fn a_qualified_name_holding_a_value_takes_no_write() {
    let mut i = Interpreter::new();
    assert_eq!(i.exec("cord::pi.x = 1").map(|_| ()).map_err(|e| e.to_string()), Err("assignment must start at a variable".to_string()));
}

#[test]
fn the_indices_of_an_assignment_are_evaluated_left_to_right() {
    session()
        .given("enable ring")
        .given("let order = ring(4)")
        .given("fn at(n) {\n    order.push(n)\n    return n\n}")
        .given("let a = [[0, 0], [0, 0]]")
        .given("a[at(1)][at(0)] = 5")
        .eval("[history(order), a]")
        .is("[[1, 0], [[0, 0], [5, 0]]]")
        .expect("the outer index is evaluated first");

    session()
        .given("enable ring")
        .given("let order = ring(4)")
        .given("fn at(n) {\n    order.push(n)\n    return n\n}")
        .given("let a = [[0, 0], [0, 0]]")
        .given("a[at(0)][at(1)] = 5")
        .eval("[history(order), a]")
        .is("[[0, 1], [[0, 5], [0, 0]]]")
        .expect("swapped indices are evaluated in their own order");
}
