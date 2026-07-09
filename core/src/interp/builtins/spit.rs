use crate::interp::ast::Expr;
use crate::interp::value::Value;
use crate::interp::Interpreter;

pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    if name != "spit" {
        return None;
    }
    Some(call_spit(interp, args, depth))
}

fn call_spit(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 {
        return Err("spit() expects 1 argument".into());
    }
    let src = interp.spit_source(&args[0], depth)?;
    Ok(Value::Str(src))
}
