use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::interp::ast::Expr;
use crate::interp::value::Value;
use crate::interp::Interpreter;

/// introspection builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    _depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "hooks" if args.is_empty() => Some(Ok(introspect_hooks(interp))),
        "module_paths" if args.is_empty() => Some(Ok(introspect_module_paths(interp))),
        "module_subpaths" if args.is_empty() => Some(Ok(introspect_module_subpaths(interp))),
        _ => None,
    }
}

fn introspect_hooks(interp: &Interpreter) -> Value {
    let entries: Vec<Value> = interp.hooks.hooks.iter().map(|h| {
        let mut map: BTreeMap<String, Value> = BTreeMap::new();
        map.insert("name".to_string(), Value::Str(h.name().to_string()));
        map.insert("priority".to_string(), Value::Number(h.priority() as f64));
        Value::Struct(Rc::new(RefCell::new(map)))
    }).collect();
    Value::Array(entries)
}

fn introspect_module_paths(interp: &Interpreter) -> Value {
    let entries: Vec<Value> = interp.list_module_paths().into_iter().map(|(name, path)| {
        let mut map: BTreeMap<String, Value> = BTreeMap::new();
        map.insert("name".to_string(), Value::Str(name));
        map.insert("path".to_string(), Value::Str(path.display().to_string()));
        Value::Struct(Rc::new(RefCell::new(map)))
    }).collect();
    Value::Array(entries)
}

fn introspect_module_subpaths(interp: &Interpreter) -> Value {
    let entries: Vec<Value> = interp.list_module_subpaths().into_iter().map(|(parent, name, path)| {
        let mut map: BTreeMap<String, Value> = BTreeMap::new();
        map.insert("parent".to_string(), Value::Str(parent));
        map.insert("name".to_string(), Value::Str(name));
        map.insert("path".to_string(), Value::Str(path.display().to_string()));
        Value::Struct(Rc::new(RefCell::new(map)))
    }).collect();
    Value::Array(entries)
}
