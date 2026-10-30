use std::path::PathBuf;

use crate::interp::ast::Expr;
use crate::interp::value::Value;
use crate::interp::Interpreter;

pub(crate) fn try_call(interp: &mut Interpreter, name: &str, args: &[Expr], depth: u32) -> Option<Result<Value, String>> {
    match name {
        "read_to_string" => Some(call_read(interp, name, args, depth, |bytes| {
            String::from_utf8(bytes).map(Value::Str).map_err(|e| e.to_string())
        })),
        "read" => Some(call_read(interp, name, args, depth, |bytes| {
            Ok(Value::Array(bytes.into_iter().map(|b| Value::Number(f64::from(b))).collect()))
        })),
        _ => None,
    }
}

fn call_read(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
    kept: impl FnOnce(Vec<u8>) -> Result<Value, String>,
) -> Result<Value, String> {
    let [path] = args else { return Err(format!("{name}() takes one path")) };
    let Value::Str(path) = interp.eval_expr(path, depth)? else { return Err(format!("{name}() takes a path as text")) };
    let found = interp.beside(&path);
    let bytes = std::fs::read(&found).map_err(|e| format!("{}: {e}", found.display()))?;
    kept(bytes).map_err(|e| format!("{}: {e}", found.display()))
}

impl Interpreter {
    fn beside(&self, path: &str) -> PathBuf {
        match &self.document_dir {
            Some(dir) => dir.join(path),
            None => PathBuf::from(path),
        }
    }
}
