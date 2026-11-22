use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::limits::Limits;
use acord_core::interp::{builtin_constant, held_annotation, typed_higher, Expr, Op, Stmt, TypedHigher, VALUE_BUILTINS};
use cranelift_codegen::entity::EntityRef;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::Ieee64;
use cranelift_codegen::ir::pcc::Fact;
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
use bounds::{
    assigned_names, assigned_once, assignment_sites, least_rise, lets_in, meet, powers_of_two, range_ends, rising_step, steps_every_pass, Bounds, Interval,
    Repeats,
};
use super::batch::Batch;
use super::imports::Imports;
use super::inline::{marked_depth, INLINED_DEPTH};
use super::callrt::{
    CALL_DEPTH, CRATE_BEFORE_PAST_EXACT, CALLED_CRATE_OFFSET, NOT_COMPILED, DEPTH_OFFSET, DIVISION_BY_ZERO, EMPTY_AVG, EMPTY_MAX, EMPTY_MIN, LOOP_EXCEEDED, PAST_EXACT_OFFSET, RANGE_EXPECTS_NUMBERS,
    MODULO_BY_ZERO, RANGE_BOUND_NOT_WHOLE, RANGE_REQUIRES_TWO_NUMBERS, RANGE_TOO_LARGE, SIGNED_ZERO_OFFSET, STATUS_OFFSET,
};
use super::cut::{FrameShape, FrameSpec, Owner, Site, Unsigned};
use super::integral::{nonzero_literal, whole_literal, Integrality, EXACT_INT_LIMIT};
use super::ranges::Ranges;
use super::dynlower::Pool;
use super::resolve::{as_resolved, holds_values, is_empty_array, Kind, LayoutRegistry};

mod arrays;
pub(super) mod bounds;
pub(super) mod facts;
mod frames;
mod higher;
mod hoist;
pub(super) mod idioms;
mod select;
mod sites;
mod text;
mod values;
use values::speculated;
mod whole;

use arrays::{
    affine, arrays_read, box_form, counted_base, exact_spans, indexed_by, is_array, is_buffer, is_hidden, movable, names_in, normal, offset_by, reaches_in,
    seen_through, shared_in_body, split, spread_key, summed, unbranched_accesses, whole_product, written_in_body, Affine, Reach, Span,
};
use super::interval::{combined, literal, two_to};
pub(crate) use arrays::{lending, lent_params, Lending};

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
pub const TWO_ARG_LIBM: &[&str] = &["atan2", "hypot", "pow", "fmod"];
const UNROLLED_PASSES: i128 = 16;
const UNROLLED_SIZE: i128 = 160;
const SMALL_FRAME_BLOCK: i64 = 64;
const TWO_PASS_SIZE: i128 = 200;

pub fn cl_type(k: Kind) -> types::Type {
    match k {
        Kind::Num | Kind::Bool | Kind::Unit => F64,
        Kind::Int
        | Kind::Str
        | Kind::NumArray
        | Kind::IntArray(_)
        | Kind::StrArray
        | Kind::BoolArray
        | Kind::Handle
        | Kind::Struct(_)
        | Kind::Array(_)
        | Kind::Tuple(_)
        | Kind::Value => types::I64,
    }
}

pub fn signature_with(module: &JITModule, params: &[Kind], lent: &[bool], ret: Kind, depth: bool, layouts: &LayoutRegistry, given: &[Interval]) -> Signature {
    signature_at(module, params, lent, ret, depth, Width::Narrow, layouts, given)
}

#[allow(clippy::too_many_arguments)]
pub fn signature_at(module: &JITModule, params: &[Kind], lent: &[bool], ret: Kind, depth: bool, width: Width, layouts: &LayoutRegistry, given: &[Interval]) -> Signature {
    let slot = |k: Kind| match k {
        Kind::Int => width.int_type(),
        other => cl_type(other),
    };
    let contracted = |k: Kind| match facts::passed(k, layouts) {
        Some(fact) => AbiParam::new(slot(k)).with_fact(fact),
        None => AbiParam::new(slot(k)),
    };
    let mut sig = module.make_signature();
    sig.params.push(facts::state_param(module.target_config().pointer_type()));
    if depth {
        sig.params.push(AbiParam::new(types::I64));
    }
    for (i, &k) in params.iter().enumerate() {
        sig.params.push(match (width, facts::proved_range(k, given.get(i))) {
            (Width::Narrow, Some(fact)) => AbiParam::new(types::I64).with_fact(fact),
            _ if lent[i] => AbiParam::new(slot(k)).with_fact(facts::lent(facts::passed(k, layouts).expect("a lent parameter is an array or text"))),
            _ => contracted(k),
        });
    }
    sig.returns.push(contracted(ret));
    sig.returns.push(AbiParam::new(types::I64));
    sig
}

fn buffer_signature(module: &JITModule) -> Signature {
    let pt = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    sig.params.push(facts::state_param(pt));
    sig.params.push(AbiParam::new(pt).with_fact(facts::buffer_fact()));
    sig.returns.push(AbiParam::new(types::I64));
    sig
}

pub fn buffered_signature(module: &JITModule) -> Signature {
    buffer_signature(module)
}

pub const ENTRY_SLOT: i32 = 8;

pub fn entry_signature(module: &JITModule) -> Signature {
    buffer_signature(module)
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
    params: &[Kind],
    ret: Kind,
    depth: bool,
    lent: Option<Lent>,
    layouts: &LayoutRegistry,
    given: &[Interval],
    batch: &mut Batch,
) -> Result<(), String> {
    let frontend_config = module.target_config();
    let mut ctx = module.make_context();
    ctx.func.signature = entry_signature(module);
    ctx.func.name = UserFuncName::user(0, entry.as_u32());
    let ret = cl_type(ret);
    {
        let mut fbctx = FunctionBuilderContext::new();
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
        facts::standard_types(fb.func);
        fb.func.create_memory_type(facts::buffer_of(params, ENTRY_SLOT, layouts, given, cl_type, None));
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
            let proved = facts::proved_range(param, given.get(i)).is_some();
            call_args.push(fb.ins().load(cl_type(param), facts::slot_flags(param, proved), args, i as i32 * ENTRY_SLOT));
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
    for sym in super::engine::runtime_symbols() {
        let mut sig = module.make_signature();
        for _ in 0..sym.int_params {
            sig.params.push(AbiParam::new(pt));
        }
        for _ in 0..sym.float_params {
            sig.params.push(AbiParam::new(F64));
        }
        let returned = AbiParam::new(if sym.returns_int { types::I64 } else { F64 });
        sig.returns.push(match super::arrt::array_returns().iter().find(|(name, _, _)| *name == sym.name) {
            Some(&(_, stride, Some(count))) => returned.with_fact(facts::counted_by(facts::contract_of_stride(stride), count)),
            Some(&(_, stride, None)) => returned.with_fact(facts::contract_of_stride(stride)),
            None => returned,
        });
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
    pub lending: &'a Lending,
    pub layouts: &'a RefCell<LayoutRegistry>,
    pub integral: &'a Integrality,
    pub ranges: &'a Ranges,
    pub disasm: Option<&'a RefCell<Vec<(String, String)>>>,
    pub limits: Limits,
    pub fn_params: Option<&'a HashMap<String, Vec<Kind>>>,
    pub owners: Option<&'a HashMap<String, Rc<Owner>>>,
    pub sites: Option<&'a RefCell<Vec<Rc<Site>>>>,
    pub spill_room: Option<usize>,
    pub notes: bool,
    pub wide_ids: Option<&'a HashMap<String, FuncId>>,
    pub pool: &'a RefCell<Pool>,
    pub globals: &'a HashMap<String, Kind>,
}

pub struct FnPlan<'a> {
    pub given: Option<&'a [Kind]>,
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
    pub resumed: &'a [Interval],
}

impl FnPlan<'_> {
    fn given(&self, ranges: &Ranges) -> Vec<Interval> {
        match (self.buffered, self.width) {
            (true, Width::Narrow) => self.resumed.to_vec(),
            (false, Width::Narrow) => ranges.parameters(self.name),
            _ => Vec::new(),
        }
    }

    pub fn param_kinds(&self) -> Vec<Kind> {
        match self.given {
            Some(given) => given.to_vec(),
            None => self.params.iter().map(|p| self.var_kinds.get(p).copied().unwrap_or(Kind::Num)).collect(),
        }
    }

    pub fn signature(&self, module: &JITModule, depth: bool, layouts: &LayoutRegistry, given: &[Interval], lending: &Lending) -> Signature {
        let kinds = self.param_kinds();
        match self.buffered {
            true => buffered_signature(module),
            false => signature_at(module, &kinds, &arrays::lent_params(self.params, &kinds, self.body, lending), self.ret_kind, depth, self.width, layouts, given),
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
    let given = plan.given(ctx.ranges);
    let sig = plan.signature(module, ctx.limits.call_depth.is_some(), &ctx.layouts.borrow(), &given, ctx.lending);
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
        emit_stub(module, id, sig, ctx.rt["acord_fail"], plan.ret_kind, &ctx.layouts.borrow(), batch);
    }
    pushed
}

fn emit_stub(module: &mut JITModule, id: FuncId, sig: Signature, fail: FuncId, ret: Kind, layouts: &LayoutRegistry, batch: &mut Batch) {
    let returns: Vec<types::Type> = sig.returns.iter().map(|r| r.value_type).collect();
    let frontend_config = module.target_config();
    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    ctx.func.name = UserFuncName::user(0, id.as_u32());
    {
        let mut fbctx = FunctionBuilderContext::new();
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
        facts::standard_types(fb.func);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let state = fb.block_params(entry)[0];
        let fail = module.declare_func_in_func(fail, fb.func);
        let code = fb.ins().iconst(types::I64, NOT_COMPILED);
        let none = fb.ins().f64const(Ieee64::with_float(0.0));
        fb.ins().call(fail, &[state, code, none, none]);
        let mut zeros: Vec<Value> = returns
            .iter()
            .map(|&ty| match ty {
                F64 => fb.ins().f64const(Ieee64::with_float(0.0)),
                other => fb.ins().iconst(other, 0),
            })
            .collect();
        if let [value, flag] = zeros.as_mut_slice() {
            if let Some(contract) = facts::contract(ret, layouts) {
                *value = facts::shared_empty(module, &mut fb, facts::exactly(contract, 0)).expect("the shared empty array has a cell");
            }
            *flag = fb.ins().iconst(types::I64, 1);
        }
        fb.ins().return_(&zeros);
        fb.finalize(frontend_config);
    }
    batch.push(module, id, ctx.func, None).expect("a stub verifies");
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
    facts::standard_types(fb.func);
    let width = plan.width;
    let typed = |kind: Kind| match kind {
        Kind::Int => width.int_type(),
        other => cl_type(other),
    };
    if plan.buffered {
        let buffer = facts::buffer_of(&plan.param_kinds(), SLOT, &ctx.layouts.borrow(), &plan.given(ctx.ranges), typed, Some(typed(plan.ret_kind)));
        fb.func.create_memory_type(buffer);
    }
    let result_at = plan.param_kinds().len() as i32 * SLOT;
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
        ranges: ctx.ranges,
        fn_name: plan.of,
        variant: plan.name,
        fn_params: plan.params,
        var_kinds: plan.var_kinds,
        fn_ret: ctx.fn_ret,
        typed: ctx.typed,
        fn_lent: ctx.lent,
        lending: ctx.lending,
        own_lent: HashSet::new(),
        frame_births: HashMap::new(),
        frame_class: HashMap::new(),
        pinned_frames: HashSet::new(),
        multiplied: HashSet::new(),
        frame_slots: HashMap::new(),
        spill_area: None,
        hoisted: Vec::new(),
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
        result_at,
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
        whole_seen: RefCell::new(HashMap::new()),
        stepping: Vec::new(),
        assigned: HashSet::new(),
        unique: HashSet::new(),
        moving: HashSet::new(),
        bound: HashMap::new(),
        cut_at: None,
        unchecked: HashSet::new(),
        rooted: HashSet::new(),
        cells: HashMap::new(),
        outs: HashMap::new(),
        checked_at: HashSet::new(),
        proved_in: plan.given(ctx.ranges),
        unsigned: plan.owner.map(|o| o.unsigned.clone()).unwrap_or_default(),
        unsigned_vars: HashSet::new(),
        tagged: HashSet::new(),
        counted: HashMap::new(),
        offsets: Vec::new(),
        spreads: HashSet::new(),
        placed: HashMap::new(),
        boxes: Vec::new(),
        entered: Vec::new(),
        held: HashMap::new(),
        holdable: HashSet::new(),
        start: None,
        checked: 0,
        notes: ctx.notes,
        wide_ids: ctx.wide_ids,
        noted: None,
        inlinable: HashSet::new(),
        inlined: HashMap::new(),
        steady: HashSet::new(),
        texts: HashMap::new(),
        known: Known::default(),
        powers: powers_of_two(plan.params, plan.body),
        pool: ctx.pool,
        given: plan.given,
        globals: ctx.globals,
        holds_values: plan.ret_kind == Kind::Value || holds_values(plan.body, plan.var_kinds, ctx.fn_ret, ctx.layouts),
        value_holds: Vec::new(),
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
    ranges: &'b Ranges,
    fn_name: &'b str,
    variant: &'b str,
    fn_params: &'b [String],
    var_kinds: &'b HashMap<String, Kind>,
    fn_ret: &'b HashMap<String, Kind>,
    typed: &'b HashSet<String>,
    fn_lent: &'b HashMap<String, Vec<bool>>,
    lending: &'b Lending,
    own_lent: HashSet<String>,
    frame_births: HashMap<String, frames::Born>,
    frame_class: HashMap<String, usize>,
    pinned_frames: HashSet<String>,
    multiplied: HashSet<String>,
    frame_slots: HashMap<usize, StackSlot>,
    spill_area: Option<StackSlot>,
    hoisted: Vec<hoist::Hoisted>,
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
    result_at: i32,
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
    whole_seen: RefCell<HashMap<usize, bool>>,
    stepping: Vec<String>,
    assigned: HashSet<String>,
    unique: HashSet<String>,
    moving: HashSet<String>,
    bound: HashMap<String, Kind>,
    cut_at: Option<CutAt>,
    unchecked: HashSet<(String, String)>,
    rooted: HashSet<String>,
    cells: HashMap<Fact, cranelift_codegen::ir::MemoryType>,
    outs: HashMap<Fact, cranelift_codegen::ir::MemoryType>,
    checked_at: HashSet<Value>,
    proved_in: Vec<Interval>,
    unsigned: Unsigned,
    unsigned_vars: HashSet<usize>,
    tagged: HashSet<Value>,
    counted: HashMap<Value, (Value, Value)>,
    offsets: Vec<Offset>,
    spreads: HashSet<usize>,
    placed: HashMap<usize, Value>,
    boxes: Vec<Boxed>,
    entered: Vec<String>,
    held: HashMap<String, Expr>,
    holdable: HashSet<String>,
    start: Option<(String, i64)>,
    checked: usize,
    notes: bool,
    wide_ids: Option<&'b HashMap<String, FuncId>>,
    noted: Option<Variable>,
    inlinable: HashSet<String>,
    inlined: HashMap<String, Expr>,
    steady: HashSet<String>,
    texts: HashMap<String, String>,
    known: Known,
    powers: HashSet<String>,
    pool: &'b RefCell<Pool>,
    given: Option<&'b [Kind]>,
    globals: &'b HashMap<String, Kind>,
    holds_values: bool,
    value_holds: Vec<Variable>,
}

#[derive(Clone)]
struct Offset {
    row: bool,
    array: String,
    base: String,
    scale: Option<(String, Value)>,
    counter: String,
    names: Vec<String>,
    value: Value,
    boxed: bool,
    read: String,
}

impl Offset {
    fn reads(&self, name: &str) -> bool {
        self.array == name || self.counter == name || self.names.iter().any(|n| n == name)
    }
}

#[derive(Clone, Default)]
struct Known {
    positions: HashMap<(Value, Value), Value>,
    results: HashMap<(Op, Value, Value), Value>,
    lengths: HashMap<Value, Value>,
}

#[derive(Clone)]
struct Boxed {
    array: String,
    index: Expr,
    counters: Vec<String>,
    sides: Vec<*const Expr>,
    base: String,
    scales: Vec<String>,
    at: Value,
    by: Vec<Value>,
    names: Vec<String>,
}

impl Boxed {
    fn kept_through(&self, name: &str, entered: &[String]) -> bool {
        match self.counters.iter().any(|c| c == name) {
            true => !entered.iter().any(|e| e == name),
            false => !self.names.iter().any(|n| n == name),
        }
    }
}

struct Side<'e> {
    counter: String,
    cond: &'e Expr,
    from: &'e Expr,
    bound: &'e Expr,
}

struct BoxPlan {
    array: String,
    index: Expr,
    computed: Expr,
    path: Vec<usize>,
    base: Expr,
    scales: Vec<Option<Expr>>,
}

impl BoxPlan {
    fn same(&self, other: &BoxPlan) -> bool {
        self.array == other.array && self.path == other.path && format!("{:?}", self.index) == format!("{:?}", other.index)
    }
}

struct Boxing<'a, 'e> {
    assigned: &'a HashSet<&'a str>,
    defs: &'a HashMap<String, Expr>,
    sites: HashMap<&'e str, usize>,
    sides: Vec<Side<'e>>,
    plans: Vec<BoxPlan>,
}

struct Version<'e> {
    index: String,
    bound: &'e Expr,
    arrays: Vec<String>,
    offsets: Vec<Reach>,
    sides: Vec<Side<'e>>,
    boxed: Vec<BoxPlan>,
    inlinable: HashSet<String>,
    holdable: HashSet<String>,
    entered: bool,
    bounded: bool,
    calls: bool,
    hoists: Vec<hoist::Hoist>,
    spreads: Vec<Spread>,
    shifts: Vec<String>,
}

struct Spread {
    array: String,
    at: usize,
    base: Expr,
    least: i64,
    most: i64,
}

const WIDEST_REACH: i64 = 1 << 48;

struct Prechecked {
    fits: Option<Value>,
    offsets: Vec<Offset>,
    boxes: Vec<Boxed>,
    hoists: Vec<hoist::Hoist>,
    spreads: Vec<usize>,
    first: Option<Value>,
    through_hoists: Vec<Reach>,
}


impl Version<'_> {
    fn needless(&self) -> bool {
        self.arrays.is_empty() && self.offsets.is_empty() && self.boxed.is_empty() && self.hoists.is_empty() && self.spreads.is_empty() && !self.bounded && !self.calls
    }
}

struct Cap {
    counter: Variable,
    end: Value,
    strict: bool,
    over: Block,
}

fn counted_by(cond: &Expr) -> Option<(&str, &Expr, i64)> {
    let counted = match cond {
        Expr::BinOp(Op::And, left, _) => &**left,
        _ => cond,
    };
    let (counter, bound, last) = match counted {
        Expr::BinOp(Op::Lt, c, b) | Expr::BinOp(Op::Gt, b, c) => (&**c, &**b, 0),
        Expr::BinOp(Op::Lte, c, b) | Expr::BinOp(Op::Gte, b, c) => (&**c, &**b, 1),
        _ => return None,
    };
    match counter {
        Expr::Ident(name) => Some((name.as_str(), bound, last)),
        _ => None,
    }
}

fn unchanged_by(bound: &Expr, body: &[Stmt]) -> bool {
    let changed = assigned_names(body);
    let mut read = Vec::new();
    names_in(bound, &mut read);
    !read.iter().any(|name| changed.contains(name.as_str()))
}

fn arithmetic_of(e: &Expr, whole: &dyn Fn(&str) -> bool) -> bool {
    match e {
        Expr::Num(n) => whole_literal(*n),
        Expr::Ident(name) => whole(name),
        Expr::UnaryOp(Op::Neg, a) => arithmetic_of(a, whole),
        Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => arithmetic_of(a, whole) && arithmetic_of(b, whole),
        _ => false,
    }
}

fn expr_calls(e: &Expr, typed: &HashSet<String>) -> bool {
    let any = |items: &[Expr]| items.iter().any(|x| expr_calls(x, typed));
    match e {
        Expr::Call(name, args) => typed.contains(name) || name == INLINED_DEPTH || any(args),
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

fn fixed_passes(cond: &Expr, inner: &[Stmt], before: Option<&Stmt>) -> Option<i128> {
    let Expr::BinOp(Op::Lt, c, bound) = cond else { return None };
    let Expr::Ident(counter) = &**c else { return None };
    let from = match before {
        Some(Stmt::Let(name, _, e) | Stmt::Assign(name, e)) if name == counter => crate::decomposer::interval::literal(e)?,
        _ => return None,
    };
    let to = crate::decomposer::interval::literal(bound)?;
    let step = bounds::rising_step(counter, inner).filter(|&s| s >= 1)?;
    let passes = ((i128::from(to) - i128::from(from)).max(0) + i128::from(step) - 1) / i128::from(step);
    (1..=UNROLLED_PASSES).contains(&passes).then_some(passes)
}

fn unrolled_size(body: &[Stmt]) -> Option<i128> {
    body.iter().enumerate().try_fold(0i128, |total, (at, s)| {
        let own = match s {
            Stmt::While(cond, inner) => 1 + fixed_passes(cond, inner, at.checked_sub(1).map(|b| &body[b]))? * unrolled_size(inner)?,
            Stmt::ForLoop(..) => return None,
            Stmt::IfElse(_, then, other) => 1 + unrolled_size(then)? + other.as_deref().map_or(Some(0), unrolled_size)?,
            _ => 1,
        };
        Some(total + own)
    })
}

struct Spanned {
    lowest: Value,
    highest: Value,
    low_apart: i64,
    high_apart: i64,
}

fn is_condition(e: &Expr) -> bool {
    matches!(e, Expr::BinOp(Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::Eq | Op::Neq | Op::And | Op::Or, ..))
}

pub(super) fn unrolls_at(passes: i128, size: i128) -> bool {
    passes * size <= UNROLLED_SIZE || (passes == 2 && size <= TWO_PASS_SIZE)
}

fn untouched_boxes(boxes: Vec<Boxed>, body: &[Stmt], side: Option<&str>) -> Vec<Boxed> {
    let changed = assigned_names(body);
    let outer = |c: &&String| side.is_some_and(|side| c.as_str() != side);
    boxes
        .into_iter()
        .filter(|b| b.names.iter().chain(b.counters.iter().filter(outer)).all(|n| !changed.contains(n.as_str())))
        .collect()
}

#[derive(Clone, Default)]
struct Operand {
    arrays: Vec<String>,
    unbounded: bool,
}

pub(super) fn multiplied_arrays(body: &[Stmt]) -> HashSet<String> {
    fn operand(e: &Expr, lets: &HashMap<String, Operand>, out: &mut Operand) {
        match e {
            Expr::Num(_) => {}
            Expr::Index(base, _) => match &**base {
                Expr::Ident(array) => out.arrays.push(array.clone()),
                _ => out.unbounded = true,
            },
            Expr::Ident(name) => match lets.get(name) {
                Some(held) => {
                    out.arrays.extend(held.arrays.iter().cloned());
                    out.unbounded |= held.unbounded;
                }
                None => out.unbounded = true,
            },
            Expr::BinOp(_, a, b) => {
                operand(a, lets, out);
                operand(b, lets, out);
            }
            Expr::UnaryOp(_, a) => operand(a, lets, out),
            _ => out.unbounded = true,
        }
    }
    fn walk(e: &Expr, lets: &HashMap<String, Operand>, out: &mut HashSet<String>) {
        match e {
            Expr::BinOp(Op::Mul, a, b) => {
                let (mut left, mut right) = (Operand::default(), Operand::default());
                operand(a, lets, &mut left);
                operand(b, lets, &mut right);
                let literal = |side: &Operand| !side.unbounded && side.arrays.is_empty();
                let same = |a: &Operand, b: &Operand| !a.unbounded && !b.unbounded && !a.arrays.is_empty() && a.arrays.iter().all(|x| b.arrays.contains(x)) && b.arrays.iter().all(|x| a.arrays.contains(x));
                if literal(&right) || same(&left, &right) {
                    out.extend(left.arrays.iter().cloned());
                }
                if literal(&left) || same(&left, &right) {
                    out.extend(right.arrays.iter().cloned());
                }
                walk(a, lets, out);
                walk(b, lets, out);
            }
            Expr::BinOp(Op::Sub, a, b) => {
                let (mut left, mut right) = (Operand::default(), Operand::default());
                operand(a, lets, &mut left);
                operand(b, lets, &mut right);
                if !left.unbounded && !right.unbounded && !left.arrays.is_empty() && !right.arrays.is_empty() {
                    out.extend(left.arrays);
                    out.extend(right.arrays);
                }
                walk(a, lets, out);
                walk(b, lets, out);
            }
            Expr::BinOp(_, a, b) => {
                walk(a, lets, out);
                walk(b, lets, out);
            }
            Expr::UnaryOp(_, a) => walk(a, lets, out),
            Expr::Call(_, args) => args.iter().for_each(|a| walk(a, lets, out)),
            _ => {}
        }
    }
    fn block(body: &[Stmt], lets: &mut HashMap<String, Operand>, out: &mut HashSet<String>) {
        for s in body {
            match s {
                Stmt::Let(name, _, e) | Stmt::Assign(name, e) => {
                    walk(e, lets, out);
                    let mut held = lets.get(name).cloned().unwrap_or_default();
                    operand(e, lets, &mut held);
                    held.arrays.sort_unstable();
                    held.arrays.dedup();
                    lets.insert(name.clone(), held);
                }
                Stmt::ExprStmt(e) | Stmt::Return(e) => walk(e, lets, out),
                Stmt::PathAssign(target, e) => {
                    walk(target, lets, out);
                    walk(e, lets, out);
                }
                Stmt::While(c, inner) | Stmt::ForLoop(_, c, inner) => {
                    walk(c, lets, out);
                    block(inner, lets, out);
                }
                Stmt::IfElse(c, then, other) => {
                    walk(c, lets, out);
                    block(then, lets, out);
                    if let Some(other) = other {
                        block(other, lets, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = HashSet::new();
    block(body, &mut HashMap::new(), &mut out);
    out
}

fn reaches_through(body: &[Stmt], out: &mut Vec<(String, Expr)>) {
    reaches_in(body, out);
    for s in body {
        match s {
            Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) => reaches_through(inner, out),
            Stmt::IfElse(_, then, other) => {
                reaches_through(then, out);
                if let Some(other) = other {
                    reaches_through(other, out);
                }
            }
            _ => {}
        }
    }
}

fn unrolls_completely(cond: &Expr, inner: &[Stmt], before: Option<&Stmt>) -> bool {
    fixed_passes(cond, inner, before).zip(unrolled_size(inner)).is_some_and(|(passes, size)| passes * size <= UNROLLED_SIZE)
}

pub(super) fn pinned_everywhere(body: &[Stmt], array: &str) -> bool {
    let touches = |inner: &[Stmt]| {
        let mut reaches = Vec::new();
        reaches_through(inner, &mut reaches);
        reaches.iter().any(|(a, _)| a == array)
    };
    body.iter().enumerate().all(|(at, s)| match s {
        Stmt::While(cond, inner) => !touches(inner) || unrolls_completely(cond, inner, at.checked_sub(1).map(|b| &body[b])),
        Stmt::ForLoop(_, _, inner) => !touches(inner),
        Stmt::IfElse(_, then, other) => {
            let mut reaches = Vec::new();
            reaches_in(std::slice::from_ref(s), &mut reaches);
            reaches.iter().all(|(a, index)| a != array || whole_product(index).is_some())
                && pinned_everywhere(then, array)
                && other.as_deref().is_none_or(|o| pinned_everywhere(o, array))
        }
        _ => {
            let mut reaches = Vec::new();
            reaches_in(std::slice::from_ref(s), &mut reaches);
            reaches.iter().all(|(a, index)| a != array || whole_product(index).is_some())
        }
    })
}

fn holds_loop(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::While(..) | Stmt::ForLoop(..) => true,
        Stmt::IfElse(_, then, els) => holds_loop(then) || els.as_deref().is_some_and(holds_loop),
        _ => false,
    })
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

#[derive(Clone, Copy)]
enum Spelling {
    Called,
    Dotted,
}

fn spelling_of(range: &Expr) -> Spelling {
    match range {
        Expr::Range(..) => Spelling::Dotted,
        _ => Spelling::Called,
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
        if self.unsigned.names.contains(name) {
            self.unsigned_vars.insert(v.index());
        }
        self.vars.insert(name.to_string(), v);
        v
    }

    fn get(&mut self, var: Variable) -> Value {
        let v = self.fb.use_var(var);
        if self.unsigned_vars.contains(&var.index()) {
            self.below_two_to_63(v);
        }
        v
    }

    fn set(&mut self, var: Variable, val: Value) {
        if self.unsigned_vars.contains(&var.index()) != self.tagged.contains(&val) {
            self.below_two_to_63(val);
        }
        self.fb.def_var(var, val);
    }

    fn below_two_to_63(&mut self, v: Value) {
        let past = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, v, 0);
        self.overflow(past);
    }

    fn as_unsigned(&mut self, v: Value) -> Value {
        if self.tagged.contains(&v) {
            return v;
        }
        if self.constant_of(v).is_none_or(|k| k < 0) {
            self.below_two_to_63(v);
        }
        let copied = self.fb.ins().iadd_imm_s(v, 0);
        self.tagged.insert(copied);
        copied
    }

    fn unsigned_op(&mut self, op: Op, a: Value, b: Value) -> Value {
        let (a, b) = (self.as_unsigned(a), self.as_unsigned(b));
        let (r, past) = match op {
            Op::Add => self.fb.ins().uadd_overflow(a, b),
            Op::Sub => self.fb.ins().usub_overflow(a, b),
            _ => self.fb.ins().umul_overflow(a, b),
        };
        self.overflow(past);
        self.tagged.insert(r);
        r
    }

    fn lower_unsigned(&mut self, e: &Expr) -> Result<Value, String> {
        if let Expr::BinOp(op @ (Op::Add | Op::Sub | Op::Mul), a, b) = e {
            let (la, lb) = (self.lower_unsigned(a)?, self.lower_unsigned(b)?);
            return Ok(self.unsigned_op(*op, la, lb));
        }
        let never_below_zero = self.interval_of(e).least.is_some_and(|k| k >= 0);
        match self.lower_kept(e)? {
            (v, Kind::Int) if never_below_zero && !self.tagged.contains(&v) => {
                let copied = self.fb.ins().iadd_imm_s(v, 0);
                self.tagged.insert(copied);
                Ok(copied)
            }
            (v, Kind::Int) => Ok(self.as_unsigned(v)),
            (_, k) => Err(format!("a {k:?} is not held unsigned")),
        }
    }

    fn unsigned_binop(&mut self, op: Op, a: Value, b: Value, divisor: &Expr) -> Option<(Value, Kind)> {
        match op {
            Op::Add | Op::Sub | Op::Mul => Some((self.unsigned_op(op, a, b), Kind::Int)),
            Op::Mod => {
                let a = self.as_unsigned(a);
                if let Some(by) = literal(divisor).filter(|&k| k > 0) {
                    let k = self.fb.ins().iconst(types::I64, by);
                    return Some((self.fb.ins().urem(a, k), Kind::Int));
                }
                if self.tagged.contains(&b) {
                    return None;
                }
                if self.raised_by(b).is_some() {
                    let mask = self.fb.ins().iadd_imm_s(b, -1);
                    return Some((self.fb.ins().band(a, mask), Kind::Int));
                }
                self.positive(divisor).then(|| (self.fb.ins().urem(a, b), Kind::Int))
            }
            _ => {
                let c = self.unsigned_order(op, a, b)?;
                Some((self.cond_to_bool(c), Kind::Bool))
            }
        }
    }

    fn unsigned_order(&mut self, op: Op, a: Value, b: Value) -> Option<Value> {
        let cc = match op {
            Op::Lt => IntCC::UnsignedLessThan,
            Op::Lte => IntCC::UnsignedLessThanOrEqual,
            Op::Gt => IntCC::UnsignedGreaterThan,
            Op::Gte => IntCC::UnsignedGreaterThanOrEqual,
            Op::Eq => IntCC::Equal,
            Op::Neq => IntCC::NotEqual,
            _ => return None,
        };
        let (a, b) = (self.as_unsigned(a), self.as_unsigned(b));
        Some(self.fb.ins().icmp(cc, a, b))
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
            self.set(depth, incoming);
            self.depth = Some(depth);
        }
        let args: Vec<Value> = self.fb.block_params(entry)[1 + passed..].to_vec();
        for (i, p) in params.iter().enumerate() {
            let kind = self.kind_of(p);
            let incoming = self.given.map_or(kind, |given| given[i]);
            let v = self.fb.declare_var(self.ty(kind));
            let bound = match self.result {
                Some(buffer) => self.load_slot(buffer, i, incoming),
                None => args[i],
            };
            let bound = match (kind, incoming) {
                (Kind::Value, Kind::Value) => bound,
                (Kind::Value, typed) => self.box_typed(bound, typed),
                _ => bound,
            };
            if self.unsigned.names.contains(p) {
                self.unsigned_vars.insert(v.index());
                self.tagged.insert(bound);
            }
            self.set(v, bound);
            self.vars.insert(p.clone(), v);
        }
        if self.width == Width::Narrow {
            for (p, given) in params.iter().zip(self.proved_in.clone()) {
                self.learn_interval(p, given);
                if let Some(k) = given.least.filter(|&k| given.most == Some(k))
                    && self.kind_of(p) == Kind::Int
                {
                    let held = self.fb.ins().iconst(types::I64, k);
                    self.set(self.vars[p], held);
                }
            }
        }
        if self.result.is_none() {
            let kinds: Vec<Kind> = params.iter().map(|p| self.kind_of(p)).collect();
            let lent = arrays::lent_params(params, &kinds, body, self.lending);
            self.own_lent = params.iter().zip(lent).filter(|(_, l)| *l).map(|(p, _)| p.clone()).collect();
        }
        self.find_frames(params, body);
        self.declare_arrays(params, body)?;
        self.declare_values();
        self.read_globals(params, body);
        let init = self.zero_of(self.ret_kind);
        self.set(self.retval, init);
        if self.width == Width::Float && self.notes {
            let noted = self.fb.declare_var(types::I8);
            let none = self.fb.ins().iconst(types::I8, 0);
            self.set(noted, none);
            self.noted = Some(noted);
        }

        if self.tracks_depth()
            && let Some(limit) = self.limits.call_depth
        {
            self.enter_depth(limit as i64);
        }
        if let Some(op) = self.accumulates {
            self.begin_accumulating(op);
        }

        self.lower_top(body)?;
        if let Some(top) = self.top {
            self.fb.seal_block(top);
        }
        if !self.terminated {
            self.fb.ins().jump(self.exit, &[]);
        }
        self.fb.switch_to_block(self.exit);
        self.fb.seal_block(self.exit);
        self.release_all();
        self.release_values();
        self.store_note();
        let rv = self.get(self.retval);
        let none = self.fb.ins().iconst(types::I64, 0);
        self.finish(rv, none);

        if self.fails {
            self.fb.switch_to_block(self.fail_exit);
            self.fb.seal_block(self.fail_exit);
            let [code, a, b] = self.fb.block_params(self.fail_exit) else { unreachable!("the failure exit takes a code and two operands") };
            let (code, a, b) = (*code, *a, *b);
            self.release_all();
            self.release_values();
            self.store_note();
            let _ = self.call_rt("acord_fail", &[self.state, code, a, b]);
            let nothing = self.nothing_of(self.ret_kind)?;
            let failed = self.fb.ins().iconst(types::I64, 1);
            self.finish(nothing, failed);
        }
        Ok(())
    }

    pub(super) fn fail_in_place(&mut self, code: i64, a: Value, b: Value) -> Result<(), String> {
        let code = self.fb.ins().iconst(types::I64, code);
        self.release_all();
        self.release_values();
        self.store_note();
        let _ = self.call_rt("acord_fail", &[self.state, code, a, b]);
        let nothing = self.nothing_of(self.ret_kind)?;
        let failed = self.fb.ins().iconst(types::I64, 1);
        self.finish(nothing, failed);
        Ok(())
    }

    fn tracks_depth(&self) -> bool {
        self.counts_depth
    }

    fn finish(&mut self, value: Value, failed: Value) {
        match self.result {
            Some(buffer) => {
                self.fb.ins().store(MemFlagsData::trusted(), value, buffer, self.result_at);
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
        let proved = facts::proved_range(kind, self.proved_in.get(index)).is_some();
        self.fb.ins().load(ty, facts::slot_flags(kind, proved), buffer, index as i32 * SLOT)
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
        self.depth.map(|depth| self.get(depth))
    }

    fn enter_depth(&mut self, limit: i64) {
        let depth = self.depth.expect("a function under a depth limit carries its depth");
        let held = self.get(depth);
        let next = self.fb.ins().iadd_imm_s(held, 1);
        self.set(depth, next);
        let within = self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit);
        let zero = self.f64c(0.0);
        self.guard(within, CALL_DEPTH, zero, zero);
    }

    fn probe_depth(&mut self, below: i64) {
        let Some(limit) = self.limits.call_depth.filter(|_| self.tracks_depth()) else { return };
        let depth = self.depth.expect("a function under a depth limit carries its depth");
        let held = self.get(depth);
        let next = self.fb.ins().iadd_imm_s(held, below);
        let within = self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit as i64);
        let zero = self.f64c(0.0);
        self.guard(within, CALL_DEPTH, zero, zero);
    }

    fn depth_once_for(&mut self, calls: Value) {
        let Some(limit) = self.limits.call_depth.filter(|_| self.tracks_depth()) else { return };
        let depth = self.depth.expect("a function under a depth limit carries its depth");
        let held = self.get(depth);
        let next = self.fb.ins().iadd_imm_s(held, 1);
        let within = self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit as i64);
        let none = self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, calls, 0);
        let ok = self.fb.ins().bor(within, none);
        let zero = self.f64c(0.0);
        self.guard(ok, CALL_DEPTH, zero, zero);
    }

    fn leave_depth(&mut self) {
        let depth = self.depth.expect("a function under a depth limit carries its depth");
        let held = self.get(depth);
        let back = self.fb.ins().iadd_imm_s(held, -1);
        self.set(depth, back);
    }

    fn begin_accumulating(&mut self, op: Op) {
        let acc = self.var_for(ACC);
        let identity = self.int_const(if op == Op::Mul { 1 } else { 0 });
        self.set(acc, identity);
        let top = self.fb.create_block();
        self.fb.ins().jump(top, &[]);
        self.fb.switch_to_block(top);
        self.top = Some(top);
    }

    fn loop_back(&mut self, e: &Expr) -> Result<bool, String> {
        let (Some(top), Some(op), None) = (self.top, self.accumulates, self.returning) else { return Ok(false) };
        if self.fn_params.iter().any(|p| is_buffer(self.kind_of(p))) {
            return Err("an accumulating function that takes an array is not lowered".into());
        }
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
        let held = self.get(acc);
        let grown = self.checked(op, held, operand);
        if self.tracks_depth()
            && let Some(limit) = self.limits.call_depth
        {
            self.enter_depth(limit as i64);
        }
        self.set(acc, grown);
        for (p, v) in self.fn_params.iter().zip(next) {
            let var = self.vars[p];
            self.set(var, v);
        }
        self.fb.ins().jump(top, &[]);
        self.terminated = true;
        Ok(true)
    }

    pub(super) fn publish_depth(&mut self) {
        if let Some(depth) = self.current_depth() {
            self.fb.ins().store(MemFlagsData::trusted(), depth, self.state, DEPTH_OFFSET);
        }
    }

    fn passes_within_limit(&self, cond: &Expr, body: &[Stmt]) -> bool {
        let Some(max) = self.limits.iterations else { return true };
        let Some((counter, bound, last)) = counted_by(cond) else { return false };
        let Some(step) = least_rise(counter, cond, body).filter(|&s| s >= 1) else { return false };
        if !unchanged_by(bound, body) {
            return false;
        }
        let (Some(first), Some(most)) = (self.interval_of(&Expr::Ident(counter.to_string())).least, self.interval_of(bound).most) else {
            return false;
        };
        let span = i128::from(most) - i128::from(first) + i128::from(last);
        let passes = (span.max(0) + i128::from(step) - 1) / i128::from(step);
        passes <= max as i128
    }

    fn cap(&mut self, cond: &Expr, body: &[Stmt]) -> Result<Option<Cap>, String> {
        let Some(max) = self.limits.iterations else { return Ok(None) };
        let Some((counter, bound, last)) = counted_by(cond) else { return Ok(None) };
        let Some(step) = rising_step(counter, body).filter(|&s| s >= 1) else { return Ok(None) };
        let span = (max as i128 - i128::from(last)) * i128::from(step);
        let whole = |name: &str| self.kind_of(name) == Kind::Int && self.vars.contains_key(name);
        let fits = (0..=i128::from(i64::MAX)).contains(&span);
        if self.width == Width::Float || !fits || !whole(counter) || !arithmetic_of(bound, &whole) || !unchanged_by(bound, body) {
            return Ok(None);
        }
        let highest = self.interval_of(&Expr::Ident(counter.to_string())).most;
        let counter = self.vars[counter];
        let (most, kind) = self.lower_expr(bound)?;
        if kind != Kind::Int {
            return Err(format!("a capped loop's bound lowered to {kind:?}"));
        }
        let first = self.get(counter);
        let reach = self.saturated_sum(first, span, highest);
        let short = self.fb.ins().icmp(IntCC::SignedLessThan, reach, most);
        let end = self.fb.ins().select(short, reach, most);
        let over = self.fb.create_block();
        Ok(Some(Cap { counter, end, strict: last == 0, over }))
    }

    fn saturated_sum(&mut self, first: Value, span: i128, most: Option<i64>) -> Value {
        let ty = self.fb.func.dfg.value_type(first);
        let top = match ty == types::I128 {
            true => i128::MAX,
            false => i128::from(i64::MAX),
        };
        if most.is_some_and(|most| i128::from(most) + span <= top) {
            let span = self.whole_const(ty, span);
            return self.fb.ins().iadd(first, span);
        }
        let room = self.whole_const(ty, top - span);
        let saturates = self.fb.ins().icmp(IntCC::SignedGreaterThan, first, room);
        let span = self.whole_const(ty, span);
        let reached = self.fb.ins().iadd(first, span);
        let top = self.whole_const(ty, top);
        self.fb.ins().select(saturates, top, reached)
    }

    fn whole_const(&mut self, ty: types::Type, n: i128) -> Value {
        match ty == types::I128 {
            true => {
                let low = self.fb.ins().iconst(types::I64, n as i64);
                let high = self.fb.ins().iconst(types::I64, (n >> 64) as i64);
                self.fb.ins().iconcat(low, high)
            }
            false => self.fb.ins().iconst(ty, n as i64),
        }
    }

    fn branch_capped(&mut self, cond: &Expr, cap: &Cap, yes: Block, no: Block) -> Result<(), String> {
        let counter = self.get(cap.counter);
        let cc = match cap.strict {
            true => IntCC::SignedLessThan,
            false => IntCC::SignedLessThanOrEqual,
        };
        let within = self.fb.ins().icmp(cc, counter, cap.end);
        let Expr::BinOp(Op::And, left, rest) = cond else {
            self.fb.ins().brif(within, yes, &[], cap.over, &[]);
            return Ok(());
        };
        let next = self.fb.create_block();
        self.fb.ins().brif(within, next, &[], cap.over, &[]);
        self.fb.switch_to_block(next);
        self.fb.seal_block(next);
        self.right_of(Op::And, left, |l| l.branch(rest, yes, no))
    }

    fn lower_over(&mut self, cond: &Expr, cap: &Cap, after: Block) -> Result<(), String> {
        let max = self.limits.iterations.expect("a capped loop runs under an iteration limit");
        self.fb.switch_to_block(cap.over);
        self.fb.seal_block(cap.over);
        let exceeded = self.fb.create_block();
        self.fb.set_cold_block(exceeded);
        self.branch(cond, exceeded, after)?;
        self.fb.switch_to_block(exceeded);
        self.fb.seal_block(exceeded);
        let limit = self.f64c(max as f64);
        let zero = self.f64c(0.0);
        self.fail_with(LOOP_EXCEEDED, limit, zero);
        Ok(())
    }

    fn pass_or_leave(&mut self, cond: &Expr, cap: Option<&Cap>, yes: Block, no: Block) -> Result<(), String> {
        match cap {
            Some(cap) => self.branch_capped(cond, cap, yes, no),
            None => self.branch(cond, yes, no),
        }
    }

    fn loop_counter(&mut self) -> Option<(Variable, usize)> {
        let max = self.limits.iterations?;
        let left = self.fb.declare_var(types::I64);
        let all = self.fb.ins().iconst(types::I64, max as i64);
        self.set(left, all);
        Some((left, max))
    }

    fn count_iteration(&mut self, counter: Option<(Variable, usize)>) {
        let Some((left, max)) = counter else { return };
        let remaining = self.get(left);
        let limit = self.f64c(max as f64);
        let zero = self.f64c(0.0);
        self.guard(remaining, LOOP_EXCEEDED, limit, zero);
        let fewer = self.fb.ins().iadd_imm_s(remaining, -1);
        self.set(left, fewer);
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

    pub(super) fn guard(&mut self, ok: Value, code: i64, a: Value, b: Value) {
        let fail_b = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.set_cold_block(fail_b);
        self.fb.ins().brif(ok, cont, &[], fail_b, &[]);
        self.fb.switch_to_block(fail_b);
        self.fb.seal_block(fail_b);
        self.fail_with(code, a, b);
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    fn fail_with(&mut self, code: i64, a: Value, b: Value) {
        let code = self.fb.ins().iconst(types::I64, code);
        self.fb.ins().jump(self.fail_exit, &[code.into(), a.into(), b.into()]);
        self.fails = true;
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
        self.lower_seq_within(stmts, 0..stmts.len())
    }

    fn lower_seq_within(&mut self, stmts: &[Stmt], within: std::ops::Range<usize>) -> Result<(), String> {
        for (i, s) in stmts.iter().enumerate().take(within.end).skip(within.start) {
            if self.terminated {
                break;
            }
            self.start = match (i.checked_sub(1).map(|p| &stmts[p]), s) {
                (Some(Stmt::Let(name, _, e) | Stmt::Assign(name, e)), Stmt::While(..)) => {
                    whole_product(e).or_else(|| self.one_value(&Expr::Ident(name.clone()))).map(|k| (name.clone(), k))
                }
                _ => None,
            };
            self.path.push(i);
            self.lower_stmt(s)?;
            self.path.pop();
        }
        Ok(())
    }

    fn lower_seq_tail(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        self.lower_seq_tail_from(stmts, 0)
    }

    fn lower_seq_tail_from(&mut self, stmts: &[Stmt], from: usize) -> Result<(), String> {
        if let Some((last, prefix)) = stmts.split_last() {
            self.lower_seq_within(stmts, from.min(prefix.len())..prefix.len())?;
            if !self.terminated {
                self.path.push(prefix.len());
                self.lower_tail(last)?;
                self.path.pop();
            }
        }
        Ok(())
    }

    fn lower_top(&mut self, body: &[Stmt]) -> Result<(), String> {
        if self.select_returns(body)? {
            return Ok(());
        }
        let Some(from) = self.straight_reads(body) else {
            return self.lower_seq_tail(body);
        };
        self.lower_seq_within(body, 0..from)?;
        if self.terminated {
            return Ok(());
        }
        let spans = self.straight_reads_from(&body[from..]);
        match spans.is_empty() {
            false => self.lower_straight(body, from, &spans),
            true => self.lower_seq_tail_from(body, from),
        }
    }

    fn straight_reads(&self, body: &[Stmt]) -> Option<usize> {
        if self.width != Width::Narrow || self.rounds_as_floats() {
            return None;
        }
        let looped = body.iter().rposition(|s| holds_loop(std::slice::from_ref(s))).map_or(0, |at| at + 1);
        (looped..body.len())
            .map(|from| (from, self.straight_reads_from(&body[from..]).iter().map(|(_, ats)| ats.len()).sum::<usize>()))
            .filter(|&(_, reads)| reads >= 2)
            .max_by_key(|&(from, reads)| (reads, std::cmp::Reverse(from)))
            .map(|(from, _)| from)
    }

    fn straight_reads_from<'e>(&self, region: &'e [Stmt]) -> Vec<(&'e str, Vec<&'e Expr>)> {
        let assigned = assigned_names(region);
        let shared = match region.split_last() {
            Some((Stmt::Return(Expr::Ident(_)) | Stmt::ExprStmt(Expr::Ident(_)), before)) => shared_in_body(before),
            _ => shared_in_body(region),
        };
        let mut written = HashSet::new();
        written_in_body(region, &mut written);
        let mut seen = Vec::new();
        unbranched_accesses(region, &mut seen);
        let candidates: Vec<(&str, &Expr)> = seen
            .into_iter()
            .filter(|(array, at)| {
                let kind = self.kind_of(array);
                let steady = affine(at).is_some_and(|form| {
                    form.factors.iter().all(|(_, factor, _)| {
                        let (mut names, mut read) = (Vec::new(), Vec::new());
                        names_in(factor, &mut names);
                        arrays_read(factor, &mut read);
                        read.is_empty() && names.iter().all(|n| !assigned.contains(n.as_str()))
                    })
                });
                let unshared = !(written.contains(*array) && shared.contains(*array));
                is_array(kind) && !matches!(kind, Kind::Tuple(_)) && !assigned.contains(array) && unshared && !self.covered(array, at) && steady
            })
            .collect();
        let mut arrays: Vec<&str> = Vec::new();
        for (array, _) in &candidates {
            if !arrays.contains(array) {
                arrays.push(array);
            }
        }
        let mut kept = Vec::new();
        for array in arrays {
            let ats: Vec<&Expr> = candidates.iter().filter(|(a, _)| *a == array).map(|(_, at)| *at).collect();
            let forms: Vec<Affine> = ats.iter().map(|at| affine(at).expect("a straight read's index is affine")).collect();
            for spanned in exact_spans(&forms) {
                let members: Vec<&Affine> = spanned.iter().map(|&i| &forms[i]).collect();
                let multiplied = members.iter().flat_map(|form| &form.factors).any(|(key, _, _)| members.iter().any(|form| form.coefficient(key) != members[0].coefficient(key)));
                if multiplied {
                    kept.push((array, spanned.into_iter().map(|i| ats[i]).collect()));
                }
            }
        }
        kept
    }

    fn lower_straight(&mut self, body: &[Stmt], from: usize, spans: &[(&str, Vec<&Expr>)]) -> Result<(), String> {
        let mut checks = Vec::new();
        let mut placed = HashMap::new();
        let mut written = HashSet::new();
        written_in_body(&body[from..], &mut written);
        for (array, ats) in spans {
            self.array_var(array)?;
            if written.contains(*array) {
                self.make_unique(array)?;
            }
            let len = self.get(self.spans[*array].len);
            let forms: Vec<Affine> = ats.iter().map(|at| affine(at).expect("a straight read's index is affine")).collect();
            let members: Vec<&Affine> = forms.iter().collect();
            let ((lowest, highest), values) = self.chained_span(&members, &mut checks)?;
            checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, lowest, 0));
            checks.push(self.fb.ins().icmp(IntCC::SignedLessThan, highest, len));
            for (at, value) in ats.iter().zip(values) {
                placed.insert(spread_key(at), value);
            }
        }
        let fits = checks.into_iter().reduce(|all, check| self.fb.ins().band(all, check)).expect("a straight region checks its reads");
        let fast = self.fb.create_block();
        let slow = self.fb.create_block();
        let mut joined = None;
        self.fb.ins().brif(fits, fast, &[], slow, &[]);
        let before = (self.bounds.clone(), self.assigned.clone(), self.unique.clone());
        self.fb.switch_to_block(fast);
        self.fb.seal_block(fast);
        self.placed = placed;
        let ran = self.region(|l| l.lower_seq_tail_from(body, from));
        self.placed.clear();
        ran?;
        self.join_unless_ended(&mut joined);
        (self.bounds, self.assigned, self.unique) = before;
        self.fb.switch_to_block(slow);
        self.fb.seal_block(slow);
        self.checked += 1;
        let ran = self.region(|l| l.lower_seq_tail_from(body, from));
        self.checked -= 1;
        ran?;
        self.join_unless_ended(&mut joined);
        self.terminated = joined.is_none();
        if let Some(joined) = joined {
            self.fb.switch_to_block(joined);
            self.fb.seal_block(joined);
        }
        Ok(())
    }

    fn join_unless_ended(&mut self, joined: &mut Option<Block>) {
        if !self.terminated {
            let to = *joined.get_or_insert_with(|| self.fb.create_block());
            self.fb.ins().jump(to, &[]);
        }
        self.terminated = false;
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
            Some((_, _, kind)) if is_buffer(kind) => return Err("a closure that returns an array is not lowered".into()),
            Some((_, slot, kind)) => (slot, kind),
            None => (self.retval, self.ret_kind),
        };
        let (v, k) = match is_buffer(kind) {
            true if is_empty_array(e) => {
                (self.empty_of(kind), kind)
            }
            true => {
                let held: Vec<&str> = self.spans.keys().filter(|n| !is_hidden(n)).map(String::as_str).collect();
                self.moving = movable(e, &held, self.typed);
                let owned = self.owned_array_as(e, kind, self.ranges.result_class(self.fn_name));
                self.moving.clear();
                let (v, k) = owned?;
                (self.fit_array(v, k, kind)?, kind)
            }
            false if kind == Kind::Value => {
                let held = self.boxed_of(e)?;
                if self.returning.is_none() {
                    self.observe(held);
                }
                (held, Kind::Value)
            }
            false => {
                let (v, k) = self.lower_expr(e)?;
                match self.returning.is_none() && speculated(k, kind) {
                    true => (self.expect_kind(v, k, kind), kind),
                    false => (v, k),
                }
            }
        };
        let v = self.coerce(v, k, kind)?;
        self.set(slot, v);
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
            Stmt::Let(name, ann, e) | Stmt::Const(name, ann, e) => {
                if ann.is_some() && held_annotation(ann.as_deref()).is_none() {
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
                if k == Kind::Value {
                    self.drop_values(&[v]);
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
        self.rebound(name, Some(e));
        if is_buffer(self.kind_of(name)) {
            return self.bind_array(name, e);
        }
        if self.kind_of(name) == Kind::Value {
            return self.bind_value(name, e);
        }
        let v = self.var_for(name);
        let val = match self.unsigned_vars.contains(&v.index()) {
            true => self.lower_unsigned(e)?,
            false => {
                let (val, k) = self.lower_expr(e)?;
                self.coerce(val, k, self.kind_of(name))?
            }
        };
        self.set(v, val);
        self.learn(name, e);
        Ok(())
    }

    fn rebound(&mut self, name: &str, def: Option<&Expr>) {
        self.unchecked.retain(|(a, i)| a != name && i != name);
        self.offsets.retain(|o| !o.reads(name));
        self.boxes.retain(|b| b.kept_through(name, &self.entered));
        self.inlined.retain(|_, def| {
            let mut names = Vec::new();
            names_in(def, &mut names);
            !names.iter().any(|n| n == name)
        });
        let kept = !self.unsigned.names.contains(name);
        match def.filter(|_| kept && self.inlinable.contains(name)) {
            Some(e) => self.inlined.insert(name.to_string(), e.clone()),
            None => self.inlined.remove(name),
        };
        self.held.retain(|_, def| {
            let mut names = Vec::new();
            names_in(def, &mut names);
            !names.iter().any(|n| n == name)
        });
        match def.filter(|_| kept && self.holdable.contains(name)) {
            Some(e) => self.held.insert(name.to_string(), e.clone()),
            None => self.held.remove(name),
        };
    }

    fn lower_if(
        &mut self,
        cond: &Expr,
        then: &[Stmt],
        els: &Option<Vec<Stmt>>,
        tail: bool,
    ) -> Result<(), String> {
        if self.is_value(cond) {
            return self.lower_branches(cond, then, els, tail);
        }
        if let Some(taken) = self.decided(cond) {
            return self.lower_decided(cond, taken, then, els, tail);
        }
        if !tail && self.width != Width::Float && self.select_if(cond, then, els)? {
            return Ok(());
        }
        self.lower_branches(cond, then, els, tail)
    }

    fn lower_decided(&mut self, cond: &Expr, taken: bool, then: &[Stmt], els: &Option<Vec<Stmt>>, tail: bool) -> Result<(), String> {
        self.assume(self.facts_when(cond, taken));
        let (branch, side) = match taken {
            true => (0, then),
            false => (1, els.as_deref().unwrap_or_default()),
        };
        self.region(|l| l.within(branch, |l| if tail { l.lower_seq_tail(side) } else { l.lower_seq(side) }))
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
        self.offsets.retain(|o| !moved.iter().any(|m| o.reads(m)));
    }

    fn lower_while(&mut self, cond: &Expr, body: &[Stmt]) -> Result<(), String> {
        let start = self.start.take();
        if self.is_value(cond) {
            return self.lower_while_body(cond, body, false, None);
        }
        if self.halving_loop(cond, body) {
            return Ok(());
        }
        self.forget_moved(body);
        let assigned = self.assigned.clone();
        let unique = self.unique_through(body)?;
        self.unique = unique.clone();
        let outer_offsets = self.offsets.clone();
        let side = self.boxes.iter().find_map(|b| b.sides.iter().position(|s| std::ptr::eq(*s, cond)).map(|i| b.counters[i + 1].clone()));
        let boxes_before = self.boxes.clone();
        if let Some(counter) = &side {
            self.entered.push(counter.clone());
            self.activate(cond, counter, body)?;
        }
        let ran = match self.versioned(cond, body).map(|v| self.uncovered(v, body)) {
            Some(version) if !version.needless() => self.lower_versioned(cond, body, version, start.as_ref()),
            _ => self.lower_while_body(cond, body, true, start.as_ref()),
        };
        if let Some(counter) = &side {
            self.entered.pop();
            self.boxes = untouched_boxes(boxes_before, body, Some(counter));
        }
        self.offsets = outer_offsets;
        self.assigned = assigned;
        self.unique = unique;
        ran
    }

    fn fresh_through(&self, body: &[Stmt]) -> HashMap<String, Expr> {
        let assigned = assigned_names(body);
        self.held
            .iter()
            .filter(|(_, def)| {
                let mut names = Vec::new();
                names_in(def, &mut names);
                !names.iter().any(|n| assigned.contains(n.as_str()))
            })
            .map(|(name, def)| (name.clone(), def.clone()))
            .collect()
    }

    fn activate(&mut self, cond: &Expr, counter: &str, body: &[Stmt]) -> Result<(), String> {
        let fresh = self.fresh_through(body);
        let innermost: Vec<Boxed> = self.boxes.iter().filter(|b| b.sides.last().is_some_and(|s| std::ptr::eq(*s, cond))).cloned().collect();
        for b in innermost {
            let Some((base, scales)) = box_form(&b.index, &b.counters, &fresh) else { continue };
            if format!("{base:?}") != b.base || !scales.iter().map(|s| format!("{s:?}")).eq(b.scales.iter().cloned()) {
                continue;
            }
            let Some(expanded) = counted_base(&b.index, counter, &fresh) else { continue };
            let mut value = b.at;
            for (outer, by) in b.counters.iter().zip(&b.by).take(b.counters.len() - 1) {
                let (v, k) = self.lower_expr(&Expr::Ident(outer.clone()))?;
                let step = match k {
                    Kind::Int => v,
                    _ => self.fb.ins().fcvt_to_sint_sat(types::I64, v),
                };
                let part = self.fb.ins().imul(step, *by);
                value = self.fb.ins().iadd(value, part);
            }
            let by = *b.by.last().expect("a boxed reach has its innermost counter");
            let (at, scale) = expanded;
            let mut names = b.names.clone();
            names.extend(b.counters.iter().cloned());
            names_in(&at, &mut names);
            self.offsets.push(Offset {
                row: scale.is_none(),
                array: b.array,
                base: format!("{at:?}"),
                scale: scale.map(|s| (format!("{s:?}"), by)),
                counter: counter.to_string(),
                names,
                value,
                boxed: true,
                read: format!("{:?}", b.index),
            });
        }
        Ok(())
    }

    fn uncovered<'e>(&self, mut version: Version<'e>, body: &[Stmt]) -> Version<'e> {
        let fresh = self.fresh_through(body);
        version.offsets.retain(|reach| {
            let (base, scale) = (normal(&reach.base, &fresh), reach.scale.as_ref().map(|s| normal(s, &fresh)));
            let read = format!("{:?}", reach.read);
            !self.offsets.iter().any(|o| o.counter == version.index && o.array == reach.array && o.base == base && o.scale.as_ref().map(|(s, _)| s) == scale.as_ref() && o.read == read)
        });
        version.spreads.retain(|s| !self.spreads.contains(&s.at));
        version
    }

    fn versioned<'e>(&self, cond: &'e Expr, body: &'e [Stmt]) -> Option<Version<'e>> {
        if self.width == Width::Wide || self.checked > 0 {
            return None;
        }
        let counted = match cond {
            Expr::BinOp(Op::And, left, _) => &**left,
            _ => cond,
        };
        let Expr::BinOp(Op::Lt, counter, bound) = counted else { return None };
        let Expr::Ident(index) = &**counter else { return None };
        let assigned = assigned_names(body);
        if !self.steady_bound(bound, &assigned) || !matches!(self.kind_of(index), Kind::Num | Kind::Int) {
            return None;
        }
        let entered = !self.nonnegative_through(index, body);
        if entered && !steps_every_pass(index, body) {
            return None;
        }
        let mut arrays: Vec<String> = Vec::new();
        indexed_by(body, index, &mut arrays);
        arrays.retain(|a| is_array(self.kind_of(a)) && !matches!(self.kind_of(a), Kind::Tuple(_)) && !assigned.contains(a.as_str()));
        arrays.sort();
        arrays.dedup();
        let once = assigned_once(body);
        let defs: HashMap<String, Expr> = body
            .iter()
            .filter_map(|s| match s {
                Stmt::Let(name, None, e) if once.contains(name.as_str()) => Some((name.clone(), e.clone())),
                _ => None,
            })
            .collect();
        let hoists = self.hoists_in(body, &assigned);
        let mut found: Vec<Reach> = Vec::new();
        offset_by(body, index, &defs, &mut found);
        let mut offsets = hoist::per_pass(body, found);
        offsets.retain(|reach| {
            is_array(self.kind_of(&reach.array))
                && !matches!(self.kind_of(&reach.array), Kind::Tuple(_))
                && !assigned.contains(reach.array.as_str())
                && self.steady_base(&reach.base, &assigned, &hoists)
                && reach.scale.as_ref().is_none_or(|s| self.steady_bound(s, &assigned))
                && affine(&reach.base).is_some()
        });
        let mut seen: HashSet<(String, String, String, String)> = HashSet::new();
        offsets.retain(|reach| seen.insert((reach.array.clone(), format!("{:?}", reach.base), format!("{:?}", reach.scale), format!("{:?}", reach.read))));
        let bounded = self.limits.iterations.is_some() && steps_every_pass(index, body) && !self.passes_within_limit(cond, body);
        let calls = body_calls(body, self.typed) && self.limits.call_depth.is_some() && self.tracks_depth();
        let mut nested = defs.clone();
        lets_in(body, &once, &mut nested);
        let (sides, boxed) = match self.boxes.is_empty() {
            true => self.box_plans(index, body, &assigned, &nested),
            false => (Vec::new(), Vec::new()),
        };
        let spreads = match self.width {
            Width::Narrow => self.spreads_in(body, index, bound, &defs, &assigned, &offsets, &hoists),
            _ => Vec::new(),
        };
        let shifts = self.steady_shifts(body, &assigned);
        let inlinable = defs.into_keys().collect();
        let holdable = nested.into_keys().collect();
        (!arrays.is_empty() || !offsets.is_empty() || !boxed.is_empty() || !hoists.is_empty() || !spreads.is_empty() || !shifts.is_empty() || bounded || calls).then(|| Version {
            index: index.clone(),
            bound,
            arrays,
            offsets,
            sides,
            boxed,
            inlinable,
            holdable,
            entered,
            bounded,
            calls,
            hoists,
            spreads,
            shifts,
        })
    }

    fn steady_shifts(&self, body: &[Stmt], assigned: &HashSet<&str>) -> Vec<String> {
        if self.width != Width::Narrow {
            return Vec::new();
        }
        let mut found = Vec::new();
        shifts_in(body, &mut found);
        found.sort_unstable();
        found.dedup();
        found
            .into_iter()
            .filter(|name| !assigned.contains(name) && self.kind_of(name) == Kind::Int && !two_to(self.interval_of(&Expr::Ident(name.to_string()))).fits())
            .map(str::to_string)
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn spreads_in(
        &self,
        body: &[Stmt],
        counter: &str,
        bound: &Expr,
        defs: &HashMap<String, Expr>,
        assigned: &HashSet<&str>,
        offsets: &[Reach],
        hoists: &[hoist::Hoist],
    ) -> Vec<Spread> {
        let mut inside = self.kept_through(body);
        match self.counter_range(counter, bound, body) {
            Some(range) => inside.insert(counter.to_string(), range),
            None => inside.remove(counter),
        };
        let offset = |array: &str, at: &Expr| {
            counted_base(at, counter, defs).is_some_and(|(base, scale)| {
                offsets.iter().any(|reach| {
                    reach.array == array
                        && format!("{:?}", reach.base) == format!("{base:?}")
                        && format!("{:?}", reach.scale) == format!("{scale:?}")
                        && format!("{:?}", reach.read) == format!("{at:?}")
                })
            })
        };
        let mut seen = Vec::new();
        unbranched_accesses(body, &mut seen);
        let mut found: Vec<Spread> = Vec::new();
        for (array, at) in seen {
            let kind = self.kind_of(array);
            let counted = matches!(at, Expr::Ident(i) if i == counter);
            let hoisted = hoists.iter().any(|h| h.reads(array, at));
            if !is_array(kind) || matches!(kind, Kind::Tuple(_)) || assigned.contains(array) || counted || hoisted || offset(array, at) || self.covered(array, at) {
                continue;
            }
            let (steady, moving): (Vec<_>, Vec<_>) = split(at, defs).into_iter().partition(|(_, e)| self.steady_bound(e, assigned));
            let moving: Vec<(bool, Expr)> = moving.into_iter().map(|(positive, e)| (positive, seen_through(&e, defs, &mut Vec::new()))).collect();
            let known = |e: &Expr| {
                let mut names = Vec::new();
                names_in(e, &mut names);
                let mut read = Vec::new();
                arrays_read(e, &mut read);
                names.iter().all(|n| !assigned.contains(n.as_str()) || (n == counter && inside.contains_key(counter)))
                    && read.iter().all(|a| !self.ranges.passed_in_class(self.fn_name, a) && self.ranges.held(self.fn_name, a).fits())
            };
            if !moving.iter().all(|(_, e)| known(e)) {
                continue;
            }
            let reach = moving.iter().fold(Interval::exactly(0), |reach, (positive, e)| {
                combined(if *positive { Op::Add } else { Op::Sub }, reach, self.interval_in(e, &inside))
            });
            let (Some(least), Some(most)) = (reach.least, reach.most) else { continue };
            if most.checked_sub(least).is_none_or(|width| width >= WIDEST_REACH) {
                continue;
            }
            let base = summed(steady.iter()).unwrap_or(Expr::Num(0.0));
            found.push(Spread { array: array.to_string(), at: spread_key(at), base, least, most });
        }
        found
    }

    fn counter_range(&self, counter: &str, bound: &Expr, body: &[Stmt]) -> Option<Interval> {
        let last = matches!(body.last(), Some(Stmt::Assign(name, _)) if name == counter);
        rising_step(counter, body).filter(|&step| step >= 1 && last)?;
        let first = self.interval_of(&Expr::Ident(counter.to_string())).least?;
        let below = self.interval_of(bound).most?.checked_sub(1)?;
        Some(Interval::between(first, below))
    }

    fn box_plans<'e>(&self, index: &str, body: &'e [Stmt], assigned: &HashSet<&str>, defs: &HashMap<String, Expr>) -> (Vec<Side<'e>>, Vec<BoxPlan>) {
        let mut boxing = Boxing { assigned, defs, sites: assignment_sites(body), sides: Vec::new(), plans: Vec::new() };
        self.sides_in(body, &[index.to_string()], &[], &mut boxing);
        (boxing.sides, boxing.plans)
    }

    fn sides_in<'e>(&self, body: &'e [Stmt], counters: &[String], path: &[usize], boxing: &mut Boxing<'_, 'e>) {
        for (at, s) in body.iter().enumerate() {
            match s {
                Stmt::While(cond, inner) => {
                    let Some(side) = self.side(body, at, cond, inner, boxing) else { continue };
                    let counters = [counters, std::slice::from_ref(&side.counter)].concat();
                    let path = [path, &[boxing.sides.len()]].concat();
                    boxing.sides.push(side);
                    let mut reaches = Vec::new();
                    reaches_in(inner, &mut reaches);
                    for (array, index) in reaches {
                        if let Some(plan) = self.box_plan(array, index, &counters, &path, boxing)
                            && !boxing.plans.iter().any(|p| p.same(&plan))
                        {
                            boxing.plans.push(plan);
                        }
                    }
                    self.sides_in(inner, &counters, &path, boxing);
                }
                Stmt::IfElse(_, then, els) => {
                    self.sides_in(then, counters, path, boxing);
                    if let Some(els) = els {
                        self.sides_in(els, counters, path, boxing);
                    }
                }
                _ => {}
            }
        }
    }

    fn side<'e>(&self, body: &'e [Stmt], at: usize, cond: &'e Expr, inner: &[Stmt], boxing: &Boxing) -> Option<Side<'e>> {
        let Expr::BinOp(Op::Lt, counter, bound) = cond else { return None };
        let Expr::Ident(counter) = &**counter else { return None };
        let from = match body.get(at.checked_sub(1)?)? {
            Stmt::Let(name, _, e) | Stmt::Assign(name, e) if name == counter => e,
            _ => return None,
        };
        (matches!(self.kind_of(counter), Kind::Num | Kind::Int)
            && self.steady_bound(from, boxing.assigned)
            && self.steady_bound(bound, boxing.assigned)
            && steps_every_pass(counter, inner)
            && boxing.sites.get(counter.as_str()) == Some(&2))
        .then(|| Side { counter: counter.clone(), cond, from, bound })
    }

    fn box_plan(&self, array: String, index: Expr, counters: &[String], path: &[usize], boxing: &Boxing) -> Option<BoxPlan> {
        let kind = self.kind_of(&array);
        if !is_array(kind) || matches!(kind, Kind::Tuple(_)) || boxing.assigned.contains(array.as_str()) {
            return None;
        }
        counted_base(&index, counters.last()?, boxing.defs)?;
        let (base, scales) = box_form(&index, counters, boxing.defs)?;
        let absent = |s: &Option<Expr>| matches!(s, Some(Expr::Num(z)) if *z == 0.0);
        let steady = self.steady_bound(&base, boxing.assigned) && scales.iter().flatten().all(|s| self.steady_bound(s, boxing.assigned));
        let computed = seen_through(&index, boxing.defs, &mut Vec::new());
        (steady && affine(&base).is_some() && scales.last().is_some_and(|s| !absent(s))).then(|| BoxPlan { array, index, computed, path: path.to_vec(), base, scales })
    }

    fn entry_count(&mut self, version: &Version, checks: &mut Vec<Value>) -> Result<Option<Value>, String> {
        if !version.entered {
            return Ok(None);
        }
        let (v, k) = self.lower_expr(&Expr::Ident(version.index.clone()))?;
        let (first, whole) = self.whole_index(v, k);
        checks.extend(whole);
        Ok(Some(first))
    }

    fn whole_index(&mut self, v: Value, kind: Kind) -> (Value, Option<Value>) {
        match kind {
            Kind::Int => (v, None),
            _ => {
                let i = self.fb.ins().fcvt_to_sint_sat(types::I64, v);
                let back = self.fb.ins().fcvt_from_sint(F64, i);
                (i, Some(self.fb.ins().fcmp(FloatCC::Equal, back, v)))
            }
        }
    }

    fn whole_expr(&mut self, e: &Expr, checks: &mut Vec<Value>) -> Result<Value, String> {
        if let Some(k) = whole_product(e) {
            return Ok(self.fb.ins().iconst(types::I64, k));
        }
        let (v, k) = self.lower_expr(e)?;
        let (at, whole) = self.whole_index(v, k);
        checks.extend(whole);
        Ok(at)
    }

    fn offsets_checked(&mut self, version: &Version, reaches: &[Reach], first: Option<Value>, checks: &mut Vec<Value>) -> Result<Vec<Offset>, String> {
        let mut found = Vec::new();
        if reaches.is_empty() {
            return Ok(found);
        }
        let count = self.whole_expr(version.bound, checks)?;
        checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, count, 0));
        if self.rounds_as_floats() {
            let start = first.unwrap_or_else(|| self.fb.ins().iconst(types::I64, 0));
            let last = self.fb.ins().iadd_imm_s(count, -1);
            for reach in reaches {
                self.exact_float_span(&reach.computed, &[(&version.index, start, last)], checks)?;
            }
        }
        let mut groups: Vec<(&String, &Option<Expr>, Vec<&Reach>)> = Vec::new();
        for reach in reaches {
            let shared = format!("{:?}", reach.scale);
            match groups.iter_mut().find(|(a, s, _)| **a == reach.array && format!("{s:?}") == shared) {
                Some((_, _, reaches)) => reaches.push(reach),
                None => groups.push((&reach.array, &reach.scale, vec![reach])),
            }
        }
        for (array, scale, reaches) in groups {
            self.array_var(array)?;
            let len = self.get(self.spans[array].len);
            let scaled = match scale {
                Some(scale) => {
                    let by = self.whole_expr(scale, checks)?;
                    checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, by, 0));
                    Some((format!("{scale:?}"), by))
                }
                None => None,
            };
            let forms: Vec<Affine> = reaches.iter().map(|r| affine(&r.base).expect("a versioned reach has an affine base")).collect();
            for spanned in exact_spans(&forms) {
                let members: Vec<&Affine> = spanned.iter().map(|&i| &forms[i]).collect();
                let (span, ats) = self.affine_span(&members, checks)?;
                self.reach_checked(span, len, count, (first, scaled.as_ref().map(|(_, by)| *by)), checks);
                for (reach, at) in spanned.into_iter().map(|i| reaches[i]).zip(ats) {
                    let mut names = Vec::new();
                    names_in(&reach.base, &mut names);
                    if let Some(scale) = scale {
                        names_in(scale, &mut names);
                    }
                    found.push(Offset {
                        row: scale.is_none(),
                        array: array.clone(),
                        base: format!("{:?}", reach.base),
                        scale: scaled.clone(),
                        counter: version.index.clone(),
                        names,
                        value: at,
                        boxed: false,
                        read: format!("{:?}", reach.read),
                    });
                }
            }
        }
        Ok(found)
    }

    fn affine_span(&mut self, forms: &[&Affine], checks: &mut Vec<Value>) -> Result<(Spanned, Vec<Value>), String> {
        let mut factors: Vec<(&str, &Expr)> = Vec::new();
        for (key, factor, _) in forms.iter().flat_map(|f| &f.factors) {
            if !factors.iter().any(|(k, _)| k == key) {
                factors.push((key, factor));
            }
        }
        let steady = |times: &[i64]| times.iter().all(|&t| t == times[0]);
        let mut shared: Vec<(i64, &Expr)> = Vec::new();
        let mut varying: Vec<(&Expr, Vec<i64>)> = Vec::new();
        for (key, factor) in factors {
            let times: Vec<i64> = forms.iter().map(|f| f.coefficient(key)).collect();
            match steady(&times) {
                true => shared.push((times[0], factor)),
                false => varying.push((factor, times)),
            }
        }
        let constants: Vec<i64> = forms.iter().map(|f| f.constant).collect();
        let constant = match steady(&constants) {
            true => constants[0],
            false => 0,
        };
        let summed = self.exact_sum(constant, &shared, checks)?;
        let (mut lowest, mut highest) = (summed, summed);
        let mut apart = (0, 0);
        let mut ats = vec![summed; forms.len()];
        for (factor, times) in varying {
            let by = self.whole_expr(factor, checks)?;
            let low = self.checked_times(by, *times.iter().min().expect("a group holds a reach"), checks);
            let high = self.checked_times(by, *times.iter().max().expect("a group holds a reach"), checks);
            let least = self.fb.ins().smin(low, high);
            let most = self.fb.ins().smax(low, high);
            lowest = self.checked_sum(lowest, least, checks);
            highest = self.checked_sum(highest, most, checks);
            for (at, times) in ats.iter_mut().zip(times) {
                let part = self.fb.ins().imul_imm_s(by, times);
                *at = self.fb.ins().iadd(*at, part);
            }
        }
        if !steady(&constants) {
            let least = self.fb.ins().iconst(types::I64, *constants.iter().min().expect("a group holds a reach"));
            let most = self.fb.ins().iconst(types::I64, *constants.iter().max().expect("a group holds a reach"));
            lowest = self.summed_apart(lowest, least, &mut apart.0, checks);
            highest = self.summed_apart(highest, most, &mut apart.1, checks);
            for (at, constant) in ats.iter_mut().zip(constants) {
                *at = self.fb.ins().iadd_imm_s(*at, constant);
            }
        }
        Ok((Spanned { lowest, highest, low_apart: apart.0, high_apart: apart.1 }, ats))
    }

    fn chained_span(&mut self, forms: &[&Affine], checks: &mut Vec<Value>) -> Result<((Value, Value), Vec<Value>), String> {
        let mut keys: Vec<(&str, &Expr)> = Vec::new();
        for (key, factor, _) in forms.iter().flat_map(|form| &form.factors) {
            if !keys.iter().any(|(k, _)| k == key) {
                keys.push((key, factor));
            }
        }
        let (varying, factor) = keys
            .iter()
            .copied()
            .find(|(key, _)| forms.iter().any(|form| form.coefficient(key) != forms[0].coefficient(key)))
            .expect("a chained span multiplies one factor by more than one coefficient");
        let shared: Vec<(i64, &Expr)> = keys.iter().filter(|(key, _)| *key != varying).map(|&(key, factor)| (forms[0].coefficient(key), factor)).collect();
        let along: Vec<i64> = forms.iter().map(|form| form.coefficient(varying)).collect();
        let by = self.whole_expr(factor, checks)?;
        checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, by, 0));
        let summed = self.exact_sum(forms[0].constant, &shared, checks)?;
        let mut order: Vec<usize> = (0..forms.len()).collect();
        order.sort_by_key(|&at| along[at]);
        let mut values = vec![summed; forms.len()];
        let mut previous: Option<(i64, Value)> = None;
        let mut lowest = None;
        for at in order {
            let value = match previous {
                Some((was, value)) if was == along[at] => value,
                Some((was, value)) => {
                    let step = self.checked_times(by, along[at] - was, checks);
                    self.checked_sum(value, step, checks)
                }
                None if along[at] == 0 => summed,
                None => {
                    let first = self.checked_times(by, along[at], checks);
                    self.checked_sum(summed, first, checks)
                }
            };
            values[at] = value;
            lowest.get_or_insert(value);
            previous = Some((along[at], value));
        }
        let lowest = lowest.expect("a span holds a read");
        let highest = previous.expect("a span holds a read").1;
        Ok(((lowest, highest), values))
    }

    fn exact_sum(&mut self, constant: i64, parts: &[(i64, &Expr)], checks: &mut Vec<Value>) -> Result<Value, String> {
        let mut summed = (constant != 0 || self.width == Width::Float).then(|| self.fb.ins().iconst(types::I64, constant));
        for &(times, factor) in parts {
            let by = self.whole_expr(factor, checks)?;
            let part = self.checked_times(by, times, checks);
            summed = Some(match summed {
                Some(summed) => self.checked_sum(summed, part, checks),
                None => part,
            });
        }
        Ok(summed.unwrap_or_else(|| self.fb.ins().iconst(types::I64, 0)))
    }

    fn rounds_as_floats(&self) -> bool {
        self.width == Width::Float && !self.notes
    }

    fn exact_float_span(&mut self, e: &Expr, counters: &[(&str, Value, Value)], checks: &mut Vec<Value>) -> Result<(Value, Value), String> {
        let (low, high) = match e {
            Expr::Ident(name) if let Some(&(_, first, last)) = counters.iter().find(|(c, _, _)| c == name) => {
                (self.fb.ins().fcvt_from_sint(F64, first), self.fb.ins().fcvt_from_sint(F64, last))
            }
            Expr::BinOp(op @ (Op::Add | Op::Sub | Op::Mul), a, b) => {
                let (a_low, a_high) = self.exact_float_span(a, counters, checks)?;
                let (b_low, b_high) = self.exact_float_span(b, counters, checks)?;
                match op {
                    Op::Add => (self.fb.ins().fadd(a_low, b_low), self.fb.ins().fadd(a_high, b_high)),
                    Op::Sub => (self.fb.ins().fsub(a_low, b_high), self.fb.ins().fsub(a_high, b_low)),
                    _ => {
                        let corners = [(a_low, b_low), (a_low, b_high), (a_high, b_low), (a_high, b_high)].map(|(x, y)| self.fb.ins().fmul(x, y));
                        let low = corners.into_iter().reduce(|m, c| self.fb.ins().fmin(m, c)).expect("a product has four corners");
                        let high = corners.into_iter().reduce(|m, c| self.fb.ins().fmax(m, c)).expect("a product has four corners");
                        (low, high)
                    }
                }
            }
            steady => {
                let (v, k) = self.lower_expr(steady)?;
                let v = match k {
                    Kind::Int => self.fb.ins().fcvt_from_sint(F64, v),
                    _ => v,
                };
                let below = self.fb.ins().floor(v);
                checks.push(self.fb.ins().fcmp(FloatCC::Equal, below, v));
                (v, v)
            }
        };
        let least = self.f64c(-EXACT_INT_LIMIT);
        let most = self.f64c(EXACT_INT_LIMIT);
        checks.push(self.fb.ins().fcmp(FloatCC::GreaterThan, low, least));
        checks.push(self.fb.ins().fcmp(FloatCC::LessThan, high, most));
        Ok((low, high))
    }

    fn checked_times(&mut self, v: Value, times: i64, checks: &mut Vec<Value>) -> Value {
        match times {
            0 => self.fb.ins().iconst(types::I64, 0),
            1 => v,
            _ => {
                let times = self.fb.ins().iconst(types::I64, times);
                self.checked_product(v, times, checks)
            }
        }
    }

    fn checked_product(&mut self, a: Value, b: Value, checks: &mut Vec<Value>) -> Value {
        match (self.constant_of(a), self.constant_of(b)) {
            (Some(x), Some(y)) if let Some(k) = x.checked_mul(y) => return self.fb.ins().iconst(types::I64, k),
            (Some(1), _) => return b,
            (_, Some(1)) => return a,
            (Some(0), _) | (_, Some(0)) => return self.fb.ins().iconst(types::I64, 0),
            _ => {}
        }
        let product = self.fb.ins().imul(a, b);
        let high = self.fb.ins().smulhi(a, b);
        let sign = self.fb.ins().sshr_imm_u(product, 63);
        checks.push(self.fb.ins().icmp(IntCC::Equal, high, sign));
        product
    }

    fn one_less(&mut self, v: Value) -> Value {
        match self.constant_of(v).and_then(|k| k.checked_sub(1)) {
            Some(k) => self.fb.ins().iconst(types::I64, k),
            None => self.fb.ins().iadd_imm_s(v, -1),
        }
    }

    fn summed_apart(&mut self, sum: Value, part: Value, constant: &mut i64, checks: &mut Vec<Value>) -> Value {
        let joined = self.constant_of(part).filter(|&k| *constant == 0 || (k >= 0) == (*constant >= 0)).and_then(|k| constant.checked_add(k));
        match joined {
            Some(total) => {
                *constant = total;
                sum
            }
            None => self.checked_sum(sum, part, checks),
        }
    }

    fn checked_sum(&mut self, a: Value, b: Value, checks: &mut Vec<Value>) -> Value {
        match (self.constant_of(a), self.constant_of(b)) {
            (Some(x), Some(y)) if let Some(k) = x.checked_add(y) => return self.fb.ins().iconst(types::I64, k),
            (Some(0), _) => return b,
            (_, Some(0)) => return a,
            _ => {}
        }
        let (sum, overflowed) = self.fb.ins().sadd_overflow(a, b);
        checks.push(self.fb.ins().bxor_imm_u(overflowed, 1));
        sum
    }

    fn reach_checked(&mut self, span: Spanned, len: Value, count: Value, (first, by): (Option<Value>, Option<Value>), checks: &mut Vec<Value>) {
        let Spanned { lowest, highest, mut low_apart, mut high_apart } = span;
        let start = match (first, by) {
            (Some(first), Some(by)) => Some(self.checked_product(first, by, checks)),
            (first, _) => first,
        };
        let least = match start {
            None => lowest,
            Some(first) => self.summed_apart(lowest, first, &mut low_apart, checks),
        };
        let low_apart = self.fb.ins().iconst(types::I64, low_apart);
        let least = self.checked_sum(least, low_apart, checks);
        checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, least, 0));
        let last = self.one_less(count);
        let reach = match by {
            Some(by) => self.checked_product(last, by, checks),
            None => last,
        };
        let most = self.summed_apart(highest, reach, &mut high_apart, checks);
        let high_apart = self.fb.ins().iconst(types::I64, high_apart);
        let most = self.checked_sum(most, high_apart, checks);
        checks.push(self.fb.ins().icmp(IntCC::SignedLessThan, most, len));
    }

    fn steady_base(&self, e: &Expr, assigned: &HashSet<&str>, hoists: &[hoist::Hoist]) -> bool {
        match e {
            Expr::Index(a, i) => matches!(&**a, Expr::Ident(array) if hoists.iter().any(|h| h.reads(array, i))),
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => self.steady_base(a, assigned, hoists) && self.steady_base(b, assigned, hoists),
            _ => self.steady_bound(e, assigned),
        }
    }

    fn steady_bound(&self, e: &Expr, assigned: &HashSet<&str>) -> bool {
        match e {
            Expr::Num(_) => true,
            Expr::Ident(n) => !assigned.contains(n.as_str()) && matches!(self.kind_of(n), Kind::Num | Kind::Int),
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => self.steady_bound(a, assigned) && self.steady_bound(b, assigned),
            Expr::BinOp(Op::Mod, a, b) => nonzero_literal(b).is_some() && self.steady_bound(a, assigned),
            Expr::Call(name, args) => match (name.as_str(), args.as_slice()) {
                ("len", [Expr::Ident(n)]) => !assigned.contains(n.as_str()) && is_buffer(self.kind_of(n)),
                ("floor", [Expr::BinOp(Op::Div, a, b)]) => nonzero_literal(b).is_some() && self.steady_bound(a, assigned),
                _ => false,
            },
            _ => false,
        }
    }

    fn counted_from(&mut self, index: &str) -> Result<Value, String> {
        let (v, k) = self.lower_expr(&Expr::Ident(index.to_string()))?;
        Ok(match k {
            Kind::Int => v,
            _ => {
                let below = self.fb.ins().floor(v);
                self.fb.ins().fcvt_to_sint_sat(types::I64, below)
            }
        })
    }

    fn passes_fit(&mut self, most: Value, kind: Kind, first: Value, highest: Option<i64>, max: usize, checks: &mut Vec<Value>) {
        let span = i64::try_from(max).unwrap_or(i64::MAX);
        let highest = match kind {
            Kind::Int => highest,
            _ => {
                let exact = 1i64 << 53;
                checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, first, (-exact).saturating_sub(span)));
                checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, first, exact.saturating_sub(span)));
                Some(exact.saturating_sub(span))
            }
        };
        let reach = self.saturated_sum(first, i128::from(span), highest);
        checks.push(self.at_most(most, kind, reach));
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

    fn boxes_checked(&mut self, version: &Version, first: Option<Value>, checks: &mut Vec<Value>) -> Result<Vec<Boxed>, String> {
        let mut found = Vec::new();
        if version.boxed.is_empty() {
            return Ok(found);
        }
        let count = self.whole_expr(version.bound, checks)?;
        let start = first.unwrap_or_else(|| self.fb.ins().iconst(types::I64, 0));
        let mut ranges = vec![(start, self.one_less(count))];
        for side in &version.sides {
            let from = self.whole_expr(side.from, checks)?;
            let bound = self.whole_expr(side.bound, checks)?;
            ranges.push((from, self.one_less(bound)));
        }
        for plan in &version.boxed {
            if self.rounds_as_floats() {
                let sides = plan.path.iter().map(|&p| (version.sides[p].counter.as_str(), ranges[p + 1]));
                let counters: Vec<(&str, Value, Value)> = std::iter::once((version.index.as_str(), ranges[0])).chain(sides).map(|(c, (from, to))| (c, from, to)).collect();
                self.exact_float_span(&plan.computed, &counters, checks)?;
            }
            self.array_var(&plan.array)?;
            let len = self.get(self.spans[&plan.array].len);
            let form = affine(&plan.base).expect("a box's base is affine");
            let parts: Vec<(i64, &Expr)> = form.factors.iter().map(|(_, factor, times)| (*times, factor)).collect();
            let at = self.exact_sum(form.constant, &parts, checks)?;
            let (mut lowest, mut highest) = (at, at);
            let (mut low_constant, mut high_constant) = (0, 0);
            let mut by = Vec::new();
            let mut names = Vec::new();
            names_in(&plan.base, &mut names);
            for (scale, range) in plan.scales.iter().zip(std::iter::once(0).chain(plan.path.iter().map(|p| p + 1))) {
                let s = match scale {
                    Some(scale) => {
                        names_in(scale, &mut names);
                        self.whole_expr(scale, checks)?
                    }
                    None => self.fb.ins().iconst(types::I64, 1),
                };
                checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, s, 0));
                let (from, to) = ranges[range];
                let low = self.checked_product(from, s, checks);
                let high = self.checked_product(to, s, checks);
                lowest = self.summed_apart(lowest, low, &mut low_constant, checks);
                highest = self.summed_apart(highest, high, &mut high_constant, checks);
                by.push(s);
            }
            let (low_constant, high_constant) = (self.fb.ins().iconst(types::I64, low_constant), self.fb.ins().iconst(types::I64, high_constant));
            lowest = self.checked_sum(lowest, low_constant, checks);
            highest = self.checked_sum(highest, high_constant, checks);
            checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, lowest, 0));
            checks.push(self.fb.ins().icmp(IntCC::SignedLessThan, highest, len));
            let sides: Vec<&Side> = plan.path.iter().map(|&p| &version.sides[p]).collect();
            found.push(Boxed {
                array: plan.array.clone(),
                index: plan.index.clone(),
                counters: std::iter::once(version.index.clone()).chain(sides.iter().map(|s| s.counter.clone())).collect(),
                sides: sides.iter().map(|s| s.cond as *const Expr).collect(),
                base: format!("{:?}", plan.base),
                scales: plan.scales.iter().map(|s| format!("{s:?}")).collect(),
                at,
                by,
                names,
            });
        }
        Ok(found)
    }

    fn prechecked(&mut self, version: &Version) -> Result<Prechecked, String> {
        let (most, kind) = self.lower_expr(version.bound)?;
        let mut checks = Vec::new();
        for a in &version.arrays {
            self.array_var(a)?;
            let len = self.get(self.spans[a].len);
            checks.push(self.at_most(most, kind, len));
        }
        let first = self.entry_count(version, &mut checks)?;
        if let Some(first) = first
            && !version.arrays.is_empty()
        {
            checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, first, 0));
        }
        let (through_hoists, steady): (Vec<Reach>, Vec<Reach>) = version.offsets.iter().cloned().partition(|reach| hoist::reads_an_element(&reach.base));
        let offsets = self.offsets_checked(version, &steady, first, &mut checks)?;
        let boxes = self.boxes_checked(version, first, &mut checks)?;
        let hoists = self.hoists_checked(version.hoists.clone(), &mut checks)?;
        let spreads = self.spreads_checked(&version.spreads, &mut checks)?;
        for name in &version.shifts {
            let (exponent, _) = self.lower_expr(&Expr::Ident(name.clone()))?;
            checks.push(self.fb.ins().icmp_imm_u(IntCC::UnsignedLessThanOrEqual, exponent, 62));
        }
        if version.bounded {
            let max = self.limits.iterations.expect("a bounded loop runs under an iteration limit");
            let start = match first {
                Some(first) => first,
                None => self.counted_from(&version.index)?,
            };
            let highest = self.interval_of(&Expr::Ident(version.index.clone())).most;
            self.passes_fit(most, kind, start, highest, max, &mut checks);
        }
        if version.calls
            && let Some(limit) = self.limits.call_depth.filter(|_| self.tracks_depth())
            && let Some(depth) = self.current_depth()
        {
            let next = self.fb.ins().iadd_imm_s(depth, 1);
            checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, next, limit as i64));
        }
        let fits = checks.into_iter().reduce(|all, check| self.fb.ins().band(all, check));
        Ok(Prechecked { fits, offsets, boxes, hoists, spreads, first, through_hoists })
    }

    fn spreads_checked(&mut self, spreads: &[Spread], checks: &mut Vec<Value>) -> Result<Vec<usize>, String> {
        let mut found = Vec::new();
        for spread in spreads {
            self.array_var(&spread.array)?;
            let len = self.get(self.spans[&spread.array].len);
            let base = self.whole_expr(&spread.base, checks)?;
            let least = self.fb.ins().iconst(types::I64, spread.least);
            let lowest = self.checked_sum(base, least, checks);
            checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, lowest, 0));
            let most = self.fb.ins().iconst(types::I64, spread.most);
            let highest = self.checked_sum(base, most, checks);
            checks.push(self.fb.ins().icmp(IntCC::SignedLessThan, highest, len));
            found.push(spread.at);
        }
        Ok(found)
    }

    fn lower_versioned(&mut self, cond: &Expr, body: &[Stmt], version: Version, start: Option<&(String, i64)>) -> Result<(), String> {
        let Prechecked { fits, mut offsets, boxes, hoists, spreads, first, through_hoists } = self.prechecked(&version)?;
        let fits = match fits {
            Some(fits) => fits,
            None if !through_hoists.is_empty() => self.fb.ins().iconst(types::I8, 1),
            None => return self.lower_while_body(cond, body, false, start),
        };
        let loaded = self.fb.create_block();
        let slow = self.fb.create_block();
        let joined = self.fb.create_block();
        self.fb.ins().brif(fits, loaded, &[], slow, &[]);
        let before = (self.bounds.clone(), self.assigned.clone(), self.unique.clone());
        self.fb.switch_to_block(loaded);
        self.fb.seal_block(loaded);
        let hoisted = self.hoisted.len();
        self.load_hoisted(hoists)?;
        if !through_hoists.is_empty() {
            let mut checks = Vec::new();
            offsets.extend(self.offsets_checked(&version, &through_hoists, first, &mut checks)?);
            let reached = checks.into_iter().reduce(|all, check| self.fb.ins().band(all, check));
            if let Some(reached) = reached {
                let fast = self.fb.create_block();
                self.fb.ins().brif(reached, fast, &[], slow, &[]);
                self.fb.switch_to_block(fast);
                self.fb.seal_block(fast);
            }
        }
        self.assume(version.shifts.iter().map(|name| (name.clone(), Interval::between(0, 62))).collect());
        let outer = self.unchecked.clone();
        let outer_offsets = self.offsets.clone();
        let outer_spreads = self.spreads.clone();
        let outer_boxes = self.boxes.clone();
        let outer_inlinable = std::mem::replace(&mut self.inlinable, version.inlinable.clone());
        let outer_inlined = std::mem::take(&mut self.inlined);
        self.unchecked.extend(version.arrays.iter().map(|a| (a.clone(), version.index.clone())));
        self.offsets.extend(offsets);
        self.spreads.extend(spreads);
        let rooted = !boxes.is_empty();
        let outer_held = match rooted {
            true => Some((std::mem::take(&mut self.held), std::mem::replace(&mut self.holdable, version.holdable.clone()))),
            false => None,
        };
        self.boxes.extend(boxes);
        self.entered.push(version.index.clone());
        let ran = self.region(|l| l.lower_while_body(cond, body, !version.bounded, start));
        self.hoisted.truncate(hoisted);
        self.entered.pop();
        if let Some((held, holdable)) = outer_held {
            (self.held, self.holdable) = (held, holdable);
        }
        self.unchecked = outer.clone();
        self.offsets = outer_offsets;
        self.spreads = outer_spreads;
        self.boxes = outer_boxes;
        self.inlinable = outer_inlinable;
        self.inlined = outer_inlined;
        ran?;
        self.fb.ins().jump(joined, &[]);
        (self.bounds, self.assigned, self.unique) = before;
        self.fb.switch_to_block(slow);
        self.fb.seal_block(slow);
        self.checked += 1;
        let ran = self.region(|l| l.lower_while_body(cond, body, true, start));
        self.checked -= 1;
        ran?;
        self.unchecked = outer;
        self.fb.ins().jump(joined, &[]);
        self.fb.switch_to_block(joined);
        self.fb.seal_block(joined);
        Ok(())
    }

    fn reaches_a_pinned_frame_block(&self, body: &[Stmt]) -> bool {
        let small = |array: &str| {
            self.frame_slot(array).is_some_and(|slot| self.fb.func.sized_stack_slots[slot].size as i64 - i64::from(super::arrt::DATA) <= SMALL_FRAME_BLOCK)
        };
        let mut reaches = Vec::new();
        reaches_through(body, &mut reaches);
        reaches.iter().any(|(array, _)| self.pinned_frames.contains(array) && small(array))
    }

    fn unrolled_passes(&self, cond: &Expr, body: &[Stmt], start: Option<&(String, i64)>) -> Option<i64> {
        let (counter, from) = start?;
        if self.checked > 0 && !self.reaches_a_pinned_frame_block(body) {
            return None;
        }
        let Expr::BinOp(Op::Lt, c, bound) = cond else { return None };
        if !matches!(&**c, Expr::Ident(name) if name == counter) {
            return None;
        }
        let changed = assigned_names(body);
        let mut read = Vec::new();
        names_in(bound, &mut read);
        if read.iter().any(|name| changed.contains(name.as_str())) {
            return None;
        }
        let to = self.one_value(bound)?;
        let step = rising_step(counter, body).filter(|&s| s >= 1)?;
        let span = (i128::from(to) - i128::from(*from)).max(0);
        let passes = (span + i128::from(step) - 1) / i128::from(step);
        let short = (1..=UNROLLED_PASSES).contains(&passes) && unrolled_size(body).is_some_and(|n| unrolls_at(passes, n));
        let limited = self.limits.iterations.is_some_and(|max| passes > max as i128);
        (short && !limited).then_some(passes as i64)
    }

    fn one_value(&self, e: &Expr) -> Option<i64> {
        if let Some(k) = whole_product(e) {
            return Some(k);
        }
        let held = self.interval_of(e);
        held.least.filter(|&k| self.width == Width::Narrow && held.most == Some(k))
    }

    fn lower_unrolled(&mut self, body: &[Stmt], passes: i64) -> Result<(), String> {
        let (offsets, unchecked) = (self.offsets.clone(), self.unchecked.clone());
        let boxes = untouched_boxes(self.boxes.clone(), body, None);
        for _ in 0..passes {
            if self.terminated {
                break;
            }
            self.offsets = offsets.clone();
            self.unchecked = unchecked.clone();
            self.boxes = boxes.clone();
            self.within(0, |l| l.lower_seq(body))?;
        }
        Ok(())
    }

    fn lower_while_body(&mut self, cond: &Expr, body: &[Stmt], counted: bool, start: Option<&(String, i64)>) -> Result<(), String> {
        let limited = counted && !self.passes_within_limit(cond, body);
        if self.copied(cond, body, limited)? || self.filled(cond, body, limited)? {
            return Ok(());
        }
        if let Some(passes) = self.unrolled_passes(cond, body, start) {
            return self.lower_unrolled(body, passes);
        }
        let cap = match limited {
            true => self.cap(cond, body)?,
            false => None,
        };
        let iterations = match limited && cap.is_none() {
            true => self.loop_counter(),
            false => None,
        };
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.pass_or_leave(cond, cap.as_ref(), body_b, after)?;

        let kept = self.carried_through(Repeats::While(cond), body);
        self.bounds = kept.clone();
        self.assume(self.facts_when(cond, true));
        self.fb.switch_to_block(body_b);
        self.count_iteration(iterations);
        self.terminated = false;
        self.within(0, |l| l.lower_seq(body))?;
        if !self.terminated {
            self.pass_or_leave(cond, cap.as_ref(), body_b, after)?;
        }
        self.fb.seal_block(body_b);
        self.bounds = kept;
        if let Some(cap) = &cap {
            self.lower_over(cond, cap, after)?;
        }
        self.assume(self.facts_when(cond, false));

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    fn lower_for(&mut self, var: &str, iter: &Expr, body: &[Stmt]) -> Result<(), String> {
        let before = self.vars.get(var).copied().map(|v| (v, self.get(v)));
        let outer = self.bounds.get(var).copied();
        self.forget_moved(body);
        let assigned = self.assigned.clone();
        let unique = self.unique_through(body)?;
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
            Some((v, held)) => self.set(v, held),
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
        let mut outside = self.carried_through(Repeats::Over(iter), body);
        let start = outside.remove(var);
        self.bounds = outside.clone();
        let ran = match self.kind_of(var) {
            Kind::Value => self.lower_value_for(var, iter, body),
            _ => self.lower_loop_over(var, iter, ends, start, body, before),
        };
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
            Some((a, b)) => self.lower_for_range(var, a, b, spelling_of(iter), start, body, before),
            None => self.lower_for_array(var, iter, body, before),
        }
    }

    pub(super) fn is_whole(&mut self, v: Value) -> Value {
        let cut = self.fb.ins().trunc(v);
        let fraction = self.fb.ins().fsub(v, cut);
        let zero = self.f64c(0.0);
        self.fb.ins().fcmp(FloatCC::Equal, fraction, zero)
    }

    pub(super) fn proved_whole(&self, e: &Expr) -> bool {
        match e {
            Expr::Num(n) => n.fract() == 0.0,
            Expr::Ident(name) if self.stepping.iter().any(|s| s == name) => true,
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => self.proved_whole(a) && self.proved_whole(b),
            _ => self.statically_integral(Some(e)) && !self.integral.uses_params(e, self.fn_name, self.fn_params),
        }
    }

    pub(super) fn whole_or_fail(&mut self, e: &Expr, v: Value, code: i64) {
        if self.proved_whole(e) {
            return;
        }
        let whole = self.is_whole(v);
        let none = self.f64c(0.0);
        self.guard(whole, code, v, none);
    }

    pub(super) fn whole_slot(&mut self, e: &Expr, v: Value, code: i64) -> Value {
        self.whole_or_fail(e, v, code);
        self.fb.ins().fcvt_to_sint_sat(types::I64, v)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_for_range(
        &mut self,
        var: &str,
        a: &Expr,
        b: &Expr,
        spelling: Spelling,
        start: Option<Interval>,
        body: &[Stmt],
        before: Option<Value>,
    ) -> Result<(), String> {
        let var_kind = self.kind_of(var);
        let (lo, hi) = match var_kind {
            Kind::Int => {
                let lo = self.lower_index_bound(a, spelling)?;
                let hi = self.lower_index_bound(b, spelling)?;
                let (flo, fhi) = (self.float_of(lo), self.float_of(hi));
                self.check_range_size(flo, fhi);
                (lo, hi)
            }
            _ => {
                let lo = self.lower_num(a)?;
                self.stop_past_exact(a, lo, spelling);
                let hi = self.lower_num(b)?;
                self.stop_past_exact(b, hi, spelling);
                self.whole_or_fail(a, lo, RANGE_BOUND_NOT_WHOLE);
                self.whole_or_fail(b, hi, RANGE_BOUND_NOT_WHOLE);
                self.check_range_size(lo, hi);
                (lo, hi)
            }
        };
        let counter = self.fb.declare_var(self.ty(var_kind));
        self.set(counter, lo);
        let iv = self.var_for(var);

        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let cur = self.get(counter);
        let c = match var_kind {
            Kind::Int => self.fb.ins().icmp(IntCC::SignedLessThan, cur, hi),
            _ => self.fb.ins().fcmp(FloatCC::LessThan, cur, hi),
        };
        self.fb.ins().brif(c, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        let cur = self.get(counter);
        self.set(iv, cur);
        if let Some(k) = start {
            self.bounds.insert(var.to_string(), k);
        }
        self.terminated = false;
        self.frames.push(Frame {
            var_kind,
            shape: LiveShape::Range { counter, kind: var_kind, hi },
            before,
        });
        let stepping = !assigned_names(body).contains(var);
        if stepping {
            self.stepping.push(var.to_string());
        }
        let ran = self.within(0, |l| l.lower_seq(body));
        if stepping {
            self.stepping.pop();
        }
        ran?;
        self.frames.pop();
        if !self.terminated {
            let cur = self.get(counter);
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
            self.set(counter, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        Ok(())
    }

    fn lower_index_bound(&mut self, e: &Expr, spelling: Spelling) -> Result<Value, String> {
        let (v, k) = self.lower_expr(e)?;
        match k {
            Kind::Int => {
                let none = self.f64c(0.0);
                match spelling {
                    Spelling::Called if !self.interval_of(e).exact_in_floats().fits() => {
                        let held = self.held_as_a_number(v);
                        self.guard(held, RANGE_EXPECTS_NUMBERS, none, none);
                    }
                    Spelling::Dotted if self.width == Width::Wide && !self.interval_of(e).fits() => {
                        let narrow = self.fb.ins().ireduce(types::I64, v);
                        let back = self.fb.ins().sextend(types::I128, narrow);
                        let held = self.fb.ins().icmp(IntCC::Equal, back, v);
                        self.guard(held, RANGE_REQUIRES_TWO_NUMBERS, none, none);
                    }
                    Spelling::Called | Spelling::Dotted => {}
                }
                Ok(v)
            }
            Kind::Num => {
                self.stop_past_exact(e, v, spelling);
                let narrow = self.whole_slot(e, v, RANGE_BOUND_NOT_WHOLE);
                Ok(self.widen(narrow))
            }
            other => Err(format!("a range bound of {other:?} is not lowered")),
        }
    }

    fn stop_past_exact(&mut self, e: &Expr, v: Value, spelling: Spelling) {
        if self.interval_of(e).exact_in_floats().fits() {
            return;
        }
        let Some(past) = self.noted_past_exact(v) else { return };
        let exact = self.fb.ins().icmp_imm_s(IntCC::Equal, past, 0);
        let refused = match spelling {
            Spelling::Called => RANGE_EXPECTS_NUMBERS,
            Spelling::Dotted => RANGE_REQUIRES_TWO_NUMBERS,
        };
        let none = self.f64c(0.0);
        self.guard(exact, refused, none, none);
    }

    fn held_as_a_number(&mut self, v: Value) -> Value {
        let wide = self.fb.func.dfg.value_type(v) == types::I128;
        let mut bound = |k: i64| {
            let narrow = self.fb.ins().iconst(types::I64, k);
            match wide {
                true => self.fb.ins().sextend(types::I128, narrow),
                false => narrow,
            }
        };
        let (top, bottom) = (bound(EXACT_INT_LIMIT as i64), bound(-(EXACT_INT_LIMIT as i64)));
        let below = self.fb.ins().icmp(IntCC::SignedLessThanOrEqual, v, top);
        let above = self.fb.ins().icmp(IntCC::SignedGreaterThanOrEqual, v, bottom);
        self.fb.ins().band(below, above)
    }

    fn lower_for_array(&mut self, var: &str, iter: &Expr, body: &[Stmt], before: Option<Value>) -> Result<(), String> {
        let (items, kind) = self.owned_array(iter)?;
        let elem_kind = self
            .element(kind)
            .filter(|&elem| !is_buffer(elem))
            .ok_or_else(|| format!("for-loop iterable is {kind:?}, not a range or an array of scalars"))?;
        let holder = arrays::holder_name(iter);
        self.hidden.insert(holder.clone(), kind);
        self.put_array(&holder, items)?;
        let span = self.spans[&holder];
        let (data, len) = (self.get(span.data), self.get(span.len));
        let idx = self.fb.declare_var(types::I64);
        let zero = self.fb.ins().iconst(types::I64, 0);
        self.set(idx, zero);
        let elem = self.var_for(var);
        let limit = self.limits.iterations.and_then(|max| i64::try_from(max).ok());
        let end = match limit {
            Some(max) => {
                let most = self.fb.ins().iconst(types::I64, max);
                let short = self.fb.ins().icmp(IntCC::SignedLessThan, len, most);
                self.fb.ins().select(short, len, most)
            }
            None => len,
        };

        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        let over = limit.map(|_| self.fb.create_block());
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let cur = self.get(idx);
        let c = self.fb.ins().icmp(IntCC::SignedLessThan, cur, end);
        self.fb.ins().brif(c, body_b, &[], over.unwrap_or(after), &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        let cur = self.get(idx);
        let x = self.load_element(data, cur, kind);
        let x = self.coerce(x, elem_kind, self.kind_of(var))?;
        self.set(elem, x);
        self.terminated = false;
        self.frames.push(Frame {
            var_kind: elem_kind,
            shape: LiveShape::Array { items, kind, idx },
            before,
        });
        self.within(0, |l| l.lower_seq(body))?;
        self.frames.pop();
        if !self.terminated {
            let cur = self.get(idx);
            let next = self.fb.ins().iadd_imm_s(cur, 1);
            self.set(idx, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);
        if let (Some(over), Some(max)) = (over, limit) {
            self.fb.switch_to_block(over);
            self.fb.seal_block(over);
            let exceeded = self.fb.create_block();
            self.fb.set_cold_block(exceeded);
            let cur = self.get(idx);
            let left = self.fb.ins().icmp(IntCC::SignedLessThan, cur, len);
            self.fb.ins().brif(left, exceeded, &[], after, &[]);
            self.fb.switch_to_block(exceeded);
            self.fb.seal_block(exceeded);
            let limit = self.f64c(max as f64);
            let zero = self.f64c(0.0);
            self.fail_with(LOOP_EXCEEDED, limit, zero);
        }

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
                let base = self.unsigned_zero(base);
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
                self.nonzero_or_fail(den, d, Kind::Num);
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
        if self.is_value(cond) {
            let c = self.value_truth(cond)?;
            self.fb.ins().brif(c, yes, &[], no, &[]);
            return Ok(());
        }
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
        if self.is_value(e) {
            return self.value_truth(e);
        }
        let divides = match self.width {
            Width::Float => self.divides_evenly(e)?,
            Width::Narrow | Width::Wide => self.whole_divides(e)?,
        };
        if let Some(v) = divides {
            return Ok(v);
        }
        if let Expr::BinOp(op @ (Op::And | Op::Or), a, b) = e {
            return self.cond_through(*op, a, b);
        }
        if let Expr::BinOp(op @ (Op::Eq | Op::Neq), a, b) = e
            && is_condition(a)
            && is_condition(b)
        {
            let (ta, tb) = (self.lower_cond(a)?, self.lower_cond(b)?);
            let cc = if *op == Op::Eq { IntCC::Equal } else { IntCC::NotEqual };
            return Ok(self.fb.ins().icmp(cc, ta, tb));
        }
        if let Expr::BinOp(op, a, b) = e && float_cc(op).is_some() {
            let (la, ka) = self.lower_kept(a)?;
            let (lb, kb) = self.lower_kept(b)?;
            if ka == Kind::Int
                && kb == Kind::Int
                && (self.tagged.contains(&la) || self.tagged.contains(&lb))
                && let Some(c) = self.unsigned_order(*op, la, lb)
            {
                return Ok(c);
            }
            for v in [la, lb] {
                if self.tagged.contains(&v) {
                    self.below_two_to_63(v);
                }
            }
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

    fn cond_through(&mut self, op: Op, a: &Expr, b: &Expr) -> Result<Value, String> {
        let ta = self.lower_cond(a)?;
        let right = self.fb.create_block();
        let decided = self.fb.create_block();
        self.fb.append_block_param(decided, types::I8);
        match op {
            Op::And => self.fb.ins().brif(ta, right, &[], decided, &[ta.into()]),
            _ => self.fb.ins().brif(ta, decided, &[ta.into()], right, &[]),
        };
        self.fb.switch_to_block(right);
        self.fb.seal_block(right);
        let tb = self.right_of(op, a, |l| l.lower_cond(b))?;
        self.fb.ins().jump(decided, &[tb.into()]);
        self.fb.switch_to_block(decided);
        self.fb.seal_block(decided);
        Ok(self.fb.block_params(decided)[0])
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
            Kind::Value => {
                let truth = self.truth_of_value(v);
                Ok(self.cond_to_bool(truth))
            }
            Kind::Str
            | Kind::NumArray
            | Kind::IntArray(_)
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
        let (v, k) = self.lower_kept(e)?;
        if self.tagged.contains(&v) {
            self.below_two_to_63(v);
        }
        Ok((v, k))
    }

    fn lower_kept(&mut self, e: &Expr) -> Result<(Value, Kind), String> {
        if self.is_value(e) {
            return Ok((self.lower_value(e)?, Kind::Value));
        }
        match e {
            Expr::Num(n) if self.width != Width::Float && whole_literal(*n) => Ok((self.int_const(*n as i64), Kind::Int)),
            Expr::Num(n) => Ok((self.f64c(*n), Kind::Num)),
            Expr::Bool(b) => {
                let v = self.f64c(if *b { 1.0 } else { 0.0 });
                Ok((v, Kind::Bool))
            }
            Expr::Str(s) => Ok((self.lower_str_lit(s), Kind::Str)),
            Expr::Ident(name) if !self.vars.contains_key(name) && let Some(acord_core::interp::Value::Number(k)) = builtin_constant(name) => {
                Ok((self.f64c(k), Kind::Num))
            }
            Expr::Ident(name) => {
                let v = *self.vars.get(name).ok_or_else(|| format!("unknown var {name}"))?;
                let k = self.kind_of(name);
                if is_buffer(k) {
                    return Ok((self.array_var(name)?, k));
                }
                let read = self.fb.use_var(v);
                if self.unsigned_vars.contains(&v.index()) {
                    self.tagged.insert(read);
                }
                Ok((read, k))
            }
            Expr::UnaryOp(Op::Neg, a)
                if self.width != Width::Float && matches!(**a, Expr::Num(n) if whole_literal(n) && n != 0.0) =>
            {
                let Expr::Num(n) = **a else { unreachable!() };
                Ok((self.int_const(-(n as i64)), Kind::Int))
            }
            Expr::UnaryOp(Op::Neg, a) => match self.lower_expr(a)? {
                (v, Kind::Int) => Ok((self.negated(a, v), Kind::Int)),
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
            Expr::Array(xs) => self.lower_array_lit(xs, None, None),
            Expr::Index(a, i) => {
                if let Some(found) = self.hoisted_read(a, i) {
                    return Ok(found);
                }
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
                let ret = *self.fn_ret.get(&mangled).ok_or_else(|| format!("{mangled}'s return kind is not known"))?;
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
        if let Some(noted) = self.noted {
            let held = self.get(noted);
            let exact = self.fb.ins().icmp_imm_s(IntCC::Equal, held, 0);
            let none = self.f64c(0.0);
            self.guard(exact, CRATE_BEFORE_PAST_EXACT, none, none);
        }
        let called = self.called_crate(fref, mangled, arg_vals, ret);
        if self.noted.is_some() {
            let called = self.fb.ins().iconst(types::I64, 1);
            self.fb.ins().store(MemFlagsData::trusted(), called, self.state, CALLED_CRATE_OFFSET);
        }
        called
    }

    fn called_crate(&mut self, fref: FuncRef, mangled: &str, arg_vals: &[(Value, Kind)], ret: Kind) -> Value {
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
        if crate::decomposer::strrt::returns_text(name) {
            let text = facts::passed(Kind::Str, &self.layouts.borrow()).expect("text is passed under a contract");
            return self.call_rt_returning(name, args, text);
        }
        let fref = self.import(self.rt_ids[name]);
        let call = self.fb.ins().call(fref, args);
        self.fb.inst_results(call)[0]
    }

    fn call_rt_returning(&mut self, name: &str, args: &[Value], fact: Fact) -> Value {
        let fref = self.imports.get_returning(self.fb.func, self.rt_ids[name], fact);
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
            | Kind::IntArray(_)
            | Kind::StrArray
            | Kind::BoolArray
            | Kind::Handle
            | Kind::Struct(_)
            | Kind::Array(_)
            | Kind::Tuple(_)
            | Kind::Unit
            | Kind::Value => return Err(format!("{k:?} in string coercion is not lowered")),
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
        let (la, ka) = self.lower_kept(a)?;
        if op == Op::Add && ka == Kind::Str {
            return self.extend_text(a, la, b);
        }
        let (lb, kb) = self.lower_kept(b)?;
        if ka == Kind::Int
            && kb == Kind::Int
            && (self.tagged.contains(&la) || self.tagged.contains(&lb))
            && let Some(done) = self.unsigned_binop(op, la, lb, b)
        {
            return Ok(done);
        }
        for v in [la, lb] {
            if self.tagged.contains(&v) {
                self.below_two_to_63(v);
            }
        }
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
                        None => {
                            let base = self.unsigned_zero(la);
                            self.call_rt("acord_pow", &[base, lb])
                        }
                    },
                };
                self.note_past_exact(v, a, b);
                (v, Kind::Num)
            }
            Op::Div => (self.checked_div(la, lb, b), Kind::Num),
            Op::Mod => {
                self.nonzero_or_fail(b, lb, Kind::Num);
                (self.trunc_rem(la, lb, Some(a), Some(b)), Kind::Num)
            }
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
        let Some(e) = e else { return false };
        let at = e as *const Expr as usize;
        if let Some(&whole) = self.whole_seen.borrow().get(&at) {
            return whole;
        }
        let whole = match e {
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => self.statically_integral(Some(a)) && self.statically_integral(Some(b)),
            _ => self.integral.expr_is_integral(e, self.fn_name, self.fn_params),
        };
        self.whole_seen.borrow_mut().insert(at, whole);
        whole
    }

    fn unsigned_zero(&mut self, v: Value) -> Value {
        let signed = self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, SIGNED_ZERO_OFFSET);
        let zero = self.f64c(0.0);
        let plus = self.fb.ins().fadd(v, zero);
        self.fb.ins().select(signed, v, plus)
    }

    fn note_past_exact(&mut self, v: Value, a: &Expr, b: &Expr) {
        if self.statically_integral(Some(a)) && self.statically_integral(Some(b)) {
            self.noted_past_exact(v);
        }
    }

    fn noted_past_exact(&mut self, v: Value) -> Option<Value> {
        let noted = self.noted?;
        let magnitude = self.fb.ins().fabs(v);
        let lim = self.f64c(EXACT_INT_LIMIT);
        let past = self.fb.ins().fcmp(FloatCC::GreaterThanOrEqual, magnitude, lim);
        let held = self.get(noted);
        let either = self.fb.ins().bor(held, past);
        self.set(noted, either);
        Some(past)
    }

    fn store_note(&mut self) {
        let Some(noted) = self.noted else { return };
        let held = self.get(noted);
        let note = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.set_cold_block(note);
        self.fb.ins().brif(held, note, &[], cont, &[]);
        self.fb.switch_to_block(note);
        self.fb.seal_block(note);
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
        if name == INLINED_DEPTH {
            self.probe_depth(marked_depth(args)?);
            return Ok((self.zero_of(Kind::Num), Kind::Num));
        }
        if self.typed.contains(name) {
            return self.call_user(call, name, args);
        }
        if let Some((higher, def)) = typed_higher(name, args) {
            return match (self.width, higher) {
                (Width::Float, _) | (_, TypedHigher::Map | TypedHigher::Filter) => self.lower_higher(higher, def, args, None, None),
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
        if VALUE_BUILTINS.contains(&name) {
            return self.value_call(name, args);
        }
        match (name, args) {
            ("push", [items, value]) => self.push_onto(items, value, None),
            ("range", [from, to]) => self.range_of(from, to, None),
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
                Kind::Num | Kind::Bool => self.fb.ins().bitcast(types::I64, MemFlagsData::new(), v),
                Kind::Str => {
                    let _ = self.call_rt("acord_struct_keep", &[v]);
                    v
                }
                Kind::Struct(_) => v,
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
        let idx = self.fb.ins().iconst(types::I64, index as i64);
        let word = self.call_rt("acord_struct_get", &[tv, idx]);
        Ok(match fkind {
            Kind::Num => (self.fb.ins().bitcast(F64, MemFlagsData::new(), word), Kind::Num),
            Kind::Bool => (self.fb.ins().bitcast(F64, MemFlagsData::new(), word), Kind::Bool),
            Kind::Str => {
                self.retain(word);
                (word, Kind::Str)
            }
            Kind::Struct(_) => (word, fkind),
            _ => return Err(format!("struct field '{name}' of {fkind:?} is not lowered")),
        })
    }

    fn least_or_most(&mut self, name: &str, a: &Expr, b: &Expr) -> Result<Value, String> {
        let a = self.lower_num(a)?;
        let b = self.lower_num(b)?;
        let toward = match name {
            "min" => FloatCC::LessThan,
            _ => FloatCC::GreaterThan,
        };
        let b_wins = self.fb.ins().fcmp(toward, b, a);
        let kept = self.fb.ins().select(b_wins, b, a);
        let a_missing = self.fb.ins().fcmp(FloatCC::Unordered, a, a);
        Ok(self.fb.ins().select(a_missing, b, kept))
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
        if let ("min" | "max", [a, b]) = (name, args) {
            return Ok(Some((self.least_or_most(name, a, b)?, Kind::Num)));
        }
        let [arg] = args else { return Ok(None) };
        let borrowed = match arg {
            Expr::Ident(n) if is_buffer(self.kind_of(n)) => self.borrow_array(arg)?,
            _ => {
                let (v, kind) = self.lower_expr(arg)?;
                self.borrow_lowered(arg, v, kind)?
            }
        };
        let ok = match name {
            "len" => matches!(borrowed.kind, Kind::NumArray | Kind::IntArray(_) | Kind::StrArray | Kind::Array(_) | Kind::Tuple(_) | Kind::Str),
            "avg" => borrowed.kind == Kind::NumArray,
            _ => matches!(borrowed.kind, Kind::NumArray | Kind::IntArray(_)),
        };
        if !ok {
            return Err(format!("{name}() on {:?} declines", borrowed.kind));
        }
        if sym.is_empty() {
            let len = match borrowed.kind {
                Kind::Str => {
                    let handle = self.handle_of(&borrowed);
                    self.char_count(&borrowed, handle, self.is_steady(arg)).1
                }
                _ => borrowed.len,
            };
            let counted = self.count(len);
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
        if matches!(borrowed.kind, Kind::IntArray(_)) {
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
                let b = self.unsigned_zero(b);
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
                let (a, b) = match name {
                    "atan2" => (self.unsigned_zero(a), self.unsigned_zero(b)),
                    _ => (a, b),
                };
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
                let a = self.unsigned_zero(a);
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

fn nest_size(inner_bound: &str) -> Result<Option<i128>, String> {
    let source = format!(
        "fn f(xs, n) {{\n    let s = 0\n    let y = 0\n    while (y < 4) {{\n        let x = 0\n        while (x < {inner_bound}) {{\n            s = s + xs[y * 4 + x]\n            x = x + 1\n        }}\n        y = y + 1\n    }}\n    return s\n}}"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    match program.first() {
        Some(Stmt::FnDef { body, .. }) => Ok(unrolled_size(body)),
        _ => Err(format!("{source:?} opens with no function")),
    }
}

fn unrolls_to_48(inner_bound: &str, what: &str) -> Result<(), String> {
    let got = nest_size(inner_bound);
    match got == Ok(Some(48)) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(Some(48))")),
    }
}

#[sapling::seed(unrolled_size)]
fn a_four_by_four_nest_unrolls_to_every_statement_of_every_pass() -> Result<(), String> {
    unrolls_to_48("4", "a 4 by 4 nest of two statements a pass")
}

#[sapling::breaks(a_four_by_four_nest_unrolls_to_every_statement_of_every_pass)]
fn a_nest_whose_inner_bound_is_a_parameter_does_not_unroll() -> Result<(), String> {
    unrolls_to_48("n", "the inner loop bounded by n")
}

#[cfg(test)]
mod tests {
    use super::recip_pow2;

    #[test]
    fn a_call_to_a_function_that_did_not_compile_fails_and_says_so() {
        use super::{buffered_signature, declare_runtime, emit_stub, Batch, LayoutRegistry, Linkage, Module, NOT_COMPILED};
        use crate::decomposer::callrt::{take_failure, CallState};
        let (mut module, mut optimizer) = crate::decomposer::engine::make_module(&[], true).expect("a module is made");
        let rt = declare_runtime(&mut module).expect("the runtime is declared");
        let layouts = LayoutRegistry::default();
        let sig = buffered_signature(&module);
        let id = module.declare_function("stubbed", Linkage::Local, &sig).expect("the function is declared");
        let mut batch = Batch::default();
        emit_stub(&mut module, id, sig, rt["acord_fail"], super::Kind::Int, &layouts, &mut batch);
        batch.define(&mut module, &mut optimizer, None).expect("the stub is defined");
        module.finalize_definitions().expect("the module is finalized");
        let run = unsafe { std::mem::transmute::<*const u8, extern "C" fn(*mut CallState, *mut u8) -> i64>(module.get_finalized_function(id)) };
        let mut interp = acord_core::interp::Interpreter::new();
        let mut state = CallState::new(&mut interp, std::ptr::null(), 0, std::ptr::null_mut());
        let mut out = [0u8; 16];
        run(&mut state, out.as_mut_ptr());
        let failed = (state.status, (state.status != 0).then(take_failure));
        assert_eq!(failed, (NOT_COMPILED, Some("this function did not compile".to_string())));
    }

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

fn shifts_in<'e>(body: &'e [Stmt], out: &mut Vec<&'e str>) {
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::ExprStmt(e) | Stmt::Return(e) => shifts_in_expr(e, out),
            Stmt::PathAssign(at, e) => {
                shifts_in_expr(at, out);
                shifts_in_expr(e, out);
            }
            Stmt::While(c, inner) | Stmt::ForLoop(_, c, inner) => {
                shifts_in_expr(c, out);
                shifts_in(inner, out);
            }
            Stmt::IfElse(c, then, otherwise) => {
                shifts_in_expr(c, out);
                shifts_in(then, out);
                if let Some(otherwise) = otherwise {
                    shifts_in(otherwise, out);
                }
            }
            _ => {}
        }
    }
}

fn shifts_in_expr<'e>(e: &'e Expr, out: &mut Vec<&'e str>) {
    match e {
        Expr::BinOp(Op::Pow, base, exponent) if literal(base) == Some(2) => match &**exponent {
            Expr::Ident(name) => out.push(name),
            other => shifts_in_expr(other, out),
        },
        Expr::BinOp(_, a, b) | Expr::Index(a, b) => {
            shifts_in_expr(a, out);
            shifts_in_expr(b, out);
        }
        Expr::UnaryOp(_, a) => shifts_in_expr(a, out),
        Expr::Call(_, args) => args.iter().for_each(|a| shifts_in_expr(a, out)),
        _ => {}
    }
}

fn prechecked_shifts(step: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn halve(xs, r, n) {{\n    let i = 0\n    while (i < n) {{\n        xs[i] = floor(xs[i] / 2^r)\n        {step}\n        i = i + 1\n    }}\n    return xs\n}}\nfn go(n) {{\n    let xs = map(range(0, 8), |k| k * 100)\n    return halve(xs, xs[1] - n, 8)\n}}\ngo(97)\n"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = super::engine::Decomposer::disassemble(program, Limits::default())?;
    let clif = text.split("\n== ").find(|section| section.starts_with("halve") && section.contains("as i64 clif")).ok_or_else(|| format!("no i64 CLIF for halve in:\n{text}"))?;
    Ok(clif.lines().filter(|line| line.contains(" ule ") && line.contains("= 62")).count())
}

fn checked_once_before(step: &str, what: &str) -> Result<(), String> {
    let got = prechecked_shifts(step);
    match got == Ok(1) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} prechecks of the shift, wanted Ok(1)")),
    }
}

#[sapling::seed(shifts_in)]
fn a_shift_the_loop_never_changes_is_checked_once_before_the_loop() -> Result<(), String> {
    checked_once_before("let s = 0", "xs[i] = floor(xs[i] / 2^r) with r left alone")
}

#[sapling::breaks(a_shift_the_loop_never_changes_is_checked_once_before_the_loop)]
fn a_shift_the_loop_changes_is_checked_where_it_is_used() -> Result<(), String> {
    checked_once_before("r = floor(r / 1)", "the same loop setting r again each pass")
}

fn exits_in_rows(index: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rows(data, c) {{\n    let s = 0\n    let y = 0\n    while (y < 4) {{\n        let x = 0\n        while (x < 4) {{\n            s = s + data[{index}]\n            x = x + 1\n        }}\n        y = y + 1\n    }}\n    return s\n}}\nfn caller(c) {{\n    return rows(map(range(0, 40), |j| j), c)\n}}\ncaller(3)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, Limits::default(), false)?;
    let start = text.find("== rows<").ok_or("no rows in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for rows")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}

fn checked_once_for_the_nest(index: &str, what: &str) -> Result<(), String> {
    let got = exits_in_rows(index);
    match got == Ok(5) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} cold exits, wanted Ok(5): the nest's one precheck and the slow copy's own checks")),
    }
}

#[sapling::seed(untouched_boxes)]
fn a_nest_whose_outer_loop_unrolls_checks_its_reads_once_for_the_whole_nest() -> Result<(), String> {
    checked_once_for_the_nest("c + y + x * 4", "data[c + y + x * 4] over four unrolled rows")
}

#[sapling::breaks(a_nest_whose_outer_loop_unrolls_checks_its_reads_once_for_the_whole_nest)]
fn a_read_no_box_covers_is_checked_in_every_row() -> Result<(), String> {
    checked_once_for_the_nest("c + y * y + x", "data[c + y * y + x] over four unrolled rows")
}

fn slot_traffic_in_rows(extra: &str, dir: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rows(data, c, n) {{\n    let tmp = map(range(0, 16), |k| 0)\n    let y = 0\n    while (y < 4) {{\n        let x = 0\n        while (x < 4) {{\n            tmp[y * 4 + x] = data[c + y + x * 4] % 256\n            x = x + 1\n        }}\n        y = y + 1\n    }}\n    let s = 0\n    let i = 0\n    while (i < 16) {{\n        s = s + tmp[i] * (i + 1)\n        i = i + 1\n    }}\n{extra}    return s\n}}\nfn caller(c) {{\n    return rows(map(range(0, 40), |j| j), 3, c)\n}}\n"
    );
    let dir = std::env::temp_dir().join(dir);
    let _ = std::fs::remove_dir_all(&dir);
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let jit = crate::decomposer::engine::Decomposer::build_recording_passes(program, Limits::default(), dir.clone())?;
    let mut interp = acord_core::interp::Interpreter::new();
    interp.exec(&source).map_err(|e| format!("{e:?}"))?;
    interp.set_compiled_dispatch(std::rc::Rc::new(jit));
    interp.eval("caller(3)").map_err(|e| format!("{e:?}"))?;
    let mut found = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.filter_map(|entry| entry.ok()).map(|entry| entry.path());
    let function = found.find(|path| path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rows<") && n.ends_with("$int"))).ok_or("rows has no integer build")?;
    let mut steps: Vec<std::path::PathBuf> = std::fs::read_dir(&function).map_err(|e| e.to_string())?.filter_map(|entry| entry.ok()).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "clif")).collect();
    steps.sort();
    let last = steps.last().ok_or("rows has no recorded pass")?;
    let text = std::fs::read_to_string(last).map_err(|e| e.to_string())?;
    Ok(text.lines().filter(|line| line.contains("stack_addr")).count())
}

fn out_of_memory(extra: &str, dir: &str, what: &str) -> Result<(), String> {
    let got = slot_traffic_in_rows(extra, dir);
    match got == Ok(0) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} addresses of a stack slot left in rows, wanted Ok(0)")),
    }
}

#[sapling::seed(pinned_everywhere)]
fn a_small_frame_block_read_only_where_loops_unroll_leaves_memory() -> Result<(), String> {
    out_of_memory("", "acord-sapling-pinned-tmp", "tmp written in a 4 by 4 nest and read in a loop of 16")
}

#[sapling::breaks(a_small_frame_block_read_only_where_loops_unroll_leaves_memory)]
fn a_small_frame_block_read_at_an_unknown_place_stays_in_memory() -> Result<(), String> {
    out_of_memory("    s = s + tmp[n % 16]\n", "acord-sapling-unpinned-tmp", "the same tmp also read at n % 16")
}

fn product_checks_in_scaled(other: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn scaled(xs, n, k) {{\n    let s = 0\n    let i = 0\n    while (i < n) {{\n        s = s + xs[i] * {other}\n        i = i + 1\n    }}\n    return s\n}}\nfn caller(v) {{\n    let n = 3\n    return scaled([v, v + 1, v * 2], n, v)\n}}\ncaller(4)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, Limits::default(), false)?;
    let start = text.find("== scaled<").ok_or("no scaled in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for scaled")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}

fn product_unchecked(other: &str, what: &str) -> Result<(), String> {
    let got = product_checks_in_scaled(other);
    match got == Ok(5) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} cold exits, wanted Ok(5), with no check on the product")),
    }
}

#[sapling::seed(multiplied_arrays)]
fn an_element_times_a_literal_is_multiplied_unchecked_once_the_element_is_checked_for_32_bits() -> Result<(), String> {
    product_unchecked("3", "xs[i] * 3, xs made from a parameter")
}

#[sapling::breaks(an_element_times_a_literal_is_multiplied_unchecked_once_the_element_is_checked_for_32_bits)]
fn an_element_times_a_parameter_keeps_its_check() -> Result<(), String> {
    product_unchecked("k", "xs[i] * k, k the caller's parameter")
}

pub(in crate::decomposer) fn integer_clif_of(function: &str, source: &str) -> Result<String, String> {
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, Limits::default(), false)?;
    let named = text.find(&format!("== {function} as i64 clif ==")).or_else(|| text.find(&format!("== {function}<")));
    let start = named.ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &section[heading_end..];
    Ok(section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)].to_string())
}

fn differences_checked(right: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn spread(xs, ys, n) {{\n    let t = 0\n    let i = 0\n    while (i < n) {{\n        if (t < 0) {{ return t }}\n        let d = xs[i] - {right}\n        t = d\n        i = i + 1\n    }}\n    return t\n}}\nfn caller(v) {{\n    let xs = map(range(0, 8), |k| k * v)\n    let ys = map(range(0, 8), |k| k + v)\n    return spread(xs, ys, v % 8)\n}}\ncaller(5)"
    );
    Ok(integer_clif_of("spread", &source)?.matches("ssub_overflow").count())
}

fn loads_in_sums(passes: &str) -> Result<usize, String> {
    let padding: String = (0..84).map(|at| format!("        let pad{at} = k\n")).collect();
    let source = format!(
        "enable i64\nfn sums(xs) {{\n    let s = 0\n    let k = 0\n    while (k < {passes}) {{\n{padding}        s = s + xs[k] % 7\n        k = k + 1\n    }}\n    return s\n}}\nfn caller(v) {{\n    return sums(map(range(0, 4), |k| k * v - 9))\n}}\ncaller(5)"
    );
    Ok(integer_clif_of("sums", &source)?.matches("load").count())
}

fn difference_unchecked(right: &str, what: &str) -> Result<(), String> {
    let got = differences_checked(right);
    match got == Ok(0) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} checked subtractions, wanted Ok(0)")),
    }
}

#[sapling::seed(multiplied_arrays)]
fn a_difference_of_two_elements_is_unchecked_once_both_are_checked_for_32_bits() -> Result<(), String> {
    difference_unchecked("ys[i]", "xs[i] - ys[i], both made from a parameter")
}

#[sapling::breaks(a_difference_of_two_elements_is_unchecked_once_both_are_checked_for_32_bits)]
fn an_element_less_a_parameter_keeps_its_check() -> Result<(), String> {
    difference_unchecked("n", "xs[i] - n, n a parameter")
}

fn both_passes_read(passes: &str, what: &str) -> Result<(), String> {
    let got = loads_in_sums(passes);
    match got == Ok(12) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} loads, wanted Ok(12), the body's read of xs made once for each pass")),
    }
}

#[sapling::seed(unrolls_at)]
fn a_loop_of_two_passes_unrolls_with_a_body_past_the_size_limit() -> Result<(), String> {
    both_passes_read("2", "a body of 87 statements, 2 passes")
}

#[sapling::breaks(a_loop_of_two_passes_unrolls_with_a_body_past_the_size_limit)]
fn a_loop_of_three_passes_with_the_same_body_stays_a_loop() -> Result<(), String> {
    both_passes_read("3", "a body of 87 statements, 3 passes")
}
