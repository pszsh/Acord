use crate::interp::ast::Expr;
use crate::interp::value::Value;
use crate::interp::Interpreter;

thread_local! {
    static RNG_STATE: std::cell::Cell<u64> = std::cell::Cell::new(seed_from_time());
}

fn seed_from_time() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64).unwrap_or(0x9E3779B97F4A7C15);
    nanos.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xDEADBEEFCAFEBABE
}

/// xorshift64* — pulls the next u64 from the thread-local PRNG.
fn rng_next_u64() -> u64 {
    RNG_STATE.with(|s| {
        let mut x = s.get();
        if x == 0 { x = 0x9E3779B97F4A7C15; }
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        s.set(x);
        x.wrapping_mul(0x2545F4914F6CDD1D)
    })
}

/// uniform f64 in [0, 1).
fn rng_next_unit() -> f64 {
    (rng_next_u64() >> 11) as f64 / (1u64 << 53) as f64
}

/// seeds the thread-local PRNG to a deterministic value.
pub fn seed_rng(seed: u64) {
    RNG_STATE.with(|s| s.set(if seed == 0 { 0x9E3779B97F4A7C15 } else { seed }));
}

/// PRNG builtins.
pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "rand" => Some(call_rand(interp, args, depth)),
        "seed" => Some(call_seed(interp, args, depth)),
        _ => None,
    }
}

fn call_rand(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    match args.len() {
        0 => Ok(Value::Number(rng_next_unit())),
        1 => {
            let v = interp.eval_expr(&args[0], depth)?;
            match v {
                Value::Number(n) => {
                    if n <= 0.0 { return Err("rand(n) expects n > 0".into()); }
                    Ok(Value::Number((rng_next_unit() * n).floor()))
                }
                Value::Array(a) => {
                    if a.is_empty() { return Err("rand(array) on empty array".into()); }
                    let idx = (rng_next_unit() * a.len() as f64) as usize;
                    Ok(a[idx.min(a.len() - 1)].clone())
                }
                _ => Err("rand(x) expects a number or array".into()),
            }
        }
        2 => {
            let lo = match interp.eval_expr(&args[0], depth)? {
                Value::Number(n) => n,
                _ => return Err("rand(lo, hi) expects numbers".into()),
            };
            let hi = match interp.eval_expr(&args[1], depth)? {
                Value::Number(n) => n,
                _ => return Err("rand(lo, hi) expects numbers".into()),
            };
            if hi <= lo { return Err("rand(lo, hi) requires hi > lo".into()); }
            Ok(Value::Number(lo + rng_next_unit() * (hi - lo)))
        }
        _ => Err("rand() takes 0, 1, or 2 arguments".into()),
    }
}

fn call_seed(interp: &mut Interpreter, args: &[Expr], depth: u32) -> Result<Value, String> {
    if args.len() != 1 {
        return Err("seed() expects 1 argument".into());
    }
    let v = interp.eval_expr(&args[0], depth)?;
    match v {
        Value::Number(n) => {
            seed_rng(n.to_bits());
            Ok(Value::Void)
        }
        _ => Err("seed() expects a number".into()),
    }
}
