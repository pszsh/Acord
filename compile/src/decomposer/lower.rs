use std::cell::RefCell;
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

use acord_core::interp::powi::integer_exponent;

use super::integral::{Integrality, EXACT_INT_LIMIT};
use super::resolve::{Kind, LayoutRegistry};

pub const F64: types::Type = types::F64;

pub const LIBM: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "cbrt", "log", "log10", "round", "atan2", "hypot",
    "pow", "fmod",
];
const TWO_ARG_LIBM: &[&str] = &["atan2", "hypot", "pow", "fmod"];

fn cl_type(k: Kind) -> types::Type {
    match k {
        Kind::Num | Kind::Bool | Kind::Unit => F64,
        Kind::Str
        | Kind::NumArray
        | Kind::StrArray
        | Kind::BoolArray
        | Kind::Handle
        | Kind::Struct(_) => types::I64,
    }
}

pub fn signature_for(module: &JITModule, nparams: usize, ret: Kind) -> Signature {
    let mut sig = module.make_signature();
    for _ in 0..nparams {
        sig.params.push(AbiParam::new(F64));
    }
    sig.returns.push(AbiParam::new(cl_type(ret)));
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

pub fn declare_runtime(module: &mut JITModule) -> Result<HashMap<&'static str, FuncId>, String> {
    let pt = module.target_config().pointer_type();
    let mut out = HashMap::new();
    for sym in super::strrt::symbols()
        .into_iter()
        .chain(super::arrt::symbols())
        .chain(super::mathrt::symbols())
        .chain(super::memort::symbols())
    {
        let mut sig = module.make_signature();
        for _ in 0..sym.int_params {
            sig.params.push(AbiParam::new(pt));
        }
        for _ in 0..sym.float_params {
            sig.params.push(AbiParam::new(F64));
        }
        sig.returns
            .push(AbiParam::new(if sym.returns_int { types::I64 } else { F64 }));
        let id = module
            .declare_function(sym.name, Linkage::Import, &sig)
            .map_err(|e| format!("declare {}: {e}", sym.name))?;
        out.insert(sym.name, id);
    }
    Ok(out)
}

pub struct LowerCtx<'a> {
    pub libm: &'a HashMap<&'static str, FuncId>,
    pub rt: &'a HashMap<&'static str, FuncId>,
    pub fn_ids: &'a HashMap<String, FuncId>,
    pub crate_ids: &'a HashMap<String, FuncId>,
    pub fn_ret: &'a HashMap<String, Kind>,
    pub layouts: &'a RefCell<LayoutRegistry>,
    pub integral: &'a Integrality,
    pub disasm: Option<&'a RefCell<Vec<(String, String)>>>,
}

pub fn self_call_count(body: &[Stmt], name: &str) -> usize {
    fn in_expr(e: &Expr, name: &str, n: &mut usize) {
        match e {
            Expr::Call(callee, args) => {
                if callee == name {
                    *n += 1;
                }
                for a in args {
                    in_expr(a, name, n);
                }
            }
            Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::Index(a, b) => {
                in_expr(a, name, n);
                in_expr(b, name, n);
            }
            Expr::UnaryOp(_, a) => in_expr(a, name, n),
            Expr::Array(items) => {
                for i in items {
                    in_expr(i, name, n);
                }
            }
            _ => {}
        }
    }
    fn in_stmts(body: &[Stmt], name: &str, n: &mut usize) {
        for s in body {
            match s {
                Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
                    in_expr(e, name, n)
                }
                Stmt::While(c, b) => {
                    in_expr(c, name, n);
                    in_stmts(b, name, n);
                }
                Stmt::ForLoop(_, it, b) => {
                    in_expr(it, name, n);
                    in_stmts(b, name, n);
                }
                Stmt::IfElse(c, t, e) => {
                    in_expr(c, name, n);
                    in_stmts(t, name, n);
                    if let Some(e) = e {
                        in_stmts(e, name, n);
                    }
                }
                _ => {}
            }
        }
    }
    let mut n = 0;
    in_stmts(body, name, &mut n);
    n
}

#[cfg(test)]
pub fn self_call_count_for_test(src: &str, name: &str) -> usize {
    let stmts = acord_core::interp::parse_program(src).expect("parse");
    for s in &stmts {
        if let Stmt::FnDef { name: n, body, .. } = s {
            if n == name {
                return self_call_count(body, name);
            }
        }
    }
    0
}

pub struct FnPlan<'a> {
    pub name: &'a str,
    pub memo: Option<u32>,
    pub var_kinds: &'a HashMap<String, Kind>,
    pub ret_kind: Kind,
    pub params: &'a [String],
    pub body: &'a [Stmt],
}

pub fn lower_function(
    module: &mut JITModule,
    ctx: &LowerCtx,
    plan: &FnPlan,
    id: FuncId,
    lits: &mut Vec<Box<str>>,
) -> Result<(), String> {
    let sig = signature_for(module, plan.params.len(), plan.ret_kind);
    let mut fctx = module.make_context();
    fctx.func.signature = sig;
    fctx.func.name = UserFuncName::user(0, id.as_u32());
    if ctx.disasm.is_some() {
        fctx.set_disasm(true);
    }

    match lower_body(module, ctx, plan, &mut fctx, lits) {
        Ok(()) => {
            module.define_function(id, &mut fctx).map_err(|e| e.to_string())?;
            if let (Some(sink), Some(code)) = (ctx.disasm, fctx.compiled_code()) {
                if let Some(text) = &code.vcode {
                    sink.borrow_mut().push((plan.name.to_string(), text.clone()));
                }
            }
            module.clear_context(&mut fctx);
            Ok(())
        }
        Err(e) => {
            emit_stub(module, id, plan.params.len(), plan.ret_kind);
            Err(e)
        }
    }
}

fn emit_stub(module: &mut JITModule, id: FuncId, nparams: usize, ret: Kind) {
    let sig = signature_for(module, nparams, ret);
    let frontend_config = module.target_config();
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
        let zero = match ret {
            Kind::Num | Kind::Bool | Kind::Unit => fb.ins().f64const(Ieee64::with_float(0.0)),
            Kind::Str
            | Kind::NumArray
            | Kind::StrArray
            | Kind::BoolArray
            | Kind::Handle
            | Kind::Struct(_) => fb.ins().iconst(types::I64, 0),
        };
        fb.ins().return_(&[zero]);
        fb.finalize(frontend_config);
    }
    let _ = module.define_function(id, &mut ctx);
    module.clear_context(&mut ctx);
}

fn lower_body(
    module: &mut JITModule,
    ctx: &LowerCtx,
    plan: &FnPlan,
    fctx: &mut Context,
    lits: &mut Vec<Box<str>>,
) -> Result<(), String> {
    let frontend_config = module.target_config();
    let ptr_type = frontend_config.pointer_type();
    let mut fbctx = FunctionBuilderContext::new();
    let mut fb = FunctionBuilder::new(&mut fctx.func, &mut fbctx);
    let entry = fb.create_block();
    fb.append_block_params_for_function_params(entry);
    fb.switch_to_block(entry);
    fb.seal_block(entry);

    let mut user_refs: HashMap<String, FuncRef> = HashMap::new();
    for (uname, &uid) in ctx.fn_ids {
        user_refs.insert(uname.clone(), module.declare_func_in_func(uid, fb.func));
    }
    let mut libm_refs: HashMap<&'static str, FuncRef> = HashMap::new();
    for (&sym, &bid) in ctx.libm {
        libm_refs.insert(sym, module.declare_func_in_func(bid, fb.func));
    }
    let mut rt_refs: HashMap<&'static str, FuncRef> = HashMap::new();
    for (&sym, &bid) in ctx.rt {
        rt_refs.insert(sym, module.declare_func_in_func(bid, fb.func));
    }
    let mut crate_refs: HashMap<String, FuncRef> = HashMap::new();
    for (cname, &cid) in ctx.crate_ids {
        crate_refs.insert(cname.clone(), module.declare_func_in_func(cid, fb.func));
    }

    let exit = fb.create_block();
    let retval = fb.declare_var(cl_type(plan.ret_kind));
    let mut lower = Lower {
        fb,
        vars: HashMap::new(),
        integral: ctx.integral,
        memo: plan.memo,
        fn_name: plan.name,
        fn_params: plan.params,
        var_kinds: plan.var_kinds,
        fn_ret: ctx.fn_ret,
        layouts: ctx.layouts,
        user_refs,
        libm_refs,
        rt_refs,
        crate_refs,
        ptr_type,
        ret_kind: plan.ret_kind,
        exit,
        retval,
        terminated: false,
        lits,
    };
    lower.fb.switch_to_block(entry);
    lower.run(entry, plan.params, plan.body)?;
    lower.fb.finalize(frontend_config);
    Ok(())
}

struct Lower<'a, 'b> {
    fb: FunctionBuilder<'a>,
    vars: HashMap<String, Variable>,
    integral: &'b Integrality,
    memo: Option<u32>,
    fn_name: &'b str,
    fn_params: &'b [String],
    var_kinds: &'b HashMap<String, Kind>,
    fn_ret: &'b HashMap<String, Kind>,
    layouts: &'b RefCell<LayoutRegistry>,
    user_refs: HashMap<String, FuncRef>,
    libm_refs: HashMap<&'static str, FuncRef>,
    rt_refs: HashMap<&'static str, FuncRef>,
    crate_refs: HashMap<String, FuncRef>,
    ptr_type: types::Type,
    ret_kind: Kind,
    exit: Block,
    retval: Variable,
    terminated: bool,
    lits: &'b mut Vec<Box<str>>,
}

fn recip_pow2(d: f64) -> Option<f64> {
    if !d.is_finite() || d == 0.0 {
        return None;
    }
    if d.to_bits() & 0x000F_FFFF_FFFF_FFFF != 0 {
        return None;
    }
    let r = 1.0 / d;
    r.is_normal().then_some(r)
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

impl Lower<'_, '_> {
    fn var_for(&mut self, name: &str) -> Variable {
        if let Some(v) = self.vars.get(name) {
            return *v;
        }
        let kind = self.var_kinds.get(name).copied().unwrap_or(Kind::Num);
        let v = self.fb.declare_var(cl_type(kind));
        self.vars.insert(name.to_string(), v);
        v
    }

    fn f64c(&mut self, n: f64) -> Value {
        self.fb.ins().f64const(Ieee64::with_float(n))
    }

    fn run(&mut self, entry: Block, params: &[String], body: &[Stmt]) -> Result<(), String> {
        let args: Vec<Value> = self.fb.block_params(entry).to_vec();
        for (i, p) in params.iter().enumerate() {
            let kind = self.var_kinds.get(p).copied().unwrap_or(Kind::Num);
            let v = self.fb.declare_var(cl_type(kind));
            let bound = match kind {
                Kind::Num | Kind::Bool | Kind::Unit => args[i],
                Kind::Str
                | Kind::NumArray
                | Kind::StrArray
                | Kind::BoolArray
                | Kind::Handle
                | Kind::Struct(_) => self.fb.ins().fcvt_to_sint(types::I64, args[i]),
            };
            self.fb.def_var(v, bound);
            self.vars.insert(p.clone(), v);
        }
        let init = match self.ret_kind {
            Kind::Num | Kind::Bool | Kind::Unit => self.f64c(0.0),
            Kind::Str
            | Kind::NumArray
            | Kind::StrArray
            | Kind::BoolArray
            | Kind::Handle
            | Kind::Struct(_) => self.fb.ins().iconst(types::I64, 0),
        };
        self.fb.def_var(self.retval, init);

        let memo_key = match self.memo {
            Some(slot) => Some(self.emit_memo_probe(slot, args[0])),
            None => None,
        };

        if let Some((last, prefix)) = body.split_last() {
            self.lower_seq(prefix)?;
            if !self.terminated {
                match last {
                    Stmt::ExprStmt(e) => {
                        let (v, _) = self.lower_expr(e)?;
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
        if let (Some(slot), Some(key)) = (self.memo, memo_key) {
            let id = self.fb.ins().iconst(types::I64, slot as i64);
            let _ = self.call_rt("acord_memo_store", &[id, key, rv]);
        }
        self.fb.ins().return_(&[rv]);
        Ok(())
    }

    fn emit_memo_probe(&mut self, slot: u32, arg: Value) -> Value {
        let out = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let addr = self.fb.ins().stack_addr(self.ptr_type, out, 0);
        let id = self.fb.ins().iconst(types::I64, slot as i64);
        let hit = self.call_rt("acord_memo_lookup", &[id, addr, arg]);

        let cached_b = self.fb.create_block();
        let compute_b = self.fb.create_block();
        self.fb.ins().brif(hit, cached_b, &[], compute_b, &[]);

        self.fb.switch_to_block(cached_b);
        self.fb.seal_block(cached_b);
        let cached = self.fb.ins().stack_load(self.ptr_type, F64, out, 0);
        self.fb.ins().return_(&[cached]);

        self.fb.switch_to_block(compute_b);
        self.fb.seal_block(compute_b);
        arg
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
                    return Err("typed let is not lowered".into());
                }
                let (val, _) = self.lower_expr(e)?;
                let v = self.var_for(name);
                self.fb.def_var(v, val);
            }
            Stmt::Assign(name, e) => {
                let (val, _) = self.lower_expr(e)?;
                let v = self.var_for(name);
                self.fb.def_var(v, val);
            }
            Stmt::Return(e) => {
                let (val, _) = self.lower_expr(e)?;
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
            other => return Err(format!("unsupported statement in lowering: {other:?}")),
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
        let range = match iter {
            Expr::Range(a, b) => Some((self.lower_num(a)?, self.lower_num(b)?)),
            Expr::Call(name, args) if name == "range" && args.len() == 2 => {
                Some((self.lower_num(&args[0])?, self.lower_num(&args[1])?))
            }
            _ => None,
        };
        match range {
            Some((lo, hi)) => self.lower_for_range(var, lo, hi, body),
            None => {
                let (id, kind) = self.lower_expr(iter)?;
                let elem = kind
                    .array_elem()
                    .ok_or_else(|| format!("for-loop iterable is {kind:?}, not a range or array"))?;
                self.lower_for_array(var, id, elem, body)
            }
        }
    }

    fn lower_for_range(&mut self, var: &str, lo: Value, hi: Value, body: &[Stmt]) -> Result<(), String> {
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

    fn lower_for_array(
        &mut self,
        var: &str,
        id: Value,
        elem_kind: Kind,
        body: &[Stmt],
    ) -> Result<(), String> {
        let len = self.call_rt("acord_arr_len", &[id]);
        let idx = self.fb.declare_var(F64);
        let zero = self.f64c(0.0);
        self.fb.def_var(idx, zero);
        let elem = self.var_for(var);

        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let cur = self.fb.use_var(idx);
        let c = self.fb.ins().fcmp(FloatCC::LessThan, cur, len);
        self.fb.ins().brif(c, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        let cur = self.fb.use_var(idx);
        let raw = self.call_rt("acord_arr_get", &[id, cur]);
        let x = match elem_kind {
            Kind::Str => self.fb.ins().fcvt_to_sint(types::I64, raw),
            _ => raw,
        };
        self.fb.def_var(elem, x);
        self.terminated = false;
        self.lower_seq(body)?;
        if !self.terminated {
            let cur = self.fb.use_var(idx);
            let one = self.f64c(1.0);
            let next = self.fb.ins().fadd(cur, one);
            self.fb.def_var(idx, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    fn fold_pow(&mut self, base: Value, exp: &Expr) -> Option<Value> {
        let Expr::Num(e) = exp else { return None };
        match *e {
            e if e == 0.0 => Some(self.f64c(1.0)),
            1.0 => Some(base),
            2.0 => Some(self.fb.ins().fmul(base, base)),
            -1.0 => {
                let one = self.f64c(1.0);
                Some(self.fb.ins().fdiv(one, base))
            }
            n => integer_exponent(n).map(|k| self.compensated_powi(base, k)),
        }
    }

    fn two_prod(&mut self, a: Value, b: Value) -> (Value, Value) {
        let p = self.fb.ins().fmul(a, b);
        let neg = self.fb.ins().fneg(p);
        (p, self.fb.ins().fma(a, b, neg))
    }

    fn compensated_powi(&mut self, x: Value, n: u32) -> Value {
        let zero = self.f64c(0.0);
        let two = self.f64c(2.0);
        let (mut acc, mut acc_err) = (self.f64c(1.0), zero);
        let (mut sq, mut sq_err) = (x, zero);
        let mut k = n;
        while k > 0 {
            if k & 1 == 1 {
                let (p, e) = self.two_prod(acc, sq);
                let l = self.fb.ins().fmul(acc, sq_err);
                let r = self.fb.ins().fmul(acc_err, sq);
                let cross = self.fb.ins().fadd(l, r);
                acc_err = self.fb.ins().fadd(e, cross);
                acc = p;
            }
            k >>= 1;
            if k > 0 {
                let (p, e) = self.two_prod(sq, sq);
                let twice = self.fb.ins().fmul(two, sq);
                let carried = self.fb.ins().fmul(twice, sq_err);
                sq_err = self.fb.ins().fadd(e, carried);
                sq = p;
            }
        }
        let mag = self.fb.ins().fabs(acc);
        let above = self.fb.ins().fcmp(FloatCC::GreaterThan, mag, zero);
        let inf = self.f64c(f64::INFINITY);
        let below = self.fb.ins().fcmp(FloatCC::LessThan, mag, inf);
        let usable = self.fb.ins().band(above, below);
        let corrected = self.fb.ins().fadd(acc, acc_err);
        self.fb.ins().select(usable, corrected, acc)
    }

    fn divides_evenly(&mut self, e: &Expr) -> Result<Option<Value>, String> {
        let Expr::BinOp(op @ (Op::Eq | Op::Neq), lhs, rhs) = e else { return Ok(None) };
        if !matches!(**rhs, Expr::Num(z) if z == 0.0) {
            return Ok(None);
        }
        let Expr::BinOp(Op::Mod, num, den) = &**lhs else { return Ok(None) };
        let pow2 = match **den {
            Expr::Num(d) => recip_pow2(d),
            _ => None,
        };
        let seam_checked = self.statically_integral(Some(num))
            && self.statically_integral(Some(den))
            && self.integral.param_is_bounded(self.fn_name, self.fn_params, num);
        if pow2.is_none() && !seam_checked {
            return Ok(None);
        }
        let x = self.lower_num(num)?;
        let q = match pow2 {
            Some(recip) => {
                let rc = self.f64c(recip);
                self.fb.ins().fmul(x, rc)
            }
            None => {
                let d = self.lower_num(den)?;
                self.fb.ins().fdiv(x, d)
            }
        };
        let qt = self.fb.ins().trunc(q);
        let frac = self.fb.ins().fsub(q, qt);
        let zero = self.f64c(0.0);
        let cc = if matches!(op, Op::Eq) { FloatCC::Equal } else { FloatCC::NotEqual };
        Ok(Some(self.fb.ins().fcmp(cc, frac, zero)))
    }

    fn lower_cond(&mut self, e: &Expr) -> Result<Value, String> {
        if let Some(v) = self.divides_evenly(e)? {
            return Ok(v);
        }
        if let Expr::BinOp(op, a, b) = e {
            if float_cc(op).is_some() {
                let (la, ka) = self.lower_expr(a)?;
                let (lb, kb) = self.lower_expr(b)?;
                if ka == Kind::Str || kb == Kind::Str {
                    let (v, _) = self.compare(*op, la, ka, lb, kb)?;
                    let zero = self.f64c(0.0);
                    return Ok(self.fb.ins().fcmp(FloatCC::NotEqual, v, zero));
                }
                return Ok(self.fb.ins().fcmp(float_cc(op).unwrap(), la, lb));
            }
        }
        let v = self.lower_num_or_bool(e)?;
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

    fn lower_num(&mut self, e: &Expr) -> Result<Value, String> {
        let (v, k) = self.lower_expr(e)?;
        if k != Kind::Num {
            return Err(format!("expected a number, got {k:?}"));
        }
        Ok(v)
    }

    fn lower_num_or_bool(&mut self, e: &Expr) -> Result<Value, String> {
        let (v, k) = self.lower_expr(e)?;
        match k {
            Kind::Num | Kind::Bool => Ok(v),
            Kind::Str
            | Kind::NumArray
            | Kind::StrArray
            | Kind::BoolArray
            | Kind::Handle
            | Kind::Struct(_)
            | Kind::Unit => Err(format!("{k:?} is not a numeric condition")),
        }
    }

    fn lower_expr(&mut self, e: &Expr) -> Result<(Value, Kind), String> {
        match e {
            Expr::Num(n) => Ok((self.f64c(*n), Kind::Num)),
            Expr::Bool(b) => {
                let v = self.f64c(if *b { 1.0 } else { 0.0 });
                Ok((v, Kind::Bool))
            }
            Expr::Str(s) => Ok((self.lower_str_lit(s), Kind::Str)),
            Expr::Ident(name) => {
                let v = *self.vars.get(name).ok_or_else(|| format!("unknown var {name}"))?;
                let k = self.var_kinds.get(name).copied().unwrap_or(Kind::Num);
                Ok((self.fb.use_var(v), k))
            }
            Expr::UnaryOp(Op::Neg, a) => {
                let v = self.lower_num(a)?;
                Ok((self.fb.ins().fneg(v), Kind::Num))
            }
            Expr::UnaryOp(Op::Not, a) => {
                let v = self.lower_num_or_bool(a)?;
                let zero = self.f64c(0.0);
                let is_zero = self.fb.ins().fcmp(FloatCC::Equal, v, zero);
                Ok((self.from_cond(is_zero), Kind::Bool))
            }
            Expr::BinOp(op, a, b) => self.lower_binop(*op, a, b),
            Expr::Array(xs) => self.lower_array_lit(xs),
            Expr::Index(a, i) => {
                let (av, ak) = self.lower_expr(a)?;
                if ak == Kind::Str {
                    let iv = self.lower_num(i)?;
                    let idx = self.fb.ins().fcvt_to_sint(types::I64, iv);
                    return Ok((self.call_rt("acord_str_char", &[av, idx]), Kind::Str));
                }
                let elem = ak.array_elem().ok_or_else(|| format!("index of {ak:?} declines"))?;
                let iv = self.lower_num(i)?;
                let raw = self.call_rt("acord_arr_get", &[av, iv]);
                match elem {
                    Kind::Num => Ok((raw, Kind::Num)),
                    Kind::Bool => Ok((raw, Kind::Bool)),
                    Kind::Str => Ok((self.fb.ins().fcvt_to_sint(types::I64, raw), Kind::Str)),
                    _ => Err(format!("index element {elem:?} is not lowered")),
                }
            }
            Expr::Struct(fields) => self.lower_struct_lit(fields),
            Expr::Field(target, name) => self.lower_field(target, name),
            Expr::Call(name, args) => self.lower_call(name, args),
            Expr::Path { segments, args: Some(args) }
                if segments.first().map(|s| s.as_str()) == Some("crate") =>
            {
                let mangled = super::crate_shim::mangle(&segments[1..]);
                let fref = *self
                    .crate_refs
                    .get(&mangled)
                    .ok_or_else(|| format!("crate call {mangled} not declared"))?;
                let ret = self.fn_ret.get(&mangled).copied().unwrap_or(Kind::Num);
                let mut arg_vals: Vec<(Value, Kind)> = Vec::with_capacity(args.len());
                for a in args {
                    let (v, k) = self.lower_expr(a)?;
                    match k {
                        Kind::Num | Kind::Bool | Kind::Handle | Kind::NumArray | Kind::Str => {
                            arg_vals.push((v, k))
                        }
                        _ => return Err(format!("crate call argument of kind {k:?} is not marshaled")),
                    }
                }
                Ok((self.call_crate_shim(fref, &arg_vals, ret), ret))
            }
            other => Err(format!("unsupported expression in lowering: {other:?}")),
        }
    }

    fn lower_str_lit(&mut self, s: &str) -> Value {
        let b: Box<str> = s.into();
        let ptr = b.as_ptr() as usize as i64;
        let len = b.len() as i64;
        self.lits.push(b);
        let pv = self.fb.ins().iconst(self.ptr_type, ptr);
        let lv = self.fb.ins().iconst(self.ptr_type, len);
        self.call_rt("acord_str_lit", &[pv, lv])
    }

    fn call_rt(&mut self, name: &str, args: &[Value]) -> Value {
        let fref = self.rt_refs[name];
        let call = self.fb.ins().call(fref, args);
        self.fb.inst_results(call)[0]
    }

    fn to_str(&mut self, v: Value, k: Kind) -> Result<Value, String> {
        Ok(match k {
            Kind::Str => v,
            Kind::Num => self.call_rt("acord_str_num", &[v]),
            Kind::Bool => self.call_rt("acord_str_bool", &[v]),
            Kind::NumArray
            | Kind::StrArray
            | Kind::BoolArray
            | Kind::Handle
            | Kind::Struct(_)
            | Kind::Unit => return Err(format!("{k:?} in string coercion is not lowered")),
        })
    }

    fn lower_binop(&mut self, op: Op, a: &Expr, b: &Expr) -> Result<(Value, Kind), String> {
        if matches!(op, Op::And | Op::Or) {
            let la = self.lower_num_or_bool(a)?;
            let ta = self.truth(la);
            let lb = self.lower_num_or_bool(b)?;
            let tb = self.truth(lb);
            let combined = match op {
                Op::And => self.fb.ins().band(ta, tb),
                _ => self.fb.ins().bor(ta, tb),
            };
            return Ok((self.from_cond(combined), Kind::Bool));
        }
        let (la, ka) = self.lower_expr(a)?;
        let (lb, kb) = self.lower_expr(b)?;

        if matches!(op, Op::Add) && (ka == Kind::Str || kb == Kind::Str) {
            let sa = self.to_str(la, ka)?;
            let sb = self.to_str(lb, kb)?;
            return Ok((self.call_rt("acord_str_concat", &[sa, sb]), Kind::Str));
        }
        if matches!(op, Op::Eq | Op::Neq) {
            return self.compare(op, la, ka, lb, kb);
        }

        if ka != Kind::Num || kb != Kind::Num {
            return Err(format!("operator {op:?} needs numbers, got {ka:?} and {kb:?}"));
        }
        Ok(match op {
            Op::Add => (self.fb.ins().fadd(la, lb), Kind::Num),
            Op::Sub => (self.fb.ins().fsub(la, lb), Kind::Num),
            Op::Mul => (self.fb.ins().fmul(la, lb), Kind::Num),
            Op::Div => (self.div(la, lb, Some(b)), Kind::Num),
            Op::Mod => (self.trunc_rem(la, lb, Some(a), Some(b)), Kind::Num),
            Op::Pow => match self.fold_pow(la, b) {
                Some(v) => (v, Kind::Num),
                None => (self.call_rt("acord_pow", &[la, lb]), Kind::Num),
            },
            _ if float_cc(&op).is_some() => {
                let c = self.fb.ins().fcmp(float_cc(&op).unwrap(), la, lb);
                (self.from_cond(c), Kind::Bool)
            }
            other => return Err(format!("unsupported binop {other:?}")),
        })
    }

    fn compare(&mut self, op: Op, la: Value, ka: Kind, lb: Value, kb: Kind) -> Result<(Value, Kind), String> {
        match (op, ka, kb) {
            (Op::Eq | Op::Neq, Kind::Str, Kind::Str) => {
                let eqv = self.call_rt("acord_str_eq", &[la, lb]);
                if matches!(op, Op::Neq) {
                    let zero = self.f64c(0.0);
                    let is_zero = self.fb.ins().fcmp(FloatCC::Equal, eqv, zero);
                    Ok((self.from_cond(is_zero), Kind::Bool))
                } else {
                    Ok((eqv, Kind::Bool))
                }
            }
            (_, Kind::Num, Kind::Num) | (Op::Eq | Op::Neq, Kind::Bool, Kind::Bool) => {
                let cc = float_cc(&op).ok_or_else(|| format!("bad compare {op:?}"))?;
                let c = self.fb.ins().fcmp(cc, la, lb);
                Ok((self.from_cond(c), Kind::Bool))
            }
            _ => Err(format!("cannot compare {ka:?} and {kb:?} with {op:?}")),
        }
    }

    fn div(&mut self, a: Value, b: Value, divisor: Option<&Expr>) -> Value {
        if let Some(Expr::Num(d)) = divisor {
            if let Some(r) = recip_pow2(*d) {
                let rc = self.f64c(r);
                return self.fb.ins().fmul(a, rc);
            }
        }
        self.fb.ins().fdiv(a, b)
    }

    fn inline_rem(&mut self, a: Value, b: Value, divisor: Option<&Expr>) -> Value {
        let q = self.div(a, b, divisor);
        let qt = self.fb.ins().trunc(q);
        let prod = self.fb.ins().fmul(qt, b);
        let r = self.fb.ins().fsub(a, prod);
        self.fb.ins().fcopysign(r, a)
    }

    fn call_fmod(&mut self, a: Value, b: Value) -> Value {
        let fmod = self.libm_refs.get("fmod").copied().expect("fmod unavailable");
        let call = self.fb.ins().call(fmod, &[a, b]);
        self.fb.inst_results(call)[0]
    }

    fn statically_integral(&self, e: Option<&Expr>) -> bool {
        match e {
            Some(e) => self.integral.expr_is_integral(e, self.fn_name, self.fn_params),
            None => false,
        }
    }

    fn trunc_rem(
        &mut self,
        a: Value,
        b: Value,
        numerator: Option<&Expr>,
        divisor: Option<&Expr>,
    ) -> Value {
        if matches!(divisor, Some(Expr::Num(d)) if recip_pow2(*d).is_some()) {
            return self.inline_rem(a, b, divisor);
        }

        let known_ints =
            self.statically_integral(numerator) && self.statically_integral(divisor);
        let seam_checked = known_ints
            && numerator
                .map(|n| self.integral.param_is_bounded(self.fn_name, self.fn_params, n))
                .unwrap_or(false);
        if seam_checked {
            return self.inline_rem(a, b, divisor);
        }

        let abs_a = self.fb.ins().fabs(a);
        let lim = self.f64c(EXACT_INT_LIMIT);
        let small = self.fb.ins().fcmp(FloatCC::LessThan, abs_a, lim);
        let exact = if known_ints {
            small
        } else {
            let ta = self.fb.ins().trunc(a);
            let a_int = self.fb.ins().fcmp(FloatCC::Equal, a, ta);
            let tb = self.fb.ins().trunc(b);
            let b_int = self.fb.ins().fcmp(FloatCC::Equal, b, tb);
            let ints = self.fb.ins().band(a_int, b_int);
            self.fb.ins().band(ints, small)
        };

        let fast_b = self.fb.create_block();
        let slow_b = self.fb.create_block();
        let merge_b = self.fb.create_block();
        self.fb.append_block_param(merge_b, F64);
        self.fb.ins().brif(exact, fast_b, &[], slow_b, &[]);

        self.fb.switch_to_block(fast_b);
        self.fb.seal_block(fast_b);
        let fast = self.inline_rem(a, b, divisor);
        self.fb.ins().jump(merge_b, &[fast.into()]);

        self.fb.switch_to_block(slow_b);
        self.fb.seal_block(slow_b);
        let slow = self.call_fmod(a, b);
        self.fb.ins().jump(merge_b, &[slow.into()]);

        self.fb.switch_to_block(merge_b);
        self.fb.seal_block(merge_b);
        self.fb.block_params(merge_b)[0]
    }

    fn lower_call(&mut self, name: &str, args: &[Expr]) -> Result<(Value, Kind), String> {
        if let Some(&fref) = self.user_refs.get(name) {
            let arg_vals: Vec<Value> =
                args.iter().map(|a| self.lower_num(a)).collect::<Result<_, _>>()?;
            let call = self.fb.ins().call(fref, &arg_vals);
            let v = self.fb.inst_results(call)[0];
            let k = self.fn_ret.get(name).copied().unwrap_or(Kind::Num);
            return Ok((v, k));
        }
        if is_native_builtin(name) {
            return Ok((self.lower_native_builtin(name, args)?, Kind::Num));
        }
        if is_libm_builtin(name) {
            return Ok((self.lower_libm_builtin(name, args)?, Kind::Num));
        }
        if let Some(v) = self.lower_reduction(name, args)? {
            return Ok((v, Kind::Num));
        }
        Err(format!("call to '{name}' is not lowerable"))
    }

    fn lower_array_lit(&mut self, xs: &[Expr]) -> Result<(Value, Kind), String> {
        let id = self.call_rt("acord_arr_new", &[]);
        let mut elem_kind = Kind::Num;
        for (i, x) in xs.iter().enumerate() {
            let (v, k) = self.lower_expr(x)?;
            if i == 0 {
                elem_kind = k;
            } else if k != elem_kind {
                return Err("heterogeneous array literal declines".into());
            }
            let slot = match k {
                Kind::Num | Kind::Bool => v,
                Kind::Str => self.fb.ins().fcvt_from_sint(F64, v),
                _ => return Err(format!("array of {k:?} is not lowered")),
            };
            let _ = self.call_rt("acord_arr_push", &[id, slot]);
        }
        let ak = match elem_kind {
            Kind::Num => Kind::NumArray,
            Kind::Str => Kind::StrArray,
            Kind::Bool => Kind::BoolArray,
            _ => return Err(format!("array of {elem_kind:?} is not lowered")),
        };
        Ok((id, ak))
    }

    fn lower_struct_lit(&mut self, fields: &[(String, Expr)]) -> Result<(Value, Kind), String> {
        let mut entries: Vec<(String, Value)> = Vec::with_capacity(fields.len());
        let mut layout: Vec<(String, Kind)> = Vec::with_capacity(fields.len());
        for (name, fe) in fields {
            let (v, k) = self.lower_expr(fe)?;
            let slot = match k {
                Kind::Num | Kind::Bool => v,
                Kind::Str | Kind::Struct(_) => self.fb.ins().fcvt_from_sint(F64, v),
                _ => return Err(format!("struct field {name} of {k:?} is not lowered")),
            };
            entries.push((name.clone(), slot));
            layout.push((name.clone(), k));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let lid = self.layouts.borrow_mut().intern(layout);
        let id = self.call_rt("acord_arr_new", &[]);
        for (_, slot) in &entries {
            let _ = self.call_rt("acord_arr_push", &[id, *slot]);
        }
        Ok((id, Kind::Struct(lid)))
    }

    fn lower_field(&mut self, target: &Expr, name: &str) -> Result<(Value, Kind), String> {
        let (tv, tk) = self.lower_expr(target)?;
        let lid = match tk {
            Kind::Struct(lid) => lid,
            _ => return Err(format!("field access on {tk:?} is not a struct")),
        };
        let (index, fkind) = self
            .layouts
            .borrow()
            .field(lid, name)
            .ok_or_else(|| format!("struct layout has no field '{name}'"))?;
        let idx = self.f64c(index as f64);
        let raw = self.call_rt("acord_arr_get", &[tv, idx]);
        Ok(match fkind {
            Kind::Num => (raw, Kind::Num),
            Kind::Bool => (raw, Kind::Bool),
            Kind::Str => (self.fb.ins().fcvt_to_sint(types::I64, raw), Kind::Str),
            Kind::Struct(_) => (self.fb.ins().fcvt_to_sint(types::I64, raw), fkind),
            _ => return Err(format!("struct field '{name}' of {fkind:?} is not lowered")),
        })
    }

    fn lower_reduction(&mut self, name: &str, args: &[Expr]) -> Result<Option<Value>, String> {
        let sym = match name {
            "sum" => "acord_arr_sum",
            "avg" => "acord_arr_avg",
            "min" => "acord_arr_min",
            "max" => "acord_arr_max",
            "count" | "len" => "acord_arr_len",
            _ => return Ok(None),
        };
        if args.len() != 1 {
            return Ok(None);
        }
        let (id, kind) = self.lower_expr(&args[0])?;
        if matches!(name, "count" | "len") && kind == Kind::Str {
            let n = self.call_rt("acord_str_len", &[id]);
            return Ok(Some(self.fb.ins().fcvt_from_sint(F64, n)));
        }
        let ok = match name {
            "count" | "len" => matches!(kind, Kind::NumArray | Kind::StrArray),
            _ => kind == Kind::NumArray,
        };
        if !ok {
            return Err(format!("{name}() on {kind:?} declines"));
        }
        Ok(Some(self.call_rt(sym, &[id])))
    }

    fn lower_native_builtin(&mut self, name: &str, args: &[Expr]) -> Result<Value, String> {
        match name {
            "sqrt" | "abs" | "floor" | "ceil" => {
                if args.len() != 1 {
                    return Err(format!("{name}() with {} args declines", args.len()));
                }
                let v = self.lower_num(&args[0])?;
                Ok(match name {
                    "sqrt" => self.fb.ins().sqrt(v),
                    "abs" => self.fb.ins().fabs(v),
                    "floor" => self.fb.ins().floor(v),
                    "ceil" => self.fb.ins().ceil(v),
                    _ => unreachable!(),
                })
            }
            "copysign" => {
                let a = self.lower_num(&args[0])?;
                let b = match args.len() {
                    1 => self.f64c(1.0),
                    2 => self.lower_num(&args[1])?,
                    n => return Err(format!("copysign() with {n} args declines")),
                };
                Ok(self.fb.ins().fcopysign(a, b))
            }
            "fmod" => {
                let a = self.lower_num(&args[0])?;
                let b = match args.len() {
                    1 => self.f64c(1.0),
                    2 => self.lower_num(&args[1])?,
                    n => return Err(format!("fmod() with {n} args declines")),
                };
                Ok(self.trunc_rem(a, b, args.first(), args.get(1)))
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
                let v = self.lower_num(&args[0])?;
                self.call_libm(name, &[v])
            }
            "ln" => {
                if args.len() != 1 {
                    return Err("ln() expects 1 arg".into());
                }
                let v = self.lower_num(&args[0])?;
                self.call_libm("log", &[v])
            }
            "atan2" | "hypot" => {
                if args.len() != 2 {
                    return Err(format!("{name}() expects 2 args"));
                }
                let a = self.lower_num(&args[0])?;
                let b = self.lower_num(&args[1])?;
                self.call_libm(name, &[a, b])
            }
            "pow" => {
                let a = self.lower_num(&args[0])?;
                let squared = Expr::Num(2.0);
                let exp = match args.len() {
                    1 => &squared,
                    2 => &args[1],
                    n => return Err(format!("pow() with {n} args declines")),
                };
                if let Some(v) = self.fold_pow(a, exp) {
                    return Ok(v);
                }
                let b = self.lower_num(exp)?;
                Ok(self.call_rt("acord_pow", &[a, b]))
            }
            "log" => {
                let a = self.lower_num(&args[0])?;
                match args.len() {
                    1 => self.call_libm("log10", &[a]),
                    2 => {
                        let num = self.call_libm("log", &[a])?;
                        let den = match args[1] {
                            Expr::Num(b) => self.f64c(b.ln()),
                            _ => {
                                let lb = self.lower_num(&args[1])?;
                                self.call_libm("log", &[lb])?
                            }
                        };
                        Ok(self.fb.ins().fdiv(num, den))
                    }
                    n => Err(format!("log() with {n} args declines")),
                }
            }
            "round" => {
                if args.len() != 1 {
                    return Err("round() with digit count declines".into());
                }
                let v = self.lower_num(&args[0])?;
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

    fn call_crate_shim(&mut self, fref: FuncRef, arg_vals: &[(Value, Kind)], ret: Kind) -> Value {
        use super::crate_shim::{
            ABI_ALIGN_SHIFT, ABI_OFF_HANDLE, ABI_OFF_LEN, ABI_OFF_NUM, ABI_OFF_PTR, ABI_OFF_TAG,
            ABI_SIZE,
        };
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
        for (i, &(v, k)) in arg_vals.iter().enumerate() {
            let base = i as i32 * ABI_SIZE as i32;
            if k == Kind::NumArray {
                let ptr = self.call_rt("acord_arr_ptr", &[v]);
                let lenf = self.call_rt("acord_arr_len", &[v]);
                let len = self.fb.ins().fcvt_to_sint(types::I64, lenf);
                let tag = self.fb.ins().iconst(types::I8, 5);
                self.fb.ins().stack_store(self.ptr_type, tag, argslot, base + ABI_OFF_TAG);
                self.fb.ins().stack_store(self.ptr_type, ptr, argslot, base + ABI_OFF_PTR);
                self.fb.ins().stack_store(self.ptr_type, len, argslot, base + ABI_OFF_LEN);
                continue;
            }
            if k == Kind::Str {
                let ptr = self.call_rt("acord_str_ptr", &[v]);
                let len = self.call_rt("acord_str_len", &[v]);
                let tag = self.fb.ins().iconst(types::I8, 3);
                self.fb.ins().stack_store(self.ptr_type, tag, argslot, base + ABI_OFF_TAG);
                self.fb.ins().stack_store(self.ptr_type, ptr, argslot, base + ABI_OFF_PTR);
                self.fb.ins().stack_store(self.ptr_type, len, argslot, base + ABI_OFF_LEN);
                continue;
            }
            let (tag_val, off) = match k {
                Kind::Handle => (4, ABI_OFF_HANDLE),
                Kind::Bool => (2, ABI_OFF_NUM),
                _ => (1, ABI_OFF_NUM),
            };
            let tag = self.fb.ins().iconst(types::I8, tag_val);
            self.fb.ins().stack_store(self.ptr_type, tag, argslot, base + ABI_OFF_TAG);
            self.fb.ins().stack_store(self.ptr_type, v, argslot, base + off);
        }
        let out_addr = self.fb.ins().stack_addr(self.ptr_type, outslot, 0);
        let args_addr = self.fb.ins().stack_addr(self.ptr_type, argslot, 0);
        let n = self.fb.ins().iconst(self.ptr_type, arity as i64);
        self.fb.ins().call(fref, &[out_addr, args_addr, n]);
        match ret {
            Kind::Handle => self.fb.ins().stack_load(self.ptr_type, types::I64, outslot, ABI_OFF_HANDLE),
            Kind::NumArray => {
                let ptr = self.fb.ins().stack_load(self.ptr_type, self.ptr_type, outslot, ABI_OFF_PTR);
                let len = self.fb.ins().stack_load(self.ptr_type, types::I64, outslot, ABI_OFF_LEN);
                self.call_rt("acord_arr_from_raw", &[ptr, len])
            }
            Kind::Str => {
                let ptr = self.fb.ins().stack_load(self.ptr_type, self.ptr_type, outslot, ABI_OFF_PTR);
                let len = self.fb.ins().stack_load(self.ptr_type, types::I64, outslot, ABI_OFF_LEN);
                self.call_rt("acord_str_from_raw", &[ptr, len])
            }
            _ => self.fb.ins().stack_load(self.ptr_type, F64, outslot, ABI_OFF_NUM),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::recip_pow2;

    #[test]
    fn div_by_power_of_two_is_bit_identical() {
        for d in [2.0, 4.0, 8.0, 1024.0, 0.5, 0.25, -2.0, -16.0, 1.0] {
            let r = recip_pow2(d).expect("power of two");
            for x in [
                0.0,
                -0.0,
                1.0,
                -1.0,
                3.0,
                1e300,
                -1e300,
                5e-324,
                f64::MIN_POSITIVE,
                f64::MAX,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ] {
                assert_eq!((x / d).to_bits(), (x * r).to_bits(), "x={x} d={d}");
            }
            assert!((f64::NAN / d).is_nan() && (f64::NAN * r).is_nan());
        }
    }

    #[test]
    fn non_powers_of_two_are_left_alone() {
        for d in [3.0, 10.0, 7.0, 0.1, 0.0, -0.0, f64::INFINITY, f64::NAN, 8.98846567431158e307] {
            assert!(recip_pow2(d).is_none(), "d={d} must not reduce");
        }
    }

    #[test]
    fn subnormal_divisors_are_left_alone() {
        assert!(recip_pow2(5e-324).is_none());
        assert!(recip_pow2(f64::MIN_POSITIVE / 2.0).is_none());
    }
}
