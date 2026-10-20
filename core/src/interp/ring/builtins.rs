use std::cell::RefCell;
use std::rc::Rc;

use crate::interp::ast::Expr;
use crate::interp::builtins::helpers::expect_usize;
use crate::interp::value::Value;
use crate::interp::Interpreter;

use super::buf::RingBuf;

const RING_SHAPE: &str =
    "ring() takes one argument: a volume like `ring(8)`, or `[length, width]` like `ring([3, 4])`";

pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "ring" => Some(call_ring(interp, args, depth)),
        "peek" => Some(call_peek(interp, args, depth)),
        "history" => Some(call_history(interp, args, depth)),
        _ => None,
    }
}

fn call_ring(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if !interp.on(crate::interp::enables::RING) {
        return Err("ring(): enable with `enable ring`".into());
    }
    if args.len() != 1 {
        return Err(format!("{}, got {} arguments", RING_SHAPE, args.len()));
    }
    let v = interp.eval_expr(&args[0], depth)?;
    match v {
        Value::Number(n) if n >= 0.0 && n.is_finite() && n == n.trunc() => {
            interp.check_ring(n as u64)?;
            Ok(Value::Ring(Rc::new(RefCell::new(RingBuf::flat(n as usize)?))))
        }
        Value::Array(items) if items.len() == 2 => {
            let l = expect_usize(&items[0], "ring(): length")?;
            let w = expect_usize(&items[1], "ring(): width")?;
            interp.check_ring((l as u64).saturating_mul(w as u64))?;
            Ok(Value::Ring(Rc::new(RefCell::new(RingBuf::rect(l, w)?))))
        }
        other => Err(format!("{}, got {}", RING_SHAPE, crate::interp::value::type_name(&other))),
    }
}

fn call_peek(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if !interp.on(crate::interp::enables::RING) {
        return Err("peek(): enable with `enable ring`".into());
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

fn call_history(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if !interp.on(crate::interp::enables::RING) {
        return Err("history(): enable with `enable ring`".into());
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
