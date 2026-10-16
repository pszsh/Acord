use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::limits::Limits;
use acord_core::interp::{typed_higher, Expr, Op, Stmt, TypedHigher};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::Ieee64;
use cranelift_codegen::ir::{
    types, AbiParam, Block, BlockArg, FuncRef, InstBuilder, MemFlagsData, Signature, StackSlot, StackSlotData,
    StackSlotKind, UserFuncName, Value,
};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Linkage, Module};

use acord_core::interp::powi::integer_exponent;

use super::accumulate::{Function, ACC};
use bounds::{assigned_names, meet, range_ends, steps_every_pass, Bounds, Interval};
use super::batch::Batch;
use super::imports::Imports;
use super::callrt::{
    CALL_DEPTH, DEPTH_OFFSET, DIVISION_BY_ZERO, EMPTY_AVG, EMPTY_MAX, EMPTY_MIN, LOOP_EXCEEDED, PAST_EXACT_OFFSET, RANGE_TOO_LARGE, STATUS_OFFSET,
};
use super::cut::{FrameShape, FrameSpec, Owner, Site};
use super::integral::{exponent_literal, whole_literal, Integrality, EXACT_INT_LIMIT};
use super::resolve::{is_empty_array, Kind, LayoutRegistry};

mod arrays;
mod bounds;
mod higher;
mod select;
mod sites;
mod text;
mod whole;

use arrays::{indexed_by, is_array, is_buffer, is_hidden, movable, Span};
pub(crate) use arrays::lent_params;

pub const F64: types::Type = types::F64;

pub const EXACT_DIV: &str = "exact$div";

pub const SLOT: i32 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Width {
    Float,
    Narrow,
    Wide,
}

impl Width {
    pub fn int_type(self) -> types::Type {
        match self {
            Width::Wide => types::I128,
            Width::Float | Width::Narrow => types::I64,
        }
    }
}

pub const LIBM: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "cbrt", "log", "log10", "round", "atan2", "hypot",
    "pow", "fmod",
];
const TWO_ARG_LIBM: &[&str] = &["atan2", "hypot", "pow", "fmod"];

pub fn cl_type(k: Kind) -> types::Type {
    match k {
        Kind::Num | Kind::Bool | Kind::Unit => F64,
        Kind::Int
        | Kind::Str
        | Kind::NumArray
        | Kind::IntArray
        | Kind::StrArray
        | Kind::BoolArray
        | Kind::Handle
        | Kind::Struct(_)
        | Kind::Array(_)
        | Kind::Tuple(_) => types::I64,
    }
}

pub fn signature_with(module: &JITModule, params: &[Kind], ret: Kind, depth: bool) -> Signature {
    let mut sig = module.make_signature();
    sig.params.push(AbiParam::new(module.target_config().pointer_type()));
    if depth {
        sig.params.push(AbiParam::new(types::I64));
    }
    for &k in params {
        sig.params.push(AbiParam::new(cl_type(k)));
    }
    sig.returns.push(AbiParam::new(cl_type(ret)));
    sig.returns.push(AbiParam::new(types::I64));
    sig
}

pub fn buffered_signature(module: &JITModule) -> Signature {
    let pt = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    sig.params.push(AbiParam::new(pt));
    sig.params.push(AbiParam::new(pt));
    sig.returns.push(AbiParam::new(types::I64));
    sig
}

pub fn entry_signature(module: &JITModule) -> Signature {
    let pt = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    sig.params.push(AbiParam::new(pt));
    sig.params.push(AbiParam::new(pt));
    sig.returns.push(AbiParam::new(types::I64));
    sig
}

pub struct Lent<'a> {
    pub params: &'a [bool],
    pub release: FuncId,
}

#[allow(clippy::too_many_arguments)]
pub fn define_entry(
    module: &mut JITModule,
    target: FuncId,
    entry: FuncId,
    params: &[types::Type],
    ret: types::Type,
    depth: bool,
    lent: Option<Lent>,
    batch: &mut Batch,
) -> Result<(), String> {
    let frontend_config = module.target_config();
    let mut ctx = module.make_context();
    ctx.func.signature = entry_signature(module);
    ctx.func.name = UserFuncName::user(0, entry.as_u32());
    {
        let mut fbctx = FunctionBuilderContext::new();
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
        let block = fb.create_block();
        fb.append_block_params_for_function_params(block);
        fb.switch_to_block(block);
        fb.seal_block(block);
        let state = fb.block_params(block)[0];
        let args = fb.block_params(block)[1];
        let callee = module.declare_func_in_func(target, fb.func);
        let mut call_args = vec![state];
        if depth {
            call_args.push(fb.ins().load(types::I64, MemFlagsData::trusted(), state, DEPTH_OFFSET));
        }
        for (i, &param) in params.iter().enumerate() {
            call_args.push(fb.ins().load(param, MemFlagsData::trusted(), args, (i * 8) as i32));
        }
        let call = fb.ins().call(callee, &call_args);
        let result = fb.inst_results(call)[0];
        if let Some(lent) = lent {
            let release = module.declare_func_in_func(lent.release, fb.func);
            let given = &call_args[call_args.len() - params.len()..];
            for (&handle, _) in given.iter().zip(lent.params).filter(|(_, lent)| **lent) {
                fb.ins().call(release, &[handle]);
            }
        }
        let bits = match ret {
            F64 => fb.ins().bitcast(types::I64, MemFlagsData::new(), result),
            _ => result,
        };
        fb.ins().return_(&[bits]);
        fb.finalize(frontend_config);
    }
    batch.push(module, entry, ctx.func, None)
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
        .chain(super::structrt::symbols())
        .chain(super::mathrt::symbols())
        .chain(super::callrt::symbols())
        .chain(super::dynrt::symbols())
        .chain(super::widert::symbols())
        .chain(super::engine::resume_symbols())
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
    pub crate_flat_ids: &'a HashMap<String, FuncId>,
    pub fn_ret: &'a HashMap<String, Kind>,
    pub typed: &'a HashSet<String>,
    pub lent: &'a HashMap<String, Vec<bool>>,
    pub layouts: &'a RefCell<LayoutRegistry>,
    pub integral: &'a Integrality,
    pub disasm: Option<&'a RefCell<Vec<(String, String)>>>,
    pub limits: Limits,
    pub fn_params: Option<&'a HashMap<String, Vec<Kind>>>,
    pub owners: Option<&'a HashMap<String, Rc<Owner>>>,
    pub sites: Option<&'a RefCell<Vec<Rc<Site>>>>,
    pub spill_room: Option<usize>,
}

pub struct FnPlan<'a> {
    pub name: &'a str,
    pub of: &'a str,
    pub var_kinds: &'a HashMap<String, Kind>,
    pub ret_kind: Kind,
    pub params: &'a [String],
    pub body: &'a [Stmt],
    pub width: Width,
    pub buffered: bool,
    pub counts_depth: bool,
    pub owner: Option<&'a Rc<Owner>>,
    pub accumulates: Option<Op>,
}

impl FnPlan<'_> {
    pub fn param_kinds(&self) -> Vec<Kind> {
        self.params.iter().map(|p| self.var_kinds.get(p).copied().unwrap_or(Kind::Num)).collect()
    }

    pub fn signature(&self, module: &JITModule, depth: bool) -> Signature {
        match self.buffered {
            true => buffered_signature(module),
            false => signature_with(module, &self.param_kinds(), self.ret_kind, depth),
        }
    }
}

pub fn lower_function(
    module: &mut JITModule,
    ctx: &LowerCtx,
    plan: &FnPlan,
    id: FuncId,
    batch: &mut Batch,
) -> Result<(), String> {
    let sig = plan.signature(module, ctx.limits.call_depth.is_some());
    let mut fctx = module.make_context();
    fctx.func.signature = sig.clone();
    fctx.func.name = UserFuncName::user(0, id.as_u32());

    let pushed = lower_body(module, ctx, plan, &mut fctx).and_then(|()| {
        let label = ctx.disasm.map(|_| match plan.width {
            Width::Float => plan.name.to_string(),
            Width::Narrow => format!("{} as i64", plan.name),
            Width::Wide => format!("{} as i128", plan.name),
        });
        batch.push(module, id, fctx.func, label)
    });
    if pushed.is_err() {
        emit_stub(module, id, sig, batch);
    }
    pushed
}

fn emit_stub(module: &mut JITModule, id: FuncId, sig: Signature, batch: &mut Batch) {
    let returns: Vec<types::Type> = sig.returns.iter().map(|r| r.value_type).collect();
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
        let zeros: Vec<Value> = returns
            .iter()
            .map(|&ty| match ty {
                F64 => fb.ins().f64const(Ieee64::with_float(0.0)),
                other => fb.ins().iconst(other, 0),
            })
            .collect();
        fb.ins().return_(&zeros);
        fb.finalize(frontend_config);
    }
    let _ = batch.push(module, id, ctx.func, None);
}

fn lower_body(
    module: &mut JITModule,
    ctx: &LowerCtx,
    plan: &FnPlan,
    fctx: &mut Context,
) -> Result<(), String> {
    let frontend_config = module.target_config();
    let ptr_type = frontend_config.pointer_type();
    let mut fbctx = FunctionBuilderContext::new();
    let mut fb = FunctionBuilder::new(&mut fctx.func, &mut fbctx);
    let entry = fb.create_block();
    fb.append_block_params_for_function_params(entry);
    fb.switch_to_block(entry);
    fb.seal_block(entry);

    let exit = fb.create_block();
    let fail_exit = fb.create_block();
    fb.set_cold_block(fail_exit);
    fb.append_block_param(fail_exit, types::I64);
    fb.append_block_param(fail_exit, F64);
    fb.append_block_param(fail_exit, F64);
    let state = fb.block_params(entry)[0];
    let result = plan.buffered.then(|| fb.block_params(entry)[1]);
    let retval = fb.declare_var(match plan.ret_kind {
        Kind::Int => plan.width.int_type(),
        other => cl_type(other),
    });
    let mut lower = Lower {
        fb,
        state,
        fail_exit,
        fails: false,
        limits: ctx.limits,
        vars: HashMap::new(),
        integral: ctx.integral,
        fn_name: plan.of,
        fn_params: plan.params,
        var_kinds: plan.var_kinds,
        fn_ret: ctx.fn_ret,
        typed: ctx.typed,
        fn_lent: ctx.lent,
        own_lent: HashSet::new(),
        layouts: ctx.layouts,
        imports: Imports::new(module),
        user_ids: ctx.fn_ids,
        libm_ids: ctx.libm,
        rt_ids: ctx.rt,
        crate_ids: ctx.crate_ids,
        crate_flat_ids: ctx.crate_flat_ids,
        ptr_type,
        ret_kind: plan.ret_kind,
        exit,
        retval,
        terminated: false,
        width: plan.width,
        result,
        depth: None,
        counts_depth: plan.counts_depth,
        accumulates: plan.accumulates,
        top: None,
        bounds: Bounds::new(),
        returning: None,
        path: Vec::new(),
        frames: Vec::new(),
        owner: plan.owner.cloned(),
        sites: ctx.sites,
        owners: ctx.owners,
        fn_param_kinds: ctx.fn_params,
        spill_room: ctx.spill_room,
        spans: HashMap::new(),
        hidden: HashMap::new(),
        assigned: HashSet::new(),
        unique: HashSet::new(),
        moving: HashSet::new(),
        bound: HashMap::new(),
        cut_at: None,
        unchecked: HashSet::new(),
        steady: HashSet::new(),
        texts: HashMap::new(),
        known: Known::default(),
    };
    lower.fb.switch_to_block(entry);
    lower.run(entry, plan.params, plan.body)?;
    lower.fb.finalize(frontend_config);
    Ok(())
}

struct Lower<'a, 'b> {
    fb: FunctionBuilder<'a>,
    state: Value,
    fail_exit: Block,
    fails: bool,
    limits: Limits,
    vars: HashMap<String, Variable>,
    integral: &'b Integrality,
    fn_name: &'b str,
    fn_params: &'b [String],
    var_kinds: &'b HashMap<String, Kind>,
    fn_ret: &'b HashMap<String, Kind>,
    typed: &'b HashSet<String>,
    fn_lent: &'b HashMap<String, Vec<bool>>,
    own_lent: HashSet<String>,
    layouts: &'b RefCell<LayoutRegistry>,
    imports: Imports<'b>,
    user_ids: &'b HashMap<String, FuncId>,
    libm_ids: &'b HashMap<&'static str, FuncId>,
    rt_ids: &'b HashMap<&'static str, FuncId>,
    crate_ids: &'b HashMap<String, FuncId>,
    crate_flat_ids: &'b HashMap<String, FuncId>,
    ptr_type: types::Type,
    ret_kind: Kind,
    exit: Block,
    retval: Variable,
    terminated: bool,
    width: Width,
    result: Option<Value>,
    depth: Option<Variable>,
    counts_depth: bool,
    accumulates: Option<Op>,
    top: Option<Block>,
    bounds: Bounds,
    returning: Option<(Block, Variable, Kind)>,
    path: Vec<usize>,
    frames: Vec<Frame>,
    owner: Option<Rc<Owner>>,
    sites: Option<&'b RefCell<Vec<Rc<Site>>>>,
    owners: Option<&'b HashMap<String, Rc<Owner>>>,
    fn_param_kinds: Option<&'b HashMap<String, Vec<Kind>>>,
    spill_room: Option<usize>,
    spans: HashMap<String, Span>,
    hidden: HashMap<String, Kind>,
    assigned: HashSet<String>,
    unique: HashSet<String>,
    moving: HashSet<String>,
    bound: HashMap<String, Kind>,
    cut_at: Option<CutAt>,
    unchecked: HashSet<(String, String)>,
    steady: HashSet<String>,
    texts: HashMap<String, String>,
    known: Known,
}

#[derive(Clone, Default)]
struct Known {
    positions: HashMap<(Value, Value), Value>,
    results: HashMap<(Op, Value, Value), Value>,
    lengths: HashMap<Value, Value>,
}

struct Version<'e> {
    index: String,
    bound: &'e Expr,
    arrays: Vec<String>,
    bounded: bool,
    calls: bool,
}

fn expr_calls(e: &Expr, typed: &HashSet<String>) -> bool {
    let any = |items: &[Expr]| items.iter().any(|x| expr_calls(x, typed));
    match e {
        Expr::Call(name, args) => typed.contains(name) || any(args),
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            expr_calls(a, typed) || expr_calls(b, typed)
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => expr_calls(a, typed),
        Expr::Array(items) => any(items),
        Expr::Path { args: Some(args), .. } => any(args),
        Expr::Struct(fields) => fields.iter().any(|(_, v)| expr_calls(v, typed)),
        _ => false,
    }
}

fn body_calls(body: &[Stmt], typed: &HashSet<String>) -> bool {
    body.iter().any(|s| match s {
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => expr_calls(e, typed),
        Stmt::PathAssign(target, e) => expr_calls(target, typed) || expr_calls(e, typed),
        Stmt::While(c, inner) | Stmt::ForLoop(_, c, inner) => expr_calls(c, typed) || body_calls(inner, typed),
        Stmt::IfElse(c, then, els) => {
            expr_calls(c, typed) || body_calls(then, typed) || els.as_ref().is_some_and(|e| body_calls(e, typed))
        }
        _ => false,
    })
}

struct CutAt {
    path: Vec<usize>,
    frames: usize,
    vars: HashMap<String, Variable>,
}

#[derive(Clone, Copy)]
struct Frame {
    var_kind: Kind,
    shape: LiveShape,
    before: Option<Value>,
}

#[derive(Clone, Copy)]
enum LiveShape {
    Range { counter: Variable, kind: Kind, hi: Value },
    Array { items: Value, kind: Kind, idx: Variable },
}

fn as_resolved(kind: Kind) -> Kind {
    match kind {
        Kind::Int => Kind::Num,
        Kind::IntArray => Kind::NumArray,
        other => other,
    }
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
        let kind = self.kind_of(name);
        let v = self.fb.declare_var(self.ty(kind));
        self.vars.insert(name.to_string(), v);
        v
    }

    fn f64c(&mut self, n: f64) -> Value {
        self.fb.ins().f64const(Ieee64::with_float(n))
    }

    fn run(&mut self, entry: Block, params: &[String], body: &[Stmt]) -> Result<(), String> {
        let passed = usize::from(self.limits.call_depth.is_some() && self.result.is_none());
        if self.limits.call_depth.is_some() {
            let incoming = match passed {
                1 => self.fb.block_params(entry)[1],
                _ => self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, DEPTH_OFFSET),
            };
            let depth = self.fb.declare_var(types::I64);
            self.fb.def_var(depth, incoming);
            self.depth = Some(depth);
        }
        let args: Vec<Value> = self.fb.block_params(entry)[1 + passed..].to_vec();
        for (i, p) in params.iter().enumerate() {
            let kind = self.kind_of(p);
            let v = self.fb.declare_var(self.ty(kind));
            let bound = match self.result {
                Some(buffer) => self.load_slot(buffer, i, kind),
                None => args[i],
            };
            self.fb.def_var(v, bound);
            self.vars.insert(p.clone(), v);
        }
        if self.result.is_none() {
            let kinds: Vec<Kind> = params.iter().map(|p| self.kind_of(p)).collect();
            let lent = arrays::lent_params(params, &kinds, body);
            self.own_lent = params.iter().zip(lent).filter(|(_, l)| *l).map(|(p, _)| p.clone()).collect();
        }
        self.declare_arrays(params, body);
        let init = self.zero_of(self.ret_kind);
        self.fb.def_var(self.retval, init);

        if self.tracks_depth()
            && let Some(limit) = self.limits.call_depth
        {
            self.enter_depth(limit as i64);
        }
        if let Some(op) = self.accumulates {
            self.begin_accumulating(op);
        }

        self.lower_seq_tail(body)?;
        if let Some(top) = self.top {
            self.fb.seal_block(top);
        }
        if !self.terminated {
            self.fb.ins().jump(self.exit, &[]);
        }
        self.fb.switch_to_block(self.exit);
        self.fb.seal_block(self.exit);
        self.release_all();
        let rv = self.fb.use_var(self.retval);
        let none = self.fb.ins().iconst(types::I64, 0);
        self.finish(rv, none);

        if self.fails {
            self.fb.switch_to_block(self.fail_exit);
            self.fb.seal_block(self.fail_exit);
            let [code, a, b] = self.fb.block_params(self.fail_exit) else { unreachable!("the failure exit takes a code and two operands") };
            let (code, a, b) = (*code, *a, *b);
            self.release_all();
            let _ = self.call_rt("acord_fail", &[self.state, code, a, b]);
            let nothing = self.zero_of(self.ret_kind);
            let failed = self.fb.ins().iconst(types::I64, 1);
            self.finish(nothing, failed);
        }
        Ok(())
    }

    fn tracks_depth(&self) -> bool {
        self.counts_depth
    }

    fn finish(&mut self, value: Value, failed: Value) {
        match self.result {
            Some(buffer) => {
                self.fb.ins().store(MemFlagsData::trusted(), value, buffer, 0);
                let done = self.fb.ins().iconst(types::I64, 0);
                self.fb.ins().return_(&[done]);
            }
            None => {
                self.fb.ins().return_(&[value, failed]);
            }
        }
    }

    fn kind_of(&self, name: &str) -> Kind {
        self.bound
            .get(name)
            .or_else(|| self.var_kinds.get(name))
            .or_else(|| self.hidden.get(name))
            .copied()
            .unwrap_or(Kind::Num)
    }

    fn ty(&self, kind: Kind) -> types::Type {
        match kind {
            Kind::Int => self.width.int_type(),
            other => cl_type(other),
        }
    }

    fn load_slot(&mut self, buffer: Value, index: usize, kind: Kind) -> Value {
        let ty = self.ty(kind);
        self.fb.ins().load(ty, MemFlagsData::trusted(), buffer, index as i32 * SLOT)
    }

    fn zero_of(&mut self, kind: Kind) -> Value {
        match self.ty(kind) {
            F64 => self.f64c(0.0),
            types::I128 => {
                let zero = self.fb.ins().iconst(types::I64, 0);
                self.fb.ins().sextend(types::I128, zero)
            }
            other => self.fb.ins().iconst(other, 0),
        }
    }

    fn current_depth(&mut self) -> Option<Value> {
        self.depth.map(|depth| self.fb.use_var(depth))
    }

    fn enter_depth(&mut self, limit: i64) {
        let depth = self.depth.expect("a function under a depth limit carries its depth");
        let held = self.fb.use_var(depth);
        let next = self.fb.ins().iadd_imm_s(held, 1);
        self.fb.def_var(depth, next);
        let within = self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit);
        let zero = self.f64c(0.0);
        self.guard(within, CALL_DEPTH, zero, zero);
    }

    fn leave_depth(&mut self) {
        let depth = self.depth.expect("a function under a depth limit carries its depth");
        let held = self.fb.use_var(depth);
        let back = self.fb.ins().iadd_imm_s(held, -1);
        self.fb.def_var(depth, back);
    }

    fn begin_accumulating(&mut self, op: Op) {
        let acc = self.var_for(ACC);
        let identity = self.int_const(if op == Op::Mul { 1 } else { 0 });
        self.fb.def_var(acc, identity);
        let top = self.fb.create_block();
        self.fb.ins().jump(top, &[]);
        self.fb.switch_to_block(top);
        self.top = Some(top);
    }

    fn loop_back(&mut self, e: &Expr) -> Result<bool, String> {
        let (Some(top), Some(op), None) = (self.top, self.accumulates, self.returning) else { return Ok(false) };
        let function = Function { name: self.fn_name, params: self.fn_params, kinds: self.var_kinds };
        let Some(looping) = function.looping(e, op) else { return Ok(false) };
        let (operand, _) = self.lower_expr(looping.operand)?;
        let mut next = Vec::with_capacity(looping.args.len());
        for (a, p) in looping.args.iter().zip(self.fn_params) {
            let (v, k) = self.lower_expr(a)?;
            let want = self.kind_of(p);
            next.push(self.argument(v, k, want)?);
        }
        let acc = self.vars[ACC];
        let held = self.fb.use_var(acc);
        let grown = self.checked(op, held, operand);
        if self.tracks_depth()
            && let Some(limit) = self.limits.call_depth
        {
            self.enter_depth(limit as i64);
        }
        self.fb.def_var(acc, grown);
        for (p, v) in self.fn_params.iter().zip(next) {
            let var = self.vars[p];
            self.fb.def_var(var, v);
        }
        self.fb.ins().jump(top, &[]);
        self.terminated = true;
        Ok(true)
    }

    fn publish_depth(&mut self) {
        if let Some(depth) = self.current_depth() {
            self.fb.ins().store(MemFlagsData::trusted(), depth, self.state, DEPTH_OFFSET);
        }
    }

    fn loop_counter(&mut self) -> Option<(Variable, usize)> {
        let max = self.limits.iterations?;
        let left = self.fb.declare_var(types::I64);
        let all = self.fb.ins().iconst(types::I64, max as i64);
        self.fb.def_var(left, all);
        Some((left, max))
    }

    fn count_iteration(&mut self, counter: Option<(Variable, usize)>) {
        let Some((left, max)) = counter else { return };
        let remaining = self.fb.use_var(left);
        let limit = self.f64c(max as f64);
        let zero = self.f64c(0.0);
        self.guard(remaining, LOOP_EXCEEDED, limit, zero);
        let fewer = self.fb.ins().iadd_imm_s(remaining, -1);
        self.fb.def_var(left, fewer);
    }

    pub(super) fn check_range_size(&mut self, lo: Value, hi: Value) {
        let Some(max) = self.limits.iterations else { return };
        let span = self.fb.ins().fsub(hi, lo);
        let zero = self.f64c(0.0);
        let elements = self.fb.ins().fmax(span, zero);
        let limit = self.f64c(max as f64);
        let within = self.fb.ins().fcmp(FloatCC::LessThanOrEqual, elements, limit);
        self.guard(within, RANGE_TOO_LARGE, elements, zero);
    }

    fn guard(&mut self, ok: Value, code: i64, a: Value, b: Value) {
        let fail_b = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.set_cold_block(fail_b);
        self.fb.ins().brif(ok, cont, &[], fail_b, &[]);
        self.fb.switch_to_block(fail_b);
        self.fb.seal_block(fail_b);
        let code = self.fb.ins().iconst(types::I64, code);
        self.fb.ins().jump(self.fail_exit, &[code.into(), a.into(), b.into()]);
        self.fails = true;
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    fn recorded(&mut self) -> [BlockArg; 3] {
        let none = self.fb.ins().iconst(types::I64, 0);
        let zero = self.f64c(0.0);
        [none.into(), zero.into(), zero.into()]
    }

    fn propagate_failure(&mut self, failed: Value) {
        let cont = self.fb.create_block();
        let recorded = self.recorded();
        self.fb.ins().brif(failed, self.fail_exit, &recorded, cont, &[]);
        self.fails = true;
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    fn lower_seq(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        for (i, s) in stmts.iter().enumerate() {
            if self.terminated {
                break;
            }
            self.path.push(i);
            self.lower_stmt(s)?;
            self.path.pop();
        }
        Ok(())
    }

    fn lower_seq_tail(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        if let Some((last, prefix)) = stmts.split_last() {
            self.lower_seq(prefix)?;
            if !self.terminated {
                self.path.push(prefix.len());
                self.lower_tail(last)?;
                self.path.pop();
            }
        }
        Ok(())
    }

    fn resolved_kinds(&self) -> HashMap<String, Kind> {
        self.var_kinds.iter().map(|(name, &kind)| (name.clone(), as_resolved(kind))).collect()
    }

    fn region<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let known = self.known.clone();
        let out = f(self);
        self.known = known;
        out
    }

    fn within<T>(&mut self, branch: usize, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        self.path.push(branch);
        let out = f(self)?;
        self.path.pop();
        Ok(out)
    }

    fn coerce(&mut self, v: Value, from: Kind, to: Kind) -> Result<Value, String> {
        match (from, to) {
            (Kind::Int, Kind::Int) => Ok(v),
            (Kind::Int, _) => Ok(self.float_of(v)),
            (_, Kind::Int) => Err(format!("a {from:?} value meets a whole variable")),
            _ => Ok(v),
        }
    }

    fn set_return(&mut self, e: &Expr) -> Result<(), String> {
        let (slot, kind) = match self.returning {
            Some((_, slot, kind)) => (slot, kind),
            None => (self.retval, self.ret_kind),
        };
        let (v, k) = match is_buffer(kind) {
            true if is_empty_array(e) => {
                (self.empty_array(), kind)
            }
            true => {
                let held: Vec<&str> = self.spans.keys().filter(|n| !is_hidden(n)).map(String::as_str).collect();
                self.moving = movable(e, &held);
                let owned = self.owned_array(e);
                self.moving.clear();
                let (v, k) = owned?;
                (self.fit_array(v, k, kind)?, kind)
            }
            false => self.lower_expr(e)?,
        };
        let v = self.coerce(v, k, kind)?;
        self.fb.def_var(slot, v);
        Ok(())
    }

    fn lower_tail(&mut self, s: &Stmt) -> Result<(), String> {
        match s {
            Stmt::ExprStmt(e) => match self.loop_back(e)? {
                true => Ok(()),
                false => self.set_return(e),
            },
            Stmt::IfElse(c, then, els @ Some(_)) => self.lower_if(c, then, els, true),
            _ => self.lower_stmt(s),
        }
    }

    fn lower_stmt(&mut self, s: &Stmt) -> Result<(), String> {
        match s {
            Stmt::Let(name, ann, e) => {
                if ann.is_some() {
                    return Err("typed let is not lowered".into());
                }
                self.bind(name, e)?;
            }
            Stmt::Assign(name, e) => self.bind(name, e)?,
            Stmt::Return(e) => {
                if self.loop_back(e)? {
                    return Ok(());
                }
                self.set_return(e)?;
                let target = self.returning.map_or(self.exit, |(done, _, _)| done);
                self.fb.ins().jump(target, &[]);
                self.terminated = true;
            }
            Stmt::ExprStmt(e) => {
                let (v, k) = self.lower_expr(e)?;
                if is_buffer(k) && !matches!(e, Expr::Ident(_)) {
                    self.release(v);
                }
            }
            Stmt::IfElse(c, then, els) => self.lower_if(c, then, els, false)?,
            Stmt::While(c, body) => self.lower_while(c, body)?,
            Stmt::ForLoop(var, iter, body) => self.lower_for(var, iter, body)?,
            Stmt::PathAssign(Expr::Index(root, at), e) => {
                let Expr::Ident(name) = &**root else {
                    return Err("only an element of a named array is assigned".to_string());
                };
                self.write_element(name, at, e)?;
            }
            other => return Err(format!("unsupported statement in lowering: {other:?}")),
        }
        Ok(())
    }

    fn bind(&mut self, name: &str, e: &Expr) -> Result<(), String> {
        self.unchecked.retain(|(a, i)| a != name && i != name);
        if is_buffer(self.kind_of(name)) {
            return self.bind_array(name, e);
        }
        let (val, k) = self.lower_expr(e)?;
        let val = self.coerce(val, k, self.kind_of(name))?;
        let v = self.var_for(name);
        self.fb.def_var(v, val);
        self.learn(name, e);
        Ok(())
    }

    fn lower_if(
        &mut self,
        cond: &Expr,
        then: &[Stmt],
        els: &Option<Vec<Stmt>>,
        tail: bool,
    ) -> Result<(), String> {
        if !tail && self.width != Width::Float && self.select_if(cond, then, els)? {
            return Ok(());
        }
        self.lower_branches(cond, then, els, tail)
    }

    fn lower_branches(&mut self, cond: &Expr, then: &[Stmt], els: &Option<Vec<Stmt>>, tail: bool) -> Result<(), String> {
        let before = self.bounds.clone();
        let assigned = self.assigned.clone();
        let unique = self.unique.clone();
        let then_b = self.fb.create_block();
        let else_b = self.fb.create_block();
        let merge_b = self.fb.create_block();
        self.branch(cond, then_b, else_b)?;

        self.fb.switch_to_block(then_b);
        self.fb.seal_block(then_b);
        self.terminated = false;
        self.bounds = before.clone();
        self.assume(self.facts_when(cond, true));
        self.region(|l| l.within(0, |l| if tail { l.lower_seq_tail(then) } else { l.lower_seq(then) }))?;
        if !self.terminated {
            self.fb.ins().jump(merge_b, &[]);
        }
        let then_term = self.terminated;
        let then_bounds = std::mem::take(&mut self.bounds);
        let then_assigned = std::mem::replace(&mut self.assigned, assigned.clone());
        let then_unique = std::mem::replace(&mut self.unique, unique.clone());

        self.fb.switch_to_block(else_b);
        self.fb.seal_block(else_b);
        self.terminated = false;
        self.bounds = before.clone();
        self.assume(self.facts_when(cond, false));
        if let Some(e) = els {
            self.region(|l| l.within(1, |l| if tail { l.lower_seq_tail(e) } else { l.lower_seq(e) }))?;
        }
        if !self.terminated {
            self.fb.ins().jump(merge_b, &[]);
        }
        let else_term = self.terminated;
        let else_bounds = std::mem::take(&mut self.bounds);
        let else_assigned = std::mem::take(&mut self.assigned);
        let else_unique = std::mem::take(&mut self.unique);
        self.bounds = match (then_term, else_term) {
            (false, false) => meet(&then_bounds, &else_bounds),
            (true, false) => else_bounds,
            (false, true) => then_bounds,
            (true, true) => before,
        };
        self.assigned = match (then_term, else_term) {
            (false, false) => then_assigned.intersection(&else_assigned).cloned().collect(),
            (true, false) => else_assigned,
            (false, true) => then_assigned,
            (true, true) => assigned,
        };
        self.unique = match (then_term, else_term) {
            (false, false) => then_unique.intersection(&else_unique).cloned().collect(),
            (true, false) => else_unique,
            (false, true) => then_unique,
            (true, true) => unique,
        };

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

    fn forget_moved(&mut self, body: &[Stmt]) {
        let moved = assigned_names(body);
        self.unchecked.retain(|(a, i)| !moved.contains(a.as_str()) && !moved.contains(i.as_str()));
    }

    fn lower_while(&mut self, cond: &Expr, body: &[Stmt]) -> Result<(), String> {
        self.forget_moved(body);
        let assigned = self.assigned.clone();
        let unique = self.unique_through(body);
        self.unique = unique.clone();
        let ran = match self.versioned(cond, body) {
            Some(version) => self.lower_versioned(cond, body, version),
            None => self.lower_while_body(cond, body, true),
        };
        self.assigned = assigned;
        self.unique = unique;
        ran
    }

    fn versioned<'e>(&self, cond: &'e Expr, body: &[Stmt]) -> Option<Version<'e>> {
        if self.width == Width::Wide {
            return None;
        }
        let counted = match cond {
            Expr::BinOp(Op::And, left, _) => &**left,
            _ => cond,
        };
        let Expr::BinOp(Op::Lt, counter, bound) = counted else { return None };
        let Expr::Ident(index) = &**counter else { return None };
        let assigned = assigned_names(body);
        if !self.steady_bound(bound, &assigned) || !matches!(self.kind_of(index), Kind::Num | Kind::Int) || !self.nonnegative_through(index, body) {
            return None;
        }
        let mut arrays: Vec<String> = Vec::new();
        indexed_by(body, index, &mut arrays);
        arrays.retain(|a| is_array(self.kind_of(a)) && !matches!(self.kind_of(a), Kind::Tuple(_)) && !assigned.contains(a.as_str()));
        arrays.sort();
        arrays.dedup();
        let bounded = self.limits.iterations.is_some_and(|max| match &**bound {
            Expr::Num(n) => *n <= max as f64,
            _ => true,
        }) && steps_every_pass(index, body);
        let calls = body_calls(body, self.typed);
        (!arrays.is_empty() || bounded).then(|| Version { index: index.clone(), bound, arrays, bounded, calls })
    }

    fn steady_bound(&self, e: &Expr, assigned: &HashSet<&str>) -> bool {
        match e {
            Expr::Num(_) => true,
            Expr::Ident(n) => !assigned.contains(n.as_str()) && matches!(self.kind_of(n), Kind::Num | Kind::Int),
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => self.steady_bound(a, assigned) && self.steady_bound(b, assigned),
            Expr::Call(name, args) => match (name.as_str(), args.as_slice()) {
                ("len", [Expr::Ident(n)]) => !assigned.contains(n.as_str()) && is_buffer(self.kind_of(n)),
                _ => false,
            },
            _ => false,
        }
    }

    fn at_most(&mut self, most: Value, kind: Kind, limit: Value) -> Value {
        match kind {
            Kind::Int => self.fb.ins().icmp(IntCC::SignedLessThanOrEqual, most, limit),
            _ => {
                let limit = self.fb.ins().fcvt_from_sint(F64, limit);
                self.fb.ins().fcmp(FloatCC::LessThanOrEqual, most, limit)
            }
        }
    }

    fn prechecked(&mut self, version: &Version) -> Result<Option<Value>, String> {
        let (most, kind) = self.lower_expr(version.bound)?;
        let mut checks = Vec::new();
        for a in &version.arrays {
            self.array_var(a)?;
            let len = self.fb.use_var(self.spans[a].len);
            checks.push(self.at_most(most, kind, len));
        }
        if version.bounded && !matches!(version.bound, Expr::Num(_)) {
            let max = self.limits.iterations.expect("a bounded loop runs under an iteration limit");
            let max = self.fb.ins().iconst(types::I64, max as i64);
            checks.push(self.at_most(most, kind, max));
        }
        if version.calls
            && let Some(limit) = self.limits.call_depth.filter(|_| self.tracks_depth())
            && let Some(depth) = self.current_depth()
        {
            let next = self.fb.ins().iadd_imm_s(depth, 1);
            checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit as i64));
        }
        Ok(checks.into_iter().reduce(|all, check| self.fb.ins().band(all, check)))
    }

    fn lower_versioned(&mut self, cond: &Expr, body: &[Stmt], version: Version) -> Result<(), String> {
        let Some(fits) = self.prechecked(&version)? else {
            return self.lower_while_body(cond, body, false);
        };
        let fast = self.fb.create_block();
        let slow = self.fb.create_block();
        let joined = self.fb.create_block();
        self.fb.ins().brif(fits, fast, &[], slow, &[]);
        let before = (self.bounds.clone(), self.assigned.clone(), self.unique.clone());
        self.fb.switch_to_block(fast);
        self.fb.seal_block(fast);
        let outer = self.unchecked.clone();
        self.unchecked.extend(version.arrays.iter().map(|a| (a.clone(), version.index.clone())));
        let ran = self.region(|l| l.lower_while_body(cond, body, !version.bounded));
        self.unchecked = outer.clone();
        ran?;
        self.fb.ins().jump(joined, &[]);
        (self.bounds, self.assigned, self.unique) = before;
        self.fb.switch_to_block(slow);
        self.fb.seal_block(slow);
        self.region(|l| l.lower_while_body(cond, body, true))?;
        self.unchecked = outer;
        self.fb.ins().jump(joined, &[]);
        self.fb.switch_to_block(joined);
        self.fb.seal_block(joined);
        Ok(())
    }

    fn lower_while_body(&mut self, cond: &Expr, body: &[Stmt], counted: bool) -> Result<(), String> {
        let iterations = match counted {
            true => self.loop_counter(),
            false => None,
        };
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.branch(cond, body_b, after)?;

        let kept = self.kept_through(body);
        self.bounds = kept.clone();
        self.assume(self.facts_when(cond, true));
        self.fb.switch_to_block(body_b);
        self.count_iteration(iterations);
        self.terminated = false;
        self.within(0, |l| l.lower_seq(body))?;
        if !self.terminated {
            self.branch(cond, body_b, after)?;
        }
        self.fb.seal_block(body_b);
        self.bounds = kept;
        self.assume(self.facts_when(cond, false));

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    fn lower_for(&mut self, var: &str, iter: &Expr, body: &[Stmt]) -> Result<(), String> {
        let before = self.vars.get(var).copied().map(|v| (v, self.fb.use_var(v)));
        let outer = self.bounds.get(var).copied();
        self.forget_moved(body);
        let assigned = self.assigned.clone();
        let unique = self.unique_through(body);
        self.unique = unique.clone();
        let ran = self.lower_loop(var, iter, body, before.map(|(_, held)| held));
        self.assigned = assigned;
        self.unique = unique;
        ran?;
        match outer {
            Some(k) => self.bounds.insert(var.to_string(), k),
            None => self.bounds.remove(var),
        };
        match before {
            Some((v, held)) => self.fb.def_var(v, held),
            None => {
                self.vars.remove(var);
            }
        }
        Ok(())
    }

    fn lower_loop(&mut self, var: &str, iter: &Expr, body: &[Stmt], before: Option<Value>) -> Result<(), String> {
        let ends = range_ends(iter);
        let start = ends
            .map(|(from, to)| self.range_interval(from, to))
            .filter(|_| self.kind_of(var) == Kind::Int);
        match start {
            Some(k) => self.bounds.insert(var.to_string(), k),
            None => self.bounds.remove(var),
        };
        let mut outside = self.kept_through(body);
        let start = outside.remove(var);
        self.bounds = outside.clone();
        let ran = self.lower_loop_over(var, iter, ends, start, body, before);
        self.bounds = outside;
        ran
    }

    fn lower_loop_over(
        &mut self,
        var: &str,
        iter: &Expr,
        ends: Option<(&Expr, &Expr)>,
        start: Option<Interval>,
        body: &[Stmt],
        before: Option<Value>,
    ) -> Result<(), String> {
        match ends {
            Some((a, b)) => self.lower_for_range(var, a, b, start, body, before),
            None => self.lower_for_array(var, iter, body, before),
        }
    }

    fn whole(&mut self, v: Value) -> Value {
        let i = self.fb.ins().fcvt_to_sint_sat(types::I64, v);
        self.fb.ins().fcvt_from_sint(F64, i)
    }

    fn lower_for_range(
        &mut self,
        var: &str,
        a: &Expr,
        b: &Expr,
        start: Option<Interval>,
        body: &[Stmt],
        before: Option<Value>,
    ) -> Result<(), String> {
        let var_kind = self.kind_of(var);
        let (lo, hi) = match var_kind {
            Kind::Int => {
                let lo = self.lower_index_bound(a)?;
                let hi = self.lower_index_bound(b)?;
                let (flo, fhi) = (self.float_of(lo), self.float_of(hi));
                self.check_range_size(flo, fhi);
                (lo, hi)
            }
            _ => {
                let lo = self.lower_num(a)?;
                let hi = self.lower_num(b)?;
                let lo = self.whole(lo);
                let hi = self.whole(hi);
                self.check_range_size(lo, hi);
                (lo, hi)
            }
        };
        let counter = self.fb.declare_var(self.ty(var_kind));
        self.fb.def_var(counter, lo);
        let iv = self.var_for(var);

        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let cur = self.fb.use_var(counter);
        let c = match var_kind {
            Kind::Int => self.fb.ins().icmp(IntCC::SignedLessThan, cur, hi),
            _ => self.fb.ins().fcmp(FloatCC::LessThan, cur, hi),
        };
        self.fb.ins().brif(c, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        let cur = self.fb.use_var(counter);
        self.fb.def_var(iv, cur);
        if let Some(k) = start {
            self.bounds.insert(var.to_string(), k);
        }
        self.terminated = false;
        self.frames.push(Frame {
            var_kind,
            shape: LiveShape::Range { counter, kind: var_kind, hi },
            before,
        });
        self.within(0, |l| l.lower_seq(body))?;
        self.frames.pop();
        if !self.terminated {
            let cur = self.fb.use_var(counter);
            let next = match var_kind {
                Kind::Int => {
                    let one = self.int_const(1);
                    self.fb.ins().iadd(cur, one)
                }
                _ => {
                    let one = self.f64c(1.0);
                    self.fb.ins().fadd(cur, one)
                }
            };
            self.fb.def_var(counter, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    pub(super) fn lower_index_bound(&mut self, e: &Expr) -> Result<Value, String> {
        let (v, k) = self.lower_expr(e)?;
        match k {
            Kind::Int => Ok(v),
            Kind::Num => {
                let narrow = self.fb.ins().fcvt_to_sint_sat(types::I64, v);
                Ok(self.widen(narrow))
            }
            other => Err(format!("a range bound of {other:?} is not lowered")),
        }
    }

    fn lower_for_array(&mut self, var: &str, iter: &Expr, body: &[Stmt], before: Option<Value>) -> Result<(), String> {
        let (items, kind) = self.owned_array(iter)?;
        let elem_kind = self
            .element(kind)
            .filter(|&elem| !is_buffer(elem))
            .ok_or_else(|| format!("for-loop iterable is {kind:?}, not a range or an array of scalars"))?;
        let holder = arrays::holder_name(iter);
        self.hidden.insert(holder.clone(), kind);
        self.put_array(&holder, items);
        let span = self.spans[&holder];
        let (data, len) = (self.fb.use_var(span.data), self.fb.use_var(span.len));
        let idx = self.fb.declare_var(types::I64);
        let zero = self.fb.ins().iconst(types::I64, 0);
        self.fb.def_var(idx, zero);
        let elem = self.var_for(var);
        let iterations = self.loop_counter();

        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let cur = self.fb.use_var(idx);
        let c = self.fb.ins().icmp(IntCC::SignedLessThan, cur, len);
        self.fb.ins().brif(c, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        self.count_iteration(iterations);
        let cur = self.fb.use_var(idx);
        let x = self.load_element(data, cur, elem_kind);
        let x = self.coerce(x, elem_kind, self.kind_of(var))?;
        self.fb.def_var(elem, x);
        self.terminated = false;
        self.frames.push(Frame {
            var_kind: elem_kind,
            shape: LiveShape::Array { items, kind, idx },
            before,
        });
        self.within(0, |l| l.lower_seq(body))?;
        self.frames.pop();
        if !self.terminated {
            let cur = self.fb.use_var(idx);
            let next = self.fb.ins().iadd_imm_s(cur, 1);
            self.fb.def_var(idx, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        let held = self.handle(&holder);
        self.release(held);
        self.clear_array(&holder);
        self.terminated = false;
        Ok(())
    }

    fn fold_pow(&mut self, base: Value, exp: &Expr) -> Option<Value> {
        let Expr::Num(e) = exp else { return None };
        match *e {
            0.0 => Some(self.f64c(1.0)),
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

    fn branch(&mut self, cond: &Expr, yes: Block, no: Block) -> Result<(), String> {
        if let Expr::BinOp(op @ (Op::And | Op::Or), a, b) = cond {
            return self.branch_through(*op, a, b, yes, no);
        }
        if self.width != Width::Float && self.branch_divides(cond, yes, no)? {
            return Ok(());
        }
        let c = self.lower_cond(cond)?;
        self.fb.ins().brif(c, yes, &[], no, &[]);
        Ok(())
    }

    fn branch_through(&mut self, op: Op, a: &Expr, b: &Expr, yes: Block, no: Block) -> Result<(), String> {
        let next = self.fb.create_block();
        match op {
            Op::And => self.branch(a, next, no)?,
            _ => self.branch(a, yes, next)?,
        }
        self.fb.switch_to_block(next);
        self.fb.seal_block(next);
        self.right_of(op, a, |l| l.branch(b, yes, no))
    }

    fn right_of<T>(&mut self, op: Op, left: &Expr, right: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        let bounds = self.bounds.clone();
        let known = self.facts_when(left, op == Op::And);
        self.assume(known);
        let ran = self.region(right);
        self.bounds = bounds;
        ran
    }

    fn lower_cond(&mut self, e: &Expr) -> Result<Value, String> {
        let divides = match self.width {
            Width::Float => self.divides_evenly(e)?,
            Width::Narrow | Width::Wide => self.whole_divides(e)?,
        };
        if let Some(v) = divides {
            return Ok(v);
        }
        if let Expr::BinOp(op, a, b) = e && float_cc(op).is_some() {
            let (la, ka) = self.lower_expr(a)?;
            let (lb, kb) = self.lower_expr(b)?;
            if ka == Kind::Str || kb == Kind::Str {
                let (v, _) = match (ka, kb) {
                    (Kind::Str, Kind::Str) if matches!(op, Op::Eq | Op::Neq) => self.compare_text(*op, a, la, b, lb)?,
                    _ => return Err(format!("cannot compare {ka:?} and {kb:?} with {op:?}")),
                };
                let zero = self.f64c(0.0);
                return Ok(self.fb.ins().fcmp(FloatCC::NotEqual, v, zero));
            }
            return self.order(*op, la, ka, lb, kb);
        }
        let v = self.lower_num_or_bool(e)?;
        let zero = self.f64c(0.0);
        Ok(self.fb.ins().fcmp(FloatCC::NotEqual, v, zero))
    }

    fn truth(&mut self, v: Value) -> Value {
        let zero = self.f64c(0.0);
        self.fb.ins().fcmp(FloatCC::NotEqual, v, zero)
    }

    fn cond_to_bool(&mut self, c: Value) -> Value {
        let one = self.f64c(1.0);
        let zero = self.f64c(0.0);
        self.fb.ins().select(c, one, zero)
    }

    fn lower_num(&mut self, e: &Expr) -> Result<Value, String> {
        let (v, k) = self.lower_expr(e)?;
        match k {
            Kind::Num => Ok(v),
            Kind::Int => Ok(self.float_of(v)),
            _ => Err(format!("expected a number, got {k:?}")),
        }
    }

    fn lower_num_or_bool(&mut self, e: &Expr) -> Result<Value, String> {
        let (v, k) = self.lower_expr(e)?;
        match k {
            Kind::Num | Kind::Bool => Ok(v),
            Kind::Int => Ok(self.float_of(v)),
            Kind::Str
            | Kind::NumArray
            | Kind::IntArray
            | Kind::StrArray
            | Kind::BoolArray
            | Kind::Handle
            | Kind::Struct(_)
            | Kind::Array(_)
            | Kind::Tuple(_)
            | Kind::Unit => Err(format!("{k:?} is not a numeric condition")),
        }
    }

    fn lower_expr(&mut self, e: &Expr) -> Result<(Value, Kind), String> {
        match e {
            Expr::Num(n) if self.width != Width::Float && whole_literal(*n) => Ok((self.int_const(*n as i64), Kind::Int)),
            Expr::Num(n) => Ok((self.f64c(*n), Kind::Num)),
            Expr::Bool(b) => {
                let v = self.f64c(if *b { 1.0 } else { 0.0 });
                Ok((v, Kind::Bool))
            }
            Expr::Str(s) => Ok((self.lower_str_lit(s), Kind::Str)),
            Expr::Ident(name) => {
                let v = *self.vars.get(name).ok_or_else(|| format!("unknown var {name}"))?;
                let k = self.kind_of(name);
                if is_buffer(k) {
                    return Ok((self.array_var(name)?, k));
                }
                Ok((self.fb.use_var(v), k))
            }
            Expr::UnaryOp(Op::Neg, a)
                if self.width != Width::Float && matches!(**a, Expr::Num(n) if whole_literal(n) && n != 0.0) =>
            {
                let Expr::Num(n) = **a else { unreachable!() };
                Ok((self.int_const(-(n as i64)), Kind::Int))
            }
            Expr::UnaryOp(Op::Neg, a) => match self.lower_expr(a)? {
                (v, Kind::Int) => Ok((self.neg_int(v), Kind::Int)),
                (v, Kind::Num) => Ok((self.fb.ins().fneg(v), Kind::Num)),
                (_, k) => Err(format!("expected a number, got {k:?}")),
            },
            Expr::UnaryOp(Op::Not, a) => {
                let v = self.lower_num_or_bool(a)?;
                let zero = self.f64c(0.0);
                let is_zero = self.fb.ins().fcmp(FloatCC::Equal, v, zero);
                Ok((self.cond_to_bool(is_zero), Kind::Bool))
            }
            Expr::BinOp(op, a, b) => self.lower_binop(*op, a, b),
            Expr::Array(xs) => self.lower_array_lit(xs),
            Expr::Index(a, i) => {
                if matches!(&**a, Expr::Ident(n) if is_array(self.kind_of(n))) {
                    let borrowed = self.borrow_array(a)?;
                    return self.element_of(borrowed, i);
                }
                let (av, ak) = self.lower_expr(a)?;
                if ak == Kind::Str {
                    return self.char_of(a, av, i);
                }
                let borrowed = self.borrow_lowered(a, av, ak)?;
                self.element_of(borrowed, i)
            }
            Expr::Struct(fields) => self.lower_struct_lit(fields),
            Expr::Field(target, name) => self.lower_field(target, name),
            Expr::Call(name, args) => self.lower_call(e, name, args),
            Expr::Path { segments, type_args, args: Some(args) }
                if segments.first().map(|s| s.as_str()) == Some("crate") =>
            {
                let mangled = super::crate_shim::mangle_with(&segments[1..], type_args);
                let id = *self.crate_ids.get(&mangled).ok_or_else(|| format!("crate call {mangled} not declared"))?;
                let fref = self.import(id);
                let ret = self.fn_ret.get(&mangled).copied().unwrap_or(Kind::Num);
                if !matches!(
                    ret,
                    Kind::Num | Kind::Bool | Kind::Str | Kind::NumArray | Kind::Handle | Kind::Unit
                ) {
                    return Err(format!("crate call result of kind {ret:?} is not marshaled"));
                }
                let mut arg_vals: Vec<(Value, Kind)> = Vec::with_capacity(args.len());
                let mut lent = Vec::new();
                for a in args {
                    let (v, k) = self.lower_expr(a)?;
                    match k {
                        Kind::NumArray | Kind::Str if !matches!(a, Expr::Ident(_)) => {
                            lent.push(self.borrow_lowered(a, v, k)?);
                            arg_vals.push((v, k));
                        }
                        Kind::Num | Kind::Bool | Kind::Handle | Kind::NumArray | Kind::Str => {
                            arg_vals.push((v, k))
                        }
                        _ => return Err(format!("crate call argument of kind {k:?} is not marshaled")),
                    }
                }
                let called = self.call_crate(fref, &mangled, &arg_vals, ret);
                for borrowed in lent {
                    self.give_back(borrowed);
                }
                Ok((called, ret))
            }
            other => Err(format!("unsupported expression in lowering: {other:?}")),
        }
    }

    fn call_crate(&mut self, fref: FuncRef, mangled: &str, arg_vals: &[(Value, Kind)], ret: Kind) -> Value {
        if ret == Kind::Num
            && arg_vals.iter().all(|&(_, k)| k == Kind::Num)
            && let Some(&flat_id) = self.crate_flat_ids.get(mangled)
        {
            let flat = self.import(flat_id);
            let errslot = self.crate_slot();
            let mut plain: Vec<Value> = arg_vals.iter().map(|&(v, _)| v).collect();
            plain.push(self.fb.ins().stack_addr(self.ptr_type, errslot, 0));
            let call = self.fb.ins().call(flat, &plain);
            let value = self.fb.inst_results(call)[0];
            self.guard_crate_result(errslot);
            return value;
        }
        self.call_crate_shim(fref, arg_vals, ret)
    }

    fn lower_str_lit(&mut self, s: &str) -> Value {
        let handle = self.fb.ins().iconst(types::I64, super::strrt::constant(s));
        self.retain(handle);
        let len = self.fb.ins().iconst(types::I64, s.len() as i64);
        self.known.lengths.insert(handle, len);
        handle
    }

    fn import(&mut self, id: FuncId) -> FuncRef {
        self.imports.get(self.fb.func, id)
    }

    fn call_rt(&mut self, name: &str, args: &[Value]) -> Value {
        let fref = self.import(self.rt_ids[name]);
        let call = self.fb.ins().call(fref, args);
        self.fb.inst_results(call)[0]
    }

    fn coerce_str(&mut self, v: Value, k: Kind) -> Result<Value, String> {
        Ok(match k {
            Kind::Str => v,
            Kind::Num => self.call_rt("acord_str_num", &[v]),
            Kind::Bool => self.call_rt("acord_str_bool", &[v]),
            Kind::Int => self.str_of_int(v),
            Kind::NumArray
            | Kind::IntArray
            | Kind::StrArray
            | Kind::BoolArray
            | Kind::Handle
            | Kind::Struct(_)
            | Kind::Array(_)
            | Kind::Tuple(_)
            | Kind::Unit => return Err(format!("{k:?} in string coercion is not lowered")),
        })
    }

    fn lower_binop(&mut self, op: Op, a: &Expr, b: &Expr) -> Result<(Value, Kind), String> {
        if matches!(op, Op::And | Op::Or) {
            let la = self.lower_num_or_bool(a)?;
            let ta = self.truth(la);
            let right = self.fb.create_block();
            let decided = self.fb.create_block();
            let truth_type = self.fb.func.dfg.value_type(ta);
            self.fb.append_block_param(decided, truth_type);
            match op {
                Op::And => self.fb.ins().brif(ta, right, &[], decided, &[ta.into()]),
                _ => self.fb.ins().brif(ta, decided, &[ta.into()], right, &[]),
            };
            self.fb.switch_to_block(right);
            self.fb.seal_block(right);
            let tb = self.right_of(op, a, |l| {
                let lb = l.lower_num_or_bool(b)?;
                Ok(l.truth(lb))
            })?;
            self.fb.ins().jump(decided, &[tb.into()]);
            self.fb.switch_to_block(decided);
            self.fb.seal_block(decided);
            let combined = self.fb.block_params(decided)[0];
            return Ok((self.cond_to_bool(combined), Kind::Bool));
        }
        if op == Op::Add && self.prepends(a, b) {
            return self.prefix_into(a, b);
        }
        let (la, ka) = self.lower_expr(a)?;
        if op == Op::Add && ka == Kind::Str {
            return self.extend_text(a, la, b);
        }
        let (lb, kb) = self.lower_expr(b)?;
        if op == Op::Add && kb == Kind::Str {
            return self.prefix_text(la, ka, b, lb);
        }
        if matches!(op, Op::Eq | Op::Neq) && ka == Kind::Str && kb == Kind::Str {
            return self.compare_text(op, a, la, b, lb);
        }
        if matches!(op, Op::Eq | Op::Neq) {
            return self.compare(op, la, ka, lb, kb);
        }
        if ka == Kind::Int
            && kb == Kind::Int
            && let Some(done) = self.whole_binop(op, la, lb, a, b)
        {
            return Ok(done);
        }
        let (la, ka) = self.float_operand(la, ka);
        let (lb, kb) = self.float_operand(lb, kb);

        if ka != Kind::Num || kb != Kind::Num {
            return Err(format!("operator {op:?} needs numbers, got {ka:?} and {kb:?}"));
        }
        Ok(match op {
            Op::Add | Op::Sub | Op::Mul | Op::Pow => {
                let v = match op {
                    Op::Add => self.fb.ins().fadd(la, lb),
                    Op::Sub => self.fb.ins().fsub(la, lb),
                    Op::Mul => self.fb.ins().fmul(la, lb),
                    _ => match self.fold_pow(la, b) {
                        Some(v) => v,
                        None => self.call_rt("acord_pow", &[la, lb]),
                    },
                };
                self.note_past_exact(op, v, a, b);
                (v, Kind::Num)
            }
            Op::Div => (self.checked_div(la, lb, b), Kind::Num),
            Op::Mod => (self.trunc_rem(la, lb, Some(a), Some(b)), Kind::Num),
            _ if float_cc(&op).is_some() => {
                let c = self.fb.ins().fcmp(float_cc(&op).unwrap(), la, lb);
                (self.cond_to_bool(c), Kind::Bool)
            }
            other => return Err(format!("unsupported binop {other:?}")),
        })
    }

    fn compare(&mut self, op: Op, la: Value, ka: Kind, lb: Value, kb: Kind) -> Result<(Value, Kind), String> {
        match (op, ka, kb) {
            (_, Kind::Num | Kind::Int, Kind::Num | Kind::Int) => {
                let c = self.order(op, la, ka, lb, kb)?;
                Ok((self.cond_to_bool(c), Kind::Bool))
            }
            (Op::Eq | Op::Neq, Kind::Bool, Kind::Bool) => {
                let cc = float_cc(&op).ok_or_else(|| format!("bad compare {op:?}"))?;
                let c = self.fb.ins().fcmp(cc, la, lb);
                Ok((self.cond_to_bool(c), Kind::Bool))
            }
            _ => Err(format!("cannot compare {ka:?} and {kb:?} with {op:?}")),
        }
    }

    fn checked_div(&mut self, a: Value, b: Value, divisor: &Expr) -> Value {
        if !matches!(divisor, Expr::Num(d) if *d != 0.0) {
            let zero = self.f64c(0.0);
            let nonzero = self.fb.ins().fcmp(FloatCC::NotEqual, b, zero);
            self.guard(nonzero, DIVISION_BY_ZERO, zero, zero);
        }
        self.quotient(a, b, Some(divisor))
    }

    fn quotient(&mut self, a: Value, b: Value, divisor: Option<&Expr>) -> Value {
        if let Some(Expr::Num(d)) = divisor && let Some(r) = recip_pow2(*d) {
            let rc = self.f64c(r);
            return self.fb.ins().fmul(a, rc);
        }
        self.fb.ins().fdiv(a, b)
    }

    fn inline_rem(&mut self, a: Value, b: Value, divisor: Option<&Expr>) -> Value {
        let q = self.quotient(a, b, divisor);
        let qt = self.fb.ins().trunc(q);
        let prod = self.fb.ins().fmul(qt, b);
        let r = self.fb.ins().fsub(a, prod);
        self.fb.ins().fcopysign(r, a)
    }

    fn call_fmod(&mut self, a: Value, b: Value) -> Value {
        let fmod = self.import(*self.libm_ids.get("fmod").expect("fmod unavailable"));
        let call = self.fb.ins().call(fmod, &[a, b]);
        self.fb.inst_results(call)[0]
    }

    fn statically_integral(&self, e: Option<&Expr>) -> bool {
        match e {
            Some(e) => self.integral.expr_is_integral(e, self.fn_name, self.fn_params),
            None => false,
        }
    }

    fn note_past_exact(&mut self, op: Op, v: Value, a: &Expr, b: &Expr) {
        let whole_operands = self.statically_integral(Some(a))
            && match op {
                Op::Pow => exponent_literal(b).is_some(),
                _ => self.statically_integral(Some(b)),
            };
        if self.width != Width::Float || !whole_operands {
            return;
        }
        let magnitude = self.fb.ins().fabs(v);
        let lim = self.f64c(EXACT_INT_LIMIT);
        let past = self.fb.ins().fcmp(FloatCC::GreaterThanOrEqual, magnitude, lim);
        let note = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.ins().brif(past, note, &[], cont, &[]);
        self.fb.switch_to_block(note);
        self.fb.seal_block(note);
        self.fb.set_cold_block(note);
        let one = self.fb.ins().iconst(types::I64, 1);
        self.fb.ins().store(MemFlagsData::trusted(), one, self.state, PAST_EXACT_OFFSET);
        self.fb.ins().jump(cont, &[]);
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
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

    fn lower_call(&mut self, call: &Expr, name: &str, args: &[Expr]) -> Result<(Value, Kind), String> {
        if self.width != Width::Float && name == EXACT_DIV {
            return self.exact_quotient(args);
        }
        if self.typed.contains(name) {
            return self.call_user(call, name, args);
        }
        if let Some((higher, def)) = typed_higher(name, args) {
            return match (self.width, higher) {
                (Width::Float, _) | (_, TypedHigher::Map | TypedHigher::Filter) => self.lower_higher(higher, def, args),
                _ => Err(format!("{name}() with a closure is lowered only on f64")),
            };
        }
        if self.width != Width::Float
            && let Some(done) = self.whole_builtin(name, args)?
        {
            return Ok(done);
        }
        if is_native_builtin(name) {
            return Ok((self.lower_native_builtin(name, args)?, Kind::Num));
        }
        if is_libm_builtin(name) {
            return Ok((self.lower_libm_builtin(name, args)?, Kind::Num));
        }
        if let Some(done) = self.lower_reduction(name, args)? {
            return Ok(done);
        }
        match (name, args) {
            ("push", [items, value]) => self.push_onto(items, value),
            ("range", [from, to]) => self.range_of(from, to),
            _ => Err(format!("call to '{name}' is not lowerable")),
        }
    }

    fn count(&mut self, n: Value) -> (Value, Kind) {
        match self.width {
            Width::Float => (self.fb.ins().fcvt_from_sint(F64, n), Kind::Num),
            Width::Narrow | Width::Wide => (self.widen(n), Kind::Int),
        }
    }

    fn lower_struct_lit(&mut self, fields: &[(String, Expr)]) -> Result<(Value, Kind), String> {
        let mut entries: Vec<(String, Value)> = Vec::with_capacity(fields.len());
        let mut layout: Vec<(String, Kind)> = Vec::with_capacity(fields.len());
        for (name, fe) in fields {
            let (v, k) = self.owned_array(fe)?;
            let (v, k) = self.float_operand(v, k);
            let slot = match k {
                Kind::Num | Kind::Bool => v,
                Kind::Str => {
                    let _ = self.call_rt("acord_struct_keep", &[v]);
                    self.fb.ins().fcvt_from_sint(F64, v)
                }
                Kind::Struct(_) => self.fb.ins().fcvt_from_sint(F64, v),
                _ => return Err(format!("struct field {name} of {k:?} is not lowered")),
            };
            entries.push((name.clone(), slot));
            layout.push((name.clone(), k));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let lid = self.layouts.borrow_mut().intern(layout);
        let id = self.call_rt("acord_struct_new", &[]);
        for (_, slot) in &entries {
            let _ = self.call_rt("acord_struct_push", &[id, *slot]);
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
        let raw = self.call_rt("acord_struct_get", &[tv, idx]);
        Ok(match fkind {
            Kind::Num => (raw, Kind::Num),
            Kind::Bool => (raw, Kind::Bool),
            Kind::Str => {
                let handle = self.fb.ins().fcvt_to_sint(types::I64, raw);
                self.retain(handle);
                (handle, Kind::Str)
            }
            Kind::Struct(_) => (self.fb.ins().fcvt_to_sint(types::I64, raw), fkind),
            _ => return Err(format!("struct field '{name}' of {fkind:?} is not lowered")),
        })
    }

    fn lower_reduction(&mut self, name: &str, args: &[Expr]) -> Result<Option<(Value, Kind)>, String> {
        let sym = match name {
            "sum" => "acord_arr_sum",
            "avg" => "acord_arr_avg",
            "min" => "acord_arr_min",
            "max" => "acord_arr_max",
            "count" | "len" => "",
            _ => return Ok(None),
        };
        let [arg] = args else { return Ok(None) };
        let borrowed = match arg {
            Expr::Ident(n) if is_buffer(self.kind_of(n)) => self.borrow_array(arg)?,
            _ => {
                let (v, kind) = self.lower_expr(arg)?;
                self.borrow_lowered(arg, v, kind)?
            }
        };
        let ok = match name {
            "len" => matches!(borrowed.kind, Kind::NumArray | Kind::IntArray | Kind::StrArray | Kind::Array(_) | Kind::Tuple(_) | Kind::Str),
            "avg" => borrowed.kind == Kind::NumArray,
            _ => matches!(borrowed.kind, Kind::NumArray | Kind::IntArray),
        };
        if !ok {
            return Err(format!("{name}() on {:?} declines", borrowed.kind));
        }
        if sym.is_empty() {
            let counted = self.count(borrowed.len);
            self.give_back(borrowed);
            return Ok(Some(counted));
        }
        let empty_code = match name {
            "avg" => Some(EMPTY_AVG),
            "min" => Some(EMPTY_MIN),
            "max" => Some(EMPTY_MAX),
            _ => None,
        };
        if let Some(code) = empty_code {
            let filled = self.fb.ins().icmp_imm_s(IntCC::NotEqual, borrowed.len, 0);
            let zero = self.f64c(0.0);
            self.guard(filled, code, zero, zero);
        }
        if borrowed.kind == Kind::IntArray {
            let reduced = self.whole_reduction(name, &borrowed);
            self.give_back(borrowed);
            return Ok(Some((reduced, Kind::Int)));
        }
        let handle = self.handle_of(&borrowed);
        let reduced = self.call_rt(sym, &[handle]);
        self.give_back(borrowed);
        Ok(Some((reduced, Kind::Num)))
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
        let fref = self.import(*self.libm_ids.get(sym).ok_or_else(|| format!("{sym} unavailable"))?);
        let call = self.fb.ins().call(fref, args);
        Ok(self.fb.inst_results(call)[0])
    }

    fn crate_slot(&mut self) -> StackSlot {
        use super::crate_shim::{ABI_ALIGN_SHIFT, ABI_OFF_TAG, ABI_SIZE};
        let slot = self.fb.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            ABI_SIZE,
            ABI_ALIGN_SHIFT,
        ));
        let clear = self.fb.ins().iconst(types::I8, 0);
        self.fb.ins().stack_store(self.ptr_type, clear, slot, ABI_OFF_TAG);
        slot
    }

    fn guard_crate_result(&mut self, slot: StackSlot) {
        use super::crate_shim::{ABI_OFF_LEN, ABI_OFF_PTR, ABI_OFF_TAG, TAG_ERR};
        let tag = self.fb.ins().stack_load(self.ptr_type, types::I8, slot, ABI_OFF_TAG);
        let failed = self.fb.ins().icmp_imm_s(IntCC::Equal, tag, TAG_ERR as i64);
        let fail_b = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.ins().brif(failed, fail_b, &[], cont, &[]);
        self.fb.switch_to_block(fail_b);
        self.fb.seal_block(fail_b);
        let ptr = self.fb.ins().stack_load(self.ptr_type, self.ptr_type, slot, ABI_OFF_PTR);
        let len = self.fb.ins().stack_load(self.ptr_type, types::I64, slot, ABI_OFF_LEN);
        let _ = self.call_rt("acord_fail_text", &[self.state, ptr, len]);
        let recorded = self.recorded();
        self.fb.ins().jump(self.fail_exit, &recorded);
        self.fails = true;
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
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
                let ptr = self.call_rt("acord_arr_to_seq", &[v]);
                let len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), v, super::arrt::LEN);
                let tag = self.fb.ins().iconst(types::I8, 7);
                self.fb.ins().stack_store(self.ptr_type, tag, argslot, base + ABI_OFF_TAG);
                self.fb.ins().stack_store(self.ptr_type, ptr, argslot, base + ABI_OFF_PTR);
                self.fb.ins().stack_store(self.ptr_type, len, argslot, base + ABI_OFF_LEN);
                continue;
            }
            if k == Kind::Str {
                let ptr = self.fb.ins().iadd_imm_s(v, super::arrt::DATA as i64);
                let len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), v, super::arrt::LEN);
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
        self.guard_crate_result(outslot);
        match ret {
            Kind::Handle => self.fb.ins().stack_load(self.ptr_type, types::I64, outslot, ABI_OFF_HANDLE),
            Kind::NumArray => {
                let ptr = self.fb.ins().stack_load(self.ptr_type, self.ptr_type, outslot, ABI_OFF_PTR);
                let len = self.fb.ins().stack_load(self.ptr_type, types::I64, outslot, ABI_OFF_LEN);
                self.call_rt("acord_arr_from_seq", &[ptr, len])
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
