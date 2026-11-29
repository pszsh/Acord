use std::collections::{HashMap, HashSet};
use std::pin::Pin;

use acord_core::interp::limits::Limits;
use acord_core::interp::{
    assigned_root, held_annotation, is_complex_annotation, path_links, path_root, Expr, LambdaDef, Op, PathLink, Stmt,
};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::immediates::Ieee64;
use cranelift_codegen::ir::pcc::Fact;
use cranelift_codegen::ir::{
    types, AbiParam, Block, InstBuilder, MemFlagsData, MemoryTypeData, SigRef, Signature, StackSlotData,
    StackSlotKind, UserFuncName, Value,
};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Linkage, Module};

use super::batch::Batch;
use super::imports::Imports;
use super::region::{loop_key, Region};
use super::specialize::{Bound, Spec, Specializer};
use super::callrt::{CALL_DEPTH, DEPTH_OFFSET, LOOP_EXCEEDED, STATUS_OFFSET};
use super::dynrt::{op_code, Declared, INHERITED, UNTYPED};

mod inline;

pub(crate) use inline::{assumed_calls, own_names};
use inline::{Closures, Inlined, Own};

const I64: types::Type = types::I64;

#[derive(Default)]
pub struct Pool {
    pub constants: Vec<Pin<Box<acord_core::interp::Value>>>,
    pub stmts: Vec<Pin<Box<Stmt>>>,
    pub exprs: Vec<Pin<Box<Expr>>>,
    pub decls: Vec<Pin<Box<Declared>>>,
}

pub struct DynPlan<'a> {
    pub name: &'a str,
    pub owner: Option<&'a str>,
    pub params: &'a [String],
    pub annotations: &'a Annotations,
    pub body: &'a [Stmt],
    pub bound: &'a [Bound],
    pub specs: Option<&'a Specializer<'a>>,
    pub regions: Option<&'a HashMap<String, Region>>,
}

#[derive(Clone)]
pub struct Annotations {
    pub params: Vec<Option<String>>,
    pub returns: Option<String>,
}

impl Annotations {
    pub fn is_empty(&self) -> bool {
        self.returns.is_none() && self.params.iter().all(Option::is_none)
    }

    pub fn all_held(&self) -> bool {
        self.returns.iter().chain(self.params.iter().flatten()).all(|t| held_annotation(Some(t)).is_some())
    }

    pub fn held_params(&self) -> Vec<Option<&'static str>> {
        self.params.iter().map(|t| held_annotation(t.as_deref())).collect()
    }

    pub fn held_return(&self) -> Option<&'static str> {
        held_annotation(self.returns.as_deref())
    }

    pub fn states(&self, held: &str) -> bool {
        self.held_return() == Some(held) || self.held_params().contains(&Some(held))
    }
}

pub fn dyn_signature(module: &JITModule, nparams: usize) -> Signature {
    let config = module.target_config();
    signature_of(config.default_call_conv, config.pointer_type(), nparams)
}

pub(super) fn signature_of(call_conv: CallConv, ptr_type: types::Type, nparams: usize) -> Signature {
    let mut sig = Signature::new(call_conv);
    sig.params.push(super::lower::facts::state_param(ptr_type));
    for _ in 0..nparams {
        sig.params.push(AbiParam::new(I64));
    }
    sig.returns.push(AbiParam::new(I64));
    sig
}

pub fn lower_dyn_function(
    module: &mut JITModule,
    rt: &HashMap<&'static str, FuncId>,
    limits: Limits,
    plan: &DynPlan,
    pool: &mut Pool,
    batch: &mut Batch,
) -> Result<FuncId, String> {
    let mut fctx = module.make_context();
    fctx.func.signature = dyn_signature(module, plan.params.len());
    lower_body(module, rt, limits, plan, &mut fctx, pool)?;
    let id = module
        .declare_function(&format!("{}$dyn", plan.name), Linkage::Export, &fctx.func.signature)
        .map_err(|e| e.to_string())?;
    fctx.func.name = UserFuncName::user(0, id.as_u32());
    batch.push(module, id, fctx.func, None)?;
    Ok(id)
}

pub fn lower_dyn_into(
    module: &mut JITModule,
    id: FuncId,
    rt: &HashMap<&'static str, FuncId>,
    limits: Limits,
    plan: &DynPlan,
    pool: &mut Pool,
    batch: &mut Batch,
) -> Result<(), String> {
    let mut fctx = module.make_context();
    fctx.func.signature = dyn_signature(module, plan.params.len());
    fctx.func.name = UserFuncName::user(0, id.as_u32());
    lower_body(module, rt, limits, plan, &mut fctx, pool)?;
    batch.push(module, id, fctx.func, None)
}

fn lower_body(
    module: &mut JITModule,
    rt: &HashMap<&'static str, FuncId>,
    limits: Limits,
    plan: &DynPlan,
    fctx: &mut Context,
    pool: &mut Pool,
) -> Result<(), String> {
    let frontend_config = module.target_config();
    let mut fbctx = FunctionBuilderContext::new();
    let mut fb = FunctionBuilder::new(&mut fctx.func, &mut fbctx);
    super::lower::facts::standard_types(fb.func);
    let entry = fb.create_block();
    fb.append_block_params_for_function_params(entry);
    fb.switch_to_block(entry);
    fb.seal_block(entry);

    let state = fb.block_params(entry)[0];
    let args = fb.block_params(entry)[1..].to_vec();
    let exit = fb.create_block();
    let fail_exit = fb.create_block();
    fb.set_cold_block(fail_exit);
    let retval = fb.declare_var(I64);
    let mut lower = DynLower {
        fb,
        state,
        ptr_type: frontend_config.pointer_type(),
        call_conv: frontend_config.default_call_conv,
        signatures: HashMap::new(),
        imports: Imports::new(module),
        rt,
        limits,
        exit,
        fail_exit,
        fails: false,
        retval,
        locals: HashMap::new(),
        slots: Vec::new(),
        spare: Vec::new(),
        live: Vec::new(),
        bound: HashSet::new(),
        terminated: false,
        imaginary: false,
        saved_vars: None,
        returning: None,
        closures: Closures::of(plan.params, plan.body, plan.bound),
        own: HashMap::new(),
        specs: plan.specs,
        regions: plan.regions,
        name: plan.name.to_string(),
        pool,
    };
    lower.run(plan, &args)?;
    lower.fb.finalize(frontend_config);
    Ok(())
}

#[derive(Clone, Copy)]
struct Local {
    value: Variable,
    decl: Variable,
}

#[derive(Clone, Copy)]
struct Held {
    v: Value,
    owned: bool,
}

struct DynLower<'a, 'b> {
    fb: FunctionBuilder<'a>,
    state: Value,
    ptr_type: types::Type,
    call_conv: CallConv,
    signatures: HashMap<usize, SigRef>,
    imports: Imports<'b>,
    rt: &'b HashMap<&'static str, FuncId>,
    limits: Limits,
    exit: Block,
    fail_exit: Block,
    fails: bool,
    retval: Variable,
    locals: HashMap<String, Local>,
    slots: Vec<Variable>,
    spare: Vec<Variable>,
    live: Vec<Value>,
    bound: HashSet<String>,
    terminated: bool,
    imaginary: bool,
    saved_vars: Option<Value>,
    returning: Option<(Block, Variable)>,
    closures: Closures<'b>,
    own: HashMap<*const LambdaDef, Own>,
    specs: Option<&'b Specializer<'b>>,
    regions: Option<&'b HashMap<String, Region>>,
    name: String,
    pool: &'b mut Pool,
}

pub(crate) fn local_names(params: &[String], body: &[Stmt]) -> Vec<String> {
    fn walk(stmts: &[Stmt], out: &mut Vec<String>) {
        for s in stmts {
            match s {
                Stmt::Let(name, _, _) | Stmt::Const(name, _, _) | Stmt::Assign(name, _) => push_name(name, out),
                Stmt::PathAssign(lhs, _) => {
                    if let Some(root) = assigned_root(lhs) {
                        push_name(root, out);
                    }
                }
                Stmt::ForLoop(var, _, body) => {
                    push_name(var, out);
                    walk(body, out);
                }
                Stmt::While(_, body) => walk(body, out),
                Stmt::IfElse(_, then, els) => {
                    walk(then, out);
                    if let Some(els) = els {
                        walk(els, out);
                    }
                }
                _ => {}
            }
        }
    }
    fn push_name(name: &str, out: &mut Vec<String>) {
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    let mut out = Vec::new();
    for p in params {
        push_name(p, &mut out);
    }
    walk(body, &mut out);
    out
}

fn unbound_in(body: &[Stmt]) -> Vec<&str> {
    body.iter()
        .flat_map(|s| match s {
            Stmt::Let(name, _, Expr::SolveMacro { .. }) | Stmt::SolveDef { name, .. } => vec![name.as_str()],
            Stmt::ForLoop(_, _, body) | Stmt::While(_, body) => unbound_in(body),
            Stmt::IfElse(_, then, els) => [unbound_in(then), els.as_deref().map(unbound_in).unwrap_or_default()].concat(),
            _ => Vec::new(),
        })
        .collect()
}

fn touches_variables(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Use(..) | Stmt::SolveDef { .. } | Stmt::Let(_, _, Expr::SolveMacro { .. }) => true,
        Stmt::ForLoop(_, _, body) | Stmt::While(_, body) => touches_variables(body),
        Stmt::IfElse(_, then, els) => touches_variables(then) || els.as_deref().is_some_and(touches_variables),
        _ => false,
    })
}

pub(crate) fn mentioned_names(body: &[Stmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    names_in_stmts(body, &mut out);
    out
}

pub(crate) fn mentioned_in(e: &Expr) -> HashSet<String> {
    let mut out = HashSet::new();
    names_in_expr(e, &mut out);
    out
}

pub(super) fn names_in_stmts(body: &[Stmt], out: &mut HashSet<String>) {
    for s in body {
        match s {
            Stmt::Let(name, _, e) | Stmt::Const(name, _, e) | Stmt::Assign(name, e) => {
                out.insert(name.clone());
                names_in_expr(e, out);
            }
            Stmt::PathAssign(lhs, e) => {
                names_in_expr(lhs, out);
                names_in_expr(e, out);
            }
            Stmt::Return(e) | Stmt::ExprStmt(e) | Stmt::CellAssign { value: e, .. } => names_in_expr(e, out),
            Stmt::While(c, body) => {
                names_in_expr(c, out);
                names_in_stmts(body, out);
            }
            Stmt::ForLoop(var, it, body) => {
                out.insert(var.clone());
                names_in_expr(it, out);
                names_in_stmts(body, out);
            }
            Stmt::IfElse(c, then, els) => {
                names_in_expr(c, out);
                names_in_stmts(then, out);
                if let Some(els) = els {
                    names_in_stmts(els, out);
                }
            }
            Stmt::FnDef { params, body, .. } => {
                out.extend(params.iter().map(|(p, _)| p.clone()));
                names_in_stmts(body, out);
            }
            Stmt::ImplBlock { methods, .. } => names_in_stmts(methods, out),
            Stmt::Use(..)
            | Stmt::Enable(..)
            | Stmt::SolveDef { .. }
            | Stmt::TraitDef { .. }
            | Stmt::StructDef { .. }
            | Stmt::EnumDef { .. } => {}
        }
    }
}
pub(super) fn names_in_expr(e: &Expr, out: &mut HashSet<String>) {
    match e {
        Expr::Ident(name) => {
            out.insert(name.clone());
        }
        Expr::Call(name, args) => {
            out.insert(name.clone());
            args.iter().for_each(|a| names_in_expr(a, out));
        }
        Expr::Lambda(def) => {
            out.extend(def.params.iter().cloned());
            names_in_stmts(&def.body, out);
        }
        Expr::If(c, then_body, else_body) => {
            names_in_expr(c, out);
            names_in_stmts(then_body, out);
            names_in_stmts(else_body, out);
        }
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
            names_in_expr(a, out);
            names_in_expr(b, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => names_in_expr(a, out),
        Expr::Array(items) => items.iter().for_each(|i| names_in_expr(i, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| names_in_expr(v, out)),
        Expr::MethodCall(recv, _, args) => {
            names_in_expr(recv, out);
            args.iter().for_each(|a| names_in_expr(a, out));
        }
        Expr::StaticCall(_, _, args) => args.iter().for_each(|a| names_in_expr(a, out)),
        Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| names_in_expr(a, out)),
        Expr::Num(_)
        | Expr::BigInt(_)
        | Expr::Rational(_)
        | Expr::Spice(..)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::CellRef { .. }
        | Expr::SolveMacro { .. }
        | Expr::Qualified(..)
        | Expr::Path { args: None, .. } => {}
    }
}

const SLOTS_PER_LOOP: usize = 3;


impl DynLower<'_, '_> {
    fn run(&mut self, plan: &DynPlan, args: &[Value]) -> Result<(), String> {
        for name in local_names(plan.params, plan.body) {
            let value = self.fb.declare_var(I64);
            let decl = self.fb.declare_var(I64);
            let null = self.null();
            self.fb.def_var(value, null);
            let inherited = self.fb.ins().iconst(I64, INHERITED);
            self.fb.def_var(decl, inherited);
            self.slots.push(value);
            self.locals.insert(name, Local { value, decl });
        }
        for (p, &arg) in plan.params.iter().zip(args) {
            let local = self.locals[p];
            self.fb.def_var(local.value, arg);
            let untyped = self.fb.ins().iconst(I64, UNTYPED);
            self.fb.def_var(local.decl, untyped);
            self.bound.insert(p.clone());
        }
        for b in plan.bound {
            self.bind_closure_param(b);
        }
        let mut inlined = Vec::new();
        self.closures.visit(plan.body, &mut |found| {
            if let Inlined::Closure(def, captured) = found {
                inlined.push((def, captured));
            }
        });
        for (def, captured) in inlined {
            self.give_closures_their_variables(def, captured);
        }
        for _ in 0..self.closures.slots(plan.body) {
            let slot = self.fb.declare_var(I64);
            let null = self.null();
            self.fb.def_var(slot, null);
            self.slots.push(slot);
            self.spare.push(slot);
        }
        let null = self.null();
        self.fb.def_var(self.retval, null);
        if touches_variables(plan.body) {
            self.saved_vars = Some(self.call_rt("acord_dyn_save_frame", &[self.state]));
        }
        self.enter_depth();
        for (p, annotation) in plan.params.iter().zip(&plan.annotations.params) {
            if let Some(t) = annotation {
                self.convert_param(plan.owner, p, t);
            }
        }

        if let Some(v) = self.block_value(plan.body)? {
            self.fb.def_var(self.retval, v);
            self.fb.ins().jump(self.exit, &[]);
        }

        self.fb.switch_to_block(self.exit);
        self.fb.seal_block(self.exit);
        let rv = self.fb.use_var(self.retval);
        let rv = match &plan.annotations.returns {
            Some(t) => {
                let decl = self.decl_of(t);
                let (p, l) = self.text(plan.name);
                self.fallible("acord_dyn_returned", &[self.state, p, l, decl, rv])
            }
            None => rv,
        };
        self.leave_depth();
        self.leave_frame();
        self.fb.ins().return_(&[rv]);

        if self.fails {
            self.fb.switch_to_block(self.fail_exit);
            self.fb.seal_block(self.fail_exit);
            self.leave_frame();
            let null = self.null();
            self.fb.ins().return_(&[null]);
        }
        Ok(())
    }

    fn convert_param(&mut self, owner: Option<&str>, param: &str, annotation: &str) {
        let local = self.locals[param];
        let given = self.fb.use_var(local.value);
        let null = self.null();
        self.fb.def_var(local.value, null);
        let decl = self.decl_of(annotation);
        let (p, l) = self.text(&format!("{}\0{param}", owner.unwrap_or("")));
        let converted = self.fallible("acord_dyn_param", &[self.state, p, l, decl, given]);
        self.fb.def_var(local.value, converted);
        self.fb.def_var(local.decl, decl);
    }

    fn null(&mut self) -> Value {
        self.fb.ins().iconst(I64, 0)
    }

    fn leave_frame(&mut self) {
        for slot in self.slots.clone() {
            let h = self.fb.use_var(slot);
            self.call_rt("acord_dyn_drop", &[h]);
        }
        if let Some(saved) = self.saved_vars {
            self.call_rt("acord_dyn_restore_frame", &[self.state, saved]);
        }
    }

    fn hidden(&mut self) -> Variable {
        self.spare.pop().expect("every loop was given its slots")
    }

    fn call_rt(&mut self, name: &str, args: &[Value]) -> Value {
        let fref = self.imports.get(self.fb.func, self.rt[name]);
        let call = self.fb.ins().call(fref, args);
        self.fb.inst_results(call)[0]
    }

    fn fail_if(&mut self, failed: Value) {
        let fail_b = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.ins().brif(failed, fail_b, &[], cont, &[]);
        self.fb.switch_to_block(fail_b);
        self.fb.seal_block(fail_b);
        self.drop_live();
        self.fb.ins().jump(self.fail_exit, &[]);
        self.fails = true;
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    fn guard(&mut self, ok: Value, code: i64, a: f64) {
        let fail_b = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.set_cold_block(fail_b);
        self.fb.ins().brif(ok, cont, &[], fail_b, &[]);
        self.fb.switch_to_block(fail_b);
        self.fb.seal_block(fail_b);
        self.drop_live();
        let code = self.fb.ins().iconst(I64, code);
        let a = self.fb.ins().f64const(Ieee64::with_float(a));
        let b = self.fb.ins().f64const(Ieee64::with_float(0.0));
        self.call_rt("acord_fail", &[self.state, code, a, b]);
        self.fb.ins().jump(self.fail_exit, &[]);
        self.fails = true;
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    fn refuse(&mut self, failed: Value, message: &str) {
        let fail_b = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.ins().brif(failed, fail_b, &[], cont, &[]);
        self.fb.switch_to_block(fail_b);
        self.fb.seal_block(fail_b);
        self.drop_live();
        let (p, l) = self.text(message);
        self.call_rt("acord_dyn_refuse", &[self.state, p, l]);
        self.fb.ins().jump(self.fail_exit, &[]);
        self.fails = true;
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    fn drop_live(&mut self) {
        for v in self.live.clone() {
            self.call_rt("acord_dyn_drop", &[v]);
        }
    }

    fn fallible(&mut self, name: &str, args: &[Value]) -> Value {
        let r = self.call_rt(name, args);
        let failed = self.fb.ins().icmp_imm_s(IntCC::Equal, r, 0);
        self.fail_if(failed);
        r
    }

    fn enter_depth(&mut self) {
        let depth = self.fb.ins().load(I64, MemFlagsData::trusted(), self.state, DEPTH_OFFSET);
        let next = self.fb.ins().iadd_imm_s(depth, 1);
        self.fb.ins().store(MemFlagsData::trusted(), next, self.state, DEPTH_OFFSET);
        if let Some(limit) = self.limits.call_depth {
            let within = self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit as i64);
            self.guard(within, CALL_DEPTH, 0.0);
        }
    }

    fn probe_depth(&mut self, below: i64) {
        let Some(limit) = self.limits.call_depth else { return };
        let depth = self.fb.ins().load(I64, MemFlagsData::trusted(), self.state, DEPTH_OFFSET);
        let next = self.fb.ins().iadd_imm_s(depth, below);
        let within = self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit as i64);
        self.guard(within, CALL_DEPTH, 0.0);
    }

    fn leave_depth(&mut self) {
        let depth = self.fb.ins().load(I64, MemFlagsData::trusted(), self.state, DEPTH_OFFSET);
        let back = self.fb.ins().iadd_imm_s(depth, -1);
        self.fb.ins().store(MemFlagsData::trusted(), back, self.state, DEPTH_OFFSET);
    }

    fn loop_counter(&mut self) -> Option<(Variable, usize)> {
        let max = self.limits.iterations?;
        let left = self.fb.declare_var(I64);
        let all = self.fb.ins().iconst(I64, max as i64);
        self.fb.def_var(left, all);
        Some((left, max))
    }

    fn count_iteration(&mut self, counter: Option<(Variable, usize)>) {
        let Some((left, max)) = counter else { return };
        let remaining = self.fb.use_var(left);
        self.guard(remaining, LOOP_EXCEEDED, max as f64);
        let fewer = self.fb.ins().iadd_imm_s(remaining, -1);
        self.fb.def_var(left, fewer);
    }

    fn own(&mut self, v: Value) -> Held {
        self.live.push(v);
        Held { v, owned: true }
    }

    fn forget(&mut self, v: Value) {
        let at = self.live.iter().rposition(|&l| l == v).expect("an owned value is live until it is used");
        self.live.remove(at);
    }

    fn release(&mut self, h: Held) {
        if h.owned {
            self.forget(h.v);
            self.call_rt("acord_dyn_drop", &[h.v]);
        }
    }

    fn claim(&mut self, h: Held) -> Value {
        match h.owned {
            true => {
                self.forget(h.v);
                h.v
            }
            false => self.call_rt("acord_dyn_clone", &[h.v]),
        }
    }

    fn text(&mut self, s: &str) -> (Value, Value) {
        let gv = self.imports.text(self.fb.func, s.as_bytes()).expect("a text constant is declared in the module");
        if self.fb.func.global_value_facts[gv].is_none() {
            let ty = self.fb.func.create_memory_type(MemoryTypeData::Memory { size: s.len() as u64 });
            self.fb.func.global_value_facts[gv] = Some(Fact::Mem { ty, min_offset: 0, max_offset: 0, nullable: false });
        }
        let ptr = self.fb.ins().symbol_value(self.ptr_type, gv);
        (ptr, self.fb.ins().iconst(self.ptr_type, s.len() as i64))
    }

    fn decl_of(&mut self, annotation: &str) -> Value {
        let b = Box::pin(Declared(annotation.to_string()));
        let ptr = &*b as *const Declared as i64;
        self.pool.decls.push(b);
        self.fb.ins().iconst(I64, ptr)
    }

    fn constant(&mut self, v: acord_core::interp::Value) -> Held {
        let b = Box::pin(v);
        let ptr = &*b as *const acord_core::interp::Value as i64;
        self.pool.constants.push(b);
        Held { v: self.fb.ins().iconst(I64, ptr), owned: false }
    }

    fn pooled(&mut self, e: &Expr) -> Value {
        let b = Box::pin(e.clone());
        let ptr = &*b as *const Expr as i64;
        self.pool.exprs.push(b);
        self.fb.ins().iconst(self.ptr_type, ptr)
    }

    fn closed(&mut self, e: &Expr) -> Held {
        let p = self.pooled(e);
        let r = self.fallible("acord_dyn_eval", &[self.state, p]);
        self.own(r)
    }

    fn closure(&mut self, e: &Expr) -> Held {
        let names: Vec<String> = self.locals.keys().cloned().collect();
        let handles: Vec<Value> = names.iter().map(|n| self.fb.use_var(self.locals[n].value)).collect();
        let at = self.pooled(e);
        let (p, l) = self.text(&names.join("\0"));
        let (ptr, n) = self.stored(&handles);
        let r = self.call_rt("acord_dyn_closure", &[self.state, at, p, l, ptr, n]);
        self.own(r)
    }

    fn void(&mut self) -> Value {
        self.call_rt("acord_dyn_void", &[])
    }

    fn assign_local(&mut self, local: Local, v: Value) {
        let old = self.fb.use_var(local.value);
        self.call_rt("acord_dyn_drop", &[old]);
        self.fb.def_var(local.value, v);
    }

    fn block_value(&mut self, stmts: &[Stmt]) -> Result<Option<Value>, String> {
        let Some((last, prefix)) = stmts.split_last() else {
            return Ok(Some(self.void()));
        };
        self.seq(prefix)?;
        if self.terminated {
            return Ok(None);
        }
        match last {
            Stmt::ExprStmt(e) => {
                let h = self.expr(e)?;
                Ok(Some(self.claim(h)))
            }
            Stmt::IfElse(c, then, els) => self.if_else(c, then, els.as_deref(), true),
            Stmt::ForLoop(var, iter, body) => self.for_loop(var, iter, body, true),
            other => {
                self.stmt(other)?;
                match self.terminated {
                    true => Ok(None),
                    false => Ok(Some(self.void())),
                }
            }
        }
    }

    fn seq(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        for s in stmts {
            if self.terminated {
                break;
            }
            self.stmt(s)?;
        }
        Ok(())
    }

    fn stmt(&mut self, s: &Stmt) -> Result<(), String> {
        match s {
            Stmt::Let(name, _, Expr::SolveMacro { .. }) => {
                self.through_interpreter(s);
                self.unbind(name);
                Ok(())
            }
            Stmt::SolveDef { name, .. } => {
                self.through_interpreter(s);
                self.unbind(name);
                Ok(())
            }
            Stmt::Use(..)
            | Stmt::Enable(..)
            | Stmt::TraitDef { .. }
            | Stmt::ImplBlock { .. }
            | Stmt::StructDef { .. }
            | Stmt::EnumDef { .. } => {
                self.through_interpreter(s);
                Ok(())
            }
            Stmt::FnDef { name, body, .. } => {
                let mentioned = mentioned_names(body);
                if let Some(shared) = self.locals.keys().find(|l| mentioned.contains(*l)) {
                    return Err(format!("the nested fn '{name}' names the local '{shared}'"));
                }
                self.through_interpreter(s);
                Ok(())
            }
            Stmt::Let(name, ann, e) | Stmt::Const(name, ann, e) if is_complex_annotation(ann.as_deref()) => {
                self.imaginary = true;
                let bound = self.bind(name, ann.as_deref(), e);
                self.imaginary = false;
                bound
            }
            Stmt::Let(name, None, e @ Expr::Lambda(def)) if self.closures.known(name).is_some_and(|known| std::ptr::eq(known, &**def)) => {
                self.capture(def);
                match self.closures.valued(name) {
                    true => self.bind(name, None, e),
                    false => Ok(()),
                }
            }
            Stmt::Let(name, ann, e) | Stmt::Const(name, ann, e) => self.bind(name, ann.as_deref(), e),
            Stmt::PathAssign(lhs, e) => self.assign_path(lhs, e),
            Stmt::CellAssign { value, .. } => {
                let v = self.expr(value)?;
                let v = self.claim(v);
                let at = self.statement(s);
                self.fallible("acord_dyn_write_cell", &[self.state, at, v]);
                Ok(())
            }
            Stmt::Assign(name, e @ Expr::Call(f, args))
                if f == "push" && self.locals.contains_key(name) && matches!(args.as_slice(), [Expr::Ident(target), _] if target == name) =>
            {
                self.push_into(name, e, &args[1])
            }
            Stmt::Assign(name, e) => self.reassign(name, e),
            Stmt::Return(e) => {
                let h = self.expr(e)?;
                let v = self.claim(h);
                let (target, slot) = self.returning.unwrap_or((self.exit, self.retval));
                self.fb.def_var(slot, v);
                self.fb.ins().jump(target, &[]);
                self.terminated = true;
                Ok(())
            }
            Stmt::ExprStmt(e) => {
                let h = self.expr(e)?;
                self.release(h);
                Ok(())
            }
            Stmt::IfElse(c, then, els) => self.if_else(c, then, els.as_deref(), false).map(|_| ()),
            Stmt::While(..) | Stmt::ForLoop(..)
                if let Some(region) = self.regions.and_then(|r| r.get(&loop_key(s))).filter(|r| !r.returns || self.returning.is_none()) =>
            {
                self.region_loop(region, s)
            }
            Stmt::While(c, body) => self.while_loop(c, body),
            Stmt::ForLoop(var, iter, body) => self.for_loop(var, iter, body, false).map(|_| ()),
        }
    }

    fn region_loop(&mut self, region: &Region, s: &Stmt) -> Result<(), String> {
        let mut handles = Vec::with_capacity(region.inputs.len());
        for name in &region.inputs {
            let handle = match self.locals.get(name) {
                Some(local) => self.fb.use_var(local.value),
                None => self.null(),
            };
            handles.push(handle);
        }
        let (p, l) = self.text(&region.name);
        let (ptr, n) = self.stored(&handles);
        let ran = self.call_rt("acord_dyn_region", &[self.state, p, l, ptr, n]);
        let unpack = self.fb.create_block();
        let checked = self.fb.create_block();
        let fallback = self.fb.create_block();
        let done = self.fb.create_block();
        let entered = self.fb.ins().icmp_imm_s(IntCC::NotEqual, ran, 0);
        self.fb.ins().brif(entered, unpack, &[], checked, &[]);

        self.fb.switch_to_block(checked);
        self.fb.seal_block(checked);
        self.fail_if_status();
        self.fb.ins().jump(fallback, &[]);

        self.fb.switch_to_block(fallback);
        self.fb.seal_block(fallback);
        match s {
            Stmt::While(c, body) => self.while_loop(c, body)?,
            Stmt::ForLoop(var, iter, body) => {
                self.for_loop(var, iter, body, false)?;
            }
            _ => unreachable!("a region is a loop"),
        }
        self.fb.ins().jump(done, &[]);

        self.fb.switch_to_block(unpack);
        self.fb.seal_block(unpack);
        let skipped = match region.returns {
            false => 0,
            true => {
                self.return_from_region(ran);
                2
            }
        };
        for (at, name) in region.outputs.iter().enumerate() {
            let at = self.fb.ins().iconst(I64, (at + skipped) as i64);
            let h = self.call_rt("acord_dyn_item", &[ran, at]);
            let local = self.locals[name];
            self.assign_local(local, h);
            self.bound.insert(name.clone());
        }
        self.call_rt("acord_dyn_drop", &[ran]);
        self.fb.ins().jump(done, &[]);

        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        Ok(())
    }

    fn statement(&mut self, s: &Stmt) -> Value {
        let b = Box::pin(s.clone());
        let ptr = &*b as *const Stmt as i64;
        self.pool.stmts.push(b);
        self.fb.ins().iconst(self.ptr_type, ptr)
    }

    fn through_interpreter(&mut self, s: &Stmt) {
        let at = self.statement(s);
        self.fallible("acord_dyn_exec", &[self.state, at]);
    }

    fn forget_unbound_in(&mut self, body: &[Stmt]) {
        for name in unbound_in(body) {
            self.bound.remove(name);
        }
    }

    fn unbind(&mut self, name: &str) {
        let Some(&local) = self.locals.get(name) else { return };
        let null = self.null();
        self.assign_local(local, null);
        let untyped = self.fb.ins().iconst(I64, UNTYPED);
        self.fb.def_var(local.decl, untyped);
        self.bound.remove(name);
    }

    fn keep_live(&mut self, h: Held) -> Value {
        let v = self.claim(h);
        self.live.push(v);
        v
    }

    fn assign_path(&mut self, lhs: &Expr, e: &Expr) -> Result<(), String> {
        match lhs {
            Expr::Ident(name) => {
                let h = self.expr(e)?;
                let v = self.claim(h);
                let local = self.locals[name.as_str()];
                self.assign_local(local, v);
                self.bound.insert(name.clone());
                Ok(())
            }
            Expr::Field(..) | Expr::Index(..) => self.store_path(lhs, e),
            other => Err(format!("assignment to {other:?} is not lowered")),
        }
    }

    fn store_path(&mut self, lhs: &Expr, e: &Expr) -> Result<(), String> {
        let h = self.expr(e)?;
        let v = self.keep_live(h);
        let mut shape = Vec::new();
        let mut slots = Vec::new();
        for link in path_links(lhs) {
            match link {
                PathLink::Field(name) => shape.push(name),
                PathLink::Index(index) => {
                    let i = self.expr(index)?;
                    let slot = self.call_rt("acord_dyn_slot", &[self.state, i.v]);
                    self.fail_if_status();
                    self.release(i);
                    slots.push(slot);
                    shape.push("");
                }
            }
        }
        let (p, l) = self.text(&shape.join("\0"));
        let (at, _) = self.stored(&slots);
        match path_root(lhs) {
            Expr::Ident(root) => {
                let local = self.locals[root.as_str()];
                let current = self.fb.use_var(local.value);
                let (rp, rl) = self.text(root);
                let owned = self.fallible("acord_dyn_own_root", &[self.state, current, rp, rl]);
                self.fb.def_var(local.value, owned);
                self.bound.insert(root.clone());
                self.forget(v);
                self.fallible("acord_dyn_store_path", &[self.state, owned, p, l, at, v]);
            }
            temporary => {
                let t = self.expr(temporary)?;
                self.forget(v);
                self.fallible("acord_dyn_store_through", &[self.state, t.v, p, l, at, v]);
                self.release(t);
            }
        }
        Ok(())
    }

    fn fail_if_status(&mut self) {
        let status = self.fb.ins().load(I64, MemFlagsData::trusted(), self.state, STATUS_OFFSET);
        let failed = self.fb.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
        self.fail_if(failed);
    }

    fn bind(&mut self, name: &str, annotation: Option<&str>, e: &Expr) -> Result<(), String> {
        let h = self.expr(e)?;
        let v = self.claim(h);
        let local = self.locals[name];
        let (v, decl) = match annotation {
            Some(t) => {
                let decl = self.decl_of(t);
                let (p, l) = self.text(name);
                (self.fallible("acord_dyn_bind", &[self.state, p, l, decl, v]), decl)
            }
            None => (v, self.fb.ins().iconst(I64, UNTYPED)),
        };
        self.assign_local(local, v);
        self.fb.def_var(local.decl, decl);
        self.bound.insert(name.to_string());
        Ok(())
    }

    fn push_into(&mut self, name: &str, e: &Expr, pushed: &Expr) -> Result<(), String> {
        let local = self.locals[name];
        let held = self.fb.use_var(local.value);
        let decl = self.fb.use_var(local.decl);
        let in_place = self.call_rt("acord_dyn_pushes", &[self.state, held, decl]);
        let inside = self.fb.create_block();
        let general = self.fb.create_block();
        let done = self.fb.create_block();
        self.fb.ins().brif(in_place, inside, &[], general, &[]);

        self.fb.switch_to_block(inside);
        self.fb.seal_block(inside);
        let h = self.expr(pushed)?;
        let v = self.claim(h);
        let array = self.fb.use_var(local.value);
        self.call_rt("acord_dyn_array_push", &[array, v]);
        self.fb.ins().jump(done, &[]);

        self.fb.switch_to_block(general);
        self.fb.seal_block(general);
        self.reassign(name, e)?;
        self.fb.ins().jump(done, &[]);

        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        Ok(())
    }

    fn return_from_region(&mut self, ran: Value) {
        let zero = self.fb.ins().iconst(I64, 0);
        let flag = self.call_rt("acord_dyn_item", &[ran, zero]);
        let returned = self.call_rt("acord_dyn_truthy", &[flag]);
        self.call_rt("acord_dyn_drop", &[flag]);
        let leaving = self.fb.create_block();
        let staying = self.fb.create_block();
        self.fb.ins().brif(returned, leaving, &[], staying, &[]);

        self.fb.switch_to_block(leaving);
        self.fb.seal_block(leaving);
        let one = self.fb.ins().iconst(I64, 1);
        let value = self.call_rt("acord_dyn_item", &[ran, one]);
        self.call_rt("acord_dyn_drop", &[ran]);
        self.fb.def_var(self.retval, value);
        self.fb.ins().jump(self.exit, &[]);

        self.fb.switch_to_block(staying);
        self.fb.seal_block(staying);
    }

    fn reassign(&mut self, name: &str, e: &Expr) -> Result<(), String> {
        let h = self.expr(e)?;
        let v = self.claim(h);
        let local = self.locals[name];
        let decl = self.fb.use_var(local.decl);
        let checked = self.fb.create_block();
        let merge = self.fb.create_block();
        self.fb.append_block_param(merge, I64);
        let typed = self.fb.ins().icmp_imm_s(IntCC::NotEqual, decl, UNTYPED);
        self.fb.ins().brif(typed, checked, &[], merge, &[v.into()]);

        self.fb.switch_to_block(checked);
        self.fb.seal_block(checked);
        let (p, l) = self.text(name);
        let converted = self.fallible("acord_dyn_assign", &[self.state, p, l, decl, v]);
        self.fb.ins().jump(merge, &[converted.into()]);

        self.fb.switch_to_block(merge);
        self.fb.seal_block(merge);
        let assigned = self.fb.block_params(merge)[0];
        self.assign_local(local, assigned);
        self.bound.insert(name.to_string());
        Ok(())
    }

    fn truth(&mut self, cond: &Expr) -> Result<Value, String> {
        let h = self.expr(cond)?;
        let t = self.call_rt("acord_dyn_truthy", &[h.v]);
        self.release(h);
        Ok(t)
    }

    fn if_else(
        &mut self,
        cond: &Expr,
        then: &[Stmt],
        els: Option<&[Stmt]>,
        tail: bool,
    ) -> Result<Option<Value>, String> {
        let t = self.truth(cond)?;
        let then_b = self.fb.create_block();
        let else_b = self.fb.create_block();
        let merge = self.fb.create_block();
        if tail {
            self.fb.append_block_param(merge, I64);
        }
        self.fb.ins().brif(t, then_b, &[], else_b, &[]);
        let before = self.bound.clone();

        self.fb.switch_to_block(then_b);
        self.fb.seal_block(then_b);
        self.terminated = false;
        self.branch(then, tail, merge)?;
        let then_end = (self.terminated, std::mem::replace(&mut self.bound, before.clone()));

        self.fb.switch_to_block(else_b);
        self.fb.seal_block(else_b);
        self.terminated = false;
        self.branch(els.unwrap_or(&[]), tail, merge)?;
        let else_end = (self.terminated, std::mem::replace(&mut self.bound, before));

        self.fb.switch_to_block(merge);
        self.fb.seal_block(merge);
        self.bound = match (then_end, else_end) {
            ((true, _), (true, _)) => {
                self.fb.ins().jump(self.exit, &[]);
                self.terminated = true;
                return Ok(None);
            }
            ((true, _), (false, out)) | ((false, out), (true, _)) => out,
            ((false, a), (false, b)) => a.intersection(&b).cloned().collect(),
        };
        self.terminated = false;
        Ok(tail.then(|| self.fb.block_params(merge)[0]))
    }

    fn branch(&mut self, stmts: &[Stmt], tail: bool, merge: Block) -> Result<(), String> {
        match tail {
            true => {
                if let Some(v) = self.block_value(stmts)? {
                    self.fb.ins().jump(merge, &[v.into()]);
                }
            }
            false => {
                self.seq(stmts)?;
                if !self.terminated {
                    self.fb.ins().jump(merge, &[]);
                }
            }
        }
        Ok(())
    }

    fn while_loop(&mut self, cond: &Expr, body: &[Stmt]) -> Result<(), String> {
        let iterations = self.loop_counter();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        let t = self.truth(cond)?;
        self.fb.ins().brif(t, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.count_iteration(iterations);
        self.forget_unbound_in(body);
        let before = self.bound.clone();
        self.terminated = false;
        self.seq(body)?;
        if !self.terminated {
            self.bound = before.clone();
            let t = self.truth(cond)?;
            self.fb.ins().brif(t, body_b, &[], after, &[]);
        }
        self.fb.seal_block(body_b);
        self.bound = before;

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    fn for_loop(&mut self, var: &str, iter: &Expr, body: &[Stmt], tail: bool) -> Result<Option<Value>, String> {
        let h = self.expr(iter)?;
        let items_v = self.claim(h);
        let items = self.hidden();
        let saved = self.hidden();
        let last = self.hidden();
        self.fb.def_var(items, items_v);
        let n = self.call_rt("acord_dyn_count", &[self.state, items_v]);
        let not_iterable = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, n, 0);
        self.fail_if(not_iterable);

        let local = self.locals[var];
        let prev = self.fb.use_var(local.value);
        self.fb.def_var(saved, prev);
        let prev_decl = self.fb.use_var(local.decl);
        let null = self.null();
        self.fb.def_var(local.value, null);
        let untyped = self.fb.ins().iconst(I64, UNTYPED);
        self.fb.def_var(local.decl, untyped);
        if tail {
            let void = self.void();
            self.fb.def_var(last, void);
        }

        let index = self.fb.declare_var(I64);
        let zero = self.null();
        self.fb.def_var(index, zero);
        let iterations = self.loop_counter();
        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let i = self.fb.use_var(index);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, n);
        self.fb.ins().brif(more, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        self.count_iteration(iterations);
        let i = self.fb.use_var(index);
        let item = self.call_rt("acord_dyn_item", &[items_v, i]);
        self.assign_local(local, item);
        self.forget_unbound_in(body);
        let before = self.bound.clone();
        self.bound.insert(var.to_string());
        self.terminated = false;
        match tail {
            true => {
                if let Some(v) = self.block_value(body)? {
                    let old = self.fb.use_var(last);
                    self.call_rt("acord_dyn_drop", &[old]);
                    self.fb.def_var(last, v);
                }
            }
            false => self.seq(body)?,
        }
        if !self.terminated {
            let i = self.fb.use_var(index);
            let next = self.fb.ins().iadd_imm_s(i, 1);
            self.fb.def_var(index, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);
        self.bound = before;

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        let current = self.fb.use_var(local.value);
        self.call_rt("acord_dyn_drop", &[current]);
        let restored = self.fb.use_var(saved);
        self.fb.def_var(local.value, restored);
        self.fb.def_var(local.decl, prev_decl);
        self.call_rt("acord_dyn_drop", &[items_v]);
        let null = self.null();
        self.fb.def_var(saved, null);
        self.fb.def_var(items, null);
        if !tail {
            return Ok(None);
        }
        let v = self.fb.use_var(last);
        self.fb.def_var(last, null);
        Ok(Some(v))
    }

    fn handles(&mut self, held: &[Held]) -> (Value, Value) {
        let values: Vec<Value> = held.iter().map(|h| h.v).collect();
        self.stored(&values)
    }

    fn stored(&mut self, values: &[Value]) -> (Value, Value) {
        let n = self.fb.ins().iconst(I64, values.len() as i64);
        if values.is_empty() {
            return (self.null(), n);
        }
        let slot = self.fb.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            values.len() as u32 * 8,
            3,
        ));
        for (i, &v) in values.iter().enumerate() {
            self.fb.ins().stack_store(self.ptr_type, v, slot, i as i32 * 8);
        }
        (self.fb.ins().stack_addr(self.ptr_type, slot, 0), n)
    }

    fn exprs(&mut self, es: &[Expr]) -> Result<Vec<Held>, String> {
        es.iter().map(|e| self.expr(e)).collect()
    }

    fn release_all(&mut self, held: Vec<Held>) {
        for h in held.into_iter().rev() {
            self.release(h);
        }
    }

    fn expr(&mut self, e: &Expr) -> Result<Held, String> {
        match e {
            Expr::Num(n) => Ok(self.constant(acord_core::interp::Value::Number(*n))),
            Expr::Bool(b) => Ok(self.constant(acord_core::interp::Value::Bool(*b))),
            Expr::Str(s) => Ok(self.constant(acord_core::interp::Value::Str(s.clone()))),
            Expr::BigInt(_)
            | Expr::Rational(_)
            | Expr::Spice(..)
            | Expr::Qualified(..)
            | Expr::CellRef { .. }
            | Expr::SolveMacro { .. }
            | Expr::Path { args: None, .. } => Ok(self.closed(e)),
            Expr::Ident(name) => Ok(self.ident(name)),
            Expr::If(..) => Err("an `if` inside an expression is not lowered".to_string()),
            Expr::ComplexPair(re, im) => self.binary("acord_dyn_complex", None, re, im),
            Expr::UnaryOp(op, a) => {
                let a = self.expr(a)?;
                let op = self.fb.ins().iconst(I64, op_code(*op));
                let r = self.fallible("acord_dyn_unop", &[self.state, op, a.v]);
                self.release(a);
                Ok(self.own(r))
            }
            Expr::BinOp(op @ (Op::And | Op::Or), a, b) => self.short_circuit(*op, a, b),
            Expr::BinOp(op, a, b) => self.binary("acord_dyn_binop", Some(*op), a, b),
            Expr::Index(a, i) => self.binary("acord_dyn_index", None, a, i),
            Expr::Range(a, b) => self.binary("acord_dyn_range", None, a, b),
            Expr::IsCheck(inner, target) => {
                let h = self.expr(inner)?;
                let (p, l) = self.text(target);
                let r = self.call_rt("acord_dyn_is", &[h.v, p, l]);
                self.release(h);
                Ok(self.own(r))
            }
            Expr::Field(target, name) => {
                let t = self.expr(target)?;
                let (p, l) = self.text(name);
                let r = self.fallible("acord_dyn_field", &[self.state, t.v, p, l]);
                self.release(t);
                Ok(self.own(r))
            }
            Expr::Array(items) => {
                let held = self.exprs(items)?;
                let (ptr, n) = self.handles(&held);
                let r = self.call_rt("acord_dyn_array", &[ptr, n]);
                self.release_all(held);
                Ok(self.own(r))
            }
            Expr::Struct(fields) => {
                let values: Vec<Expr> = fields.iter().map(|(_, v)| v.clone()).collect();
                let held = self.exprs(&values)?;
                let names = fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join("\0");
                let (p, l) = self.text(&names);
                let (ptr, n) = self.handles(&held);
                let r = self.call_rt("acord_dyn_struct", &[p, l, ptr, n]);
                self.release_all(held);
                Ok(self.own(r))
            }
            Expr::Call(name, _) if name.eq_ignore_ascii_case("spit") => Ok(self.through(e)),
            Expr::Call(name, args) if name == super::inline::INLINED_DEPTH => {
                self.probe_depth(super::inline::marked_depth(args)?);
                let void = self.void();
                Ok(self.own(void))
            }
            Expr::Call(name, args) => {
                if let Some((higher, def)) = self.closures.higher(name, args) {
                    return self.higher(name, higher, def, args);
                }
                if let Some(def) = self.closures.call(name, args) {
                    return self.call_known(def, args);
                }
                match self.specialize(name, args)? {
                    Some(spec) => self.call_specialized(&spec, args),
                    None => self.call(e, name, args),
                }
            }
            Expr::MethodCall(_, method, args) if method == "spit" && args.is_empty() => Ok(self.through(e)),
            Expr::MethodCall(recv, method, args) => {
                let r = self.expr(recv)?;
                let held = self.exprs(args)?;
                let (p, l) = self.text(method);
                let (ptr, n) = self.handles(&held);
                let out = self.fallible("acord_dyn_method", &[self.state, r.v, p, l, ptr, n]);
                self.release_all(held);
                self.release(r);
                Ok(self.own(out))
            }
            Expr::StaticCall(..) => Ok(self.through(e)),
            Expr::Path { segments, args: Some(args), .. } => {
                let held = self.exprs(args)?;
                let (p, l) = self.text(&segments.join("\0"));
                let (ptr, n) = self.handles(&held);
                let r = self.fallible("acord_dyn_path", &[self.state, p, l, ptr, n]);
                self.release_all(held);
                Ok(self.own(r))
            }
            Expr::Lambda(_) => Ok(self.closure(e)),
        }
    }

    fn call(&mut self, e: &Expr, name: &str, args: &[Expr]) -> Result<Held, String> {
        let (p, l) = self.text(name);
        let n = self.fb.ins().iconst(I64, args.len() as i64);
        let target = self.call_rt("acord_dyn_direct", &[self.state, p, l, n]);
        let direct_b = self.fb.create_block();
        let through_b = self.fb.create_block();
        let merge = self.fb.create_block();
        self.fb.append_block_param(merge, I64);
        self.fb.ins().brif(target, direct_b, &[], through_b, &[]);

        self.fb.switch_to_block(direct_b);
        self.fb.seal_block(direct_b);
        let held = self.exprs(args)?;
        let mut passed = vec![self.state];
        for h in &held {
            match h.owned {
                true => {
                    self.forget(h.v);
                    passed.push(h.v);
                }
                false => passed.push(self.call_rt("acord_dyn_clone", &[h.v])),
            }
        }
        let sig = self.signature(held.len());
        let call = self.fb.ins().call_indirect(sig, target, &passed);
        let r = self.fb.inst_results(call)[0];
        let failed = self.fb.ins().icmp_imm_s(IntCC::Equal, r, 0);
        self.fail_if(failed);
        self.fb.ins().jump(merge, &[r.into()]);

        self.fb.switch_to_block(through_b);
        self.fb.seal_block(through_b);
        let r = self.through_value(e);
        self.fb.ins().jump(merge, &[r.into()]);

        self.fb.switch_to_block(merge);
        self.fb.seal_block(merge);
        let r = self.fb.block_params(merge)[0];
        Ok(self.own(r))
    }

    fn through(&mut self, e: &Expr) -> Held {
        let r = self.through_value(e);
        self.own(r)
    }

    fn through_value(&mut self, e: &Expr) -> Value {
        let mut names: Vec<String> = mentioned_names(&[Stmt::ExprStmt(e.clone())])
            .into_iter()
            .filter(|n| self.locals.contains_key(n) || (self.imaginary && n == "i"))
            .collect();
        names.sort();
        let mut unit = None;
        let mut handles = Vec::with_capacity(names.len());
        for name in &names {
            let current = match self.locals.get(name) {
                Some(local) => self.fb.use_var(local.value),
                None => self.null(),
            };
            if self.imaginary && name == "i" {
                let (p, l) = self.text(name);
                let i = self.fallible("acord_dyn_imaginary", &[self.state, current, p, l]);
                self.live.push(i);
                unit = Some(i);
                handles.push(i);
            } else {
                handles.push(current);
            }
        }
        let at = self.pooled(e);
        let (p, l) = self.text(&names.join("\0"));
        let (ptr, n) = self.stored(&handles);
        let r = self.fallible("acord_dyn_through", &[self.state, at, p, l, ptr, n]);
        if let Some(i) = unit {
            self.release(Held { v: i, owned: true });
        }
        r
    }

    fn signature(&mut self, nparams: usize) -> SigRef {
        if let Some(&sig) = self.signatures.get(&nparams) {
            return sig;
        }
        let sig = self.fb.import_signature(signature_of(self.call_conv, self.ptr_type, nparams));
        self.signatures.insert(nparams, sig);
        sig
    }

    fn ident(&mut self, name: &str) -> Held {
        let local = self.locals.get(name).copied();
        if self.imaginary && name == "i" {
            let current = match local {
                Some(local) => self.fb.use_var(local.value),
                None => self.null(),
            };
            let (p, l) = self.text(name);
            let r = self.fallible("acord_dyn_imaginary", &[self.state, current, p, l]);
            return self.own(r);
        }
        match local {
            Some(local) if self.bound.contains(name) => Held { v: self.fb.use_var(local.value), owned: false },
            Some(local) => {
                let h = self.fb.use_var(local.value);
                let (p, l) = self.text(name);
                let r = self.fallible("acord_dyn_read", &[self.state, h, p, l]);
                self.own(r)
            }
            None => {
                let (p, l) = self.text(name);
                let r = self.fallible("acord_dyn_ident", &[self.state, p, l]);
                self.own(r)
            }
        }
    }

    fn binary(&mut self, sym: &str, op: Option<Op>, a: &Expr, b: &Expr) -> Result<Held, String> {
        let a = self.expr(a)?;
        let b = self.expr(b)?;
        let r = match op {
            Some(op) => {
                let code = self.fb.ins().iconst(I64, op_code(op));
                self.fallible(sym, &[self.state, code, a.v, b.v])
            }
            None => self.fallible(sym, &[self.state, a.v, b.v]),
        };
        self.release(b);
        self.release(a);
        Ok(self.own(r))
    }

    fn short_circuit(&mut self, op: Op, a: &Expr, b: &Expr) -> Result<Held, String> {
        let t = self.truth(a)?;
        let rhs = self.fb.create_block();
        let decided = self.fb.create_block();
        let merge = self.fb.create_block();
        self.fb.append_block_param(merge, I64);
        match op {
            Op::And => self.fb.ins().brif(t, rhs, &[], decided, &[]),
            _ => self.fb.ins().brif(t, decided, &[], rhs, &[]),
        };

        self.fb.switch_to_block(decided);
        self.fb.seal_block(decided);
        let known = self.fb.ins().iconst(I64, (op == Op::Or) as i64);
        let r = self.call_rt("acord_dyn_bool", &[known]);
        self.fb.ins().jump(merge, &[r.into()]);

        self.fb.switch_to_block(rhs);
        self.fb.seal_block(rhs);
        let tb = self.truth(b)?;
        let r = self.call_rt("acord_dyn_bool", &[tb]);
        self.fb.ins().jump(merge, &[r.into()]);

        self.fb.switch_to_block(merge);
        self.fb.seal_block(merge);
        let v = self.fb.block_params(merge)[0];
        Ok(self.own(v))
    }
}
