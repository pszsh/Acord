use std::cell::RefCell;
use std::rc::Rc;

use crate::interp::ast::Expr;
use crate::interp::builtins::helpers::expect_usize;
use crate::interp::value::Value;
use crate::interp::Interpreter;

use super::buf::RingBuf;

/// ring-buffer builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "ring" => Some(call_ring(interp, args, depth)),
        "peek" => Some(call_peek(interp, args, depth)),
        "iter" => Some(call_iter(interp, args, depth)),
        "history" => Some(call_history(interp, args, depth)),
        _ => None,
    }
}

fn call_ring(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if !interp.ring_enabled() {
        return Err("ring(): enable with `use ring`".into());
    }
    match args.len() {
        1 => {
            let v = interp.eval_expr(&args[0], depth)?;
            match v {
                Value::Number(n) if n >= 0.0 && n.is_finite() && n == n.trunc() => {
                    Ok(Value::Ring(Rc::new(RefCell::new(RingBuf::flat(n as usize)))))
                }
                Value::Array(items) if items.len() == 2 => {
                    let l = expect_usize(&items[0], "ring(): length")?;
                    let w = expect_usize(&items[1], "ring(): width")?;
                    Ok(Value::Ring(Rc::new(RefCell::new(RingBuf::rect(l, w)))))
                }
                _ => Err("ring(): single argument must be a volume integer or [length, width]".into()),
            }
        }
        2 => {
            let head = interp.eval_expr(&args[0], depth)?;
            let vol_val = interp.eval_expr(&args[1], depth)?;
            match (&head, &vol_val) {
                (Value::Bool(false), Value::Number(n)) if *n >= 0.0 && n.is_finite() && *n == n.trunc() => {
                    Ok(Value::Ring(Rc::new(RefCell::new(RingBuf::flat(*n as usize)))))
                }
                _ => Err("ring(): two-argument form is `ring(false, volume)`".into()),
            }
        }
        _ => Err("ring() expects 1 or 2 arguments".into()),
    }
}

fn call_peek(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if !interp.ring_enabled() {
        return Err("peek(): enable with `use ring`".into());
    }
    if args.is_empty() || args.len() > 2 {
        return Err("peek() expects 1 or 2 arguments (ring [, count])".into());
    }
    let ring_val = interp.eval_expr(&args[0], depth)?;
    let ring = match ring_val {
        Value::Ring(r) => r,
        _ => return Err("peek() first argument must be a ring buffer".into()),
    };
    let snapshot: Vec<Value> = ring.borrow().snapshot();
    let limited = if args.len() == 2 {
        let n_val = interp.eval_expr(&args[1], depth)?;
        let n = expect_usize(&n_val, "peek(): count")?;
        let take = n.min(snapshot.len());
        snapshot[snapshot.len() - take..].to_vec()
    } else {
        snapshot
    };
    Ok(Value::Array(limited))
}

fn call_iter(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if !interp.ring_enabled() {
        return Err("iter(): enable with `use ring`".into());
    }
    if args.len() != 3 {
        return Err("iter() expects 3 arguments (array, fn, ring)".into());
    }
    let arr_val = interp.eval_expr(&args[0], depth)?;
    let fn_name = crate::interp::builtins::helpers::ident_arg(&args[1], "iter", "second")?;
    let ring_val = interp.eval_expr(&args[2], depth)?;
    let ring = match ring_val {
        Value::Ring(r) => r,
        _ => return Err("iter(): third argument must be a ring buffer".into()),
    };
    let items = match arr_val {
        Value::Array(a) => a,
        _ => return Err("iter(): first argument must be an array".into()),
    };
    for v in items {
        let result = interp.apply_unary_fn(&fn_name, v, depth)?;
        let pushed: Vec<Value> = match result {
            Value::Array(a) => a,
            Value::Void => Vec::new(),
            other => vec![other],
        };
        ring.borrow_mut().push_run(&pushed)?;
    }
    Ok(Value::Ring(ring))
}

fn call_history(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if !interp.ring_enabled() {
        return Err("history(): enable with `use ring`".into());
    }
    if args.is_empty() || args.len() > 2 {
        return Err("history() expects 1 or 2 arguments (ring [, count])".into());
    }
    let ring_val = interp.eval_expr(&args[0], depth)?;
    let ring = match ring_val {
        Value::Ring(r) => r,
        _ => return Err("history() first argument must be a ring buffer".into()),
    };
    let snapshot = ring.borrow().snapshot();
    let limited = if args.len() == 2 {
        let n_val = interp.eval_expr(&args[1], depth)?;
        let n = expect_usize(&n_val, "history(): count")?;
        let take = n.min(snapshot.len());
        snapshot[snapshot.len() - take..].to_vec()
    } else {
        snapshot
    };
    Ok(Value::Array(limited))
}
