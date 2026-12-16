use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use super::ast::{Expr, LambdaDef, Stmt};
use super::types::held_annotation;
use super::value::Value;
use super::Interpreter;

pub fn definition_hash(stmt: &Stmt) -> u64 {
    let mut h = DefaultHasher::new();
    stmt.undocumented().hash(&mut h);
    h.finish()
}

pub fn fn_identity(params: &[(String, Option<String>)], return_type: Option<&str>, body: &[Stmt]) -> u64 {
    let body: Vec<Stmt> = body.iter().map(Stmt::undocumented).collect();
    let mut h = DefaultHasher::new();
    (params, return_type, body).hash(&mut h);
    h.finish()
}

pub fn closure_identity(params: &[String], body: &[Stmt]) -> u64 {
    let body: Vec<Stmt> = body.iter().map(Stmt::undocumented).collect();
    let mut h = DefaultHasher::new();
    (params, body).hash(&mut h);
    h.finish()
}

pub fn definition_name(stmt: &Stmt) -> Option<String> {
    match stmt {
        Stmt::FnDef { name, .. } => Some(name.clone()),
        Stmt::SolveDef { name, .. } => Some(name.clone()),
        Stmt::StructDef { name, .. } => Some(name.clone()),
        Stmt::EnumDef { name, .. } => Some(name.clone()),
        Stmt::TraitDef { name, .. } => Some(name.clone()),
        Stmt::ImplBlock { type_name, trait_name, methods } => {
            let mut names: Vec<&str> = methods
                .iter()
                .filter_map(|m| match m {
                    Stmt::FnDef { name, .. } => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            names.sort_unstable();
            Some(format!(
                "impl\u{0}{type_name}\u{0}{}\u{0}{}",
                trait_name.as_deref().unwrap_or(""),
                names.join(",")
            ))
        }
        _ => None,
    }
}

pub fn definition_fingerprints(stmts: &[Stmt]) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    for s in stmts {
        if let Some(name) = definition_name(s) {
            out.insert(name, definition_hash(s));
        }
    }
    out
}

pub fn dirty_definitions(prev: &HashMap<String, u64>, stmts: &[Stmt]) -> Vec<String> {
    let mut dirty = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for s in stmts {
        if let Some(name) = definition_name(s) {
            if prev.get(&name) != Some(&definition_hash(s)) {
                dirty.push(name.clone());
            }
            seen.insert(name);
        }
    }
    for name in prev.keys() {
        if !seen.contains(name) {
            dirty.push(name.clone());
        }
    }
    dirty
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledTypes {
    pub vars: HashMap<String, String>,
    pub returns: String,
}

pub trait CompiledDispatch {
    fn call(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>>;
    fn call_closure(
        &self,
        interp: &mut Interpreter,
        depth: u32,
        def: &LambdaDef,
        args: &[Value],
    ) -> Option<Result<Value, String>>;
    fn compiled_types(&self, interp: &Interpreter, name: &str) -> Vec<CompiledTypes>;
    fn runs(&self, interp: &Interpreter, name: &str) -> String;
}

pub const DISPATCH_BUILTINS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "hypot", "pow", "copysign", "fmod",
    "sqrt", "cbrt", "abs", "ln", "log", "floor", "ceil", "round",
    "min", "max", "sum", "avg", "count", "len", "range", "push",
];

pub const VALUE_BUILTINS: &[&str] = &["sort", "distinct", "unique"];

pub const PURE_BUILTINS: &[&str] = &[
    "assert", "assert_eq", "big", "chunk", "complex", "delta", "drop", "flatten", "panic", "rational", "real", "skip",
    "std_devp", "std_devs", "take", "window", "zip",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypedHigher {
    Map,
    Filter,
    Fold,
    Reduce,
    All,
    Any,
}

impl TypedHigher {
    pub fn arguments(self) -> usize {
        match self {
            TypedHigher::Fold => 3,
            _ => 2,
        }
    }

    pub fn takes(self) -> usize {
        match self {
            TypedHigher::Fold | TypedHigher::Reduce => 2,
            _ => 1,
        }
    }
}

pub fn typed_higher<'e>(name: &str, args: &'e [Expr]) -> Option<(TypedHigher, &'e crate::interp::LambdaDef)> {
    let higher = match name.to_ascii_lowercase().as_str() {
        "map" => TypedHigher::Map,
        "filter" => TypedHigher::Filter,
        "fold" => TypedHigher::Fold,
        "reduce" => TypedHigher::Reduce,
        "all" => TypedHigher::All,
        "any" => TypedHigher::Any,
        _ => return None,
    };
    let Some(Expr::Lambda(def)) = args.last() else { return None };
    (args.len() == higher.arguments() && def.params.len() == higher.takes()).then_some((higher, &**def))
}

pub fn is_pure_numeric_body(body: &[Stmt], self_name: &str, is_user_fn: &dyn Fn(&str) -> bool) -> bool {
    body.iter().all(|s| stmt_is_pure(s, self_name, is_user_fn))
}

fn stmt_is_pure(s: &Stmt, me: &str, is_user_fn: &dyn Fn(&str) -> bool) -> bool {
    match s {
        Stmt::Let(_, ann, e) | Stmt::Const(_, ann, e) => {
            (ann.is_none() || held_annotation(ann.as_deref()).is_some()) && expr_is_pure(e, me, is_user_fn)
        }
        Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => expr_is_pure(e, me, is_user_fn),
        Stmt::PathAssign(Expr::Index(root, at), e) => {
            matches!(**root, Expr::Ident(_)) && expr_is_pure(at, me, is_user_fn) && expr_is_pure(e, me, is_user_fn)
        }
        Stmt::While(c, b) => {
            expr_is_pure(c, me, is_user_fn) && b.iter().all(|s| stmt_is_pure(s, me, is_user_fn))
        }
        Stmt::IfElse(c, t, e) => {
            expr_is_pure(c, me, is_user_fn)
                && t.iter().all(|s| stmt_is_pure(s, me, is_user_fn))
                && e.as_ref().is_none_or(|b| b.iter().all(|s| stmt_is_pure(s, me, is_user_fn)))
        }
        Stmt::ForLoop(_, it, b) => {
            expr_is_pure(it, me, is_user_fn) && b.iter().all(|s| stmt_is_pure(s, me, is_user_fn))
        }
        _ => false,
    }
}

fn expr_is_pure(e: &Expr, me: &str, is_user_fn: &dyn Fn(&str) -> bool) -> bool {
    match e {
        Expr::Num(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Ident(_) | Expr::BigInt(_)
        | Expr::Spice(_, _) => true,
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
            expr_is_pure(a, me, is_user_fn) && expr_is_pure(b, me, is_user_fn)
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => expr_is_pure(a, me, is_user_fn),
        Expr::Array(xs) => xs.iter().all(|x| expr_is_pure(x, me, is_user_fn)),
        Expr::If(c, t, e) => {
            expr_is_pure(c, me, is_user_fn) && t.iter().chain(e).all(|s| stmt_is_pure(s, me, is_user_fn))
        }
        Expr::Struct(fs) => fs.iter().all(|(_, v)| expr_is_pure(v, me, is_user_fn)),
        Expr::Call(name, args) if typed_higher(name, args).is_some() => {
            let (closure, rest) = args.split_last().expect("a higher-order call has its closure last");
            let Expr::Lambda(def) = closure else { return false };
            is_pure_numeric_body(&def.body, me, is_user_fn) && rest.iter().all(|a| expr_is_pure(a, me, is_user_fn))
        }
        Expr::Call(name, args) => {
            (name == me
                || is_user_fn(name)
                || DISPATCH_BUILTINS.contains(&name.to_ascii_lowercase().as_str())
                || VALUE_BUILTINS.contains(&name.as_str())
                || PURE_BUILTINS.contains(&name.as_str()))
                && args.iter().all(|a| expr_is_pure(a, me, is_user_fn))
        }
        Expr::Path { segments, args: Some(args), .. } => {
            segments.first().map(|s| s.as_str()) == Some("crate")
                && args.iter().all(|a| expr_is_pure(a, me, is_user_fn))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::parse_program;

    fn hashes(src: &str) -> HashMap<String, u64> {
        definition_fingerprints(&parse_program(src).expect("parse"))
    }

    #[test]
    fn reformatting_leaves_the_fingerprint_unchanged() {
        let tight = "fn add(a,b){return a+b}";
        let loose = "fn add( a , b ) {\n    return a + b\n}";
        assert_eq!(hashes(tight)["add"], hashes(loose)["add"]);
    }

    #[test]
    fn comments_and_blank_lines_do_not_dirty_a_definition() {
        let plain = "fn area(r) {\n    return 3 * r * r\n}";
        let noisy = "fn area(r) {\n\n    // the area, roughly\n    return 3 * r * r\n\n}";
        let prev = hashes(plain);
        assert!(dirty_definitions(&prev, &parse_program(noisy).unwrap()).is_empty());
    }

    #[test]
    fn a_changed_body_is_dirty() {
        let before = "fn f(x) {\n    return x + 1\n}";
        let after = "fn f(x) {\n    return x + 2\n}";
        let prev = hashes(before);
        assert_eq!(dirty_definitions(&prev, &parse_program(after).unwrap()), vec!["f".to_string()]);
    }

    #[test]
    fn a_rename_reads_as_a_new_definition_and_a_deletion() {
        let before = "fn f(x) {\n    return x\n}";
        let after = "fn g(x) {\n    return x\n}";
        let prev = hashes(before);
        let mut dirty = dirty_definitions(&prev, &parse_program(after).unwrap());
        dirty.sort();
        assert_eq!(dirty, vec!["f".to_string(), "g".to_string()]);
    }

    #[test]
    fn two_impl_blocks_on_one_type_do_not_collide() {
        let src = "impl Foo {\n    fn a(self) {\n        return 1\n    }\n}\nimpl Foo {\n    fn b(self) {\n        return 2\n    }\n}";
        let fps = hashes(src);
        assert_eq!(fps.len(), 2, "distinct impl blocks need distinct fingerprints: {fps:?}");
    }

    #[test]
    fn an_untouched_neighbour_stays_clean_when_a_sibling_changes() {
        let before = "fn a(x) {\n    return x + 1\n}\nfn b(x) {\n    return x * 2\n}";
        let after = "fn a(x) {\n    return x + 1\n}\nfn b(x) {\n    return x * 3\n}";
        let prev = hashes(before);
        assert_eq!(dirty_definitions(&prev, &parse_program(after).unwrap()), vec!["b".to_string()]);
    }

    #[test]
    fn pure_bodies_are_dispatch_candidates_and_impure_ones_are_not() {
        let none = |_: &str| false;

        let pure = parse_program("fn f(x) {\n    let y = x * x\n    return sqrt(y) + 1\n}").unwrap();
        let Stmt::FnDef { body, .. } = &pure[0] else { panic!() };
        assert!(is_pure_numeric_body(body, "f", &none));

        let impure = parse_program("fn g(x) {\n    return x + rand()\n}").unwrap();
        let Stmt::FnDef { body, .. } = &impure[0] else { panic!() };
        assert!(!is_pure_numeric_body(body, "g", &none));

        let via_helper = parse_program("fn h(x) {\n    return other(x)\n}").unwrap();
        let Stmt::FnDef { body, .. } = &via_helper[0] else { panic!() };
        assert!(!is_pure_numeric_body(body, "h", &none));
        assert!(is_pure_numeric_body(body, "h", &|n| n == "other"));

        let recursive = parse_program("fn rec(x) {\n    if (x < 2) { return x }\n    return rec(x - 1) + rec(x - 2)\n}").unwrap();
        let Stmt::FnDef { body, .. } = &recursive[0] else { panic!() };
        assert!(is_pure_numeric_body(body, "rec", &none));
        assert!(!is_pure_numeric_body(body, "notrec", &none));
    }

    #[test]
    fn a_pure_builtin_is_a_candidate_and_an_impure_one_or_a_closure_kept_for_later_is_not() {
        let none = |_: &str| false;
        let body_of = |src: &str| match parse_program(src).unwrap().remove(0) {
            Stmt::FnDef { body, .. } => body,
            other => panic!("not a function: {other:?}"),
        };
        assert!(is_pure_numeric_body(&body_of("fn f(xs) {\n    return take(flatten(xs), 2)\n}"), "f", &none));
        assert!(!is_pure_numeric_body(&body_of("fn f(xs) {\n    return take(flatten(xs), rand())\n}"), "f", &none));
        assert!(!is_pure_numeric_body(&body_of("fn f(xs) {\n    return sort_by(flatten(xs), |x| 0 - x)\n}"), "f", &none));
    }

    #[test]
    fn writing_an_element_of_a_named_array_and_pushing_are_candidates_and_deeper_writes_are_not() {
        let none = |_: &str| false;
        let body_of = |src: &str| match parse_program(src).unwrap().remove(0) {
            Stmt::FnDef { body, .. } => body,
            other => panic!("not a function: {other:?}"),
        };
        let flat = body_of("fn f(x) {\n    let a = [x, x]\n    a[0] = x + 1\n    a = push(a, x)\n    return a\n}");
        assert!(is_pure_numeric_body(&flat, "f", &none));
        let nested = body_of("fn f(x) {\n    let a = [[x]]\n    a[0][0] = x\n    return a\n}");
        assert!(!is_pure_numeric_body(&nested, "f", &none));
        let field = body_of("fn f(x) {\n    let p = {a: x}\n    p.a = 1\n    return p\n}");
        assert!(!is_pure_numeric_body(&field, "f", &none));
    }

    #[test]
    fn the_interpreter_offers_every_call_and_runs_what_the_jit_declines() {
        use crate::interp::Interpreter;
        use std::rc::Rc;

        struct Mock;
        impl CompiledDispatch for Mock {
            fn call(&self, _interp: &mut Interpreter, _depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
                let a0 = match args.first() {
                    Some(Value::Number(n)) => *n,
                    _ => return None,
                };
                match name {
                    "sq" | "ptyped" => Some(Ok(Value::Number(a0 * a0 + 1000.0))),
                    _ => None,
                }
            }

            fn call_closure(
                &self,
                _interp: &mut Interpreter,
                _depth: u32,
                _def: &crate::interp::LambdaDef,
                _args: &[Value],
            ) -> Option<Result<Value, String>> {
                None
            }

            fn compiled_types(&self, _interp: &Interpreter, _name: &str) -> Vec<CompiledTypes> {
                Vec::new()
            }

            fn runs(&self, _interp: &Interpreter, _name: &str) -> String {
                String::new()
            }
        }

        let mut i = Interpreter::new();
        i.exec("fn sq(x) {\n    return x * x\n}\nfn cube(x) {\n    return x * x * x\n}\nfn ptyped(x: number) {\n    return x * x\n}").unwrap();

        assert_eq!(i.eval("sq(3)").unwrap().display(), "9");

        i.set_compiled_dispatch(Rc::new(Mock));

        assert_eq!(i.eval("sq(3)").unwrap().display(), "1009");
        assert_eq!(i.eval("ptyped(3)").unwrap().display(), "1009");
        assert_eq!(i.eval("cube(3)").unwrap().display(), "27");

        i.clear_compiled_dispatch();
        assert_eq!(i.eval("sq(3)").unwrap().display(), "9");
    }
}
