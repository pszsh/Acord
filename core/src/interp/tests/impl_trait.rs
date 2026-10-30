use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn impl_static_constructor() {
        let mut i = Interpreter::new();
        i.exec("impl Point {\n    fn new(x, y) {\n        return {__type: \"Point\", x: x, y: y}\n    }\n}").unwrap();
        let v = i.eval("Point::new(3, 4)").unwrap();
        match v {
            Value::Struct(s) => {
                assert!(matches!(s.get("x"), Some(Value::Number(n)) if *n == 3.0));
                assert!(matches!(s.get("y"), Some(Value::Number(n)) if *n == 4.0));
            }
            _ => panic!("expected struct"),
        }
    }

    #[test]
    fn impl_method_call() {
        let mut i = Interpreter::new();
        i.exec("impl Vec2 {\n    fn new(x, y) {\n        return {__type: \"Vec2\", x: x, y: y}\n    }\n    fn length(self) {\n        return sqrt(self.x^2 + self.y^2)\n    }\n}").unwrap();
        i.exec("let v = Vec2::new(3, 4)").unwrap();
        let v = i.eval("v.length()").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 5.0));
    }

    #[test]
    fn impl_method_with_args() {
        let mut i = Interpreter::new();
        i.exec("impl Vec2 {\n    fn new(x, y) {\n        return {__type: \"Vec2\", x: x, y: y}\n    }\n    fn add(self, other) {\n        return Vec2::new(self.x + other.x, self.y + other.y)\n    }\n}").unwrap();
        i.exec("let a = Vec2::new(1, 2)").unwrap();
        i.exec("let b = Vec2::new(3, 4)").unwrap();
        let v = i.eval("a.add(b)").unwrap();
        match v {
            Value::Struct(s) => {
                assert!(matches!(s.get("x"), Some(Value::Number(n)) if *n == 4.0));
                assert!(matches!(s.get("y"), Some(Value::Number(n)) if *n == 6.0));
            }
            _ => panic!("expected struct"),
        }
    }

    #[test]
    fn trait_def_and_impl() {
        let mut i = Interpreter::new();
        i.exec("trait Measurable {\n    fn area(self)\n}").unwrap();
        i.exec("impl Measurable for Circle {\n    fn area(self) {\n        return pi * self.r^2\n    }\n}").unwrap();
        i.exec("impl Circle {\n    fn new(r) {\n        return {__type: \"Circle\", r: r}\n    }\n}").unwrap();
        i.exec("let c = Circle::new(5)").unwrap();
        let v = i.eval("c.area()").unwrap();
        let expected = std::f64::consts::PI * 25.0;
        match v {
            Value::Number(n) => assert!((n - expected).abs() < 1e-10),
            _ => panic!("expected number"),
        }
    }

    #[test]
    fn trait_missing_method_errors() {
        let mut i = Interpreter::new();
        i.exec("trait Drawable {\n    fn draw(self)\n    fn bounds(self)\n}").unwrap();
        let result = i.exec("impl Drawable for Box {\n    fn draw(self) {\n        return 0\n    }\n}");
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("missing required method 'bounds'"));
    }

    #[test]
    fn method_len_on_array() {
        let mut i = Interpreter::new();
        i.exec("let pos = [1, 2, 3, 4]").unwrap();
        let v = i.eval("pos.len()").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 4.0));
    }

    #[test]
    fn method_call_on_array_literal() {
        let mut i = Interpreter::new();
        let v = i.eval("[1, 2, 3].len()").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 3.0));
    }

    #[test]
    fn method_on_untyped_struct_errors() {
        let mut i = Interpreter::new();
        i.exec("let p = {x: 1, y: 2}").unwrap();
        let result = i.eval("p.length()");
        assert!(result.is_err());
    }

const COUNTED: &str = "impl Tag {\n    fn new(id) {\n        return {__type: \"Tag\", id: id}\n    }\n    fn plus(self, n) {\n        return self.id + n\n    }\n    fn half(self) -> int {\n        return self.id / 2\n    }\n}";

#[test]
fn a_method_takes_the_arguments_it_declares_and_returns_what_it_states() {
    let mut i = crate::interp::Interpreter::new();
    i.exec(COUNTED).expect("the methods define");
    assert_eq!(
        [
            "Tag::new(1).plus(2)",
            "Tag::plus(Tag::new(1), 2)",
            "Tag::new(1).plus(2, 3)",
            "Tag::new(1).plus()",
            "Tag::new()",
            "Tag::new(4).half()",
            "Tag::new(3).half()",
        ]
        .map(|e| i.eval(e).map(|v| v.display()).map_err(|e| e.to_string())),
        [
            Ok("3".to_string()),
            Ok("3".to_string()),
            Err("Tag::plus() expects 1 arguments, got 2".to_string()),
            Err("Tag::plus() expects 1 arguments, got 0".to_string()),
            Err("Tag::new() expects 1 arguments, got 0".to_string()),
            Ok("2".to_string()),
            Err("Tag::half() return: cannot coerce number 1.5 to int".to_string()),
        ],
    );
}
