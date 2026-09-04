use crate::interp::ast::Expr;
use crate::interp::value::{type_name, Value};
use crate::interp::Interpreter;

/// extracts a non-negative integer from a Value.
pub(crate) fn expect_usize(v: &Value, label: &str) -> Result<usize, String> {
    match v {
        Value::Number(n) if *n >= 0.0 && n.is_finite() && *n == n.trunc() => Ok(*n as usize),
        _ => Err(format!("{} must be a non-negative integer", label)),
    }
}

pub(crate) fn fn_arg(
    interp: &mut Interpreter,
    expr: &Expr,
    fn_name: &str,
    slot_label: &str,
    depth: u32,
) -> Result<Value, String> {
    let v = interp.eval_expr(expr, depth)?;
    match v {
        Value::Fn(_) => Ok(v),
        other => Err(format!(
            "{}() {} argument must be a function: a closure like `|x| x * 2`, or the name of a fn (got {})",
            fn_name,
            slot_label,
            type_name(&other)
        )),
    }
}
