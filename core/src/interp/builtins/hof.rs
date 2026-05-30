use crate::interp::ast::Expr;
use crate::interp::value::Value;
use crate::interp::Interpreter;

use super::helpers::ident_arg;

/// higher-order builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "map" => Some(call_map(interp, args, depth)),
        "each" => Some(call_each(interp, args, depth)),
        "fold" => Some(call_fold(interp, args, depth)),
        "reduce" => Some(call_reduce(interp, args, depth)),
        "filter" => Some(call_filter(interp, args, depth)),
        "find" => Some(call_find(interp, args, depth)),
        "all" => Some(call_all(interp, args, depth)),
        "any" => Some(call_any(interp, args, depth)),
        "take_while" => Some(call_take_while(interp, args, depth)),
        "skip_while" => Some(call_skip_while(interp, args, depth)),
        "inspect" | "tap" => Some(call_inspect(interp, name, args, depth)),
        "flat_map" => Some(call_flat_map(interp, args, depth)),
        "scan" => Some(call_scan(interp, args, depth)),
        _ => None,
    }
}

fn unpack_array(v: Value, label: &str) -> Result<Vec<Value>, String> {
    match v {
        Value::Array(a) => Ok(a),
        _ => Err(format!("{} first argument must be an array", label)),
    }
}

fn call_map(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("map() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "map", "second")?;
    let items = unpack_array(arr_val, "map()")?;
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        out.push(interp.apply_unary_fn(&fn_name, v, depth)?);
    }
    Ok(Value::Array(out))
}

fn call_each(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("each() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "each", "second")?;
    let items = unpack_array(arr_val, "each()")?;
    for v in items {
        interp.apply_unary_fn(&fn_name, v, depth)?;
    }
    Ok(Value::Void)
}

fn call_fold(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 3 { return Err("fold() expects 3 arguments (array, seed, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let seed = interp.eval_expr(&args[1], depth)?;
    let fn_name = ident_arg(&args[2], "fold", "third")?;
    let items = unpack_array(arr_val, "fold()")?;
    let mut acc = seed;
    for v in items {
        acc = interp.apply_binary_fn(&fn_name, acc, v, depth)?;
    }
    Ok(acc)
}

fn call_reduce(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("reduce() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "reduce", "second")?;
    let items = unpack_array(arr_val, "reduce()")?;
    let mut iter = items.into_iter();
    let mut acc = iter.next().ok_or_else(||
        "reduce() on empty array; use fold() with a seed".to_string()
    )?;
    for v in iter {
        acc = interp.apply_binary_fn(&fn_name, acc, v, depth)?;
    }
    Ok(acc)
}

fn call_filter(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("filter() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "filter", "second")?;
    let items = unpack_array(arr_val, "filter()")?;
    let mut out = Vec::new();
    for v in items {
        let keep = interp.apply_unary_fn(&fn_name, v.clone(), depth)?.truthy();
        if keep { out.push(v); }
    }
    Ok(Value::Array(out))
}

fn call_find(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("find() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "find", "second")?;
    let items = unpack_array(arr_val, "find()")?;
    for v in items {
        let hit = interp.apply_unary_fn(&fn_name, v.clone(), depth)?.truthy();
        if hit { return Ok(v); }
    }
    Ok(Value::Void)
}

fn call_all(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("all() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "all", "second")?;
    let items = unpack_array(arr_val, "all()")?;
    for v in items {
        if !interp.apply_unary_fn(&fn_name, v, depth)?.truthy() {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}

fn call_any(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("any() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "any", "second")?;
    let items = unpack_array(arr_val, "any()")?;
    for v in items {
        if interp.apply_unary_fn(&fn_name, v, depth)?.truthy() {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}

fn call_take_while(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("take_while() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "take_while", "second")?;
    let items = unpack_array(arr_val, "take_while()")?;
    let mut out = Vec::new();
    for v in items {
        let keep = interp.apply_unary_fn(&fn_name, v.clone(), depth)?.truthy();
        if !keep { break; }
        out.push(v);
    }
    Ok(Value::Array(out))
}

fn call_skip_while(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("skip_while() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "skip_while", "second")?;
    let items = unpack_array(arr_val, "skip_while()")?;
    let mut out = Vec::new();
    let mut dropping = true;
    for v in items {
        if dropping {
            let drop = interp.apply_unary_fn(&fn_name, v.clone(), depth)?.truthy();
            if drop { continue; }
            dropping = false;
        }
        out.push(v);
    }
    Ok(Value::Array(out))
}

fn call_inspect(interp: &mut Interpreter, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err(format!("{}() expects 2 arguments (array, fn)", name)); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], name, "second")?;
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err(format!("{}() first argument must be an array", name)),
    };
    for v in &items {
        interp.apply_unary_fn(&fn_name, v.clone(), depth)?;
    }
    Ok(Value::Array(items))
}

fn call_flat_map(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 2 { return Err("flat_map() expects 2 arguments (array, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = ident_arg(&args[1], "flat_map", "second")?;
    let items = unpack_array(arr_val, "flat_map()")?;
    let mut out = Vec::new();
    for v in items {
        let r = interp.apply_unary_fn(&fn_name, v, depth)?;
        match r {
            Value::Array(inner) => out.extend(inner),
            Value::Void => {},
            other => out.push(other),
        }
    }
    Ok(Value::Array(out))
}

fn call_scan(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 3 { return Err("scan() expects 3 arguments (array, seed, fn)".into()); }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let seed = interp.eval_expr(&args[1], depth)?;
    let fn_name = ident_arg(&args[2], "scan", "third")?;
    let items = unpack_array(arr_val, "scan()")?;
    let mut acc = seed;
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        acc = interp.apply_binary_fn(&fn_name, acc, v, depth)?;
        out.push(acc.clone());
    }
    Ok(Value::Array(out))
}
