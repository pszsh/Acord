use crate::interp::ast::Expr;
use crate::interp::value::Value;

/// extracts a non-negative integer from a Value.
pub(crate) fn expect_usize(v: &Value, label: &str) -> Result<usize, String> {
    match v {
        Value::Number(n) if *n >= 0.0 && n.is_finite() && *n == n.trunc() => Ok(*n as usize),
        _ => Err(format!("{} must be a non-negative integer", label)),
    }
}

/// function-name argument extractor for HOF builtins.
pub(crate) fn ident_arg(expr: &Expr, fn_name: &str, slot_label: &str) -> Result<String, String> {
    match expr {
        Expr::Ident(name) => Ok(name.clone()),
        _ => Err(format!(
            "{}() {} argument must be a function name",
            fn_name, slot_label
        )),
    }
}
