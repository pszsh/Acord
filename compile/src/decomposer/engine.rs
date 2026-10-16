use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::enables;
use acord_core::interp::limits::Limits;
use acord_core::interp::{
    fn_identity, is_pure_numeric_body, whole_number, CompiledDispatch, CompiledTypes, ExternHandle, Expr,
    Interpreter, LambdaDef, Stmt, Value,
};
use cranelift_codegen::ir::{types, AbiParam};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};

use super::batch::{Batch, Optimizer};
use super::integral::Integrality;
use super::callrt::{take_failure, CallState};
use super::cut::{Owner, Site, Target};
use super::dynlower::{assumed_calls, lower_dyn_function, lower_dyn_into, Annotations, DynPlan, Pool};
use super::specialize::{Source, Specializer};
use super::lower::{
    cl_type, declare_libm, declare_runtime, define_entry, entry_signature, lent_params, lower_function, signature_with,
    FnPlan, Lent, LowerCtx, Width,
};
use super::resolve::{self, variant_name, Call, Kind, LayoutRegistry};

mod whole;

pub(crate) use whole::resume_symbols;
use whole::{param_kinds, Built, FloatRun, Trial, Whole, WholeEntry};

struct Candidate {
    name: String,
    of: String,
    kinds: Vec<Kind>,
    params: Vec<String>,
    annotations: Annotations,
    body: Rc<Vec<Stmt>>,
    callees: HashSet<String>,
    method: bool,
}

struct CandInfo {
    params: Vec<String>,
    annotations: Annotations,
    body: Vec<Stmt>,
    typed: bool,
    method: bool,
    assumed: Vec<String>,
    callees: Vec<String>,
}

struct Closure {
    entry: *const u8,
    assumed: Vec<String>,
    callees: Vec<String>,
}

struct Reached {
    assumed: Vec<String>,
    callees: Vec<String>,
}

fn reached(specializer: &Specializer, name: &str, params: &[String], body: &[Stmt]) -> Reached {
    let mut assumed = assumed_calls(params, body, &[]);
    let mut callees: Vec<String> = Vec::new();
    for spec in specializer.reached(name) {
        if !callees.contains(&spec.of) {
            callees.push(spec.of.clone());
        }
        for call in assumed_calls(&spec.params, specializer.sources[spec.of.as_str()].body, &spec.bound) {
            if !assumed.contains(&call) {
                assumed.push(call);
            }
        }
    }
    Reached { assumed, callees }
}

struct Definition<'a> {
    key: String,
    params: &'a [(String, Option<String>)],
    return_type: Option<&'a str>,
    body: &'a [Stmt],
    method: bool,
}

fn source_enables_bignum(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| {
        matches!(s, Stmt::Enable(name, true) if enables::index_of(name) == Some(enables::BIGNUM))
    }) || stmts.iter().any(stmt_has_pair)
}

fn stmt_has_pair(s: &Stmt) -> bool {
    match s {
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => expr_has_pair(e),
        Stmt::CellAssign { value, .. } => expr_has_pair(value),
        Stmt::PathAssign(target, value) => expr_has_pair(target) || expr_has_pair(value),
        Stmt::While(c, body) | Stmt::ForLoop(_, c, body) => expr_has_pair(c) || body.iter().any(stmt_has_pair),
        Stmt::IfElse(c, then, otherwise) => {
            expr_has_pair(c)
                || then.iter().any(stmt_has_pair)
                || otherwise.as_ref().is_some_and(|b| b.iter().any(stmt_has_pair))
        }
        Stmt::FnDef { body, .. } => body.iter().any(stmt_has_pair),
        Stmt::ImplBlock { methods, .. } => methods.iter().any(stmt_has_pair),
        Stmt::Use(..) | Stmt::Enable(..) | Stmt::SolveDef { .. } | Stmt::TraitDef { .. } | Stmt::StructDef { .. } => false,
    }
}

fn expr_has_pair(e: &Expr) -> bool {
    match e {
        Expr::ComplexPair(..) => true,
        Expr::Lambda(def) => def.body.iter().any(stmt_has_pair),
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => expr_has_pair(a) || expr_has_pair(b),
        Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) | Expr::Field(a, _) => expr_has_pair(a),
        Expr::Call(_, args) | Expr::Array(args) | Expr::StaticCall(_, _, args) => args.iter().any(expr_has_pair),
        Expr::MethodCall(receiver, _, args) => expr_has_pair(receiver) || args.iter().any(expr_has_pair),
        Expr::Struct(fields) => fields.iter().any(|(_, v)| expr_has_pair(v)),
        Expr::Path { args, .. } => args.as_ref().is_some_and(|a| a.iter().any(expr_has_pair)),
        Expr::Num(_) | Expr::BigInt(_) | Expr::Rational(_) | Expr::Spice(..) | Expr::Str(_) | Expr::Bool(_)
        | Expr::Ident(_) | Expr::CellRef { .. } | Expr::SolveMacro { .. } | Expr::Qualified(..) => false,
    }
}

fn closures_in(stmts: &[Stmt]) -> Vec<Rc<LambdaDef>> {
    fn stmts_in(body: &[Stmt], out: &mut Vec<Rc<LambdaDef>>) {
        for s in body {
            match s {
                Stmt::Let(_, _, e)
                | Stmt::Assign(_, e)
                | Stmt::Return(e)
                | Stmt::ExprStmt(e)
                | Stmt::CellAssign { value: e, .. } => expr_in(e, out),
                Stmt::PathAssign(lhs, e) => {
                    expr_in(lhs, out);
                    expr_in(e, out);
                }
                Stmt::While(c, body) | Stmt::ForLoop(_, c, body) => {
                    expr_in(c, out);
                    stmts_in(body, out);
                }
                Stmt::IfElse(c, then, els) => {
                    expr_in(c, out);
                    stmts_in(then, out);
                    if let Some(els) = els {
                        stmts_in(els, out);
                    }
                }
                Stmt::FnDef { body, .. } => stmts_in(body, out),
                Stmt::ImplBlock { methods, .. } => stmts_in(methods, out),
                Stmt::Use(..) | Stmt::Enable(..) | Stmt::SolveDef { .. } | Stmt::TraitDef { .. } | Stmt::StructDef { .. } => {}
            }
        }
    }
    fn expr_in(e: &Expr, out: &mut Vec<Rc<LambdaDef>>) {
        match e {
            Expr::Lambda(def) => {
                if !out.iter().any(|d| d.identity == def.identity) {
                    out.push(def.clone());
                }
                stmts_in(&def.body, out);
            }
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
                expr_in(a, out);
                expr_in(b, out);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => expr_in(a, out),
            Expr::Call(_, args) | Expr::Array(args) | Expr::StaticCall(_, _, args) => {
                args.iter().for_each(|a| expr_in(a, out))
            }
            Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| expr_in(a, out)),
            Expr::Struct(fields) => fields.iter().for_each(|(_, v)| expr_in(v, out)),
            Expr::MethodCall(recv, _, args) => {
                expr_in(recv, out);
                args.iter().for_each(|a| expr_in(a, out));
            }
            Expr::Num(_)
            | Expr::BigInt(_)
            | Expr::Rational(_)
            | Expr::Spice(..)
            | Expr::Str(_)
            | Expr::Bool(_)
            | Expr::Ident(_)
            | Expr::CellRef { .. }
            | Expr::SolveMacro { .. }
            | Expr::Qualified(..)
            | Expr::Path { args: None, .. } => {}
        }
    }
    let mut out = Vec::new();
    stmts_in(stmts, &mut out);
    out
}

fn definitions(stmts: &[Stmt]) -> Vec<Definition<'_>> {
    let mut out = Vec::new();
    for s in stmts {
        match s {
            Stmt::FnDef { name, params, return_type, body, .. } => out.push(Definition {
                key: name.clone(),
                params,
                return_type: return_type.as_deref(),
                body,
                method: false,
            }),
            Stmt::ImplBlock { type_name, methods, .. } => {
                for m in methods {
                    if let Stmt::FnDef { name, params, return_type, body, .. } = m {
                        out.push(Definition {
                            key: format!("{type_name}::{name}"),
                            params,
                            return_type: return_type.as_deref(),
                            body,
                            method: true,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

type SpecKey = (String, Vec<Kind>);

#[derive(Clone, Copy)]
struct Compiled {
    function: *const u8,
    entry: *const u8,
}
type CompiledSlot = (*const u8, Kind);

pub struct Decomposer {
    module: RefCell<JITModule>,
    _lib: Option<std::sync::Arc<libloading::Library>>,
    pool: RefCell<Pool>,
    candidates: HashMap<String, CandInfo>,
    typed: HashSet<String>,
    lent: HashMap<String, Vec<bool>>,
    fn_ret: HashMap<String, Kind>,
    base_fn_ids: HashMap<String, FuncId>,
    libm: HashMap<&'static str, FuncId>,
    rt: HashMap<&'static str, FuncId>,
    crate_ids: HashMap<String, FuncId>,
    crate_flat_ids: HashMap<String, FuncId>,
    name_counter: RefCell<u32>,
    slots: RefCell<HashMap<SpecKey, CompiledSlot>>,
    var_kinds: RefCell<HashMap<SpecKey, HashMap<String, Kind>>>,
    failed: RefCell<HashSet<SpecKey>>,
    dynamic: RefCell<HashMap<String, Compiled>>,
    dynamic_failed: RefCell<HashSet<String>>,
    closures: HashMap<u64, Closure>,
    layouts: RefCell<LayoutRegistry>,
    integral: Integrality,
    compiled: HashMap<String, u64>,
    limits: Limits,
    whole: Whole,
    sites: RefCell<Vec<Rc<Site>>>,
    conts: RefCell<HashMap<(usize, Target), Option<*const u8>>>,
    trials: RefCell<HashMap<String, Trial>>,
    made_whole: RefCell<HashMap<String, (WholeEntry, Rc<Owner>)>>,
    spill: RefCell<Vec<u128>>,
    optimizer: RefCell<Optimizer>,
}

impl Decomposer {
    pub fn build(stmts: Vec<Stmt>, limits: Limits) -> Result<Self, String> {
        Self::build_with_crate(stmts, &[], None, limits)
    }

    pub fn build_with_shim(stmts: Vec<Stmt>, shim: &LoadedShim, limits: Limits) -> Result<Self, String> {
        Self::build_with_crate(stmts, &shim.symbols, Some(shim.lib.clone()), limits)
    }

    pub fn disassemble(stmts: Vec<Stmt>, limits: Limits) -> Result<String, String> {
        let sink: RefCell<Vec<(String, String)>> = RefCell::new(Vec::new());
        Self::compile_stmts(stmts, &[], None, limits, Some(&sink))?;
        let mut out = String::new();
        for (name, text) in sink.borrow().iter() {
            out.push_str(&format!("== {name} ==\n{text}\n"));
        }
        Ok(out)
    }

    pub fn build_with_crate(
        stmts: Vec<Stmt>,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<libloading::Library>>,
        limits: Limits,
    ) -> Result<Self, String> {
        Self::compile_stmts(stmts, crate_symbols, lib, limits, None)
    }

    fn compile_stmts(
        mut stmts: Vec<Stmt>,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<libloading::Library>>,
        limits: Limits,
        disasm: Option<&RefCell<Vec<(String, String)>>>,
    ) -> Result<Self, String> {
        let identities: HashMap<String, u64> = definitions(&stmts)
            .into_iter()
            .map(|d| (d.key, fn_identity(d.params, d.return_type, d.body)))
            .collect();
        super::crate_shim::resolve_crate_aliases(&mut stmts);
        let crate_symbols = with_flat_wrappers(crate_symbols, &lib);
        let (module, optimizer) = make_module(&crate_symbols)?;

        let mut jit = Decomposer {
            module: RefCell::new(module),
            _lib: lib,
            pool: RefCell::new(Pool::default()),
            candidates: HashMap::new(),
            typed: HashSet::new(),
            lent: HashMap::new(),
            fn_ret: HashMap::new(),
            base_fn_ids: HashMap::new(),
            libm: HashMap::new(),
            rt: HashMap::new(),
            crate_ids: HashMap::new(),
            crate_flat_ids: HashMap::new(),
            name_counter: RefCell::new(0),
            slots: RefCell::new(HashMap::new()),
            var_kinds: RefCell::new(HashMap::new()),
            failed: RefCell::new(HashSet::new()),
            dynamic: RefCell::new(HashMap::new()),
            dynamic_failed: RefCell::new(HashSet::new()),
            closures: HashMap::new(),
            layouts: RefCell::new(LayoutRegistry::default()),
            integral: Integrality::default(),
            compiled: HashMap::new(),
            limits,
            whole: Whole::default(),
            sites: RefCell::new(Vec::new()),
            conts: RefCell::new(HashMap::new()),
            trials: RefCell::new(HashMap::new()),
            made_whole: RefCell::new(HashMap::new()),
            spill: RefCell::new(Vec::new()),
            optimizer: RefCell::new(optimizer),
        };

        let exact_numbers = source_enables_bignum(&stmts);
        let all_fns: HashSet<String> = stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::FnDef { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let is_user_fn = |n: &str| all_fns.contains(n);

        let found = definitions(&stmts);
        let mut definition_counts: HashMap<&str, usize> = HashMap::new();
        for d in &found {
            *definition_counts.entry(d.key.as_str()).or_default() += 1;
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        for d in &found {
            if definition_counts.get(d.key.as_str()).copied().unwrap_or(0) > 1 {
                continue;
            }
            let mut callees = HashSet::new();
            for stmt in d.body {
                collect_calls_stmt(stmt, &all_fns, &mut callees);
            }
            candidates.push(Candidate {
                name: d.key.clone(),
                of: d.key.clone(),
                kinds: vec![Kind::Num; d.params.len()],
                params: d.params.iter().map(|(p, _)| p.clone()).collect(),
                annotations: Annotations {
                    params: d.params.iter().map(|(_, t)| t.clone()).collect(),
                    returns: d.return_type.filter(|_| !d.method).map(str::to_string),
                },
                body: Rc::new(d.body.to_vec()),
                callees,
                method: d.method,
            });
        }
        let (candidates, untyped): (Vec<Candidate>, Vec<Candidate>) = candidates.into_iter().partition(|c| {
            !exact_numbers
                && !c.method
                && c.annotations.is_empty()
                && is_pure_numeric_body(&c.body, &c.name, &is_user_fn)
        });

        let crate_calls = super::crate_shim::collect_crate_calls(&stmts);
        let crate_kinds = query_crate_kinds(&crate_calls, &jit._lib);

        let integral_view: Vec<(&str, &[String], &[Stmt])> = candidates
            .iter()
            .map(|c| (c.name.as_str(), c.params.as_slice(), c.body.as_slice()))
            .collect();
        jit.integral = Integrality::analyze(&integral_view);
        jit.typed = candidates.iter().map(|c| c.name.clone()).collect();
        let (fn_ret, candidates) = resolve_variants(&candidates, &crate_kinds, &jit.layouts);
        jit.lent = candidates.iter().map(|c| (c.name.clone(), lent_params(&c.params, &c.kinds, &c.body))).collect();

        {
            let mut module = jit.module.borrow_mut();
            jit.libm = declare_libm(&mut module)?;
            jit.rt = declare_runtime(&mut module)?;
            let pt = module.target_config().pointer_type();
            let provided: HashSet<&str> = crate_symbols.iter().map(|(name, _)| name.as_str()).collect();
            for c in crate_calls.iter().filter(|c| provided.contains(c.mangled.as_str())) {
                let mut sig = module.make_signature();
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                if let Ok(id) = module.declare_function(&c.mangled, Linkage::Import, &sig) {
                    jit.crate_ids.insert(c.mangled.clone(), id);
                }
                let flat = format!("{}__flat", c.mangled);
                if provided.contains(flat.as_str()) {
                    let mut fsig = module.make_signature();
                    for _ in 0..c.arity {
                        fsig.params.push(AbiParam::new(super::lower::F64));
                    }
                    fsig.params.push(AbiParam::new(pt));
                    fsig.returns.push(AbiParam::new(super::lower::F64));
                    if let Ok(id) = module.declare_function(&flat, Linkage::Import, &fsig) {
                        jit.crate_flat_ids.insert(c.mangled.clone(), id);
                    }
                }
            }
        }

        let mut fn_ids: HashMap<String, FuncId> = HashMap::new();
        let mut reach: HashMap<String, Reached> = HashMap::new();
        let clean: HashSet<String>;
        let whole_entries: Option<Whole>;
        {
            let mut module = jit.module.borrow_mut();
            for c in &candidates {
                if let Some(&rk) = fn_ret.get(&c.name) {
                    let sig = signature_with(&module, &c.kinds, rk, jit.limits.call_depth.is_some());
                    let id = module
                        .declare_function(&format!("{}$fn", c.name), Linkage::Export, &sig)
                        .map_err(|e| e.to_string())?;
                    fn_ids.insert(c.name.clone(), id);
                }
            }

            let ctx = LowerCtx {
                libm: &jit.libm,
                rt: &jit.rt,
                fn_ids: &fn_ids,
                crate_ids: &jit.crate_ids,
                crate_flat_ids: &jit.crate_flat_ids,
                fn_ret: &fn_ret,
                typed: &jit.typed,
                lent: &jit.lent,
                layouts: &jit.layouts,
                integral: &jit.integral,
                disasm,
                limits: jit.limits,
                fn_params: None,
                owners: None,
                sites: None,
                spill_room: None,
            };
            let mut succeeded: HashMap<String, HashMap<String, Kind>> = HashMap::new();
            let mut pool = jit.pool.borrow_mut();
            let mut batch = Batch::default();
            for c in candidates.iter() {
                let Some(&rk) = fn_ret.get(&c.name) else { continue };
                let Some(resolved) = resolve::resolve_with(&c.of, &c.params, &c.kinds, &c.body, &fn_ret, &jit.layouts, None)
                else {
                    continue;
                };
                if resolved.ret_kind != rk {
                    continue;
                }
                let plan = FnPlan {
                    name: &c.name,
                    of: &c.of,
                    var_kinds: &resolved.var_kinds,
                    ret_kind: rk,
                    params: &c.params,
                    body: &c.body,
                    width: Width::Float,
                    buffered: false,
                    counts_depth: true,
                    owner: None,
                    accumulates: None,
                };
                if lower_function(&mut module, &ctx, &plan, fn_ids[&c.name], &mut batch).is_ok() {
                    succeeded.insert(c.name.clone(), resolved.var_kinds);
                }
            }
            let mut entry_ids: HashMap<String, FuncId> = HashMap::new();
            for c in &candidates {
                if succeeded.contains_key(&c.name) {
                    let entry = declare_entry(&mut module, &c.name)?;
                    let params: Vec<types::Type> = c.kinds.iter().map(|&k| cl_type(k)).collect();
                    let depth = jit.limits.call_depth.is_some();
                    let lent = Lent { params: &jit.lent[&c.name], release: jit.rt["acord_arr_release"] };
                    define_entry(&mut module, fn_ids[&c.name], entry, &params, cl_type(fn_ret[&c.name]), depth, Some(lent), &mut batch)?;
                    entry_ids.insert(c.name.clone(), entry);
                }
            }
            clean = clean_set(&candidates, succeeded.keys().cloned().collect());
            let planned = match exact_numbers {
                true => None,
                false => Some(jit.plan_whole(Built {
                    module: &mut module,
                    disasm,
                    candidates: &candidates,
                    clean: &clean,
                    kinds: &succeeded,
                    fn_ret: &fn_ret,
                    fn_ids: &fn_ids,
                    batch: &mut batch,
                })?),
            };

            let dynamic: Vec<&Candidate> =
                candidates.iter().filter(|c| c.is_source() && !clean.contains(&c.name)).chain(&untyped).collect();
            let specializer = Specializer::new(
                candidates
                    .iter()
                    .filter(|c| c.is_source())
                    .chain(&untyped)
                    .filter(|c| !c.method)
                    .map(|c| (c.name.as_str(), Source { params: &c.params, annotations: &c.annotations, body: &c.body }))
                    .collect(),
            );
            let mut dynamic_ids: Vec<(String, FuncId, FuncId)> = Vec::new();
            for c in &dynamic {
                let plan = DynPlan { specs: Some(&specializer), ..c.plan() };
                match define_dynamic(&mut module, &jit.rt, jit.limits, &plan, &mut pool, &mut batch) {
                    Ok((function, entry)) => dynamic_ids.push((c.name.clone(), function, entry)),
                    Err(_) => {
                        jit.dynamic_failed.borrow_mut().insert(c.name.clone());
                    }
                }
            }
            let mut closure_ids: Vec<(Rc<LambdaDef>, FuncId)> = Vec::new();
            for def in closures_in(&stmts) {
                let name = closure_name(&def);
                let annotations = Annotations { params: vec![None; def.params.len()], returns: None };
                let plan = DynPlan {
                    name: &name,
                    owner: None,
                    params: &def.params,
                    annotations: &annotations,
                    body: &def.body,
                    bound: &[],
                    specs: Some(&specializer),
                };
                if let Ok((_, entry)) = define_dynamic(&mut module, &jit.rt, jit.limits, &plan, &mut pool, &mut batch) {
                    closure_ids.push((def.clone(), entry));
                }
            }
            let mut lowered = 0;
            while let Some(spec) = specializer.pending(lowered) {
                lowered += 1;
                let source = &specializer.sources[spec.of.as_str()];
                let plan = DynPlan {
                    name: &spec.name,
                    owner: Some(&spec.of),
                    params: &spec.params,
                    annotations: &spec.annotations,
                    body: source.body,
                    bound: &spec.bound,
                    specs: Some(&specializer),
                };
                lower_dyn_into(&mut module, spec.id, &jit.rt, jit.limits, &plan, &mut pool, &mut batch)?;
            }
            for c in &dynamic {
                reach.insert(c.name.clone(), reached(&specializer, &c.name, &c.params, &c.body));
            }
            batch.define(&mut module, &mut jit.optimizer.borrow_mut(), disasm)?;
            module.finalize_definitions().map_err(|e| e.to_string())?;
            for (def, entry) in closure_ids {
                let Reached { assumed, callees } = reached(&specializer, &closure_name(&def), &def.params, &def.body);
                let closure = Closure { entry: module.get_finalized_function(entry), assumed, callees };
                jit.closures.insert(def.identity, closure);
            }

            for c in &candidates {
                let Some(&rk) = fn_ret.get(&c.name) else { continue };
                if clean.contains(&c.name) {
                    let ptr = module.get_finalized_function(entry_ids[&c.name]);
                    let key = (c.of.clone(), c.kinds.clone());
                    jit.slots.borrow_mut().insert(key.clone(), (ptr, rk));
                    if let Some(kinds) = succeeded.remove(&c.name) {
                        jit.var_kinds.borrow_mut().insert(key, kinds);
                    }
                }
            }
            for (name, function, entry) in dynamic_ids {
                let built = Compiled {
                    function: module.get_finalized_function(function),
                    entry: module.get_finalized_function(entry),
                };
                jit.dynamic.borrow_mut().insert(name, built);
            }
            whole_entries = planned.map(|p| whole::finish(p, &module));
        }
        if let Some(whole) = whole_entries {
            jit.whole = whole;
        }
        let spilled = jit.sites.borrow().iter().map(|s| s.locals.len()).max().unwrap_or(0);
        jit.spill = RefCell::new(vec![0; spilled.max(1)]);

        for c in &candidates {
            if clean.contains(&c.name) {
                jit.base_fn_ids.insert(c.name.clone(), fn_ids[&c.name]);
            }
        }
        let sources = candidates.into_iter().filter(Candidate::is_source);
        let tiers = sources.map(|c| (c, true)).chain(untyped.into_iter().map(|c| (c, false)));
        for (c, typed) in tiers {
            if let Some(&identity) = identities.get(&c.name) {
                jit.compiled.insert(c.name.clone(), identity);
            }
            let Reached { assumed, callees } = reach
                .remove(&c.name)
                .unwrap_or_else(|| Reached { assumed: assumed_calls(&c.params, &c.body, &[]), callees: Vec::new() });
            jit.candidates.insert(
                c.name.clone(),
                CandInfo {
                    assumed,
                    callees,
                    params: c.params,
                    annotations: c.annotations,
                    body: Rc::unwrap_or_clone(c.body),
                    typed,
                    method: c.method,
                },
            );
        }
        jit.fn_ret = fn_ret;

        Ok(jit)
    }

    fn variant(&self, name: &str, arg_kinds: &[Kind]) -> Option<(*const u8, Kind)> {
        let key = (name.to_string(), arg_kinds.to_vec());
        if let Some(&s) = self.slots.borrow().get(&key) {
            return Some(s);
        }
        if self.failed.borrow().contains(&key) {
            return None;
        }
        match self.compile_variant(name, arg_kinds) {
            Some((s, kinds)) => {
                self.slots.borrow_mut().insert(key.clone(), s);
                self.var_kinds.borrow_mut().insert(key, kinds);
                Some(s)
            }
            None => {
                self.failed.borrow_mut().insert(key);
                None
            }
        }
    }

    fn compile_variant(&self, name: &str, arg_kinds: &[Kind]) -> Option<(CompiledSlot, HashMap<String, Kind>)> {
        let cand = self.candidates.get(name)?;
        if arg_kinds.len() != cand.params.len() {
            return None;
        }
        let resolved =
            resolve::resolve_with(name, &cand.params, arg_kinds, &cand.body, &self.fn_ret, &self.layouts, None)?;

        let mut module = self.module.borrow_mut();
        let symbol = {
            let mut c = self.name_counter.borrow_mut();
            *c += 1;
            format!("{name}${}", *c)
        };
        let sig = signature_with(&module, arg_kinds, resolved.ret_kind, self.limits.call_depth.is_some());
        let id = module.declare_function(&symbol, Linkage::Export, &sig).ok()?;
        let ctx = LowerCtx {
            libm: &self.libm,
            rt: &self.rt,
            fn_ids: &self.base_fn_ids,
            crate_ids: &self.crate_ids,
            crate_flat_ids: &self.crate_flat_ids,
            fn_ret: &self.fn_ret,
            typed: &self.typed,
            lent: &self.lent,
            layouts: &self.layouts,
            integral: &self.integral,
            disasm: None,
            limits: self.limits,
            fn_params: None,
            owners: None,
            sites: None,
            spill_room: None,
        };
        let plan = FnPlan {
            name,
            of: name,
            var_kinds: &resolved.var_kinds,
            ret_kind: resolved.ret_kind,
            params: &cand.params,
            body: &cand.body,
            width: Width::Float,
            buffered: false,
            counts_depth: true,
            owner: None,
            accumulates: None,
        };
        let mut batch = Batch::default();
        let ok = lower_function(&mut module, &ctx, &plan, id, &mut batch).is_ok();
        if !ok {
            batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).ok()?;
            module.finalize_definitions().ok()?;
            return None;
        }
        let entry = declare_entry(&mut module, &symbol).ok()?;
        let params: Vec<types::Type> = arg_kinds.iter().map(|&k| cl_type(k)).collect();
        let depth = self.limits.call_depth.is_some();
        let lends = lent_params(&cand.params, arg_kinds, &cand.body);
        let lent = Lent { params: &lends, release: self.rt["acord_arr_release"] };
        define_entry(&mut module, id, entry, &params, cl_type(resolved.ret_kind), depth, Some(lent), &mut batch).ok()?;
        let whole = self.plan_variant_whole(&mut module, name, arg_kinds, &resolved, &mut batch);
        batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).ok()?;
        module.finalize_definitions().ok()?;
        if let Some((whole_entry, owner)) = whole {
            let found = WholeEntry { entry: module.get_finalized_function(whole_entry), params: param_kinds(&owner), ret: owner.ret };
            self.made_whole.borrow_mut().insert(owner.name.clone(), (found, owner));
        }
        Some(((module.get_finalized_function(entry), resolved.ret_kind), resolved.var_kinds))
    }

    fn value_kind(&self, v: &Value) -> Option<Kind> {
        match v {
            Value::Number(_) => Some(Kind::Num),
            Value::Bool(_) => Some(Kind::Bool),
            Value::Str(_) => Some(Kind::Str),
            Value::Array(items) if !items.is_empty() && items.iter().all(only_arrays_down) => {
                Some(self.layouts.borrow_mut().itself())
            }
            Value::Array(items) => {
                let kinds = items.iter().map(|item| self.value_kind(item)).collect::<Option<Vec<Kind>>>()?;
                match kinds.split_first() {
                    None => Some(Kind::NumArray),
                    Some((&first, rest)) if rest.iter().all(|&k| k == first) => self.layouts.borrow_mut().array_of(first),
                    Some(_) if kinds.iter().all(|k| matches!(k, Kind::Num | Kind::Str | Kind::Bool)) => {
                        Some(self.layouts.borrow_mut().tuple(kinds))
                    }
                    Some(_) => None,
                }
            }
            Value::Struct(map) => {
                let m = map.borrow();
                let mut layout = Vec::with_capacity(m.len());
                for (name, fv) in m.iter() {
                    let k = self.value_kind(fv)?;
                    match k {
                        Kind::Num | Kind::Bool | Kind::Str | Kind::Struct(_) => {}
                        _ => return None,
                    }
                    layout.push((name.clone(), k));
                }
                Some(Kind::Struct(self.layouts.borrow_mut().intern(layout)))
            }
            Value::Extern(h) => {
                (self.query_obj_typename(h.id as i64).as_deref() == Some(h.kind.as_str()))
                    .then_some(Kind::Handle)
            }
            _ => None,
        }
    }

    fn marshal_value(&self, v: &Value) -> Option<u64> {
        Some(match v {
            Value::Number(n) => n.to_bits(),
            Value::Bool(b) => truth(*b).to_bits(),
            Value::Str(s) => super::strrt::intern(s.clone()) as u64,
            Value::Array(items) if matches!(items.first(), Some(Value::Array(_))) => {
                let mut handles: Vec<u64> = Vec::with_capacity(items.len());
                for item in items {
                    match self.marshal_value(item) {
                        Some(handle) => handles.push(handle),
                        None => {
                            handles.iter().for_each(|&h| {
                                super::arrt::release(h as i64);
                            });
                            return None;
                        }
                    }
                }
                super::arrt::from_handles(&handles) as u64
            }
            Value::Array(items) => {
                if !items.iter().all(|it| matches!(it, Value::Str(_) | Value::Bool(_) | Value::Number(_))) {
                    return None;
                }
                let texts: Vec<usize> = items.iter().enumerate().filter(|(_, it)| matches!(it, Value::Str(_))).map(|(at, _)| at).collect();
                let holds = match texts.len() {
                    0 => 0,
                    n if n == items.len() => super::arrt::EVERY,
                    _ if texts.iter().all(|&at| at < super::arrt::TUPLE_SLOTS) => texts.iter().fold(0, |mask, &at| mask | 1 << at),
                    _ => return None,
                };
                let slots: Vec<u64> = items
                    .iter()
                    .map(|it| match it {
                        Value::Str(s) => super::strrt::intern(s.clone()) as u64,
                        Value::Bool(b) => truth(*b).to_bits(),
                        Value::Number(n) => n.to_bits(),
                        _ => unreachable!("every element was checked to be a number, a bool or a string"),
                    })
                    .collect();
                super::arrt::from_slots(&slots, holds) as u64
            }
            Value::Struct(_) => self.intern_struct(v)? as u64,
            Value::Extern(h) => h.id,
            _ => return None,
        })
    }

    fn marshal_all(&self, args: &[Value], kinds: &[Kind]) -> Option<Vec<u64>> {
        let mut made: Vec<u64> = Vec::with_capacity(args.len());
        for v in args {
            match self.marshal_value(v) {
                Some(bits) => made.push(bits),
                None => {
                    for (bits, kind) in made.iter().zip(kinds) {
                        if is_buffer(*kind) {
                            super::arrt::release(*bits as i64);
                        }
                    }
                    return None;
                }
            }
        }
        Some(made)
    }

    fn field_slot(&self, v: &Value) -> Option<f64> {
        Some(match v {
            Value::Number(n) => *n,
            Value::Bool(b) => truth(*b),
            Value::Str(s) => {
                let text = super::strrt::intern(s.clone());
                super::structrt::keep(text);
                text as f64
            }
            Value::Struct(_) => self.intern_struct(v)? as f64,
            _ => return None,
        })
    }

    fn intern_struct(&self, v: &Value) -> Option<i64> {
        let Value::Struct(map) = v else { return None };
        let fields = map.borrow().values().map(|fv| self.field_slot(fv)).collect::<Option<Vec<f64>>>()?;
        Some(super::structrt::intern(fields))
    }

    fn rebuild_value(&self, k: Kind, slot: f64) -> Option<Value> {
        match k {
            Kind::Num => Some(Value::Number(slot)),
            Kind::Bool => Some(Value::Bool(slot != 0.0)),
            Kind::Str => super::strrt::get(slot as i64).map(Value::Str),
            Kind::Struct(lid) => self.rebuild_struct(lid, slot as i64),
            _ => None,
        }
    }

    fn rebuild_struct(&self, lid: u32, id: i64) -> Option<Value> {
        let slots = super::structrt::get(id)?;
        let layout: Vec<(String, Kind)> = self.layouts.borrow().fields(lid).to_vec();
        if slots.len() != layout.len() {
            return None;
        }
        let mut map = BTreeMap::new();
        for ((name, k), slot) in layout.iter().zip(slots) {
            map.insert(name.clone(), self.rebuild_value(*k, slot)?);
        }
        Some(Value::Struct(Rc::new(RefCell::new(map))))
    }

    fn reset_shim_call(&self) {
        if let Some(lib) = self._lib.as_ref() {
            if let Ok(f) = unsafe { lib.get::<unsafe extern "C" fn()>(b"acord__call_reset") } {
                unsafe { f() };
            }
            if let Ok(f) = unsafe { lib.get::<unsafe extern "C" fn()>(b"acord__strbuf_reset") } {
                unsafe { f() };
            }
        }
    }

    fn query_obj_typename(&self, id: i64) -> Option<String> {
        #[repr(C)]
        struct AbiBuf {
            tag: u8,
            num: f64,
            ptr: *const u8,
            len: usize,
            handle: u64,
        }
        let lib = self._lib.as_ref()?;
        let f = unsafe {
            lib.get::<unsafe extern "C" fn(u64, *mut AbiBuf)>(b"acord__obj_typename")
        }
        .ok()?;
        let mut out = AbiBuf { tag: 0, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 };
        unsafe { f(id as u64, &mut out) };
        if out.ptr.is_null() || out.len == 0 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(out.ptr, out.len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}

pub struct LoadedShim {
    lib: std::sync::Arc<libloading::Library>,
    symbols: Vec<(String, *const u8)>,
    path: std::path::PathBuf,
}

impl LoadedShim {
    pub fn layer(&self) -> super::foreign_hook::CrateLayer {
        super::foreign_hook::CrateLayer::new(self.lib.clone())
    }

    /// the staged artifact this was loaded from, reloadable on any thread.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn mangled(&self) -> Vec<String> {
        self.symbols.iter().map(|(m, _)| m.clone()).collect()
    }

    pub fn load(path: &std::path::Path, mangled: &[String]) -> Result<Self, String> {
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
        let mut symbols = Vec::new();
        for m in mangled {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(m.as_bytes()) }.map_err(|e| format!("{m}: {e}"))?;
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((m.clone(), ptr));
        }
        Ok(LoadedShim { lib: std::sync::Arc::new(lib), symbols, path: path.to_path_buf() })
    }
}

fn truth(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

fn is_bounded_integer(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.abs() < super::integral::EXACT_INT_LIMIT && is_exact_integer(v),
        Value::Bool(_) => true,
        _ => false,
    }
}

fn is_exact_integer(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.is_finite() && *n == n.trunc(),
        Value::Bool(_) => true,
        _ => false,
    }
}

fn is_whole(v: &Value) -> bool {
    match v {
        Value::Number(_) => is_exact_integer(v),
        Value::Array(items) => items.iter().all(is_whole),
        _ => true,
    }
}

#[cfg(test)]
thread_local! {
    static DYNAMIC_RUNS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn count_dynamic_run() {
    #[cfg(test)]
    DYNAMIC_RUNS.with(|runs| runs.set(runs.get() + 1));
}

#[cfg(test)]
fn dynamic_runs() -> u32 {
    DYNAMIC_RUNS.with(std::cell::Cell::get)
}

fn declare_entry(module: &mut JITModule, name: &str) -> Result<FuncId, String> {
    let sig = entry_signature(module);
    module
        .declare_function(&format!("{name}$entry"), Linkage::Export, &sig)
        .map_err(|e| e.to_string())
}

fn make_module(crate_symbols: &[(String, *const u8)]) -> Result<(JITModule, Optimizer), String> {
    let mut flags = settings::builder();
    flags.set("use_colocated_libcalls", "false").map_err(|e| e.to_string())?;
    flags.set("is_pic", "false").map_err(|e| e.to_string())?;
    flags.set("enable_verifier", if cfg!(debug_assertions) { "true" } else { "false" }).map_err(|e| e.to_string())?;
    let optimizing = isa_at(flags.clone(), "speed")?;
    let compiling = isa_at(flags, "none")?;
    let mut jb = JITBuilder::with_isa(compiling, default_libcall_names());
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
        jb.symbol(sym.name, sym.ptr);
    }
    for (name, ptr) in crate_symbols {
        jb.symbol(name.clone(), *ptr);
    }
    Ok((JITModule::new(jb), Optimizer::new(optimizing)))
}

fn isa_at(mut flags: settings::Builder, opt_level: &str) -> Result<OwnedTargetIsa, String> {
    flags.set("opt_level", opt_level).map_err(|e| e.to_string())?;
    cranelift_native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())
}

fn clean_set(candidates: &[Candidate], succeeded: HashSet<String>) -> HashSet<String> {
    let mut clean = succeeded;
    loop {
        let drop: Vec<String> = clean
            .iter()
            .filter(|name| {
                candidates
                    .iter()
                    .find(|c| &c.name == *name)
                    .is_some_and(|c| !c.callees.iter().all(|callee| clean.contains(callee)))
            })
            .cloned()
            .collect();
        if drop.is_empty() {
            break;
        }
        for name in drop {
            clean.remove(&name);
        }
    }
    clean
}

pub(super) fn collect_calls_stmt(s: &Stmt, fns: &HashSet<String>, out: &mut HashSet<String>) {
    match s {
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
            collect_calls_expr(e, fns, out)
        }
        Stmt::While(c, b) => {
            collect_calls_expr(c, fns, out);
            b.iter().for_each(|s| collect_calls_stmt(s, fns, out));
        }
        Stmt::IfElse(c, t, e) => {
            collect_calls_expr(c, fns, out);
            t.iter().for_each(|s| collect_calls_stmt(s, fns, out));
            if let Some(e) = e {
                e.iter().for_each(|s| collect_calls_stmt(s, fns, out));
            }
        }
        Stmt::ForLoop(_, it, b) => {
            collect_calls_expr(it, fns, out);
            b.iter().for_each(|s| collect_calls_stmt(s, fns, out));
        }
        _ => {}
    }
}

fn collect_calls_expr(e: &Expr, fns: &HashSet<String>, out: &mut HashSet<String>) {
    match e {
        Expr::Call(name, args) => {
            if fns.contains(name) {
                out.insert(name.clone());
            }
            args.iter().for_each(|a| collect_calls_expr(a, fns, out));
        }
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            collect_calls_expr(a, fns, out);
            collect_calls_expr(b, fns, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => collect_calls_expr(a, fns, out),
        Expr::Array(xs) => xs.iter().for_each(|x| collect_calls_expr(x, fns, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| collect_calls_expr(v, fns, out)),
        _ => {}
    }
}

impl CompiledDispatch for Decomposer {
    fn call(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
        if !self.compiled_as_defined(interp, name) {
            return None;
        }
        self.call_typed(interp, depth, name, args).or_else(|| self.call_dynamic(interp, depth, name, args))
    }

    fn call_closure(
        &self,
        interp: &mut Interpreter,
        depth: u32,
        def: &LambdaDef,
        args: &[Value],
    ) -> Option<Result<Value, String>> {
        if args.len() != def.params.len() {
            return None;
        }
        let closure = self.closures.get(&def.identity)?;
        if !self.serves(interp, &closure.assumed, &closure.callees) {
            return None;
        }
        Some(self.run_dynamic(interp, depth, closure.entry, args))
    }

    fn compiled_types(&self, interp: &Interpreter, name: &str) -> Vec<CompiledTypes> {
        let Some(cand) = self.candidates.get(name) else {
            return Vec::new();
        };
        if !self.compiled_as_defined(interp, name) {
            return Vec::new();
        }
        let slots = self.slots.borrow();
        let var_kinds = self.var_kinds.borrow();
        let mut variants: Vec<(Vec<&str>, CompiledTypes)> = slots
            .iter()
            .filter(|((owner, _), _)| owner == name)
            .filter_map(|(key, &(_, ret))| {
                let kinds = var_kinds.get(key)?;
                let vars = kinds.iter().map(|(var, kind)| (var.clone(), kind.word().to_string())).collect();
                let order = cand.params.iter().filter_map(|p| kinds.get(p).map(|k| k.word())).collect();
                Some((order, CompiledTypes { vars, returns: ret.word().to_string() }))
            })
            .collect();
        variants.sort_by(|a, b| a.0.cmp(&b.0));
        variants.into_iter().map(|(_, types)| types).collect()
    }
}

impl Decomposer {
    pub(super) fn direct_target(&self, interp: &Interpreter, name: &str, nargs: usize) -> Option<*const u8> {
        let cand = self.candidates.get(name)?;
        if cand.typed || cand.method || cand.params.len() != nargs || interp.has_custom_builtin(name) {
            return None;
        }
        if interp.definition_identity(name) != self.compiled.get(name).copied() || !self.serves(interp, &cand.assumed, &cand.callees) {
            return None;
        }
        self.dynamic.borrow().get(name).map(|built| built.function)
    }

    fn compiled_as_defined(&self, interp: &Interpreter, name: &str) -> bool {
        let served = self.candidates.get(name).is_none_or(|c| self.serves(interp, &c.assumed, &c.callees));
        self.defined_as_compiled(interp, name) && served
    }

    fn defined_as_compiled(&self, interp: &Interpreter, name: &str) -> bool {
        let Some(&baked) = self.compiled.get(name) else {
            return false;
        };
        interp.definition_identity(name).is_none_or(|live| live == baked)
    }

    fn serves(&self, interp: &Interpreter, assumed: &[String], callees: &[String]) -> bool {
        resolve_as_compiled(interp, assumed) && callees.iter().all(|g| self.defined_as_compiled(interp, g))
    }

    fn call_float(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<FloatRun> {
        for (needs_int, v) in self.integral.integral_params(name).iter().zip(args) {
            if *needs_int && !is_whole(v) {
                return None;
            }
        }
        for (needs_bound, v) in self.integral.bounded_params(name).iter().zip(args) {
            if *needs_bound && !is_bounded_integer(v) {
                return None;
            }
        }
        let arg_kinds: Vec<Kind> = args.iter().map(|v| self.value_kind(v)).collect::<Option<_>>()?;
        let (entry, ret) = self.variant(name, &arg_kinds)?;

        self.enter();
        let Some(marshaled) = self.marshal_all(args, &arg_kinds) else {
            super::callrt::leave();
            return None;
        };
        let mut state = CallState::new(interp as *mut Interpreter, self as *const Decomposer, depth, self.spill_ptr());
        let run = unsafe { std::mem::transmute::<*const u8, extern "C" fn(*mut CallState, *const u64) -> i64>(entry) };
        let bits = run(&mut state, marshaled.as_ptr());
        let ran = match state.status {
            0 => Ok(self.rebuild_result(ret, bits)),
            _ => Err(take_failure()),
        };
        super::callrt::leave();
        Some(FloatRun { ran, past_exact: state.past_exact != 0 })
    }

    fn call_dynamic(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
        if args.len() != self.candidates.get(name)?.params.len() {
            return None;
        }
        let entry = self.dynamic_entry(name)?;
        Some(self.run_dynamic(interp, depth, entry, args))
    }

    fn run_dynamic(&self, interp: &mut Interpreter, depth: u32, entry: *const u8, args: &[Value]) -> Result<Value, String> {
        count_dynamic_run();
        self.enter();
        let handles: Vec<i64> = args.iter().map(|v| super::dynrt::boxed(v.clone())).collect();
        let mut state = CallState::new(interp as *mut Interpreter, self as *const Decomposer, depth, self.spill_ptr());
        let run = unsafe { std::mem::transmute::<*const u8, extern "C" fn(*mut CallState, *const i64) -> i64>(entry) };
        let h = run(&mut state, handles.as_ptr());
        let ran = match state.status {
            0 => Ok(super::dynrt::unboxed(h)),
            _ => Err(take_failure()),
        };
        super::callrt::leave();
        ran
    }

    fn enter(&self) {
        if super::callrt::enter() {
            super::structrt::reset();
            super::arrt::reset();
            self.reset_shim_call();
        }
    }

    fn dynamic_entry(&self, name: &str) -> Option<*const u8> {
        if let Some(built) = self.dynamic.borrow().get(name) {
            return Some(built.entry);
        }
        if self.dynamic_failed.borrow().contains(name) {
            return None;
        }
        let cand = self.candidates.get(name)?;
        let mut module = self.module.borrow_mut();
        let mut batch = Batch::default();
        let defined = {
            let mut pool = self.pool.borrow_mut();
            let plan = DynPlan {
                name,
                owner: (!cand.method).then_some(name),
                params: &cand.params,
                annotations: &cand.annotations,
                body: &cand.body,
                bound: &[],
                specs: None,
            };
            define_dynamic(&mut module, &self.rt, self.limits, &plan, &mut pool, &mut batch)
        };
        let finalized = defined.and_then(|ids| {
            batch.define(&mut module, &mut self.optimizer.borrow_mut(), None)?;
            module.finalize_definitions().map_err(|e| e.to_string())?;
            Ok(ids)
        });
        match finalized {
            Ok((function, entry)) => {
                let built = Compiled {
                    function: module.get_finalized_function(function),
                    entry: module.get_finalized_function(entry),
                };
                self.dynamic.borrow_mut().insert(name.to_string(), built);
                Some(built.entry)
            }
            Err(_) => {
                self.dynamic_failed.borrow_mut().insert(name.to_string());
                None
            }
        }
    }
}

fn define_dynamic(
    module: &mut JITModule,
    rt: &HashMap<&'static str, FuncId>,
    limits: Limits,
    plan: &DynPlan,
    pool: &mut Pool,
    batch: &mut Batch,
) -> Result<(FuncId, FuncId), String> {
    let id = lower_dyn_function(module, rt, limits, plan, pool, batch)?;
    let entry = declare_entry(module, &format!("{}$dyn", plan.name))?;
    define_entry(module, id, entry, &vec![types::I64; plan.params.len()], types::I64, false, None, batch)?;
    Ok((id, entry))
}

impl Candidate {
    fn is_source(&self) -> bool {
        self.name == self.of
    }

    fn plan(&self) -> DynPlan<'_> {
        DynPlan {
            name: &self.name,
            owner: (!self.method).then_some(self.name.as_str()),
            params: &self.params,
            annotations: &self.annotations,
            body: &self.body,
            bound: &[],
            specs: None,
        }
    }
}

fn closure_name(def: &LambdaDef) -> String {
    format!("closure${:016x}", def.identity)
}

impl Decomposer {
    fn rebuild_result(&self, ret: Kind, bits: i64) -> Value {
        let value = self.rebuilt(ret, bits);
        if is_buffer(ret) {
            super::arrt::release(bits);
        }
        value
    }

    fn rebuilt(&self, ret: Kind, bits: i64) -> Value {
        let number = || f64::from_bits(bits as u64);
        let array = || super::arrt::bits(bits);
        match ret {
            Kind::Num => Value::Number(number()),
            Kind::Int => whole_number(bits as i128),
            Kind::Bool => Value::Bool(number() != 0.0),
            Kind::Unit => Value::Void,
            Kind::Str => Value::Str(super::strrt::get(bits).expect("a compiled string result is still in the arena")),
            Kind::NumArray => Value::Array(array().into_iter().map(|b| Value::Number(f64::from_bits(b))).collect()),
            Kind::IntArray => Value::Array(array().into_iter().map(|b| whole_number(b as i64 as i128)).collect()),
            Kind::StrArray => Value::Array(
                array()
                    .into_iter()
                    .map(|b| Value::Str(super::strrt::get(b as i64).expect("an array's strings are in the arena")))
                    .collect(),
            ),
            Kind::BoolArray => Value::Array(array().into_iter().map(|b| Value::Bool(f64::from_bits(b) != 0.0)).collect()),
            Kind::Handle => {
                let kind = self.query_obj_typename(bits).unwrap_or_else(|| "crate".to_string());
                Value::Extern(ExternHandle { kind, id: bits as u64 })
            }
            Kind::Struct(lid) => self.rebuild_struct(lid, bits).expect("a compiled struct result rebuilds"),
            Kind::Array(_) => {
                let elem = self.layouts.borrow().element(ret).expect("an array kind names its element");
                Value::Array(array().into_iter().map(|slot| self.rebuilt(elem, slot as i64)).collect())
            }
            Kind::Tuple(id) => {
                let kinds = self.layouts.borrow().tuple_kinds(id).to_vec();
                Value::Array(array().into_iter().zip(kinds).map(|(slot, kind)| self.rebuilt(kind, slot as i64)).collect())
            }
        }
    }
}

fn only_arrays_down(v: &Value) -> bool {
    matches!(v, Value::Array(items) if items.iter().all(only_arrays_down))
}

fn is_buffer(kind: Kind) -> bool {
    matches!(kind, Kind::NumArray | Kind::IntArray | Kind::StrArray | Kind::BoolArray | Kind::Array(_) | Kind::Tuple(_) | Kind::Str)
}

impl Decomposer {
    #[cfg(test)]
    pub(super) fn uncompiled(&self, stmts: &[Stmt]) -> Vec<String> {
        let mut out: Vec<String> = self.dynamic_failed.borrow().iter().cloned().collect();
        for def in closures_in(stmts) {
            if !self.closures.contains_key(&def.identity) {
                out.push(format!("closure${:016x}", def.identity));
            }
        }
        out.sort();
        out
    }

    #[cfg(test)]
    fn call_num(&self, name: &str, args: &[f64]) -> Option<f64> {
        let vs: Vec<Value> = args.iter().map(|&n| Value::Number(n)).collect();
        match self.call(&mut Interpreter::new(), 0, name, &vs)? {
            Ok(Value::Number(n)) => Some(n),
            Ok(Value::Bool(b)) => Some(if b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }
}

fn resolve_as_compiled(interp: &Interpreter, assumed: &[String]) -> bool {
    assumed.iter().all(|name| interp.reaches_builtin(name))
}

fn with_flat_wrappers(
    crate_symbols: &[(String, *const u8)],
    lib: &Option<std::sync::Arc<libloading::Library>>,
) -> Vec<(String, *const u8)> {
    let mut symbols = crate_symbols.to_vec();
    let Some(lib) = lib else { return symbols };
    for (name, _) in crate_symbols {
        let flat = format!("{name}__flat");
        if let Ok(found) = unsafe { lib.get::<unsafe extern "C" fn()>(flat.as_bytes()) } {
            symbols.push((flat, *found as *const u8));
        }
    }
    symbols
}

fn kind_of_tag(tag: u16) -> Option<Kind> {
    use super::crate_shim::{tag_base, tag_elem};
    match tag_base(tag) {
        1 => Some(Kind::Num),
        2 => Some(Kind::Bool),
        3 => Some(Kind::Str),
        4 => Some(Kind::Handle),
        6 => Some(Kind::Unit),
        7 => match tag_elem(tag) {
            1 => Some(Kind::NumArray),
            2 => Some(Kind::BoolArray),
            3 => Some(Kind::StrArray),
            _ => None,
        },
        _ => None,
    }
}

fn query_crate_kinds(
    calls: &[super::crate_shim::CrateCall],
    lib: &Option<std::sync::Arc<libloading::Library>>,
) -> HashMap<String, Kind> {
    let mut out = HashMap::new();
    let Some(lib) = lib else {
        return out;
    };
    for c in calls {
        let sym = format!("{}__kind", c.mangled);
        if let Ok(f) = unsafe { lib.get::<unsafe extern "C" fn() -> u16>(sym.as_bytes()) } {
            let tag = unsafe { f() };
            if let Some(k) = kind_of_tag(tag) {
                out.insert(c.mangled.clone(), k);
            }
        }
    }
    out
}

const MOST_VARIANTS: usize = 256;

fn resolve_variants(
    sources: &[Candidate],
    crate_kinds: &HashMap<String, Kind>,
    layouts: &RefCell<LayoutRegistry>,
) -> (HashMap<String, Kind>, Vec<Candidate>) {
    let by_name: HashMap<&str, &Candidate> = sources.iter().map(|c| (c.name.as_str(), c)).collect();
    let mut variants: BTreeMap<String, Call> =
        sources.iter().map(|c| (c.name.clone(), (c.name.clone(), c.kinds.clone()))).collect();
    let mut fn_ret: HashMap<String, Kind> = crate_kinds.clone();
    for c in sources {
        fn_ret.insert(c.name.clone(), Kind::Num);
    }
    let mut callees: HashMap<String, HashSet<String>> = HashMap::new();
    let mut rounds = 0;
    loop {
        let mut changed = false;
        let mut found: Vec<Call> = Vec::new();
        for (name, (of, kinds)) in &variants {
            let source = by_name[of.as_str()];
            let reached = RefCell::new(HashSet::new());
            match resolve::resolve_with(of, &source.params, kinds, &source.body, &fn_ret, layouts, Some(&reached)) {
                Some(r) => {
                    if fn_ret.get(name) != Some(&r.ret_kind) {
                        fn_ret.insert(name.clone(), r.ret_kind);
                        changed = true;
                    }
                }
                None => {
                    if fn_ret.remove(name).is_some() {
                        changed = true;
                    }
                }
            }
            let calls: Vec<Call> = reached
                .into_inner()
                .into_iter()
                .filter(|(callee, kinds)| by_name.get(callee.as_str()).is_some_and(|c| c.params.len() == kinds.len()))
                .collect();
            callees.insert(name.clone(), calls.iter().map(|(callee, kinds)| variant_name(callee, kinds)).collect());
            found.extend(calls);
        }
        for (of, kinds) in found {
            let name = variant_name(&of, &kinds);
            if variants.len() < MOST_VARIANTS && !variants.contains_key(&name) {
                fn_ret.insert(name.clone(), Kind::Num);
                variants.insert(name, (of, kinds));
                changed = true;
            }
        }
        rounds += 1;
        if !changed || rounds > variants.len() + 2 {
            break;
        }
    }
    let expanded = variants
        .into_iter()
        .map(|(name, (of, kinds))| {
            let source = by_name[of.as_str()];
            Candidate {
                callees: callees.remove(&name).unwrap_or_default(),
                name,
                of,
                kinds,
                params: source.params.clone(),
                annotations: source.annotations.clone(),
                body: Rc::clone(&source.body),
                method: source.method,
            }
        })
        .collect();
    (fn_ret, expanded)
}

#[cfg(test)]
pub(super) mod counting {
    use std::cell::Cell;
    use std::rc::Rc;

    use acord_core::interp::{CompiledDispatch, CompiledTypes, Interpreter, LambdaDef, Value};

    use super::Decomposer;

    struct Counted {
        inner: Rc<Decomposer>,
        served: Rc<Cell<u32>>,
    }

    impl CompiledDispatch for Counted {
        fn call(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
            let answer = self.inner.call(interp, depth, name, args);
            if answer.is_some() {
                self.served.set(self.served.get() + 1);
            }
            answer
        }

        fn call_closure(
            &self,
            interp: &mut Interpreter,
            depth: u32,
            def: &LambdaDef,
            args: &[Value],
        ) -> Option<Result<Value, String>> {
            let answer = self.inner.call_closure(interp, depth, def, args);
            if answer.is_some() {
                self.served.set(self.served.get() + 1);
            }
            answer
        }

        fn compiled_types(&self, interp: &Interpreter, name: &str) -> Vec<CompiledTypes> {
            self.inner.compiled_types(interp, name)
        }
    }

    pub fn count_dispatch(interp: &mut Interpreter, jit: Rc<Decomposer>) -> Rc<Cell<u32>> {
        let served = Rc::new(Cell::new(0));
        interp.set_compiled_dispatch(Rc::new(Counted { inner: jit, served: served.clone() }));
        served
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::{parse_program, Interpreter};
    use std::rc::Rc;

    fn build(src: &str) -> Result<Decomposer, String> {
        Decomposer::build(parse_program(src).map_err(|e| e.to_string())?, Limits::default())
    }

    fn build_with_crate(
        src: &str,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<libloading::Library>>,
    ) -> Result<Decomposer, String> {
        Decomposer::build_with_crate(
            parse_program(src).map_err(|e| e.to_string())?,
            crate_symbols,
            lib,
            Limits::default(),
        )
    }

    const FIB: &str = "fn fib(n) {\n    if (n < 2) { return n }\n    return fib(n - 1) + fib(n - 2)\n}";
    const IS_PRIME: &str = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}";

    #[test]
    fn fib_compiles_and_is_correct() {
        let jit = build(FIB).unwrap();
        assert_eq!(jit.call_num("fib", &[10.0]), Some(55.0));
        assert_eq!(jit.call_num("fib", &[20.0]), Some(6765.0));
        assert_eq!(jit.call_num("fib", &[30.0]), Some(832040.0));
    }

    #[test]
    fn is_prime_while_and_mod_are_correct() {
        let jit = build(IS_PRIME).unwrap();
        assert_eq!(jit.call_num("is_prime", &[7.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[9.0]), Some(0.0));
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[1.0]), Some(0.0));
    }

    #[test]
    fn round_is_half_away_from_zero_not_half_even() {
        let jit = build("fn r(x) {\n    return round(x)\n}").unwrap();
        assert_eq!(jit.call_num("r", &[2.5]), Some(3.0));
        assert_eq!(jit.call_num("r", &[3.5]), Some(4.0));
        assert_eq!(jit.call_num("r", &[-2.5]), Some(-3.0));
    }

    #[test]
    fn scalar_builtins_match_std() {
        let jit = build(
            "fn f(x) {\n    return sqrt(x) + floor(x / 2) + ceil(x) + abs(0 - x) + pow(x, 3)\n}",
        )
        .unwrap();
        let x = 9.3f64;
        let want = x.sqrt() + (x / 2.0).floor() + x.ceil() + (-x).abs() + x.powf(3.0);
        let got = jit.call_num("f", &[x]).unwrap();
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }

    #[test]
    fn log_and_ln_match_interpreter_bases() {
        let jit = build(
            "fn g(x) {\n    return ln(x) + log(x) + log(x, 2)\n}",
        )
        .unwrap();
        let x = 12.0f64;
        let want = x.ln() + x.log10() + x.log(2.0);
        let got = jit.call_num("g", &[x]).unwrap();
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }

    #[test]
    fn unlowerable_body_declines_to_none() {
        let jit = build("fn s(x) {\n    return \"hi\"\n}").unwrap();
        assert_eq!(jit.call_num("s", &[1.0]), None);
        let jit2 = build("fn viahelper(x) {\n    return other(x)\n}").unwrap();
        assert_eq!(jit2.call_num("viahelper", &[1.0]), None);
    }

    #[test]
    fn dashu_source_runs_on_dynamic_values_and_stays_exact() {
        let exact = "enable bignum\nfn h(x) {\n    return x * x\n}";
        let want = Ok("152415787532388367501905199875019052100".to_string());
        assert_eq!(served(exact, "h(12345678901234567890)"), (want.clone(), 1));
        let untyped = "fn h(x) {\n    return x * x\n}";
        assert_eq!(served(untyped, "h(12345678901234567890)"), (want, 1));
        let floats = "enable f64\nfn h(x) {\n    return x * x\n}";
        let refused = Err("integer literal exceeds f64 precision — add `enable bignum` for exact bignums".to_string());
        assert_eq!(served(floats, "h(12345678901234567890)"), (refused, 0));
    }

    const K1: &str = "fn k(x) {\n    return x + 1\n}";
    const K2: &str = "fn k(x) {\n    return x + 2\n}";

    const UNBUILT: &str = "use crate::libm\nfn s(x) {\n    return crate::libm::sqrt(x)\n}\nfn p(x) {\n    return x + 1\n}";

    extern "C" fn stand_in_sqrt(out: *mut u8, args: *const u8, _count: usize) {
        use crate::decomposer::crate_shim::{ABI_OFF_NUM, ABI_OFF_TAG};
        unsafe {
            let x = (args.add(ABI_OFF_NUM as usize) as *const f64).read_unaligned();
            out.add(ABI_OFF_TAG as usize).write(1);
            (out.add(ABI_OFF_NUM as usize) as *mut f64).write_unaligned(x.sqrt());
        }
    }

    fn evaluated(jit: Decomposer) -> (String, String) {
        let mut interp = Interpreter::new();
        interp.exec(UNBUILT).unwrap();
        interp.set_compiled_dispatch(Rc::new(jit));
        let shown = |r: Result<acord_core::interp::Value, acord_core::interp::Diagnostic>| match r {
            Ok(value) => value.display(),
            Err(e) => e.to_string(),
        };
        (shown(interp.eval("p(1)")), shown(interp.eval("s(16)")))
    }

    #[test]
    fn a_crate_call_whose_symbol_is_not_built_yet_compiles_to_an_error_and_not_a_crash() {
        let unbuilt = build(UNBUILT).expect("the JIT builds a program whose crate is not built yet");
        assert_eq!(
            evaluated(unbuilt),
            ("2".to_string(), "call-on-path 'crate::libm::sqrt(...)' is not supported".to_string()),
            "p computes, and s reports the crate call it cannot make yet"
        );

        let symbols = vec![("acord__libm__sqrt".to_string(), stand_in_sqrt as *const u8)];
        let built = build_with_crate(UNBUILT, &symbols, None).expect("the JIT builds the program once the symbol is there");
        assert_eq!(evaluated(built), ("2".to_string(), "4".to_string()), "with the crate call's symbol given, s calls it");
    }

    #[test]
    fn a_function_redefined_while_running_runs_its_new_body() {
        let mut interp = Interpreter::new();
        interp.exec(K1).unwrap();
        let served = counting::count_dispatch(&mut interp, Rc::new(build(K1).unwrap()));
        assert_eq!((interp.eval("k(4)").unwrap().display(), served.get()), ("5".to_string(), 1));
        interp.exec(K2).unwrap();
        assert_eq!((interp.eval("k(4)").unwrap().display(), served.get()), ("6".to_string(), 1));
        interp.exec(K1).unwrap();
        assert_eq!((interp.eval("k(4)").unwrap().display(), served.get()), ("5".to_string(), 2));
    }

    fn numbers_in_and_out() -> Vec<CompiledTypes> {
        let vars = HashMap::from([("x".to_string(), "a64".to_string())]);
        vec![CompiledTypes { vars, returns: "a64".to_string() }]
    }

    fn types_of(src: &str, name: &str) -> Vec<CompiledTypes> {
        let jit = build(src).unwrap();
        let mut interp = Interpreter::new();
        interp.exec(src).unwrap();
        jit.compiled_types(&interp, name)
    }

    fn compiled_as(vars: &[(&str, &str)], returns: &str) -> Vec<CompiledTypes> {
        let vars = vars.iter().map(|(v, k)| (v.to_string(), k.to_string())).collect();
        vec![CompiledTypes { vars, returns: returns.to_string() }]
    }

    const PASSES_AN_ARRAY: &str = "fn total(xs) {\n    return xs[0] + xs[1]\n}\nfn f(n) {\n    return total([n, n + 1])\n}";
    const PASSES_TO_AN_UNTYPABLE: &str = "fn total(xs) {\n    return xs[0] + xs\n}\nfn f(n) {\n    return total([n, n + 1])\n}";

    #[test]
    fn a_typed_caller_reaches_its_callee_compiled_for_the_kinds_it_passes() {
        assert_eq!(types_of(PASSES_AN_ARRAY, "f"), compiled_as(&[("n", "a64")], "a64"));
        assert_eq!(types_of(PASSES_AN_ARRAY, "total"), compiled_as(&[("xs", "array of a64")], "a64"));
        let jit = build(PASSES_AN_ARRAY).unwrap();
        let mut interp = Interpreter::new();
        interp.exec(PASSES_AN_ARRAY).unwrap();
        assert_eq!(jit.call(&mut interp, 0, "f", &[Value::Number(3.0)]).map(|r| r.map(|v| v.display())), Some(Ok("7".to_string())));
        assert_eq!(types_of(PASSES_TO_AN_UNTYPABLE, "f"), Vec::<CompiledTypes>::new());
    }

    const MAKES_ARRAYS: &str = "fn total(xs) {\n    let s = 0\n    for x in xs {\n        s = s + x\n    }\n    return s\n}\nfn pair(n) {\n    return [n, n + 1]\n}\nfn f(n) {\n    let a = pair(n)\n    let b = map(a, |k| k * 2)\n    return total(b) + sum(pair(n)) + len(filter(b, |k| k > 6)) + a[1]\n}\nfn past(n) {\n    let a = [n, 2]\n    for x in a {\n        n = n + x\n    }\n    return a[5]\n}";

    #[test]
    fn every_array_a_typed_call_makes_is_released() {
        use super::super::arrt::live;
        assert_eq!(types_of(MAKES_ARRAYS, "f"), compiled_as(&[("a", "array of a64"), ("b", "array of a64"), ("k", "a64"), ("n", "a64")], "a64"));
        let jit = build(MAKES_ARRAYS).unwrap();
        let mut interp = Interpreter::new();
        interp.exec(MAKES_ARRAYS).unwrap();
        let before = live();
        let shown = |r: Option<Result<Value, String>>| r.map(|r| r.map(|v| v.display()));
        assert_eq!(shown(jit.call(&mut interp, 0, "f", &[Value::Number(3.0)])), Some(Ok("26".to_string())));
        assert_eq!(live(), before);
        assert_eq!(shown(jit.call(&mut interp, 0, "past", &[Value::Number(1.0)])), Some(Err("index 5 out of bounds (len 2)".to_string())));
        assert_eq!(live(), before);
        let given = Value::Array(vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.5)]);
        assert_eq!(shown(jit.call(&mut interp, 0, "total", &[given])), Some(Ok("6.5".to_string())));
        assert_eq!(live(), before);
    }

    const MAYBE_ASSIGNED: &str = "fn maybe(n) {\n    if (n > 0) {\n        a = [n]\n    }\n    return len(a)\n}";
    const ASSIGNED_FIRST: &str = "fn maybe(n) {\n    let a = [0, 0]\n    if (n > 0) {\n        a = [n]\n    }\n    return len(a)\n}";

    #[test]
    fn an_array_read_before_it_is_surely_assigned_stays_off_the_typed_tier() {
        assert_eq!(types_of(MAYBE_ASSIGNED, "maybe"), Vec::<CompiledTypes>::new());
        let jit = Rc::new(build(MAYBE_ASSIGNED).unwrap());
        for call in ["maybe(1)", "maybe(0)"] {
            let mut through = Interpreter::new();
            through.exec(MAYBE_ASSIGNED).unwrap();
            through.set_compiled_dispatch(jit.clone());
            let mut alone = Interpreter::new();
            alone.exec(MAYBE_ASSIGNED).unwrap();
            let answer = |i: &mut Interpreter| i.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            assert_eq!(answer(&mut through), answer(&mut alone), "{call}");
        }
        assert_eq!(types_of(ASSIGNED_FIRST, "maybe"), compiled_as(&[("a", "array of a64"), ("n", "a64")], "a64"));
    }

    #[test]
    fn the_count_of_live_arrays_sees_one_still_held() {
        use super::super::arrt::{from_bits, live, release};
        let before = live();
        let held = from_bits(&[1.0f64.to_bits()]);
        assert_eq!(live(), before + 1);
        release(held);
        assert_eq!(live(), before);
    }

    #[test]
    fn the_jit_reports_the_types_it_compiled_while_the_definition_stands() {
        let jit = build(K1).unwrap();
        let mut interp = Interpreter::new();
        interp.exec(K1).unwrap();
        assert_eq!(jit.compiled_types(&interp, "k"), numbers_in_and_out());
        interp.exec(K2).unwrap();
        assert_eq!(jit.compiled_types(&interp, "k"), Vec::<CompiledTypes>::new());
    }

    #[test]
    fn interpreter_routes_through_the_jit() {
        let src = "fn sq(x) {\n    return x * x\n}\nfn cube(x) {\n    return x * x * x\n}";
        let jit = Rc::new(build(src).unwrap());
        let mut i = Interpreter::new();
        i.exec(src).unwrap();
        assert_eq!(i.eval("sq(7)").unwrap().display(), "49");
        i.set_compiled_dispatch(jit);
        assert_eq!(i.eval("sq(7)").unwrap().display(), "49");
        assert_eq!(i.eval("cube(4)").unwrap().display(), "64");
    }

    #[test]
    fn cross_function_calls_compile() {
        let src = "fn dbl(x) {\n    return x * 2\n}\nfn quad(x) {\n    return dbl(dbl(x))\n}";
        let jit = build(src).unwrap();
        assert_eq!(jit.call_num("dbl", &[5.0]), Some(10.0));
        assert_eq!(jit.call_num("quad", &[5.0]), Some(20.0));
    }

    #[test]
    fn mutual_recursion_compiles() {
        let src = "fn is_even(n) {\n    if (n == 0) { return 1 }\n    return is_odd(n - 1)\n}\nfn is_odd(n) {\n    if (n == 0) { return 0 }\n    return is_even(n - 1)\n}";
        let jit = build(src).unwrap();
        assert_eq!(jit.call_num("is_even", &[10.0]), Some(1.0));
        assert_eq!(jit.call_num("is_even", &[7.0]), Some(0.0));
        assert_eq!(jit.call_num("is_odd", &[3.0]), Some(1.0));
    }

    #[test]
    fn a_caller_of_a_dynamic_callee_is_served_with_it() {
        let src = "fn bad(x) {\n    return sum(x)\n}\nfn caller(x) {\n    return bad(x) + 1\n}";
        assert_eq!(served(src, "caller(3)"), (interpreted(src, "caller(3)"), 2));
        let unlowered = "fn bad(x) {\n    fn inner() {\n        return x\n    }\n    return inner()\n}\nfn caller(x) {\n    return len(bad(x)) + 1\n}";
        assert_eq!(served(unlowered, "caller([3])"), (interpreted(unlowered, "caller([3])"), 1));
    }

    #[test]
    fn count_primes_is_fully_native_via_cross_fn() {
        let src = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}\nfn count_primes(limit) {\n    let count = 0\n    let i = 0\n    while (i < limit) {\n        count = count + is_prime(i)\n        i = i + 1\n    }\n    return count\n}";
        let jit = build(src).unwrap();
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("count_primes", &[50000.0]), Some(5133.0));
    }

    #[test]
    fn user_fn_shadows_builtin_name() {
        let jit = build("fn sin(x) {\n    return x + 1\n}").unwrap();
        assert_eq!(jit.call_num("sin", &[3.0]), Some(4.0));
    }

    fn jit_matches_interp(src: &str, call: &str) {
        let jit = Rc::new(build(src).unwrap());
        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        let interp = a.eval(call).unwrap().display();
        let mut b = Interpreter::new();
        b.exec(src).unwrap();
        b.set_compiled_dispatch(jit);
        let before = crate::decomposer::arrt::live();
        let jitted = b.eval(call).unwrap().display();
        assert_eq!(interp, jitted, "src={src:?} call={call:?} interp={interp} jit={jitted}");
        crate::decomposer::structrt::reset();
        assert_eq!(crate::decomposer::arrt::live(), before, "{call} leaves no buffer behind");
    }

    #[test]
    fn a_body_ending_in_an_expression_matches_the_interpreter() {
        jit_matches_interp("fn f(x) {\n    x * 2\n}", "f(5)");
        jit_matches_interp("fn h(x) {\n    let d = x * 2\n    d + 1\n}", "h(5)");
        jit_matches_interp("fn p(x) {\n    if (x > 1) {\n        x * 10\n    } else {\n        x\n    }\n}", "p(5)");
        jit_matches_interp("fn p(x) {\n    if (x > 1) {\n        x * 10\n    } else {\n        x\n    }\n}", "p(0)");
        jit_matches_interp("fn fact(n) {\n    if (n <= 1) {\n        return 1\n    }\n    n * fact(n - 1)\n}", "fact(9)");
    }

    #[test]
    fn squaring_matches_the_interpreter() {
        for call in ["s(3)", "s(-7)", "s(0)", "s(0.1)", "s(1e150)", "s(1e-200)", "s(-0.0)"] {
            jit_matches_interp("fn s(x) {\n    return x ^ 2\n}", call);
        }
        jit_matches_interp("fn c(x) {\n    return x ^ 3\n}", "c(7)");
        jit_matches_interp("fn r(x) {\n    return x ^ 0.5\n}", "r(2)");
    }

    #[test]
    fn a_redefined_function_is_never_served_from_the_first_body() {
        let src = "fn f(n) { return n * 2 }\nlet a = f(5)\nfn f(n) { return n * 3 }\nlet b = f(5)\na * 1000 + b\n";
        let jit = Rc::new(build(src).unwrap());
        let mut plain = Interpreter::new();
        let mut jitted = Interpreter::new();
        jitted.set_compiled_dispatch(jit);
        assert_eq!(plain.exec(src).unwrap().unwrap().display(), "10015");
        assert_eq!(jitted.exec(src).unwrap().unwrap().display(), "10015");
    }

    #[test]
    fn redefinition_invalidates_through_callers() {
        let src = "fn f(n) { return n * 2 }\nfn g(n) { return f(n) + 1 }\nlet a = g(5)\nfn f(n) { return n * 3 }\nlet b = g(5)\na * 1000 + b\n";
        let jit = Rc::new(build(src).unwrap());
        let mut plain = Interpreter::new();
        let mut jitted = Interpreter::new();
        jitted.set_compiled_dispatch(jit);
        let want = plain.exec(src).unwrap().unwrap().display();
        assert_eq!(want, "11016");
        assert_eq!(jitted.exec(src).unwrap().unwrap().display(), want);
    }

    #[test]
    fn integer_exponents_match_the_interpreter() {
        for n in [3, 4, 5, 7, 8, 9, 16, 31, 32, 64] {
            let src = format!("fn f(x) {{\n    return x ^ {n}\n}}");
            for call in ["f(3)", "f(-2.5)", "f(1.0000001)", "f(0)", "f(-0.0)", "f(1e40)"] {
                jit_matches_interp(&src, call);
            }
        }
    }

    #[test]
    fn a_variable_exponent_matches_the_interpreter() {
        let src = "fn f(x, n) {\n    return x ^ n\n}";
        for call in ["f(3, 8)", "f(1.0000001, 16)", "f(2, 0.5)", "f(2, -3)", "f(7, 3)"] {
            jit_matches_interp(src, call);
        }
        jit_matches_interp("fn f(x, n) {\n    return pow(x, n)\n}", "f(1.0000001, 16)");
    }

    #[test]
    fn folded_exponents_match_the_interpreter() {
        for src in [
            "fn f(x) {\n    return x ^ 1\n}",
            "fn f(x) {\n    return x ^ 0\n}",
            "fn f(x) {\n    return x ^ -1\n}",
            "fn f(x) {\n    return pow(x)\n}",
            "fn f(x) {\n    return pow(x, 2)\n}",
            "fn f(x) {\n    return pow(x, 1)\n}",
        ] {
            for call in ["f(3)", "f(-7)", "f(0.25)", "f(1e150)", "f(-0.5)"] {
                jit_matches_interp(src, call);
            }
        }
    }

    #[test]
    fn log_with_a_constant_base_matches_the_interpreter() {
        for base in ["2", "10", "2.5"] {
            let src = format!("fn f(x) {{\n    return log(x, {base})\n}}");
            for call in ["f(8)", "f(1000)", "f(0.5)", "f(1)"] {
                jit_matches_interp(&src, call);
            }
        }
        jit_matches_interp("fn f(x, b) {\n    return log(x, b)\n}", "f(8, 2)");
    }

    #[test]
    fn an_oversized_argument_declines_to_the_interpreter() {
        let src = "fn m(n) {\n    let d = 3\n    return n % d\n}";
        jit_matches_interp(src, "m(100)");
        jit_matches_interp(src, "m(1e17)");
        jit_matches_interp(src, "m(1e16 + 1)");
        jit_matches_interp("fn p(n) {\n    let d = 3\n    return n % d == 0\n}", "p(1e17)");
    }

    #[test]
    fn a_fractional_argument_declines_to_the_interpreter() {
        let src = "fn m(n) {\n    let d = 3\n    return n % d\n}";
        jit_matches_interp(src, "m(7.5)");
        jit_matches_interp("fn p(n) {\n    let d = 3\n    return n % d == 0\n}", "p(7.5)");
    }

    #[test]
    fn modulo_of_large_values_matches_interpreter() {
        jit_matches_interp("fn m(a) {\n    return a % 3\n}", "m(1e17)");
        jit_matches_interp("fn m(a) {\n    return a % 7\n}", "m(1e16)");
        jit_matches_interp("fn m(a) {\n    return a % 3\n}", "m(1e15)");
    }

    #[test]
    fn division_by_a_power_of_two_matches_interpreter() {
        jit_matches_interp("fn h(x) {\n    return x / 2\n}", "h(7)");
        jit_matches_interp("fn q(x) {\n    return x / 4\n}", "q(-9)");
        jit_matches_interp("fn e(x) {\n    return x / 0.25\n}", "e(3)");
        jit_matches_interp("fn n(x) {\n    return x / -2\n}", "n(5)");
        jit_matches_interp("fn t(x) {\n    return x / 3\n}", "t(7)");
    }

    #[test]
    fn modulo_by_a_power_of_two_matches_interpreter() {
        jit_matches_interp("fn p(x) {\n    return x % 2\n}", "p(7)");
        jit_matches_interp("fn p(x) {\n    return x % 2\n}", "p(-7)");
        jit_matches_interp("fn p(x) {\n    return x % 8\n}", "p(100)");
        jit_matches_interp("fn p(x) {\n    return x % 3\n}", "p(100)");
    }

    #[test]
    fn halving_loop_matches_interpreter() {
        let src = "fn collatz(n) {\n    let x = n\n    let steps = 0\n    while (x > 1) {\n        if (x % 2 == 0) { x = x / 2 } else { x = 3 * x + 1 }\n        steps = steps + 1\n    }\n    return steps\n}";
        jit_matches_interp(src, "collatz(27)");
        jit_matches_interp(src, "collatz(97)");
    }

    #[test]
    fn tail_expression_return_matches_interpreter() {
        jit_matches_interp("fn sq(x) {\n    x * x\n}", "sq(6)");
    }

    #[test]
    fn bool_return_matches_interpreter() {
        jit_matches_interp("fn positive(x) {\n    return x > 0\n}", "positive(5)");
        jit_matches_interp("fn positive(x) {\n    return x > 0\n}", "positive(-3)");
    }

    #[test]
    #[ignore = "co-compiles a shim against libm and calls it from Cranelift; run with --ignored"]
    fn cranelift_calls_cocompiled_shim_symbol() {
        use cranelift_codegen::ir::{types, AbiParam, InstBuilder, UserFuncName};
        use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
        use cranelift_module::{Linkage, Module};

        let shim = "#[no_mangle]\npub extern \"C\" fn acord__libm__sin(x: f64) -> f64 {\n    std::panic::catch_unwind(|| libm::sin(x)).unwrap_or(f64::NAN)\n}\n";
        let dir = std::env::temp_dir().join(format!("acord-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nlibm = \"0.2\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), shim).unwrap();
        let build = crate::decomposer::crate_shim::shim_cargo("cargo", &dir)
            .args(["build", "--quiet"])
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        let sym: libloading::Symbol<unsafe extern "C" fn(f64) -> f64> =
            unsafe { lib.get(b"acord__libm__sin").unwrap() };
        let ptr: *const u8 = *sym as *const u8;

        let mut flags = settings::builder();
        flags.set("use_colocated_libcalls", "false").unwrap();
        flags.set("is_pic", "false").unwrap();
        flags.set("opt_level", "speed").unwrap();
        let isa = cranelift_native::builder().unwrap().finish(settings::Flags::new(flags)).unwrap();
        let mut jb = JITBuilder::with_isa(isa, default_libcall_names());
        jb.symbol("acord__libm__sin", ptr);
        let mut module = JITModule::new(jb);

        let mut isig = module.make_signature();
        isig.params.push(AbiParam::new(types::F64));
        isig.returns.push(AbiParam::new(types::F64));
        let sin_id = module.declare_function("acord__libm__sin", Linkage::Import, &isig).unwrap();

        let mut sig = module.make_signature();
        sig.params.push(AbiParam::new(types::F64));
        sig.returns.push(AbiParam::new(types::F64));
        let s_id = module.declare_function("s", Linkage::Export, &sig).unwrap();
        let mut ctx = module.make_context();
        ctx.func.signature = sig;
        ctx.func.name = UserFuncName::user(0, s_id.as_u32());
        let mut fbctx = FunctionBuilderContext::new();
        {
            let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
            let entry = fb.create_block();
            fb.append_block_params_for_function_params(entry);
            fb.switch_to_block(entry);
            fb.seal_block(entry);
            let x = fb.block_params(entry)[0];
            let sin_ref = module.declare_func_in_func(sin_id, fb.func);
            let call = fb.ins().call(sin_ref, &[x]);
            let r = fb.inst_results(call)[0];
            fb.ins().return_(&[r]);
            fb.finalize(module.target_config());
        }
        module.define_function(s_id, &mut ctx).unwrap();
        module.clear_context(&mut ctx);
        module.finalize_definitions().unwrap();
        let s: extern "C" fn(f64) -> f64 =
            unsafe { std::mem::transmute(module.get_finalized_function(s_id)) };

        let got = s(std::f64::consts::FRAC_PI_2);
        assert!((got - 1.0).abs() < 1e-9, "cranelift-called shim sin(pi/2) = {got}");
        drop(module);
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "co-compiles a shim against libm and dispatches a crate call with no V; run with --ignored"]
    fn crate_call_dispatches_through_shim_no_v() {
        use acord_core::interp::Interpreter;
        use std::rc::Rc;

        let src = "use crate::libm\nfn s(x) {\n    return crate::libm::sin(x)\n}\nfn c(x) {\n    return crate::libm::cos(x)\n}";
        let stmts = parse_program(src).unwrap();
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let deps = crate::decomposer::crate_shim::crate_deps(&stmts);
        let shim_src = crate::decomposer::crate_shim::emit_shim(&calls);
        assert_eq!(deps, vec!["libm".to_string()]);
        assert!(shim_src.contains("acord__libm__sin"), "{shim_src}");
        assert!(!shim_src.contains("V::"), "shim must not mention V: {shim_src}");

        let dir = std::env::temp_dir().join(format!("acord-shimjit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut manifest = String::from(
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n",
        );
        for d in &deps {
            manifest.push_str(&format!("{d} = \"*\"\n"));
        }
        std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &shim_src).unwrap();
        let build = crate::decomposer::crate_shim::shim_cargo("cargo", &dir)
            .args(["build", "--quiet"])
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        let mut symbols: Vec<(String, *const u8)> = Vec::new();
        for cc in &calls {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Rc::new(build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap());
        let round6 = |v: f64| (v * 1e6).round() / 1e6;
        assert_eq!(jit.call_num("s", &[std::f64::consts::FRAC_PI_2]).map(round6), Some(1.0));
        assert_eq!(jit.call_num("c", &[0.0]).map(round6), Some(1.0));
        assert_eq!(jit.call_num("s", &[0.0]), Some(0.0));

        let mut i = Interpreter::new();
        i.exec(src).unwrap();
        i.set_compiled_dispatch(jit);
        let via_interp = i.eval("s(0)").unwrap().display();
        assert_eq!(via_interp, "0", "interpreter-routed crate call: {via_interp}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "co-compiles a shim against glam and returns a foreign object as Value::Extern; run with --ignored"]
    fn foreign_object_crate_return_is_extern_handle() {
        let src = "use crate::glam\nfn v(x) {\n    return crate::glam::Vec3::splat(x)\n}";
        let stmts = parse_program(src).unwrap();
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let deps = crate::decomposer::crate_shim::crate_deps(&stmts);
        let shim_src = crate::decomposer::crate_shim::emit_shim(&calls);
        assert!(shim_src.contains("acord__glam__Vec3__splat"), "{shim_src}");
        assert!(shim_src.contains("acord__glam__Vec3__splat__kind"), "{shim_src}");
        assert!(!shim_src.contains("V::"), "shim must not mention V");

        let dir = std::env::temp_dir().join(format!("acord-handle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut manifest = String::from(
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n",
        );
        for d in &deps {
            manifest.push_str(&format!("{d} = \"*\"\n"));
        }
        std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &shim_src).unwrap();
        let build = crate::decomposer::crate_shim::shim_cargo("cargo", &dir)
            .args(["build", "--quiet"])
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        let mut symbols: Vec<(String, *const u8)> = Vec::new();
        for cc in &calls {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap();
        match jit.call(&mut Interpreter::new(), 0, "v", &[Value::Number(2.0)]) {
            Some(Ok(Value::Extern(h))) => {
                assert!(h.kind.contains("Vec3"), "expected the real Rust type name, got {:?}", h.kind)
            }
            other => panic!("expected a foreign handle, got {other:?}"),
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "co-compiles a shim against glam and passes a Value::Extern INTO a JIT fn (R1); run with --ignored"]
    fn extern_argument_into_jit_dispatches_and_calls_crate() {
        use crate::decomposer::crate_shim::ArgKind;

        let src = "use crate::glam\nfn mk(x) {\n    return crate::glam::Vec3::splat(x)\n}\nfn lensq(p) {\n    return crate::glam::Vec3::length_squared(p)\n}";
        let stmts = parse_program(src).unwrap();
        let mut calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        for c in calls.iter_mut() {
            if c.mangled == "acord__glam__Vec3__length_squared" {
                c.arg_kinds = vec![ArgKind::Handle];
            }
        }
        let deps = crate::decomposer::crate_shim::crate_deps(&stmts);
        let shim_src = crate::decomposer::crate_shim::emit_shim(&calls);

        let dir = std::env::temp_dir().join(format!("acord-externarg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut manifest = String::from(
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n",
        );
        for d in &deps {
            manifest.push_str(&format!("{d} = \"*\"\n"));
        }
        std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &shim_src).unwrap();
        let build = crate::decomposer::crate_shim::shim_cargo("cargo", &dir)
            .args(["build", "--quiet"])
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        let mut symbols: Vec<(String, *const u8)> = Vec::new();
        for cc in &calls {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap();
        let handle = match jit.call(&mut Interpreter::new(), 0, "mk", &[Value::Number(2.0)]) {
            Some(Ok(v @ Value::Extern(_))) => v,
            other => panic!("mk should return a foreign handle, got {other:?}"),
        };
        match jit.call(&mut Interpreter::new(), 0, "lensq", &[handle]) {
            Some(Ok(Value::Number(n))) => {
                assert!((n - 12.0).abs() < 1e-4, "lensq(splat(2)) = {n} (want 12)")
            }
            other => panic!("Extern arg should dispatch through the JIT to 12, got {other:?}"),
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and crosses Vec<f64> both ways through the JIT (R2 array parity); run with --ignored"]
    fn crate_call_returning_array_drains_through_jit() {
        let src = "fn drain() {\n    return crate::provider::take()\n}\nfn sum(p) {\n    return crate::provider::total(p)\n}";
        let stmts = parse_program(src).unwrap();
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let shim = crate::decomposer::crate_shim::emit_shim(&calls);
        let lib_src = format!(
            "{shim}\npub mod provider {{\n    pub fn take() -> Vec<f64> {{ vec![1.0, 2.0, 3.0] }}\n    pub fn total(v: Vec<f64>) -> f64 {{ v.iter().sum() }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-arrret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let srcfile = dir.join("lib.rs");
        std::fs::write(&srcfile, lib_src).unwrap();
        let out_lib = dir.join(if cfg!(target_os = "macos") {
            "libprov.dylib"
        } else if cfg!(target_os = "windows") {
            "prov.dll"
        } else {
            "libprov.so"
        });
        let build = crate::decomposer::crate_shim::shim_rustc()
            .args(["--crate-name", "prov", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&srcfile)
            .arg("-o")
            .arg(&out_lib)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = std::sync::Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut symbols: Vec<(String, *const u8)> = Vec::new();
        for cc in &calls {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = build_with_crate(src, &symbols, Some(lib.clone())).unwrap();
        match jit.call(&mut Interpreter::new(), 0, "drain", &[]) {
            Some(Ok(Value::Array(a))) => {
                assert_eq!(a.len(), 3, "drain should return 3 elements, got {a:?}");
                assert!(matches!(a[0], Value::Number(n) if n == 1.0), "{a:?}");
                assert!(matches!(a[1], Value::Number(n) if n == 2.0), "{a:?}");
                assert!(matches!(a[2], Value::Number(n) if n == 3.0), "{a:?}");
            }
            other => panic!("bulk array should drain through the JIT to [1,2,3], got {other:?}"),
        }
        let arr = Value::Array(vec![Value::Number(10.0), Value::Number(20.0), Value::Number(30.0)]);
        match jit.call(&mut Interpreter::new(), 0, "sum", &[arr]) {
            Some(Ok(Value::Number(n))) => assert!((n - 60.0).abs() < 1e-9, "sum = {n}"),
            other => panic!("array arg should cross to the shim and sum to 60, got {other:?}"),
        }

        drop(jit);
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib whose calls fail and confirms compiled code raises the crate's error once; run with --ignored"]
    fn a_failing_crate_call_raises_its_error_and_runs_once() {
        let src = "fn half(x) {\n    return crate::prov::checked(x)\n}\nfn root(x) {\n    return crate::prov::strict(x)\n}\nfn once(x) {\n    return crate::prov::tick_then_fail(x)\n}\nfn seen(x) {\n    return crate::prov::ticks()\n}";
        let stmts = parse_program(src).unwrap();
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let shim = crate::decomposer::crate_shim::emit_shim(&calls);
        let lib_src = format!(
            "{shim}\npub mod prov {{\n    use std::cell::Cell;\n    thread_local! {{ static TICKS: Cell<u64> = const {{ Cell::new(0) }}; }}\n    pub fn checked(x: f64) -> Result<f64, String> {{\n        if x < 0.0 {{ Err(format!(\"negative {{x}}\")) }} else {{ Ok(x / 2.0) }}\n    }}\n    pub fn strict(x: f64) -> f64 {{\n        if x < 0.0 {{ panic!(\"no root of {{x}}\") }}\n        x.sqrt()\n    }}\n    pub fn tick_then_fail(x: f64) -> Result<f64, String> {{\n        TICKS.with(|t| t.set(t.get() + 1));\n        Err(format!(\"failed at {{x}}\"))\n    }}\n    pub fn ticks() -> f64 {{ TICKS.with(|t| t.get()) as f64 }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-fault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let srcfile = dir.join("lib.rs");
        std::fs::write(&srcfile, lib_src).unwrap();
        let out_lib = dir.join(if cfg!(target_os = "macos") {
            "libprov.dylib"
        } else if cfg!(target_os = "windows") {
            "prov.dll"
        } else {
            "libprov.so"
        });
        let build = crate::decomposer::crate_shim::shim_rustc()
            .args(["--crate-name", "prov", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&srcfile)
            .arg("-o")
            .arg(&out_lib)
            .output()
            .expect("rustc runs");
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = std::sync::Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let symbols: Vec<(String, *const u8)> = calls
            .iter()
            .map(|cc| {
                let sym: libloading::Symbol<unsafe extern "C" fn()> =
                    unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
                (cc.mangled.clone(), *sym as *const u8)
            })
            .collect();
        let jit = Rc::new(build_with_crate(src, &symbols, Some(lib.clone())).unwrap());

        let answers = |name: &str, x: f64| match jit.call(&mut Interpreter::new(), 0, name, &[Value::Number(x)]) {
            Some(Ok(Value::Number(n))) => Ok(n),
            Some(Err(e)) => Err(e),
            other => panic!("{name}({x}) gave {other:?}"),
        };
        assert_eq!(answers("half", 4.0), Ok(2.0), "an Ok result is the answer");
        assert_eq!(answers("half", -4.0), Err("\"negative -4\"".to_string()), "an Err raises the crate's message");
        assert_eq!(answers("root", 9.0), Ok(3.0), "a call that returns is the answer");
        assert_eq!(answers("root", -9.0), Err("no root of -9".to_string()), "a panic raises its message");
        assert_eq!(answers("half", 4.0), Ok(2.0), "an error does not outlive the call that raised it");

        let mut interp = Interpreter::new();
        crate::decomposer::foreign_hook::CrateLayer::new(lib.clone()).apply(&mut interp);
        interp.exec(src).unwrap();
        interp.set_compiled_dispatch(jit.clone());
        let failed = interp.eval("once(1)").map(|v| v.display()).map_err(|e| e.to_string());
        assert_eq!(failed, Err("\"failed at 1\"".to_string()), "the compiled failure is the call's error");
        assert_eq!(answers("seen", 0.0), Ok(1.0), "the failing call ran the crate once, with no rerun");
        let _ = interp.eval("once(2)");
        assert_eq!(answers("seen", 0.0), Ok(2.0), "a second failing call counts too, so one means once");

        drop(interp);
        drop(jit);
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib whose verb returns () and confirms a unit crate call runs once and yields Value::Void, not a leaked handle; run with --ignored"]
    fn unit_returning_crate_call_runs_once_and_yields_void() {
        let src = "fn redraw(n) {\n    crate::prov::tick()\n    crate::prov::tick()\n    crate::prov::tick()\n}\nfn ticks(n) {\n    return crate::prov::count()\n}";
        let stmts = parse_program(src).unwrap();
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let shim = crate::decomposer::crate_shim::emit_shim(&calls);
        let lib_src = format!(
            "{shim}\npub mod prov {{\n    use std::cell::Cell;\n    thread_local! {{ static TICKS: Cell<u64> = const {{ Cell::new(0) }}; }}\n    pub fn tick() {{ TICKS.with(|t| t.set(t.get() + 1)); }}\n    pub fn count() -> f64 {{ TICKS.with(|t| t.get()) as f64 }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-unitret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let srcfile = dir.join("lib.rs");
        std::fs::write(&srcfile, lib_src).unwrap();
        let out_lib = dir.join(if cfg!(target_os = "macos") {
            "libprov.dylib"
        } else if cfg!(target_os = "windows") {
            "prov.dll"
        } else {
            "libprov.so"
        });
        let build = crate::decomposer::crate_shim::shim_rustc()
            .args(["--crate-name", "prov", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&srcfile)
            .arg("-o")
            .arg(&out_lib)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = std::sync::Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut symbols: Vec<(String, *const u8)> = Vec::new();
        for cc in &calls {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = build_with_crate(src, &symbols, Some(lib.clone())).unwrap();
        match jit.call(&mut Interpreter::new(), 0, "redraw", &[Value::Number(0.0)]) {
            Some(Ok(Value::Void)) => {}
            other => panic!("a unit-returning side-effecting verb must yield Value::Void, got {other:?}"),
        }
        match jit.call(&mut Interpreter::new(), 0, "ticks", &[Value::Number(0.0)]) {
            Some(Ok(Value::Number(n))) => assert_eq!(n, 3.0, "redraw ran its three verbs exactly once"),
            other => panic!("count() should read back 3 ticks, got {other:?}"),
        }

        drop(jit);
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and crosses String both ways through the JIT (R2 string parity); run with --ignored"]
    fn crate_call_crosses_strings_both_ways() {
        let src = "fn greet() {\n    return crate::prov::hello()\n}\nfn shout(s) {\n    return crate::prov::upper(s)\n}";
        let stmts = parse_program(src).unwrap();
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let shim = crate::decomposer::crate_shim::emit_shim(&calls);
        let lib_src = format!(
            "{shim}\npub mod prov {{\n    pub fn hello() -> String {{ \"hi\".to_string() }}\n    pub fn upper(s: String) -> String {{ s.to_uppercase() }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-strboth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let srcfile = dir.join("lib.rs");
        std::fs::write(&srcfile, lib_src).unwrap();
        let out_lib = dir.join(if cfg!(target_os = "macos") {
            "libprov.dylib"
        } else if cfg!(target_os = "windows") {
            "prov.dll"
        } else {
            "libprov.so"
        });
        let build = crate::decomposer::crate_shim::shim_rustc()
            .args(["--crate-name", "prov", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&srcfile)
            .arg("-o")
            .arg(&out_lib)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = std::sync::Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut symbols: Vec<(String, *const u8)> = Vec::new();
        for cc in &calls {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = build_with_crate(src, &symbols, Some(lib.clone())).unwrap();
        match jit.call(&mut Interpreter::new(), 0, "greet", &[]) {
            Some(Ok(Value::Str(s))) => assert_eq!(s, "hi", "String return should cross to Value::Str"),
            other => panic!("String return should cross the shim to Value::Str(\"hi\"), got {other:?}"),
        }
        match jit.call(&mut Interpreter::new(), 0, "shout", &[Value::Str("abc".to_string())]) {
            Some(Ok(Value::Str(s))) => assert_eq!(s, "ABC", "String arg should cross in and upcase"),
            other => panic!("String arg should cross to the shim and upcase to ABC, got {other:?}"),
        }

        drop(jit);
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bool_returning_fn_dispatches_as_bool() {
        let jit = build("fn positive(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(jit.call_num("positive", &[5.0]), Some(1.0));
        assert_eq!(jit.call_num("positive", &[-3.0]), Some(0.0));
        assert!(matches!(jit.call(&mut Interpreter::new(), 0, "positive", &[Value::Number(5.0)]), Some(Ok(Value::Bool(true)))));
        assert!(matches!(jit.call(&mut Interpreter::new(), 0, "positive", &[Value::Number(-3.0)]), Some(Ok(Value::Bool(false)))));
        jit_matches_interp("fn positive(x) {\n    return x > 0\n}", "positive(5)");
    }

    #[test]
    fn mixed_return_kinds_are_served_on_dynamic_values() {
        let src = "fn m(x) {\n    if (x > 100) { return 1 }\n    return x > 0\n}";
        assert_eq!(served(src, "m(5)"), (Ok("true".to_string()), 1));
        assert_eq!(served(src, "m(500)"), (Ok("1".to_string()), 1));
    }

    #[test]
    fn division_by_zero_declines_so_interpreter_errors() {
        let src = "fn recip(x) {\n    return 1 / x\n}";
        let jit = Rc::new(build(src).unwrap());
        assert_eq!(jit.call_num("recip", &[4.0]), Some(0.25));
        assert_eq!(jit.call_num("recip", &[0.0]), None);

        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        let interp_errs = a.eval("recip(0)").is_err();
        let mut b = Interpreter::new();
        b.exec(src).unwrap();
        b.set_compiled_dispatch(jit);
        let jit_errs = b.eval("recip(0)").is_err();
        assert!(interp_errs && jit_errs, "interp={interp_errs} jit={jit_errs}");
    }

    #[repr(C)]
    struct AbiProbe {
        tag: u8,
        num: f64,
        ptr: *const u8,
        len: usize,
        handle: u64,
    }

    extern "C" fn probe_shim(out: *mut AbiProbe, args: *const AbiProbe, n: usize) {
        assert_eq!(n, 1);
        let a = unsafe { &*args };
        let r = a.num * 2.0;
        unsafe {
            (*out).tag = 4;
            (*out).num = r;
            (*out).ptr = std::ptr::null();
            (*out).len = 0;
            (*out).handle = 7;
        }
    }

    #[test]
    fn abi_struct_marshals_across_the_seam_via_stack_slots() {
        use cranelift_codegen::ir::{
            types, AbiParam, InstBuilder, StackSlotData, StackSlotKind, UserFuncName,
        };
        use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
        use cranelift_module::{Linkage, Module};

        const OFF_TAG: i32 = 0;
        const OFF_NUM: i32 = 8;
        const OFF_HANDLE: i32 = 32;
        const ABI_SIZE: u32 = 40;

        let ptr = probe_shim as *const u8;

        let mut flags = settings::builder();
        flags.set("use_colocated_libcalls", "false").unwrap();
        flags.set("is_pic", "false").unwrap();
        flags.set("opt_level", "speed").unwrap();
        let isa = cranelift_native::builder().unwrap().finish(settings::Flags::new(flags)).unwrap();
        let mut jb = JITBuilder::with_isa(isa, default_libcall_names());
        jb.symbol("acord__probe", ptr);
        let mut module = JITModule::new(jb);
        let pt = module.target_config().pointer_type();

        let mut isig = module.make_signature();
        isig.params.push(AbiParam::new(pt));
        isig.params.push(AbiParam::new(pt));
        isig.params.push(AbiParam::new(pt));
        let probe_id = module.declare_function("acord__probe", Linkage::Import, &isig).unwrap();

        let mut sig = module.make_signature();
        sig.params.push(AbiParam::new(types::F64));
        sig.returns.push(AbiParam::new(types::F64));
        let f_id = module.declare_function("f", Linkage::Export, &sig).unwrap();
        let mut ctx = module.make_context();
        ctx.func.signature = sig;
        ctx.func.name = UserFuncName::user(0, f_id.as_u32());
        let mut fbctx = FunctionBuilderContext::new();
        {
            let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
            let entry = fb.create_block();
            fb.append_block_params_for_function_params(entry);
            fb.switch_to_block(entry);
            fb.seal_block(entry);
            let x = fb.block_params(entry)[0];

            let argslot =
                fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, ABI_SIZE, 3));
            let outslot =
                fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, ABI_SIZE, 3));

            let tag1 = fb.ins().iconst(types::I8, 1);
            fb.ins().stack_store(pt, tag1, argslot, OFF_TAG);
            fb.ins().stack_store(pt, x, argslot, OFF_NUM);

            let out_addr = fb.ins().stack_addr(pt, outslot, 0);
            let arg_addr = fb.ins().stack_addr(pt, argslot, 0);
            let n = fb.ins().iconst(pt, 1);

            let probe_ref = module.declare_func_in_func(probe_id, fb.func);
            fb.ins().call(probe_ref, &[out_addr, arg_addr, n]);

            let num = fb.ins().stack_load(pt, types::F64, outslot, OFF_NUM);
            let handle = fb.ins().stack_load(pt, types::I64, outslot, OFF_HANDLE);
            let handle_f = fb.ins().fcvt_from_sint(types::F64, handle);
            let sum = fb.ins().fadd(num, handle_f);
            fb.ins().return_(&[sum]);
            fb.finalize(module.target_config());
        }
        module.define_function(f_id, &mut ctx).unwrap();
        module.clear_context(&mut ctx);
        module.finalize_definitions().unwrap();
        let f: extern "C" fn(f64) -> f64 =
            unsafe { std::mem::transmute(module.get_finalized_function(f_id)) };

        assert_eq!(f(21.0), 49.0);
    }

    #[test]
    fn string_concat_with_number_matches_interpreter() {
        jit_matches_interp("fn label(n) {\n    return \"row \" + n\n}", "label(5)");
    }

    #[test]
    fn number_then_string_matches_interpreter() {
        jit_matches_interp("fn tag(n) {\n    return n + \" items\"\n}", "tag(100)");
    }

    #[test]
    fn string_var_reassign_matches_interpreter() {
        jit_matches_interp(
            "fn greet(n) {\n    let s = \"hi \"\n    s = s + n\n    return s\n}",
            "greet(3)",
        );
    }

    #[test]
    fn bool_coercion_in_concat_matches_interpreter() {
        jit_matches_interp("fn d(x) {\n    return \"pos:\" + (x > 0)\n}", "d(5)");
        jit_matches_interp("fn d(x) {\n    return \"pos:\" + (x > 0)\n}", "d(-1)");
    }

    #[test]
    fn non_integer_number_formatting_matches_interpreter() {
        jit_matches_interp("fn f(x) {\n    return \"n=\" + (x / 2)\n}", "f(5)");
        jit_matches_interp("fn f(x) {\n    return \"n=\" + (x / 4)\n}", "f(3)");
    }

    #[test]
    fn string_equality_matches_interpreter() {
        jit_matches_interp("fn same(n) {\n    return (\"v\" + n) == \"v5\"\n}", "same(5)");
        jit_matches_interp("fn same(n) {\n    return (\"v\" + n) == \"v5\"\n}", "same(6)");
    }

    #[test]
    fn string_fn_returns_str_value() {
        let jit = build("fn label(n) {\n    return \"row \" + n\n}").unwrap();
        assert!(
            matches!(jit.call(&mut Interpreter::new(), 0, "label", &[Value::Number(5.0)]), Some(Ok(Value::Str(ref s))) if s == "row 5")
        );
    }

    #[test]
    fn string_param_dispatches_via_monomorphization() {
        let jit = build("fn f(n) {\n    return \"x\" + n\n}").unwrap();
        assert!(
            matches!(jit.call(&mut Interpreter::new(), 0, "f", &[Value::Str("hi".to_string())]), Some(Ok(Value::Str(ref s))) if s == "xhi")
        );
        assert!(
            matches!(jit.call(&mut Interpreter::new(), 0, "f", &[Value::Number(5.0)]), Some(Ok(Value::Str(ref s))) if s == "x5")
        );
    }

    #[test]
    fn string_param_matches_interpreter() {
        let src = "fn greet(name) {\n    return \"hi \" + name\n}";
        jit_matches_interp(src, "greet(\"bob\")");
        jit_matches_interp(src, "greet(42)");
    }

    #[test]
    fn string_param_concat_both_sides_matches_interpreter() {
        let src = "fn wrap(s) {\n    return \"[\" + s + \"]\"\n}";
        jit_matches_interp(src, "wrap(\"x\")");
    }

    #[test]
    fn string_equality_on_param_matches_interpreter() {
        let src = "fn is_hi(s) {\n    return s == \"hi\"\n}";
        jit_matches_interp(src, "is_hi(\"hi\")");
        jit_matches_interp(src, "is_hi(\"bye\")");
    }

    #[test]
    fn a_string_given_to_a_numeric_function_is_served_on_dynamic_values() {
        let src = "fn f(n) {\n    return n * 2\n}";
        assert_eq!(build(src).unwrap().call_num("f", &[4.0]), Some(8.0));
        assert_eq!(served(src, "f(\"x\")"), (interpreted(src, "f(\"x\")"), 1));
    }

    #[test]
    fn array_reductions_match_interpreter() {
        jit_matches_interp("fn f() {\n    let a = [1, 2, 3]\n    return sum(a)\n}", "f()");
        jit_matches_interp("fn f() {\n    let a = [2, 4, 6]\n    return avg(a)\n}", "f()");
        jit_matches_interp("fn f() {\n    return len([1, 2, 3])\n}", "f()");
        jit_matches_interp("fn g() {\n    let a = [3, 1, 2]\n    return min(a) + max(a)\n}", "g()");
    }

    #[test]
    fn array_index_matches_interpreter() {
        jit_matches_interp("fn f() {\n    let a = [10, 20, 30]\n    return a[1]\n}", "f()");
        jit_matches_interp("fn f() {\n    let a = [10, 20, 30]\n    return a[0 - 1]\n}", "f()");
    }

    #[test]
    fn array_for_iteration_matches_interpreter() {
        jit_matches_interp(
            "fn f() {\n    let s = 0\n    for x in [1, 2, 3, 4] {\n        s = s + x\n    }\n    return s\n}",
            "f()",
        );
    }

    #[test]
    fn array_built_from_params_matches_interpreter() {
        jit_matches_interp("fn f(x) {\n    let a = [x, x * 2, x * 3]\n    return sum(a)\n}", "f(5)");
    }

    #[test]
    fn array_return_produces_array_value() {
        let jit = build("fn make() {\n    return [1, 2, 3]\n}").unwrap();
        match jit.call(&mut Interpreter::new(), 0, "make", &[]) {
            Some(Ok(Value::Array(a))) => {
                assert_eq!(a.len(), 3);
                assert!(matches!(a[1], Value::Number(n) if n == 2.0));
            }
            other => panic!("expected array, got {other:?}"),
        }
        jit_matches_interp("fn make() {\n    return [1, 2, 3]\n}", "make()");
    }

    fn interpreted(src: &str, call: &str) -> Result<String, String> {
        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        a.eval(call).map(|v| v.display()).map_err(|e| e.to_string())
    }

    fn compiled(src: &str, name: &str, args: &[Value]) -> Option<Result<String, String>> {
        compiled_with(src, name, args, Limits::default())
    }

    const NONZERO_AND_DIVIDES: &str = "fn f(x) {\n    if (x != 0 && 10 / x > 1) { return 1 }\n    return 0\n}";
    const ONE_OR_DIVIDES: &str = "fn f(x) {\n    if (x == 1 || 10 / x > 1) { return 1 }\n    return 0\n}";
    const DECIDED_AS_A_VALUE: &str = "fn f(x) {\n    let ok = x != 0 && 10 / x > 1\n    if (ok) { return 1 }\n    return 0\n}";

    #[test]
    fn the_right_side_of_and_or_or_runs_only_when_the_left_side_does_not_decide() {
        let at = |x: f64| [Value::Number(x)];
        let answer = |s: &str| Some(Ok(s.to_string()));
        assert_eq!(compiled(NONZERO_AND_DIVIDES, "f", &at(0.0)), answer("0"));
        assert_eq!(compiled(NONZERO_AND_DIVIDES, "f", &at(5.0)), answer("1"));
        assert_eq!(compiled(NONZERO_AND_DIVIDES, "f", &at(20.0)), answer("0"));
        assert_eq!(compiled(ONE_OR_DIVIDES, "f", &at(1.0)), answer("1"));
        assert_eq!(compiled(ONE_OR_DIVIDES, "f", &at(0.0)), Some(interpreted(ONE_OR_DIVIDES, "f(0)")));
        assert_eq!(compiled(DECIDED_AS_A_VALUE, "f", &at(0.0)), answer("0"));
        assert_eq!(compiled(DECIDED_AS_A_VALUE, "f", &at(5.0)), answer("1"));
    }

    const STEP_RIGHT_OF_AND: &str = "fn f(x, m) {\n    if (x < m && x + 1 > 5) { return 1 }\n    return 0\n}";
    const STEP_RIGHT_OF_OR: &str = "fn f(x, m) {\n    if (x < m || x + 1 > 5) { return 1 }\n    return 0\n}";

    #[test]
    fn a_condition_joined_by_and_is_two_branches_and_a_value_joined_by_and_is_a_number() {
        assert_eq!(integer_clif(NONZERO_AND_DIVIDES, "f").matches(" select").count(), 0);
        assert_eq!(integer_clif(DECIDED_AS_A_VALUE, "f").matches(" select").count(), 3);
    }

    #[test]
    fn the_right_side_of_and_knows_the_left_side_held_and_the_right_side_of_or_knows_it_failed() {
        assert_eq!(integer_clif(STEP_RIGHT_OF_AND, "f").matches("sadd_overflow").count(), 0);
        assert_eq!(integer_clif(STEP_RIGHT_OF_OR, "f").matches("sadd_overflow").count(), 1);
        let args = [Value::Number(4.0), Value::Number(9.0)];
        assert_eq!(compiled_with(STEP_RIGHT_OF_AND, "f", &args, Limits::default()), Some(Ok("0".to_string())));
        assert_eq!(compiled_with(STEP_RIGHT_OF_OR, "f", &args, Limits::default()), Some(Ok("1".to_string())));
    }

    fn served(src: &str, call: &str) -> (Result<String, String>, u32) {
        let mut interp = Interpreter::new();
        interp.exec(src).unwrap();
        let count = counting::count_dispatch(&mut interp, Rc::new(build(src).unwrap()));
        let out = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
        (out, count.get())
    }

    fn served_in_floats(src: &str, call: &str) -> (Result<String, String>, u32, u32) {
        let mut interp = Interpreter::new();
        interp.set_enabled("i64", false).expect("i64 is an enable");
        interp.exec(src).unwrap();
        let count = counting::count_dispatch(&mut interp, Rc::new(build(src).unwrap()));
        let before = dynamic_runs();
        let out = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
        assert_eq!(out, interpreted(src, call), "{call} answers as the interpreter does");
        (out, count.get(), dynamic_runs() - before)
    }

    const PICK: &str = "fn pick(i) {\n    let a = [10, 20, 30]\n    return a[i]\n}";

    #[test]
    fn an_index_past_the_end_raises_the_interpreters_error() {
        let want = Err("index 5 out of bounds (len 3)".to_string());
        assert_eq!(interpreted(PICK, "pick(5)"), want);
        assert_eq!(compiled(PICK, "pick", &[Value::Number(5.0)]), Some(want));
    }

    #[test]
    fn a_negative_index_counts_from_the_end_as_the_interpreter_does() {
        assert_eq!(interpreted(PICK, "pick(-1)"), Ok("30".to_string()));
        assert_eq!(compiled(PICK, "pick", &[Value::Number(-1.0)]), Some(Ok("30".to_string())));
    }

    #[test]
    fn a_negative_index_past_the_start_raises_the_interpreters_error() {
        let want = Err("index -4 out of bounds (len 3)".to_string());
        assert_eq!(interpreted(PICK, "pick(-4)"), want);
        assert_eq!(compiled(PICK, "pick", &[Value::Number(-4.0)]), Some(want));
    }

    const LETTER: &str = "fn letter(s, i) {\n    return s[i]\n}";

    #[test]
    fn a_string_index_past_the_end_raises_the_interpreters_error() {
        let want = Err("index 3 out of bounds (len 3)".to_string());
        assert_eq!(interpreted(LETTER, "letter(\"abc\", 3)"), want);
        assert_eq!(compiled(LETTER, "letter", &[Value::Str("abc".into()), Value::Number(3.0)]), Some(want));
    }

    #[test]
    fn a_negative_string_index_counts_from_the_end() {
        assert_eq!(interpreted(LETTER, "letter(\"abc\", -1)"), Ok("c".to_string()));
        assert_eq!(
            compiled(LETTER, "letter", &[Value::Str("abc".into()), Value::Number(-1.0)]),
            Some(Ok("c".to_string())),
        );
    }

    const INVERSE: &str = "fn inv(x) {\n    return 1 / x\n}";

    #[test]
    fn division_by_zero_raises_the_interpreters_error() {
        let want = Err("division by zero".to_string());
        assert_eq!(interpreted(INVERSE, "inv(0)"), want);
        assert_eq!(compiled(INVERSE, "inv", &[Value::Number(0.0)]), Some(want));
    }

    #[test]
    fn division_by_a_nonzero_value_computes() {
        assert_eq!(compiled(INVERSE, "inv", &[Value::Number(4.0)]), Some(Ok("0.25".to_string())));
    }

    #[test]
    fn a_remainder_by_zero_is_a_number_not_an_error() {
        let src = "fn rem(x) {\n    return 7 % x\n}";
        assert_eq!(interpreted(src, "rem(0)"), Ok("NaN".to_string()));
        assert_eq!(compiled(src, "rem", &[Value::Number(0.0)]), Some(Ok("NaN".to_string())));
    }

    #[test]
    fn a_nan_result_is_handed_back_not_declined() {
        let src = "fn root(x) {\n    return sqrt(x)\n}";
        assert_eq!(compiled(src, "root", &[Value::Number(-1.0)]), Some(interpreted(src, "root(-1)")));
    }

    const DEEP: &str = "fn deep(n) {\n    if (n == 0) {\n        return 0\n    }\n    return deep(n - 1) + 1\n}";

    #[test]
    fn compiled_recursion_has_no_depth_cap() {
        assert_eq!(compiled(DEEP, "deep", &[Value::Number(5000.0)]), Some(Ok("5000".to_string())));
    }

    const TIGHT: Limits = Limits { call_depth: Some(50), iterations: Some(10) };

    fn interpreted_with(src: &str, call: &str, limits: Limits) -> Result<String, String> {
        let mut a = Interpreter::new();
        a.set_limits(limits);
        a.exec(src).unwrap();
        a.eval(call).map(|v| v.display()).map_err(|e| e.to_string())
    }

    fn compiled_with(src: &str, name: &str, args: &[Value], limits: Limits) -> Option<Result<String, String>> {
        let jit = Decomposer::build(parse_program(src).unwrap(), limits).unwrap();
        let mut interp = Interpreter::new();
        interp.set_limits(limits);
        interp.exec(src).unwrap();
        jit.call(&mut interp, 0, name, args).map(|ran| ran.map(|v| v.display()))
    }

    #[test]
    fn a_configured_depth_limit_stops_compiled_recursion_with_the_interpreters_message() {
        let want = Err("maximum call depth exceeded".to_string());
        assert_eq!(interpreted_with(DEEP, "deep(100)", TIGHT), want);
        assert_eq!(compiled_with(DEEP, "deep", &[Value::Number(100.0)], TIGHT), Some(want));
    }

    const NEAR_THE_LIMIT: &str = "fn twice(x) {\n    return x * 2\n}\nfn total(v, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + twice(v[i])\n        i = i + 1\n    }\n    return s\n}\nfn deep(k, n) {\n    if (k == 0) {\n        return total([1, 2, 3], n)\n    }\n    return deep(k - 1, n)\n}";
    const DEPTH_ONLY: Limits = Limits { call_depth: Some(50), iterations: None };

    fn depth_branches(clif: &str, limit: u32) -> usize {
        let tests: Vec<&str> = clif
            .lines()
            .filter(|line| line.contains(" = icmp sle ") && line.trim_end().ends_with(&format!(" = {limit}")))
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        clif.lines()
            .filter_map(|line| line.trim_start().strip_prefix("brif"))
            .filter_map(|rest| rest.split_whitespace().find(|word| word.starts_with('v')))
            .filter(|cond| tests.contains(&cond.trim_end_matches(',')))
            .count()
    }

    #[test]
    fn a_counted_loop_calling_a_function_checks_the_callees_depth_once_before_it() {
        let within = Ok("12".to_string());
        assert_eq!(interpreted_with(NEAR_THE_LIMIT, "deep(47, 3)", DEPTH_ONLY), within);
        assert_eq!(compiled_with(NEAR_THE_LIMIT, "deep", &[Value::Number(47.0), Value::Number(3.0)], DEPTH_ONLY), Some(within));
        let past = Err("maximum call depth exceeded".to_string());
        assert_eq!(interpreted_with(NEAR_THE_LIMIT, "deep(48, 3)", DEPTH_ONLY), past);
        assert_eq!(compiled_with(NEAR_THE_LIMIT, "deep", &[Value::Number(48.0), Value::Number(3.0)], DEPTH_ONLY), Some(past));
        assert_eq!(depth_branches(&integer_clif_under(NEAR_THE_LIMIT, "total<NumArray,Num>", DEPTH_ONLY), 50), 2);
    }

    #[test]
    fn recursion_within_a_configured_depth_limit_computes() {
        assert_eq!(compiled_with(DEEP, "deep", &[Value::Number(20.0)], TIGHT), Some(Ok("20".to_string())));
    }

    const CLIMB: &str = "fn climb(n, x) {\n    if (n == 0) { return x % 1000 }\n    return climb(n - 1, x * 3)\n}";

    #[test]
    fn recursion_that_outgrows_i64_partway_down_computes_within_the_depth_limit() {
        let within = Ok((3u128.pow(45) % 1000).to_string());
        assert_eq!(interpreted_with(CLIMB, "climb(45, 1)", TIGHT), within);
        assert_eq!(compiled_with(CLIMB, "climb", &[Value::Number(45.0), Value::Number(1.0)], TIGHT), Some(within));
    }

    #[test]
    fn recursion_that_outgrows_i64_partway_down_stops_at_the_depth_limit() {
        let past = Err("maximum call depth exceeded".to_string());
        assert_eq!(interpreted_with(CLIMB, "climb(60, 1)", TIGHT), past);
        assert_eq!(compiled_with(CLIMB, "climb", &[Value::Number(60.0), Value::Number(1.0)], TIGHT), Some(past));
    }

    #[test]
    fn recursion_run_as_a_loop_computes_at_the_last_level_the_depth_limit_allows() {
        let within = Ok("49".to_string());
        assert_eq!(interpreted_with(DEEP, "deep(49)", TIGHT), within);
        assert_eq!(compiled_with(DEEP, "deep", &[Value::Number(49.0)], TIGHT), Some(within));
    }

    #[test]
    fn recursion_run_as_a_loop_stops_one_level_past_the_depth_limit() {
        let past = Err("maximum call depth exceeded".to_string());
        assert_eq!(interpreted_with(DEEP, "deep(50)", TIGHT), past);
        assert_eq!(compiled_with(DEEP, "deep", &[Value::Number(50.0)], TIGHT), Some(past));
    }

    const TWICE: &str = "fn deep(n) {\n    if (n == 0) {\n        return 0\n    }\n    return deep(n - 1) + 1\n}\nfn twice(n) {\n    return deep(n) + deep(n)\n}";

    #[test]
    fn recursion_run_as_a_loop_gives_back_every_level_it_counted() {
        let within = Ok("96".to_string());
        assert_eq!(interpreted_with(TWICE, "twice(48)", TIGHT), within);
        assert_eq!(compiled_with(TWICE, "twice", &[Value::Number(48.0)], TIGHT), Some(within));
    }

    #[test]
    fn recursion_run_as_a_loop_under_a_caller_stops_one_level_past_the_depth_limit() {
        let past = Err("maximum call depth exceeded".to_string());
        assert_eq!(interpreted_with(TWICE, "twice(49)", TIGHT), past);
        assert_eq!(compiled_with(TWICE, "twice", &[Value::Number(49.0)], TIGHT), Some(past));
    }

    const FACTORIAL: &str = "fn fact(n) {\n    if (n <= 1) {\n        return 1\n    }\n    return n * fact(n - 1)\n}";

    fn factorial(n: u64) -> String {
        const BASE: u64 = 1_000_000_000;
        let mut limbs: Vec<u64> = vec![1];
        for k in 2..=n {
            let mut carry = 0;
            for limb in limbs.iter_mut() {
                let product = *limb * k + carry;
                *limb = product % BASE;
                carry = product / BASE;
            }
            while carry > 0 {
                limbs.push(carry % BASE);
                carry /= BASE;
            }
        }
        let mut text = limbs.last().expect("a factorial has a leading limb").to_string();
        for limb in limbs.iter().rev().skip(1) {
            text.push_str(&format!("{limb:09}"));
        }
        text
    }

    #[test]
    fn a_product_run_as_a_loop_within_one_slot_is_exact() {
        let want = Ok(factorial(20));
        assert_eq!(interpreted(FACTORIAL, "fact(20)"), want);
        assert_eq!(compiled(FACTORIAL, "fact", &[Value::Number(20.0)]), Some(want));
    }

    #[test]
    fn a_product_run_as_a_loop_past_one_slot_is_exact() {
        let want = Ok(factorial(25));
        assert_eq!(interpreted(FACTORIAL, "fact(25)"), want);
        assert_eq!(compiled(FACTORIAL, "fact", &[Value::Number(25.0)]), Some(want));
    }

    #[test]
    fn a_product_run_as_a_loop_past_two_slots_is_exact() {
        let want = Ok(factorial(40));
        assert_eq!(interpreted(FACTORIAL, "fact(40)"), want);
        assert_eq!(compiled(FACTORIAL, "fact", &[Value::Number(40.0)]), Some(want));
    }

    const STEPS: &str = "fn big(n, step) {\n    if (n <= 0) {\n        return 0\n    }\n    return step + big(n - 1, step)\n}";
    const QUINTILLION: Value = Value::Number(1e18);

    #[test]
    fn a_sum_run_as_a_loop_that_outgrows_one_slot_computes_within_the_depth_limit() {
        let within = Ok("45000000000000000000".to_string());
        assert_eq!(interpreted_with(STEPS, "big(45, 1000000000000000000)", TIGHT), within);
        assert_eq!(compiled_with(STEPS, "big", &[Value::Number(45.0), QUINTILLION], TIGHT), Some(within));
    }

    #[test]
    fn a_sum_run_as_a_loop_that_outgrows_one_slot_stops_at_the_depth_limit() {
        let past = Err("maximum call depth exceeded".to_string());
        assert_eq!(interpreted_with(STEPS, "big(55, 1000000000000000000)", TIGHT), past);
        assert_eq!(compiled_with(STEPS, "big", &[Value::Number(55.0), QUINTILLION], TIGHT), Some(past));
    }

    const ADDED_SECOND: &str =
        "fn step(x) {\n    let y = 0\n    if (x % 2 == 0) {\n        y = x * 5\n    } else {\n        y = x + 1\n    }\n    return y\n}";
    const ADDED_FIRST: &str =
        "fn step(x) {\n    let y = 0\n    if (x % 2 == 0) {\n        y = x + 1\n    } else {\n        y = x * 5\n    }\n    return y\n}";

    #[test]
    fn a_choice_whose_second_arm_adds_one_takes_the_first_arm_on_an_even_number() {
        assert_eq!(interpreted(ADDED_SECOND, "step(6)"), Ok("30".to_string()));
        assert_eq!(compiled(ADDED_SECOND, "step", &[Value::Number(6.0)]), Some(Ok("30".to_string())));
    }

    #[test]
    fn a_choice_whose_second_arm_adds_one_takes_the_added_one_on_an_odd_number() {
        assert_eq!(interpreted(ADDED_SECOND, "step(7)"), Ok("8".to_string()));
        assert_eq!(compiled(ADDED_SECOND, "step", &[Value::Number(7.0)]), Some(Ok("8".to_string())));
    }

    #[test]
    fn a_choice_whose_first_arm_adds_one_takes_the_added_one_on_an_even_number() {
        assert_eq!(interpreted(ADDED_FIRST, "step(6)"), Ok("7".to_string()));
        assert_eq!(compiled(ADDED_FIRST, "step", &[Value::Number(6.0)]), Some(Ok("7".to_string())));
    }

    #[test]
    fn a_choice_whose_first_arm_adds_one_takes_the_second_arm_on_an_odd_number() {
        assert_eq!(interpreted(ADDED_FIRST, "step(7)"), Ok("35".to_string()));
        assert_eq!(compiled(ADDED_FIRST, "step", &[Value::Number(7.0)]), Some(Ok("35".to_string())));
    }

    fn compiled_and_interpreted(src: &str, name: &str, n: f64) -> (Option<Result<String, String>>, Result<String, String>) {
        (compiled(src, name, &[Value::Number(n)]), interpreted(src, &format!("{name}({n})")))
    }

    const FALLING: &str = "fn tail(n) {\n    let x = 5\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s * 10 + x % 10\n        x = x - 7\n        i = i + 1\n    }\n    return s\n}";
    const RISING: &str = "fn tail(n) {\n    let x = 5\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s * 10 + x % 10\n        x = x + 7\n        i = i + 1\n    }\n    return s\n}";

    #[test]
    fn a_remainder_in_a_loop_where_the_number_turns_negative_keeps_its_sign() {
        let want = Ok("4704".to_string());
        assert_eq!(compiled_and_interpreted(FALLING, "tail", 4.0), (Some(want.clone()), want));
    }

    #[test]
    fn a_remainder_in_a_loop_where_the_number_stays_positive_is_its_last_digit() {
        let want = Ok("5296".to_string());
        assert_eq!(compiled_and_interpreted(RISING, "tail", 4.0), (Some(want.clone()), want));
    }

    const AFTER_A_SKIPPABLE_BRANCH: &str =
        "fn rem(x) {\n    let y = 0\n    if (x < 0) {\n        y = 1\n        y = y * 2\n    }\n    return x % 10 + y\n}";

    #[test]
    fn a_remainder_after_a_branch_that_ran_keeps_the_sign_of_a_negative_number() {
        let want = Ok("-1".to_string());
        assert_eq!(compiled_and_interpreted(AFTER_A_SKIPPABLE_BRANCH, "rem", -23.0), (Some(want.clone()), want));
    }

    #[test]
    fn a_remainder_after_a_branch_that_was_skipped_is_the_last_digit() {
        let want = Ok("3".to_string());
        assert_eq!(compiled_and_interpreted(AFTER_A_SKIPPABLE_BRANCH, "rem", 23.0), (Some(want.clone()), want));
    }

    const CHOSEN: &str = "fn pick(x) {\n    let y = 5\n    if (x < 0) {\n        y = x\n    }\n    return y % 10\n}";

    #[test]
    fn a_remainder_of_a_value_chosen_from_a_negative_number_keeps_its_sign() {
        let want = Ok("-3".to_string());
        assert_eq!(compiled_and_interpreted(CHOSEN, "pick", -23.0), (Some(want.clone()), want));
    }

    #[test]
    fn a_remainder_of_a_value_kept_at_five_is_five() {
        let want = Ok("5".to_string());
        assert_eq!(compiled_and_interpreted(CHOSEN, "pick", 23.0), (Some(want.clone()), want));
    }

    const BOTH_ARMS: &str =
        "fn rem(x) {\n    if (x > 0) {\n        return x % 10\n    } else {\n        return x % 10 - 1\n    }\n}";

    #[test]
    fn a_remainder_in_the_arm_where_the_test_failed_keeps_the_sign_of_a_negative_number() {
        let want = Ok("-4".to_string());
        assert_eq!(compiled_and_interpreted(BOTH_ARMS, "rem", -23.0), (Some(want.clone()), want));
    }

    #[test]
    fn a_remainder_in_the_arm_where_the_test_held_is_the_last_digit() {
        let want = Ok("3".to_string());
        assert_eq!(compiled_and_interpreted(BOTH_ARMS, "rem", 23.0), (Some(want.clone()), want));
    }

    const ABOVE_MINUS_A_HUNDRED: &str =
        "fn tenth(x) {\n    if (x > -100) {\n        return floor(x / 10)\n    }\n    return 0\n}";

    #[test]
    fn a_floor_division_of_a_number_that_may_be_negative_rounds_down() {
        let want = Ok("-3".to_string());
        assert_eq!(compiled_and_interpreted(ABOVE_MINUS_A_HUNDRED, "tenth", -25.0), (Some(want.clone()), want));
    }

    #[test]
    fn a_floor_division_of_a_positive_number_drops_the_remainder() {
        let want = Ok("2".to_string());
        assert_eq!(compiled_and_interpreted(ABOVE_MINUS_A_HUNDRED, "tenth", 25.0), (Some(want.clone()), want));
    }

    fn integer_clif(src: &str, function: &str) -> String {
        integer_clif_under(src, function, Limits::default())
    }

    fn integer_clif_under(src: &str, function: &str, limits: Limits) -> String {
        let text = Decomposer::disassemble(parse_program(src).unwrap(), limits).unwrap();
        let heading = format!("== {function} as i64 clif ==");
        let start = text.find(&heading).expect("the integer lowering's CLIF is shown");
        let section = &text[start + heading.len()..];
        section[..section.find("\n== ").unwrap_or(section.len())].to_string()
    }

    fn released_by(src: &str, function: &str) -> Vec<String> {
        integer_clif(src, function)
            .lines()
            .filter(|line| line.trim_start().starts_with("fn"))
            .filter_map(|line| line.split("  ; ").nth(1))
            .filter(|name| name.starts_with("acord_arr_release"))
            .map(str::to_string)
            .collect()
    }

    const NUMBERS_PASSED: &str = "fn fib(n) {\n    if (n < 2) { return n }\n    return fib(n - 1) + fib(n - 2)\n}";
    const ARRAY_PASSED: &str = "fn total(xs) {\n    return sum(xs)\n}\nfn f(n) {\n    return total([n, n + 1])\n}";

    #[test]
    fn a_function_releases_arrays_at_its_exits_only_when_it_builds_one() {
        assert_eq!(released_by(NUMBERS_PASSED, "fib"), Vec::<String>::new());
        assert_eq!(released_by(ARRAY_PASSED, "f"), ["acord_arr_release"]);
        let two = [Value::Number(2.0)];
        assert_eq!(compiled_with(ARRAY_PASSED, "f", &two, Limits::default()), Some(Ok("5".to_string())));
    }

    fn high_multiplies(src: &str, function: &str) -> (usize, usize) {
        let section = integer_clif(src, function);
        (section.matches("umulhi").count(), section.matches("smulhi").count())
    }

    const UP_WHEN_LESS: &str = "fn up(n, m) {\n    let x = n + (n - 1)\n    if (x < m) {\n        return x + 1\n    }\n    return x + 1\n}";
    const UP_WHEN_AT_MOST: &str = "fn up(n, m) {\n    let x = n + (n - 1)\n    if (x <= m) {\n        return x + 1\n    }\n    return x + 1\n}";

    #[test]
    fn a_step_up_from_a_number_below_another_is_not_checked() {
        assert_eq!(integer_clif(UP_WHEN_LESS, "up").matches("sadd_overflow").count(), 2);
        assert_eq!(integer_clif(UP_WHEN_AT_MOST, "up").matches("sadd_overflow").count(), 3);
        let below = [Value::Number(5.0), Value::Number(100.0)];
        assert_eq!(compiled_with(UP_WHEN_LESS, "up", &below, Limits::default()), Some(Ok("10".to_string())));
        let at_the_top = [Value::Number(4611686018427387904.0), Value::Number(0.0)];
        let past = Some(Ok("9223372036854775808".to_string()));
        assert_eq!(compiled_with(UP_WHEN_LESS, "up", &at_the_top, Limits::default()), past);
    }

    const DOWN_WHEN_MORE: &str = "fn down(n, m) {\n    let x = n + n\n    if (x > m) {\n        return x - 1\n    }\n    return x - 1\n}";
    const DOWN_WHEN_AT_LEAST: &str = "fn down(n, m) {\n    let x = n + n\n    if (x >= m) {\n        return x - 1\n    }\n    return x - 1\n}";

    #[test]
    fn a_step_down_from_a_number_above_another_is_not_checked() {
        assert_eq!(integer_clif(DOWN_WHEN_MORE, "down").matches("ssub_overflow").count(), 1);
        assert_eq!(integer_clif(DOWN_WHEN_AT_LEAST, "down").matches("ssub_overflow").count(), 2);
        let above = [Value::Number(5.0), Value::Number(1.0)];
        assert_eq!(compiled_with(DOWN_WHEN_MORE, "down", &above, Limits::default()), Some(Ok("9".to_string())));
        let at_the_bottom = [Value::Number(-4611686018427387904.0), Value::Number(0.0)];
        let past = Some(Ok("-9223372036854775809".to_string()));
        assert_eq!(compiled_with(DOWN_WHEN_MORE, "down", &at_the_bottom, Limits::default()), past);
    }

    const ONE_PAST_THE_COUNTER: &str = "fn last(n) {\n    let s = 0\n    for k in range(0, n) {\n        s = k + 1\n    }\n    return s\n}";
    const TWO_PAST_THE_COUNTER: &str = "fn last(n) {\n    let s = 0\n    for k in range(0, n) {\n        s = k + 2\n    }\n    return s\n}";

    #[test]
    fn one_past_a_counter_below_the_end_of_its_range_is_not_checked_and_two_past_is() {
        assert_eq!(integer_clif(ONE_PAST_THE_COUNTER, "last").matches("sadd_overflow").count(), 0);
        assert_eq!(integer_clif(TWO_PAST_THE_COUNTER, "last").matches("sadd_overflow").count(), 1);
        let five = [Value::Number(5.0)];
        assert_eq!(compiled_with(ONE_PAST_THE_COUNTER, "last", &five, Limits::default()), Some(Ok("5".to_string())));
        assert_eq!(compiled_with(TWO_PAST_THE_COUNTER, "last", &five, Limits::default()), Some(Ok("6".to_string())));
    }

    const PRODUCT_UNDER_TEN: &str = "fn last(n) {\n    let i = 0\n    let x = 0\n    while (i < 10) {\n        x = i * (i + 1)\n        i = i + 1\n    }\n    return x + n\n}";
    const PRODUCT_STRIDING_PAST: &str = "fn last(n) {\n    let i = 0\n    let x = 0\n    while (i < n) {\n        x = i * (i + 1)\n        i = i + 3037000500\n    }\n    return x\n}";

    #[test]
    fn a_bound_a_loop_keeps_drops_a_check_and_one_its_step_breaks_does_not() {
        assert_eq!(integer_clif(PRODUCT_UNDER_TEN, "last").matches("smulhi").count(), 0);
        assert_eq!(integer_clif(PRODUCT_STRIDING_PAST, "last").matches("smulhi").count(), 1);
        let none = [Value::Number(0.0)];
        assert_eq!(compiled_with(PRODUCT_UNDER_TEN, "last", &none, Limits::default()), Some(Ok("90".to_string())));
        let far = [Value::Number(4000000000.0)];
        let past = Some(Ok("9223372040037250500".to_string()));
        assert_eq!(compiled_with(PRODUCT_STRIDING_PAST, "last", &far, Limits::default()), past);
    }

    const SUM_TWICE: &str = "fn f(i, j) {\n    return (i + j) * (i + j + 1)\n}";
    const DIFFERENCE_REVERSED: &str = "fn f(i, j) {\n    return (i - j) * (j - i)\n}";

    #[test]
    fn a_checked_sum_needed_twice_is_computed_once() {
        assert_eq!(integer_clif(SUM_TWICE, "f").matches("sadd_overflow").count(), 2);
        let args = [Value::Number(5.0), Value::Number(2.0)];
        assert_eq!(compiled_with(SUM_TWICE, "f", &args, Limits::default()), Some(Ok("56".to_string())));
    }

    #[test]
    fn a_difference_and_its_reverse_are_each_computed() {
        assert_eq!(integer_clif(DIFFERENCE_REVERSED, "f").matches("ssub_overflow").count(), 2);
        let args = [Value::Number(5.0), Value::Number(2.0)];
        assert_eq!(compiled_with(DIFFERENCE_REVERSED, "f", &args, Limits::default()), Some(Ok("-9".to_string())));
    }

    const DIGITS_WHILE_POSITIVE: &str = "fn digits(n) {\n    let x = n\n    let r = 0\n    while (x > 0) {\n        r = r * 10 + x % 10\n        x = floor(x / 10)\n    }\n    return r\n}";
    const DIGITS_WHILE_NONZERO: &str = "fn digits(n) {\n    let x = n\n    let r = 0\n    while (x != 0) {\n        r = r * 10 + x % 10\n        x = floor(x / 10)\n    }\n    return r\n}";

    #[test]
    fn a_digit_loop_over_a_positive_number_divides_without_a_sign() {
        assert_eq!(high_multiplies(DIGITS_WHILE_POSITIVE, "digits"), (1, 0));
    }

    #[test]
    fn a_digit_loop_over_a_number_of_either_sign_divides_with_one() {
        assert_eq!(high_multiplies(DIGITS_WHILE_NONZERO, "digits"), (0, 1));
    }

    const SPIN: &str = "fn spin(n) {\n    let i = 0\n    while (i < n) {\n        i = i + 1\n    }\n    i\n}";

    #[test]
    fn a_configured_iteration_limit_stops_a_compiled_loop_with_the_interpreters_message() {
        let want = Err("loop exceeded 10 iterations".to_string());
        assert_eq!(interpreted_with(SPIN, "spin(11)", TIGHT), want);
        assert_eq!(compiled_with(SPIN, "spin", &[Value::Number(11.0)], TIGHT), Some(want));
    }

    #[test]
    fn a_loop_within_a_configured_iteration_limit_computes() {
        assert_eq!(interpreted_with(SPIN, "spin(10)", TIGHT), Ok("10".to_string()));
        assert_eq!(compiled_with(SPIN, "spin", &[Value::Number(10.0)], TIGHT), Some(Ok("10".to_string())));
    }

    const PASSES: Limits = Limits { call_depth: None, iterations: Some(10) };

    fn limited(src: &str, name: &str, n: i64) -> Result<String, String> {
        let through = compiled_with(src, name, &[Value::Number(n as f64)], PASSES).expect("the function compiles");
        assert_eq!(through, interpreted_with(src, &format!("{name}({n})"), PASSES), "{name}({n}) answers as the interpreter does");
        through
    }

    fn pass_counters_and_prechecks(src: &str, function: &str) -> (usize, usize) {
        let clif = integer_clif_under(src, function, PASSES);
        let counters = clif.lines().filter(|line| line.contains(" = iadd.i64 ") && line.ends_with(" = -1")).count();
        (counters, clif.matches(" sle ").count())
    }

    const STEPPING: &str = "fn rising(n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + i\n        i = i + 1\n    }\n    s\n}";
    const HALTING: &str = "fn halting(n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + 1\n        if (s % 2 == 0) { i = i + 1 }\n    }\n    s\n}";
    const RETURNING: &str = "fn returning(n) {\n    let i = 0\n    let back = 0\n    while (i < n) {\n        i = i + 1\n        if (i == 3 && back < 3) {\n            i = 0\n            back = back + 1\n        }\n    }\n    back\n}";
    const STALLED: &str = "fn stalled(n) {\n    let s = 0\n    let i = 0\n    while (i < 1) {\n        s = s + 1\n        if (s == n) { return s }\n        i = i + 0\n    }\n    s\n}";
    const TEN: &str = "fn ten(n) {\n    let s = 0\n    let i = 0\n    while (i < 10) {\n        s = s + n\n        i = i + 1\n    }\n    s\n}";
    const ELEVEN: &str = "fn eleven(n) {\n    let s = 0\n    let i = 0\n    while (i < 11) {\n        s = s + n\n        i = i + 1\n    }\n    s\n}";

    #[test]
    fn a_loop_whose_counter_rises_every_pass_checks_its_pass_count_once_before_it() {
        let past = Err("loop exceeded 10 iterations".to_string());
        assert_eq!(limited(STEPPING, "rising", 10), Ok("45".to_string()));
        assert_eq!(limited(STEPPING, "rising", 11), past);
        assert_eq!(pass_counters_and_prechecks(STEPPING, "rising"), (1, 1));
        assert_eq!(limited(TEN, "ten", 2), Ok("20".to_string()));
        assert_eq!(pass_counters_and_prechecks(TEN, "ten"), (0, 0));
        assert_eq!(limited(ELEVEN, "eleven", 2), past);
        assert_eq!(pass_counters_and_prechecks(ELEVEN, "eleven"), (1, 0));
    }

    #[test]
    fn a_loop_whose_counter_can_miss_a_pass_counts_every_pass() {
        let past = Err("loop exceeded 10 iterations".to_string());
        assert_eq!(limited(HALTING, "halting", 5), Ok("10".to_string()));
        assert_eq!(limited(HALTING, "halting", 6), past);
        assert_eq!(pass_counters_and_prechecks(HALTING, "halting"), (1, 0));
        assert_eq!(limited(RETURNING, "returning", 2), Ok("0".to_string()));
        assert_eq!(limited(RETURNING, "returning", 5), past);
        assert_eq!(limited(STALLED, "stalled", 5), Ok("5".to_string()));
        assert_eq!(limited(STALLED, "stalled", 12), past);
    }

    #[test]
    fn without_limits_a_compiled_loop_runs_past_where_the_editor_would_stop_it() {
        assert_eq!(compiled(SPIN, "spin", &[Value::Number(2_000_000.0)]), Some(Ok("2000000".to_string())));
    }

    #[test]
    fn a_configured_iteration_limit_refuses_a_range_too_large_with_the_interpreters_message() {
        let want = Err("range too large (11 elements)".to_string());
        assert_eq!(interpreted_with(SPAN, "span(11)", TIGHT), want);
        assert_eq!(compiled_with(SPAN, "span", &[Value::Number(11.0)], TIGHT), Some(want));
    }

    #[test]
    fn a_range_within_a_configured_iteration_limit_walks() {
        assert_eq!(interpreted_with(SPAN, "span(10)", TIGHT), Ok("45".to_string()));
        assert_eq!(compiled_with(SPAN, "span", &[Value::Number(10.0)], TIGHT), Some(Ok("45".to_string())));
    }

    const TOTAL: &str = "fn total(xs) {\n    let s = 0\n    for x in xs {\n        s = s + x\n    }\n    s\n}";

    fn ones(n: usize) -> Value {
        Value::Array(vec![Value::Number(1.0); n])
    }

    #[test]
    fn a_configured_iteration_limit_stops_a_loop_over_an_array() {
        let want = Err("loop exceeded 10 iterations".to_string());
        let mut a = Interpreter::new();
        a.set_limits(TIGHT);
        a.exec(TOTAL).unwrap();
        a.exec("let xs = [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]").unwrap();
        assert_eq!(a.eval("total(xs)").map(|v| v.display()).map_err(|e| e.to_string()), want);
        assert_eq!(compiled_with(TOTAL, "total", &[ones(11)], TIGHT), Some(want));
    }

    #[test]
    fn a_loop_over_an_array_within_the_limit_computes() {
        assert_eq!(compiled_with(TOTAL, "total", &[ones(10)], TIGHT), Some(Ok("10".to_string())));
    }

    const SPAN: &str = "fn span(n) {\n    let s = 0\n    for i in 0..n {\n        s = s + i\n    }\n    s\n}";

    #[test]
    fn a_fractional_range_bound_is_cut_to_a_whole_number_as_the_interpreter_does() {
        assert_eq!(interpreted(SPAN, "span(3.7)"), Ok("3".to_string()));
        assert_eq!(compiled(SPAN, "span", &[Value::Number(3.7)]), Some(Ok("3".to_string())));
    }

    #[test]
    fn a_whole_range_bound_walks_every_value_below_it() {
        assert_eq!(compiled(SPAN, "span", &[Value::Number(4.0)]), Some(Ok("6".to_string())));
    }

    const SKIP: &str = "fn skip(n) {\n    let s = 0\n    for i in 0..n {\n        s = s + i\n        i = 100\n    }\n    s\n}";

    #[test]
    fn assigning_the_loop_variable_does_not_move_the_loop() {
        assert_eq!(interpreted(SKIP, "skip(4)"), Ok("6".to_string()));
        assert_eq!(compiled(SKIP, "skip", &[Value::Number(4.0)]), Some(Ok("6".to_string())));
    }

    #[test]
    fn the_loop_variable_gets_back_what_it_held_before_the_loop() {
        let src = "fn after(n) {\n    let i = 7\n    for i in 0..n {\n        n = n\n    }\n    i\n}";
        assert_eq!(interpreted(src, "after(3)"), Ok("7".to_string()));
        assert_eq!(compiled(src, "after", &[Value::Number(3.0)]), Some(Ok("7".to_string())));
    }

    #[test]
    fn a_loop_variable_that_held_nothing_is_gone_after_the_loop() {
        let src = "fn after(n) {\n    for i in 0..n {\n        n = n\n    }\n    i\n}";
        assert_eq!(interpreted(src, "after(3)"), Err("undefined variable 'i'".to_string()));
        assert_eq!(compiled(src, "after", &[Value::Number(3.0)]), Some(Err("undefined variable 'i'".to_string())));
    }


    #[test]
    fn array_argument_matches_interpreter() {
        jit_matches_interp("fn total(a) {\n    return sum(a)\n}", "total([1, 2, 3])");
        jit_matches_interp("fn mean(a) {\n    return avg(a)\n}", "mean([2, 4, 6])");
        jit_matches_interp("fn first(a) {\n    return a[0]\n}", "first([10, 20, 30])");
    }

    #[test]
    fn array_argument_iterated_matches_interpreter() {
        jit_matches_interp(
            "fn f(a) {\n    let s = 0\n    for x in a {\n        s = s + x\n    }\n    return s\n}",
            "f([1, 2, 3, 4])",
        );
    }

    #[test]
    fn array_argument_reduces() {
        let jit = build("fn total(a) {\n    return sum(a)\n}").unwrap();
        let arr = Value::Array(vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)]);
        assert!(matches!(jit.call(&mut Interpreter::new(), 0, "total", &[arr]), Some(Ok(Value::Number(n))) if n == 6.0));
        let src = "fn total(a) {\n    return sum(a)\n}";
        assert_eq!(served(src, "total(5)"), (interpreted(src, "total(5)"), 1));
    }

    #[test]
    fn string_array_return_and_index_match_interpreter() {
        jit_matches_interp("fn labels() {\n    return [\"a\", \"b\", \"c\"]\n}", "labels()");
        jit_matches_interp("fn first(a) {\n    return a[0]\n}", "first([\"x\", \"y\", \"z\"])");
        jit_matches_interp("fn second(a) {\n    return a[1]\n}", "second([\"x\", \"y\", \"z\"])");
    }

    #[test]
    fn string_array_concat_and_len_match_interpreter() {
        jit_matches_interp("fn j(a) {\n    return a[0] + a[1]\n}", "j([\"foo\", \"bar\"])");
        jit_matches_interp("fn n(a) {\n    return len(a)\n}", "n([\"a\", \"b\", \"c\"])");
    }

    #[test]
    fn string_array_iteration_matches_interpreter() {
        jit_matches_interp(
            "fn cat(a) {\n    let s = \"\"\n    for x in a {\n        s = s + x\n    }\n    return s\n}",
            "cat([\"a\", \"b\", \"c\"])",
        );
    }

    #[test]
    fn string_array_built_from_params_matches_interpreter() {
        jit_matches_interp(
            "fn pair(x, y) {\n    let a = [x, y]\n    return a[1]\n}",
            "pair(\"hello\", \"world\")",
        );
    }

    #[test]
    fn a_heterogeneous_array_is_served_on_dynamic_values() {
        let src = "fn mixed() {\n    return [1, \"a\"]\n}";
        assert_eq!(served(src, "mixed()"), (interpreted(src, "mixed()"), 1));
    }

    #[test]
    fn bool_array_return_index_len_match_interpreter() {
        jit_matches_interp("fn flags() {\n    return [true, false, true]\n}", "flags()");
        jit_matches_interp("fn f(a) {\n    return a[0]\n}", "f([true, false])");
        jit_matches_interp("fn n(a) {\n    return len(a)\n}", "n([true, false, true])");
    }

    #[test]
    fn bool_array_iteration_matches_interpreter() {
        let src = "fn any(a) {\n    let r = false\n    for x in a {\n        r = r or x\n    }\n    return r\n}";
        jit_matches_interp(src, "any([false, false, true])");
        jit_matches_interp(src, "any([false, false, false])");
    }

    #[test]
    fn empty_and_single_array_edge_cases_match_interpreter() {
        jit_matches_interp("fn f() {\n    return sum([])\n}", "f()");
        jit_matches_interp("fn f() {\n    return len([])\n}", "f()");
        jit_matches_interp("fn f() {\n    return [42]\n}", "f()");
        jit_matches_interp("fn f() {\n    return sum([42])\n}", "f()");
    }

    #[test]
    fn negative_index_wrap_matches_interpreter() {
        jit_matches_interp("fn f() {\n    let a = [1, 2, 3, 4, 5]\n    return a[0 - 2]\n}", "f()");
        jit_matches_interp("fn f() {\n    let a = [1, 2, 3, 4, 5]\n    return a[0 - 5]\n}", "f()");
    }

    #[test]
    fn computed_array_elements_match_interpreter() {
        jit_matches_interp("fn f(n) {\n    return [n, n + 1, n + 2]\n}", "f(10)");
        jit_matches_interp("fn f() {\n    return sum([1 * 2, 3 * 4, 5 * 6])\n}", "f()");
        jit_matches_interp(
            "fn f() {\n    let a = [\"x\" + 1, \"y\" + 2]\n    return a[1]\n}",
            "f()",
        );
    }

    #[test]
    fn the_mean_of_nothing_raises_the_interpreters_error() {
        let src = "fn f(xs) {\n    return avg(xs)\n}";
        let want = Err("avg() of empty range".to_string());
        assert_eq!(interpreted(src, "f([])"), want);
        assert_eq!(compiled(src, "f", &[Value::Array(Vec::new())]), Some(want));
    }

    #[test]
    fn the_mean_of_something_computes() {
        let src = "fn f(xs) {\n    return avg(xs)\n}";
        let xs = Value::Array(vec![Value::Number(2.0), Value::Number(4.0)]);
        assert_eq!(compiled(src, "f", &[xs]), Some(Ok("3".to_string())));
    }

    #[test]
    fn monomorphization_num_and_str_variants_coexist() {
        let src = "fn dup(x) {\n    return x + x\n}";
        let jit = Rc::new(build(src).unwrap());
        let mut i = Interpreter::new();
        i.exec(src).unwrap();
        i.set_compiled_dispatch(jit);
        assert_eq!(i.eval("dup(5)").unwrap().display(), "10");
        assert_eq!(i.eval("dup(\"a\")").unwrap().display(), "aa");
        assert_eq!(i.eval("dup(5)").unwrap().display(), "10");
        assert_eq!(i.eval("dup(\"b\")").unwrap().display(), "bb");
    }

    #[test]
    fn mixed_param_kinds_match_interpreter() {
        jit_matches_interp("fn tag(label, n) {\n    return label + \": \" + n\n}", "tag(\"x\", 5)");
        jit_matches_interp("fn g(a, b) {\n    return a + b > 10\n}", "g(4, 9)");
    }

    #[test]
    fn deeply_nested_numeric_matches_interpreter() {
        jit_matches_interp("fn f(x) {\n    return sqrt(abs(0 - x) + 1) * 2\n}", "f(15)");
        jit_matches_interp(
            "fn f(x) {\n    let y = 0\n    for i in range(0, x) {\n        y = y + i * i\n    }\n    return y\n}",
            "f(20)",
        );
    }

    #[test]
    fn struct_literal_field_read_matches_interpreter() {
        jit_matches_interp("fn f(x) {\n    let p = {a: x, b: x + 1}\n    return p.a\n}", "f(5)");
        jit_matches_interp("fn f(x) {\n    let p = {a: x, b: x + 1}\n    return p.b\n}", "f(5)");
    }

    #[test]
    fn struct_mixed_field_kinds_match_interpreter() {
        let src = "fn f(x) {\n    let p = {n: x, label: \"v\" + x, big: x > 0}\n    return p.label\n}";
        jit_matches_interp(src, "f(7)");
        let src = "fn f(x) {\n    let p = {n: x, label: \"v\" + x, big: x > 0}\n    return p.big\n}";
        jit_matches_interp(src, "f(7)");
        let src = "fn f(x) {\n    let p = {n: x, label: \"v\" + x, big: x > 0}\n    return p.n\n}";
        jit_matches_interp(src, "f(-2)");
    }

    #[test]
    fn struct_field_order_independent_of_source_order() {
        jit_matches_interp("fn f(x) {\n    let p = {y: x + 1, x: x}\n    return p.x\n}", "f(5)");
        jit_matches_interp("fn f(x) {\n    let p = {y: x + 1, x: x}\n    return p.y\n}", "f(5)");
    }

    #[test]
    fn struct_return_produces_struct_value() {
        let jit = build("fn mk(x) {\n    return {x: x, y: x * 2}\n}").unwrap();
        match jit.call(&mut Interpreter::new(), 0, "mk", &[Value::Number(3.0)]) {
            Some(Ok(Value::Struct(m))) => {
                let m = m.borrow();
                assert!(matches!(m.get("x"), Some(Value::Number(n)) if *n == 3.0));
                assert!(matches!(m.get("y"), Some(Value::Number(n)) if *n == 6.0));
            }
            other => panic!("expected struct, got {other:?}"),
        }
        jit_matches_interp("fn mk(x) {\n    return {x: x, y: x * 2}\n}", "mk(3)");
    }

    #[test]
    fn struct_argument_field_read_matches_interpreter() {
        jit_matches_interp("fn getx(p) {\n    return p.x\n}", "getx({x: 10, y: 20})");
        jit_matches_interp("fn gety(p) {\n    return p.y\n}", "gety({x: 10, y: 20})");
        jit_matches_interp("fn tag(p) {\n    return p.label\n}", "tag({label: \"hi\", n: 3})");
    }

    #[test]
    fn nested_struct_field_read_matches_interpreter() {
        let src = "fn f(x) {\n    let n = {pos: {x: x, y: x + 1}, r: x * 10}\n    return n.pos.y\n}";
        jit_matches_interp(src, "f(4)");
        let src = "fn f(x) {\n    let n = {pos: {x: x, y: x + 1}, r: x * 10}\n    return n.r\n}";
        jit_matches_interp(src, "f(4)");
    }

    #[test]
    fn nested_struct_return_and_arg_match_interpreter() {
        jit_matches_interp("fn mk(x) {\n    return {pos: {x: x, y: x}, tag: \"pt\"}\n}", "mk(9)");
        jit_matches_interp("fn depth(p) {\n    return p.pos.x\n}", "depth({pos: {x: 7, y: 8}, r: 1})");
    }

    #[test]
    fn struct_monomorphizes_per_layout() {
        let src = "fn first(p) {\n    return p.a\n}";
        let jit = Rc::new(build(src).unwrap());
        let mut i = Interpreter::new();
        i.exec(src).unwrap();
        i.set_compiled_dispatch(jit);
        assert_eq!(i.eval("first({a: 5, b: 6})").unwrap().display(), "5");
        assert_eq!(i.eval("first({a: \"hi\", z: 1})").unwrap().display(), "hi");
        assert_eq!(i.eval("first({a: 5, b: 6})").unwrap().display(), "5");
        assert_eq!(i.eval("first({a: true, b: 0})").unwrap().display(), "true");
    }

    #[test]
    fn struct_typed_tag_field_matches_interpreter() {
        jit_matches_interp("fn mk(c) {\n    return {__type: \"Money\", cents: c}\n}", "mk(500)");
        jit_matches_interp("fn kind(p) {\n    return p.__type\n}", "kind({__type: \"Money\", cents: 5})");
    }

    #[test]
    fn struct_field_used_in_arithmetic_matches_interpreter() {
        jit_matches_interp(
            "fn area(p) {\n    return p.w * p.h\n}",
            "area({w: 4, h: 5})",
        );
        jit_matches_interp(
            "fn f(x) {\n    let p = {a: x, b: x + 1}\n    return p.a + p.b\n}",
            "f(10)",
        );
    }

    #[test]
    #[ignore = "co-compiles a PROBE shim against glam and classifies each crate fn's arg kinds from the signature; run with --ignored"]
    fn probe_classifies_foreign_object_arg_kinds() {
        use crate::decomposer::crate_shim::ArgKind;

        let src = "use crate::glam\nfn f(x) {\n    return crate::glam::Vec3::dot(crate::glam::Vec3::splat(x), crate::glam::Vec3::splat(x))\n}";
        let stmts = parse_program(src).unwrap();
        let mut calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let deps = crate::decomposer::crate_shim::crate_deps(&stmts);
        let probe_src = crate::decomposer::crate_shim::emit_probe_shim(&calls);

        let dir = std::env::temp_dir().join(format!("acord-probe-argtags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut manifest = String::from(
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n",
        );
        for d in &deps {
            manifest.push_str(&format!("{d} = \"*\"\n"));
        }
        std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &probe_src).unwrap();
        let build = crate::decomposer::crate_shim::shim_cargo("cargo", &dir)
            .args(["build", "--quiet"])
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(build.status.success(), "probe shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        crate::decomposer::crate_shim::classify_arg_kinds(&mut calls, &lib);

        let dot = calls.iter().find(|c| c.mangled == "acord__glam__Vec3__dot").unwrap();
        assert_eq!(dot.arg_kinds, vec![ArgKind::Handle, ArgKind::Handle], "dot(Vec3, Vec3) params are foreign");
        let splat = calls.iter().find(|c| c.mangled == "acord__glam__Vec3__splat").unwrap();
        assert_eq!(splat.arg_kinds, vec![ArgKind::Scalar], "splat(f32) param is scalar");

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "co-compiles a shim against glam and passes foreign objects back in as crate-call args through the full JIT; run with --ignored"]
    fn foreign_object_argument_through_full_jit() {
        use crate::decomposer::crate_shim::ArgKind;

        let src = "use crate::glam\nfn f(x) {\n    return crate::glam::Vec3::dot(crate::glam::Vec3::splat(x), crate::glam::Vec3::splat(x))\n}";
        let stmts = parse_program(src).unwrap();
        let mut calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        for c in calls.iter_mut() {
            if c.mangled == "acord__glam__Vec3__dot" {
                c.arg_kinds = vec![ArgKind::Handle; c.arity];
            }
        }
        let deps = crate::decomposer::crate_shim::crate_deps(&stmts);
        let shim_src = crate::decomposer::crate_shim::emit_shim(&calls);
        assert!(shim_src.contains("acord_obj_take(s[0].handle)"), "{shim_src}");

        let dir = std::env::temp_dir().join(format!("acord-argjit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut manifest = String::from(
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n",
        );
        for d in &deps {
            manifest.push_str(&format!("{d} = \"*\"\n"));
        }
        std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &shim_src).unwrap();
        let build = crate::decomposer::crate_shim::shim_cargo("cargo", &dir)
            .args(["build", "--quiet"])
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        let mut symbols: Vec<(String, *const u8)> = Vec::new();
        for cc in &calls {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
            let ptr: *const u8 = *sym as *const u8;
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap();
        match jit.call(&mut Interpreter::new(), 0, "f", &[Value::Number(2.0)]) {
            Some(Ok(Value::Number(n))) => {
                assert!((n - 12.0).abs() < 1e-4, "dot(splat(2), splat(2)) = {n} (want 12)")
            }
            other => panic!("expected 12.0, got {other:?}"),
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    fn build_cdylib(dir: &std::path::Path, name: &str, sym: &str) -> Option<std::path::PathBuf> {
        let src = dir.join(format!("{name}.rs"));
        std::fs::write(
            &src,
            format!("#[no_mangle]\npub extern \"C\" fn {sym}() -> u8 {{ 7 }}\n"),
        )
        .unwrap();
        let out = dir.join(if cfg!(target_os = "windows") {
            format!("{name}.dll")
        } else if cfg!(target_os = "macos") {
            format!("lib{name}.dylib")
        } else {
            format!("lib{name}.so")
        });
        let build = crate::decomposer::crate_shim::shim_rustc()
            .args(["--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg("--crate-name")
            .arg(name)
            .arg(&src)
            .arg("-o")
            .arg(&out)
            .env_remove("CARGO_TARGET_DIR")
            .output()
            .ok()?;
        build.status.success().then_some(out)
    }

    #[test]
    #[ignore = "rustc-compiles two cdylibs and pins how a shim path may be reused; run with --ignored"]
    fn an_artifact_path_serves_the_new_image_when_the_old_file_is_unlinked_first() {
        let dir = std::env::temp_dir().join(format!("acord-stalepath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let Some(probe) = build_cdylib(&dir, "probeshim", "acord__probe_only") else {
            std::fs::remove_dir_all(&dir).ok();
            return;
        };
        let Some(real) = build_cdylib(&dir, "realshim", "acord__wrapper_sym") else {
            std::fs::remove_dir_all(&dir).ok();
            return;
        };

        let shared = dir.join(if cfg!(target_os = "windows") {
            "acord_compilercache.dll"
        } else if cfg!(target_os = "macos") {
            "libacord_compilercache.dylib"
        } else {
            "libacord_compilercache.so"
        });

        std::fs::copy(&probe, &shared).unwrap();
        let first = LoadedShim::load(&shared, &["acord__probe_only".to_string()]);
        assert!(first.is_ok(), "probe build should load: {:?}", first.err());

        std::fs::remove_file(&shared).unwrap();
        std::fs::copy(&real, &shared).unwrap();
        let reused = LoadedShim::load(&shared, &["acord__wrapper_sym".to_string()]);
        assert!(
            reused.is_ok(),
            "unlinking before rewriting gives the path a new inode, so the new image loads: {:?}",
            reused.err()
        );
        let stale_symbol = LoadedShim::load(&shared, &["acord__probe_only".to_string()]);
        assert!(
            stale_symbol.is_err(),
            "the reused path must serve the image written last, not the one it first loaded"
        );

        let staged = dir.join(format!("acord_shim_{:016x}.dylib", 0xabcdu64));
        std::fs::copy(&real, &staged).unwrap();
        let fresh = LoadedShim::load(&staged, &["acord__wrapper_sym".to_string()]);
        assert!(fresh.is_ok(), "a path of its own must load: {:?}", fresh.err());

        drop(first);
        drop(fresh);
        std::fs::remove_dir_all(&dir).ok();
    }

    mod arrays {
        use super::*;
        use crate::decomposer::arrt::live;

        pub(super) fn answered(src: &str, name: &str, call: &str) -> Result<String, String> {
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            let before = live();
            let through = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            assert_eq!(live(), before, "{call} leaves no array behind");
            assert_ne!(jit.compiled_types(&interp, name), Vec::<CompiledTypes>::new(), "{name} is compiled with types");
            assert_eq!(through, interpreted(src, call), "{call} answers as the interpreter does");
            through
        }

        pub(super) fn ok(s: &str) -> Result<String, String> {
            Ok(s.to_string())
        }

        fn whole_answer(src: &str, name: &str, args: &[Value]) -> (Result<String, String>, u32) {
            let jit = build(src).expect("the program builds");
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            let before = live();
            let ran = jit.call(&mut interp, 0, name, args).expect("the function is compiled");
            assert_eq!(live(), before, "{name} leaves no array behind");
            let kinds: Vec<Kind> = args.iter().map(|v| jit.value_kind(v).expect("an argument has a kind")).collect();
            (ran.map(|v| v.display()), jit.whole_runs(&variant_name(name, &kinds)))
        }

        const SQUARE_FIRST: &str = "fn square_first(n) {\n    let a = [n, n]\n    a[0] = a[0] * a[1]\n    return a[0]\n}";

        #[test]
        fn a_whole_element_multiplied_past_two_to_the_fifty_third_stays_exact() {
            let n = 1073741825.0;
            let (shown, runs) = whole_answer(SQUARE_FIRST, "square_first", &[Value::Number(n)]);
            assert_eq!(shown, interpreted(SQUARE_FIRST, "square_first(1073741825)"));
            assert_eq!(shown, ok(&(1073741825u128 * 1073741825).to_string()));
            assert_eq!(runs, 1);
            let past = 1099511627776.0;
            let (shown, _) = whole_answer(SQUARE_FIRST, "square_first", &[Value::Number(past)]);
            assert_eq!(shown, ok(&(1099511627776u128 * 1099511627776).to_string()));
            let halves = "fn square_first(n) {\n    let a = [n, 0.5]\n    a[0] = a[0] * a[0]\n    return a\n}";
            assert_eq!(whole_answer(halves, "square_first", &[Value::Number(3.0)]), (ok("[9, 0.5]"), 1));
        }

        const TOTAL: &str = "fn total(xs) {\n    let s = 0\n    for x in xs {\n        s = s + x\n    }\n    return s\n}";

        #[test]
        fn an_interpreter_array_of_whole_numbers_sums_exactly_past_i64() {
            let top = Value::Number(4611686018427387904.0);
            let (shown, runs) = whole_answer(TOTAL, "total", &[Value::Array(vec![top.clone(), top.clone(), top])]);
            assert_eq!(shown, ok(&(3 * (1u128 << 62)).to_string()));
            assert_eq!(runs, 1);
            let past_exact = Value::Array(vec![Value::Number(9007199254740992.0), Value::Number(1.0), Value::Number(2.0)]);
            assert_eq!(whole_answer(TOTAL, "total", &[past_exact]).0, ok("9007199254740995"));
            let fractions = Value::Array(vec![Value::Number(0.5), Value::Number(0.25)]);
            assert_eq!(whole_answer(TOTAL, "total", &[fractions]), (ok("0.75"), 0));
        }

        #[test]
        fn a_remembered_bounds_check_is_dropped_when_its_index_or_array_changes() {
            let index = "fn f(n) {\n    let a = [1, 2, 3]\n    let i = 1\n    let x = a[i]\n    i = n\n    return x + a[i]\n}";
            assert_eq!(answered(index, "f", "f(2)"), ok("5"));
            assert_eq!(answered(index, "f", "f(5)"), Err("index 5 out of bounds (len 3)".to_string()));
            let array = "fn f(n) {\n    let a = [1, 2, 3]\n    let i = n\n    let x = a[i]\n    a = [9]\n    return x + a[i]\n}";
            assert_eq!(answered(array, "f", "f(0)"), ok("10"));
            assert_eq!(answered(array, "f", "f(2)"), Err("index 2 out of bounds (len 1)".to_string()));
        }

        #[test]
        fn a_bounds_check_made_in_an_arm_is_made_again_in_the_other_arm_and_after_both() {
            let src = "fn f(c, i) {\n    let a = [10, 20, 30]\n    let s = 0\n    if (c > 0) {\n        s = a[i]\n    } else {\n        s = a[i] + 1\n    }\n    return s + a[i]\n}";
            assert_eq!(answered(src, "f", "f(1, 1)"), ok("40"));
            assert_eq!(answered(src, "f", "f(0, 1)"), ok("41"));
            assert_eq!(answered(src, "f", "f(0, 5)"), Err("index 5 out of bounds (len 3)".to_string()));
        }

        #[test]
        fn an_element_past_the_end_is_not_read_once_the_left_of_and_has_decided() {
            let src = "fn run(a) {\n    let i = 0\n    while (i < len(a) && a[i] > 0) {\n        i = i + 1\n    }\n    return i\n}";
            assert_eq!(answered(src, "run", "run([3, 2, 1])"), ok("3"));
            assert_eq!(answered(src, "run", "run([3, 0, 1])"), ok("1"));
        }

        #[test]
        fn a_bounds_check_made_right_of_and_is_made_again_after_it() {
            let src = "fn f(a, i) {\n    let s = 0\n    if (i < 2 && a[i] > 0) {\n        s = 1\n    }\n    return s + a[i]\n}";
            assert_eq!(answered(src, "f", "f([4, 5, 6], 1)"), ok("6"));
            assert_eq!(answered(src, "f", "f([4, 5, 6], 2)"), ok("6"));
            assert_eq!(answered(src, "f", "f([4, 5, 6], 5)"), Err("index 5 out of bounds (len 3)".to_string()));
        }

        const ROWS: &str = "fn rows(n) {\n    let a = []\n    let i = 0\n    while (i < n) {\n        let row = []\n        let j = 0\n        while (j < n) {\n            row = push(row, i * 10 + j)\n            j = j + 1\n        }\n        a = push(a, row)\n        i = i + 1\n    }\n    return a\n}\nfn corner(n) {\n    let a = rows(n)\n    let last = a[n - 1]\n    return a[1][2] + last[n - 1] + len(a)\n}";

        #[test]
        fn rows_pushed_into_an_array_are_read_by_row_and_column_and_all_freed() {
            assert_eq!(answered(ROWS, "corner", "corner(4)"), ok("49"));
            assert_eq!(answered(ROWS, "rows", "rows(2)"), ok("[[0, 1], [10, 11]]"));
            assert_eq!(answered(ROWS, "corner", "corner(1)"), Err("index 1 out of bounds (len 1)".to_string()));
        }

        const STORED_ROW: &str = "fn swap_in(n) {\n    let a = [[1, 2], [3, 4]]\n    let r = [n, n]\n    a[0] = r\n    r[0] = 5\n    return a[0][0] + r[0] + a[1][1]\n}";

        #[test]
        fn a_row_stored_into_an_array_is_its_own_copy_once_written_through_its_variable() {
            assert_eq!(answered(STORED_ROW, "swap_in", "swap_in(9)"), ok("18"));
            assert_eq!(answered(STORED_ROW, "swap_in", "swap_in(0)"), ok("9"));
        }

        const TREES: &str = "fn tree(d) {\n    if (d > 0) { return [tree(d - 1), tree(d - 1)] }\n    return []\n}\nfn nodes(t) {\n    if (len(t) == 0) { return 1 }\n    return 1 + nodes(t[0]) + nodes(t[1])\n}\nfn count(d) {\n    return nodes(tree(d))\n}";

        #[test]
        fn a_tree_of_arrays_of_itself_is_built_walked_and_freed() {
            assert_eq!(answered(TREES, "count", "count(4)"), ok("31"));
            assert_eq!(answered(TREES, "count", "count(0)"), ok("1"));
            assert_eq!(answered(TREES, "tree", "tree(1)"), ok("[[], []]"));
        }

        const PAIRS: &str = "fn pair(s, n) {\n    return [s + \"!\", n * 2]\n}\nfn both(n) {\n    let p = pair(\"x\", n)\n    return p[0] + p[-1]\n}";

        #[test]
        fn a_tuple_is_read_at_its_places_and_handed_back_as_an_array() {
            assert_eq!(answered(PAIRS, "both", "both(3)"), ok("x!6"));
            assert_eq!(answered(PAIRS, "pair", "pair(\"y\", 4)"), ok("[\"y!\", 8]"));
        }

        const THROUGH_A_TEMPORARY: &str = "fn tree(d) {\n    if (d > 0) { return [tree(d - 1), tree(d - 1)] }\n    return []\n}\nfn nodes(t) {\n    if (len(t) == 0) { return 1 }\n    return 1 + nodes(t[0]) + nodes(t[1])\n}\nfn half(d) {\n    return nodes(tree(d)[0])\n}";

        #[test]
        fn an_element_of_a_named_array_is_lent_without_being_held_and_one_of_a_temporary_is_held() {
            assert_eq!(answered(THROUGH_A_TEMPORARY, "half", "half(3)"), ok("7"));
            assert_eq!(super::released_by(THROUGH_A_TEMPORARY, "nodes<Array(0)>"), Vec::<String>::new());
            assert_eq!(super::released_by(THROUGH_A_TEMPORARY, "half"), ["acord_arr_release_many", "acord_arr_release"]);
            let kept = "fn bump(t) {\n    t[0] = 9\n    return len(t)\n}\nfn poke(n) {\n    let rows = [[n, n], [n]]\n    let k = bump(rows[0])\n    return rows[0][0] + k\n}";
            assert_eq!(answered(kept, "poke", "poke(4)"), ok("6"));
        }

        #[test]
        fn an_empty_array_is_the_shared_one_and_a_filled_one_is_allocated() {
            let tree = super::integer_clif(TREES, "tree");
            assert_eq!((tree.matches("acord_arr_empty").count(), tree.matches("acord_arr_alloc").count()), (1, 1));
            let twin = super::integer_clif("fn twin(n) {\n    return [[], []]\n}", "twin");
            assert_eq!((twin.matches("acord_arr_empty").count(), twin.matches("acord_arr_alloc").count()), (1, 1));
            let one = super::integer_clif("fn one(n) {\n    return [n]\n}", "one");
            assert_eq!((one.matches("acord_arr_empty").count(), one.matches("acord_arr_alloc").count()), (0, 1));
        }

        fn checks_and_loops(src: &str, function: &str) -> (usize, usize) {
            let clif = super::integer_clif(src, function);
            (clif.matches(" ult ").count(), clif.matches(" sle ").count())
        }

        const SUMMED: &str = "fn total(v, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + v[i]\n        i = i + 1\n    }\n    return s\n}\nfn caller(n) {\n    return total([1, 2, 3], n)\n}";
        const STEPPED_FIRST: &str = "fn ahead(v, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        i = i + 1\n        s = s + v[i]\n    }\n    return s\n}\nfn caller(n) {\n    return ahead([1, 2, 3], n)\n}";
        const FROM_MINUS_ONE: &str = "fn back(v, n) {\n    let s = 0\n    let i = 0 - 1\n    while (i < n) {\n        s = s + v[i]\n        i = i + 1\n    }\n    return s\n}\nfn caller(n) {\n    return back([1, 2, 3], n)\n}";
        const GROWING_BOUND: &str = "fn grows(v, n) {\n    let s = 0\n    let i = 0\n    let m = n\n    while (i < m) {\n        s = s + v[i]\n        i = i + 1\n        if (i == 2) { m = m + 5 }\n    }\n    return s\n}\nfn caller(n) {\n    return grows([1, 2, 3], n)\n}";

        #[test]
        fn a_counted_loop_checks_its_arrays_once_when_they_are_long_enough_and_each_read_otherwise() {
            assert_eq!(answered(SUMMED, "total", "total([1, 2, 3], 3)"), ok("6"));
            assert_eq!(answered(SUMMED, "total", "total([1, 2, 3], 5)"), Err("index 3 out of bounds (len 3)".to_string()));
            assert_eq!(checks_and_loops(SUMMED, "total<NumArray,Num>"), (1, 1));
            assert_eq!(answered(STEPPED_FIRST, "ahead", "ahead([1, 2, 3], 2)"), ok("5"));
            assert_eq!(answered(STEPPED_FIRST, "ahead", "ahead([1, 2, 3], 3)"), Err("index 3 out of bounds (len 3)".to_string()));
            assert_eq!(checks_and_loops(STEPPED_FIRST, "ahead<NumArray,Num>"), (2, 1));
            assert_eq!(answered(FROM_MINUS_ONE, "back", "back([1, 2, 3], 2)"), ok("6"));
            assert_eq!(checks_and_loops(FROM_MINUS_ONE, "back<NumArray,Num>"), (1, 0));
            assert_eq!(answered(GROWING_BOUND, "grows", "grows([1, 2, 3], 2)"), Err("index 3 out of bounds (len 3)".to_string()));
            assert_eq!(checks_and_loops(GROWING_BOUND, "grows<NumArray,Num>"), (1, 0));
            let quotient = GROWING_BOUND.replace("while (i < m)", "while (i < m / 1)");
            assert_eq!(answered(&quotient, "grows", "grows([1, 2, 3], 3)"), Err("index 3 out of bounds (len 3)".to_string()));
            assert_eq!(checks_and_loops(&quotient, "grows<NumArray,Num>"), (1, 0));
            let nested = "fn pairs(v, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        let j = 0\n        while (j < n) {\n            s = s + v[i] * v[j]\n            j = j + 1\n        }\n        i = i + 1\n    }\n    return s\n}\nfn caller(n) {\n    return pairs([1, 2, 3], n)\n}";
            assert_eq!(answered(nested, "pairs", "pairs([1, 2, 3], 3)"), ok("36"));
            assert_eq!(checks_and_loops(nested, "pairs<NumArray,Num>"), (2, 1));
        }

        const MOVED_WHILE: &str = "fn skip(v, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        let k = 0\n        while (k < 2) {\n            s = s + v[i]\n            i = i + 1\n            k = k + 1\n        }\n    }\n    return s\n}\nfn caller(n) {\n    return skip([1, 2, 3], n)\n}";
        const MOVED_FOR: &str = "fn skip(v, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        for k in 0..2 {\n            s = s + v[i]\n            i = i + 1\n        }\n    }\n    return s\n}\nfn caller(n) {\n    return skip([1, 2, 3], n)\n}";

        const SEARCHED: &str = "fn pick(p, n) {\n    let v = n\n    let j = 0\n    let found = 0\n    let length = len(p)\n    while (j < length - 1 && found == 0) {\n        v = v - p[j]\n        if (v < 0) { found = 1 } else { j = j + 1 }\n    }\n    return j\n}\nfn caller(n) {\n    return pick([0.3, 0.2, 0.5], n)\n}";
        const SEARCH_WIDENED: &str = "fn widen(p, n) {\n    let s = 0\n    let m = n\n    let j = 0\n    let going = 1\n    while (j < m - 1 && going == 1) {\n        s = s + p[j]\n        j = j + 1\n        if (j == 1) { m = m + 5 }\n    }\n    return s\n}\nfn caller(n) {\n    return widen([1, 2, 3], n)\n}";

        #[test]
        fn a_loop_counted_on_the_left_of_and_checks_its_arrays_once_against_a_bound_the_body_never_moves() {
            assert_eq!(answered(SEARCHED, "caller", "caller(0.4)"), ok("1"));
            assert_eq!(answered(SEARCHED, "caller", "caller(10)"), ok("2"));
            assert_eq!(checks_and_loops(SEARCHED, "pick<NumArray,Num>"), (1, 1));
            assert_eq!(answered(SEARCH_WIDENED, "caller", "caller(3)"), Err("index 3 out of bounds (len 3)".to_string()));
            assert_eq!(checks_and_loops(SEARCH_WIDENED, "widen<NumArray,Num>"), (1, 0));
        }

        const OVER_ITS_LENGTH: &str = "fn total(v) {\n    let s = 0\n    let i = 0\n    while (i < len(v)) {\n        s = s + v[i]\n        i = i + 1\n    }\n    return s\n}\nfn caller(n) {\n    return total([n, 2, 3])\n}";
        const OVER_A_GROWING_LENGTH: &str = "fn grown(b, n) {\n    let a = [1, 2]\n    let s = 0\n    let i = 0\n    while (i < len(a)) {\n        s = s + b[i]\n        if (i == 0) { a = push(a, n) }\n        i = i + 1\n    }\n    return s\n}\nfn caller(n) {\n    return grown([1, 2], n)\n}";

        #[test]
        fn a_loop_bounded_by_the_length_of_an_array_it_never_assigns_checks_its_reads_once() {
            assert_eq!(answered(OVER_ITS_LENGTH, "caller", "caller(1)"), ok("6"));
            assert_eq!(checks_and_loops(OVER_ITS_LENGTH, "total<NumArray>"), (0, 0));
            assert_eq!(answered(OVER_A_GROWING_LENGTH, "caller", "caller(7)"), Err("index 2 out of bounds (len 2)".to_string()));
            assert_eq!(checks_and_loops(OVER_A_GROWING_LENGTH, "grown<NumArray,Num>"), (2, 0));
        }

        #[test]
        fn a_read_through_an_outer_counter_is_checked_inside_an_inner_loop_that_moves_it() {
            assert_eq!(answered(MOVED_WHILE, "skip", "skip([1, 2, 3], 2)"), ok("3"));
            assert_eq!(answered(MOVED_WHILE, "skip", "skip([1, 2, 3], 3)"), Err("index 3 out of bounds (len 3)".to_string()));
            assert_eq!(answered(MOVED_FOR, "skip", "skip([1, 2, 3], 2)"), ok("3"));
            assert_eq!(answered(MOVED_FOR, "skip", "skip([1, 2, 3], 3)"), Err("index 3 out of bounds (len 3)".to_string()));
        }

        #[test]
        fn a_tree_handed_in_from_the_interpreter_is_walked_whether_even_or_ragged_and_freed() {
            let leaf = || Value::Array(vec![]);
            let pair = |a: Value, b: Value| Value::Array(vec![a, b]);
            let even = pair(pair(leaf(), leaf()), pair(leaf(), leaf()));
            let ragged = pair(leaf(), pair(leaf(), pair(leaf(), leaf())));
            let before = live();
            assert_eq!(compiled(TREES, "nodes", &[even]), Some(Ok("7".to_string())));
            assert_eq!(compiled(TREES, "nodes", &[ragged]), Some(Ok("7".to_string())));
            assert_eq!(live(), before);
        }

        #[test]
        fn an_array_from_the_interpreter_takes_the_kind_its_contents_share() {
            let jit = build("fn f(x) {\n    return x\n}").expect("the program builds");
            let numbers = |ns: &[f64]| Value::Array(ns.iter().map(|&n| Value::Number(n)).collect());
            let arrays = |xs: Vec<Value>| Value::Array(xs);
            let rows = jit.layouts.borrow_mut().array_of(Kind::NumArray);
            let itself = jit.layouts.borrow_mut().itself();
            let pair = jit.layouts.borrow_mut().tuple(vec![Kind::Str, Kind::Num]);
            assert_eq!(jit.value_kind(&arrays(vec![numbers(&[1.0, 2.0]), numbers(&[3.0])])), rows);
            assert_eq!(jit.value_kind(&arrays(vec![arrays(vec![]), arrays(vec![arrays(vec![]), arrays(vec![])])])), Some(itself));
            assert_eq!(jit.value_kind(&arrays(vec![numbers(&[1.0]), arrays(vec![numbers(&[2.0])])])), None);
            assert_eq!(jit.value_kind(&arrays(vec![Value::Str("a".to_string()), Value::Number(4.0)])), Some(pair));
        }

        #[test]
        fn a_mixed_array_handed_in_from_the_interpreter_is_read_as_a_tuple() {
            let src = "fn second(t) {\n    return t[1] + 1\n}";
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            assert_eq!(interp.eval("second([\"a\", 4])").map(|v| v.display()).map_err(|e| e.to_string()), ok("5"));
            assert_eq!(interp.eval("second([1, 4])").map(|v| v.display()).map_err(|e| e.to_string()), ok("5"));
            let words: Vec<String> = jit.compiled_types(&interp, "second").into_iter().map(|t| t.vars["t"].clone()).collect();
            assert_eq!(words, vec!["array of a64".to_string(), "tuple".to_string()]);
        }

        #[test]
        fn a_bounds_check_made_by_a_loop_condition_is_made_again_on_the_next_iteration() {
            let src = "fn f(n) {\n    let u = [3, 2, 1, 0]\n    let s = 0\n    let j = n\n    while (u[j] > 0) {\n        s = s + u[j]\n        j = j + 1\n    }\n    return s\n}";
            assert_eq!(answered(src, "f", "f(0)"), ok("6"));
            assert_eq!(answered(src, "f", "f(5)"), Err("index 5 out of bounds (len 4)".to_string()));
        }

        const CUBES: &str = "fn cubes(xs) {\n    return map(xs, |k| k * k * k)\n}";

        #[test]
        fn an_overflow_inside_a_closure_resumes_at_its_statement() {
            let small = Value::Array(vec![Value::Number(2.0), Value::Number(3.0)]);
            assert_eq!(whole_answer(CUBES, "cubes", &[small]), (ok("[8, 27]"), 1));
            let large = Value::Array(vec![Value::Number(3.0), Value::Number(3000000.0)]);
            let (shown, runs) = whole_answer(CUBES, "cubes", &[large]);
            assert_eq!(shown, ok("[27, 27000000000000000000]"));
            assert_eq!(runs, 1);
        }

        const DEAD_AT_THE_CUT: &str = "fn f(n) {\n    let a = [1, 2, 3]\n    let s = sum(a)\n    let x = n * n * n\n    return x + s\n}";
        const LIVE_AT_THE_CUT: &str = "fn f(n) {\n    let a = [1, 2, 3]\n    let x = n * n * n\n    return x + sum(a)\n}";

        #[test]
        fn a_cut_releases_an_array_it_does_not_hand_over_and_hands_over_one_still_read() {
            let past = Value::Number(3000000.0);
            assert_eq!(whole_answer(DEAD_AT_THE_CUT, "f", std::slice::from_ref(&past)), (ok("27000000000000000006"), 1));
            assert_eq!(whole_answer(LIVE_AT_THE_CUT, "f", &[past]), (ok("27000000000000000006"), 1));
        }

        #[test]
        fn whole_arrays_from_range_map_and_push_reduce_as_whole_numbers() {
            let src = "fn spread(n) {\n    let squares = map(range(0, n), |k| k * k)\n    let bits = []\n    for s in squares {\n        bits = push(bits, s * 2)\n    }\n    return [sum(squares), max(bits), min(bits), len(bits)]\n}";
            let (shown, runs) = whole_answer(src, "spread", &[Value::Number(6.0)]);
            assert_eq!(shown, interpreted(src, "spread(6)"));
            assert_eq!(shown, ok("[55, 50, 0, 6]"));
            assert_eq!(runs, 1);
        }

        #[test]
        fn a_write_lands_in_the_array_written_and_a_copy_keeps_its_own() {
            let copy = "fn f(n) {\n    let a = [1, 2, 3]\n    let b = a\n    b[0] = n\n    return a[0] * 10 + b[0]\n}";
            assert_eq!(answered(copy, "f", "f(7)"), ok("17"));
            let original = "fn f(n) {\n    let a = [1, 2, 3]\n    let b = a\n    a[0] = n\n    return a[0] * 10 + b[0]\n}";
            assert_eq!(answered(original, "f", "f(7)"), ok("71"));
        }

        const SET: &str = "fn set(xs, n) {\n    xs[0] = n\n    return xs\n}\n";

        #[test]
        fn a_callee_writing_its_parameter_leaves_a_caller_that_kept_the_array_alone() {
            let kept = format!("{SET}fn f(n) {{\n    let a = [1, 2]\n    let b = set(a, n)\n    return a[0] * 10 + b[0]\n}}");
            assert_eq!(answered(&kept, "f", "f(5)"), ok("15"));
            let given = format!("{SET}fn f(n) {{\n    let a = [1, 2]\n    a = set(a, n)\n    return a[0] * 10 + a[1]\n}}");
            assert_eq!(answered(&given, "f", "f(5)"), ok("52"));
            assert_eq!(answered(SET, "set", "set([1, 2], 9)"), ok("[9, 2]"));
        }

        #[test]
        fn a_push_grows_an_array_from_empty_and_copies_one_still_shared() {
            let bytes = "fn bytes(n) {\n    let bits = []\n    let i = 0\n    while (i < n) {\n        bits = push(bits, i * 2)\n        i = i + 1\n    }\n    return bits\n}";
            assert_eq!(answered(bytes, "bytes", "bytes(10)"), ok("[0, 2, 4, 6, 8, 10, 12, 14, 16, 18]"));
            let shared = "fn shared(n) {\n    let a = push([], 1)\n    let b = push(a, n)\n    return a\n}";
            assert_eq!(answered(shared, "shared", "shared(5)"), ok("[1]"));
            let pushed = "fn pushed(n) {\n    let a = push([], 1)\n    let b = push(a, n)\n    return b\n}";
            assert_eq!(answered(pushed, "pushed", "pushed(5)"), ok("[1, 5]"));
            let words = "fn words(n) {\n    let w = []\n    w = push(w, \"a\")\n    return w\n}";
            assert_eq!(answered(words, "words", "words(1)"), interpreted(words, "words(1)"));
        }

        #[test]
        fn a_range_is_an_array_of_numbers_and_a_long_one_meets_the_limit() {
            let squares = "fn squares(n) {\n    return map(range(0, n), |k| k * k)\n}";
            assert_eq!(answered(squares, "squares", "squares(5)"), ok("[0, 1, 4, 9, 16]"));
            let total = "fn total(n) {\n    let r = range(2, n)\n    return sum(r) + len(r)\n}";
            assert_eq!(answered(total, "total", "total(6)"), ok("18"));
            let long = "fn long(n) {\n    return len(range(0, n))\n}";
            let past = interpreted_with(long, "long(100)", TIGHT);
            assert_eq!(past, Err("range too large (100 elements)".to_string()));
            assert_eq!(compiled_with(long, "long", &[Value::Number(100.0)], TIGHT), Some(past));
        }

        #[test]
        fn a_write_whose_value_builds_an_array_holds_it_for_the_statement() {
            let built = "fn f(n) {\n    let a = [0, 0]\n    a[1] = sum(range(0, n))\n    return a\n}";
            assert_eq!(answered(built, "f", "f(5)"), ok("[0, 10]"));
            let past = "fn f(n) {\n    let a = [0, 0]\n    a[2] = sum(range(0, n))\n    return a\n}";
            assert_eq!(answered(past, "f", "f(5)"), Err("index 2 out of bounds (len 2)".to_string()));
        }

        const SPREAD: &str = "fn spread(xs, n) {\n    let s = 0\n    for x in xs {\n        s = s + x % n\n    }\n    return s\n}";

        #[test]
        fn an_array_of_whole_numbers_from_a_document_line_runs_typed_and_one_holding_a_fraction_does_not() {
            assert_eq!(served_in_floats(SPREAD, "spread([7, 8, 9], 4)"), (ok("4"), 1, 0));
            assert_eq!(served_in_floats(SPREAD, "spread([7, 8.5, 9], 4)"), (ok("4.5"), 1, 1));
        }

        #[test]
        fn an_element_write_counts_a_negative_index_from_the_end_and_refuses_one_past_it() {
            let last = "fn last(n) {\n    let a = [1, 2, 3]\n    a[-1] = n\n    return a\n}";
            assert_eq!(answered(last, "last", "last(9)"), ok("[1, 2, 9]"));
            let past = "fn past(n) {\n    let a = [1, 2, 3]\n    a[3] = n\n    return a\n}";
            assert_eq!(answered(past, "past", "past(9)"), Err("index 3 out of bounds (len 3)".to_string()));
        }
    }

    mod strings {
        use super::*;
        use super::arrays::{answered, ok};
        use crate::decomposer::strrt::appends;

        fn appended(src: &str, name: &str, call: &str) -> (Result<String, String>, usize) {
            let answer = answered(src, name, call);
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.set_enabled("i64", false).expect("i64 is an enable");
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit);
            let before = appends();
            let floats = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            assert_eq!(floats, answer, "{call} answers the same in the float lowering");
            (answer, appends() - before)
        }

        const BUILT: &str = "fn build(seq, n) {\n    let out = \"\"\n    let i = 0\n    while (i < n) {\n        out = out + seq[i % len(seq)]\n        if (i % 4 == 3) { out = out + \"\\n\" }\n        i = i + 1\n    }\n    return out\n}\nfn caller(n) {\n    return build(\"abc\", n)\n}";
        const SHARED: &str = "fn shared(seq, n) {\n    let out = \"\"\n    let keep = \"\"\n    let i = 0\n    while (i < n) {\n        keep = out\n        out = out + seq[i % len(seq)]\n        i = i + 1\n    }\n    return keep + \"|\" + out\n}\nfn caller(n) {\n    return shared(\"abc\", n)\n}";
        const PICKED: &str = "fn pick(seq, n) {\n    let out = \"\"\n    let i = 0\n    while (i < n) {\n        out = out + seq[i % 2]\n        i = i + 1\n    }\n    return out\n}\nfn wide(n) {\n    return pick(\"aé\", n)\n}\nfn lone(n) {\n    return pick(\"é\", n)\n}";
        const WIDENED: &str = "fn widened(n) {\n    let out = \"ab\"\n    out = out + \"é\"\n    out = out + \"c\"\n    return out[n]\n}";
        const PAIRED: &str = "fn paired(n) {\n    let out = \"\"\n    let i = 0\n    while (i < n) {\n        out = out + \"z\"\n        i = i + 1\n    }\n    return [out, i]\n}\nfn caller(n) {\n    let p = paired(n)\n    return p[0] + p[1]\n}";
        const CUT: &str = "fn label(n) {\n    let s = \"x\"\n    let k = 1\n    let i = 0\n    while (i < n) {\n        k = k * 1000\n        s = s + \"y\"\n        i = i + 1\n    }\n    return s + k\n}";

        #[test]
        fn a_string_built_a_character_at_a_time_calls_out_only_to_grow_and_one_kept_aside_is_copied_each_time() {
            let lines = "abca\nbcab\ncabc\n".repeat(8) + "abca\n";
            assert_eq!(appended(BUILT, "caller", "caller(100)"), (Ok(lines), 4));
            assert_eq!(appended(SHARED, "caller", "caller(10)"), (ok("abcabcabc|abcabcabca"), 11));
        }

        #[test]
        fn text_that_turns_wider_is_read_and_extended_by_its_characters() {
            assert_eq!(answered(WIDENED, "widened", "widened(2)"), ok("é"));
            assert_eq!(answered(WIDENED, "widened", "widened(3)"), ok("c"));
            assert_eq!(answered(PICKED, "wide", "wide(5)"), ok("aéaéa"));
            assert_eq!(answered(PICKED, "lone", "lone(2)"), Err("index 1 out of bounds (len 1)".to_string()));
        }

        const HEX: &str = "fn to_hex(n) {\n    let digits = \"0123456789abcdef\"\n    let x = n\n    let out = \"\"\n    while (x > 0) {\n        out = digits[x % 16] + out\n        x = floor(x / 16)\n    }\n    return out\n}";
        const HEX_KEPT: &str = "fn to_hex(n) {\n    let digits = \"0123456789abcdef\"\n    let x = n\n    let out = \"\"\n    let keep = \"\"\n    while (x > 0) {\n        out = digits[x % 16] + out\n        keep = out\n        x = floor(x / 16)\n    }\n    return keep\n}";

        fn counted_in_floats(src: &str, name: &str, call: &str, count: fn() -> i64) -> (Result<String, String>, i64) {
            let answer = answered(src, name, call);
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.set_enabled("i64", false).expect("i64 is an enable");
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit);
            let before = count();
            let floats = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            assert_eq!(floats, answer, "{call} answers the same in the float lowering");
            (answer, count() - before)
        }

        fn made_by(src: &str, name: &str, call: &str) -> (Result<String, String>, i64) {
            counted_in_floats(src, name, call, crate::decomposer::arrt::made)
        }

        #[test]
        fn a_string_built_from_the_front_grows_where_it_is_and_one_kept_aside_is_copied_each_time() {
            assert_eq!(made_by(HEX, "to_hex", "to_hex(906609)"), (ok("dd571"), 1));
            assert_eq!(made_by(HEX_KEPT, "to_hex", "to_hex(906609)"), (ok("dd571"), 5));
        }

        fn release_calls(clif: &str) -> usize {
            let import = clif
                .lines()
                .find(|line| line.trim_end().ends_with("; acord_arr_release"))
                .and_then(|line| line.split_whitespace().next())
                .expect("release is imported");
            clif.matches(&format!("call {import}(")).count()
        }

        #[test]
        fn a_first_binding_releases_nothing_and_a_rebinding_releases_what_it_held() {
            assert_eq!(release_calls(&integer_clif(HEX, "to_hex")), 0);
            assert_eq!(release_calls(&integer_clif(HEX_KEPT, "to_hex")), 1);
        }

        const HEX_REBOUND: &str = "fn to_hex(n) {\n    let digits = \"0123456789abcdef\"\n    let x = n\n    let out = \"\"\n    while (x > 0) {\n        out = digits[x % 16] + out\n        x = floor(x / 16)\n    }\n    digits = \"x\"\n    return out + digits\n}";
        const HEX_PAST: &str = "fn to_hex(n) {\n    let digits = \"0123456789abcdef\"\n    let x = n\n    let out = \"\"\n    while (x > 0) {\n        out = digits[x % 17] + out\n        x = floor(x / 17)\n    }\n    return out\n}";

        fn marks_and_checks(clif: &str) -> (usize, usize) {
            let marks = clif.lines().filter(|line| line.contains("load.i64") && line.trim_end().ends_with("+24")).count();
            (marks, clif.matches(" ult ").count())
        }

        #[test]
        fn a_literal_known_when_compiled_is_read_with_no_mark_and_no_check_where_the_index_fits() {
            assert_eq!(answered(HEX, "to_hex", "to_hex(906609)"), ok("dd571"));
            assert_eq!(marks_and_checks(&integer_clif(HEX, "to_hex")), (0, 0));
            assert_eq!(answered(HEX_REBOUND, "to_hex", "to_hex(906609)"), ok("dd571x"));
            assert_eq!(marks_and_checks(&integer_clif(HEX_REBOUND, "to_hex")), (1, 1));
            assert_eq!(answered(HEX_PAST, "to_hex", "to_hex(16)"), Err("index 16 out of bounds (len 16)".to_string()));
            assert_eq!(marks_and_checks(&integer_clif(HEX_PAST, "to_hex")), (0, 1));
        }

        const HEX_HELD: &str = "fn to_hex(n) {\n    let digits = \"0123456789abcdef\"\n    let x = n\n    let out = \"\"\n    while (x > 0) {\n        let c = digits[x % 16]\n        out = c + out\n        x = floor(x / 16)\n    }\n    return out\n}";

        fn letters_read() -> i64 {
            crate::decomposer::strrt::letters_read() as i64
        }

        #[test]
        fn a_character_of_plain_text_put_in_front_is_read_as_its_byte_and_one_held_first_is_a_letter() {
            assert_eq!(counted_in_floats(HEX, "to_hex", "to_hex(906609)", letters_read), (ok("dd571"), 0));
            assert_eq!(counted_in_floats(HEX_HELD, "to_hex", "to_hex(906609)", letters_read), (ok("dd571"), 5));
        }

        const STEADY: &str = "fn pick(seq, n) {\n    let out = \"\"\n    let i = 0\n    while (i < n) {\n        out = out + seq[i % 2]\n        i = i + 1\n    }\n    return out\n}\nfn moving(seq, n) {\n    let out = \"\"\n    let i = 0\n    while (i < n) {\n        out = out + seq[i % 2]\n        seq = seq + \"\"\n        i = i + 1\n    }\n    return out\n}\nfn wide(n) {\n    return pick(\"aé\", n) + moving(\"ab\", n)\n}";
        const REMAINDERS: &str = "fn build(seq, n) {\n    let out = \"\"\n    let i = 0\n    while (i < n) {\n        out = out + seq[i % len(seq)]\n        i = i + 1\n    }\n    return out\n}\nfn back(seq, n) {\n    let out = \"\"\n    let i = 0\n    while (i < n) {\n        out = out + seq[(i - 3) % len(seq)]\n        i = i + 1\n    }\n    return out\n}\nfn caller(n) {\n    return build(\"abc\", n) + back(\"abc\", n)\n}";

        fn float_clif(src: &str, function: &str) -> String {
            let text = Decomposer::disassemble(parse_program(src).unwrap(), Limits::default()).unwrap();
            let heading = format!("== {function} clif ==");
            let start = text.find(&heading).expect("the float lowering's CLIF is shown");
            let section = &text[start + heading.len()..];
            section[..section.find("\n== ").unwrap_or(section.len())].to_string()
        }

        fn marks(clif: &str) -> (usize, usize, usize) {
            let lengths = clif.lines().filter(|line| line.contains("load.i64") && line.trim_end().ends_with("+8")).count();
            (clif.matches(" readonly ").count(), clif.matches("fcvt_to_sint").count(), lengths)
        }

        #[test]
        fn a_string_the_body_never_assigns_reads_its_ascii_mark_once_and_its_index_as_a_whole_number() {
            assert_eq!(answered(STEADY, "wide", "wide(5)"), ok("aéaéaababa"));
            assert_eq!(marks(&integer_clif(STEADY, "pick<Str,Num>")), (1, 0, 4));
            assert_eq!(marks(&float_clif(STEADY, "pick<Str,Num>")), (1, 1, 4));
            assert_eq!(marks(&integer_clif(STEADY, "moving<Str,Num>")), (0, 0, 5));
        }

        #[test]
        fn a_remainder_of_a_count_that_is_not_negative_is_read_without_counting_from_the_end() {
            assert_eq!(answered(REMAINDERS, "caller", "caller(7)"), ok("abcabcaabcabca"));
            assert_eq!(integer_clif(REMAINDERS, "build<Str,Num>").matches(" select").count(), 2);
            assert_eq!(integer_clif(REMAINDERS, "back<Str,Num>").matches(" select").count(), 3);
        }

        #[test]
        fn a_string_in_a_pair_is_held_by_it_and_read_back_out() {
            assert_eq!(answered(PAIRED, "caller", "caller(3)"), ok("zzz3"));
        }

        #[test]
        fn a_string_carried_across_an_overflow_keeps_growing() {
            assert_eq!(answered(CUT, "label", "label(2)"), ok("xyy1000000"));
            assert_eq!(answered(CUT, "label", "label(7)"), ok("xyyyyyyy1000000000000000000000"));
        }

        const TAG: &str = "fn tag(s, n) {\n    return s + (n % 3)\n}";
        const SLOTS: &str = "fn slots(t, n) {\n    return t[0] + (t[1] % n)\n}";

        #[test]
        fn a_string_from_a_document_line_runs_typed_and_a_fraction_the_remainder_needs_whole_does_not() {
            assert_eq!(served_in_floats(TAG, "tag(\"x\", 7)"), (ok("x1"), 1, 0));
            assert_eq!(served_in_floats(TAG, "tag(\"x\", 7.5)"), (ok("x1.5"), 1, 1));
        }

        #[test]
        fn text_in_an_array_from_a_document_line_is_not_asked_to_be_whole_and_a_fraction_beside_it_is() {
            assert_eq!(served_in_floats(SLOTS, "slots([\"x\", 7], 3)"), (ok("x1"), 1, 0));
            assert_eq!(served_in_floats(SLOTS, "slots([\"x\", 7.5], 3)"), (ok("x1.5"), 1, 1));
        }

        fn integer_runs(src: &str, variant: &str, call: &str) -> (Result<String, String>, u32) {
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            let out = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            assert_eq!(out, interpreted(src, call), "{call} answers as the interpreter does");
            (out, jit.whole_runs(variant))
        }

        #[test]
        fn a_string_from_a_document_line_reaches_the_integer_lowering_and_a_fraction_beside_it_does_not() {
            assert_eq!(integer_runs(TAG, "tag<Str,Num>", "tag(\"x\", 7)"), (ok("x1"), 1));
            assert_eq!(integer_runs(TAG, "tag<Str,Num>", "tag(\"x\", 7.5)"), (ok("x1.5"), 0));
        }
    }

    mod whole_numbers {
        use super::*;

        const POWER: &str = "fn power(n) {\n    let x = 1\n    let i = 0\n    while (i < n) {\n        x = x * 3\n        i = i + 1\n    }\n    return x\n}";

        fn through_jit(src: &str, call: &str) -> (String, Rc<Decomposer>, Interpreter) {
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            let shown = interp.eval(call).expect("the call runs").display();
            (shown, jit, interp)
        }

        fn shown(src: &str, call: &str) -> String {
            through_jit(src, call).0
        }

        fn floats(src: &str) -> String {
            format!("enable f64\n{src}")
        }

        fn float_power(n: u32) -> f64 {
            (0..n).fold(1.0, |x, _| x * 3.0)
        }

        #[test]
        fn a_whole_function_runs_its_integer_lowering() {
            let (_, jit, _) = through_jit(POWER, "power(5)");
            assert_eq!(jit.whole_runs("power"), 1);
            let halves = "fn halves(x) {\n    x = x * 0.5\n    return x\n}";
            let (_, jit, _) = through_jit(halves, "halves(5)");
            assert_eq!(jit.whole_runs("halves"), 0);
        }

        #[test]
        fn enable_f64_keeps_every_call_on_the_float_lowering() {
            let (shown, jit, _) = through_jit(&floats(POWER), "power(36)");
            assert_eq!(jit.whole_runs("power"), 0);
            assert_eq!(shown, Value::Number(float_power(36)).display());
            let (shown, jit, _) = through_jit(POWER, "power(36)");
            assert_eq!(jit.whole_runs("power"), 1);
            assert_eq!(shown, 3u128.pow(36).to_string());
        }

        #[test]
        fn a_function_kept_on_the_float_lowering_moves_to_its_integer_lowering_once_a_whole_value_passes_two_to_the_fifty_third() {
            let src = "fn wrap(n) {\n    return (n * n) % 1000\n}";
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            jit.keep_float("wrap");
            assert_eq!(interp.eval("wrap(31)").expect("the call runs").display(), "961");
            assert_eq!(jit.kept_whole("wrap"), Some(false));
            assert_eq!(interp.eval("wrap(94906267)").expect("the call runs").display(), "289");
            assert_eq!(jit.kept_whole("wrap"), Some(true));
            assert_eq!(shown(&floats(src), "wrap(94906267)"), "288");
        }

        #[test]
        fn a_trial_whose_float_run_passes_two_to_the_fifty_third_keeps_the_integer_lowering() {
            let src = "fn sq(n) {\n    return n * n\n}";
            let (shown, jit, _) = through_jit(src, "sq(1073741824)");
            assert_eq!(shown, "1152921504606846976");
            assert_eq!(jit.kept_whole("sq"), Some(true));
            let (_, jit, _) = through_jit(src, "sq(3)");
            assert_eq!(jit.kept_whole("sq"), None);
        }

        #[test]
        fn a_whole_result_up_to_two_to_the_fifty_third_is_a_number_and_past_it_a_bignum() {
            assert_eq!(shown(POWER, "power(33) is bigint"), "false");
            assert_eq!(shown(POWER, "power(34) is bigint"), "true");
            assert_eq!(shown(POWER, "power(34)"), 3u128.pow(34).to_string());
        }

        #[test]
        fn past_two_to_the_sixty_third_a_value_moves_into_two_slots() {
            assert_eq!(shown(POWER, "power(45)"), 3u128.pow(45).to_string());
            assert_eq!(shown(&floats(POWER), "power(45)"), Value::Number(float_power(45)).display());
        }

        #[test]
        fn past_two_slots_a_value_becomes_a_bignum_and_switches_nothing_on() {
            let (shown, _, mut interp) = through_jit(POWER, "power(100)");
            assert_eq!(shown, "515377520732011331036461129765621272702107522001");
            assert_eq!(interp.eval("0.1 + 0.2").expect("the sum runs").display(), "0.3");
            let (_, _, mut interp) = through_jit(&format!("enable bignum\n{POWER}"), "power(100)");
            assert_eq!(interp.eval("0.1 + 0.2").expect("the sum runs").display(), "3/10");
        }

        #[test]
        fn a_square_past_the_end_moves_into_two_slots() {
            let src = "fn square(n) {\n    return (n * n) % 1000\n}";
            assert_eq!(shown(src, "square(3037000499)"), (3037000499u128.pow(2) % 1000).to_string());
            assert_eq!(shown(src, "square(3037000500)"), (3037000500u128.pow(2) % 1000).to_string());
            assert_eq!(shown(src, "square(-3037000500)"), (3037000500u128.pow(2) % 1000).to_string());
        }

        #[test]
        fn a_negative_multiplier_past_the_end_moves_into_two_slots() {
            let src = "fn flip(n) {\n    let x = 1\n    let i = 0\n    while (i < n) {\n        x = x * -3\n        i = i + 1\n    }\n    return x % 1000\n}";
            assert_eq!(shown(src, "flip(45)"), format!("-{}", 3u128.pow(45) % 1000));
            assert_eq!(shown(src, "flip(36)"), (3u128.pow(36) % 1000).to_string());
        }

        #[test]
        fn a_constant_step_past_either_end_moves_into_two_slots() {
            let top = "1073741824 * 1073741824 * 4 - 1 + 1073741824 * 1073741824 * 4";
            let up = format!("fn up(n) {{\n    let x = {top}\n    return (x + 1) % 1000\n}}");
            assert_eq!(shown(&up, "up(0)"), ((1u128 << 63) % 1000).to_string());
            let inside = format!("fn inside(n) {{\n    let x = {top}\n    return (x - 1) % 1000\n}}");
            assert_eq!(shown(&inside, "inside(0)"), (((1u128 << 63) - 2) % 1000).to_string());
            let down = format!("fn down(n) {{\n    let y = 0 - ({top}) - 1\n    return (y - 1) % 1000\n}}");
            assert_eq!(shown(&down, "down(0)"), format!("-{}", ((1u128 << 63) + 1) % 1000));
        }

        #[test]
        fn an_overflow_in_the_arm_not_taken_leaves_the_taken_arm_its_answer() {
            let src = "fn step(k) {\n    let x = 1073741824 * 1073741824 * 4 + k\n    if (x % 2 == 0) { x = x / 2 } else { x = 3 * x + 1 }\n    return x % 1000\n}";
            assert_eq!(shown(src, "step(0)"), ((1u128 << 61) % 1000).to_string());
            assert_eq!(shown(src, "step(1)"), ((3 * ((1u128 << 62) + 1) + 1) % 1000).to_string());
        }

        #[test]
        fn a_result_too_wide_for_its_caller_carries_over_without_a_second_call() {
            let src = format!("{POWER}\nfn last_digits(n) {{\n    return power(n) % 1000\n}}");
            assert_eq!(shown(&src, "last_digits(45)"), (3u128.pow(45) % 1000).to_string());
            assert_eq!(shown(&src, "last_digits(100)"), "1");
            assert_eq!(interpreted(&floats(&src), "last_digits(45)"), Ok(Value::Number(float_power(45) % 1000.0).display()));
        }

        #[test]
        fn a_range_loop_cut_by_an_overflow_finishes_its_rounds_and_restores_its_variable() {
            let src = "fn grow(n) {\n    let i = 7\n    let x = 1\n    for i in 0..n {\n        x = x * 3\n    }\n    return x % 1000 + i\n}";
            assert_eq!(shown(src, "grow(45)"), (3u128.pow(45) % 1000 + 7).to_string());
            assert_eq!(interpreted(&floats(src), "grow(45)"), Ok(Value::Number(float_power(45) % 1000.0 + 7.0).display()));
        }

        #[test]
        fn an_array_loop_cut_by_an_overflow_finishes_its_items() {
            let src = "fn grow(n) {\n    let x = 1\n    for k in [1, 2, 3] {\n        let j = 0\n        while (j < n) {\n            x = x * 3\n            j = j + 1\n        }\n    }\n    return x % 1000\n}";
            assert_eq!(shown(src, "grow(15)"), (3u128.pow(45) % 1000).to_string());
            assert_eq!(interpreted(&floats(src), "grow(15)"), Ok(Value::Number(float_power(45) % 1000.0).display()));
        }

        #[test]
        fn a_division_under_its_remainder_test_stays_whole_and_a_bare_one_does_not() {
            let halve = "fn halve(x) {\n    if (x % 2 == 0) { x = x / 2 }\n    return x\n}";
            assert_eq!(shown(halve, "halve(6)"), "3");
            assert_eq!(shown(halve, "halve(7)"), "7");
            assert_eq!(shown("fn half(x) {\n    return x / 2\n}", "half(7)"), "3.5");
        }

        #[test]
        fn a_remainder_by_zero_is_never_a_multiple() {
            let src = "fn divides(n, d) {\n    if (n % d == 0) { return 1 }\n    return 0\n}";
            assert_eq!(shown(src, "divides(6, 0)"), "0");
            assert_eq!(shown(src, "divides(6, 3)"), "1");
        }

        #[test]
        fn a_remainder_that_is_not_zero_is_told_apart_from_one_that_is() {
            let by_variable = "fn odd(n, d) {\n    if (n % d != 0) { return 1 }\n    return 0\n}";
            assert_eq!(shown(by_variable, "odd(7, 2)"), "1");
            assert_eq!(shown(by_variable, "odd(8, 2)"), "0");
            assert_eq!(shown(by_variable, "odd(8, 0)"), "1");
            let by_literal = "fn odd(n) {\n    if (n % 3 != 0) { return 1 }\n    return 0\n}";
            assert_eq!(shown(by_literal, "odd(7)"), "1");
            assert_eq!(shown(by_literal, "odd(9)"), "0");
        }

        #[test]
        fn floor_division_rounds_toward_negative_infinity() {
            let src = "fn quarter(a) {\n    return floor(a / 4)\n}";
            assert_eq!(shown(src, "quarter(-7)"), "-2");
            assert_eq!(shown(src, "quarter(7)"), "1");
            let against = "fn against(a) {\n    return floor(a / -4)\n}";
            assert_eq!(shown(against, "against(7)"), "-2");
            assert_eq!(shown(against, "against(-7)"), "1");
        }

        #[test]
        fn ceiling_division_rounds_toward_positive_infinity() {
            let src = "fn quarter(a) {\n    return ceil(a / 4)\n}";
            assert_eq!(shown(src, "quarter(-7)"), "-1");
            assert_eq!(shown(src, "quarter(7)"), "2");
            let against = "fn against(a) {\n    return ceil(a / -4)\n}";
            assert_eq!(shown(against, "against(7)"), "-1");
            assert_eq!(shown(against, "against(-7)"), "2");
        }

        #[test]
        fn collatz_matches_the_interpreter() {
            let src = "fn collatz_len(n) {\n    let x = n\n    let c = 1\n    while (x > 1) {\n        if (x % 2 == 0) { x = x / 2 }\n        else { x = 3 * x + 1 }\n        c = c + 1\n    }\n    return c\n}\nfn longest(limit) {\n    let best = 0\n    let best_n = 0\n    let i = 1\n    while (i < limit) {\n        let c = collatz_len(i)\n        if (c > best) {\n            best = c\n            best_n = i\n        }\n        i = i + 1\n    }\n    return best_n\n}";
            let (shown, jit, _) = through_jit(src, "longest(3000)");
            assert_eq!(Ok(shown), interpreted(src, "longest(3000)"));
            assert_eq!(jit.whole_runs("longest"), 1);
        }
    }

    mod dynamic_values {
        use super::*;

        fn one(n: f64) -> Value {
            Value::Array(vec![Value::Number(n)])
        }

        #[test]
        fn a_body_the_typed_tier_cannot_lower_is_served_on_dynamic_values() {
            let method = "fn size(xs) {\n    return xs.len()\n}";
            assert_eq!(served(method, "size([1, 2, 3])"), (Ok("3".to_string()), 1));
            let unlowered = "fn twice(xs) {\n    fn each() {\n        return xs.len() * 2\n    }\n    return each()\n}";
            assert_eq!(served(unlowered, "twice([1, 2])"), (Ok("4".to_string()), 0));
        }

        #[test]
        fn a_free_name_reads_the_interpreters_binding() {
            let global = "let k = 10\nfn f(xs) {\n    return xs.len() + k\n}";
            assert_eq!(served(global, "f([1])"), (Ok("11".to_string()), 1));
            let missing = "fn f(xs) {\n    return xs.len() + k\n}";
            assert_eq!(served(missing, "f([1])"), (Err("undefined variable 'k'".to_string()), 1));
        }

        #[test]
        fn a_local_bound_on_one_branch_reads_the_interpreters_binding_on_the_other() {
            let src = "let y = 1\nfn f(c) {\n    if (c.len() > 0) {\n        let y = 2\n    }\n    return y\n}";
            assert_eq!(served(src, "f([1])"), (Ok("2".to_string()), 1));
            assert_eq!(served(src, "f([])"), (Ok("1".to_string()), 1));
        }

        #[test]
        fn a_loop_ending_the_body_gives_its_last_iteration() {
            let src = "fn f(xs) {\n    for x in xs {\n        x.len()\n    }\n}";
            assert_eq!(served(src, "f([[1], [1, 2]])"), (Ok("2".to_string()), 1));
            assert_eq!(served(src, "f([])"), (interpreted(src, "f([])"), 1));
        }

        #[test]
        fn the_loop_variable_gets_its_old_value_back_and_other_variables_keep_theirs() {
            let restored = "fn f(xs) {\n    let x = \"before\"\n    for x in xs {\n        x.len()\n    }\n    return x\n}";
            assert_eq!(served(restored, "f([[1]])"), (Ok("before".to_string()), 1));
            let kept = "fn f(xs) {\n    let y = \"before\"\n    for x in xs {\n        y = x.len()\n    }\n    return y\n}";
            assert_eq!(served(kept, "f([[1]])"), (Ok("1".to_string()), 1));
        }

        #[test]
        fn assignment_applies_the_declared_type() {
            let typed = "fn f(xs) {\n    let n: int = xs.len()\n    n = 2.5\n    return n\n}";
            let refused = Err("cannot assign 2.5 to 'n' (declared int); value left unchanged".to_string());
            assert_eq!(interpreted(typed, "f([1])"), refused);
            assert_eq!(served(typed, "f([1])"), (refused, 1));
            let untyped = "fn f(xs) {\n    let n = xs.len()\n    n = 2.5\n    return n\n}";
            assert_eq!(served(untyped, "f([1])"), (Ok("2.5".to_string()), 1));
        }

        #[test]
        fn assignment_to_a_name_bound_outside_applies_its_declared_type() {
            let typed = "let n: int = 1\nfn f(xs) {\n    n = xs.len() + 0.5\n    return n\n}";
            let refused = Err("cannot assign 1.5 to 'n' (declared int); value left unchanged".to_string());
            assert_eq!(interpreted(typed, "f([1])"), refused);
            assert_eq!(served(typed, "f([1])"), (refused, 1));
            let untyped = "let n = 1\nfn f(xs) {\n    n = xs.len() + 0.5\n    return n\n}";
            assert_eq!(served(untyped, "f([1])"), (Ok("1.5".to_string()), 1));
        }

        #[test]
        fn a_failing_operation_raises_the_interpreters_error() {
            let src = "fn f(x) {\n    return x.y\n}";
            let want = Err("cannot read field 'y' on number".to_string());
            assert_eq!(interpreted(src, "f(1)"), want);
            assert_eq!(served(src, "f(1)"), (want, 1));
            assert_eq!(served(src, "f({y: 2})"), (Ok("2".to_string()), 1));
        }

        const DEEP_DYNAMIC: &str = "fn deep(n) {\n    if (n == 0) {\n        return 0\n    }\n    return deep(n - 1).abs() + 1\n}";

        #[test]
        fn a_depth_limit_holds_across_calls_through_the_interpreter() {
            let want = Err("maximum call depth exceeded".to_string());
            assert_eq!(interpreted_with(DEEP_DYNAMIC, "deep(100)", TIGHT), want);
            assert_eq!(compiled_with(DEEP_DYNAMIC, "deep", &[Value::Number(100.0)], TIGHT), Some(want));
            assert_eq!(compiled_with(DEEP_DYNAMIC, "deep", &[Value::Number(10.0)], TIGHT), Some(Ok("10".to_string())));
        }

        #[test]
        fn a_runaway_loop_stops_at_the_configured_limit() {
            let src = "fn spin(xs) {\n    while (xs.len() > 0) {\n        xs = xs\n    }\n    return 0\n}";
            let want = Err("loop exceeded 10 iterations".to_string());
            assert_eq!(interpreted_with(src, "spin([1])", TIGHT), want);
            assert_eq!(compiled_with(src, "spin", &[one(1.0)], TIGHT), Some(want));
            assert_eq!(compiled_with(src, "spin", &[Value::Array(Vec::new())], TIGHT), Some(Ok("0".to_string())));
        }

        #[test]
        fn every_value_a_call_makes_is_released() {
            let failing = "fn f(xs) {\n    let total = 0\n    for x in xs {\n        total = total + x.abs()\n    }\n    return [total + 0, xs[5]]\n}";
            let early = "fn f(xs) {\n    for x in xs {\n        if (x.len() > 1) {\n            return x\n        }\n    }\n    return []\n}";
            let before = super::super::super::dynrt::outstanding();
            let pair = Value::Array(vec![Value::Number(1.0), Value::Number(-2.0)]);
            assert_eq!(compiled(failing, "f", &[pair]), Some(Err("index 5 out of bounds (len 2)".to_string())));
            assert_eq!(super::super::super::dynrt::outstanding(), before);
            let nested = Value::Array(vec![one(1.0), Value::Array(vec![Value::Number(1.0), Value::Number(2.0)])]);
            assert_eq!(compiled(early, "f", &[nested]), Some(Ok("[1, 2]".to_string())));
            assert_eq!(super::super::super::dynrt::outstanding(), before);
            let refused = "fn f(xs) {\n    let ys = [1]\n    ys[\"a\"] = [xs.len()]\n    return ys\n}";
            assert_eq!(compiled(refused, "f", &[one(1.0)]), Some(Err("index must be a number, got str".to_string())));
            assert_eq!(super::super::super::dynrt::outstanding(), before);
            let past = "fn f(xs) {\n    let ys = [1]\n    ys[5] = [xs.len()]\n    return ys\n}";
            assert_eq!(compiled(past, "f", &[one(1.0)]), Some(Err("index 5 out of bounds (len 1)".to_string())));
            assert_eq!(super::super::super::dynrt::outstanding(), before);
        }

        #[test]
        fn a_typed_function_given_values_it_cannot_take_runs_its_dynamic_build() {
            let src = "fn twice(n) {\n    return n + n\n}\nfn f(xs) {\n    return twice([xs.len(), \"a\"])\n}";
            assert_eq!(served(src, "twice(4)"), (Ok("8".to_string()), 1));
            assert_eq!(served(src, "twice([1, \"a\"])"), (interpreted(src, "twice([1, \"a\"])"), 1));
            assert_eq!(served(src, "f([1])"), (interpreted(src, "f([1])"), 2));
        }

        #[test]
        fn the_count_sees_a_value_still_held() {
            use super::super::super::dynrt::{boxed, outstanding, unboxed};
            let before = outstanding();
            let held = boxed(Value::Number(1.0));
            assert_eq!(outstanding(), before + 1);
            drop(unboxed(held));
            assert_eq!(outstanding(), before);
        }

        mod statements {
            use super::*;

            fn session(src: &str, calls: &[&str]) -> (Vec<Result<String, String>>, u32) {
                let mut interp = Interpreter::new();
                interp.register_table("b", vec![vec!["0".into()]]);
                interp.exec(src).unwrap();
                let count = counting::count_dispatch(&mut interp, Rc::new(build(src).unwrap()));
                let outs = calls
                    .iter()
                    .map(|c| interp.eval(c).map(|v| v.display()).map_err(|e| e.to_string()))
                    .collect();
                (outs, count.get())
            }

            fn reference(src: &str, calls: &[&str]) -> Vec<Result<String, String>> {
                let mut interp = Interpreter::new();
                interp.register_table("b", vec![vec!["0".into()]]);
                interp.exec(src).unwrap();
                calls.iter().map(|c| interp.eval(c).map(|v| v.display()).map_err(|e| e.to_string())).collect()
            }

            fn ok(s: &str) -> Result<String, String> {
                Ok(s.to_string())
            }

            fn err(s: &str) -> Result<String, String> {
                Err(s.to_string())
            }

            #[test]
            fn an_element_of_a_local_array_is_assigned_in_place() {
                let src = "fn f(xs) {\n    let ys = [xs.len(), 0, 0]\n    ys[1] = 5\n    return ys\n}";
                assert_eq!(session(src, &["f([1])"]), (vec![ok("[1, 5, 0]")], 1));
                let past = "fn f(xs) {\n    let ys = [xs.len(), 0, 0]\n    ys[3] = 5\n    return ys\n}";
                assert_eq!(session(past, &["f([1])"]), (vec![err("index 3 out of bounds (len 3)")], 1));
            }

            #[test]
            fn a_negative_index_writes_counting_from_the_end() {
                let src = "fn f(xs) {\n    let ys = [xs.len(), 0, 0]\n    ys[-1] = 5\n    return ys\n}";
                assert_eq!(session(src, &["f([1])"]), (vec![ok("[1, 0, 5]")], 1));
                let past = "fn f(xs) {\n    let ys = [xs.len(), 0, 0]\n    ys[-4] = 5\n    return ys\n}";
                assert_eq!(session(past, &["f([1])"]), (vec![err("index -4 out of bounds (len 3)")], 1));
            }

            #[test]
            fn a_nested_element_is_assigned_and_a_non_number_index_is_refused() {
                let src = "fn f(xs) {\n    let grid = [[1, 2], [3, 4]]\n    grid[1][0] = xs.len()\n    return grid\n}";
                assert_eq!(session(src, &["f([1, 1, 1, 1, 1, 1, 1, 1, 1])"]), (vec![ok("[[1, 2], [9, 4]]")], 1));
                let named = "fn f(xs) {\n    let ys = [1]\n    ys[\"a\"] = xs.len()\n    return ys\n}";
                let calls = ["f([1])"];
                assert_eq!(session(named, &calls), (reference(named, &calls), 1));
                assert_eq!(reference(named, &calls), vec![err("index must be a number, got str")]);
            }

            #[test]
            fn an_element_of_a_variable_bound_outside_changes_only_inside_the_call() {
                let src = "let g = [1, 2]\nfn f(xs) {\n    g[0] = xs.len()\n    return g\n}";
                let calls = ["f([7, 8, 9])", "g"];
                assert_eq!(session(src, &calls), (vec![ok("[3, 2]"), ok("[1, 2]")], 1));
                let missing = "fn f(xs) {\n    h[0] = xs.len()\n    return h\n}";
                assert_eq!(session(missing, &["f([1])"]), (vec![err("variable 'h' not defined")], 1));
            }

            #[test]
            fn a_field_of_a_local_struct_is_assigned() {
                let src = "fn f(xs) {\n    let p = {x: 1}\n    p.x = xs.len()\n    return p.x\n}";
                assert_eq!(session(src, &["f([1, 2])"]), (vec![ok("2")], 1));
                let number = "fn f(xs) {\n    let p = 1\n    p.x = xs.len()\n    return p\n}";
                assert_eq!(session(number, &["f([1])"]), (vec![err("cannot assign field 'x' on number")], 1));
            }

            #[test]
            fn a_cell_is_written() {
                let src = "fn put(xs) {\n    @b:A1 = xs.len()\n}";
                assert_eq!(session(src, &["put([1, 2, 3])", "@b:A1"]), (vec![ok(""), ok("3")], 1));
                let nowhere = "fn put(xs) {\n    @nope:A1 = xs.len()\n}";
                let calls = ["put([1])", "@nope:A1"];
                assert_eq!(session(nowhere, &calls), (vec![ok(""), err("cell ref with no table")], 1));
                assert_eq!(reference(nowhere, &calls), vec![ok(""), err("cell ref with no table")]);
            }

            #[test]
            fn a_use_inside_a_function_takes_effect() {
                let src = "fn f(xs) {\n    enable SI\n    return xs.len() * km\n}";
                let calls = ["f([1, 2])"];
                assert_eq!(session(src, &calls), (reference(src, &calls), 1));
                let without = "fn f(xs) {\n    return xs.len() * km\n}";
                assert_eq!(session(without, &calls), (vec![err("undefined variable 'km'")], 1));
            }

            #[test]
            fn a_solve_definition_inside_a_function_leaves_the_callers_variable_alone() {
                let src = "let inv = 7\nfn square(x) {\n    fn sq() {\n        return x * x\n    }\n    return sq()\n}\nfn f(xs) {\n    let inv = solve!(x, square)\n    return inv(xs.len())\n}";
                let calls = ["f([1, 1, 1, 1])", "inv"];
                let (outs, served) = session(src, &calls);
                assert_eq!(outs, reference(src, &calls));
                assert_eq!(outs[1], ok("7"));
                assert_eq!(served, 1);
                let before = "fn square(x) {\n    return x * x\n}\nfn f(xs) {\n    let r = inv(xs.len())\n    let inv = solve!(x, square)\n    return r\n}";
                assert_eq!(session(before, &["f([1])"]), (vec![err("undefined function 'inv'")], 1));
            }

            #[test]
            fn a_nested_fn_is_defined_unless_it_names_a_local_of_its_maker() {
                let apart = "fn outer(xs) {\n    fn twice(v) {\n        return v * 2\n    }\n    return twice(xs.len())\n}";
                assert_eq!(session(apart, &["outer([1, 2])"]), (vec![ok("4")], 1));
                let sharing = "fn outer(xs) {\n    fn twice() {\n        return xs.len() * 2\n    }\n    return twice()\n}";
                assert_eq!(session(sharing, &["outer([1, 2])"]), (vec![ok("4")], 0));
            }

            #[test]
            fn a_complex_binding_reads_i_as_the_imaginary_unit_with_exact_numbers() {
                let exact = "enable bignum\nfn f(xs) {\n    let z: complex = xs.len() + 2 * i\n    return z\n}";
                let calls = ["f([1])"];
                let (outs, served) = session(exact, &calls);
                assert_eq!((outs.clone(), served), (reference(exact, &calls), 1));
                let floats = "fn f(xs) {\n    let z: complex = xs.len() + 2 * i\n    return z\n}";
                assert_eq!(session(floats, &calls), (vec![err("undefined variable 'i'")], 1));
                assert_eq!(outs, vec![ok("1+2i")]);
            }

            #[test]
            fn a_nested_fn_redefining_a_compiled_function_replaces_it() {
                let src = "fn helper() {\n    return 1\n}\nfn setup(xs) {\n    fn helper() {\n        return 2\n    }\n    return xs.len()\n}";
                let calls = ["helper()", "setup([1])", "helper()"];
                assert_eq!(session(src, &calls), (vec![ok("1"), ok("1"), ok("2")], 2));
                assert_eq!(reference(src, &calls), vec![ok("1"), ok("1"), ok("2")]);
            }

            #[test]
            fn a_local_holding_a_function_is_called() {
                let src = "fn f(xs) {\n    let g = len\n    return g(xs)\n}";
                assert_eq!(session(src, &["f([1, 2, 3])"]), (vec![ok("3")], 1));
                let number = "fn f(xs) {\n    let g = 5\n    return g(xs)\n}";
                let calls = ["f([1])"];
                assert_eq!(session(number, &calls), (reference(number, &calls), 1));
                assert_eq!(reference(number, &calls), vec![err("undefined function 'g'")]);
            }
        }

        mod shapes {
            use super::*;

            #[test]
            fn a_typed_parameter_converts_its_argument_or_refuses_it() {
                let src = "fn f(x: int) {\n    return x * 2\n}";
                assert_eq!(served(src, "f(3)"), (Ok("6".to_string()), 1));
                let refused = Err("f(): parameter 'x': cannot coerce number 2.5 to int".to_string());
                assert_eq!(interpreted(src, "f(2.5)"), refused);
                assert_eq!(served(src, "f(2.5)"), (refused, 1));
            }

            #[test]
            fn a_typed_parameter_keeps_its_type_for_assignment() {
                let src = "fn f(x: int) {\n    x = x + 0.5\n    return x\n}";
                let refused = Err("cannot assign 3.5 to 'x' (declared int); value left unchanged".to_string());
                assert_eq!(interpreted(src, "f(3)"), refused);
                assert_eq!(served(src, "f(3)"), (refused, 1));
                let untyped = "fn f(x) {\n    x = x + 0.5\n    return x\n}";
                assert_eq!(served(untyped, "f(3)"), (Ok("3.5".to_string()), 1));
            }

            #[test]
            fn a_declared_return_converts_the_result_or_refuses_it() {
                let src = "fn half(xs) -> int {\n    return xs.len() / 2\n}";
                assert_eq!(served(src, "half([1, 2])"), (Ok("1".to_string()), 1));
                let refused = Err("half() return: cannot coerce number 1.5 to int".to_string());
                assert_eq!(interpreted(src, "half([1, 2, 3])"), refused);
                assert_eq!(served(src, "half([1, 2, 3])"), (refused, 1));
            }

            const NESTED_CALLS: &str = "fn inner(xs) {\n    return xs.len()\n}\nfn outer(xs) {\n    return inner(xs) + inner(xs)\n}";

            #[test]
            fn a_compiled_callee_is_called_directly() {
                assert_eq!(served(NESTED_CALLS, "outer([1, 2])"), (Ok("4".to_string()), 1));
                let typed = "fn inner(x) {\n    return x * 2\n}\nfn outer(xs) {\n    return inner(xs.len()) + inner(xs.len())\n}";
                assert_eq!(served(typed, "outer([1, 2])"), (Ok("8".to_string()), 3));
            }

            #[test]
            fn a_host_builtin_of_the_same_name_still_wins() {
                let shadowed = |interp: &mut Interpreter| {
                    interp.register_builtin("inner", |_, _| Ok(Value::Number(100.0)));
                };
                let mut plain = Interpreter::new();
                plain.exec(NESTED_CALLS).unwrap();
                shadowed(&mut plain);
                assert_eq!(plain.eval("outer([1, 2])").unwrap().display(), "200");
                let mut fast = Interpreter::new();
                fast.exec(NESTED_CALLS).unwrap();
                shadowed(&mut fast);
                let count = counting::count_dispatch(&mut fast, Rc::new(build(NESTED_CALLS).unwrap()));
                assert_eq!((fast.eval("outer([1, 2])").unwrap().display(), count.get()), ("200".to_string(), 1));
            }

            #[test]
            fn a_redefined_callee_is_called_as_redefined() {
                let mut interp = Interpreter::new();
                interp.exec(NESTED_CALLS).unwrap();
                let count = counting::count_dispatch(&mut interp, Rc::new(build(NESTED_CALLS).unwrap()));
                interp.exec("fn inner(xs) {\n    return xs.len() * 10\n}").unwrap();
                assert_eq!((interp.eval("outer([1, 2])").unwrap().display(), count.get()), ("40".to_string(), 1));
            }

            #[test]
            fn a_failing_direct_callee_fails_its_caller_and_releases_everything() {
                let src = "fn inner(xs) {\n    return xs[9]\n}\nfn outer(xs) {\n    return [xs.len(), inner(xs)]\n}";
                let before = super::super::super::super::dynrt::outstanding();
                let want = Some(Err("index 9 out of bounds (len 1)".to_string()));
                assert_eq!(compiled(src, "outer", &[one(1.0)]), want);
                assert_eq!(super::super::super::super::dynrt::outstanding(), before);
                assert_eq!(interpreted(src, "outer([1])"), Err("index 9 out of bounds (len 1)".to_string()));
            }

            #[test]
            fn a_refused_annotation_releases_every_value() {
                let src = "fn f(a, b: int, c) -> int {\n    return [a, c]\n}";
                let before = super::super::super::super::dynrt::outstanding();
                let args = [one(1.0), Value::Number(2.5), one(3.0)];
                let refused = Some(Err("f(): parameter 'b': cannot coerce number 2.5 to int".to_string()));
                assert_eq!(compiled(src, "f", &args), refused);
                assert_eq!(super::super::super::super::dynrt::outstanding(), before);
                let args = [one(1.0), Value::Number(2.0), one(3.0)];
                assert_eq!(compiled(src, "f", &args), Some(interpreted(src, "f([1], 2, [3])")));
                assert_eq!(super::super::super::super::dynrt::outstanding(), before);
            }
        }

        mod methods {
            use super::*;

            const VEC2: &str = "impl Vec2 {\n    fn new(x, y) {\n        return {__type: \"Vec2\", x: x, y: y}\n    }\n    fn length(self) {\n        return sqrt(self.x^2 + self.y^2)\n    }\n}\n";

            #[test]
            fn an_impl_method_body_runs_compiled() {
                let src = format!("{VEC2}fn f(xs) {{\n    return Vec2::new(3, xs.len()).length()\n}}");
                assert_eq!(served(&src, "f([1, 2, 3, 4])"), (Ok("5".to_string()), 3));
                let unlowered = "impl Vec2 {\n    fn new(x, y) {\n        return {__type: \"Vec2\", x: x, y: y}\n    }\n    fn length(self) {\n        fn size() {\n            return sqrt(self.x^2 + self.y^2)\n        }\n        return size()\n    }\n}\nfn f(xs) {\n    return Vec2::new(3, xs.len()).length()\n}";
                assert_eq!(served(unlowered, "f([1, 2, 3, 4])"), (Ok("5".to_string()), 2));
            }

            #[test]
            fn an_operator_overload_runs_compiled() {
                let src = "impl V {\n    fn add(self, other) {\n        return {__type: \"V\", x: self.x + other.x}\n    }\n}\nfn f(xs) {\n    let a = {__type: \"V\", x: xs.len()}\n    return (a + a).x\n}";
                assert_eq!(served(src, "f([1, 2])"), (Ok("4".to_string()), 2));
                let plain = "fn f(xs) {\n    let a = {x: xs.len()}\n    return (a + a).x\n}";
                let calls = "f([1, 2])";
                assert_eq!(served(plain, calls), (interpreted(plain, calls), 1));
            }

            #[test]
            fn a_method_parameter_refuses_without_naming_the_method() {
                let src = "impl P {\n    fn scale(self, k: int) {\n        return self.x * k\n    }\n}\nfn f(xs) {\n    let p = {__type: \"P\", x: xs.len()}\n    return p.scale(2.5)\n}";
                let refused = Err("parameter 'k': cannot coerce number 2.5 to int".to_string());
                assert_eq!(interpreted(src, "f([1])"), refused);
                assert_eq!(served(src, "f([1])"), (refused, 2));
                let fits = src.replace("2.5", "2");
                assert_eq!(served(&fits, "f([1])"), (Ok("2".to_string()), 2));
            }

            #[test]
            fn a_method_return_type_is_not_applied() {
                let src = "impl P {\n    fn half(self) -> int {\n        return self.x / 2\n    }\n}\nfn f(xs) {\n    let p = {__type: \"P\", x: xs.len()}\n    return p.half()\n}";
                assert_eq!(interpreted(src, "f([1])"), Ok("0.5".to_string()));
                assert_eq!(served(src, "f([1])"), (Ok("0.5".to_string()), 2));
                let function = "fn half(x) -> int {\n    return x.len() / 2\n}";
                let refused = Err("half() return: cannot coerce number 0.5 to int".to_string());
                assert_eq!(served(function, "half([1])"), (refused, 1));
            }

            #[test]
            fn a_redefined_method_runs_as_redefined() {
                let src = format!("{VEC2}fn f(xs) {{\n    return Vec2::new(3, xs.len()).length()\n}}");
                let mut interp = Interpreter::new();
                interp.exec(&src).unwrap();
                let count = counting::count_dispatch(&mut interp, Rc::new(build(&src).unwrap()));
                interp.exec("impl Vec2 {\n    fn length(self) {\n        return self.x + self.y\n    }\n}").unwrap();
                assert_eq!((interp.eval("f([1, 2, 3, 4])").unwrap().display(), count.get()), ("7".to_string(), 2));
            }

            #[test]
            fn spit_reads_a_definition_by_name_and_a_local_by_its_value() {
                let src = "fn helper(x) {\n    return x\n}\nfn show(xs) {\n    return spit(helper)\n}";
                let calls = "show([1])";
                assert_eq!(served(src, calls), (interpreted(src, calls), 1));
                let local = "fn show(v) {\n    return spit(v)\n}";
                assert_eq!(served(local, calls), (Ok("[1]".to_string()), 1));
            }
        }

        mod closures {
            use super::*;

            #[test]
            fn a_closure_made_in_compiled_code_sees_the_locals_bound_where_it_was_made() {
                let src = "fn f(xs) {\n    let k = xs.len()\n    return map(xs, |v| v * k)\n}";
                assert_eq!(served(src, "f([1, 2])"), (Ok("[2, 4]".to_string()), 1));
                let late = "fn f(xs) {\n    let g = |v| v * k\n    let k = xs.len()\n    return map(xs, g)\n}";
                let calls = "f([1, 2])";
                assert_eq!(interpreted(late, calls), Err("undefined variable 'k'".to_string()));
                assert_eq!(served(late, calls).0, Err("undefined variable 'k'".to_string()));
            }

            const IN_PLACE: [&str; 14] = [
                "map(xs, |v| v * k)",
                "each(xs, |v| v * k)",
                "fold(xs, k, |acc, v| acc + v * k)",
                "reduce(xs, |a, b| a * b + k)",
                "filter(xs, |v| v % 2 == 1)",
                "find(xs, |v| v > k)",
                "all(xs, |v| v < 9)",
                "any(xs, |v| v == k)",
                "take_while(xs, |v| v < k)",
                "skip_while(xs, |v| v < k)",
                "tap(xs, |v| v * k)",
                "flat_map(xs, |v| [v, v * k])",
                "scan(xs, 0, |acc, v| acc + v)",
                "sort_by(xs, |v| 0 - v * k)",
            ];

            fn in_place(call: &str) -> String {
                format!("fn f(xs) {{\n    let k = 2\n    return {call}\n}}")
            }

            #[test]
            fn every_builtin_given_a_closure_in_place_runs_it_inline_with_the_interpreters_answer() {
                let calls = "f([1, 2, 5, 1, 3])";
                let got: Vec<(Result<String, String>, u32)> = IN_PLACE.iter().map(|call| served(&in_place(call), calls)).collect();
                let want: Vec<(Result<String, String>, u32)> =
                    IN_PLACE.iter().map(|call| (interpreted(&in_place(call), calls), 1)).collect();
                assert_eq!(got, want);
                let given = "let g = |v| v * 2\nfn f(xs) {\n    return map(xs, g)\n}";
                assert_eq!(served(given, calls), (interpreted(given, calls), 6));
            }

            type TypedReport = (Result<String, String>, Vec<(String, Option<String>)>);

            fn typed_report(src: &str, calls: &str) -> TypedReport {
                let mut interp = Interpreter::new();
                interp.exec(src).unwrap();
                let jit = Rc::new(build(src).unwrap());
                counting::count_dispatch(&mut interp, jit.clone());
                let out = interp.eval(calls).map(|v| v.display()).map_err(|e| e.to_string());
                let types = jit.compiled_types(&interp, "f").into_iter().map(|t| (t.returns, t.vars.get("xs").cloned())).collect();
                (out, types)
            }

            #[test]
            fn a_closure_over_numbers_runs_in_the_typed_tier() {
                let typed = [
                    ("map(xs, |v| v * k + 1)", "array of a64"),
                    ("map(xs, |v| v > k)", "array of bool"),
                    ("filter(xs, |v| v % 2 == 1)", "array of a64"),
                    ("fold(xs, 0, |acc, v| acc + v * k)", "a64"),
                    ("reduce(xs, |a, b| a * b + k)", "a64"),
                    ("all(xs, |v| v < 9)", "bool"),
                    ("any(xs, |v| v == k)", "bool"),
                ];
                let calls = "f([1, 2, 5, 1, 3])";
                for (call, returns) in typed {
                    let src = in_place(call);
                    let numbers = Some("array of a64".to_string());
                    assert_eq!(typed_report(&src, calls), (interpreted(&src, calls), vec![(returns.to_string(), numbers)]), "{call}");
                }
                let kept = [
                    "fn f(xs) {\n    let v = 100\n    let ys = map(xs, |v| v + 1)\n    return ys[0] + v\n}",
                    "fn f(xs) {\n    let k = 1\n    let ys = map(xs, |v| {\n        k = k + v\n        k\n    })\n    return fold(ys, k, |a, b| a + b)\n}",
                ];
                for src in kept {
                    let numbers = Some("array of a64".to_string());
                    assert_eq!(typed_report(src, calls), (interpreted(src, calls), vec![("a64".to_string(), numbers)]), "{src}");
                }
                let empty = in_place("reduce(xs, |a, b| a * b + k)");
                let refused = Err(acord_core::interp::errors::reduce_of_empty());
                assert_eq!(typed_report(&empty, "f([])"), (refused, vec![("a64".to_string(), Some("array of a64".to_string()))]));
                let words = "fn f(xs) {\n    return map(xs, |v| v + \"!\")\n}";
                let calls = "f([\"a\", \"b\"])";
                assert_eq!(typed_report(words, calls), (interpreted(words, calls), Vec::new()));
            }

            #[test]
            fn a_depth_limit_counts_each_typed_closure_call() {
                let src = "fn f(xs) {\n    return fold(xs, 0, |a, v| a + v)\n}";
                let pair = Value::Array(vec![Value::Number(1.0), Value::Number(2.0)]);
                type Ran = Result<String, String>;
                let outcomes: Vec<(Option<Ran>, Ran)> = (1..=3)
                    .map(|depth| {
                        let limits = Limits { call_depth: Some(depth), iterations: None };
                        (compiled_with(src, "f", std::slice::from_ref(&pair), limits), interpreted_with(src, "f([1, 2])", limits))
                    })
                    .collect();
                let exceeded = Err("maximum call depth exceeded".to_string());
                let three = Ok("3".to_string());
                assert_eq!(
                    outcomes,
                    vec![(Some(exceeded.clone()), exceeded), (Some(three.clone()), three.clone()), (Some(three.clone()), three)],
                );
            }

            #[test]
            fn a_builtin_something_else_takes_leaves_the_inlined_code_unused() {
                let src = "fn f(xs) {\n    return map(xs, |v| v * 2)\n}\nfn g(xs) {\n    return f(xs)\n}\nlet h = |xs| map(xs, |v| v * 2)";
                let run = |taken: bool, call: &str| {
                    let mut interp = Interpreter::new();
                    if taken {
                        interp.register_builtin("map", |_, _| Ok(Value::Str("taken".into())));
                    }
                    interp.exec(src).unwrap();
                    let count = counting::count_dispatch(&mut interp, Rc::new(build(src).unwrap()));
                    (interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string()), count.get())
                };
                let doubled = Ok("[2, 4]".to_string());
                let taken = Ok("taken".to_string());
                assert_eq!(
                    [run(false, "f([1, 2])"), run(true, "f([1, 2])"), run(true, "g([1, 2])"), run(false, "h([1, 2])"), run(true, "h([1, 2])")],
                    [(doubled.clone(), 1), (taken.clone(), 0), (taken.clone(), 1), (doubled, 1), (taken, 0)],
                );
            }

            #[test]
            fn a_closure_inline_keeps_the_interpreters_scoping() {
                let cases = [
                    ("fn f(xs) {\n    return map(xs, |v| {\n        if (v > 1) {\n            return 0\n        }\n        v\n    })\n}", "[1, 0, 0]"),
                    ("fn f(xs) {\n    let k = 1\n    let ys = map(xs, |v| {\n        k = k + v\n        k\n    })\n    return [ys, k]\n}", "[[2, 3, 4], 1]"),
                    ("fn f(xs) {\n    let v = 100\n    let ys = map(xs, |v| v + 1)\n    return [ys, v]\n}", "[[2, 3, 4], 100]"),
                    ("fn f(xs) {\n    return map(xs, |v| fold(xs, 0, |a, w| a + w * v))\n}", "[6, 12, 18]"),
                    ("fn f(xs) {\n    return map(xs, |v| {\n        let t = v * 2\n        for i in [1, 2] {\n            t = t + i\n        }\n        t\n    })\n}", "[5, 7, 9]"),
                ];
                let calls = "f([1, 2, 3])";
                for (src, want) in cases {
                    assert_eq!((interpreted(src, calls), served(src, calls)), (Ok(want.to_string()), (Ok(want.to_string()), 1)), "{src}");
                }
            }

            #[test]
            fn a_closure_inline_fails_with_the_interpreters_message_and_releases_everything() {
                let cases = [
                    ("fn f(xs) {\n    return reduce(xs, |a, b| a + b)\n}", "f([])", "reduce() on empty array; use fold() with a seed"),
                    ("fn f(xs) {\n    return map(xs.len(), |v| v)\n}", "f([1])", "map() first argument must be an array"),
                    ("fn f(xs) {\n    return tap(xs.len(), |v| v)\n}", "f([1])", "tap() first argument must be an array"),
                    ("fn f(xs) {\n    return fold(xs, [0], |acc, v| [acc[v]])\n}", "f([0, 3])", "index 3 out of bounds (len 1)"),
                ];
                let before = super::super::super::super::dynrt::outstanding();
                for (src, call, message) in cases {
                    let refused = Err(message.to_string());
                    assert_eq!((interpreted(src, call), served(src, call)), (refused.clone(), (refused, 1)), "{src}");
                }
                assert_eq!(served(cases[0].0, "f([1, 2])"), (Ok("3".to_string()), 1));
                assert_eq!(super::super::super::super::dynrt::outstanding(), before);
            }

            #[test]
            fn a_depth_limit_counts_each_closure_inline_as_a_call() {
                let src = "fn f(xs) {\n    return map(xs, |v| map(xs, |w| w + v))\n}";
                let pair = Value::Array(vec![Value::Number(1.0), Value::Number(2.0)]);
                type Ran = Result<String, String>;
                let outcomes: Vec<(Option<Ran>, Ran)> = (1..=4)
                    .map(|depth| {
                        let limits = Limits { call_depth: Some(depth), iterations: None };
                        (compiled_with(src, "f", std::slice::from_ref(&pair), limits), interpreted_with(src, "f([1, 2])", limits))
                    })
                    .collect();
                let exceeded = Err("maximum call depth exceeded".to_string());
                let sums = Ok("[[2, 3], [3, 4]]".to_string());
                assert_eq!(
                    outcomes,
                    vec![
                        (Some(exceeded.clone()), exceeded.clone()),
                        (Some(exceeded.clone()), exceeded),
                        (Some(sums.clone()), sums.clone()),
                        (Some(sums.clone()), sums),
                    ],
                );
            }

            #[test]
            fn a_closure_keeps_the_value_it_captured() {
                let src = "fn f(xs) {\n    let k = 1\n    let g = |v| v * k\n    k = 10\n    return g(xs.len())\n}";
                assert_eq!(served(src, "f([1, 2])"), (Ok("2".to_string()), 1));
                let after = "fn f(xs) {\n    let k = 1\n    k = 10\n    let g = |v| v * k\n    return g(xs.len())\n}";
                assert_eq!(served(after, "f([1, 2])"), (Ok("20".to_string()), 1));
            }

            #[test]
            fn a_closure_bound_to_a_local_is_inlined_where_it_is_called() {
                let inline = [
                    ("fn f(xs) {\n    let g = |v| v + 1\n    return g(g(xs.len()))\n}", "[1, 2]", "4"),
                    ("fn f(xs) {\n    let k = 3\n    let g = |v| v * k\n    k = 0\n    return map(xs, g)\n}", "[1, 2]", "[3, 6]"),
                    ("fn f(xs) {\n    let total = 0\n    for x in xs {\n        let g = |v| v + x\n        total = total + g(1)\n    }\n    return total\n}", "[1, 2]", "5"),
                    ("fn f(xs) {\n    let k = 1\n    let g = |v| {\n        k = k + v\n        k\n    }\n    return [g(1), g(1), k]\n}", "[1, 2]", "[2, 2, 1]"),
                    ("fn f(xs) {\n    let h = |v| v * 2\n    let g = |v| h(v) + 1\n    return g(xs.len())\n}", "[1, 2]", "5"),
                    ("fn f(xs) {\n    let k = 1\n    let g = |v| {\n        k = k + v\n        k\n    }\n    k = 100\n    return [g(1), k]\n}", "[1, 2]", "[2, 100]"),
                    ("fn f(xs) {\n    let k = 1\n    let g = |v| {\n        k = k + v\n        k\n    }\n    k = 100\n    return map(xs, g)\n}", "[1, 2]", "[2, 3]"),
                ];
                for (src, xs, want) in inline {
                    let calls = format!("f({xs})");
                    assert_eq!((interpreted(src, &calls), served(src, &calls)), (Ok(want.to_string()), (Ok(want.to_string()), 1)), "{src}");
                }
                let kept = [("fn f(xs) {\n    let g = |v| v + 1\n    return push([], g(1))\n}", "[2]", 2)];
                for (src, want, dispatches) in kept {
                    let calls = "f([1, 2])";
                    assert_eq!((interpreted(src, calls), served(src, calls)), (Ok(want.to_string()), (Ok(want.to_string()), dispatches)), "{src}");
                }
            }

            const APPLY: &str = "fn apply(h, x) {\n    return h(x)\n}\n";

            #[test]
            fn a_function_given_a_closure_is_specialized_for_it() {
                let specialized = [
                    (format!("{APPLY}fn f(xs) {{\n    let g = |v| v + 1\n    return apply(g, xs.len())\n}}"), "3", 1),
                    (format!("{APPLY}fn f(xs) {{\n    let k = 3\n    return apply(|v| v * k, xs.len())\n}}"), "6", 1),
                    (format!("{APPLY}fn f(xs) {{\n    let k = 1\n    let g = |v| v * k\n    k = 10\n    return apply(g, xs.len())\n}}"), "2", 1),
                    ("fn sum_by(xs, h) {\n    let t = 0\n    for x in xs {\n        t = t + h(x)\n    }\n    return t\n}\nfn f(xs) {\n    let k = 2\n    return sum_by(xs, |v| v * k)\n}".to_string(), "6", 1),
                    ("fn twice_all(xs, h) {\n    return map(xs, |v| h(h(v)))\n}\nfn f(xs) {\n    return twice_all(xs, |v| v + 1)\n}".to_string(), "[3, 4]", 1),
                    ("fn walk(h, n) {\n    if (n > 0) {\n        return h(walk(h, n - 1))\n    }\n    return 0\n}\nfn f(xs) {\n    return walk(|v| v + 2, xs.len())\n}".to_string(), "4", 1),
                    ("fn id(h) {\n    return h\n}\nfn f(xs) {\n    let g = id(|v| v + 5)\n    return g(1)\n}".to_string(), "6", 2),
                    ("fn apply(h, x) {\n    let first = h(x)\n    h = |v| v * 100\n    return first + h(x)\n}\nfn f(xs) {\n    return apply(|v| v + 1, xs.len())\n}".to_string(), "203", 3),
                ];
                for (src, want, dispatches) in &specialized {
                    let calls = "f([1, 2])";
                    assert_eq!((interpreted(src, calls), served(src, calls)), (Ok(want.to_string()), (Ok(want.to_string()), *dispatches)), "{src}");
                }
            }

            #[test]
            fn a_specialized_function_is_used_only_while_the_function_is_as_compiled() {
                let src = format!("{APPLY}fn f(xs) {{\n    let g = |v| v + 1\n    return apply(g, xs.len())\n}}");
                let run = |redefined: bool| {
                    let mut interp = Interpreter::new();
                    interp.exec(&src).unwrap();
                    let count = counting::count_dispatch(&mut interp, Rc::new(build(&src).unwrap()));
                    if redefined {
                        interp.exec("fn apply(h, x) {\n    return h(x) + 100\n}").unwrap();
                    }
                    (interp.eval("f([1, 2])").map(|v| v.display()).map_err(|e| e.to_string()), count.get())
                };
                assert_eq!([run(false), run(true)], [(Ok("3".to_string()), 1), (Ok("103".to_string()), 1)]);
            }

            #[test]
            fn a_local_closure_that_may_be_unbound_or_names_itself_stays_a_value() {
                let cases = [
                    "fn f(xs) {\n    if (xs.len() > 5) {\n        let g = |v| v + 1\n    }\n    return g(1)\n}",
                    "fn f(xs) {\n    let g = |v| {\n        if (v > 0) {\n            return g(v - 1)\n        }\n        v\n    }\n    return g(2)\n}",
                ];
                let undefined = Err("undefined function 'g'".to_string());
                for src in cases {
                    assert_eq!((interpreted(src, "f([1])"), served(src, "f([1])").0), (undefined.clone(), undefined.clone()), "{src}");
                }
            }

            #[test]
            fn a_local_closure_is_inlined_only_while_its_name_reaches_the_variable() {
                let src = "fn f(xs) {\n    let g = |v| v + 1\n    return g(xs.len())\n}";
                let run = |program: &str, taken: bool| {
                    let mut interp = Interpreter::new();
                    if taken {
                        interp.register_builtin("g", |_, _| Ok(Value::Str("taken".into())));
                    }
                    interp.exec(program).unwrap();
                    let count = counting::count_dispatch(&mut interp, Rc::new(build(program).unwrap()));
                    (interp.eval("f([1, 2])").map(|v| v.display()).map_err(|e| e.to_string()), count.get())
                };
                let defined = format!("fn g(v) {{\n    return 100\n}}\n{src}");
                let builtin = "fn f(xs) {\n    let len = |v| 0\n    return len(xs)\n}";
                assert_eq!(
                    [run(src, false), run(src, true), run(&defined, false), run(builtin, false)],
                    [
                        (Ok("3".to_string()), 1),
                        (Ok("taken".to_string()), 0),
                        (Ok("100".to_string()), 1),
                        (Ok("2".to_string()), 1),
                    ],
                );
            }

            #[test]
            fn a_local_closure_inline_fails_as_interpreted_and_releases_everything() {
                let src = "fn f(xs) {\n    let k = [xs.len()]\n    let g = |v| k[v]\n    return [g(0), g(5)]\n}";
                let before = super::super::super::super::dynrt::outstanding();
                let refused = Err("index 5 out of bounds (len 1)".to_string());
                assert_eq!((interpreted(src, "f([1])"), served(src, "f([1])")), (refused.clone(), (refused, 1)));
                let fine = "fn f(xs) {\n    let k = [xs.len()]\n    let g = |v| k[v]\n    return [g(0), g(0)]\n}";
                assert_eq!(served(fine, "f([1])"), (Ok("[1, 1]".to_string()), 1));
                assert_eq!(super::super::super::super::dynrt::outstanding(), before);
            }

            #[test]
            fn a_depth_limit_counts_a_local_closure_inline_as_a_call() {
                let src = "fn f(xs) {\n    let g = |v| v + 1\n    let h = |v| g(v) * 2\n    return h(xs.len())\n}";
                let pair = Value::Array(vec![Value::Number(1.0), Value::Number(2.0)]);
                type Ran = Result<String, String>;
                let outcomes: Vec<(Option<Ran>, Ran)> = (1..=4)
                    .map(|depth| {
                        let limits = Limits { call_depth: Some(depth), iterations: None };
                        (compiled_with(src, "f", std::slice::from_ref(&pair), limits), interpreted_with(src, "f([1, 2])", limits))
                    })
                    .collect();
                let exceeded = Err("maximum call depth exceeded".to_string());
                let six = Ok("6".to_string());
                assert_eq!(
                    outcomes,
                    vec![
                        (Some(exceeded.clone()), exceeded.clone()),
                        (Some(exceeded.clone()), exceeded),
                        (Some(six.clone()), six.clone()),
                        (Some(six.clone()), six),
                    ],
                );
            }

            #[test]
            fn a_closure_made_by_the_interpreter_runs_compiled() {
                let src = "let g = |v| v + 1\nfn f(xs) {\n    return g(xs.len())\n}";
                assert_eq!(served(src, "f([1])"), (Ok("2".to_string()), 2));
                assert_eq!(served(src, "g(5)"), (Ok("6".to_string()), 1));
            }

            #[test]
            fn a_closure_given_the_wrong_count_refuses_as_interpreted() {
                let src = "fn f(xs) {\n    let g = |a, b| a + b\n    return g(xs.len())\n}";
                let refused = Err("closure |a, b| expects 2 arguments, got 1".to_string());
                assert_eq!(interpreted(src, "f([1])"), refused);
                assert_eq!(served(src, "f([1])"), (refused, 1));
            }

            #[test]
            fn a_failing_closure_releases_everything() {
                let src = "fn f(xs) {\n    let k = [xs.len()]\n    return map(xs, |v| k[v])\n}";
                let before = super::super::super::super::dynrt::outstanding();
                let mut interp = Interpreter::new();
                interp.exec(src).unwrap();
                counting::count_dispatch(&mut interp, Rc::new(build(src).unwrap()));
                let failed = interp.eval("f([0, 5])").map(|v| v.display()).map_err(|e| e.to_string());
                assert_eq!(failed, Err("index 5 out of bounds (len 1)".to_string()));
                assert_eq!(super::super::super::super::dynrt::outstanding(), before);
                assert_eq!(interp.eval("f([0])").unwrap().display(), "[1]");
                assert_eq!(super::super::super::super::dynrt::outstanding(), before);
            }
        }

        mod hooks {
            use super::*;
            use acord_core::interp::InterpreterHook;

            struct NameOf;

            impl InterpreterHook for NameOf {
                fn name(&self) -> &str {
                    "name_of"
                }

                fn try_call(&self, _i: &mut Interpreter, name: &str, args: &[Expr], _depth: u32) -> Option<Result<Value, String>> {
                    if name != "name_of" {
                        return None;
                    }
                    let shape = match args.first() {
                        Some(Expr::Ident(n)) => n.clone(),
                        Some(Expr::Str(s)) => format!("text {s}"),
                        _ => "an expression".to_string(),
                    };
                    Some(Ok(Value::Str(shape)))
                }
            }

            fn hooked(src: &str) -> Interpreter {
                let mut interp = Interpreter::new();
                interp.register_hook(Rc::new(NameOf)).expect("the hook registers");
                interp.exec(src).unwrap();
                interp
            }

            fn outcome(interp: &mut Interpreter, call: &str) -> Result<String, String> {
                interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string())
            }

            fn served_hooked(src: &str, call: &str) -> (Result<String, String>, u32) {
                let mut interp = hooked(src);
                let count = counting::count_dispatch(&mut interp, Rc::new(build(src).unwrap()));
                (outcome(&mut interp, call), count.get())
            }

            #[test]
            fn a_hook_sees_each_argument_as_it_was_written() {
                let local = "fn f(x) {\n    return name_of(x)\n}";
                assert_eq!(served_hooked(local, "f(1)"), (Ok("x".to_string()), 1));
                let literal = "fn f(x) {\n    return name_of(\"lit\")\n}";
                assert_eq!(served_hooked(literal, "f(1)"), (Ok("text lit".to_string()), 1));
            }

            #[test]
            fn a_hook_called_in_method_position_sees_what_the_interpreter_hands_it() {
                let src = "fn f(x) {\n    return x.name_of()\n}";
                let reference = outcome(&mut hooked(src), "f(1)");
                assert_eq!(served_hooked(src, "f(1)"), (reference.clone(), 1));
                assert_eq!(reference, Ok("__method_recv_1".to_string()));
            }
        }
    }
}
