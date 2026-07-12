pub(crate) mod agg;
pub(crate) mod collection;
pub(crate) mod helpers;
pub(crate) mod hof;
pub(crate) mod introspect;
pub(crate) mod iter;
pub(crate) mod math;
pub(crate) mod random;
pub(crate) mod sort;
pub(crate) mod spit;
pub(crate) mod tower;

pub use random::seed_rng;

use crate::interp::ast::Expr;
use crate::interp::ring::builtins as ring_builtins;
use crate::interp::value::Value;
use crate::interp::Interpreter;

/// central builtin dispatch.
pub(crate) fn dispatch(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    if let Some(r) = spit::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = tower::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = math::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = random::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = agg::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = collection::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = hof::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = iter::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = sort::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = ring_builtins::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = introspect::try_call(interp, name, args, depth) { return Some(r); }
    None
}
