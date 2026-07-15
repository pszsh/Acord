use std::collections::HashMap;

use acord_core::interp::{Expr, Op, Stmt};
use cranelift_codegen::ir::condcodes::FloatCC;
use cranelift_codegen::ir::immediates::Ieee64;
use cranelift_codegen::ir::{
    types, AbiParam, Block, FuncRef, InstBuilder, Signature, StackSlotData, StackSlotKind,
    UserFuncName, Value,
};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Linkage, Module};

pub const F64: types::Type = types::F64;

pub const LIBM: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "cbrt", "log", "log10", "round", "atan2", "hypot",
    "pow",
];
const TWO_ARG_LIBM: &[&str] = &["atan2", "hypot", "pow"];

pub fn cordial_signature(module: &JITModule, nparams: usize) -> Signature {
    let mut sig = module.make_signature();
    for _ in 0..nparams {
        sig.params.push(AbiParam::new(F64));
    }
    sig.returns.push(AbiParam::new(F64));
    sig
}

pub fn declare_libm(module: &mut JITModule) -> Result<HashMap<&'static str, FuncId>, String> {
    let mut out = HashMap::new();
    for &name in LIBM {
        let mut sig = module.make_signature();
        sig.params.push(AbiParam::new(F64));
        if TWO_ARG_LIBM.contains(&name) {
            sig.params.push(AbiParam::new(F64));
        }
        sig.returns.push(AbiParam::new(F64));
        let id = module
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| format!("declare libm {name}: {e}"))?;
        out.insert(name, id);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub fn lower_function(
    module: &mut JITModule,
    libm: &HashMap<&'static str, FuncId>,
    fn_ids: &HashMap<String, FuncId>,
    crate_ids: &HashMap<String, FuncId>,
    id: FuncId,
    params: &[String],
    body: &[Stmt],
) -> Result<(), String> {
    let sig = cordial_signature(module, params.len());
    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    ctx.func.name = UserFuncName::user(0, id.as_u32());

    match lower_body(module, libm, fn_ids, crate_ids, &mut ctx, params, body) {
        Ok(()) => {
            module.define_function(id, &mut ctx).map_err(|e| e.to_string())?;
            module.clear_context(&mut ctx);
            Ok(())
        }
        Err(e) => {
            emit_stub(module, id, params.len());
            Err(e)
        }
    }
}

fn emit_stub(module: &mut JITModule, id: FuncId, nparams: usize) {
    let sig = cordial_signature(module, nparams);
    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    ctx.func.name = UserFuncName::user(0, id.as_u32());
    {
        let mut fbctx = FunctionBuilderContext::new();
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let zero = fb.ins().f64const(Ieee64::with_float(0.0));
        fb.ins().return_(&[zero]);
        fb.finalize();
    }
    let _ = module.define_function(id, &mut ctx);
    module.clear_context(&mut ctx);
}

#[allow(clippy::too_many_arguments)]
fn lower_body(
    module: &mut JITModule,
    libm: &HashMap<&'static str, FuncId>,
    fn_ids: &HashMap<String, FuncId>,
    crate_ids: &HashMap<String, FuncId>,
    ctx: &mut Context,
    params: &[String],
    body: &[Stmt],
) -> Result<(), String> {
    let ptr_type = module.target_config().pointer_type();
    let mut fbctx = FunctionBuilderContext::new();
    let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
    let entry = fb.create_block();
    fb.append_block_params_for_function_params(entry);
    fb.switch_to_block(entry);
    fb.seal_block(entry);

    let mut user_refs: HashMap<String, FuncRef> = HashMap::new();
    for (uname, &uid) in fn_ids {
        user_refs.insert(uname.clone(), module.declare_func_in_func(uid, fb.func));
    }
    let mut libm_refs: HashMap<&'static str, FuncRef> = HashMap::new();
    for (&sym, &bid) in libm {
        libm_refs.insert(sym, module.declare_func_in_func(bid, fb.func));
    }
    let mut crate_refs: HashMap<String, FuncRef> = HashMap::new();
    for (cname, &cid) in crate_ids {
        crate_refs.insert(cname.clone(), module.declare_func_in_func(cid, fb.func));
    }

    let exit = fb.create_block();
    let retval = fb.declare_var(F64);
    let mut lower = Lower {
        fb,
        vars: HashMap::new(),
        user_refs,
        libm_refs,
        crate_refs,
        ptr_type,
        exit,
        retval,
        terminated: false,
    };
    lower.fb.switch_to_block(entry);
    lower.run(entry, params, body)?;
    lower.fb.finalize();
    Ok(())
}

struct Lower<'a> {
    fb: FunctionBuilder<'a>,
    vars: HashMap<String, Variable>,
    user_refs: HashMap<String, FuncRef>,
    libm_refs: HashMap<&'static str, FuncRef>,
    crate_refs: HashMap<String, FuncRef>,
    ptr_type: types::Type,
    exit: Block,
    retval: Variable,
    terminated: bool,
}

fn float_cc(op: &Op) -> Option<FloatCC> {
    Some(match op {
        Op::Lt => FloatCC::LessThan,
        Op::Gt => FloatCC::GreaterThan,
        Op::Lte => FloatCC::LessThanOrEqual,
        Op::Gte => FloatCC::GreaterThanOrEqual,
        Op::Eq => FloatCC::Equal,
        Op::Neq => FloatCC::NotEqual,
        _ => return None,
    })
}

fn is_native_builtin(name: &str) -> bool {
    matches!(name, "sqrt" | "abs" | "floor" | "ceil" | "copysign" | "fmod")
}

fn is_libm_builtin(name: &str) -> bool {
    matches!(
        name,
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "cbrt" | "ln" | "atan2" | "hypot"
            | "pow" | "log" | "round"
    )
}

pub fn is_numeric_builtin(name: &str) -> bool {
    is_native_builtin(name)
        || is_libm_builtin(name)
        || matches!(name, "min" | "max" | "sum" | "avg" | "count" | "len")
}

impl<'a> Lower<'a> {
    fn var_for(&mut self, name: &str) -> Variable {
        if let Some(v) = self.vars.get(name) {
            return *v;
        }
        let v = self.fb.declare_var(F64);
        self.vars.insert(name.to_string(), v);
        v
    }

    fn f64c(&mut self, n: f64) -> Value {
        self.fb.ins().f64const(Ieee64::with_float(n))
    }

    fn run(&mut self, entry: Block, params: &[String], body: &[Stmt]) -> Result<(), String> {
        let args: Vec<Value> = self.fb.block_params(entry).to_vec();
        for (i, p) in params.iter().enumerate() {
            let v = self.fb.declare_var(F64);
            self.fb.def_var(v, args[i]);
            self.vars.insert(p.clone(), v);
        }
        let zero = self.f64c(0.0);
        self.fb.def_var(self.retval, zero);

        if let Some((last, init)) = body.split_last() {
            self.lower_seq(init)?;
            if !self.terminated {
                match last {
                    Stmt::ExprStmt(e) => {
                        let v = self.lower_expr(e)?;
                        self.fb.def_var(self.retval, v);
                    }
                    _ => self.lower_stmt(last)?,
                }
            }
        }
        if !self.terminated {
            self.fb.ins().jump(self.exit, &[]);
        }
        self.fb.switch_to_block(self.exit);
        self.fb.seal_block(self.exit);
        let rv = self.fb.use_var(self.retval);
        self.fb.ins().return_(&[rv]);
        Ok(())
    }

    fn lower_seq(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        for s in stmts {
            if self.terminated {
                break;
            }
            self.lower_stmt(s)?;
        }
        Ok(())
    }

    fn lower_stmt(&mut self, s: &Stmt) -> Result<(), String> {
        match s {
            Stmt::Let(name, ann, e) => {
                if ann.is_some() {
                    return Err("typed let is not lowered to f64".into());
                }
                let val = self.lower_expr(e)?;
                let v = self.var_for(name);
                self.fb.def_var(v, val);
            }
            Stmt::Assign(name, e) => {
                let val = self.lower_expr(e)?;
                let v = self.var_for(name);
                self.fb.def_var(v, val);
            }
            Stmt::Return(e) => {
                let val = self.lower_expr(e)?;
                self.fb.def_var(self.retval, val);
                self.fb.ins().jump(self.exit, &[]);
                self.terminated = true;
            }
            Stmt::ExprStmt(e) => {
                let _ = self.lower_expr(e)?;
            }
            Stmt::IfElse(c, then, els) => self.lower_if(c, then, els)?,
            Stmt::While(c, body) => self.lower_while(c, body)?,
            Stmt::ForLoop(var, iter, body) => self.lower_for(var, iter, body)?,
            other => return Err(format!("unsupported statement in f64 lowering: {other:?}")),
        }
        Ok(())
    }

    fn lower_if(&mut self, cond: &Expr, then: &[Stmt], els: &Option<Vec<Stmt>>) -> Result<(), String> {
        let c = self.lower_cond(cond)?;
        let then_b = self.fb.create_block();
        let else_b = self.fb.create_block();
        let merge_b = self.fb.create_block();
        self.fb.ins().brif(c, then_b, &[], else_b, &[]);

        self.fb.switch_to_block(then_b);
        self.fb.seal_block(then_b);
        self.terminated = false;
        self.lower_seq(then)?;
        if !self.terminated {
            self.fb.ins().jump(merge_b, &[]);
        }
        let then_term = self.terminated;

        self.fb.switch_to_block(else_b);
        self.fb.seal_block(else_b);
        self.terminated = false;
        if let Some(e) = els {
            self.lower_seq(e)?;
        }
        if !self.terminated {
            self.fb.ins().jump(merge_b, &[]);
        }
        let else_term = self.terminated;

        self.fb.switch_to_block(merge_b);
        self.fb.seal_block(merge_b);
        if then_term && else_term {
            self.fb.ins().jump(self.exit, &[]);
            self.terminated = true;
        } else {
            self.terminated = false;
        }
        Ok(())
    }

    fn lower_while(&mut self, cond: &Expr, body: &[Stmt]) -> Result<(), String> {
        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let c = self.lower_cond(cond)?;
        self.fb.ins().brif(c, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        self.terminated = false;
        self.lower_seq(body)?;
        if !self.terminated {
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    fn lower_for(&mut self, var: &str, iter: &Expr, body: &[Stmt]) -> Result<(), String> {
        let (lo, hi) = match iter {
            Expr::Range(a, b) => (self.lower_expr(a)?, self.lower_expr(b)?),
            Expr::Call(name, args) if name == "range" && args.len() == 2 => {
                (self.lower_expr(&args[0])?, self.lower_expr(&args[1])?)
            }
            _ => return Err("for-loop iterable is not a numeric range".into()),
        };
        let iv = self.var_for(var);
        self.fb.def_var(iv, lo);

        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let cur = self.fb.use_var(iv);
        let c = self.fb.ins().fcmp(FloatCC::LessThan, cur, hi);
        self.fb.ins().brif(c, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        self.terminated = false;
        self.lower_seq(body)?;
        if !self.terminated {
            let cur = self.fb.use_var(iv);
            let one = self.f64c(1.0);
            let next = self.fb.ins().fadd(cur, one);
            self.fb.def_var(iv, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    fn lower_cond(&mut self, e: &Expr) -> Result<Value, String> {
        if let Expr::BinOp(op, a, b) = e {
            if let Some(cc) = float_cc(op) {
                let la = self.lower_expr(a)?;
                let lb = self.lower_expr(b)?;
                return Ok(self.fb.ins().fcmp(cc, la, lb));
            }
        }
        let v = self.lower_expr(e)?;
        let zero = self.f64c(0.0);
        Ok(self.fb.ins().fcmp(FloatCC::NotEqual, v, zero))
    }

    fn truth(&mut self, v: Value) -> Value {
        let zero = self.f64c(0.0);
        self.fb.ins().fcmp(FloatCC::NotEqual, v, zero)
    }

    fn from_cond(&mut self, c: Value) -> Value {
        let one = self.f64c(1.0);
        let zero = self.f64c(0.0);
        self.fb.ins().select(c, one, zero)
    }

    fn lower_expr(&mut self, e: &Expr) -> Result<Value, String> {
        match e {
            Expr::Num(n) => Ok(self.f64c(*n)),
            Expr::Ident(name) => {
                let v = *self.vars.get(name).ok_or_else(|| format!("unknown var {name}"))?;
                Ok(self.fb.use_var(v))
            }
            Expr::UnaryOp(Op::Neg, a) => {
                let v = self.lower_expr(a)?;
                Ok(self.fb.ins().fneg(v))
            }
            Expr::UnaryOp(Op::Not, a) => {
                let v = self.lower_expr(a)?;
                let zero = self.f64c(0.0);
                let is_zero = self.fb.ins().fcmp(FloatCC::Equal, v, zero);
                Ok(self.from_cond(is_zero))
            }
            Expr::BinOp(op, a, b) => self.lower_binop(*op, a, b),
            Expr::Call(name, args) => self.lower_call(name, args),
            Expr::Path { segments, args: Some(args) }
                if segments.first().map(|s| s.as_str()) == Some("crate") =>
            {
                let mangled = super::crate_shim::mangle(&segments[1..]);
                let fref = *self
                    .crate_refs
                    .get(&mangled)
                    .ok_or_else(|| format!("crate call {mangled} not declared"))?;
                let arg_vals: Vec<Value> =
                    args.iter().map(|a| self.lower_expr(a)).collect::<Result<_, _>>()?;
                Ok(self.call_crate_shim(fref, &arg_vals))
            }
            other => Err(format!("unsupported expression in f64 lowering: {other:?}")),
        }
    }

    fn call_crate_shim(&mut self, fref: FuncRef, arg_vals: &[Value]) -> Value {
        use super::crate_shim::{ABI_ALIGN_SHIFT, ABI_OFF_NUM, ABI_OFF_TAG, ABI_SIZE};
        let arity = arg_vals.len();
        let arg_bytes = arity.max(1) as u32 * ABI_SIZE;
        let argslot = self.fb.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            arg_bytes,
            ABI_ALIGN_SHIFT,
        ));
        let outslot = self.fb.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            ABI_SIZE,
            ABI_ALIGN_SHIFT,
        ));
        for (i, &v) in arg_vals.iter().enumerate() {
            let base = i as i32 * ABI_SIZE as i32;
            let tag = self.fb.ins().iconst(types::I8, 1);
            self.fb.ins().stack_store(tag, argslot, base + ABI_OFF_TAG);
            self.fb.ins().stack_store(v, argslot, base + ABI_OFF_NUM);
        }
        let out_addr = self.fb.ins().stack_addr(self.ptr_type, outslot, 0);
        let args_addr = self.fb.ins().stack_addr(self.ptr_type, argslot, 0);
        let n = self.fb.ins().iconst(self.ptr_type, arity as i64);
        self.fb.ins().call(fref, &[out_addr, args_addr, n]);
        self.fb.ins().stack_load(F64, outslot, ABI_OFF_NUM)
    }

    fn lower_binop(&mut self, op: Op, a: &Expr, b: &Expr) -> Result<Value, String> {
        if matches!(op, Op::And | Op::Or) {
            let la = self.lower_expr(a)?;
            let ta = self.truth(la);
            let lb = self.lower_expr(b)?;
            let tb = self.truth(lb);
            let combined = match op {
                Op::And => self.fb.ins().band(ta, tb),
                _ => self.fb.ins().bor(ta, tb),
            };
            return Ok(self.from_cond(combined));
        }
        let la = self.lower_expr(a)?;
        let lb = self.lower_expr(b)?;
        Ok(match op {
            Op::Add => self.fb.ins().fadd(la, lb),
            Op::Sub => self.fb.ins().fsub(la, lb),
            Op::Mul => self.fb.ins().fmul(la, lb),
            Op::Div => self.fb.ins().fdiv(la, lb),
            Op::Mod => self.trunc_rem(la, lb),
            Op::Pow => {
                let pow = *self.libm_refs.get("pow").ok_or("pow unavailable")?;
                let call = self.fb.ins().call(pow, &[la, lb]);
                self.fb.inst_results(call)[0]
            }
            _ if float_cc(&op).is_some() => {
                let c = self.fb.ins().fcmp(float_cc(&op).unwrap(), la, lb);
                self.from_cond(c)
            }
            other => return Err(format!("unsupported binop {other:?}")),
        })
    }

    fn trunc_rem(&mut self, a: Value, b: Value) -> Value {
        let q = self.fb.ins().fdiv(a, b);
        let qt = self.fb.ins().trunc(q);
        let prod = self.fb.ins().fmul(qt, b);
        self.fb.ins().fsub(a, prod)
    }

    fn lower_call(&mut self, name: &str, args: &[Expr]) -> Result<Value, String> {
        if let Some(&fref) = self.user_refs.get(name) {
            let arg_vals = self.lower_args(args)?;
            let call = self.fb.ins().call(fref, &arg_vals);
            return Ok(self.fb.inst_results(call)[0]);
        }
        if is_native_builtin(name) {
            return self.lower_native_builtin(name, args);
        }
        if is_libm_builtin(name) {
            return self.lower_libm_builtin(name, args);
        }
        Err(format!("call to '{name}' is not lowerable"))
    }

    fn lower_args(&mut self, args: &[Expr]) -> Result<Vec<Value>, String> {
        args.iter().map(|a| self.lower_expr(a)).collect()
    }

    fn lower_native_builtin(&mut self, name: &str, args: &[Expr]) -> Result<Value, String> {
        match name {
            "sqrt" | "abs" | "floor" | "ceil" => {
                if args.len() != 1 {
                    return Err(format!("{name}() with {} args declines", args.len()));
                }
                let v = self.lower_expr(&args[0])?;
                Ok(match name {
                    "sqrt" => self.fb.ins().sqrt(v),
                    "abs" => self.fb.ins().fabs(v),
                    "floor" => self.fb.ins().floor(v),
                    "ceil" => self.fb.ins().ceil(v),
                    _ => unreachable!(),
                })
            }
            "copysign" => {
                let a = self.lower_expr(&args[0])?;
                let b = match args.len() {
                    1 => self.f64c(1.0),
                    2 => self.lower_expr(&args[1])?,
                    n => return Err(format!("copysign() with {n} args declines")),
                };
                Ok(self.fb.ins().fcopysign(a, b))
            }
            "fmod" => {
                let a = self.lower_expr(&args[0])?;
                let b = match args.len() {
                    1 => self.f64c(1.0),
                    2 => self.lower_expr(&args[1])?,
                    n => return Err(format!("fmod() with {n} args declines")),
                };
                Ok(self.trunc_rem(a, b))
            }
            _ => Err(format!("native builtin {name} unhandled")),
        }
    }

    fn lower_libm_builtin(&mut self, name: &str, args: &[Expr]) -> Result<Value, String> {
        match name {
            "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "cbrt" => {
                if args.len() != 1 {
                    return Err(format!("{name}() expects 1 arg"));
                }
                let v = self.lower_expr(&args[0])?;
                self.call_libm(name, &[v])
            }
            "ln" => {
                if args.len() != 1 {
                    return Err("ln() expects 1 arg".into());
                }
                let v = self.lower_expr(&args[0])?;
                self.call_libm("log", &[v])
            }
            "atan2" | "hypot" => {
                if args.len() != 2 {
                    return Err(format!("{name}() expects 2 args"));
                }
                let a = self.lower_expr(&args[0])?;
                let b = self.lower_expr(&args[1])?;
                self.call_libm(name, &[a, b])
            }
            "pow" => {
                let a = self.lower_expr(&args[0])?;
                let b = match args.len() {
                    1 => self.f64c(2.0),
                    2 => self.lower_expr(&args[1])?,
                    n => return Err(format!("pow() with {n} args declines")),
                };
                self.call_libm("pow", &[a, b])
            }
            "log" => {
                let a = self.lower_expr(&args[0])?;
                match args.len() {
                    1 => self.call_libm("log10", &[a]),
                    2 => {
                        let b = self.lower_expr(&args[1])?;
                        let num = self.call_libm("log", &[a])?;
                        let den = self.call_libm("log", &[b])?;
                        Ok(self.fb.ins().fdiv(num, den))
                    }
                    n => Err(format!("log() with {n} args declines")),
                }
            }
            "round" => {
                if args.len() != 1 {
                    return Err("round() with digit count declines".into());
                }
                let v = self.lower_expr(&args[0])?;
                self.call_libm("round", &[v])
            }
            other => Err(format!("libm builtin {other} unhandled")),
        }
    }

    fn call_libm(&mut self, sym: &str, args: &[Value]) -> Result<Value, String> {
        let fref = *self.libm_refs.get(sym).ok_or_else(|| format!("{sym} unavailable"))?;
        let call = self.fb.ins().call(fref, args);
        Ok(self.fb.inst_results(call)[0])
    }
}
