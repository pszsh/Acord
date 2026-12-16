pub(crate) mod agg;
pub(crate) mod bits;
pub(crate) mod checks;
pub(crate) mod files;
pub(crate) mod collection;
pub(crate) mod helpers;
pub(crate) mod hof;
pub(crate) mod introspect;
pub(crate) mod iter;
pub(crate) mod math;
pub(crate) mod random;
pub(crate) mod sort;
pub(crate) mod spit;
pub(crate) mod text;
pub(crate) mod tower;

pub use random::seed_rng;
pub use sort::sorted_by_keys;

pub fn builtin_on_values(name: &str, mut args: Vec<crate::interp::Value>) -> Option<Result<crate::interp::Value, String>> {
    let [arg] = args.as_mut_slice() else { return None };
    let arg = std::mem::replace(arg, crate::interp::Value::Void);
    match name {
        "sort" => Some(sort::sorted(arg)),
        "distinct" | "unique" => Some(iter::distinct_of(name, arg)),
        _ => None,
    }
}

use crate::interp::ast::Expr;
use crate::interp::ring::builtins as ring_builtins;
use crate::interp::value::Value;
use crate::interp::Interpreter;

pub const NAMES: &[&str] = &[
    "abs", "acos", "after", "all", "any", "asin", "assert", "assert_eq", "atan", "atan2", "avg", "between", "big", "cbrt",
    "ceil", "chunk", "complex", "contains", "copysign", "cos", "count", "delta", "distinct", "drop", "each", "extensions", "filter",
    "find", "flat_map", "flatten", "floor", "fmod", "fold", "format", "hypot", "inspect", "iter", "len",
    "lines", "ln", "log", "map", "max", "min", "module_paths", "module_subpaths", "occurrences", "panic", "pow",
    "println", "push", "rand", "range", "rational", "read", "read_to_string", "real", "reduce", "round", "scan", "seed",
    "sin", "skip", "skip_while", "sort", "sort_by", "split", "sqrt", "std_devp", "std_devs", "sum", "take", "take_while",
    "tan", "tap", "unique", "window", "zip",
];

pub fn is_builtin(name: &str) -> bool {
    NAMES.contains(&name.to_ascii_lowercase().as_str())
}

pub fn builtin_claims(name: &str) -> bool {
    is_builtin(name) || matches!(name.to_ascii_lowercase().as_str(), "spit" | "ring" | "peek" | "history")
}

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
    if let Some(r) = checks::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = text::try_call(interp, name, args, depth) { return Some(r); }
    if let Some(r) = files::try_call(interp, name, args, depth) { return Some(r); }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::ast::Expr;

    #[test]
    fn every_listed_name_is_claimed_by_dispatch() {
        let mut unclaimed: Vec<&str> = Vec::new();
        for name in NAMES {
            let claimed = (0..=3).any(|n| {
                let args: Vec<Expr> = (0..n).map(|_| Expr::Num(1.0)).collect();
                let mut i = Interpreter::new();
                dispatch(&mut i, name, &args, 0).is_some()
            });
            if !claimed {
                unclaimed.push(name);
            }
        }
        assert!(unclaimed.is_empty(), "listed but not dispatched: {unclaimed:?}");
    }

    #[test]
    fn is_builtin_ignores_case_like_dispatch_does() {
        assert!(is_builtin("sin"));
        assert!(is_builtin("SIN"));
        assert!(!is_builtin("definitely_not_a_builtin"));
    }

    fn dispatched(name: &str) -> bool {
        (0..=3).any(|n| {
            let args: Vec<Expr> = (0..n).map(|_| Expr::Num(1.0)).collect();
            dispatch(&mut Interpreter::new(), name, &args, 0).is_some()
        })
    }

    #[test]
    fn the_builtins_claim_the_names_dispatch_answers_outside_the_list() {
        let names = ["spit", "ring", "peek", "history", "g"];
        let found: Vec<(bool, bool)> = names.iter().map(|name| (dispatched(name), builtin_claims(name))).collect();
        assert_eq!(found, vec![(true, true), (true, true), (true, true), (true, true), (false, false)]);
    }
}
