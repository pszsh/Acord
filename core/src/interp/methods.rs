use std::rc::Rc;

use crate::interp::ast::Expr;
use crate::interp::hooks::InterpreterHook;
use crate::interp::value::Value;
use crate::interp::Interpreter;

impl Interpreter {
    /// method-call dispatcher.
    pub(crate) fn eval_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        args: &[Expr],
        depth: u32,
    ) -> Result<Value, String> {
        if method == "spit" && args.is_empty() {
            return self.spit_source(receiver, depth).map(Value::Str);
        }
        let recv_val = self.eval_expr(receiver, depth)?;
        match &recv_val {
            Value::Extern(_) => self.dispatch_extern_method(recv_val, method, args, depth),
            Value::Struct(s) => {
                let type_tag = s.borrow().get("__type").and_then(|v| match v {
                    Value::Str(s) => Some(s.clone()),
                    _ => None,
                });
                if let Some(tag) = type_tag {
                    if let Some(fndef) = self.methods.get(&(tag.clone(), method.to_string())).cloned() {
                        let mut eval_args = vec![recv_val];
                        for a in args {
                            eval_args.push(self.eval_expr(a, depth)?);
                        }
                        return self.call_fndef(&fndef, &eval_args, depth);
                    }
                    return Err(format!("no method '{}' on type '{}'", method, tag));
                }
                self.invoke_free_fn(method, recv_val, args, depth)
            }
            _ => self.invoke_free_fn(method, recv_val, args, depth),
        }
    }

    fn dispatch_extern_method(
        &mut self,
        recv: Value,
        method: &str,
        args: &[Expr],
        depth: u32,
    ) -> Result<Value, String> {
        let h = match &recv {
            Value::Extern(h) => h.clone(),
            _ => unreachable!(),
        };
        let mut arg_vals = Vec::with_capacity(args.len());
        for a in args {
            arg_vals.push(self.eval_expr(a, depth)?);
        }
        let hooks_snapshot: Vec<Rc<dyn InterpreterHook>> = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            if let Some(result) = hook.extern_method_call(self, &h, method, &arg_vals, depth) {
                return result;
            }
        }
        self.invoke_free_fn_with_values(method, recv, arg_vals, depth)
    }

    fn invoke_free_fn(
        &mut self,
        fn_name: &str,
        recv: Value,
        args: &[Expr],
        depth: u32,
    ) -> Result<Value, String> {
        let mut arg_vals = Vec::with_capacity(args.len());
        for a in args {
            arg_vals.push(self.eval_expr(a, depth)?);
        }
        self.invoke_free_fn_with_values(fn_name, recv, arg_vals, depth)
    }

    fn invoke_free_fn_with_values(
        &mut self,
        fn_name: &str,
        recv: Value,
        arg_vals: Vec<Value>,
        depth: u32,
    ) -> Result<Value, String> {
        let placeholder = format!("__method_recv_{}", depth);
        let arg_placeholders: Vec<String> = (0..arg_vals.len())
            .map(|i| format!("__method_arg_{}_{}", depth, i))
            .collect();
        let saved_recv = self.vars.insert(placeholder.clone(), recv);
        let saved_args: Vec<Option<Value>> = arg_placeholders.iter().zip(arg_vals.into_iter())
            .map(|(p, v)| self.vars.insert(p.clone(), v))
            .collect();
        let mut call_args: Vec<Expr> = Vec::with_capacity(arg_placeholders.len() + 1);
        call_args.push(Expr::Ident(placeholder.clone()));
        for p in &arg_placeholders {
            call_args.push(Expr::Ident(p.clone()));
        }
        let result = self.eval_call(fn_name, &call_args, depth);
        match saved_recv {
            Some(v) => { self.vars.insert(placeholder.clone(), v); }
            None => { self.vars.remove(&placeholder); }
        }
        for (p, saved) in arg_placeholders.iter().zip(saved_args.into_iter()) {
            match saved {
                Some(v) => { self.vars.insert(p.clone(), v); }
                None => { self.vars.remove(p); }
            }
        }
        result
    }
}
