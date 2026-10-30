mod binop;
mod call;
mod expr;
mod stmt;

pub use stmt::{index_slot, is_complex_annotation, iteration_items, write_path, write_through, Frame, Step};

use std::rc::Rc;

use crate::interp::ast::Expr;
use crate::interp::builtins;
use crate::interp::hooks::InterpreterHook;
use crate::interp::value::Value;
use crate::interp::Interpreter;

pub(crate) const RETURNED: &str = "\x00return";

impl Interpreter {
    pub(crate) fn eval_call(&mut self, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
        // grow the native stack on demand so deep recursion hits the depth guard, not a segfault.
        crate::interp::stack::grown(|| self.eval_call_inner(name, args, depth))
    }

    pub(crate) fn expand_crate_alias(&self, segments: &[String]) -> Option<Vec<String>> {
        let head = segments.first()?;
        if head == "crate" {
            return None;
        }
        let alias = self.crate_aliases.get(head)?;
        let mut out = alias.clone();
        out.extend_from_slice(&segments[1..]);
        Some(out)
    }

    pub(crate) fn call_path(
        &mut self,
        segments: &[String],
        args: &[Expr],
        depth: u32,
    ) -> Result<Value, String> {
        let mut arg_vals = Vec::with_capacity(args.len());
        for a in args {
            arg_vals.push(self.eval_expr(a, depth)?);
        }
        self.call_path_values(segments, arg_vals, depth)
    }

    pub fn call_path_values(
        &mut self,
        segments: &[String],
        args: Vec<Value>,
        depth: u32,
    ) -> Result<Value, String> {
        let expanded = self.expand_crate_alias(segments);
        let path: &[String] = expanded.as_deref().unwrap_or(segments);
        let seg_refs: Vec<&str> = path.iter().map(|s| s.as_str()).collect();
        let hooks_snapshot: Vec<Rc<dyn InterpreterHook>> = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            if let Some(result) = hook.call_path(self, &seg_refs, &args, depth) {
                return result;
            }
        }
        Err(format!(
            "call-on-path '{}(...)' is not supported",
            seg_refs.join("::")
        ))
    }

    fn eval_call_inner(&mut self, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
        if self.limits.call_depth.is_some_and(|max| depth >= max) {
            return Err(crate::interp::errors::call_depth_exceeded());
        }

        if let Some(handler) = self.custom_builtins.get(name).cloned() {
            let mut arg_vals = Vec::with_capacity(args.len());
            for a in args {
                arg_vals.push(self.eval_expr(a, depth)?);
            }
            return handler(self, &arg_vals);
        }

        if self.fns.contains_key(name) {
            return self.call_user_fn(name, args, depth);
        }
        if self.solved_fns.contains_key(name) {
            return self.call_solved_fn(name, args, depth);
        }

        if self.crate_aliases.contains_key(name) {
            let segments = vec![name.to_string()];
            return self.call_path(&segments, args, depth);
        }

        let hooks_snapshot: Vec<Rc<dyn InterpreterHook>> = self.hooks.hooks.clone();
        for hook in hooks_snapshot.iter().filter(|hook| hook.takes_call(name)) {
            if let Some(result) = hook.try_call(self, name, args, depth) {
                return result;
            }
        }

        let canon = name.to_ascii_lowercase();
        if let Some(r) = builtins::dispatch(self, &canon, args, depth) {
            return r;
        }

        if let Some(bound @ Value::Fn(_)) = self.vars.get(name).cloned() {
            let mut arg_vals = Vec::with_capacity(args.len());
            for a in args {
                arg_vals.push(self.eval_expr(a, depth)?);
            }
            return self.apply_fn(&bound, arg_vals, depth);
        }

        Err(format!("undefined function '{}'", name))
    }
}
