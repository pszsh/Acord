use std::rc::Rc;

use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

fn shown(i: &mut Interpreter, source: &str) -> Result<String, String> {
    i.eval(source).map(|v| v.display()).map_err(|e| e.to_string())
}

fn doubling() -> Extension {
    Extension::new("doubling").function("double", |n: f64| n * 2.0)
}

#[test]
fn a_typed_function_converts_its_arguments_and_refuses_the_wrong_kind() {
    let mut i = Interpreter::new();
    i.extend(doubling()).expect("the extension is added");
    assert_eq!(
        [shown(&mut i, "double(21)"), shown(&mut i, "double(\"x\")"), shown(&mut i, "double(1, 2)")],
        [
            Ok("42".to_string()),
            Err("double(): expected a number, got str".to_string()),
            Err("double() expects 1 argument, got 2".to_string()),
        ],
    );
}

#[test]
fn a_form_receives_its_arguments_unevaluated() {
    let mut i = Interpreter::new();
    i.extend(Extension::new("quoting").form("arity", |_, args, _| Ok(Value::Number(args.len() as f64))))
        .expect("the extension is added");
    assert_eq!(
        [shown(&mut i, "arity(undefined_name, 2)"), shown(&mut i, "undefined_name")],
        [Ok("2".to_string()), Err("undefined variable 'undefined_name'".to_string())],
    );
}

#[test]
fn an_extension_that_names_a_builtin_is_refused_and_one_that_does_not_is_added() {
    let added = |name: &str| Interpreter::new().extend(Extension::new("shadow").function(name, |n: f64| n));
    assert_eq!(
        [added("sin"), added("sine")],
        [Err("the extension 'shadow' names 'sin', which is a builtin".to_string()), Ok(())],
    );
}

#[test]
fn a_function_two_extensions_name_is_refused_and_a_second_name_is_added() {
    let second = |name: &str| {
        let mut i = Interpreter::new();
        i.extend(doubling()).expect("the first extension is added");
        i.extend(Extension::new("again").function(name, |n: f64| n))
    };
    assert_eq!(
        [second("double"), second("triple")],
        [Err("the extension 'again' names 'double', which 'doubling' already does".to_string()), Ok(())],
    );
}

#[test]
fn an_extension_added_twice_is_refused_and_one_with_its_own_name_is_added() {
    let second = |name: &str| {
        let mut i = Interpreter::new();
        i.extend(doubling()).expect("the first extension is added");
        i.extend(Extension::new(name))
    };
    assert_eq!(
        [second("doubling"), second("halving")],
        [Err("the extension 'doubling' is already added".to_string()), Ok(())],
    );
}

#[test]
fn extensions_lists_the_extensions_in_the_order_they_were_added() {
    let mut i = Interpreter::new();
    i.extend(Extension::new("second")).expect("added");
    i.extend(Extension::new("first")).expect("added");
    assert_eq!(shown(&mut i, "extensions()"), Ok("[\"second\", \"first\"]".to_string()));
}

struct AlphaIsPi;

impl Syntax for AlphaIsPi {
    fn rewrite(&self, tokens: &mut Vec<Token>) {
        for token in tokens.iter_mut() {
            if let TokenKind::Ident(name) = &mut token.kind
                && name == "alpha"
            {
                *name = "pi".to_string();
            }
        }
    }
}

#[test]
fn a_rewrite_runs_before_parsing() {
    let mut plain = Interpreter::new();
    let mut i = Interpreter::new();
    i.extend(Extension::new("alpha").syntax(AlphaIsPi)).expect("added");
    assert_eq!(
        [shown(&mut i, "alpha"), shown(&mut plain, "alpha")],
        [shown(&mut plain, "pi"), Err("undefined variable 'alpha'".to_string())],
    );
}

#[test]
fn a_name_reaches_the_builtin_only_when_nothing_takes_it_first() {
    let plain = Interpreter::new();
    let mut extended = Interpreter::new();
    extended.extend(doubling()).expect("added");
    let mut defined = Interpreter::new();
    defined.exec("fn map(xs, f) {\n    return xs\n}").unwrap();
    let mut solved = Interpreter::new();
    solved.exec("fn square(x) {\n    return x * x\n}\nlet map = solve!(x, square)").unwrap();
    let mut aliased = Interpreter::new();
    aliased.add_crate_alias("map", vec!["crate".to_string(), "lists".to_string(), "map".to_string()]);
    assert_eq!(
        [
            plain.reaches_builtin("map"),
            extended.reaches_builtin("map"),
            defined.reaches_builtin("map"),
            solved.reaches_builtin("map"),
            aliased.reaches_builtin("map"),
        ],
        [true, true, false, false, false],
    );
}

#[test]
fn provide_and_shared_round_trip_typed_state() {
    use std::cell::RefCell;
    let i = Interpreter::new();
    let payload: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(vec![1, 2, 3]));
    i.provide(payload.clone());
    let got: Rc<RefCell<Vec<i32>>> = i.shared().expect("shared state missing");
    assert_eq!(*got.borrow(), vec![1, 2, 3]);
}

#[test]
fn shared_returns_none_for_unprovided_type() {
    let i = Interpreter::new();
    let got: Option<Rc<u64>> = i.shared();
    assert!(got.is_none());
}

#[test]
fn an_error_that_begins_with_nul_is_raised_and_only_a_return_returns() {
    let ran = |message: &'static str| {
        let mut i = Interpreter::new();
        i.extend(Extension::new("boom").values("boom", move |_, _, _| Err(message.to_string()))).expect("added");
        i.exec("fn f(x) {\n    let y = boom(x)\n    return 7\n}").expect("the program runs");
        shown(&mut i, "f(1)")
    };
    assert_eq!([ran("boom"), ran("\0boom")], [Err("boom".to_string()), Err("\0boom".to_string())]);
}

struct Claims {
    consumes: bool,
}

impl Syntax for Claims {
    fn statement(&self, p: &mut Parser) -> Option<Result<Stmt, String>> {
        if self.consumes {
            p.advance();
        }
        Some(Ok(Stmt::ExprStmt(Expr::Num(7.0))))
    }
}

#[test]
fn syntax_that_parses_a_statement_from_no_tokens_is_refused_and_syntax_that_reads_a_token_is_kept() {
    let ran = |consumes: bool| {
        let mut i = Interpreter::new();
        i.extend(Extension::new("claims").syntax(Claims { consumes })).expect("added");
        i.exec("1").map(|v| v.map(|v| v.display())).map_err(|e| e.to_string())
    };
    assert_eq!(
        [ran(true), ran(false)],
        [Ok(Some("7".to_string())), Err("the extension 'claims' parsed a statement from no tokens".to_string())],
    );
}

struct Counter {
    count: f64,
}

fn counters() -> (Kind<Counter>, Extension) {
    let kind = KindBuilder::<Counter>::new("Counter")
        .field_mut("count", |c| c.count, |c, n: f64| {
            c.count = n;
            Ok(())
        })
        .method("bump", |_, object, _, _| {
            let mut counter = object.borrow_mut::<Counter>().expect("a Counter");
            counter.count += 1.0;
            Ok(Value::Number(counter.count))
        })
        .display(|c, _| Value::Str(format!("Counter at {}", c.count)))
        .build();
    let made = kind.clone();
    (kind, Extension::new("counters").function("counter", move |n: f64| made.make(Counter { count: n })))
}

#[test]
fn an_object_reads_and_writes_its_fields_and_calls_its_methods_on_one_shared_value() {
    let (_, extension) = counters();
    let mut i = Interpreter::new();
    i.extend(extension).expect("added");
    i.exec("let c = counter(3)\nlet d = c\nc.count = 10\nd.bump()").expect("the program runs");
    assert_eq!(
        [
            shown(&mut i, "c.count"),
            shown(&mut i, "c.missing"),
            i.exec("c.missing = 1").map(|_| "written".to_string()).map_err(|e| e.to_string()),
        ],
        [Ok("11".to_string()), Err("no field 'missing' on Counter".to_string()), Err("no field 'missing' on Counter".to_string())],
    );
}

#[test]
fn an_object_shows_itself_through_its_kind_and_by_name_without_one() {
    let (kind, _) = counters();
    let bare = KindBuilder::<()>::new("Bare").build();
    let i = Interpreter::new();
    assert_eq!(
        [
            i.display_value(&kind.make(Counter { count: 2.0 }), DisplayFormat::Inline),
            i.display_value(&bare.make(()), DisplayFormat::Inline),
        ],
        ["Counter at 2".to_string(), "<Bare>".to_string()],
    );
}

#[test]
fn objects_are_equal_when_their_kind_says_so_and_otherwise_only_to_themselves() {
    let measured = KindBuilder::<f64>::new("Measured").equal(|a, b| a == b).build();
    let bare = KindBuilder::<f64>::new("Bare").build();
    let mut i = Interpreter::new();
    i.set_var("a", measured.make(1.0));
    i.set_var("b", measured.make(1.0));
    i.set_var("c", bare.make(1.0));
    i.set_var("d", bare.make(1.0));
    assert_eq!(
        [shown(&mut i, "a == b"), shown(&mut i, "c == d"), shown(&mut i, "c == c")],
        [Ok("true".to_string()), Ok("false".to_string()), Ok("true".to_string())],
    );
}
