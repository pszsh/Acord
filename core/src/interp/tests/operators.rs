use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

#[test]
fn struct_add_overload_dispatches_to_impl() {
    let mut i = Interpreter::new();
    i.exec("impl Vec2 { fn new(x, y) { return {__type: \"Vec2\", x: x, y: y} } fn add(self, other) { return Vec2::new(self.x + other.x, self.y + other.y) } }").unwrap();
    i.exec("let a = Vec2::new(1, 2)").unwrap();
    i.exec("let b = Vec2::new(3, 4)").unwrap();
    let v = i.eval("(a + b).x").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 4.0));
    let v = i.eval("(a + b).y").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 6.0));
}

#[test]
fn struct_mul_overload_dispatches() {
    let mut i = Interpreter::new();
    i.exec("impl Scale { fn new(f) { return {__type: \"Scale\", f: f} } fn mul(self, other) { return Scale::new(self.f * other.f) } }").unwrap();
    i.exec("let a = Scale::new(3)").unwrap();
    i.exec("let b = Scale::new(4)").unwrap();
    let v = i.eval("(a * b).f").unwrap();
    assert!(matches!(v, Value::Number(n) if n == 12.0));
}

#[test]
fn struct_eq_overload_overrides_default_false() {
    let mut i = Interpreter::new();
    i.exec("impl Tag { fn new(id) { return {__type: \"Tag\", id: id} } fn eq(self, other) { return self.id == other.id } }").unwrap();
    i.exec("let a = Tag::new(7)").unwrap();
    i.exec("let b = Tag::new(7)").unwrap();
    let v = i.eval("a == b").unwrap();
    assert!(matches!(v, Value::Bool(true)));
}

#[test]
fn struct_neg_overload_dispatches() {
    let mut i = Interpreter::new();
    i.exec("impl Money { fn new(c) { return {__type: \"Money\", c: c} } fn neg(self) { return Money::new(-self.c) } }").unwrap();
    i.exec("let m = Money::new(5)").unwrap();
    let v = i.eval("(-m).c").unwrap();
    assert!(matches!(v, Value::Number(n) if n == -5.0));
}

#[test]
fn a_struct_without_an_eq_method_equals_one_with_the_same_fields_and_values() {
    assert_eq!(eval_one("{a: 1} == {a: 1}"), "true");
    assert_eq!(eval_one("{a: 1} != {a: 1}"), "false");
    assert_eq!(eval_one("{a: 1} == {a: 2}"), "false");
    assert_eq!(eval_one("{a: 1} == {b: 1}"), "false");
    assert_eq!(eval_one("{a: 1} == {a: 1, b: 2}"), "false");
    assert_eq!(eval_one("{a: [1, {b: 2}]} == {a: [1, {b: 2}]}"), "true");
    assert_eq!(eval_one("{a: [1, {b: 2}]} == {a: [1, {b: 3}]}"), "false");
}

#[test]
fn an_array_equals_one_of_the_same_length_with_equal_elements_in_order() {
    assert_eq!(eval_one("[3, 5] == [3, 5]"), "true");
    assert_eq!(eval_one("[1.5] == [1.5]"), "true");
    assert_eq!(eval_one("[3, 5] != [3, 5]"), "false");
    assert_eq!(eval_one("[3, 5] == [5, 3]"), "false");
    assert_eq!(eval_one("[3, 5] == [3, 5, 7]"), "false");
    assert_eq!(eval_one("[3, 5] != [3, 6]"), "true");
    assert_eq!(eval_one("[[1, \"a\"], [true]] == [[1, \"a\"], [true]]"), "true");
    assert_eq!(eval_one("[[1, \"a\"], [true]] == [[1, \"a\"], [false]]"), "false");
    assert_eq!(eval_one("[3.0] == [3]"), "true");
    assert_eq!(eval_one("[] == []"), "true");
    assert_eq!(eval_one("[3] == 3"), "false");
}

#[test]
fn structs_given_themselves_compare_by_the_copies_they_hold() {
    let mut i = Interpreter::new();
    i.exec("let a = {x: 1}\na.b = a\nlet c = {x: 1}\nc.b = c\nlet d = {x: 2}\nd.b = d").unwrap();
    assert_eq!(i.eval("a == {x: 1, b: {x: 1}}").map(|v| v.display()), Ok("true".to_string()));
    assert_eq!(i.eval("a == c").map(|v| v.display()), Ok("true".to_string()));
    assert_eq!(i.eval("a == d").map(|v| v.display()), Ok("false".to_string()));
}

#[test]
fn an_eq_method_decides_equality_of_its_type_inside_an_array() {
    let mut i = Interpreter::new();
    i.exec("impl Tag { fn new(id, note) { return {__type: \"Tag\", id: id, note: note} } fn eq(self, other) { return self.id == other.id } }").unwrap();
    assert_eq!(i.eval("[Tag::new(7, \"x\")] == [Tag::new(7, \"y\")]").map(|v| v.display()), Ok("true".to_string()));
    assert_eq!(i.eval("[Tag::new(7, \"x\")] == [Tag::new(8, \"x\")]").map(|v| v.display()), Ok("false".to_string()));
}

fn vectors() -> Kind<u64> {
    KindBuilder::<u64>::new("vec")
        .operator(|_, op, left, right, _| {
            let id = |v: &Value| match v {
                Value::Object(object) => object.borrow::<u64>().map(|id| *id),
                _ => None,
            };
            let (a, b) = (id(left)?, id(right)?);
            match op {
                Op::Add => Some(Ok(Value::Number((a + b) as f64))),
                Op::Eq => Some(Ok(Value::Bool(a == b))),
                _ => None,
            }
        })
        .unary(|_, op, object, _| match op {
            Op::Neg => Some(Ok(Value::Number(-(*object.borrow::<u64>()? as f64)))),
            _ => None,
        })
        .build()
}

fn evaluated(i: &mut Interpreter, source: &str) -> Result<String, String> {
    i.eval(source).map(|v| v.display()).map_err(|e| e.to_string())
}

#[test]
fn an_object_kind_handles_addition_and_a_kind_without_operators_is_refused() {
    let mut i = Interpreter::new();
    i.set_var("u", vectors().make(3));
    i.set_var("v", vectors().make(4));
    let other = KindBuilder::<u64>::new("other").build();
    i.set_var("p", other.make(1));
    i.set_var("q", other.make(2));
    assert_eq!(
        [evaluated(&mut i, "u + v"), evaluated(&mut i, "p + q")],
        [Ok("7".to_string()), Err("type error: cannot apply Add to \"object\" and \"object\"".to_string())],
    );
}

#[test]
fn an_object_kind_decides_equality() {
    let mut i = Interpreter::new();
    i.set_var("u", vectors().make(5));
    i.set_var("v", vectors().make(5));
    i.set_var("w", vectors().make(6));
    assert_eq!([evaluated(&mut i, "u == v"), evaluated(&mut i, "u == w")], [Ok("true".to_string()), Ok("false".to_string())]);
}

#[test]
fn an_object_kind_handles_negation() {
    let mut i = Interpreter::new();
    i.set_var("u", vectors().make(9));
    assert_eq!(evaluated(&mut i, "-u"), Ok("-9".to_string()));
}

#[test]
fn module_reload_picks_up_changed_file_without_restart() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("acord-reload-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("conf.cord");

    let mut i = Interpreter::new();
    i.add_module_path("conf", &file);

    fs::write(&file, "let setting = 1").unwrap();
    i.exec("use conf").unwrap();
    assert!(matches!(i.get_var("setting"), Some(Value::Number(n)) if n == 1.0));

    fs::write(&file, "let setting = 2").unwrap();
    i.exec("use conf").unwrap();
    assert!(matches!(i.get_var("setting"), Some(Value::Number(n)) if n == 2.0));

    fs::remove_dir_all(&dir).ok();
}
