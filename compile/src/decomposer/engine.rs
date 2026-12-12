use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::enables;
use acord_core::interp::limits::Limits;
use acord_core::interp::stack::deep;
use acord_core::interp::{
    builtin_constant, fn_identity, held_annotation, integer_of, is_pure_numeric_body, whole_number, CompiledDispatch, CompiledTypes, ExternHandle, Expr,
    Interpreter, LambdaDef, Stmt, Value,
};
use cranelift_codegen::ir::{types, AbiParam};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};

use super::batch::{Batch, Optimizer};
use super::inline;
use super::integral::Integrality;
use super::ranges::{escaping, FnBody, Ranges};
use super::callrt::{take_failure, CallState};
use super::cut::{Owner, Site, Target, Unsigned};
use super::dynlower::{assumed_calls, lower_dyn_function, lower_dyn_into, Annotations, DynPlan, Pool};
use super::region::{regions_of, Region};
use super::specialize::{Source, Specializer};
use super::lower::{
    declare_libm, declare_runtime, define_entry, entry_signature, lending, lent_params, lower_function, signature_with,
    FnPlan, Lending, Lent, LowerCtx, Width,
};
use super::resolve::{self, variant_name, variant_source, Call, Growing, Kind, LayoutRegistry, Scope};

mod whole;

pub(crate) use whole::resume_symbols;
use whole::{param_kinds, Built, FloatRun, Trial, Whole, WholeEntry, WholeInputs};

#[derive(Clone)]
struct Candidate {
    name: String,
    of: String,
    kinds: Vec<Kind>,
    params: Vec<String>,
    annotations: Annotations,
    body: Rc<Vec<Stmt>>,
    source: Option<Rc<Vec<Stmt>>>,
    callees: HashSet<String>,
    method: bool,
}

struct CandInfo {
    params: Vec<String>,
    annotations: Annotations,
    body: Vec<Stmt>,
    source: Option<Vec<Stmt>>,
    typed: bool,
    region: bool,
    states_float: bool,
    states_int: bool,
    constants: Vec<String>,
    whole_params: Vec<bool>,
    method: bool,
    assumed: Vec<String>,
    callees: Vec<String>,
}

struct Closure {
    entry: *const u8,
    def: Rc<LambdaDef>,
    assumed: Vec<String>,
    callees: Vec<String>,
}

struct Reached {
    assumed: Vec<String>,
    callees: Vec<String>,
}

fn assumed_natively(params: &[String], body: &[Stmt], fns: &HashSet<String>) -> Vec<String> {
    let mut assumed = assumed_calls(params, body, &[]);
    for s in body {
        s.visit_exprs(&mut |e| {
            if let Expr::Call(name, _) = e
                && !fns.contains(name)
                && !assumed.contains(name)
            {
                assumed.push(name.clone());
            }
        });
    }
    assumed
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

fn source_enables_f64(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Enable(name, on) => enables::index_of(name) == Some(if *on { enables::F64 } else { enables::I64 }),
        _ => false,
    })
}

fn source_enables_bignum(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| {
        matches!(s, Stmt::Enable(name, true) if enables::index_of(name) == Some(enables::BIGNUM))
    }) || stmts.iter().any(stmt_has_pair)
}

fn stmt_has_pair(s: &Stmt) -> bool {
    match s {
        Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => expr_has_pair(e),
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
        Stmt::Use(..)
        | Stmt::Enable(..)
        | Stmt::SolveDef { .. }
        | Stmt::TraitDef { .. }
        | Stmt::StructDef { .. }
        | Stmt::EnumDef { .. } => false,
    }
}

fn expr_has_pair(e: &Expr) -> bool {
    match e {
        Expr::ComplexPair(..) => true,
        Expr::Lambda(def) => def.body.iter().any(stmt_has_pair),
        Expr::If(c, then_body, else_body) => expr_has_pair(c) || then_body.iter().chain(else_body).any(stmt_has_pair),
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
                | Stmt::Const(_, _, e)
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
                Stmt::Use(..)
                | Stmt::Enable(..)
                | Stmt::SolveDef { .. }
                | Stmt::TraitDef { .. }
                | Stmt::StructDef { .. }
                | Stmt::EnumDef { .. } => {}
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
            Expr::If(c, then_body, else_body) => {
                expr_in(c, out);
                stmts_in(then_body, out);
                stmts_in(else_body, out);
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

fn constants_as_lets(stmts: &mut [Stmt]) {
    for s in stmts {
        match s {
            Stmt::Const(name, ann, e) => *s = Stmt::Let(std::mem::take(name), ann.take(), e.clone()),
            Stmt::FnDef { body, .. } | Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => constants_as_lets(body),
            Stmt::IfElse(_, then, other) => {
                constants_as_lets(then);
                if let Some(other) = other {
                    constants_as_lets(other);
                }
            }
            Stmt::ImplBlock { methods, .. } => constants_as_lets(methods),
            _ => {}
        }
    }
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
type CallGraph = HashMap<String, HashSet<String>>;

#[derive(Clone, Copy)]
struct Compiled {
    function: *const u8,
    entry: *const u8,
}
type CompiledSlot = (*const u8, Kind);

pub struct Decomposer {
    module: RefCell<JITModule>,
    _lib: Option<std::sync::Arc<dyn super::foreign_hook::Symbols>>,
    pool: RefCell<Pool>,
    candidates: HashMap<String, CandInfo>,
    typed: HashSet<String>,
    untyped: HashSet<String>,
    globals: HashMap<String, Kind>,
    declared: HashSet<String>,
    pure: HashSet<String>,
    lent: HashMap<String, Vec<bool>>,
    lending: Lending,
    fn_ret: HashMap<String, Kind>,
    base_fn_ids: HashMap<String, FuncId>,
    libm: HashMap<&'static str, FuncId>,
    rt: HashMap<&'static str, FuncId>,
    crate_ids: HashMap<String, FuncId>,
    crate_flat_ids: HashMap<String, (FuncId, super::crate_shim::FlatSignature)>,
    name_counter: RefCell<u32>,
    slots: RefCell<HashMap<SpecKey, CompiledSlot>>,
    var_kinds: RefCell<HashMap<SpecKey, HashMap<String, Kind>>>,
    failed: RefCell<HashSet<SpecKey>>,
    dynamic: RefCell<HashMap<String, Compiled>>,
    dynamic_failed: RefCell<HashMap<String, String>>,
    closures: HashMap<u64, Closure>,
    layouts: RefCell<LayoutRegistry>,
    integral: Integrality,
    pub(super) ranges: Ranges,
    compiled: HashMap<String, u64>,
    limits: Limits,
    whole: RefCell<Whole>,
    whole_inputs: Option<WholeInputs>,
    sites: RefCell<Vec<Rc<Site>>>,
    conts: RefCell<HashMap<(usize, Target), Option<whole::Continued>>>,
    unsigned: RefCell<HashMap<String, Unsigned>>,
    trials: RefCell<HashMap<String, Trial>>,
    made_whole: RefCell<HashMap<String, (WholeEntry, Rc<Owner>)>>,
    spill: RefCell<Vec<u128>>,
    optimizer: RefCell<Optimizer>,
    noted_floats: bool,
    wide: RefCell<Option<Rc<HashMap<String, FuncId>>>>,
    narrow: RefCell<Option<Rc<HashMap<String, FuncId>>>>,
    grown: RefCell<Grown>,
    regions: HashMap<String, HashMap<String, Region>>,
    learned: RefCell<Learned>,
}

#[derive(Default)]
struct Learned {
    assumed: Rc<HashMap<String, Kind>>,
    refuted: HashSet<String>,
    changed: HashSet<String>,
}

#[derive(Default)]
struct Grown {
    ids: HashMap<String, FuncId>,
    ret: HashMap<String, Kind>,
    lent: HashMap<String, Vec<bool>>,
    relies: HashMap<String, Vec<String>>,
    types: HashMap<SpecKey, (HashMap<String, Kind>, Kind)>,
}

impl Decomposer {
    pub fn build(stmts: Vec<Stmt>, limits: Limits) -> Result<Self, String> {
        unsafe { Self::build_with_crate(stmts, &[], None, limits) }
    }

    pub fn build_recording_passes(stmts: Vec<Stmt>, limits: Limits, dir: std::path::PathBuf) -> Result<Self, String> {
        deep(|| Self::compile_stmts(stmts, &[], None, limits, None, checks_facts(), Some(dir)))
    }

    pub fn build_with_shim(stmts: Vec<Stmt>, shim: &LoadedShim, limits: Limits) -> Result<Self, String> {
        unsafe { Self::build_with_crate(stmts, &shim.symbols, Some(shim.lib.clone()), limits) }
    }

    pub fn build_with_symbols(
        stmts: Vec<Stmt>,
        lib: std::sync::Arc<dyn super::foreign_hook::Symbols>,
        mangled: &[String],
        limits: Limits,
    ) -> Result<Self, String> {
        let symbols = mangled
            .iter()
            .map(|m| lib.address(m).map(|at| (m.clone(), at)).ok_or_else(|| format!("no adopted code defines {m}")))
            .collect::<Result<Vec<_>, _>>()?;
        unsafe { Self::build_with_crate(stmts, &symbols, Some(lib), limits) }
    }

    pub fn disassemble(stmts: Vec<Stmt>, limits: Limits) -> Result<String, String> {
        Self::disassemble_checked(stmts, limits, checks_facts())
    }

    pub fn disassemble_checked(stmts: Vec<Stmt>, limits: Limits, checks: bool) -> Result<String, String> {
        let sink: RefCell<Vec<(String, String)>> = RefCell::new(Vec::new());
        deep(|| Self::compile_stmts(stmts, &[], None, limits, Some(&sink), checks, None))?;
        let mut out = String::new();
        for (name, text) in sink.borrow().iter() {
            out.push_str(&format!("== {name} ==\n{text}\n"));
        }
        Ok(out)
    }

    pub(crate) unsafe fn build_with_crate(
        stmts: Vec<Stmt>,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<dyn super::foreign_hook::Symbols>>,
        limits: Limits,
    ) -> Result<Self, String> {
        deep(|| Self::compile_stmts(stmts, crate_symbols, lib, limits, None, checks_facts(), None))
    }

    fn compile_stmts(
        mut stmts: Vec<Stmt>,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<dyn super::foreign_hook::Symbols>>,
        limits: Limits,
        disasm: Option<&RefCell<Vec<(String, String)>>>,
        checks: bool,
        passes: Option<std::path::PathBuf>,
    ) -> Result<Self, String> {
        let identities: HashMap<String, u64> = definitions(&stmts)
            .into_iter()
            .map(|d| (d.key, fn_identity(d.params, d.return_type, d.body)))
            .collect();
        constants_as_lets(&mut stmts);
        super::if_values::as_statements(&mut stmts);
        super::unswitch::split_invariant_tests(&mut stmts);
        super::crate_shim::resolve_crate_aliases(&mut stmts);
        let crate_symbols = with_flat_wrappers(crate_symbols, &lib);
        let (module, mut optimizer) = make_module(&crate_symbols, checks)?;
        if let Some(dir) = passes {
            optimizer.record_passes(dir);
        }

        let mut jit = Decomposer {
            module: RefCell::new(module),
            _lib: lib,
            pool: RefCell::new(Pool::default()),
            candidates: HashMap::new(),
            typed: HashSet::new(),
            untyped: HashSet::new(),
            globals: HashMap::new(),
            declared: HashSet::new(),
            pure: HashSet::new(),
            lent: HashMap::new(),
            lending: Lending::new(),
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
            dynamic_failed: RefCell::new(HashMap::new()),
            closures: HashMap::new(),
            layouts: RefCell::new(LayoutRegistry::default()),
            integral: Integrality::default(),
            ranges: Ranges::default(),
            compiled: HashMap::new(),
            limits,
            whole: RefCell::new(Whole::default()),
            whole_inputs: None,
            sites: RefCell::new(Vec::new()),
            conts: RefCell::new(HashMap::new()),
            unsigned: RefCell::new(HashMap::new()),
            trials: RefCell::new(HashMap::new()),
            made_whole: RefCell::new(HashMap::new()),
            spill: RefCell::new(Vec::new()),
            optimizer: RefCell::new(optimizer),
            noted_floats: !source_enables_f64(&stmts),
            wide: RefCell::new(None),
            narrow: RefCell::new(None),
            grown: RefCell::new(Grown::default()),
            regions: HashMap::new(),
            learned: RefCell::new(Learned::default()),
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
        let purity_view: Vec<super::purity::Defined> = found
            .iter()
            .map(|d| super::purity::Defined {
                name: d.key.clone(),
                method: d.method.then(|| d.key.rsplit("::").next().unwrap_or(&d.key)),
                params: d.params.iter().map(|(p, _)| p.clone()).collect(),
                body: d.body,
            })
            .collect();
        jit.pure = super::purity::pure_functions(&purity_view);
        let mut definition_counts: HashMap<&str, usize> = HashMap::new();
        for d in &found {
            *definition_counts.entry(d.key.as_str()).or_default() += 1;
        }

        let declared: HashSet<String> = stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::Let(name, Some(_), _) | Stmt::Const(name, Some(_), _) => Some(name.clone()),
                _ => None,
            })
            .collect();
        let defined_methods: HashSet<String> = stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::ImplBlock { methods, .. } => Some(methods),
                _ => None,
            })
            .flatten()
            .filter_map(|m| match m {
                Stmt::FnDef { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let mut candidates: Vec<Candidate> = Vec::new();
        for d in &found {
            if definition_counts.get(d.key.as_str()).copied().unwrap_or(0) > 1 {
                continue;
            }
            let mut callees = HashSet::new();
            for stmt in d.body {
                collect_calls_stmt(stmt, &all_fns, &mut callees);
            }
            let params: Vec<String> = d.params.iter().map(|(p, _)| p.clone()).collect();
            let called = super::methods::as_calls(d.body, &defined_methods);
            let typed_body = called.as_deref().unwrap_or(d.body);
            let mut whole = resolve::stated_names(d.params, typed_body);
            whole.extend(declared.iter().cloned());
            let split = super::webs::split(&params, typed_body, &resolve::local_names(&params, typed_body), &whole);
            let (body, source) = match (split, called) {
                (Some(split), _) => (split, Some(Rc::new(d.body.to_vec()))),
                (None, Some(called)) => (called, Some(Rc::new(d.body.to_vec()))),
                (None, None) => (d.body.to_vec(), None),
            };
            candidates.push(Candidate {
                name: d.key.clone(),
                of: d.key.clone(),
                kinds: vec![Kind::Num; d.params.len()],
                params,
                annotations: Annotations {
                    params: d.params.iter().map(|(_, t)| t.clone()).collect(),
                    returns: d.return_type.map(str::to_string),
                },
                body: Rc::new(body),
                source,
                callees,
                method: d.method,
            });
        }
        let (mut candidates, mut untyped): (Vec<Candidate>, Vec<Candidate>) = candidates.into_iter().partition(|c| {
            !exact_numbers
                && !c.method
                && c.annotations.all_held()
                && is_pure_numeric_body(&c.body, &c.name, &is_user_fn)
        });
        loop {
            let unproved: HashSet<String> = {
                let view: Vec<(&str, &[String], &[Stmt])> =
                    candidates.iter().map(|c| (c.name.as_str(), c.params.as_slice(), c.body.as_slice())).collect();
                let facts = Integrality::analyze(&view);
                candidates.iter().filter(|c| !stated_ints_proved(c, &facts)).map(|c| c.name.clone()).collect()
            };
            if unproved.is_empty() {
                break;
            }
            let (refused, kept): (Vec<Candidate>, Vec<Candidate>) = candidates.into_iter().partition(|c| unproved.contains(&c.name));
            candidates = kept;
            untyped.extend(refused);
        }
        let leaf_view: Vec<(&str, &[String], &[Stmt])> =
            candidates.iter().map(|c| (c.name.as_str(), c.params.as_slice(), c.body.as_slice())).collect();
        let stated: HashSet<&str> = candidates.iter().filter(|c| !c.annotations.is_empty()).map(|c| c.name.as_str()).collect();
        let inline::Inlined { bodies, leaves } = inline::inline_leaves(&leaf_view, &all_fns, &stated, limits.call_depth.is_some());
        let inlined: HashMap<String, Rc<Vec<Stmt>>> = bodies.into_iter().map(|(name, body)| (name, Rc::new(body))).collect();
        let mut reaches = reachable_from(candidates.iter().chain(&untyped), |_| true);
        let mut embeds = reachable_from(candidates.iter().chain(&untyped), |g| leaves.contains(g));
        let body_of = |c: &Candidate| inlined.get(&c.name).cloned().unwrap_or_else(|| Rc::clone(&c.body));

        let crate_calls = super::crate_shim::collect_crate_calls(&stmts);
        let crate_kinds = query_crate_kinds(&crate_calls, &crate_symbols, &jit._lib);

        let bodies: Vec<Rc<Vec<Stmt>>> = candidates.iter().map(body_of).collect();
        let integral_view: Vec<(&str, &[String], &[Stmt])> = candidates
            .iter()
            .zip(&bodies)
            .map(|(c, body)| (c.name.as_str(), c.params.as_slice(), body.as_slice()))
            .collect();
        jit.integral = Integrality::analyze(&integral_view);
        jit.lending = lending(&integral_view);
        let ranges_view: Vec<FnBody> =
            candidates.iter().zip(&bodies).map(|(c, body)| (c.name.as_str(), c.params.as_slice(), body)).collect();
        jit.ranges = Ranges::analyze(&ranges_view, &jit.integral, &escaping(&stmts));
        jit.typed = candidates.iter().map(|c| c.name.clone()).collect();
        jit.untyped = all_fns.difference(&jit.typed).cloned().collect();
        jit.globals = globals_of(&stmts, &jit.layouts);
        jit.declared = declared;
        let (fn_ret, mut candidates) = resolve_variants(&candidates, &crate_kinds, &jit.layouts, &jit.scope());
        for (c, body) in candidates.iter_mut().filter_map(|c| inlined.get(&c.of).cloned().map(|body| (c, body))) {
            c.body = body;
        }
        jit.lent = candidates.iter().map(|c| (c.name.clone(), lent_params(&c.params, &c.kinds, &c.body, &jit.lending))).collect();

        let mut tagged = crate_calls.clone();
        if let Some(lib) = &jit._lib {
            unsafe { super::crate_shim::classify_arg_kinds(&mut tagged, lib.as_ref()) };
        }
        {
            let mut module = jit.module.borrow_mut();
            jit.libm = declare_libm(&mut module)?;
            jit.rt = declare_runtime(&mut module)?;
            let pt = module.target_config().pointer_type();
            let provided: HashSet<&str> = crate_symbols.iter().map(|(name, _)| name.as_str()).collect();
            for c in tagged.iter().filter(|c| provided.contains(c.mangled.as_str())) {
                let mut sig = module.make_signature();
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                if let Ok(id) = module.declare_function(&c.mangled, Linkage::Import, &sig) {
                    jit.crate_ids.insert(c.mangled.clone(), id);
                }
                let flat = format!("{}__flat", c.mangled);
                if provided.contains(flat.as_str())
                    && let Some(shape) = super::crate_shim::flat_signature(c)
                {
                    let fsig = flat_entry_signature(&module, &shape);
                    if let Ok(id) = module.declare_function(&flat, Linkage::Import, &fsig) {
                        jit.crate_flat_ids.insert(c.mangled.clone(), (id, shape));
                    }
                }
            }
        }

        let mut fn_ids: HashMap<String, FuncId> = HashMap::new();
        let mut reach: HashMap<String, Reached> = HashMap::new();
        let clean: HashSet<String>;
        let whole_entries: Option<Whole>;
        let mut inputs: Option<WholeInputs> = None;
        {
            let mut module = jit.module.borrow_mut();
            for c in &candidates {
                if let Some(&rk) = fn_ret.get(&c.name) {
                    let sig = signature_with(&module, &c.kinds, &jit.lent[&c.name], rk, jit.limits.call_depth.is_some(), &jit.layouts.borrow(), &[]);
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
                lending: &jit.lending,
                layouts: &jit.layouts,
                integral: &jit.integral,
                ranges: &jit.ranges,
                disasm,
                limits: jit.limits,
                fn_params: None,
                owners: None,
                sites: None,
                spill_room: None,
                notes: jit.noted_floats,
                wide_ids: None,
                pool: &jit.pool,
                globals: &jit.globals,
            };
            let mut succeeded: HashMap<String, HashMap<String, Kind>> = HashMap::new();
            let mut batch = Batch::default();
            for c in candidates.iter() {
                let Some(&rk) = fn_ret.get(&c.name) else { continue };
                let Some(resolved) = resolve::resolve_with(&c.of, &c.params, &c.kinds, &c.body, &fn_ret, &jit.layouts, None, &jit.scope())
                else {
                    continue;
                };
                if resolved.ret_kind != rk {
                    continue;
                }
                let plan = FnPlan {
                    given: Some(&c.kinds),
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
                    resumed: &[],
                };
                if lower_function(&mut module, &ctx, &plan, fn_ids[&c.name], &mut batch).is_ok() {
                    succeeded.insert(c.name.clone(), resolved.var_kinds);
                }
            }
            let mut entry_ids: HashMap<String, FuncId> = HashMap::new();
            for c in &candidates {
                if succeeded.contains_key(&c.name) {
                    let entry = declare_entry(&mut module, &c.name)?;
                    let depth = jit.limits.call_depth.is_some();
                    let lent = Lent { params: &jit.lent[&c.name], release: jit.rt["acord_arr_release"] };
                    define_entry(&mut module, fn_ids[&c.name], entry, &c.kinds, fn_ret[&c.name], depth, Some(lent), &jit.layouts.borrow(), &[],&mut batch)?;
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
                    generation: 0,
                })?),
            };
            if planned.is_some() {
                inputs = Some(WholeInputs {
                    candidates: candidates.clone(),
                    clean: clean.clone(),
                    kinds: succeeded.clone(),
                    fn_ret: fn_ret.clone(),
                    fn_ids: fn_ids.clone(),
                });
            }

            jit.regions = candidates
                .iter()
                .filter(|c| c.is_source())
                .chain(&untyped)
                .filter(|c| !c.method)
                .map(|c| {
                    let stated: Vec<String> =
                        c.params.iter().zip(&c.annotations.params).filter(|(_, a)| a.is_some()).map(|(p, _)| p.clone()).collect();
                    (c.name.clone(), regions_of(&c.name, &c.params, &stated, c.dynamic_body(), &is_user_fn))
                })
                .filter(|(_, found)| !found.is_empty())
                .collect();
            let dynamic: Vec<&Candidate> =
                candidates.iter().filter(|c| c.is_source() && !clean.contains(&c.name)).chain(&untyped).collect();
            let specializer = Specializer::new(
                candidates
                    .iter()
                    .filter(|c| c.is_source())
                    .chain(&untyped)
                    .filter(|c| !c.method)
                    .map(|c| (c.name.as_str(), Source { params: &c.params, annotations: &c.annotations, body: c.dynamic_body() }))
                    .collect(),
            );
            let mut dynamic_ids: Vec<(String, FuncId, FuncId)> = Vec::new();
            let mut pool = jit.pool.borrow_mut();
            for c in &dynamic {
                let plan = DynPlan { specs: Some(&specializer), regions: jit.regions.get(&c.name), ..c.plan() };
                match define_dynamic(&mut module, &jit.rt, jit.limits, &plan, &mut pool, &jit.layouts.borrow(), &mut batch) {
                    Ok((function, entry)) => dynamic_ids.push((c.name.clone(), function, entry)),
                    Err(why) => {
                        jit.dynamic_failed.borrow_mut().insert(c.name.clone(), why);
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
                    regions: None,
                };
                if let Ok((_, entry)) = define_dynamic(&mut module, &jit.rt, jit.limits, &plan, &mut pool, &jit.layouts.borrow(), &mut batch) {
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
                    regions: jit.regions.get(&spec.of),
                };
                lower_dyn_into(&mut module, spec.id, &jit.rt, jit.limits, &plan, &mut pool, &mut batch)?;
            }
            for c in &dynamic {
                reach.insert(c.name.clone(), reached(&specializer, &c.name, &c.params, c.dynamic_body()));
            }
            batch.define(&mut module, &mut jit.optimizer.borrow_mut(), disasm)?;
            module.finalize_definitions().map_err(|e| e.to_string())?;
            for (def, entry) in closure_ids {
                let Reached { assumed, callees } = reached(&specializer, &closure_name(&def), &def.params, &def.body);
                let closure = Closure { entry: module.get_finalized_function(entry), def: Rc::clone(&def), assumed, callees };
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
            jit.whole = RefCell::new(whole);
            jit.whole_inputs = inputs;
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
            let Reached { assumed, mut callees } = reach
                .remove(&c.name)
                .unwrap_or_else(|| {
                    let assumed = match typed {
                        true => assumed_natively(&c.params, &c.body, &all_fns),
                        false => assumed_calls(&c.params, &c.body, &[]),
                    };
                    Reached { assumed, callees: Vec::new() }
                });
            let relied_on = match clean.contains(&c.name) {
                true => reaches.remove(&c.name),
                false => embeds.remove(&c.name),
            };
            for g in relied_on.unwrap_or_default() {
                if !callees.contains(&g) {
                    callees.push(g);
                }
            }
            jit.candidates.insert(
                c.name.clone(),
                CandInfo {
                    assumed,
                    callees,
                    states_float: c.annotations.states("float") || !stated_lets(&c.body, "float").is_empty(),
                    constants: read_constants(&c.params, &c.body),
                    states_int: c.annotations.states("int") || !stated_lets(&c.body, "int").is_empty(),
                    whole_params: c.annotations.held_params().iter().map(|held| *held == Some("int")).collect(),
                    params: c.params,
                    annotations: c.annotations,
                    body: Rc::unwrap_or_clone(c.body),
                    source: c.source.map(Rc::unwrap_or_clone),
                    typed,
                    region: false,
                    method: c.method,
                },
            );
        }
        let regions: Vec<Region> = jit.regions.values().flat_map(|found| found.values().cloned()).collect();
        for region in regions {
            let callees: Vec<String> =
                super::dynlower::mentioned_names(&region.body).into_iter().filter(|n| all_fns.contains(n)).collect();
            jit.candidates.insert(
                region.name.clone(),
                CandInfo {
                    assumed: assumed_natively(&region.inputs, &region.body, &all_fns),
                    callees,
                    states_float: false,
                    states_int: false,
                    constants: read_constants(&region.inputs, &region.body),
                    whole_params: vec![false; region.inputs.len()],
                    annotations: Annotations { params: vec![None; region.inputs.len()], returns: None },
                    params: region.inputs,
                    source: None,
                    body: region.body,
                    typed: true,
                    region: true,
                    method: false,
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
        deep(|| self.compile_variant_here(name, arg_kinds))
    }

    fn compile_variant_here(&self, name: &str, arg_kinds: &[Kind]) -> Option<(CompiledSlot, HashMap<String, Kind>)> {
        let cand = self.candidates.get(name)?;
        if arg_kinds.len() != cand.params.len() {
            return None;
        }
        let (fn_ret, variants, calls) = self.grown_from(name, arg_kinds);
        let seed = variant_name(name, arg_kinds);
        let resolved = resolve::resolve_with(name, &cand.params, arg_kinds, &cand.body, &fn_ret, &self.layouts, None, &self.scope())
            .filter(|r| fn_ret.get(&seed) == Some(&r.ret_kind))?;

        let mut module = self.module.borrow_mut();
        let depth = self.limits.call_depth.is_some();
        let mut fn_ids = self.base_fn_ids.clone();
        let mut lent = self.lent.clone();
        {
            let grown = self.grown.borrow();
            fn_ids.extend(grown.ids.iter().map(|(v, id)| (v.clone(), *id)));
            lent.extend(grown.lent.iter().map(|(v, l)| (v.clone(), l.clone())));
        }
        let mut made: Vec<(String, String, Vec<Kind>, Kind, FuncId)> = Vec::new();
        for (variant, (of, kinds)) in &variants {
            let Some(&ret) = fn_ret.get(variant) else { continue };
            let symbol = {
                let mut c = self.name_counter.borrow_mut();
                *c += 1;
                format!("{variant}${}", *c)
            };
            let source = &self.candidates[of.as_str()];
            lent.insert(variant.clone(), lent_params(&source.params, kinds, &source.body, &self.lending));
            let sig = signature_with(&module, kinds, &lent[variant], ret, depth, &self.layouts.borrow(), &[]);
            let id = module.declare_function(&symbol, Linkage::Export, &sig).ok()?;
            fn_ids.insert(variant.clone(), id);
            made.push((variant.clone(), of.clone(), kinds.clone(), ret, id));
        }
        let ctx = LowerCtx {
            libm: &self.libm,
            rt: &self.rt,
            fn_ids: &fn_ids,
            crate_ids: &self.crate_ids,
            crate_flat_ids: &self.crate_flat_ids,
            fn_ret: &fn_ret,
            typed: &self.typed,
            lent: &lent,
            lending: &self.lending,
            layouts: &self.layouts,
            integral: &self.integral,
            ranges: &self.ranges,
            disasm: None,
            limits: self.limits,
            fn_params: None,
            owners: None,
            sites: None,
            spill_room: None,
            notes: self.noted_floats,
            wide_ids: None,
            pool: &self.pool,
            globals: &self.globals,
        };
        let mut batch = Batch::default();
        let mut lowered = true;
        let mut types: Vec<(SpecKey, HashMap<String, Kind>, Kind)> = Vec::new();
        for (variant, of, kinds, ret, id) in &made {
            let source = &self.candidates[of.as_str()];
            let found = resolve::resolve_with(of, &source.params, kinds, &source.body, &fn_ret, &self.layouts, None, &self.scope())
                .filter(|r| r.ret_kind == *ret);
            let Some(found) = found else {
                lowered = false;
                break;
            };
            let plan = FnPlan {
                given: Some(kinds),
                name: variant,
                of,
                var_kinds: &found.var_kinds,
                ret_kind: *ret,
                params: &source.params,
                body: &source.body,
                width: Width::Float,
                buffered: false,
                counts_depth: true,
                owner: None,
                accumulates: None,
                resumed: &[],
            };
            if lower_function(&mut module, &ctx, &plan, *id, &mut batch).is_err() {
                lowered = false;
                break;
            }
            types.push(((of.clone(), kinds.clone()), found.var_kinds.clone(), *ret));
        }
        if !lowered {
            batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).ok()?;
            module.finalize_definitions().ok()?;
            return None;
        }
        let id = fn_ids[&seed];
        let entry_symbol = {
            let mut c = self.name_counter.borrow_mut();
            *c += 1;
            format!("{seed}${}", *c)
        };
        let entry = declare_entry(&mut module, &entry_symbol).ok()?;
        let lends = Lent { params: &lent[&seed], release: self.rt["acord_arr_release"] };
        define_entry(&mut module, id, entry, arg_kinds, resolved.ret_kind, depth, Some(lends), &self.layouts.borrow(), &[], &mut batch).ok()?;
        let whole = self.plan_variant_whole(&mut module, name, arg_kinds, &resolved, &mut batch);
        batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).ok()?;
        module.finalize_definitions().ok()?;
        {
            let mut grown = self.grown.borrow_mut();
            for (key, var_kinds, ret) in types {
                grown.types.insert(key, (var_kinds, ret));
            }
            for (variant, _, _, ret, id) in made {
                let relies = relied_on(&variant, &calls, &grown.relies);
                grown.relies.insert(variant.clone(), relies);
                grown.lent.insert(variant.clone(), lent[&variant].clone());
                grown.ret.insert(variant.clone(), ret);
                grown.ids.insert(variant, id);
            }
        }
        if let Some((whole_entry, owner)) = whole {
            let found = WholeEntry { entry: module.get_finalized_function(whole_entry), params: param_kinds(&owner), ret: owner.ret };
            self.made_whole.borrow_mut().insert(owner.name.clone(), (found, owner));
        }
        Some(((module.get_finalized_function(entry), resolved.ret_kind), resolved.var_kinds))
    }

    fn grown_from(&self, name: &str, arg_kinds: &[Kind]) -> (HashMap<String, Kind>, BTreeMap<String, Call>, CallGraph) {
        let grown = self.grown.borrow();
        let sources: HashMap<&str, Source> = self
            .candidates
            .iter()
            .filter(|(_, c)| c.typed)
            .map(|(n, c)| (n.as_str(), Source { params: &c.params, annotations: &c.annotations, body: &c.body }))
            .collect();
        let assumed = Rc::clone(&self.learned.borrow().assumed);
        let mut fn_ret = self.fn_ret.clone();
        fn_ret.extend(grown.ret.iter().map(|(v, k)| (v.clone(), *k)));
        fn_ret.extend(assumed.iter().map(|(v, k)| (v.clone(), *k)));
        let seed = variant_name(name, arg_kinds);
        fn_ret.insert(seed.clone(), Kind::Num);
        let mut variants = BTreeMap::from([(seed, (name.to_string(), arg_kinds.to_vec()))]);
        let known = |v: &str| match assumed.get(v) {
            Some(kind) => grown.ids.contains_key(v) && grown.ret.get(v) == Some(kind),
            None => self.base_fn_ids.contains_key(v) || grown.ids.contains_key(v),
        };
        let calls = grow_variants(&sources, &mut variants, &mut fn_ret, &known, &self.layouts, &self.scope());
        (fn_ret, variants, calls)
    }

    pub(super) fn call_region(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
        if !self.region_serves(interp, name) {
            return None;
        }
        self.call_typed(interp, depth, name, args)
    }

    fn still_compiled(&self, interp: &Interpreter, name: &str) -> bool {
        self.compiled_as_defined(interp, name) || self.region_serves(interp, name)
    }

    fn region_serves(&self, interp: &Interpreter, name: &str) -> bool {
        self.candidates.get(name).is_some_and(|region| {
            region.region
                && self.serves(interp, &region.assumed, &region.callees)
                && region.constants.iter().all(|n| !interp.has_var(n))
        })
    }

    fn relies_hold(&self, interp: &Interpreter, name: &str, kinds: &[Kind]) -> bool {
        let grown = self.grown.borrow();
        grown.relies.get(&variant_name(name, kinds)).is_none_or(|sources| sources.iter().all(|s| self.still_compiled(interp, s)))
    }

    pub(super) fn value_kind(&self, v: &Value) -> Option<Kind> {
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
                let mut layout = Vec::with_capacity(map.len());
                for (name, fv) in map.iter() {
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
            Value::Array(items) if !items.is_empty() && items.iter().all(|it| matches!(it, Value::Struct(_))) => {
                let ids = items.iter().map(|it| self.intern_struct(it).map(|id| id as u64)).collect::<Option<Vec<u64>>>()?;
                super::arrt::from_slots(&ids, 0) as u64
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

    pub(super) fn marshal_as(&self, v: &Value, kind: Kind) -> Option<u64> {
        match (v, kind) {
            (Value::Array(items), Kind::IntArray(stored)) => {
                let wholes = items.iter().map(integer_of).collect::<Option<Vec<i128>>>()?;
                wholes.iter().all(|&w| stored.holds_value(w)).then(|| super::arrt::from_wholes(&wholes, stored) as u64)
            }
            (Value::Array(items), Kind::StrArray) if items.is_empty() => Some(super::arrt::from_slots(&[], super::arrt::EVERY) as u64),
            (Value::Array(items), Kind::NumArray | Kind::BoolArray) if items.is_empty() => Some(super::arrt::from_slots(&[], 0) as u64),
            _ => (self.value_kind(v)? == kind).then(|| self.marshal_value(v)).flatten(),
        }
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

    fn field_slot(&self, v: &Value) -> Option<i64> {
        Some(match v {
            Value::Number(n) => n.to_bits() as i64,
            Value::Bool(b) => truth(*b).to_bits() as i64,
            Value::Str(s) => {
                let text = super::strrt::intern(s.clone());
                super::structrt::keep(text);
                text
            }
            Value::Struct(_) => self.intern_struct(v)?,
            _ => return None,
        })
    }

    fn intern_struct(&self, v: &Value) -> Option<i64> {
        let Value::Struct(map) = v else { return None };
        let fields = map.values().map(|fv| self.field_slot(fv)).collect::<Option<Vec<i64>>>()?;
        Some(super::structrt::intern(fields))
    }

    fn rebuild_value(&self, k: Kind, word: i64) -> Option<Value> {
        let number = f64::from_bits(word as u64);
        match k {
            Kind::Num => Some(Value::Number(number)),
            Kind::Bool => Some(Value::Bool(number != 0.0)),
            Kind::Str => super::strrt::get(word).map(Value::Str),
            Kind::Struct(lid) => self.rebuild_struct(lid, word),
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
        Some(Value::Struct(Rc::new(map)))
    }

    fn reset_shim_call(&self) {
        if let Some(lib) = self._lib.as_ref() {
            for reset in ["acord__call_reset", "acord__strbuf_reset"] {
                if let Some(f) = lib.address(reset) {
                    let f = unsafe { std::mem::transmute::<*const u8, unsafe extern "C" fn()>(f) };
                    unsafe { f() };
                }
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
        let f = unsafe { std::mem::transmute::<*const u8, unsafe extern "C" fn(u64, *mut AbiBuf)>(lib.address("acord__obj_typename")?) };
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
    lib: std::sync::Arc<dyn super::foreign_hook::Symbols>,
    symbols: Vec<(String, *const u8)>,
    path: std::path::PathBuf,
}

impl LoadedShim {
    pub fn layer(&self) -> super::foreign_hook::CrateLayer {
        super::foreign_hook::CrateLayer::new(self.lib.clone(), self.mangled().into())
    }

    /// the staged artifact this was loaded from, reloadable on any thread.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn mangled(&self) -> Vec<String> {
        self.symbols.iter().map(|(m, _)| m.clone()).collect()
    }

    pub fn load(path: &std::path::Path, mangled: &[String]) -> Result<Self, String> {
        let lib: std::sync::Arc<dyn super::foreign_hook::Symbols> =
            std::sync::Arc::new(unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?);
        let mut symbols = Vec::new();
        for m in mangled {
            let ptr = lib.address(m).ok_or_else(|| format!("{m}: {} does not define it", path.display()))?;
            symbols.push((m.clone(), ptr));
        }
        Ok(LoadedShim { lib, symbols, path: path.to_path_buf() })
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

static CHECKS_FACTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(cfg!(test));

pub fn check_facts(on: bool) {
    CHECKS_FACTS.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn checks_facts() -> bool {
    CHECKS_FACTS.load(std::sync::atomic::Ordering::Relaxed) && std::env::var_os("TEMP_UNCHECKED").is_none()
}

pub const WITHIN_PAGE_REACH: usize = 1 << 31;

pub(super) fn make_module(crate_symbols: &[(String, *const u8)], checks: bool) -> Result<(JITModule, Optimizer), String> {
    let mut flags = settings::builder();
    flags.set("use_colocated_libcalls", "false").map_err(|e| e.to_string())?;
    flags.set("is_pic", "false").map_err(|e| e.to_string())?;
    flags.set("enable_verifier", if cfg!(debug_assertions) { "true" } else { "false" }).map_err(|e| e.to_string())?;
    flags.enable("enable_probestack").map_err(|e| e.to_string())?;
    flags.set("probestack_strategy", "inline").map_err(|e| e.to_string())?;
    flags.set("regalloc_checker", if checks { "true" } else { "false" }).map_err(|e| e.to_string())?;
    let optimizing = isa_at(flags.clone(), "speed")?;
    let compiling = isa_at(flags, "none")?;
    let mut jb = JITBuilder::with_isa(compiling, default_libcall_names());
    let arena = cranelift_jit::ArenaMemoryProvider::new_with_size(WITHIN_PAGE_REACH)
        .map_err(|e| format!("could not reserve {WITHIN_PAGE_REACH} bytes for compiled code: {e}"))?;
    jb.memory_provider(Box::new(arena));
    for sym in runtime_symbols() {
        jb.symbol(sym.name, sym.ptr);
    }
    for (name, ptr) in crate_symbols {
        jb.symbol(name.clone(), *ptr);
    }
    Ok((JITModule::new(jb), Optimizer::new(optimizing, checks)))
}

fn isa_at(mut flags: settings::Builder, opt_level: &str) -> Result<OwnedTargetIsa, String> {
    flags.set("opt_level", opt_level).map_err(|e| e.to_string())?;
    cranelift_native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())
}

fn reachable_from<'c>(candidates: impl Iterator<Item = &'c Candidate>, through: impl Fn(&str) -> bool) -> HashMap<String, Vec<String>> {
    let calls: HashMap<&str, &HashSet<String>> = candidates.map(|c| (c.name.as_str(), &c.callees)).collect();
    let reached = |from: &str| {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut next: Vec<&str> = vec![from];
        while let Some(at) = next.pop() {
            for callee in calls[at].iter().map(String::as_str).filter(|g| calls.contains_key(g) && through(g)) {
                if seen.insert(callee) {
                    next.push(callee);
                }
            }
        }
        seen.into_iter().map(str::to_string).collect()
    };
    calls.keys().map(|&name| (name.to_string(), reached(name))).collect()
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
    s.visit_exprs(&mut |e| {
        let named = match e {
            Expr::Call(name, _) | Expr::Ident(name) | Expr::MethodCall(_, name, _) => Some(name.clone()),
            Expr::StaticCall(type_name, method, _) => Some(format!("{type_name}::{method}")),
            _ => None,
        };
        if let Some(name) = named.filter(|name| fns.contains(name)) {
            out.insert(name);
        }
    });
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
        let closure = self.closures.get(&def.identity).filter(|c| *c.def == *def)?;
        if args.len() != closure.def.params.len() || !self.serves(interp, &closure.assumed, &closure.callees) {
            return None;
        }
        Some(self.run_dynamic(interp, depth, closure.entry, args))
    }

    fn compiled_types(&self, interp: &Interpreter, name: &str) -> Vec<CompiledTypes> {
        let Some(cand) = self.candidates.get(name) else {
            return Vec::new();
        };
        if !self.still_compiled(interp, name) {
            return Vec::new();
        }
        let slots = self.slots.borrow();
        let var_kinds = self.var_kinds.borrow();
        let grown = self.grown.borrow();
        let entered = slots.iter().filter_map(|(key, &(_, ret))| Some((key, var_kinds.get(key)?, ret)));
        let reached = grown.types.iter().filter(|(key, _)| !slots.contains_key(*key)).map(|(key, (kinds, ret))| (key, kinds, *ret));
        let mut variants: Vec<(Vec<&str>, CompiledTypes)> = entered
            .chain(reached)
            .filter(|((owner, _), _, _)| owner == name)
            .map(|(_, kinds, ret)| {
                let vars = super::webs::joined(kinds.iter().filter(|(var, _)| !inline::is_inlined_local(var)));
                let order = cand.params.iter().filter_map(|p| kinds.get(p).map(|k| k.word())).collect();
                (order, CompiledTypes { vars, returns: ret.word().to_string() })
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
        let served = self
            .candidates
            .get(name)
            .is_none_or(|c| self.serves(interp, &c.assumed, &c.callees) && c.constants.iter().all(|n| !interp.has_var(n)));
        self.defined_as_compiled(interp, name) && served
    }

    fn defined_as_compiled(&self, interp: &Interpreter, name: &str) -> bool {
        let Some(&baked) = self.compiled.get(name) else {
            return false;
        };
        !interp.has_custom_builtin(name) && interp.definition_identity(name) == Some(baked)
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
        let past_exact = state.past_exact != 0;
        Some(match past_exact && state.called_crate != 0 {
            true => FloatRun { ran: Err(super::callrt::crate_before_past_exact()), past_exact: false },
            false => FloatRun { ran, past_exact },
        })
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
        deep(|| self.dynamic_entry_here(name))
    }

    fn dynamic_entry_here(&self, name: &str) -> Option<*const u8> {
        if let Some(built) = self.dynamic.borrow().get(name) {
            return Some(built.entry);
        }
        if self.dynamic_failed.borrow().contains_key(name) {
            return None;
        }
        let cand = self.candidates.get(name)?;
        let mut module = self.module.borrow_mut();
        let mut batch = Batch::default();
        let defined = {
            let mut pool = self.pool.borrow_mut();
            let plan = DynPlan {
                name,
                owner: Some(name),
                params: &cand.params,
                annotations: &cand.annotations,
                body: cand.dynamic_body(),
                bound: &[],
                specs: None,
                regions: self.regions.get(name),
            };
            define_dynamic(&mut module, &self.rt, self.limits, &plan, &mut pool, &self.layouts.borrow(), &mut batch)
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
            Err(why) => {
                self.dynamic_failed.borrow_mut().insert(name.to_string(), why);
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
    layouts: &LayoutRegistry,
    batch: &mut Batch,
) -> Result<(FuncId, FuncId), String> {
    let id = lower_dyn_function(module, rt, limits, plan, pool, batch)?;
    let handles = vec![Kind::Handle; plan.params.len()];
    let entry = declare_entry(module, &format!("{}$dyn", plan.name))?;
    define_entry(module, id, entry, &handles, Kind::Int, false, None, layouts, &[], batch)?;
    Ok((id, entry))
}

impl CandInfo {
    fn dynamic_body(&self) -> &[Stmt] {
        self.source.as_deref().unwrap_or(&self.body)
    }
}

impl Candidate {
    fn dynamic_body(&self) -> &[Stmt] {
        self.source.as_deref().map_or(self.body.as_slice(), Vec::as_slice)
    }

    fn is_source(&self) -> bool {
        self.name == self.of
    }

    fn plan(&self) -> DynPlan<'_> {
        DynPlan {
            name: &self.name,
            owner: Some(self.name.as_str()),
            params: &self.params,
            annotations: &self.annotations,
            body: self.dynamic_body(),
            bound: &[],
            specs: None,
            regions: None,
        }
    }
}

fn closure_name(def: &LambdaDef) -> String {
    format!("closure${:016x}", def.identity)
}

impl Decomposer {
    pub(super) fn refute(&self, variant: &str) {
        let mut learned = self.learned.borrow_mut();
        let mut assumed = (*learned.assumed).clone();
        assumed.remove(variant);
        learned.assumed = Rc::new(assumed);
        learned.refuted.insert(variant.to_string());
        learned.changed.insert(variant_source(variant).to_string());
    }

    pub(super) fn learn(&self) {
        let changed = {
            let seen = super::valuert::observed();
            let mut learned = self.learned.borrow_mut();
            let found: Vec<(String, Kind)> = seen
                .into_iter()
                .filter_map(|(variant, kinds)| match kinds.as_slice() {
                    [kind @ (Kind::Num | Kind::Bool)] => Some((variant, *kind)),
                    _ => None,
                })
                .filter(|(variant, _)| !learned.refuted.contains(variant) && !learned.assumed.contains_key(variant))
                .collect();
            if !found.is_empty() {
                let mut assumed = (*learned.assumed).clone();
                for (variant, kind) in found {
                    learned.changed.insert(variant_source(&variant).to_string());
                    assumed.insert(variant, kind);
                }
                learned.assumed = Rc::new(assumed);
            }
            std::mem::take(&mut learned.changed)
        };
        if !changed.is_empty() {
            self.forget_reaching(&changed);
        }
    }

    fn forget_reaching(&self, changed: &HashSet<String>) {
        let reaches = |from: &str| {
            let mut seen: HashSet<&str> = HashSet::from([from]);
            let mut next = vec![from];
            while let Some(at) = next.pop() {
                if changed.contains(at) {
                    return true;
                }
                for callee in self.candidates.get(at).into_iter().flat_map(|c| &c.callees) {
                    if seen.insert(callee) {
                        next.push(callee);
                    }
                }
            }
            false
        };
        self.slots.borrow_mut().retain(|(name, _), _| !reaches(name));
        self.var_kinds.borrow_mut().retain(|(name, _), _| !reaches(name));
        self.failed.borrow_mut().retain(|(name, _)| !reaches(name));
        let mut grown = self.grown.borrow_mut();
        grown.ids.retain(|variant, _| !reaches(variant_source(variant)));
        grown.ret.retain(|variant, _| !reaches(variant_source(variant)));
        grown.lent.retain(|variant, _| !reaches(variant_source(variant)));
        grown.relies.retain(|variant, _| !reaches(variant_source(variant)));
        grown.types.retain(|(name, _), _| !reaches(name));
    }

    fn scope(&self) -> Scope<'_> {
        Scope { untyped: &self.untyped, pure: &self.pure, globals: &self.globals, declared: &self.declared, assumed: Rc::clone(&self.learned.borrow().assumed) }
    }

    fn rebuild_result(&self, ret: Kind, bits: i64) -> Value {
        if ret == Kind::Value {
            return super::dynrt::unboxed(bits);
        }
        let value = self.rebuilt(ret, bits);
        if is_buffer(ret) {
            super::arrt::release(bits);
        }
        value
    }

    pub(super) fn rebuilt(&self, ret: Kind, bits: i64) -> Value {
        let number = || f64::from_bits(bits as u64);
        let array = || super::arrt::bits(bits);
        match ret {
            Kind::Num => Value::Number(number()),
            Kind::Int => whole_number(bits as i128),
            Kind::Bool => Value::Bool(number() != 0.0),
            Kind::Unit => Value::Void,
            Kind::Str => Value::Str(super::strrt::get(bits).expect("a compiled string result is still in the arena")),
            Kind::NumArray => Value::Array(array().into_iter().map(|b| Value::Number(f64::from_bits(b))).collect()),
            Kind::IntArray(_) => Value::Array(super::arrt::wholes(bits).into_iter().map(whole_number).collect()),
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
            Kind::Value => super::dynrt::held(bits).clone(),
        }
    }
}

fn only_arrays_down(v: &Value) -> bool {
    matches!(v, Value::Array(items) if items.iter().all(only_arrays_down))
}

fn is_buffer(kind: Kind) -> bool {
    matches!(kind, Kind::NumArray | Kind::IntArray(_) | Kind::StrArray | Kind::BoolArray | Kind::Array(_) | Kind::Tuple(_) | Kind::Str)
}

impl Decomposer {
    pub fn declined(&self, name: &str) -> Option<String> {
        self.dynamic_failed.borrow().get(name).cloned()
    }

    pub fn crate_field(&self, handle: &acord_core::interp::ExternHandle, name: &str) -> Option<Result<Value, String>> {
        let lib = self._lib.as_ref()?;
        super::foreign_hook::ForeignHook::new(lib.clone(), std::sync::Arc::from(Vec::<String>::new())).field(handle.id, name)
    }

    pub fn crate_call(&self, segments: &[String], args: &[Value]) -> Option<Result<Value, String>> {
        let lib = self._lib.as_ref()?;
        let symbol = super::crate_shim::mangle(&segments[1..]);
        let hook = super::foreign_hook::ForeignHook::new(lib.clone(), std::sync::Arc::from(vec![symbol.clone()]));
        Some(hook.call(&symbol, args).unwrap_or_else(|| Err(format!("`{}` names no adopted function that takes these arguments", segments.join("::")))))
    }

    #[cfg(test)]
    pub(super) fn uncompiled(&self, stmts: &[Stmt]) -> Vec<String> {
        let mut out: Vec<String> = self.dynamic_failed.borrow().keys().cloned().collect();
        for def in closures_in(stmts) {
            if !self.closures.contains_key(&def.identity) {
                out.push(format!("closure${:016x}", def.identity));
            }
        }
        out.sort();
        out
    }

}

pub(super) fn runtime_symbols() -> Vec<super::strrt::RtSym> {
    [
        super::strrt::symbols(),
        super::arrt::symbols(),
        super::structrt::symbols(),
        super::mathrt::symbols(),
        super::callrt::symbols(),
        super::dynrt::symbols(),
        super::widert::symbols(),
        super::valuert::symbols(),
        resume_symbols(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn resolve_as_compiled(interp: &Interpreter, assumed: &[String]) -> bool {
    assumed.iter().all(|name| interp.reaches_builtin(name))
}

fn with_flat_wrappers(
    crate_symbols: &[(String, *const u8)],
    lib: &Option<std::sync::Arc<dyn super::foreign_hook::Symbols>>,
) -> Vec<(String, *const u8)> {
    let mut symbols = crate_symbols.to_vec();
    let Some(lib) = lib else { return symbols };
    for (name, _) in crate_symbols {
        let flat = format!("{name}__flat");
        if let Some(found) = lib.address(&flat) {
            symbols.push((flat, found));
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

fn flat_entry_signature(module: &JITModule, shape: &super::crate_shim::FlatSignature) -> cranelift_codegen::ir::Signature {
    use super::crate_shim::FlatPart;
    let pt = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    for part in &shape.params {
        match part {
            FlatPart::Number => sig.params.push(AbiParam::new(super::lower::F64)),
            FlatPart::Object => sig.params.push(AbiParam::new(types::I64)),
            FlatPart::Text | FlatPart::Numbers => {
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(types::I64));
            }
        }
    }
    match shape.ret {
        FlatPart::Number => sig.returns.push(AbiParam::new(super::lower::F64)),
        FlatPart::Object => sig.returns.push(AbiParam::new(types::I64)),
        FlatPart::Text | FlatPart::Numbers => {
            sig.params.push(AbiParam::new(pt));
            sig.returns.push(AbiParam::new(pt));
        }
    }
    sig.params.push(AbiParam::new(pt));
    sig
}

fn query_crate_kinds(
    calls: &[super::crate_shim::CrateCall],
    symbols: &[(String, *const u8)],
    lib: &Option<std::sync::Arc<dyn super::foreign_hook::Symbols>>,
) -> HashMap<String, Kind> {
    let mut out = HashMap::new();
    for c in calls {
        let name = format!("{}__kind", c.mangled);
        let given = symbols.iter().find(|(n, _)| *n == name).map(|&(_, at)| at);
        let loaded = || lib.as_ref().and_then(|lib| lib.address(&name));
        let Some(at) = given.or_else(loaded) else { continue };
        let kind_of = unsafe { std::mem::transmute::<*const u8, unsafe extern "C" fn() -> u16>(at) };
        if let Some(k) = kind_of_tag(unsafe { kind_of() }) {
            out.insert(c.mangled.clone(), k);
        }
    }
    out
}

const MOST_VARIANTS: usize = 256;

fn read_constants(params: &[String], body: &[Stmt]) -> Vec<String> {
    let locals = super::dynlower::local_names(params, body);
    let mut read: Vec<String> =
        super::dynlower::mentioned_names(body).into_iter().filter(|n| builtin_constant(n).is_some() && !locals.contains(n)).collect();
    read.sort();
    read
}

fn stated_lets(body: &[Stmt], held: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect_stated_lets(body, held, &mut out);
    out
}

fn collect_stated_lets(body: &[Stmt], held: &str, out: &mut Vec<String>) {
    for s in body {
        match s {
            Stmt::Let(name, ann, _) | Stmt::Const(name, ann, _) if held_annotation(ann.as_deref()) == Some(held) => out.push(name.clone()),
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => collect_stated_lets(b, held, out),
            Stmt::IfElse(_, t, e) => {
                collect_stated_lets(t, held, out);
                if let Some(e) = e {
                    collect_stated_lets(e, held, out);
                }
            }
            _ => {}
        }
    }
}

fn stated_ints_proved(c: &Candidate, facts: &Integrality) -> bool {
    let whole = facts.whole_params(&c.name);
    let params = c.annotations.held_params().iter().enumerate().all(|(i, held)| *held != Some("int") || whole.get(i).copied().unwrap_or(false));
    let returns = c.annotations.held_return() != Some("int") || facts.returns_whole(&c.name);
    params && returns && stated_lets(&c.body, "int").iter().all(|v| facts.local_is_whole(&c.name, v))
}

fn holds_stated(stated: &Annotations, kinds: &[Kind], returned: Kind) -> bool {
    let params = stated.held_params().iter().zip(kinds).all(|(held, kind)| held.is_none_or(|h| Kind::held(h) == *kind));
    params && stated.held_return().is_none_or(|h| Kind::held(h) == returned)
}

fn globals_of(stmts: &[Stmt], layouts: &RefCell<LayoutRegistry>) -> HashMap<String, Kind> {
    let mut globals: HashMap<String, Kind> = HashMap::new();
    for s in stmts {
        let (Stmt::Let(name, _, e) | Stmt::Const(name, _, e) | Stmt::Assign(name, e)) = s else { continue };
        let kind = resolve::kind_in(e, &globals, &HashMap::new(), layouts).unwrap_or(Kind::Value);
        let learned = match globals.get(name) {
            Some(&held) if held != kind => Kind::Value,
            _ => kind,
        };
        globals.insert(name.clone(), learned);
    }
    globals
}

fn resolve_variants(
    sources: &[Candidate],
    crate_kinds: &HashMap<String, Kind>,
    layouts: &RefCell<LayoutRegistry>,
    scope: &Scope,
) -> (HashMap<String, Kind>, Vec<Candidate>) {
    let by_name: HashMap<&str, &Candidate> = sources.iter().map(|c| (c.name.as_str(), c)).collect();
    let views: HashMap<&str, Source> = sources
        .iter()
        .map(|c| (c.name.as_str(), Source { params: &c.params, annotations: &c.annotations, body: &c.body }))
        .collect();
    let mut variants: BTreeMap<String, Call> =
        sources.iter().map(|c| (c.name.clone(), (c.name.clone(), c.kinds.clone()))).collect();
    let mut fn_ret: HashMap<String, Kind> = crate_kinds.clone();
    for c in sources {
        fn_ret.insert(c.name.clone(), Kind::Num);
    }
    let mut callees = grow_variants(&views, &mut variants, &mut fn_ret, &|_| false, layouts, scope);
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
                source: source.source.clone(),
                method: source.method,
            }
        })
        .collect();
    (fn_ret, expanded)
}

fn relied_on(variant: &str, calls: &CallGraph, earlier: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut sources: BTreeSet<String> = BTreeSet::from([variant_source(variant).to_string()]);
    let mut seen: HashSet<&str> = HashSet::from([variant]);
    let mut next: Vec<&str> = vec![variant];
    while let Some(at) = next.pop() {
        for callee in calls.get(at).into_iter().flatten() {
            sources.insert(variant_source(callee).to_string());
            sources.extend(earlier.get(callee).into_iter().flatten().cloned());
            if seen.insert(callee) {
                next.push(callee);
            }
        }
    }
    sources.into_iter().collect()
}

fn grow_variants(
    sources: &HashMap<&str, Source>,
    variants: &mut BTreeMap<String, Call>,
    fn_ret: &mut HashMap<String, Kind>,
    known: &dyn Fn(&str) -> bool,
    layouts: &RefCell<LayoutRegistry>,
    scope: &Scope,
) -> CallGraph {
    let mut callees: CallGraph = HashMap::new();
    let mut rounds = 0;
    loop {
        let mut changed = false;
        let mut found: Vec<Call> = Vec::new();
        for (name, (of, kinds)) in variants.iter() {
            let source = &sources[of.as_str()];
            let seeded = |callee: &str, given: &[Kind]| {
                let variant = variant_name(callee, given);
                sources.get(callee).is_some_and(|c| c.params.len() == given.len())
                    && !known(&variant)
                    && !variants.contains_key(&variant)
                    && variants.len() < MOST_VARIANTS
            };
            let growing = Growing { reached: RefCell::new(HashSet::new()), seeded: &seeded };
            let resolved = resolve::resolve_with(of, source.params, kinds, source.body, fn_ret, layouts, Some(&growing), scope);
            match resolved.filter(|r| holds_stated(source.annotations, kinds, r.ret_kind)) {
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
            let calls: Vec<Call> = growing
                .reached
                .into_inner()
                .into_iter()
                .filter(|(callee, kinds)| sources.get(callee.as_str()).is_some_and(|c| c.params.len() == kinds.len()))
                .collect();
            callees.insert(name.clone(), calls.iter().map(|(callee, kinds)| variant_name(callee, kinds)).collect());
            found.extend(calls);
        }
        for (of, kinds) in found {
            let name = variant_name(&of, &kinds);
            if variants.len() < MOST_VARIANTS && !variants.contains_key(&name) && !known(&name) {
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
    callees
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

    struct Held {
        jit: Rc<Decomposer>,
        interp: Interpreter,
    }

    impl Held {
        fn call(&mut self, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
            self.jit.call(&mut self.interp, 0, name, args)
        }

        fn call_num(&mut self, name: &str, args: &[f64]) -> Option<f64> {
            let vs: Vec<Value> = args.iter().map(|&n| Value::Number(n)).collect();
            match self.call(name, &vs)? {
                Ok(Value::Number(n)) => Some(n),
                Ok(Value::Bool(b)) => Some(if b { 1.0 } else { 0.0 }),
                _ => None,
            }
        }

        fn eval(&mut self, call: &str) -> Result<String, String> {
            self.interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string())
        }
    }

    fn hold(src: &str, jit: Decomposer) -> Held {
        let mut interp = Interpreter::new();
        interp.exec(src).expect("the program runs");
        Held { jit: Rc::new(jit), interp }
    }

    fn held(src: &str) -> Held {
        hold(src, build(src).expect("the program builds"))
    }

    fn build_with_crate(
        src: &str,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<libloading::Library>>,
    ) -> Result<Decomposer, String> {
        let lib = lib.map(|lib| lib as std::sync::Arc<dyn super::super::foreign_hook::Symbols>);
        unsafe { Decomposer::build_with_crate(parse_program(src).map_err(|e| e.to_string())?, crate_symbols, lib, Limits::default()) }
    }

    const FIB: &str = "fn fib(n) {\n    if (n < 2) { return n }\n    return fib(n - 1) + fib(n - 2)\n}";
    const IS_PRIME: &str = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}";

    #[test]
    fn fib_compiles_and_is_correct() {
        let mut jit = held(FIB);
        assert_eq!(jit.call_num("fib", &[10.0]), Some(55.0));
        assert_eq!(jit.call_num("fib", &[20.0]), Some(6765.0));
        assert_eq!(jit.call_num("fib", &[30.0]), Some(832040.0));
    }

    #[test]
    fn is_prime_while_and_mod_are_correct() {
        let mut jit = held(IS_PRIME);
        assert_eq!(jit.call_num("is_prime", &[7.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[9.0]), Some(0.0));
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[1.0]), Some(0.0));
    }

    #[test]
    fn round_is_half_away_from_zero_not_half_even() {
        let mut jit = held("fn r(x) {\n    return round(x)\n}");
        assert_eq!(jit.call_num("r", &[2.5]), Some(3.0));
        assert_eq!(jit.call_num("r", &[3.5]), Some(4.0));
        assert_eq!(jit.call_num("r", &[-2.5]), Some(-3.0));
    }

    #[test]
    fn scalar_builtins_match_std() {
        let mut jit = held("fn f(x) {\n    return sqrt(x) + floor(x / 2) + ceil(x) + abs(0 - x) + pow(x, 3)\n}");
        let x = 9.3f64;
        let want = x.sqrt() + (x / 2.0).floor() + x.ceil() + (-x).abs() + x.powf(3.0);
        let got = jit.call_num("f", &[x]).unwrap();
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }

    #[test]
    fn log_and_ln_match_interpreter_bases() {
        let mut jit = held("fn g(x) {\n    return ln(x) + log(x) + log(x, 2)\n}");
        let x = 12.0f64;
        let want = x.ln() + x.log10() + x.log(2.0);
        let got = jit.call_num("g", &[x]).unwrap();
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }

    #[test]
    fn unlowerable_body_declines_to_none() {
        let mut jit = held("fn s(x) {\n    return \"hi\"\n}");
        assert_eq!(jit.call_num("s", &[1.0]), None);
        let mut jit2 = held("fn viahelper(x) {\n    return other(x)\n}");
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

    extern "C" fn stand_in_number_kind() -> u16 {
        1
    }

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

        let symbols = vec![
            ("acord__libm__sqrt".to_string(), stand_in_sqrt as *const u8),
            ("acord__libm__sqrt__kind".to_string(), stand_in_number_kind as *const u8),
        ];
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
        assert_eq!(types_of(PASSES_TO_AN_UNTYPABLE, "f"), compiled_as(&[("n", "a64")], "any"));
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
        let mut jit = held(src);
        assert_eq!(jit.call_num("dbl", &[5.0]), Some(10.0));
        assert_eq!(jit.call_num("quad", &[5.0]), Some(20.0));
    }

    #[test]
    fn mutual_recursion_compiles() {
        let src = "fn is_even(n) {\n    if (n == 0) { return 1 }\n    return is_odd(n - 1)\n}\nfn is_odd(n) {\n    if (n == 0) { return 0 }\n    return is_even(n - 1)\n}";
        let mut jit = held(src);
        assert_eq!(jit.call_num("is_even", &[10.0]), Some(1.0));
        assert_eq!(jit.call_num("is_even", &[7.0]), Some(0.0));
        assert_eq!(jit.call_num("is_odd", &[3.0]), Some(1.0));
    }

    #[test]
    fn a_caller_of_a_dynamic_callee_is_served_with_it() {
        let src = "fn bad(x) {\n    if (x < 0) { return none() }\n    return sum(x)\n}\nfn caller(x) {\n    return bad(x) + 1\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}";
        assert_eq!(served(src, "caller(3)"), (interpreted(src, "caller(3)"), 2));
        let unlowered = "fn bad(x) {\n    fn inner() {\n        return x\n    }\n    return inner()\n}\nfn caller(x) {\n    return len(bad(x)) + 1\n}";
        assert_eq!(served(unlowered, "caller([3])"), (interpreted(unlowered, "caller([3])"), 1));
    }

    #[test]
    fn count_primes_is_fully_native_via_cross_fn() {
        let src = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}\nfn count_primes(limit) {\n    let count = 0\n    let i = 0\n    while (i < limit) {\n        count = count + is_prime(i)\n        i = i + 1\n    }\n    return count\n}";
        let mut jit = held(src);
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("count_primes", &[50000.0]), Some(5133.0));
    }

    #[test]
    fn user_fn_shadows_builtin_name() {
        let mut jit = held("fn sin(x) {\n    return x + 1\n}");
        assert_eq!(jit.call_num("sin", &[3.0]), Some(4.0));
    }

    const SHADOWED: &str = "fn root(x) {\n    return sqrt(x)\n}\nfn inner(x) {\n    return x + 1\n}\nfn outer(x) {\n    return inner(x) * 2\n}";

    #[test]
    fn a_host_builtin_over_a_builtin_or_a_function_a_typed_body_calls_is_answered_by_the_host() {
        let answered = |shadowed: Option<&str>| {
            let mut interp = Interpreter::new();
            interp.exec(SHADOWED).unwrap();
            if let Some(name) = shadowed {
                interp.register_builtin(name, |_, _| Ok(Value::Number(-1.0)));
            }
            let count = counting::count_dispatch(&mut interp, Rc::new(build(SHADOWED).unwrap()));
            let answers = ["root(4)", "outer(3)"].map(|call| interp.eval(call).unwrap().display());
            (answers, count.get())
        };
        let shown = |answers: [&str; 2]| answers.map(str::to_string);
        let cases = [answered(None), answered(Some("sqrt")), answered(Some("inner"))];
        assert_eq!(cases, [(shown(["2", "8"]), 2), (shown(["-1", "8"]), 1), (shown(["2", "-2"]), 1)]);
    }

    fn typed_after(src: &str, call: &str) -> (Result<String, String>, bool) {
        let jit = Rc::new(build(src).expect("the program builds"));
        let mut interp = Interpreter::new();
        interp.exec(src).expect("the program runs");
        interp.set_compiled_dispatch(jit.clone());
        let answer = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
        (answer, !jit.compiled_types(&interp, "f").is_empty())
    }

    const PLUS: &str = "fn f(x) {\n    return x + K\n}";

    #[test]
    fn a_number_too_wide_for_a_slot_is_a_value_in_typed_code_and_every_function_under_bignum_stays_off_the_typed_tiers() {
        let wide = ["1", "340282366920938463463374607431768211457"].map(|k| typed_after(&PLUS.replace("K", k), "f(2)"));
        assert_eq!(wide, [(arrays::ok("3"), true), (arrays::ok("340282366920938463463374607431768211459"), true)]);
        let exact = ["fn f(x) {\n    return x * x\n}", "enable bignum\nfn f(x) {\n    return x * x\n}"].map(|src| typed_after(src, "f(2)"));
        assert_eq!(exact, [(arrays::ok("4"), true), (arrays::ok("4"), false)]);
    }

    const CONSTANT: &str = "fn area(r) {\n    const K = 3\n    return K * r * r\n}";

    #[test]
    fn a_function_holding_a_constant_is_compiled_with_types() {
        assert_eq!(arrays::answered(CONSTANT, "area", "area(2)"), arrays::ok("12"));
    }

    const GROWN: &str = "fn grow(x) {\n    if (x == 0) { return none() }\n    return x * x * x * x\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn small(n) {\n    return grow(n % 100)\n}";

    fn exits(src: &str, function: &str) -> usize {
        integer_clif(src, function).matches(" cold:").count()
    }

    #[test]
    fn a_parameter_proved_from_its_callers_needs_no_overflow_exit_and_one_with_no_caller_does() {
        let alone = GROWN.split("\nfn small").next().expect("grow comes first");
        assert_eq!([exits(GROWN, "grow"), exits(alone, "grow")], [0, 3]);
    }

    #[test]
    fn a_call_from_the_interpreter_outside_what_compiled_callers_pass_still_answers_exactly() {
        assert_eq!(served(GROWN, "grow(7)"), (arrays::ok("2401"), 1));
        assert_eq!(interpreted(GROWN, "grow(1000000)"), arrays::ok("1000000000000000000000000"));
        assert_eq!(served(GROWN, "grow(1000000)"), (arrays::ok("1000000000000000000000000"), 1));
    }

    const SHIFTED: &str = "fn scaled(x, s) {\n    if (s < 0) { return none() }\n    return floor(x / 2^s) * 10 + ceil(x / 2^s)\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn caller(x, n) {\n    return scaled(x, n % 4 + 4)\n}";

    #[test]
    fn a_division_by_a_power_of_two_is_a_shift_whether_or_not_its_exponent_is_proved_and_one_by_a_variable_is_not() {
        let answers = ["caller(0 - 37, 0)", "caller(37, 1)", "caller(0 - 64, 2)"].map(|call| arrays::answered(SHIFTED, "caller", call));
        assert_eq!(answers, [arrays::ok("-32"), arrays::ok("12"), arrays::ok("-11")]);
        let alone = SHIFTED.split("\nfn caller").next().expect("scaled comes first");
        let by_variable = alone.replace("2^s", "s");
        let divisions = |src: &str| integer_clif(src, "scaled").matches(" sdiv").count();
        assert_eq!([divisions(SHIFTED), divisions(alone), divisions(&by_variable)], [0, 0, 1]);
    }

    const SHIFTED_BY_ELEMENT: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn built(x, n) {\n    let shifts = map(range(0, 4), |k| k % 4)\n    let s = 4 + shifts[n % 4]\n    return floor(x / 2^s)\n}\nfn given(x, shifts, n) {\n    if (n < 0) { return none() }\n    let s = 4 + shifts[n % 4]\n    return floor(x / 2^s)\n}\nfn caller(x, n) {\n    return given(x, map(range(0, 4), |k| k % 4), n)\n}";

    #[test]
    fn a_division_by_a_power_raised_by_an_element_is_a_shift_and_an_exponent_past_sixty_two_still_answers_exactly() {
        let answers = ["built(0 - 37, 1)", "caller(0 - 37, 1)", "given(0 - 37, [60], 0)"]
            .map(|call| arrays::answered(SHIFTED_BY_ELEMENT, call.split('(').next().expect("a call names its function"), call));
        assert_eq!(answers, [arrays::ok("-2"), arrays::ok("-2"), arrays::ok("-1")]);
        let divisions = |function: &str| integer_clif(SHIFTED_BY_ELEMENT, function).matches(" sdiv").count();
        assert_eq!([divisions("built"), divisions("given<Num,NumArray,Num>")], [0, 0]);
    }

    const BLEND: &str = "enable f64\nenable i64\nfn blend(n, big) {\n    let masks = [0, 19, 25, LAST]\n    let dst = map(range(0, 4), |k| k * 70 + big)\n    let tmp = map(range(0, 4), |k| k * 80)\n    let i = 0\n    while (i < n) {\n        let m = masks[i % 4]\n        dst[i % 4] = floor((dst[i % 4] * (64 - m) + tmp[i % 4] * m + 32) / 64)\n        i = i + 1\n    }\n    return dst[0] + dst[1] * 1000 + dst[2] * 1000000 + dst[3] * 1000000000\n}\nfn caller(n) {\n    return blend(n, 0)\n}";

    #[test]
    fn a_blend_by_a_weight_within_its_whole_runs_unchecked_and_answers_exactly_and_one_whose_weight_passes_it_is_checked() {
        let within = BLEND.replace("LAST", "64");
        let past = BLEND.replace("LAST", "90");
        let answers = [arrays::answered(&within, "caller", "caller(9)"), arrays::answered(&past, "caller", "caller(9)")];
        assert_eq!(answers, [arrays::ok("240153075000"), arrays::ok("235153075000")]);
        let checks = |src: &str| {
            let clif = integer_clif(src, "blend");
            clif.matches("smulhi").count() + clif.matches("sadd_overflow").count() + clif.matches("ireduce.i32").count()
        };
        assert_eq!([checks(&within), checks(&past)], [0, 5]);
    }

    const QUOTIENT_BY_POWER: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn scaled(x, s) {\n    if (x < 0) { return none() }\n    return floor(x / 2^s) + 7\n}\nfn caller(n) {\n    return scaled(n % 1000, n % 3 + 4)\n}";

    #[test]
    fn a_sum_on_a_quotient_by_a_divisor_proved_at_least_one_is_unchecked_and_one_by_a_divisor_of_unknown_reach_is_checked() {
        let unknown = QUOTIENT_BY_POWER.replace("n % 3 + 4)", "n)");
        let checks = |src: &str| integer_clif(src, "scaled").matches("sadd_overflow").count();
        assert_eq!([checks(QUOTIENT_BY_POWER), checks(&unknown)], [0, 1]);
        let answers = [arrays::answered(QUOTIENT_BY_POWER, "caller", "caller(998)"), arrays::answered(&unknown, "caller", "caller(9)")];
        assert_eq!(answers, [arrays::ok("22"), arrays::ok("7")]);
    }

    const ONE_VALUE: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn scaled(x, k) {\n    if (x < 0) { return none() }\n    return x * k + 1\n}\nfn caller(n) {\n    return scaled(n % 1000, 13)\n}";

    #[test]
    fn a_parameter_every_caller_passes_one_value_is_that_constant_and_one_given_two_values_is_not() {
        let two = format!("{ONE_VALUE}\nfn other(n) {{\n    return scaled(n % 1000, 14)\n}}");
        let constants = |src: &str| integer_clif(src, "scaled").matches(" = iconst.i64 13\n").count();
        assert_eq!([constants(ONE_VALUE), constants(&two)], [1, 0]);
        let answers = ["caller(5)", "scaled(5, 99)"].map(|call| arrays::answered(ONE_VALUE, call.split('(').next().expect("a call names its function"), call));
        assert_eq!(answers, [arrays::ok("66"), arrays::ok("496")]);
    }

    const POWERED: &str = "fn powered(x, s) {\n    if (s < 0) { return none() }\n    return x * 3^5 + 2^s\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn caller(n) {\n    return powered(n % 100, n % 4 + 4)\n}";

    #[test]
    fn a_power_proved_to_fit_needs_no_overflow_exit_and_one_of_unknown_reach_does() {
        let unbounded = POWERED.replace("powered(n % 100, n % 4 + 4)", "powered(n, n)");
        let answers = [arrays::answered(POWERED, "caller", "caller(7)"), arrays::answered(&unbounded, "caller", "caller(7)")];
        assert_eq!(answers, [arrays::ok("1829"), arrays::ok("1829")]);
        assert_eq!([exits(POWERED, "powered"), exits(&unbounded, "powered")], [0, 3]);
    }

    const HALVED: &str = "fn ilog2(v) {\n    let n = 0\n    while (v >= 2) {\n        v = floor(v / 2)\n        n = n + 1\n    }\n    return n\n}\nfn ctz(v) {\n    let n = 0\n    while (v % 2 == 0) {\n        v = v / 2\n        n = n + 1\n    }\n    return n\n}\nfn logged(x) {\n    return ilog2(x)\n}\nfn zeros(x) {\n    return ctz((x % 64 + 64) % 64 + 1)\n}";

    fn instructions_named(src: &str, function: &str, op: &str) -> usize {
        let named = |token: &str| token.split('.').next() == Some(op);
        integer_clif(src, function).lines().filter(|line| line.split_whitespace().nth(2).is_some_and(named)).count()
    }

    #[test]
    fn a_halving_loop_is_a_count_of_zero_bits_and_one_dividing_by_three_or_on_a_value_that_may_be_zero_is_a_loop() {
        let logs = ["0 - 5", "0", "1", "2", "3", "1024", "4503599627370496"].map(|x| arrays::answered(HALVED, "logged", &format!("logged({x})")));
        assert_eq!(logs, ["0", "0", "0", "1", "1", "10", "52"].map(arrays::ok));
        let wide = format!("{HALVED}\nfn widened(n) {{\n    let big = n * 2^62\n    return ilog2(n) + floor(big / 2^62)\n}}");
        let past = ["1000", "3"].map(|n| arrays::answered(&wide, "widened", &format!("widened({n})")));
        assert_eq!(past, ["1009", "4"].map(arrays::ok), "halved in two slots, past the product's overflow");
        let zeros = ["47", "63", "0"].map(|x| arrays::answered(HALVED, "zeros", &format!("zeros({x})")));
        assert_eq!(zeros, ["4", "6", "0"].map(arrays::ok));
        assert_eq!([instructions_named(HALVED, "logged", "clz"), instructions_named(HALVED, "zeros", "ctz")], [1, 1]);
        let thirds = HALVED.replace("floor(v / 2)", "floor(v / 3)");
        assert_eq!(arrays::answered(&thirds, "logged", "logged(1024)"), arrays::ok("6"));
        let unproved = HALVED.replace("(x % 64 + 64) % 64 + 1", "x");
        assert_eq!([instructions_named(&thirds, "logged", "clz"), instructions_named(&unproved, "zeros", "ctz")], [0, 0]);
    }

    const DOUBLED: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn walk(v, vm) {\n    if (vm < 0) { return none() }\n    let x = 1\n    let at = 0\n    let s = 0\n    while (vm >= x) {\n        s = s + v[at % 8] * 3\n        x = x * 2\n        at = at + 4\n    }\n    return s + at\n}\nfn caller(n) {\n    return walk(map(range(0, 8), |k| k % 256), n % 256)\n}";

    #[test]
    fn a_loop_whose_counter_doubles_counts_its_passes_and_one_whose_bound_is_unknown_does_not() {
        let unbounded = DOUBLED.replace("n % 256)", "n)");
        let answers = [arrays::answered(DOUBLED, "caller", "caller(255)"), arrays::answered(&unbounded, "caller", "caller(255)")];
        assert_eq!(answers, [arrays::ok("80"), arrays::ok("80")]);
        assert_eq!([exits(DOUBLED, "walk<NumArray,Num>"), exits(&unbounded, "walk<NumArray,Num>")], [2, 3]);
    }

    const BITS: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn bits(vm) {\n    if (vm < 0) { return none() }\n    let y = 1\n    let c = 0\n    while (vm >= y) {\n        if (floor(vm / y) % 2 == 1) { c = c + 1 }\n        y = y * 2\n    }\n    return c\n}\nfn caller(n) {\n    return bits(n % 65536)\n}";

    #[test]
    fn a_division_by_a_variable_that_is_always_a_power_of_two_is_a_shift_and_one_by_powers_of_three_is_not() {
        let threes = BITS.replace("y = y * 2", "y = y * 3");
        let answers = ["255", "1000"].map(|n| [arrays::answered(BITS, "caller", &format!("caller({n})")), arrays::answered(&threes, "caller", &format!("caller({n})"))]);
        assert_eq!(answers, [[arrays::ok("8"), arrays::ok("5")], [arrays::ok("6"), arrays::ok("4")]]);
        assert_eq!([instructions_named(BITS, "bits", "sdiv"), instructions_named(&threes, "bits", "sdiv")], [0, 1]);
    }

    const TRIPLED: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn tripled(m) {\n    if (m < 0) { return none() }\n    let p = 1\n    let i = 0\n    while (i < m) {\n        p = p * 3\n        i = i + 1\n    }\n    return p + 1\n}\nfn caller(n) {\n    return tripled(n % 8)\n}";

    #[test]
    fn a_value_multiplied_each_counted_pass_is_bounded_by_its_start_times_the_factor_to_the_passes() {
        let unbounded = TRIPLED.replace("n % 8)", "n)");
        let answers = [arrays::answered(TRIPLED, "caller", "caller(7)"), arrays::answered(&unbounded, "caller", "caller(7)")];
        assert_eq!(answers, [arrays::ok("2188"), arrays::ok("2188")]);
        assert_eq!([exits(TRIPLED, "tripled"), exits(&unbounded, "tripled")], [0, 2]);
    }

    const CARRIED_SUM: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn acc(v, m) {\n    if (m < 0) { return none() }\n    let s = 0\n    let i = 0\n    while (i < 4) {\n        let j = 0\n        while (j < m) {\n            s = s + v[j] * 3\n            j = j + 1\n        }\n        i = i + 1\n    }\n    return s\n}\nfn caller(n) {\n    return acc(map(range(0, 8), |k| k % 256), n % 8)\n}";

    #[test]
    fn a_sum_over_loops_with_counted_passes_needs_no_overflow_exit_and_one_with_uncounted_passes_does() {
        let unbounded = CARRIED_SUM.replace("n % 8)", "n)");
        let answers = [arrays::answered(CARRIED_SUM, "caller", "caller(7)"), arrays::answered(&unbounded, "caller", "caller(7)")];
        assert_eq!(answers, [arrays::ok("252"), arrays::ok("252")]);
        assert_eq!([exits(CARRIED_SUM, "acc<NumArray,Num>"), exits(&unbounded, "acc<NumArray,Num>")], [2, 5]);
    }

    #[test]
    fn a_sum_that_its_passes_can_carry_past_two_to_the_sixty_three_keeps_its_check_and_answers_exactly() {
        let full = CARRIED_SUM.replace("|k| k % 256", "|k| 255");
        let [fits, past] = ["1099511627776", "2251799813685248"].map(|by| full.replace("v[j] * 3", &format!("v[j] * {by}")));
        let answers = [arrays::answered(&fits, "caller", "caller(7)"), arrays::answered(&past, "caller", "caller(7)")];
        assert_eq!(answers, [arrays::ok("7850513022320640"), arrays::ok("16077850669712670720")]);
        assert_eq!([exits(&fits, "acc<NumArray,Num>"), exits(&past, "acc<NumArray,Num>")], [2, 4]);
    }

    const CLOSED_CONSTANT: &str = "fn f(xs) {\n    return map(xs, |v| {\n        const k = 2\n        v * k\n    })\n}";

    #[test]
    fn a_closure_holding_a_constant_is_served_as_the_interpreter_answers() {
        assert_eq!(interpreted(CLOSED_CONSTANT, "f([1, 2])"), arrays::ok("[2, 4]"));
        assert_eq!(served(CLOSED_CONSTANT, "f([1, 2])"), (arrays::ok("[2, 4]"), 1));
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

        let mut jit = hold(src, build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap());
        let round6 = |v: f64| (v * 1e6).round() / 1e6;
        assert_eq!(jit.call_num("s", &[std::f64::consts::FRAC_PI_2]).map(round6), Some(1.0));
        assert_eq!(jit.call_num("c", &[0.0]).map(round6), Some(1.0));
        assert_eq!(jit.call_num("s", &[0.0]), Some(0.0));

        let mut i = Interpreter::new();
        i.exec(src).unwrap();
        i.set_compiled_dispatch(jit.jit);
        let via_interp = i.eval("s(0)").unwrap().display();
        assert_eq!(via_interp, "0", "interpreter-routed crate call: {via_interp}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "co-compiles a shim against a local crate returning nested vectors; run with --ignored"]
    fn a_crate_function_returning_nested_vectors_is_never_read_as_a_number() {
        let src = "use crate::nested\nfn grid_of(n) {\n    return crate::nested::grid(n)\n}\nfn row_of(n) {\n    return crate::nested::row(n)\n}";
        let stmts = parse_program(src).unwrap();
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let shim_src = crate::decomposer::crate_shim::emit_shim(&calls);
        let dir = std::env::temp_dir().join(format!("acord-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("nested").join("src")).unwrap();
        std::fs::write(dir.join("nested").join("Cargo.toml"), "[package]\nname = \"nested\"\nversion = \"0.0.0\"\nedition = \"2021\"\n").unwrap();
        std::fs::write(
            dir.join("nested").join("src").join("lib.rs"),
            "pub fn grid(n: f64) -> Vec<Vec<f64>> {\n    vec![vec![n, n + 1.0], vec![n + 2.0]]\n}\npub fn row(n: f64) -> Vec<f64> {\n    vec![n, n + 1.0]\n}\n",
        )
        .unwrap();
        let manifest = "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nnested = { path = \"nested\" }\n";
        std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &shim_src).unwrap();
        let build = crate::decomposer::crate_shim::shim_cargo("cargo", &dir).args(["build", "--quiet"]).output().expect("cargo runs");
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x, "dylib" | "so" | "dll")))
            .expect("the shim builds a library");
        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("the shim loads");
        let symbols: Vec<(String, *const u8)> = calls
            .iter()
            .map(|cc| {
                let sym: libloading::Symbol<unsafe extern "C" fn()> = unsafe { lib.get(cc.mangled.as_bytes()).unwrap() };
                (cc.mangled.clone(), *sym as *const u8)
            })
            .collect();
        let mut jit = hold(src, build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap());
        let shown = |r: Option<Result<Value, String>>| r.map(|r| r.map(|v| v.display()));
        assert_eq!(shown(jit.call("row_of", &[Value::Number(2.0)])), Some(Ok("[2, 3]".to_string())));
        let refused = Err("call-on-path 'crate::nested::grid(...)' is not supported".to_string());
        assert_eq!(shown(jit.call("grid_of", &[Value::Number(2.0)])), Some(refused));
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

        let mut jit = hold(src, build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap());
        match jit.call("v", &[Value::Number(2.0)]) {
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

        let mut jit = hold(src, build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap());
        let handle = match jit.call("mk", &[Value::Number(2.0)]) {
            Some(Ok(v @ Value::Extern(_))) => v,
            other => panic!("mk should return a foreign handle, got {other:?}"),
        };
        match jit.call("lensq", &[handle]) {
            Some(Ok(Value::Number(n))) => {
                assert!((n - 12.0).abs() < 1e-4, "lensq(splat(2)) = {n} (want 12)")
            }
            other => panic!("Extern arg should dispatch through the JIT to 12, got {other:?}"),
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    struct Gone(std::path::PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    struct Built {
        _lib: std::sync::Arc<libloading::Library>,
        _dir: Gone,
    }

    fn prov(tag: &str, src: &str, module: &str) -> (Held, Built) {
        let stmts = parse_program(src).expect("the program parses");
        let calls = crate::decomposer::crate_shim::collect_crate_calls(&stmts);
        let shim = crate::decomposer::crate_shim::emit_shim(&calls);
        let dir = Gone(std::env::temp_dir().join(format!("acord-{tag}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).expect("the crate's folder is made");
        let srcfile = dir.0.join("lib.rs");
        std::fs::write(&srcfile, format!("{shim}\n{module}\n")).expect("the crate's source is written");
        let out_lib = dir.0.join(libloading::library_filename("prov"));
        let build = crate::decomposer::crate_shim::shim_rustc()
            .args(["--crate-name", "prov", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&srcfile)
            .arg("-o")
            .arg(&out_lib)
            .output()
            .expect("rustc runs");
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib = std::sync::Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("the built crate loads"));
        let symbols: Vec<(String, *const u8)> = calls
            .iter()
            .map(|cc| {
                let sym: libloading::Symbol<unsafe extern "C" fn()> = unsafe { lib.get(cc.mangled.as_bytes()) }.expect("the shim exports every call");
                (cc.mangled.clone(), *sym as *const u8)
            })
            .collect();
        let jit = Rc::new(build_with_crate(src, &symbols, Some(lib.clone())).expect("the program builds"));
        let mut interp = Interpreter::new();
        crate::decomposer::foreign_hook::CrateLayer::new(lib.clone(), crate::decomposer::crate_shim::wrapper_names(&calls)).apply(&mut interp);
        interp.exec(src).expect("the program runs");
        interp.set_compiled_dispatch(jit.clone());
        (Held { jit, interp }, Built { _lib: lib, _dir: dir })
    }

    const TICKS: &str = "pub mod prov {\n    use std::cell::Cell;\n    thread_local! { static TICKS: Cell<u64> = const { Cell::new(0) }; }\n    pub fn tick() -> f64 {\n        TICKS.with(|t| t.set(t.get() + 1));\n        1.0\n    }\n    pub fn ticks() -> f64 { TICKS.with(|t| t.get()) as f64 }\n}";

    #[test]
    #[ignore = "rustc-compiles a cdylib and crosses Vec<f64> both ways through the JIT (R2 array parity); run with --ignored"]
    fn crate_call_returning_array_drains_through_jit() {
        let src = "fn drain() {\n    return crate::provider::take()\n}\nfn sum(p) {\n    return crate::provider::total(p)\n}";
        let (mut prov, _built) = prov("arrret", src, "pub mod provider {\n    pub fn take() -> Vec<f64> { vec![1.0, 2.0, 3.0] }\n    pub fn total(v: Vec<f64>) -> f64 { v.iter().sum() }\n}");
        match prov.call("drain", &[]) {
            Some(Ok(Value::Array(a))) => {
                assert_eq!(a.len(), 3, "drain should return 3 elements, got {a:?}");
                assert!(matches!(a[0], Value::Number(n) if n == 1.0), "{a:?}");
                assert!(matches!(a[1], Value::Number(n) if n == 2.0), "{a:?}");
                assert!(matches!(a[2], Value::Number(n) if n == 3.0), "{a:?}");
            }
            other => panic!("bulk array should drain through the JIT to [1,2,3], got {other:?}"),
        }
        let arr = Value::Array(vec![Value::Number(10.0), Value::Number(20.0), Value::Number(30.0)]);
        match prov.call("sum", &[arr]) {
            Some(Ok(Value::Number(n))) => assert!((n - 60.0).abs() < 1e-9, "sum = {n}"),
            other => panic!("array arg should cross to the shim and sum to 60, got {other:?}"),
        }
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib whose calls fail and confirms compiled code raises the crate's error once; run with --ignored"]
    fn a_failing_crate_call_raises_its_error_and_runs_once() {
        let src = "fn half(x) {\n    return crate::prov::checked(x)\n}\nfn root(x) {\n    return crate::prov::strict(x)\n}\nfn once(x) {\n    return crate::prov::tick_then_fail(x)\n}\nfn seen(x) {\n    return crate::prov::ticks()\n}";
        let (mut prov, _built) = prov(
            "fault",
            src,
            "pub mod prov {\n    use std::cell::Cell;\n    thread_local! { static TICKS: Cell<u64> = const { Cell::new(0) }; }\n    pub fn checked(x: f64) -> Result<f64, String> {\n        if x < 0.0 { Err(format!(\"negative {x}\")) } else { Ok(x / 2.0) }\n    }\n    pub fn strict(x: f64) -> f64 {\n        if x < 0.0 { panic!(\"no root of {x}\") }\n        x.sqrt()\n    }\n    pub fn tick_then_fail(x: f64) -> Result<f64, String> {\n        TICKS.with(|t| t.set(t.get() + 1));\n        Err(format!(\"failed at {x}\"))\n    }\n    pub fn ticks() -> f64 { TICKS.with(|t| t.get()) as f64 }\n}",
        );
        let answers = |prov: &mut Held, name: &str, x: f64| match prov.call(name, &[Value::Number(x)]) {
            Some(Ok(Value::Number(n))) => Ok(n),
            Some(Err(e)) => Err(e),
            other => panic!("{name}({x}) gave {other:?}"),
        };
        assert_eq!(answers(&mut prov, "half", 4.0), Ok(2.0), "an Ok result is the answer");
        assert_eq!(answers(&mut prov, "half", -4.0), Err("\"negative -4\"".to_string()), "an Err raises the crate's message");
        assert_eq!(answers(&mut prov, "root", 9.0), Ok(3.0), "a call that returns is the answer");
        assert_eq!(answers(&mut prov, "root", -9.0), Err("no root of -9".to_string()), "a panic raises its message");
        assert_eq!(answers(&mut prov, "half", 4.0), Ok(2.0), "an error does not outlive the call that raised it");

        assert_eq!(prov.eval("once(1)"), Err("\"failed at 1\"".to_string()), "the compiled failure is the call's error");
        assert_eq!(answers(&mut prov, "seen", 0.0), Ok(1.0), "the failing call ran the crate once, with no rerun");
        let _ = prov.eval("once(2)");
        assert_eq!(answers(&mut prov, "seen", 0.0), Ok(2.0), "a second failing call counts too, so one means once");
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and confirms a crate call in an element write or a closure runs once per call; run with --ignored"]
    fn a_crate_call_in_an_element_write_or_a_closure_runs_once_per_call() {
        let src = "fn stored(x) {\n    let a = [0]\n    a[0] = crate::prov::tick()\n    return x + 1\n}\nfn mapped(xs) {\n    let ticked = map(xs, |k| crate::prov::tick())\n    return len(xs)\n}\nfn seen(x) {\n    return crate::prov::ticks()\n}";
        let (mut prov, _built) = prov("once", src, TICKS);
        let answers = ["stored(4)", "seen(0)", "mapped([1, 2])", "seen(0)"].map(|call| prov.eval(call));
        let ok = |shown: &str| Ok::<String, String>(shown.to_string());
        assert_eq!(answers, [ok("5"), ok("1"), ok("2"), ok("3")]);
    }

    const TICKED_PAST_EXACT: &str = "fn after(n) {\n    let big = n * n * n * n\n    let d = (big + n) - big\n    return d + crate::prov::tick()\n}\nfn before(n) {\n    let t = crate::prov::tick()\n    let big = n * n * n * n\n    let d = (big + n) - big\n    return d + t\n}\nfn inner(x) {\n    return crate::prov::tick() + x + none()\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn outer(n) {\n    let t = inner(0)\n    let big = n * n * n * n\n    let d = (big + n) - big\n    return d + t\n}\nfn seen(x) {\n    return crate::prov::ticks()\n}";

    #[test]
    #[ignore = "rustc-compiles a cdylib and confirms a float run past 2^53 calls a crate once or refuses to call it twice; run with --ignored"]
    fn a_crate_call_past_two_to_the_fifty_three_runs_once_and_a_redo_that_would_repeat_one_is_refused() {
        let (mut prov, _built) = prov("past-exact", TICKED_PAST_EXACT, TICKS);
        let refused = Err(crate::decomposer::callrt::crate_before_past_exact());
        let calls = ["after(3)", "seen(0)", "after(300000)", "seen(0)", "before(3)", "seen(0)", "before(300000)", "seen(0)", "outer(3)", "seen(0)", "outer(300000)", "seen(0)"];
        let answers = calls.map(|call| prov.eval(call));
        let ok = |shown: &str| Ok::<String, String>(shown.to_string());
        assert_eq!(answers, [ok("4"), ok("1"), ok("300001"), ok("2"), ok("4"), ok("3"), refused.clone(), ok("4"), ok("4"), ok("5"), refused, ok("6")]);
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib whose verb returns () and confirms a unit crate call runs once and yields Value::Void, not a leaked handle; run with --ignored"]
    fn unit_returning_crate_call_runs_once_and_yields_void() {
        let src = "fn redraw(n) {\n    crate::prov::tick()\n    crate::prov::tick()\n    crate::prov::tick()\n}\nfn ticks(n) {\n    return crate::prov::count()\n}";
        let (mut prov, _built) = prov(
            "unitret",
            src,
            "pub mod prov {\n    use std::cell::Cell;\n    thread_local! { static TICKS: Cell<u64> = const { Cell::new(0) }; }\n    pub fn tick() { TICKS.with(|t| t.set(t.get() + 1)); }\n    pub fn count() -> f64 { TICKS.with(|t| t.get()) as f64 }\n}",
        );
        match prov.call("redraw", &[Value::Number(0.0)]) {
            Some(Ok(Value::Void)) => {}
            other => panic!("a unit-returning side-effecting verb must yield Value::Void, got {other:?}"),
        }
        match prov.call("ticks", &[Value::Number(0.0)]) {
            Some(Ok(Value::Number(n))) => assert_eq!(n, 3.0, "redraw ran its three verbs exactly once"),
            other => panic!("count() should read back 3 ticks, got {other:?}"),
        }
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and crosses String both ways through the JIT (R2 string parity); run with --ignored"]
    fn crate_call_crosses_strings_both_ways() {
        let src = "fn greet() {\n    return crate::prov::hello()\n}\nfn shout(s) {\n    return crate::prov::upper(s)\n}";
        let (mut prov, _built) = prov("strboth", src, "pub mod prov {\n    pub fn hello() -> String { \"hi\".to_string() }\n    pub fn upper(s: String) -> String { s.to_uppercase() }\n}");
        match prov.call("greet", &[]) {
            Some(Ok(Value::Str(s))) => assert_eq!(s, "hi", "String return should cross to Value::Str"),
            other => panic!("String return should cross the shim to Value::Str(\"hi\"), got {other:?}"),
        }
        match prov.call("shout", &[Value::Str("abc".to_string())]) {
            Some(Ok(Value::Str(s))) => assert_eq!(s, "ABC", "String arg should cross in and upcase"),
            other => panic!("String arg should cross to the shim and upcase to ABC, got {other:?}"),
        }
    }

    #[test]
    fn bool_returning_fn_dispatches_as_bool() {
        let mut jit = held("fn positive(x) {\n    return x > 0\n}");
        assert_eq!(jit.call_num("positive", &[5.0]), Some(1.0));
        assert_eq!(jit.call_num("positive", &[-3.0]), Some(0.0));
        assert!(matches!(jit.call("positive", &[Value::Number(5.0)]), Some(Ok(Value::Bool(true)))));
        assert!(matches!(jit.call("positive", &[Value::Number(-3.0)]), Some(Ok(Value::Bool(false)))));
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
        let mut jit = held(src);
        assert_eq!(jit.call_num("recip", &[4.0]), Some(0.25));
        assert_eq!(jit.call_num("recip", &[0.0]), None);

        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        let interp_errs = a.eval("recip(0)").is_err();
        let mut b = Interpreter::new();
        b.exec(src).unwrap();
        b.set_compiled_dispatch(jit.jit);
        let jit_errs = b.eval("recip(0)").is_err();
        assert!(interp_errs && jit_errs, "interp={interp_errs} jit={jit_errs}");
    }

    use crate::decomposer::foreign_hook::HookAbi;

    extern "C" fn probe_shim(out: *mut HookAbi, args: *const HookAbi, n: usize) {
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

        use crate::decomposer::crate_shim::{ABI_OFF_HANDLE as OFF_HANDLE, ABI_OFF_NUM as OFF_NUM, ABI_OFF_TAG as OFF_TAG, ABI_SIZE};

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
        let mut jit = held("fn label(n) {\n    return \"row \" + n\n}");
        assert!(
            matches!(jit.call("label", &[Value::Number(5.0)]), Some(Ok(Value::Str(ref s))) if s == "row 5")
        );
    }

    #[test]
    fn string_param_dispatches_via_monomorphization() {
        let mut jit = held("fn f(n) {\n    return \"x\" + n\n}");
        assert!(
            matches!(jit.call("f", &[Value::Str("hi".to_string())]), Some(Ok(Value::Str(ref s))) if s == "xhi")
        );
        assert!(
            matches!(jit.call("f", &[Value::Number(5.0)]), Some(Ok(Value::Str(ref s))) if s == "x5")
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
        assert_eq!(held(src).call_num("f", &[4.0]), Some(8.0));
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
        let mut jit = held("fn make() {\n    return [1, 2, 3]\n}");
        match jit.call("make", &[]) {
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

    const CLIPPED: &str = "fn clip(v, lo, hi) {\n    if (GUARD) { return lo }\n    if (v > hi) { return hi }\n    return v\n}";

    #[test]
    fn a_chain_of_returns_guarded_by_comparisons_is_selects_and_one_guarded_by_a_division_is_branches() {
        let clamps = CLIPPED.replace("GUARD", "v < lo");
        let at = |v: f64| [Value::Number(v), Value::Number(2.0), Value::Number(255.0)];
        let answers = [0 - 3, 300, 7].map(|v| compiled(&clamps, "clip", &at(f64::from(v))));
        assert_eq!(answers, ["2", "255", "7"].map(|s| Some(Ok(s.to_string()))));
        let chosen = |src: &str| ["brif", " select", " smin"].map(|op| integer_clif(src, "clip").matches(op).count());
        assert_eq!(chosen(&clamps), [0, 1, 1], "v < lo, then v > hi, the second a least");
        let divides = CLIPPED.replace("GUARD", "v / lo < 1");
        assert_eq!(compiled(&divides, "clip", &at(1.0)), Some(Ok("2".to_string())));
        assert_eq!(chosen(&divides), [1, 1, 1], "v / lo can fail, so its check stays a branch ahead of the select");
    }

    const INLINED_CHOICES: &str = "fn clip(v, lo, hi) {\n    if (v < lo) { return lo }\n    if (v > hi) { return hi }\n    return v\n}\nfn first(a, b, c) {\n    if (a < b) { return a }\n    return c\n}\nfn f(x, y) {\n    return CALL\n}";

    #[test]
    fn a_clamp_inlined_into_its_caller_is_selects_and_a_two_way_choice_keeps_its_branch() {
        let clamped = INLINED_CHOICES.replace("CALL", "clip(x, 0, y)");
        let at = |x: f64| [Value::Number(x), Value::Number(9.0)];
        let answers = [-4.0, 12.0, 5.0].map(|x| compiled(&clamped, "f", &at(x)));
        assert_eq!(answers, ["0", "9", "5"].map(|s| Some(Ok(s.to_string()))));
        let branches = |src: &str| integer_clif(src, "f").matches("brif").count();
        assert_eq!(branches(&clamped), 0, "x below 0, x above y, or x");
        let first = INLINED_CHOICES.replace("CALL", "first(x, y, 3)");
        assert_eq!(compiled(&first, "f", &at(4.0)), Some(Ok("4".to_string())));
        assert_eq!(branches(&first), 1, "x below y, or 3");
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

    const SAME: &str = "fn listed(n) {\n    return [n, 5] == [3, 5]\n}\nfn fielded(n) {\n    return {a: n, b: [n]} == {a: 3, b: [3]}\n}";

    #[test]
    fn compiled_code_compares_arrays_and_structs_by_value_as_the_interpreter_does() {
        let at = |x: f64| [Value::Number(x)];
        let answer = |s: &str| Some(Ok(s.to_string()));
        for name in ["listed", "fielded"] {
            assert_eq!(interpreted(SAME, &format!("{name}(3)")), Ok("true".to_string()));
            assert_eq!(compiled(SAME, name, &at(3.0)), answer("true"));
            assert_eq!(interpreted(SAME, &format!("{name}(4)")), Ok("false".to_string()));
            assert_eq!(compiled(SAME, name, &at(4.0)), answer("false"));
        }
    }

    const SWEPT: &str = "fn gap(signal, lag) -> float {\n    let total: float = 0.0\n    let i = 0\n    while i + lag < len(signal) {\n        let d = signal[i] - signal[i + lag]\n        total = total + d * d\n        i = i + 1\n    }\n    return total\n}\nfn sweep(signal) {\n    let sum = 0\n    let lag = 1\n    while lag < 4 {\n        sum = sum + gap(signal, lag)\n        lag = lag + 1\n    }\n    return sum\n}";

    fn tiered(src: &str, call: &str) -> (Result<String, String>, u32, u32) {
        let before = dynamic_runs();
        let (out, served) = served(src, call);
        (out, served, dynamic_runs() - before)
    }

    #[test]
    fn a_typed_call_with_an_array_reaches_a_typed_callee_built_on_first_call_and_a_builtin_it_does_not_lower_is_called_on_values() {
        assert_eq!(tiered(SWEPT, "sweep([1, 4, 2, 8])"), (Ok("115".to_string()), 1, 0));
        let sorted = SWEPT.replace("    return total\n}", "    return total * len(sort([1]))\n}");
        assert_eq!(tiered(&sorted, "sweep([1, 4, 2, 8])"), (Ok("115".to_string()), 1, 0));
    }

    #[test]
    fn a_callee_built_on_first_call_shows_its_compiled_types_once_its_caller_has_run() {
        let jit = Rc::new(build(SWEPT).unwrap());
        let mut interp = Interpreter::new();
        interp.exec(SWEPT).unwrap();
        interp.set_compiled_dispatch(jit.clone());
        assert_eq!(jit.compiled_types(&interp, "gap"), Vec::<CompiledTypes>::new());
        interp.eval("sweep([1, 4, 2, 8])").unwrap();
        let shown: Vec<(BTreeMap<String, String>, String)> = jit
            .compiled_types(&interp, "gap")
            .into_iter()
            .map(|t| (t.vars.into_iter().filter(|(v, _)| v == "signal" || v == "total").collect(), t.returns))
            .collect();
        let vars = BTreeMap::from([("signal".to_string(), "array of a64".to_string()), ("total".to_string(), "a64".to_string())]);
        assert_eq!(shown, vec![(vars, "a64".to_string())]);
    }

    const GROWN_DYNAMIC: &str = "fn grow(n) {\n    let unit = len(flatten([[1]]))\n    let a = [7]\n    let k = 0\n    while k < n {\n        a = push(a, len(a) * unit)\n        k = k + 1\n    }\n    return a\n}";

    #[test]
    fn a_dynamic_push_into_its_own_array_reads_the_value_first_and_a_host_push_still_answers() {
        assert_eq!(interpreted(GROWN_DYNAMIC, "grow(3)"), Ok("[7, 1, 2, 3]".to_string()));
        assert_eq!(tiered(GROWN_DYNAMIC, "grow(3)"), (Ok("[7, 1, 2, 3]".to_string()), 1, 1));
        let mut interp = Interpreter::new();
        interp.register_builtin("push", |_, _| Ok(Value::Str("hosted".into())));
        interp.exec(GROWN_DYNAMIC).unwrap();
        let count = counting::count_dispatch(&mut interp, Rc::new(build(GROWN_DYNAMIC).unwrap()));
        assert_eq!((interp.eval("grow(2)").map(|v| v.display()).map_err(|e| e.to_string()), count.get()), (Ok("hosted".to_string()), 1));
    }

    const SECOND_NAME: &str = "fn f() {\n    let p = {x: 1}\n    let q = p\n    q.x = 2\n    return [p.x, q.x]\n}";
    const SECOND_ELEMENT: &str = "fn f() {\n    let nodes = [{r: 1}, {r: 2}]\n    let b = nodes\n    b[0].r = 5\n    return [nodes[0].r, b[0].r]\n}";
    const HANDED_ON: &str = "fn bump(p) {\n    p.x = 5\n    return p.x\n}\nfn f() {\n    let a = {x: 1}\n    let b = bump(a)\n    return [a.x, b]\n}";

    #[test]
    fn a_dynamic_write_through_a_second_name_leaves_the_first() {
        assert_eq!(
            [SECOND_NAME, SECOND_ELEMENT, HANDED_ON].map(|src| tiered(src, "f()")),
            [
                (Ok("[1, 2]".to_string()), 1, 1),
                (Ok("[1, 5]".to_string()), 1, 1),
                (Ok("[1, 5]".to_string()), 1, 0),
            ],
        );
        let first = |src: &str| src.replace("    q.x = 2", "    p.x = 2").replace("    b[0].r = 5", "    nodes[0].r = 5");
        assert_eq!(
            [first(SECOND_NAME), first(SECOND_ELEMENT)].map(|src| tiered(&src, "f()")),
            [(Ok("[2, 1]".to_string()), 1, 1), (Ok("[5, 1]".to_string()), 1, 1)],
        );
    }

    struct Controller(RefCell<HashMap<String, Value>>);

    impl acord_core::interp::InterpreterHook for Controller {
        fn name(&self) -> &str { "controller" }
        fn resolve_ident(&self, _i: &Interpreter, name: &str) -> Option<Result<Value, String>> {
            (name == "ctl").then(|| Ok(Value::Extern(ExternHandle { kind: "ctl".into(), id: 1 })))
        }
        fn extern_field_get(&self, _h: &ExternHandle, field: &str) -> Option<Value> {
            self.0.borrow().get(field).cloned()
        }
        fn extern_field_set(&self, _h: &ExternHandle, field: &str, v: Value) -> Option<Result<(), String>> {
            self.0.borrow_mut().insert(field.to_string(), v);
            Some(Ok(()))
        }
    }

    const BUMPED: &str = "fn bump(by) {\n    ctl.n = ctl.n + by\n    return ctl.n\n}";

    #[test]
    fn a_dynamic_write_to_a_name_a_hook_declares_goes_through_to_the_hook() {
        let run = |src: &str| {
            let mut interp = Interpreter::new();
            interp.register_hook(Rc::new(Controller(RefCell::new(HashMap::new())))).expect("the hook registers");
            interp.exec("ctl.n = 1").expect("the hook takes the first write");
            interp.exec(src).expect("the source defines");
            let count = counting::count_dispatch(&mut interp, Rc::new(build(src).expect("the source builds")));
            let ran = interp.eval("bump(2)").map(|v| v.display()).map_err(|e| e.to_string());
            (ran, interp.eval("ctl.n").map(|v| v.display()).map_err(|e| e.to_string()), count.get())
        };
        assert_eq!(
            [run(BUMPED), run(&BUMPED.replace("ctl", "other"))],
            [
                (Ok("3".to_string()), Ok("3".to_string()), 1),
                (Err("undefined variable 'other'".to_string()), Ok("1".to_string()), 1),
            ],
        );
    }

    const LAST_LETTER: &str = "fn last(s) {\n    return s[len(s) - 1]\n}";

    #[test]
    fn compiled_text_counts_the_characters_its_index_reaches() {
        assert_eq!(
            [served(LAST_LETTER, "last(\"héllo\")"), served(LAST_LETTER, "last(\"hello\")")],
            [(Ok("o".to_string()), 1), (Ok("o".to_string()), 1)],
        );
        assert_eq!(interpreted(LAST_LETTER, "last(\"héllo\")"), Ok("o".to_string()));
    }

    const NOT_WHOLE: &str = "fn at(xs, i) {\n    return xs[i]\n}\nfn spanned(a) {\n    return len(range(a, 3))\n}\nfn looped(a) {\n    let s = 0\n    for i in a..3 {\n        s = s + 1\n    }\n    return s\n}\nfn fill(k) {\n    let xs = [0, 0, 0]\n    while k < 3 {\n        xs[k] = 1\n        k = k + 1\n    }\n    return xs\n}";

    #[test]
    fn compiled_code_refuses_an_index_or_a_range_bound_that_is_not_whole_as_the_interpreter_does() {
        let calls = [
            "at([10, 20, 30], 1)",
            "at([10, 20, 30], 1.7)",
            "spanned(0)",
            "spanned(0.5)",
            "looped(0)",
            "looped(0.5)",
            "fill(0)",
            "fill(0.5)",
            "fill(3.5)",
        ];
        let wanted = [
            Ok("20".to_string()),
            Err("index must be a whole number, got 1.7".to_string()),
            Ok("3".to_string()),
            Err("range bounds must be whole numbers, got 0.5".to_string()),
            Ok("3".to_string()),
            Err("range bounds must be whole numbers, got 0.5".to_string()),
            Ok("[1, 1, 1]".to_string()),
            Err("index must be a whole number, got 0.5".to_string()),
            Ok("[0, 0, 0]".to_string()),
        ];
        assert_eq!(calls.map(|call| interpreted(NOT_WHOLE, call)), wanted);
        assert_eq!(calls.map(|call| served(NOT_WHOLE, call).0), wanted);
        assert_eq!(calls.map(|call| served(NOT_WHOLE, call).1), [1; 9]);
    }

    const BY_ZERO: &str = "fn rem(a, b) {\n    return a % b\n}\nfn divides(a, b) {\n    if (a % b == 0) {\n        return 1\n    }\n    return 0\n}";

    #[test]
    fn compiled_code_fails_a_remainder_by_zero_as_the_interpreter_does() {
        let calls = ["rem(7, 2)", "rem(7, 0)", "rem(7.5, 0)", "divides(6, 3)", "divides(6, 0)", "divides(6.5, 0)", "divides(7, 2)"];
        let modulo = Err("modulo by zero".to_string());
        let wanted = [Ok("1".to_string()), modulo.clone(), modulo.clone(), Ok("1".to_string()), modulo.clone(), modulo, Ok("0".to_string())];
        assert_eq!(calls.map(|call| interpreted(BY_ZERO, call)), wanted);
        assert_eq!(calls.map(|call| served(BY_ZERO, call)), wanted.map(|answer| (answer, 1)));
    }

    const CALLERS: &str = "let g = 1\nfn show() {\n    return x + g\n}\nfn outer() {\n    let x = 5\n    return show()\n}";

    #[test]
    fn a_function_reads_the_globals_and_never_its_callers_variables_in_either_tier() {
        let unseen = Err("undefined variable 'x'".to_string());
        assert_eq!([interpreted(CALLERS, "outer()"), served(CALLERS, "outer()").0], [unseen.clone(), unseen]);
        let global = format!("{CALLERS}\nlet x = 3");
        assert_eq!([interpreted(&global, "outer()"), served(&global, "outer()").0], [Ok("4".to_string()), Ok("4".to_string())]);
    }

    const SORTED_VALUES: &str = "let inf = 1e308 * 10\nfn sorted(xs) {\n    return sort(xs)\n}\nfn kept(xs) {\n    return distinct(xs)\n}\nfn sorted_count(xs) {\n    let s = sort(xs)\n    return len(s) + s[0]\n}";

    #[test]
    fn sort_and_distinct_run_typed_and_answer_as_the_interpreter_does() {
        let calls = [
            "sorted([3, 1, 2, 1])",
            "sorted([inf - inf, 3, -inf, 0.0, -0.0, 1.5])",
            "sorted([true, false, true])",
            "sorted([\"b\", \"a\", \"c\"])",
            "kept([3, 1, 3, 2, 1])",
            "kept([0.0, -0.0, inf - inf, inf - inf, 2.5])",
            "kept([\"a\", \"b\", \"a\"])",
            "sorted_count([5, 4, 9])",
        ];
        let answers = calls.map(|call| (interpreted(SORTED_VALUES, call), tiered(SORTED_VALUES, call)));
        for (call, (interp, (served, count, dynamic))) in calls.iter().zip(&answers) {
            assert_eq!((served, *count, *dynamic), (interp, 1, 0), "{call} runs typed and answers as the interpreter does");
        }
        assert_eq!(
            answers.map(|(interp, _)| interp),
            [
                Ok("[1, 1, 2, 3]".to_string()),
                Ok("[-inf, 0, 0, 1.5, 3, NaN]".to_string()),
                Ok("[false, true, true]".to_string()),
                Ok("[\"a\", \"b\", \"c\"]".to_string()),
                Ok("[3, 1, 2]".to_string()),
                Ok("[0, NaN, NaN, 2.5]".to_string()),
                Ok("[\"a\", \"b\"]".to_string()),
                Ok("7".to_string()),
            ],
        );
    }

    const UNSETTLED: &str = "let scale = 3\nfn grade(n) {\n    let label = 0\n    if n > 2 {\n        label = \"many\"\n    }\n    return label\n}\nfn expect(x) {\n    if x > 1 {\n        return \"big\"\n    }\n    return x > 0\n}\nfn before(s) {\n    return s < \"m\"\n}\nfn scaled(x) {\n    return x * scale\n}\nfn mismatch(x) {\n    let y = \"a\"\n    y = x\n    return y - \"b\"\n}\nfn counted(n) {\n    let i = 0\n    let total = 0\n    while i < n {\n        total = total + i\n        i = i + 1\n    }\n    if total > 3 {\n        i = \"lots\"\n    }\n    return i\n}\nfn listed(flag) {\n    let items = [1, 2, 3]\n    if flag {\n        items = [\"a\", \"b\", \"c\", \"d\"]\n    }\n    let out = 0\n    for item in items {\n        out = out + 1\n        if out > 3 {\n            return item\n        }\n    }\n    return out\n}";

    #[test]
    fn a_value_with_no_single_kind_runs_typed_boxed_alone_and_answers_as_the_interpreter_does() {
        let calls = [
            "grade(1)",
            "grade(5)",
            "expect(5)",
            "expect(0.5)",
            "expect(-1)",
            "before(\"a\")",
            "before(\"z\")",
            "scaled(2)",
            "mismatch(1)",
            "counted(2)",
            "counted(4)",
            "listed(0)",
            "listed(1)",
        ];
        for call in calls {
            let before = super::super::dynrt::outstanding();
            assert_eq!(tiered(UNSETTLED, call), (interpreted(UNSETTLED, call), 1, 0), "{call} runs typed and answers as the interpreter does");
            assert_eq!(super::super::dynrt::outstanding(), before, "{call} gives back every value it boxed");
        }
        assert_eq!(
            calls.map(|call| interpreted(UNSETTLED, call)),
            [
                Ok("0".to_string()),
                Ok("many".to_string()),
                Ok("big".to_string()),
                Ok("true".to_string()),
                Ok("false".to_string()),
                Err("type error: cannot apply Lt to \"str\" and \"str\"".to_string()),
                Err("type error: cannot apply Lt to \"str\" and \"str\"".to_string()),
                Ok("6".to_string()),
                Err("type error: cannot apply Sub to \"number\" and \"str\"".to_string()),
                Ok("2".to_string()),
                Ok("lots".to_string()),
                Ok("3".to_string()),
                Ok("d".to_string()),
            ],
        );
    }

    const STEPPED: &str = "let step = 7\nlet on = true\nfn stepped(n) {\n    let total = 0\n    let i = 0\n    while i < n {\n        total = total + i % step\n        i = i + 1\n    }\n    if on {\n        return total\n    }\n    return 0\n}";

    #[test]
    fn a_global_is_read_once_as_its_kind_and_a_global_that_changes_kind_hands_the_call_back() {
        let mut interp = Interpreter::new();
        interp.exec(STEPPED).unwrap();
        let count = counting::count_dispatch(&mut interp, Rc::new(build(STEPPED).unwrap()));
        let mut answered = |change: &str| {
            interp.exec(change).unwrap();
            let before = (count.get(), dynamic_runs());
            let out = interp.eval("stepped(10)").map(|v| v.display()).map_err(|e| e.to_string());
            (out, count.get() - before.0, dynamic_runs() - before.1)
        };
        let answers = ["step = 7", "step = 3", "step = \"x\"", "step = 7\non = false"].map(&mut answered);
        let changed = ["step = 7", "step = 3", "step = \"x\"", "step = 7\non = false"].map(|change| interpreted(&format!("{STEPPED}\n{change}"), "stepped(10)"));
        assert_eq!(answers.clone().map(|(out, _, _)| out), changed, "each call answers as the interpreter does");
        assert_eq!(
            answers,
            [
                (Ok("24".to_string()), 1, 0),
                (Ok("9".to_string()), 1, 0),
                (Err("type error: cannot apply Mod to \"number\" and \"str\"".to_string()), 1, 1),
                (Ok("0".to_string()), 1, 0),
            ],
        );
    }

    const REFUSED_CALLEE: &str = "fn filled(count, value) {\n    return map(range(0, count), |k| value)\n}\nfn frame_size() {\n    return 4\n}\nfn hop_size() {\n    return 2\n}\nfn level(signal, start) {\n    let total = 0.0\n    let i = start\n    while i < start + frame_size() {\n        total = total + signal[i] * signal[i]\n        i = i + 1\n    }\n    return sqrt(total / frame_size())\n}\nfn levels(signal) {\n    let count = floor((len(signal) - frame_size()) / hop_size()) + 1\n    let out = filled(count, 0.0)\n    let k = 0\n    while k < count {\n        out[k] = level(signal, k * hop_size())\n        k = k + 1\n    }\n    return out\n}\nfn top(signal) {\n    let heard = levels(signal)\n    return heard[0]\n}";

    #[test]
    fn a_variant_refused_while_variants_grow_is_not_taken_for_its_seed_by_its_callers() {
        let calls = ["top([2, 2, 2, 2, 4, 4])", "levels([2, 2, 2, 2, 4, 4])"];
        for call in calls {
            assert_eq!(tiered(REFUSED_CALLEE, call), (interpreted(REFUSED_CALLEE, call), 1, 0), "{call} runs typed and answers as the interpreter does");
        }
        assert_eq!(calls.map(|call| interpreted(REFUSED_CALLEE, call)), [Ok("2".to_string()), Ok("[2, 3.1622776602]".to_string())]);
    }

    const METHODS: &str = "fn cycled(xs, n) {\n    let total = 0\n    let i = 0\n    while i < n {\n        total = total + xs[i % xs.len()]\n        i = i + 1\n    }\n    return total + xs.sum()\n}\nfn tagged() {\n    let p = {__type: \"P\", a: 1}\n    return p.sum()\n}\nfn either(flag) {\n    let v = [1, 2]\n    if flag {\n        v = {__type: \"P\", a: 1}\n    }\n    return v.sum()\n}";
    const OWN_LEN: &str = "impl P {\n    fn len(self) {\n        return 7\n    }\n}\nfn measured(p) {\n    return p.len()\n}";

    #[test]
    fn a_method_on_anything_but_a_struct_runs_typed_as_its_free_builtin_and_one_on_a_struct_or_value_does_not() {
        let typed = ["cycled([1, 2, 3], 7)"];
        let refused = ["tagged()", "either(0)", "either(1)"];
        for call in typed {
            assert_eq!(tiered(METHODS, call), (interpreted(METHODS, call), 1, 0), "{call} runs typed and answers as the interpreter does");
        }
        for call in refused {
            assert_eq!(tiered(METHODS, call), (interpreted(METHODS, call), 1, 1), "{call} runs on the dynamic tier and answers as the interpreter does");
        }
        let own = "measured({__type: \"P\"})";
        assert_eq!(tiered(OWN_LEN, own), (interpreted(OWN_LEN, own), 2, 2), "a method an impl defines is that method");
        assert_eq!(
            [typed.as_slice(), refused.as_slice()].concat().into_iter().map(|call| interpreted(METHODS, call)).chain([interpreted(OWN_LEN, own)]).collect::<Vec<_>>(),
            vec![
                Ok("19".to_string()),
                Err("no method 'sum' on type 'P'".to_string()),
                Ok("3".to_string()),
                Err("no method 'sum' on type 'P'".to_string()),
                Ok("7".to_string()),
            ],
        );
    }

    const UNSET: &str = "let y = 1\nlet n: int = 1\nfn shadowed(c) {\n    if len(c) > 0 {\n        let y = 2\n    }\n    return y\n}\nfn missing(c) {\n    if len(c) > 0 {\n        let z = 2\n    }\n    return z\n}\nfn declared(xs) {\n    n = len(xs) + 0.5\n    return n\n}";

    #[test]
    fn a_local_the_body_may_not_have_set_reads_what_the_interpreter_reads_and_a_declared_global_keeps_its_type() {
        let calls = [("shadowed([1])", 0), ("shadowed([])", 0), ("missing([])", 0), ("declared([1])", 1)];
        for (call, dynamic) in calls {
            assert_eq!(tiered(UNSET, call), (interpreted(UNSET, call), 1, dynamic), "{call} answers as the interpreter does");
        }
        assert_eq!(
            calls.map(|(call, _)| interpreted(UNSET, call)),
            [
                Ok("2".to_string()),
                Ok("1".to_string()),
                Err("undefined variable 'z'".to_string()),
                Err("cannot assign 1.5 to 'n' (declared int); value left unchanged".to_string()),
            ],
        );
    }

    const REKINDED: &str = "fn step(x) {\n    if x < 0 {\n        x = \"negative\"\n        return 0\n    }\n    return x % 7\n}\nfn named(flag) {\n    if flag {\n        flag = \"set\"\n    }\n    return flag\n}";

    #[test]
    fn a_parameter_given_another_kind_runs_typed_split_where_its_reads_allow_and_boxed_at_entry_where_they_do_not() {
        let calls = ["step(12)", "step(-1)", "named(true)", "named(false)"];
        for call in calls {
            let before = super::super::dynrt::outstanding();
            assert_eq!(tiered(REKINDED, call), (interpreted(REKINDED, call), 1, 0), "{call} runs typed and answers as the interpreter does");
            assert_eq!(super::super::dynrt::outstanding(), before, "{call} gives back every value it boxed");
        }
        assert_eq!(calls.map(|call| interpreted(REKINDED, call)), [Ok("5".to_string()), Ok("0".to_string()), Ok("set".to_string()), Ok("false".to_string())]);
        assert_eq!(
            [types_of(REKINDED, "step"), types_of(REKINDED, "named")],
            [compiled_as(&[("x", "a64 or str")], "a64"), compiled_as(&[("flag", "any")], "any")],
        );
    }

    const LEARNED: &str = "fn tri(n) {\n    if n < 0 {\n        return \"negative\"\n    }\n    if n == 0 {\n        return 0\n    }\n    return n + tri(n - 1)\n}\nfn drive(k) {\n    let s = 0\n    let i = 0\n    while i < k {\n        s = s + tri(5)\n        i = i + 1\n    }\n    return s\n}";

    #[test]
    fn a_function_returning_one_kind_on_every_run_so_far_is_rebuilt_for_it_and_handed_back_when_it_gives_another() {
        let jit = Rc::new(build(LEARNED).unwrap());
        let mut interp = Interpreter::new();
        interp.exec(LEARNED).unwrap();
        let count = counting::count_dispatch(&mut interp, jit.clone());
        let mut run = |call: &str| {
            let before = (count.get(), dynamic_runs());
            let out = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            let returns: Vec<String> = jit.compiled_types(&interp, "tri").into_iter().map(|t| t.returns).collect();
            (out, count.get() - before.0, dynamic_runs() - before.1, returns)
        };
        let calls = ["drive(3)", "drive(3)", "tri(-1)", "drive(2)"];
        let answers = calls.map(&mut run);
        assert_eq!(answers.clone().map(|(out, ..)| out), calls.map(|call| interpreted(LEARNED, call)), "each call answers as the interpreter does");
        assert_eq!(
            answers.map(|(out, served, dynamic, returns)| (out, served, dynamic, returns)),
            [
                (Ok("45".to_string()), 1, 0, Vec::new()),
                (Ok("45".to_string()), 1, 0, vec!["a64".to_string()]),
                (Ok("negative".to_string()), 1, 1, Vec::new()),
                (Ok("30".to_string()), 1, 0, Vec::new()),
            ],
        );
    }

    const TAKEN: &str = "fn first_two(xs) {\n    let total = 0\n    for y in take(xs, 2) {\n        total = total + y\n    }\n    return total * 10 + len(xs)\n}";

    #[test]
    fn a_pure_builtin_the_typed_tier_does_not_lower_runs_from_typed_code_on_values() {
        let calls = ["first_two([4, 5, 6])", "first_two([7])"];
        for call in calls {
            let before = super::super::dynrt::outstanding();
            assert_eq!(tiered(TAKEN, call), (interpreted(TAKEN, call), 1, 0), "{call} runs typed and answers as the interpreter does");
            assert_eq!(super::super::dynrt::outstanding(), before, "{call} gives back every value it boxed");
        }
        assert_eq!(calls.map(|call| interpreted(TAKEN, call)), [Ok("93".to_string()), Ok("71".to_string())]);
    }

    const PURE_CALLEES: &str = "fn ordered(xs) {\n    return sort_by(xs, |x| 0 - x)\n}\nfn noted(x) {\n    let r = rand()\n    return x\n}\nfn top(xs, n) {\n    let total = 0\n    let i = 0\n    while i < n {\n        total = total + i\n        i = i + 1\n    }\n    return total + ordered(xs)[0]\n}\nfn noisy(n) {\n    return noted(n) + 1\n}";

    #[test]
    fn a_typed_function_calls_a_pure_function_the_typed_tier_does_not_take_and_one_calling_an_impure_function_does_not_run_typed() {
        assert_eq!(tiered(PURE_CALLEES, "top([3, 9, 4], 4)"), (interpreted(PURE_CALLEES, "top([3, 9, 4], 4)"), 1, 0));
        assert_eq!(tiered(PURE_CALLEES, "noisy(2)"), (interpreted(PURE_CALLEES, "noisy(2)"), 1, 1));
        assert_eq!([interpreted(PURE_CALLEES, "top([3, 9, 4], 4)"), interpreted(PURE_CALLEES, "noisy(2)")], [Ok("15".to_string()), Ok("3".to_string())]);
    }

    const PARTIALS: &str = "fn tone(partials, rate, count) {\n    let out = []\n    let i = 0\n    while i < count {\n        let total = 0.0\n        for partial in partials {\n            total = total + partial.level * partial.freq * i / rate\n        }\n        out = push(out, total)\n        i = i + 1\n    }\n    return out\n}\nfn loudest(partials) {\n    let best = partials[0]\n    for p in partials {\n        if p.level > best.level {\n            best = p\n        }\n    }\n    return best.freq\n}";

    #[test]
    fn an_array_of_structs_runs_typed_and_answers_as_the_interpreter_does() {
        let calls = [
            "tone([{freq: 2, level: 1}, {freq: 4, level: 0.5}], 8, 3)",
            "loudest([{freq: 2, level: 1}, {freq: 4, level: 3}, {freq: 6, level: 2}])",
        ];
        for call in calls {
            assert_eq!(tiered(PARTIALS, call), (interpreted(PARTIALS, call), 1, 0), "{call} runs typed and answers as the interpreter does");
        }
        assert_eq!(calls.map(|call| interpreted(PARTIALS, call)), [Ok("[0, 0.5, 1]".to_string()), Ok("4".to_string())]);
    }

    const FIELD_THEN_INDEX: &str = "fn f(items) {\n    let p = {items: items}\n    p.items[0] = 9\n    return p\n}";

    #[test]
    fn a_dynamic_index_after_a_field_writes_the_array_the_field_holds() {
        assert_eq!(
            [tiered(FIELD_THEN_INDEX, "f([1, 2])"), tiered(FIELD_THEN_INDEX, "f(3)")],
            [(Ok("{items: [9, 2]}".to_string()), 1, 1), (Err("cannot index into number".to_string()), 1, 1)],
        );
        assert_eq!(interpreted(FIELD_THEN_INDEX, "f(3)"), Err("cannot index into number".to_string()));
    }

    const ORDERED: &str = "fn at(order, n) {\n    order.push(n)\n    return n\n}\nfn f(order) {\n    let a = [[0, 0], [0, 0]]\n    a[at(order, 1)][at(order, 0)] = 5\n    return [history(order), a]\n}";

    #[test]
    fn a_dynamic_assignment_evaluates_its_indices_left_to_right() {
        let run = |src: &str| {
            let mut interp = Interpreter::new();
            interp.exec("enable ring").expect("rings enable");
            interp.exec(src).expect("the source defines");
            let count = counting::count_dispatch(&mut interp, Rc::new(build(src).expect("the source builds")));
            let out = interp.eval("f(ring(4))").map(|v| v.display()).map_err(|e| e.to_string());
            (out, count.get())
        };
        let swapped = ORDERED.replace("a[at(order, 1)][at(order, 0)]", "a[at(order, 0)][at(order, 1)]");
        assert_eq!(
            [run(ORDERED), run(&swapped)],
            [(Ok("[[1, 0], [[0, 0], [5, 0]]]".to_string()), 3), (Ok("[[0, 1], [[0, 5], [0, 0]]]".to_string()), 3)],
        );
    }

    const LOOPED_DYNAMIC: &str = "fn total(xs) {\n    let unit = len(flatten([[1]]))\n    let s = 0\n    let i = 0\n    while i < len(xs) {\n        let d = xs[i] * unit\n        s = s + d\n        i = i + 1\n    }\n    return s\n}";

    fn region_run(src: &str, call: &str, region: &str) -> (Result<String, String>, usize) {
        let jit = Rc::new(build(src).unwrap());
        let mut interp = Interpreter::new();
        interp.exec(src).unwrap();
        interp.set_compiled_dispatch(jit.clone());
        let out = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
        assert_eq!(out, interpreted(src, call), "{call} answers as the interpreter does");
        (out, jit.compiled_types(&interp, region).len())
    }

    #[test]
    fn a_loop_in_a_dynamic_function_runs_typed_and_so_does_one_whose_values_have_no_single_kind() {
        assert_eq!(region_run(LOOPED_DYNAMIC, "total([1, 2, 3])", "total$loop0"), (Ok("6".to_string()), 1));
        let refused = Err("type error: cannot apply Mul to \"str\" and \"number\"".to_string());
        assert_eq!(region_run(LOOPED_DYNAMIC, "total([\"a\"])", "total$loop0"), (refused, 1));
    }

    #[test]
    fn a_loop_in_a_dynamic_function_past_two_to_the_53_hands_back_and_stays_exact() {
        let big = 2f64.powi(52);
        let call = format!("total([{big}, {big}, {big}])");
        assert_eq!(region_run(LOOPED_DYNAMIC, &call, "total$loop0"), (Ok("13510798882111488".to_string()), 1));
    }

    const FOUND_DYNAMIC: &str = "fn find(xs, want) {\n    let unit = len(flatten([[1]]))\n    let i = 0\n    while i < len(xs) {\n        if xs[i] * unit == want {\n            return i\n        }\n        i = i + 1\n    }\n    return 0 - 1\n}\nfn first(xs, want) {\n    let unit = len(flatten([[1]]))\n    for x in xs {\n        if x * unit == want {\n            return x * 10\n        }\n    }\n    return 0\n}";

    #[test]
    fn a_loop_that_returns_from_a_dynamic_function_runs_typed_and_so_does_one_returning_text() {
        assert_eq!(region_run(FOUND_DYNAMIC, "find([5, 7, 9], 7)", "find$loop0"), (Ok("1".to_string()), 1));
        assert_eq!(region_run(FOUND_DYNAMIC, "find([5, 7, 9], 4)", "find$loop0"), (Ok("-1".to_string()), 1));
        assert_eq!(region_run(FOUND_DYNAMIC, "first([5, 7, 9], 9)", "first$loop0"), (Ok("90".to_string()), 1));
        let worded = FOUND_DYNAMIC.replace("            return i\n", "            return \"at \" + i\n");
        assert_eq!(region_run(&worded, "find([5, 7, 9], 7)", "find$loop0"), (Ok("at 1".to_string()), 1));
    }

    #[test]
    fn a_loop_whose_fresh_local_is_read_after_it_is_not_a_region() {
        let read_after = LOOPED_DYNAMIC.replace("    return s\n}", "    return s + d\n}");
        assert_eq!(region_run(&read_after, "total([1, 2, 3])", "total$loop0"), (Ok("9".to_string()), 0));
    }

    #[test]
    fn a_local_lent_to_the_interpreter_for_a_call_holds_its_value_after_it_and_a_shadowed_global_comes_back() {
        let src = "let xs = [9]\nfn f(xs) {\n    let unit = len(flatten([[1]]))\n    let n = len(xs) * unit\n    return [n, xs]\n}";
        assert_eq!(tiered(src, "f([1, 2, 3])"), (Ok("[3, [1, 2, 3]]".to_string()), 1, 1));
        assert_eq!(tiered(src, "[f([1, 2, 3]), xs]"), (Ok("[[3, [1, 2, 3]], [9]]".to_string()), 1, 1));
    }

    #[test]
    fn a_closure_whose_hash_matches_a_compiled_one_runs_compiled_only_when_its_definition_does_too() {
        let src = "fn f(xs) {\n    return map(xs, |x| x + 1)\n}";
        let jit = build(src).unwrap();
        let mut interp = Interpreter::new();
        interp.exec(src).unwrap();
        let compiled = closures_in(&parse_program(src).unwrap()).into_iter().next().expect("f holds one closure");
        let answer = |def: &LambdaDef, interp: &mut Interpreter| jit.call_closure(interp, 0, def, &[Value::Number(4.0)]).map(|r| r.map(|v| v.display()));
        assert_eq!(answer(&compiled, &mut interp), Some(Ok("5".to_string())));
        let forged = LambdaDef { params: vec!["x".to_string(), "y".to_string()], body: compiled.body.clone(), identity: compiled.identity };
        assert_eq!(answer(&forged, &mut interp), None);
        let other_body = parse_program("fn g(xs) {\n    return map(xs, |x| x + 2)\n}").unwrap();
        let other = closures_in(&other_body).into_iter().next().expect("g holds one closure");
        let collided = LambdaDef { identity: compiled.identity, ..(*other).clone() };
        assert_eq!(answer(&collided, &mut interp), None);
    }

    #[test]
    fn a_struct_built_and_read_in_compiled_code_keeps_its_number_text_and_struct_fields() {
        let src = "fn made(n) {\n    let p = {at: n, name: \"pluck\", inner: {depth: n * 2}}\n    return [p.at, p.name, p.inner.depth]\n}";
        assert_eq!(interpreted(src, "made(0 - 0)"), Ok("[0, \"pluck\", 0]".to_string()));
        assert_eq!(compiled(src, "made", &[Value::Number(-0.0)]), Some(interpreted(src, "made(0 - 0)")));
        assert_eq!(compiled(src, "made", &[Value::Number(2.5)]), Some(Ok("[2.5, \"pluck\", 5]".to_string())));
    }

    #[test]
    fn a_function_returning_a_chain_five_thousand_deep_compiles_and_answers_on_a_test_threads_stack() {
        let src = format!("fn long(x) {{\n    return x{}\n}}", "+0.5".repeat(5_000));
        assert_eq!(compiled(&src, "long", &[Value::Number(2.0)]), Some(Ok("2502".to_string())));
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
    fn a_remainder_by_zero_is_an_error_as_a_division_by_zero_is() {
        let src = "fn rem(x) {\n    return 7 % x\n}";
        assert_eq!(interpreted(src, "rem(0)"), Err("modulo by zero".to_string()));
        assert_eq!(compiled(src, "rem", &[Value::Number(0.0)]), Some(Err("modulo by zero".to_string())));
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

    fn holding_arrays(count: usize) -> String {
        let made: String = (0..count).map(|k| format!("    let a{k} = range(0, n)\n")).collect();
        format!("fn f(n) {{\n{made}    return len(a0)\n}}")
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn a_frame_past_a_guard_page_touches_each_page_it_steps_over_and_one_inside_a_page_touches_none() {
        let (wide, narrow) = (holding_arrays(300), holding_arrays(100));
        assert_eq!([compiled(&wide, "f", &[Value::Number(3.0)]), compiled(&narrow, "f", &[Value::Number(3.0)])], [Some(Ok("3".to_string())), Some(Ok("3".to_string()))]);
        let probes = |src: &str| integer_machine_code(src, "f").matches("str wzr, [sp]").count();
        assert_eq!([probes(&wide), probes(&narrow)], [1, 0]);
    }

    const TIGHT: Limits = Limits { call_depth: Some(50), iterations: Some(10), number_digits: None };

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
    const DEPTH_ONLY: Limits = Limits { call_depth: Some(50), iterations: None, number_digits: None };

    fn depth_tests(clif: &str, limit: u32) -> Vec<&str> {
        clif.lines()
            .filter(|line| line.contains(" = icmp sle ") && line.trim_end().ends_with(&format!(" = {limit}")))
            .filter_map(|line| line.split_whitespace().next())
            .collect()
    }

    fn branches_on(text: &str, tests: &[&str]) -> usize {
        text.lines()
            .filter_map(|line| line.trim_start().strip_prefix("brif"))
            .filter_map(|rest| rest.split_whitespace().find(|word| word.starts_with('v')))
            .filter(|cond| tests.contains(&cond.trim_end_matches(',')))
            .count()
    }

    fn depth_branches(clif: &str, limit: u32) -> usize {
        branches_on(clif, &depth_tests(clif, limit))
    }

    fn blocks_of(clif: &str) -> Vec<&str> {
        clif.split("\nblock").skip(1).collect()
    }

    pub(super) fn back_edges(clif: &str) -> Vec<(usize, usize)> {
        let blocks = blocks_of(clif);
        let name = |text: &str| format!("block{}", text.split(|c: char| !c.is_ascii_digit()).next().unwrap_or(""));
        let names: Vec<String> = blocks.iter().map(|text| name(text)).collect();
        let mut edges = Vec::new();
        for (at, text) in blocks.iter().enumerate() {
            for target in text.lines().skip(1).flat_map(|line| line.split(|c: char| !c.is_ascii_alphanumeric())) {
                if let Some(head) = names.iter().position(|n| n == target).filter(|&head| head <= at) {
                    edges.push((head, at));
                }
            }
        }
        edges
    }

    fn depth_branches_in_loops(clif: &str, limit: u32) -> usize {
        let blocks = blocks_of(clif);
        let mut looped = vec![false; blocks.len()];
        for (head, at) in back_edges(clif) {
            looped[head..=at].iter_mut().for_each(|inside| *inside = true);
        }
        let tests = depth_tests(clif, limit);
        blocks.iter().zip(looped).filter(|(_, inside)| *inside).map(|(text, _)| branches_on(text, &tests)).sum()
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

    const LEAF_IN_A_PLAIN_LOOP: &str = "fn twice(x) {\n    return x * 2\n}\nfn many(n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + twice(i)\n        i = i + 1\n    }\n    return s\n}\nfn deep(k) {\n    if (k == 0) {\n        return many(8)\n    }\n    return deep(k - 1)\n}";

    #[test]
    fn a_loop_with_nothing_else_to_check_still_answers_its_callees_depth_once_before_it() {
        let within = Ok("56".to_string());
        assert_eq!(interpreted_with(LEAF_IN_A_PLAIN_LOOP, "deep(47)", DEPTH_ONLY), within);
        assert_eq!(compiled_with(LEAF_IN_A_PLAIN_LOOP, "deep", &[Value::Number(47.0)], DEPTH_ONLY), Some(within));
        let past = Err("maximum call depth exceeded".to_string());
        assert_eq!(interpreted_with(LEAF_IN_A_PLAIN_LOOP, "deep(48)", DEPTH_ONLY), past);
        assert_eq!(compiled_with(LEAF_IN_A_PLAIN_LOOP, "deep", &[Value::Number(48.0)], DEPTH_ONLY), Some(past));
        let clif = integer_clif_under(LEAF_IN_A_PLAIN_LOOP, "many", DEPTH_ONLY);
        assert_eq!((depth_branches(&clif, 50), depth_branches_in_loops(&clif, 50)), (2, 0));
        let unversioned = integer_clif_under(&LEAF_IN_A_PLAIN_LOOP.replace("i < n", "i <= n - 1"), "many", DEPTH_ONLY);
        assert_eq!(depth_branches_in_loops(&unversioned, 50), 1);
    }

    const ZEROS_NEAR_THE_LIMIT: &str = "fn deep(k, n) {\n    if (k == 0) {\n        return len(map(range(0, n), |j| 0))\n    }\n    return deep(k - 1, n)\n}";

    #[test]
    fn a_map_to_zero_meets_the_depth_limit_where_the_interpreter_does() {
        for (k, n) in [(48.0, 3.0), (49.0, 3.0), (48.0, 0.0)] {
            let call = format!("deep({k}, {n})");
            let want = interpreted_with(ZEROS_NEAR_THE_LIMIT, &call, DEPTH_ONLY);
            let got = compiled_with(ZEROS_NEAR_THE_LIMIT, "deep", &[Value::Number(k), Value::Number(n)], DEPTH_ONLY);
            assert_eq!(got, Some(want), "{call} answers as the interpreter does");
        }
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

    #[cfg(target_arch = "aarch64")]
    fn integer_machine_code(src: &str, function: &str) -> String {
        integer_machine_code_checked(src, function, true)
    }

    #[cfg(target_arch = "aarch64")]
    fn integer_machine_code_checked(src: &str, function: &str, checks: bool) -> String {
        machine_code_checked(src, &format!("{function} as i64"), checks)
    }

    fn machine_code_checked(src: &str, lowering: &str, checks: bool) -> String {
        let text = Decomposer::disassemble_checked(parse_program(src).unwrap(), Limits::default(), checks).unwrap();
        let heading = format!("== {lowering} ==");
        let start = text.find(&heading).expect("the lowering's machine code is shown");
        let section = &text[start + heading.len()..];
        section[..section.find("\n== ").unwrap_or(section.len())].to_string()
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
    fn one_or_two_past_a_counter_below_an_exact_end_of_its_range_is_not_checked() {
        assert_eq!(integer_clif(ONE_PAST_THE_COUNTER, "last").matches("sadd_overflow").count(), 0);
        assert_eq!(integer_clif(TWO_PAST_THE_COUNTER, "last").matches("sadd_overflow").count(), 0);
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

    const SIZED: &str = "fn sized(n) {\n    let x = VALUE\n    return abs(x)\n}\nfn turned(n) {\n    let x = VALUE\n    return -x\n}";

    fn subtractions_checked(src: &str) -> [usize; 2] {
        ["sized", "turned"].map(|f| integer_clif(src, f).matches("ssub_overflow").count())
    }

    #[test]
    fn a_size_or_negation_of_a_value_above_the_lowest_whole_is_unchecked_and_of_one_that_may_be_it_is_checked() {
        let bounded = SIZED.replace("VALUE", "n % 1000");
        let minus = [Value::Number(-7.0)];
        let answers = |src: &str, args: &[Value]| ["sized", "turned"].map(|f| compiled_with(src, f, args, Limits::default()));
        assert_eq!(answers(&bounded, &minus), [Some(Ok("7".to_string())), Some(Ok("7".to_string()))]);
        assert_eq!(subtractions_checked(&bounded), [0, 0]);
        let open = SIZED.replace("VALUE", "n");
        let lowest = [Value::Number(-9223372036854775808.0)];
        let past = Some(Ok("9223372036854775808".to_string()));
        assert_eq!(answers(&open, &lowest), [past.clone(), past]);
        assert_eq!(subtractions_checked(&open), [1, 1]);
    }

    #[test]
    fn a_digit_loop_over_a_number_of_either_sign_divides_with_one() {
        assert_eq!(high_multiplies(DIGITS_WHILE_NONZERO, "digits"), (0, 1));
    }

    const COUNTED_ON: &str = "fn f(at, k) {\n    if (k > 0) { return f(at, k - 1) }\n    return at % 300\n}\nfn g(n) {\n    let t = 0\n    let c = START\n    while (c < n) {\n        t = t + f(c, 1)\n        c = c + 1\n    }\n    return t\n}";

    #[test]
    fn a_remainder_of_a_counter_its_caller_passes_from_zero_divides_without_a_sign_and_from_below_zero_with_one() {
        let ten = [Value::Number(10.0)];
        let from_zero = COUNTED_ON.replace("START", "0");
        assert_eq!(high_multiplies(&from_zero, "f"), (1, 0));
        assert_eq!(compiled_with(&from_zero, "g", &ten, Limits::default()), Some(Ok("45".to_string())));
        let from_below = COUNTED_ON.replace("START", "0 - 1");
        assert_eq!(high_multiplies(&from_below, "f"), (0, 1));
        assert_eq!(compiled_with(&from_below, "g", &ten, Limits::default()), Some(Ok("44".to_string())));
        assert_eq!(interpreted(&from_below, "g(10)"), Ok("44".to_string()));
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

    const PASSES: Limits = Limits { call_depth: None, iterations: Some(10), number_digits: None };

    fn limited(src: &str, name: &str, n: i64) -> Result<String, String> {
        let through = compiled_with(src, name, &[Value::Number(n as f64)], PASSES).expect("the function compiles");
        assert_eq!(through, interpreted_with(src, &format!("{name}({n})"), PASSES), "{name}({n}) answers as the interpreter does");
        through
    }

    fn counters_and_at_most(src: &str, function: &str) -> (usize, usize) {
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

    const HALVED_PAST: &str = "fn ilog2(v) {\n    let n = 0\n    while (v >= 2) {\n        v = floor(v / 2)\n        n = n + 1\n    }\n    return n\n}\nfn ctz(v) {\n    let n = 0\n    while (v % 2 == 0) {\n        v = v / 2\n        n = n + 1\n    }\n    return n\n}\nfn logged(x) {\n    return ilog2(x)\n}\nfn zeros(x) {\n    return ctz(x % 4096 + 4096)\n}";

    #[test]
    fn a_halving_loop_counted_at_once_fails_past_the_iteration_limit_as_the_loop_would() {
        let past = Err("loop exceeded 10 iterations".to_string());
        let counted = [limited(HALVED_PAST, "logged", 1024), limited(HALVED_PAST, "logged", 2048), limited(HALVED_PAST, "zeros", 1024), limited(HALVED_PAST, "zeros", 0)];
        assert_eq!(counted, [Ok("10".to_string()), past.clone(), Ok("10".to_string()), past]);
    }

    #[test]
    fn a_loop_whose_counter_rises_every_pass_checks_its_pass_count_once_before_it() {
        let past = Err("loop exceeded 10 iterations".to_string());
        assert_eq!(limited(STEPPING, "rising", 10), Ok("45".to_string()));
        assert_eq!(limited(STEPPING, "rising", 11), past);
        assert_eq!(counters_and_at_most(STEPPING, "rising"), (0, 1));
        assert_eq!(limited(TEN, "ten", 2), Ok("20".to_string()));
        assert_eq!(counters_and_at_most(TEN, "ten"), (0, 0));
        assert_eq!(limited(ELEVEN, "eleven", 2), past);
        assert_eq!(counters_and_at_most(ELEVEN, "eleven"), (0, 0));
    }

    const UPTO: &str = "fn upto(n) {\n    let s = 0\n    let i = 0\n    while (i <= n) {\n        s = s + i\n        i = i + 1\n    }\n    s\n}";
    const GUARDED: &str = "fn guarded(n) {\n    let a = map(range(0, 10), |k| k)\n    let s = 0\n    let i = 0\n    while (i < n && a[i] >= 0) {\n        s = s + a[i]\n        i = i + 1\n    }\n    s\n}";
    const NEAR_TOP: &str = "fn near(n) {\n    let top = 2147483648 * 2147483648 - 1 + 2147483648 * 2147483648\n    let i = top - 20 + n % 20\n    let s = 0\n    while (i <= top - 1) {\n        s = s + 1\n        i = i + 1\n    }\n    s\n}";
    const FROM_BELOW_ZERO: &str = "fn window(n) {\n    let s = 0\n    let x = 0 - 1\n    while (x < n) {\n        s = s + x\n        x = x + 1\n    }\n    s\n}";

    #[test]
    fn a_loop_its_counter_steps_through_caps_its_bound_at_the_limit_and_stops_at_the_pass_past_it() {
        let past = Err("loop exceeded 10 iterations".to_string());
        assert_eq!([limited(UPTO, "upto", 9), limited(UPTO, "upto", 10)], [Ok("45".to_string()), past.clone()]);
        assert_eq!(counters_and_at_most(UPTO, "upto"), (0, 2));
        assert_eq!([limited(NEAR_TOP, "near", 15), limited(NEAR_TOP, "near", 10), limited(NEAR_TOP, "near", 9)], [Ok("5".to_string()), Ok("10".to_string()), past]);
    }

    #[test]
    fn a_capped_loop_evaluates_the_rest_of_its_condition_on_the_pass_past_the_limit_as_the_interpreter_does() {
        assert_eq!(limited(GUARDED, "guarded", 10), Ok("45".to_string()));
        assert_eq!(limited(GUARDED, "guarded", 20), Err("index 10 out of bounds (len 10)".to_string()));
    }

    const UNEVEN: &str = "fn uneven(n) {\n    let s = 0\n    let y = 0\n    while (y < TOP) {\n        if (s % 3 == 0) {\n            y = y + 2\n        } else {\n            y = y + 1\n        }\n        s = s + 1\n    }\n    s + n\n}";
    const FILLED_REST: &str = "fn rest(n) {\n    let s = 0\n    let y = 0\n    while (y < 8) {\n        if (y < n) {\n            s = s + y\n            y = y + 1\n        } else {\n            while (INNER) {\n                s = s + 100\n                y = y + 1\n            }\n        }\n    }\n    s\n}";

    #[test]
    fn a_loop_whose_counter_rises_on_every_path_counts_no_pass_where_its_bound_keeps_it_within_the_limit() {
        let (within, past) = (UNEVEN.replace("TOP", "8"), UNEVEN.replace("TOP", "11"));
        assert_eq!([counters_and_at_most(&within, "uneven").0, counters_and_at_most(&past, "uneven").0], [0, 1]);
        assert_eq!([limited(&within, "uneven", 0), limited(&past, "uneven", 0)], [Ok("6".to_string()), Ok("8".to_string())]);
        let (same, other) = (FILLED_REST.replace("INNER", "y < 8"), FILLED_REST.replace("INNER", "y < 7"));
        assert_eq!([counters_and_at_most(&same, "rest").0, counters_and_at_most(&other, "rest").0], [0, 1]);
        assert_eq!([limited(&same, "rest", 3), limited(&other, "rest", 3)], [Ok("503".to_string()), Err("loop exceeded 10 iterations".to_string())]);
    }

    const FLAGGED: &str = "fn flagged(n) {\n    let s = 0\n    let x = 0\n    while (x < 8) {\n        if (x < n) {\n            x = x + 1\n        } else {\n            let going = FLAG\n            while (going == 1) {\n                s = s + 1\n                x = x + 1\n                if (x >= 8) { going = 0 }\n            }\n        }\n    }\n    s\n}";

    #[test]
    fn a_flag_loop_entered_with_its_flag_just_set_raises_the_counter_of_the_loop_around_it() {
        let (set, unset) = (FLAGGED.replace("FLAG", "1"), FLAGGED.replace("FLAG", "n - 3"));
        assert_eq!([counters_and_at_most(&set, "flagged").0, counters_and_at_most(&unset, "flagged").0], [1, 2]);
        assert_eq!([limited(&set, "flagged", 3), limited(&unset, "flagged", 3)], [Ok("5".to_string()), Err("loop exceeded 10 iterations".to_string())]);
    }

    #[test]
    fn a_loop_counted_from_below_zero_keeps_its_unchecked_copy_when_its_passes_fit_the_limit() {
        assert_eq!([limited(FROM_BELOW_ZERO, "window", 9), limited(FROM_BELOW_ZERO, "window", 10)], [Ok("35".to_string()), Err("loop exceeded 10 iterations".to_string())]);
        assert_eq!(counters_and_at_most(FROM_BELOW_ZERO, "window"), (0, 1));
    }

    const PROVED_BOUND: &str = "fn proved(n) {\n    let m = n % SPAN + 5\n    let s = 0\n    let i = 0\n    while (i <= m) {\n        s = s + i\n        i = i + 1\n    }\n    s\n}";

    #[test]
    fn a_loop_its_proved_bound_keeps_within_the_limit_checks_nothing_and_one_that_may_pass_it_can_stop() {
        let within = PROVED_BOUND.replace("SPAN", "5");
        let past = PROVED_BOUND.replace("SPAN", "6");
        assert_eq!([limited(&within, "proved", 4), limited(&past, "proved", 4)], [Ok("45".to_string()), Ok("45".to_string())]);
        assert_eq!(limited(&past, "proved", 5), Err("loop exceeded 10 iterations".to_string()));
        assert_eq!([counters_and_at_most(&within, "proved"), counters_and_at_most(&past, "proved")], [(0, 1), (0, 2)]);
    }

    #[test]
    fn a_loop_whose_counter_can_miss_a_pass_counts_every_pass() {
        let past = Err("loop exceeded 10 iterations".to_string());
        assert_eq!(limited(HALTING, "halting", 5), Ok("10".to_string()));
        assert_eq!(limited(HALTING, "halting", 6), past);
        assert_eq!(counters_and_at_most(HALTING, "halting"), (1, 0));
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
    fn a_fractional_range_bound_is_refused_as_the_interpreter_refuses_it() {
        let refused = Err("range bounds must be whole numbers, got 3.7".to_string());
        assert_eq!(interpreted(SPAN, "span(3.7)"), refused);
        assert_eq!(compiled(SPAN, "span", &[Value::Number(3.7)]), Some(refused));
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
        let mut jit = held("fn total(a) {\n    return sum(a)\n}");
        let arr = Value::Array(vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)]);
        assert!(matches!(jit.call("total", &[arr]), Some(Ok(Value::Number(n))) if n == 6.0));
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
        let mut jit = held("fn mk(x) {\n    return {x: x, y: x * 2}\n}");
        match jit.call("mk", &[Value::Number(3.0)]) {
            Some(Ok(Value::Struct(m))) => {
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
        unsafe { crate::decomposer::crate_shim::classify_arg_kinds(&mut calls, &lib) };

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
        assert!(shim_src.contains("acord_obj_cloned(&s[0])"), "{shim_src}");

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

        let mut jit = hold(src, build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap());
        match jit.call("f", &[Value::Number(2.0)]) {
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

    mod inlining {
        use super::arrays::{allocated, ok};
        use super::*;

        fn calls(src: &str, caller: &str, callee: &str) -> bool {
            let text = Decomposer::disassemble(parse_program(src).unwrap(), Limits::default()).unwrap();
            let heading = format!("== {callee} as i64 clif ==\nfunction ");
            let at = text.find(&heading).expect("the callee's integer lowering is shown") + heading.len();
            let id = text[at..].split('(').next().expect("the callee names its id");
            integer_clif(src, caller).lines().any(|line| line.trim_start().starts_with("fn") && line.contains(&format!("{id} ")))
        }

        const LEAF_SITES: &str = "fn twice(x) {\n    return x * 2\n}\nfn whole(n) {\n    let s = twice(n)\n    return s + 1\n}\nfn nested(n) {\n    let s = twice(n) + 1\n    return s\n}\nfn after_a_read(n) {\n    let v = [3, 4]\n    let s = v[n] + twice(n)\n    return s\n}";

        #[test]
        fn a_leaf_is_inlined_unless_something_that_can_fail_is_evaluated_before_it() {
            let sites = ["whole", "nested", "after_a_read"].map(|caller| calls(LEAF_SITES, caller, "twice"));
            assert_eq!(sites, [false, false, true]);
            let at = |n: f64| [Value::Number(n)];
            let answered = |name: &str, n: f64| compiled(LEAF_SITES, name, &at(n));
            let shown = |s: &str| Some(Ok(s.to_string()));
            assert_eq!([answered("whole", 5.0), answered("nested", 5.0), answered("after_a_read", 1.0)], [shown("11"), shown("11"), shown("6")]);
            assert_eq!(answered("after_a_read", 2.0), Some(interpreted(LEAF_SITES, "after_a_read(2)")));
        }

        const IN_CONDITIONS: &str = "fn lim(a, b) {\n    if (a < b) { return a }\n    return b\n}\nfn walk(n, m) {\n    let s = 0\n    let i = 0\n    while (i < lim(n, m)) {\n        s = s + i\n        i = i + 1\n        n = n - 1\n    }\n    return s\n}\nfn counted(n, m) {\n    let s = 0\n    for k in range(0, lim(n, m)) {\n        s = s + k\n    }\n    return s\n}\nfn after_a_read(n, m) {\n    let v = [3, 4, 5, 6, 7, 8, 9]\n    let s = 0\n    let i = 0\n    while (v[i] < lim(n, m)) {\n        s = s + i\n        i = i + 1\n    }\n    return s\n}";

        #[test]
        fn a_leaf_in_a_loop_condition_is_inlined_and_evaluated_again_each_pass_unless_something_that_can_fail_comes_first() {
            let sites = ["walk", "counted", "after_a_read"].map(|caller| calls(IN_CONDITIONS, caller, "lim"));
            assert_eq!(sites, [false, false, true]);
            let at = |n: f64, m: f64| [Value::Number(n), Value::Number(m)];
            let shown = |s: &str| Some(Ok(s.to_string()));
            let answered = [("walk", 10.0, 8.0), ("counted", 10.0, 8.0), ("after_a_read", 7.0, 9.0)].map(|(name, n, m)| compiled(IN_CONDITIONS, name, &at(n, m)));
            assert_eq!(answered, [shown("10"), shown("28"), shown("6")]);
            assert_eq!(compiled(IN_CONDITIONS, "after_a_read", &at(20.0, 20.0)), Some(interpreted(IN_CONDITIONS, "after_a_read(20, 20)")));
        }

        const CLAMPED: &str = "fn iclip(v, lo, hi) {\n    if (v < lo) { return lo }\n    if (v > hi) { return hi }\n    return v\n}\nfn larger(a, b) {\n    if (a > b) {\n        a\n    } else {\n        b\n    }\n}\nfn first_past(xs, k) {\n    let i = 0\n    while (i < len(xs)) {\n        if (xs[i] > k) { return i }\n        i = i + 1\n    }\n    return 0 - 1\n}\nfn clamped(n) {\n    return iclip(n, 0, 255) + larger(n, 3)\n}\nfn searched(n) {\n    return first_past([1, 5, 9], n)\n}";

        #[test]
        fn a_leaf_that_returns_early_is_inlined_and_one_returning_from_a_loop_is_called() {
            let sites = [calls(CLAMPED, "clamped", "iclip"), calls(CLAMPED, "clamped", "larger"), calls(CLAMPED, "searched", "first_past<NumArray,Num>")];
            assert_eq!(sites, [false, false, true]);
            let shown = |s: &str| Some(Ok(s.to_string()));
            let answered = [-5.0, 100.0, 300.0].map(|n| compiled(CLAMPED, "clamped", &[Value::Number(n)]));
            assert_eq!(answered, [shown("3"), shown("200"), shown("555")]);
            assert_eq!(answered[2], Some(interpreted(CLAMPED, "clamped(300)")));
        }

        const LEAF_AT_DEPTH: &str = "fn twice(x) {\n    return x * 2\n}\nfn top(n) {\n    let s = twice(n)\n    return s\n}\nfn deep(k, n) {\n    if (k == 0) {\n        return top(n)\n    }\n    return deep(k - 1, n)\n}";

        #[test]
        fn an_inlined_leaf_meets_the_depth_limit_where_its_call_would() {
            let at = |k: f64| [Value::Number(k), Value::Number(4.0)];
            assert_eq!(interpreted_with(LEAF_AT_DEPTH, "deep(47, 4)", DEPTH_ONLY), Ok("8".to_string()));
            assert_eq!(compiled_with(LEAF_AT_DEPTH, "deep", &at(47.0), DEPTH_ONLY), Some(Ok("8".to_string())));
            let over = Err("maximum call depth exceeded".to_string());
            assert_eq!(interpreted_with(LEAF_AT_DEPTH, "deep(48, 4)", DEPTH_ONLY), over);
            assert_eq!(compiled_with(LEAF_AT_DEPTH, "deep", &at(48.0), DEPTH_ONLY), Some(over));
        }

        const NESTED_AT_DEPTH: &str = "fn twice(x) {\n    return x * 2\n}\nfn passed(x) {\n    return twice(x)\n}\nfn top(n) {\n    let s = passed(n)\n    return s\n}\nfn deep(k, n) {\n    if (k == 0) {\n        return top(n)\n    }\n    return deep(k - 1, n)\n}";

        #[test]
        fn a_leaf_inlined_inside_an_inlined_leaf_meets_the_depth_limit_where_the_innermost_call_would() {
            let at = |k: f64| [Value::Number(k), Value::Number(4.0)];
            assert_eq!(interpreted_with(NESTED_AT_DEPTH, "deep(46, 4)", DEPTH_ONLY), Ok("8".to_string()));
            assert_eq!(compiled_with(NESTED_AT_DEPTH, "deep", &at(46.0), DEPTH_ONLY), Some(Ok("8".to_string())));
            let over = Err("maximum call depth exceeded".to_string());
            assert_eq!(interpreted_with(NESTED_AT_DEPTH, "deep(47, 4)", DEPTH_ONLY), over);
            assert_eq!(compiled_with(NESTED_AT_DEPTH, "deep", &at(47.0), DEPTH_ONLY), Some(over));
        }

        const PAST_EXACT: &str = "fn ilog2(v) {\n    let n = 0\n    while (v >= 2) {\n        v = floor(v / 2)\n        n = n + 1\n    }\n    return n\n}\nfn scaled(x) {\n    let d = 15 - ilog2(x)\n    return x * 2^(40 + d) + 1\n}";

        #[test]
        fn an_inlined_call_under_a_depth_limit_keeps_its_callers_whole_numbers_exact() {
            let want = interpreted_with(PAST_EXACT, "scaled(3)", DEPTH_ONLY);
            assert_eq!(want, Ok("54043195528445953".to_string()));
            assert_eq!(compiled_with(PAST_EXACT, "scaled", &[Value::Number(3.0)], DEPTH_ONLY), Some(want));
        }

        const BUMPED: &str = "fn bump(c, at) {\n    c[at] = c[at] + 1\n    return c\n}\nfn in_place(n) {\n    let a = [1, 2, n + 2]\n    a = bump(a, n)\n    return a[n]\n}\nfn copied(n) {\n    let a = [1, 2, n + 2]\n    let b = bump(a, n)\n    return a[n] * 10 + b[n]\n}\nfn by_hand(n) {\n    let a = [1, 2, n + 2]\n    a[n] = a[n] + 1\n    return a[n]\n}\nfn copied_by_hand(n) {\n    let a = [1, 2, n + 2]\n    let b = a\n    b[n] = b[n] + 1\n    return a[n] * 10 + b[n]\n}";

        #[test]
        fn a_leaf_writing_its_array_writes_the_callers_in_place_only_when_the_caller_takes_the_result_back() {
            assert_eq!(["in_place", "copied"].map(|caller| calls(BUMPED, caller, "bump<NumArray,Num>")), [false, false]);
            assert_eq!(allocated(BUMPED, "by_hand", "by_hand(1)"), (ok("3"), 2));
            assert_eq!(allocated(BUMPED, "in_place", "in_place(1)"), (ok("3"), 2));
            assert_eq!(allocated(BUMPED, "copied_by_hand", "copied_by_hand(1)"), (ok("23"), 4));
            assert_eq!(allocated(BUMPED, "copied", "copied(1)"), (ok("23"), 4));
        }

        const RETURNED: &str = "fn fill(c, at) {\n    c[at] = 9\n    return c\n}\nfn through(a, n) {\n    return fill(a, n)\n}\nfn top(n) {\n    let a = through([1, 2, 3], n)\n    return a[n]\n}\nfn by_hand(a, n) {\n    a[n] = 9\n    return a\n}\nfn top_by_hand(n) {\n    let a = by_hand([1, 2, 3], n)\n    return a[n]\n}";

        #[test]
        fn a_leaf_writing_its_array_writes_the_callers_in_place_when_the_caller_returns_the_result() {
            assert!(!calls(RETURNED, "through<NumArray,Num>", "fill<NumArray,Num>"), "fill is written into through");
            let answers = [allocated(RETURNED, "top_by_hand", "top_by_hand(1)"), allocated(RETURNED, "top", "top(1)")];
            assert_eq!(answers, [(ok("9"), 2), (ok("9"), 2)]);
        }

        const PASSED: &str = "fn twice(x) {\n    return x * 2\n}\nfn passed(x) {\n    return twice(x)\n}\nfn top(n) {\n    let s = passed(n)\n    return s + 1\n}\nfn first_over(k) {\n    let i = 0\n    while (i < 100) {\n        if (i * i > k) { return i }\n        i = i + 1\n    }\n    return 0\n}\nfn passed_over(k) {\n    return first_over(k)\n}\nfn top_over(n) {\n    let s = passed_over(n)\n    return s + 1\n}";

        #[test]
        fn a_function_that_only_calls_a_leaf_is_inlined_as_one_and_one_calling_what_is_not_a_leaf_is_called() {
            assert_eq!([calls(PASSED, "top", "passed"), calls(PASSED, "top_over", "passed_over")], [false, true]);
            let answered = [("top", 5.0), ("top_over", 10.0)].map(|(name, n)| compiled(PASSED, name, &[Value::Number(n)]));
            assert_eq!(answered, [Some(interpreted(PASSED, "top(5)")), Some(interpreted(PASSED, "top_over(10)"))]);
            assert_eq!(answered, [Some(Ok("11".to_string())), Some(Ok("5".to_string()))]);
        }

        const REDEFINED_UNDER: &str = "fn f(n) {\n    return n * 2\n}\nfn g(n) {\n    return f(n)\n}\nfn h(n) {\n    let s = g(n)\n    return s + 1\n}\nfn first_over(k) {\n    let i = 0\n    while (i < 100) {\n        if (i * i > k) { return i }\n        i = i + 1\n    }\n    return 0\n}\nfn mid(k) {\n    let s = first_over(k)\n    return s * 2\n}\nfn top(n) {\n    let s = mid(n)\n    return s + 1\n}\nfn unrelated(n) {\n    return n\n}";

        #[test]
        fn redefining_what_a_caller_reaches_two_calls_down_sends_the_caller_back_and_redefining_anything_else_does_not() {
            let served_after = |redefined: &str| {
                let mut interp = Interpreter::new();
                interp.exec(REDEFINED_UNDER).unwrap();
                let count = counting::count_dispatch(&mut interp, Rc::new(build(REDEFINED_UNDER).unwrap()));
                interp.exec(&format!("fn {redefined}(n) {{\n    return n * 3\n}}")).unwrap();
                (interp.eval("h(5) * 1000 + top(10)").unwrap().display(), count.get())
            };
            let answers = ["unrelated", "f", "first_over"].map(served_after);
            assert_eq!(answers, [("11009".to_string(), 2), ("16009".to_string(), 1), ("11061".to_string(), 1)]);
        }

        const REDEFINED_UNDER_DYNAMIC: &str = "fn f(n) {\n    return n * 2\n}\nfn k(n) {\n    return n * len(flatten([[1]]))\n}\nfn g(n) {\n    let held = [0]\n    if n < 0 {\n        held[0] = \"negative\"\n    }\n    let a = f(n)\n    return a + k(n)\n}";

        #[test]
        fn redefining_a_leaf_inlined_into_a_dynamic_caller_sends_the_caller_back_and_redefining_anything_else_does_not() {
            let served_after = |redefined: &str| {
                let mut interp = Interpreter::new();
                interp.exec(REDEFINED_UNDER_DYNAMIC).unwrap();
                let jit = Rc::new(build(REDEFINED_UNDER_DYNAMIC).unwrap());
                assert_eq!(jit.compiled_types(&interp, "g"), Vec::<CompiledTypes>::new(), "g is lowered without types");
                let count = counting::count_dispatch(&mut interp, jit);
                interp.exec(&format!("fn {redefined}(n) {{\n    return n * 3\n}}")).unwrap();
                (interp.eval("g(5)").unwrap().display(), count.get())
            };
            assert_eq!([served_after("unrelated"), served_after("f")], [("15".to_string(), 1), ("20".to_string(), 1)]);
        }

        const REDEFINED_INSIDE: &str = "fn g(x) {\n    return x * 2\n}\nfn stored(n) {\n    let a = [0]\n    a[0] = g(n)\n    return a[0]\n}\nfn mapped(xs) {\n    return map(xs, |k| g(k))\n}\nfn unrelated(n) {\n    return n\n}";

        #[test]
        fn redefining_a_callee_named_only_in_an_element_write_or_a_closure_sends_its_caller_back() {
            let answered_after = |redefined: &str| {
                let mut interp = Interpreter::new();
                interp.exec(REDEFINED_INSIDE).unwrap();
                let count = counting::count_dispatch(&mut interp, Rc::new(build(REDEFINED_INSIDE).unwrap()));
                interp.exec(&format!("fn {redefined}(x) {{\n    return x * 3\n}}")).unwrap();
                let answers = ["stored(5)", "mapped([1, 2])"].map(|call| interp.eval(call).unwrap().display());
                (answers, count.get())
            };
            let shown = |answers: [&str; 2]| answers.map(str::to_string);
            let (unrelated, (redefined, _)) = (answered_after("unrelated"), answered_after("g"));
            assert_eq!((unrelated, redefined), ((shown(["10", "[2, 4]"]), 2), shown(["15", "[3, 6]"])));
        }

        const CALLS_ON: &str = "fn f(x) {\n    return g(x) + 1\n}\nfn g(x) {\n    return x * 2 + none()\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}";

        #[test]
        fn a_caller_whose_callee_the_interpreter_never_defined_is_answered_by_the_interpreter() {
            let answered = |defined: &str| {
                let mut interp = Interpreter::new();
                interp.exec(defined).unwrap();
                interp.set_compiled_dispatch(Rc::new(build(CALLS_ON).unwrap()));
                interp.eval("f(1)").map(|v| v.display()).map_err(|e| e.to_string())
            };
            let without_g = CALLS_ON.replace("fn g(x) {\n    return x * 2 + none()\n}\n", "");
            assert_eq!([answered(CALLS_ON), answered(&without_g)], [Ok("3".to_string()), Err("undefined function 'g'".to_string())]);
        }
    }

    mod arrays {
        use super::*;
        use crate::decomposer::arrt::{live, made};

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

        pub(super) fn allocated(src: &str, name: &str, call: &str) -> (Result<String, String>, i64) {
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            let (before, made_before) = (live(), made());
            let through = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            let allocations = made() - made_before;
            assert_eq!(live(), before, "{call} leaves no array behind");
            assert_ne!(jit.compiled_types(&interp, name), Vec::<CompiledTypes>::new(), "{name} is compiled with types");
            assert_eq!(through, interpreted(src, call), "{call} answers as the interpreter does");
            (through, allocations)
        }

        const HANDED: &str = "fn bump(a, i, v) {\n    a[i] = v + 1 + none()\n    return a\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn total(a) {\n    return a[0] + a[7]\n}\nfn moved(n) {\n    let a = map(range(0, 8), |k| k)\n    let c = 0\n    while (c < n) {\n        a = bump(a, c % 8, a[c % 8])\n        c = c + 1\n    }\n    return a[0] + a[7]\n}\nfn copied(n) {\n    let a = map(range(0, 8), |k| k)\n    let c = 0\n    while (c < n) {\n        a = bump(a, c % 8, total(a))\n        c = c + 1\n    }\n    return a[0] + a[7]\n}\nfn kept(n) {\n    let a = map(range(0, 8), |k| k)\n    let b = bump(a, 0, a[0] + n)\n    return a[0] * 100 + b[0]\n}";

        #[test]
        fn an_array_reassigned_from_a_call_that_reads_its_elements_is_handed_over_and_not_copied() {
            assert_eq!(allocated(HANDED, "moved", "moved(100)"), (ok("32"), 2));
            assert_eq!(allocated(HANDED, "copied", "copied(100)").1, 202);
            assert_eq!(allocated(HANDED, "kept", "kept(5)"), (ok("6"), 4));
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

        const PASSED_ON: &str = "fn total(xs, at) {\n    if (at >= len(xs)) { return 0 }\n    TOUCHED\n    return xs[at] + total(xs, at + 1)\n}\nfn relay(xs, n) {\n    return total(xs, 0) * n\n}\nfn f(n) {\n    let v = [n, n + 1, n + 2]\n    return relay(v, 2) + v[0]\n}";

        #[test]
        fn an_array_passed_on_to_a_function_that_only_reads_it_is_lent_through_both_and_one_passed_to_a_writer_is_held() {
            let read = PASSED_ON.replace("TOUCHED", "let k = 0");
            assert_eq!(answered(&read, "f", "f(1)"), ok("13"));
            assert_eq!(super::released_by(&read, "relay<NumArray,Num>"), Vec::<String>::new());
            let written = PASSED_ON.replace("TOUCHED", "xs[at] = xs[at] * 1");
            assert_eq!(answered(&written, "f", "f(1)"), ok("13"));
            assert_eq!(super::released_by(&written, "relay<NumArray,Num>"), ["acord_arr_release", "acord_arr_release"]);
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

        fn marked_for_the_checker(src: &str, function: &str) -> usize {
            super::integer_clif(src, function).matches(" checked ").count()
        }

        fn marked_for_the_checker_at(src: &str, lowering: &str, checks: bool) -> usize {
            let text = Decomposer::disassemble_checked(parse_program(src).unwrap(), Limits::default(), checks).unwrap();
            let heading = format!("== {lowering} clif ==");
            let start = text.find(&heading).expect("the lowering's CLIF is shown");
            let section = &text[start + heading.len()..];
            section[..section.find("\n== ").unwrap_or(section.len())].matches(" checked ").count()
        }

        fn marked_for_the_checker_in_f64(src: &str, function: &str) -> usize {
            super::strings::float_clif(src, function).matches(" checked ").count()
        }

        #[test]
        fn a_read_the_fast_copy_leaves_unchecked_is_marked_for_the_fact_checker_and_a_read_past_its_counter_is_not() {
            assert_eq!(marked_for_the_checker(SUMMED, "total<NumArray,Num>"), 2, "the length and the read at the counter");
            assert_eq!(marked_for_the_checker(STEPPED_FIRST, "ahead<NumArray,Num>"), 1, "the length alone");
            assert_eq!(marked_for_the_checker_in_f64(SUMMED, "total<NumArray,Num>"), 2, "the length and the read at the converted counter");
            assert_eq!(marked_for_the_checker_in_f64(STEPPED_FIRST, "ahead<NumArray,Num>"), 1, "the length alone, in f64");
        }

        fn parameters_of(src: &str, function: &str) -> String {
            let clif = super::integer_clif(src, function);
            let signature = clif.lines().find(|line| line.starts_with("function ")).expect("the CLIF opens with its signature");
            let params = &signature[signature.find('(').expect("a signature lists its parameters")..];
            params[..params.find(" -> ").expect("a signature names its returns")].to_string()
        }

        #[test]
        fn an_array_parameter_carries_its_layout_as_a_contract_on_the_signature_and_a_number_carries_none() {
            assert_eq!(parameters_of(SUMMED, "total<NumArray,Num>"), "(i64 ! mem(mt0, 0x0, 0x0), i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x20000000000000, 0, lent), i64)");
            assert_eq!(parameters_of(super::NUMBERS_PASSED, "fib"), "(i64 ! mem(mt0, 0x0, 0x0), i64)");
        }

        #[test]
        fn a_parameter_every_compiled_caller_passes_the_same_value_carries_that_value_as_a_contract() {
            let called = "fn caller() {\n    return total([1, 2, 3], 2)\n}\nfn zero(k) {\n    if (k > 0) { return zero(k - 1) }\n    return 0\n}";
            let fixed = SUMMED.replace("fn caller(n) {\n    return total([1, 2, 3], n)\n}", called).replace("        s = s + v[i]\n", "        s = s + v[i] + zero(0)\n");
            assert_eq!(parameters_of(&fixed, "total<NumArray,Num>"), "(i64 ! mem(mt0, 0x0, 0x0), i64 ! array_pointer(32 + 1 * len at 8 cap at 16 up to 0x20000000000000, 0, lent), i64 ! dynamic_range(64, 0x2, 0x2))");
            assert_eq!(answered(&fixed, "caller", "caller()"), ok("3"));
        }

        #[test]
        #[cfg(target_arch = "aarch64")]
        fn the_machine_code_is_the_same_with_the_checker_on_and_off() {
            let bytes = BRIGHTENED.replace("TOP", "255");
            for (src, function) in [(SUMMED, "total<NumArray,Num>"), (STEPPED_FIRST, "ahead<NumArray,Num>"), (bytes.as_str(), "brighten<NumArray,Num>"), (FROM_BELOW, "around<NumArray,Num,Num,Num>")] {
                for lowering in [function.to_string(), format!("{function} as i64")] {
                    let checked = super::machine_code_checked(src, &lowering, true);
                    let unchecked = super::machine_code_checked(src, &lowering, false);
                    assert_eq!(checked, unchecked, "{lowering}");
                    assert_eq!(marked_for_the_checker_at(src, &lowering, false), marked_for_the_checker_at(src, &lowering, true), "{lowering}");
                }
            }
        }

        fn allocations(src: &str, function: &str) -> usize {
            let clif = super::integer_clif(src, function);
            let declared = clif
                .lines()
                .find(|line| line.contains("; acord_arr_alloc"))
                .and_then(|line| line.split_whitespace().next())
                .expect("the function allocates")
                .to_string();
            clif.matches(&format!("call {declared}(")).count()
        }

        #[test]
        fn a_closure_over_a_range_reads_the_count_without_building_the_range() {
            let doubled = "fn doubled(a, b) {\n    return map(range(a, b), |k| k * 2)\n}\nfn caller(n) {\n    return doubled(1, n)\n}";
            assert_eq!(answered(doubled, "doubled", "doubled(1, 4)"), ok("[2, 4, 6]"));
            assert_eq!(answered(doubled, "doubled", "doubled(4, 1)"), ok("[]"));
            assert_eq!(answered(doubled, "doubled", "doubled(0.5, 3.7)"), Err("range bounds must be whole numbers, got 0.5".to_string()));
            let summed = "fn summed(n) {\n    return reduce(range(1, n), |a, b| a + b)\n}";
            assert_eq!(answered(summed, "summed", "summed(5)"), ok("10"));
            let odd = "fn odd(n) {\n    return filter(range(0, n), |k| k % 2 == 1)\n}";
            assert_eq!(answered(odd, "odd", "odd(6)"), ok("[1, 3, 5]"));
            assert_eq!(allocations(doubled, "doubled"), 1);
            let held = "fn doubled(a, b) {\n    let r = range(a, b)\n    return map(r, |k| k * 2)\n}\nfn caller(n) {\n    return doubled(1, n)\n}";
            assert_eq!(answered(held, "doubled", "doubled(1, 4)"), ok("[2, 4, 6]"));
            assert_eq!(allocations(held, "doubled"), 2);
        }

        #[test]
        fn a_map_to_zero_is_the_zeroed_array_it_allocates() {
            let zeros = "fn zeros(n) {\n    return map(range(0, n), |k| 0)\n}\nfn caller(n) {\n    return zeros(n)\n}";
            assert_eq!(answered(zeros, "zeros", "zeros(3)"), ok("[0, 0, 0]"));
            assert_eq!(answered(zeros, "zeros", "zeros(0)"), ok("[]"));
            assert_eq!(super::integer_clif(zeros, "zeros").matches("istore8").count(), 0);
            let ones = zeros.replace("|k| 0", "|k| 1");
            assert_eq!(answered(&ones, "zeros", "zeros(3)"), ok("[1, 1, 1]"));
            assert_eq!(super::integer_clif(&ones, "zeros").matches("istore8").count(), 1);
        }

        const BRIGHTENED: &str = "fn brighten(dst, n) {\n    let i = 0\n    while (i < n) {\n        let v = dst[i] + 40\n        if (v > TOP) { v = TOP }\n        dst[i] = v\n        i = i + 1\n    }\n    return dst\n}\nfn caller(n) {\n    let dst = map(range(0, n), |k| k % 256)\n    return brighten(dst, n)\n}";

        fn accesses(src: &str, function: &str) -> [usize; 3] {
            let clif = super::integer_clif(src, function);
            ["uload8", "istore8", "sadd_overflow"].map(|marker| clif.matches(marker).count())
        }

        #[test]
        fn pixels_clamped_to_a_byte_are_read_and_written_a_byte_at_a_time_and_add_with_no_overflow_check() {
            let bytes = BRIGHTENED.replace("TOP", "255");
            assert_eq!(answered(&bytes, "brighten", "brighten([10, 250, 0], 3)"), ok("[50, 255, 40]"));
            assert_eq!(accesses(&bytes, "brighten<NumArray,Num>"), [2, 2, 0]);
            let wide = BRIGHTENED.replace("TOP", "5000000000000");
            assert_eq!(answered(&wide, "brighten", "brighten([10, 250, 0], 3)"), ok("[50, 290, 40]"));
            assert_eq!(accesses(&wide, "brighten<NumArray,Num>"), [0, 0, 2]);
        }

        #[test]
        fn an_array_from_an_eval_line_runs_in_bytes_when_every_element_fits_and_as_floats_when_one_does_not() {
            let bytes = BRIGHTENED.replace("TOP", "255");
            let given = |items: &[f64]| Value::Array(items.iter().map(|&n| Value::Number(n)).collect());
            assert_eq!(whole_answer(&bytes, "brighten", &[given(&[10.0, 250.0]), Value::Number(2.0)]), (ok("[50, 255]"), 1));
            assert_eq!(whole_answer(&bytes, "brighten", &[given(&[10.0, 256.0]), Value::Number(2.0)]), (ok("[50, 255]"), 0));
        }

        const PUSHED: &str = "fn pushed(n) {\n    let a = []\n    let i = 0\n    while (i < n) {\n        a = push(a, i % TOP)\n        i = i + 1\n    }\n    return a\n}";

        #[test]
        fn a_push_onto_an_empty_array_grows_it_at_the_width_its_values_need() {
            let bytes = PUSHED.replace("TOP", "200");
            assert_eq!(answered(&bytes, "pushed", "pushed(5)"), ok("[0, 1, 2, 3, 4]"));
            let clif = super::integer_clif(&bytes, "pushed");
            assert_eq!((clif.matches("istore8").count(), clif.matches("istore16").count()), (1, 0));
            let halves = PUSHED.replace("TOP", "300");
            assert_eq!(answered(&halves, "pushed", "pushed(5)"), ok("[0, 1, 2, 3, 4]"));
            let clif = super::integer_clif(&halves, "pushed");
            assert_eq!((clif.matches("istore8").count(), clif.matches("istore16").count()), (0, 1));
        }

        const CARRIED: &str = "fn carried(n) {\n    let a = map(range(0, 4), |k| k + 250)\n    let big = 1\n    let i = 0\n    while (i < n) {\n        big = big * 1000\n        let v = a[(i + 1) % 4] - 1\n        if (v < 0) { v = 0 }\n        a[i % 4] = v\n        i = i + 1\n    }\n    return big + a[0] + a[3]\n}";

        #[test]
        fn a_byte_array_carried_past_an_overflow_reads_the_same_bytes_in_the_wider_continuation() {
            assert_eq!(answered(CARRIED, "carried", "carried(3)"), ok("1000000503"));
            assert_eq!(answered(CARRIED, "carried", "carried(20)"), ok("1000000000000000000000000000000000000000000000000000000000491"));
            assert_eq!(super::integer_clif(CARRIED, "carried").matches("uload8").count(), 3);
        }

        const OFFSET: &str = "fn spread(n) {\n    let d = map(range(0, n), |k| k % 5 - SHIFT)\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + d[i]\n        i = i + 1\n    }\n    return s\n}";

        #[test]
        fn a_byte_that_can_be_negative_is_read_sign_extended_and_one_that_cannot_is_not() {
            let signed = OFFSET.replace("SHIFT", "3");
            assert_eq!(answered(&signed, "spread", "spread(5)"), ok("-5"));
            assert_eq!(super::integer_clif(&signed, "spread").matches("sload8").count(), 2);
            let unsigned = OFFSET.replace("SHIFT", "0");
            assert_eq!(answered(&unsigned, "spread", "spread(5)"), ok("10"));
            assert_eq!(super::integer_clif(&unsigned, "spread").matches("sload8").count(), 0);
        }

        const PALETTE: &str = "fn palette(n) {\n    let a = map(range(0, 64), |j| j)\n    let k = n % 8 * 8\n    let s = 0\n    let i = 0\n    while (i < 32) {\n        s = s + a[k + i % 8]\n        i = i + 1\n    }\n    return s\n}";

        fn adds_forming_the_first_read(clif: &str) -> usize {
            let mut block = "";
            let mut sums: HashMap<&str, (&str, Vec<&str>)> = HashMap::new();
            let mut read: Option<(&str, &str)> = None;
            for line in clif.lines().map(str::trim) {
                if line.starts_with("block") {
                    block = line.split(['(', ':']).next().expect("a block line starts with its label");
                    continue;
                }
                let Some((value, rest)) = line.split_once(" = ") else { continue };
                let words: Vec<&str> = rest.split(';').next().unwrap_or(rest).split([' ', ',']).filter(|w| !w.is_empty()).collect();
                match words.first() {
                    Some(op) if op.starts_with("iadd") => {
                        sums.insert(value, (block, words[1..].to_vec()));
                    }
                    Some(op) if op.starts_with("uload8") && read.is_none() => read = words.last().map(|at| (block, *at)),
                    _ => {}
                }
            }
            let (block, at) = read.expect("the function reads a byte");
            fn inside<'a>(value: &str, block: &str, sums: &HashMap<&'a str, (&'a str, Vec<&'a str>)>) -> usize {
                match sums.get(value) {
                    Some((defined, operands)) if *defined == block => 1 + operands.iter().map(|o| inside(o, block, sums)).sum::<usize>(),
                    _ => 0,
                }
            }
            inside(at, block, &sums)
        }

        #[test]
        fn a_read_at_a_base_the_loop_never_changes_adds_only_its_varying_part_inside_the_loop() {
            assert_eq!(answered(PALETTE, "palette", "palette(3)"), ok("880"));
            assert_eq!(adds_forming_the_first_read(&super::integer_clif(PALETTE, "palette")), 1, "k is set before the loop");
            let moving = PALETTE.replace("        s = s + a[k + i % 8]\n", "        k = i % 8 * 8\n        s = s + a[k + i % 8]\n");
            assert_eq!(answered(&moving, "palette", "palette(3)"), ok("1008"));
            assert_eq!(adds_forming_the_first_read(&super::integer_clif(&moving, "palette")), 2, "k is set in the loop");
        }

        const TAPS: &str = "fn taps(c, at, stride) {\n    let a = c[at]\n    let b = c[at + stride]\n    let d = c[at + 2 * stride]\n    let e = c[at + 3 * stride]\n    SET\n    return a + b * 10 + d * 100 + e * 1000\n}\nfn caller(at, stride) {\n    return taps([1, 2, 3, 4, 5, 6, 7, 8], at, stride)\n}";

        #[test]
        fn reads_outside_a_loop_at_steady_multiples_are_checked_once_at_their_ends_and_fail_where_the_first_would() {
            let steady = TAPS.replace("SET", "let f = 0");
            let calls = ["caller(1, 2)", "caller(7, 0 - 2)", "caller(1, 0 - 1)", "caller(2, 2)", "caller(1, 0 - 4)"];
            let expected = [ok("8642"), ok("2468"), ok("7812"), Err("index 8 out of bounds (len 8)".to_string()), Err("index -11 out of bounds (len 8)".to_string())];
            assert_eq!(calls.map(|call| answered(&steady, "caller", call)), expected);
            let marked_and_checked = |src: &str| {
                let taps = "taps<NumArray,Num,Num>";
                (marked_for_the_checker(src, taps), super::integer_clif(src, taps).matches(" ult ").count())
            };
            assert_eq!(marked_and_checked(&steady), (5, 4), "the length and the four reads of the unchecked copy, the checked copy's four checks");
            let moved = TAPS.replace("SET", "at = at + 0");
            assert_eq!(calls.map(|call| answered(&moved, "caller", call)), expected);
            assert_eq!(marked_and_checked(&moved), (1, 4), "at is set before the return");
        }

        const WINDOW: &str = "fn window(v, b, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + v[b + i]\n        i = i + 1\n    }\n    return s\n}\nfn caller(b, n) {\n    return window([1, 2, 3, 4], b, n)\n}";

        fn copies_and_checks(src: &str, function: &str) -> (usize, usize) {
            let clif = super::integer_clif(src, function);
            (clif.matches("uload8").count(), clif.matches(" ult ").count())
        }

        #[test]
        fn a_counted_loop_reading_past_a_steady_base_checks_its_reach_once() {
            assert_eq!(answered(WINDOW, "caller", "caller(1, 3)"), ok("9"));
            assert_eq!(answered(WINDOW, "caller", "caller(2, 3)"), Err("index 4 out of bounds (len 4)".to_string()));
            assert_eq!(answered(WINDOW, "caller", "caller(0 - 1, 2)"), ok("5"));
            assert_eq!(copies_and_checks(WINDOW, "caller"), (2, 1));
            assert_eq!(marked_for_the_checker(WINDOW, "window<NumArray,Num,Num>"), 2, "the length load and the read at the base plus the counter");
            let moving = WINDOW.replace("        i = i + 1\n", "        b = b + 0\n        i = i + 1\n");
            assert_eq!(answered(&moving, "caller", "caller(1, 3)"), ok("9"));
            assert_eq!(copies_and_checks(&moving, "caller"), (1, 1));
            let inside = WINDOW.replace("v[b + i]", "v[b + i + 1]");
            assert_eq!(answered(&inside, "caller", "caller(0, 3)"), ok("9"));
            assert_eq!(answered(&inside, "caller", "caller(1, 3)"), Err("index 4 out of bounds (len 4)".to_string()));
            assert_eq!(copies_and_checks(&inside, "caller"), (2, 1));
            let falling = WINDOW.replace("v[b + i]", "v[b - i]");
            assert_eq!(answered(&falling, "caller", "caller(3, 3)"), ok("9"));
            assert_eq!(copies_and_checks(&falling, "caller"), (1, 1));
            assert_eq!(marked_for_the_checker(&falling, "window<NumArray,Num,Num>"), 1, "the length load alone, the read being checked as it runs");
            let named = WINDOW.replace("        s = s + v[b + i]\n", "        let at = b + i\n        s = s + v[at]\n");
            assert_eq!(answered(&named, "caller", "caller(1, 3)"), ok("9"));
            assert_eq!(answered(&named, "caller", "caller(2, 3)"), Err("index 4 out of bounds (len 4)".to_string()));
            assert_eq!(copies_and_checks(&named, "caller"), (2, 1));
            let renamed = named.replace("        s = s + v[at]\n", "        at = at + 0\n        s = s + v[at]\n");
            assert_eq!(answered(&renamed, "caller", "caller(1, 3)"), ok("9"));
            assert_eq!(copies_and_checks(&renamed, "caller"), (1, 1));
            let respelled = WINDOW.replace("v[b + i]", "v[b + i] + v[i + b]");
            assert_eq!(answered(&respelled, "caller", "caller(1, 3)"), ok("18"));
            assert_eq!(copies_and_checks(&respelled, "caller"), (3, 2));
        }

        const FROM_BELOW: &str = "fn around(v, b, k, n) {\n    let s = 0\n    let i = k\n    while (i < n) {\n        s = s + v[b + i]\n        i = i + 1\n    }\n    return s\n}\nfn caller(b, k, n) {\n    return around([1, 2, 3, 4], b, k, n)\n}";

        #[test]
        fn a_counter_that_rises_from_below_zero_checks_where_it_starts_once() {
            assert_eq!(answered(FROM_BELOW, "caller", "caller(2, 0 - 2, 1)"), ok("6"));
            assert_eq!(answered(FROM_BELOW, "caller", "caller(2, 0 - 2, 3)"), Err("index 4 out of bounds (len 4)".to_string()));
            assert_eq!(answered(FROM_BELOW, "caller", "caller(1, 0 - 2, 1)"), ok("7"));
            assert_eq!(copies_and_checks(FROM_BELOW, "caller"), (2, 1));
            let stepped = FROM_BELOW.replace("        i = i + 1\n", "        i = i + 1\n        i = i + 0\n");
            assert_eq!(answered(&stepped, "caller", "caller(2, 0 - 2, 1)"), ok("6"));
            assert_eq!(copies_and_checks(&stepped, "caller"), (1, 1));
        }

        const STRIDED: &str = "fn strided(v, b, k, s, n) {\n    let t = 0\n    let i = k\n    while (i < n) {\n        t = t + v[b + i * s]\n        i = i + 1\n    }\n    return t\n}\nfn caller(b, k, s, n) {\n    return strided([1, 2, 3, 4, 5, 6], b, k, s, n)\n}";

        #[test]
        fn a_counted_loop_reading_at_a_steady_stride_checks_its_first_and_last_reach_once() {
            assert_eq!(answered(STRIDED, "caller", "caller(1, 0, 2, 3)"), ok("12"));
            assert_eq!(answered(STRIDED, "caller", "caller(1, 0, 2, 4)"), Err("index 7 out of bounds (len 6)".to_string()));
            assert_eq!(answered(STRIDED, "caller", "caller(0, 0, 0, 3)"), ok("3"));
            assert_eq!(answered(STRIDED, "caller", "caller(4, 0 - 2, 2, 1)"), ok("9"));
            assert_eq!(answered(STRIDED, "caller", "caller(4, 0 - 2, 2, 2)"), Err("index 6 out of bounds (len 6)".to_string()));
            assert_eq!(answered(STRIDED, "caller", "caller(5, 0, 0 - 2, 3)"), ok("12"));
            assert_eq!(answered(STRIDED, "caller", "caller(5, 0, 0 - 2, 4)"), ok("18"));
            assert_eq!(answered(STRIDED, "caller", "caller(5, 0, 0 - 2, 7)"), Err("index -7 out of bounds (len 6)".to_string()));
            assert_eq!(answered(STRIDED, "caller", "caller(0, 0, 2^52, 2049)"), Err("index 4503599627370496 out of bounds (len 6)".to_string()));
            assert_eq!(copies_and_checks(STRIDED, "caller"), (2, 1));
            assert_eq!(marked_for_the_checker(STRIDED, "strided<NumArray,Num,Num,Num,Num>"), 2, "the length load and the read at the base plus the counter times the stride");
            let moving = STRIDED.replace("        i = i + 1\n", "        s = s + 0\n        i = i + 1\n");
            assert_eq!(answered(&moving, "caller", "caller(1, 0, 2, 3)"), ok("12"));
            assert_eq!(copies_and_checks(&moving, "caller"), (1, 1));
            assert_eq!(marked_for_the_checker(&moving, "strided<NumArray,Num,Num,Num,Num>"), 1, "the length load alone, the read being checked as it runs");
        }

        const DISTRIBUTED: &str = "enable f64\nfn f(a, x, y) {\n    let s = 0\n    let i = 0\n    while (i < 2) {\n        s = s + a[3 * (x - y) + i]\n        i = i + 1\n    }\n    return s\n}";

        const DISTRIBUTED_BOX: &str = "enable f64\nfn g(a, p, q, w, h) {\n    let s = 0\n    let y = 0\n    while (y < h) {\n        let x = 0\n        while (x < w) {\n            s = s + a[3 * (p - q) + y * w + x]\n            x = x + 1\n        }\n        y = y + 1\n    }\n    return s\n}";

        #[test]
        fn a_steady_base_whose_distributed_terms_pass_two_to_the_fifty_three_reads_where_the_program_reads() {
            let reads = |x: &str, y: &str| answered(DISTRIBUTED, "f", &format!("f([10, 20, 30, 40, 50, 60, 70, 80], {x}, {y})"));
            assert_eq!([reads("5", "4"), reads("4503599627370497", "4503599627370496")], [ok("90"), ok("90")]);
            let boxed = |p: &str, q: &str| answered(DISTRIBUTED_BOX, "g", &format!("g([10, 20, 30, 40, 50, 60, 70, 80], {p}, {q}, 2, 2)"));
            assert_eq!([boxed("5", "4"), boxed("4503599627370497", "4503599627370496")], [ok("220"), ok("220")]);
        }

        const ROUNDED: &str = "enable f64\nfn f(a, x, y) {\n    let s = 0\n    let i = 0\n    while (i < 2) {\n        s = s + a[3 * x - 3 * y + i]\n        i = i + 1\n    }\n    return s\n}";

        const ROUNDED_AT_THE_END: &str = "enable f64\nfn f(a, x) {\n    let s = 0\n    let i = 0\n    while (i < 3) {\n        s = s + a[x + i - x]\n        i = i + 1\n    }\n    return s\n}";

        const ROUNDED_BOX: &str = "enable f64\nfn g(a, p, q, w, h) {\n    let s = 0\n    let y = 0\n    while (y < h) {\n        let x = 0\n        while (x < w) {\n            s = s + a[3 * p - 3 * q + y * w + x]\n            x = x + 1\n        }\n        y = y + 1\n    }\n    return s\n}";

        #[test]
        fn an_index_the_program_rounds_past_two_to_the_fifty_three_in_floats_reads_where_the_program_reads() {
            let reads = |x: &str, y: &str| answered(ROUNDED, "f", &format!("f([10, 20, 30, 40, 50, 60, 70, 80], {x}, {y})"));
            assert_eq!([reads("5", "4"), reads("4503599627370497", "4503599627370496")], [ok("90"), ok("110")]);
            let ending = |x: &str| answered(ROUNDED_AT_THE_END, "f", &format!("f([10, 20, 30, 40], {x})"));
            assert_eq!([ending("5"), ending("9007199254740991")], [ok("60"), ok("50")]);
            let boxed = |p: &str, q: &str| answered(ROUNDED_BOX, "g", &format!("g([10, 20, 30, 40, 50, 60, 70, 80], {p}, {q}, 2, 2)"));
            assert_eq!([boxed("5", "4"), boxed("4503599627370497", "4503599627370496")], [ok("220"), ok("260")]);
            let held = ROUNDED.replace("        s = s + a[3 * x - 3 * y + i]\n", "        let p = {at: a[3 * x - 3 * y + i]}\n        s = s + a[3 * (x - y) + i] * 1000 + p.at\n");
            let read = |x: &str, y: &str| answered(&held, "f", &format!("f([10, 20, 30, 40, 50, 60, 70, 80], {x}, {y})"));
            assert_eq!([read("5", "4"), read("4503599627370497", "4503599627370496")], [ok("90090"), ok("90110")]);
        }

        const PAIRED: &str = "fn pair(v, b, c, s, n) {\n    let t = 0\n    let i = 0\n    while (i < n) {\n        t = t + v[b + i * s] + v[b + c + i * s]\n        i = i + 1\n    }\n    return t\n}\nfn caller(b, c, s, n) {\n    return pair([1, 2, 4, 8, 16, 32], b, c, s, n)\n}";

        #[test]
        fn reaches_into_one_array_at_one_stride_are_checked_once_between_the_lowest_and_highest() {
            assert_eq!(answered(PAIRED, "caller", "caller(0, 3, 2, 2)"), ok("45"));
            assert_eq!(answered(PAIRED, "caller", "caller(0, 4, 2, 2)"), Err("index 6 out of bounds (len 6)".to_string()));
            assert_eq!(answered(PAIRED, "caller", "caller(0, 0 - 1, 2, 2)"), ok("39"));
            assert_eq!(answered(PAIRED, "caller", "caller(4, 0 - 4, 2, 1)"), ok("17"));
            let clif = super::integer_clif(PAIRED, "caller");
            assert_eq!((clif.matches("= smin").count(), clif.matches("= smax").count()), (1, 1));
            assert_eq!(marked_for_the_checker(PAIRED, "pair<NumArray,Num,Num,Num,Num>"), 3, "the length load and both reads, their bases between the span's lowest and highest");
            let apart = PAIRED.replace("v[b + c + i * s]", "v[b + c + i * (s + 1)]");
            assert_eq!(answered(&apart, "caller", "caller(0, 3, 2, 1)"), ok("9"));
            let clif = super::integer_clif(&apart, "caller");
            assert_eq!((clif.matches("= smin").count(), clif.matches("= smax").count()), (0, 0));
        }

        const WRAPPED: &str = "fn spread(v, b, c, n) {\n    let t = 0\n    let i = 0\n    while (i < n) {\n        t = t + v[b + i] + v[b + K * c + i]\n        i = i + 1\n    }\n    return t\n}\nfn caller(b, n) {\n    let c = 858993459 * 4294967297\n    return spread([1, 2, 4, 8, 16, 32], b, c, n)\n}";

        #[test]
        fn a_reach_whose_multiple_passes_64_bits_is_refused_as_a_bigint_index_and_not_wrapped_back_inside() {
            let wrapping = WRAPPED.replace("K", "5");
            assert_eq!(answered(&wrapping, "caller", "caller(1, 1)"), Err("cannot index array with bigint".to_string()));
            let fitting = WRAPPED.replace("K", "0");
            assert_eq!(answered(&fitting, "caller", "caller(1, 1)"), ok("4"));
            let summed = WRAPPED.replace("K * c", "c").replace("858993459 * 4294967297", "2147483647 * 4294967298");
            assert_eq!(answered(&summed, "caller", "caller(3, 1)"), Err("cannot index array with bigint".to_string()));
        }

        const BOXED: &str = "fn copy(dst, src, at, stride, w, h) {\n    let y = 0\n    while (y < h) {\n        let x = 0\n        while (x < w) {\n            dst[at + y * stride + x] = src[y * w + x] + 1\n            x = x + 1\n        }\n        y = y + 1\n    }\n    return dst\n}\nfn caller(at, stride, w, h) {\n    return copy(map(range(0, 12), |k| 0), [1, 2, 3, 4, 5, 6], at, stride, w, h)\n}";

        #[test]
        fn a_nested_loops_reads_are_checked_at_its_corners_where_the_outer_loop_begins() {
            assert_eq!(answered(BOXED, "caller", "caller(0, 3, 3, 2)"), ok("[2, 3, 4, 5, 6, 7, 0, 0, 0, 0, 0, 0]"));
            assert_eq!(answered(BOXED, "caller", "caller(6, 4, 2, 3)"), Err("index 14 out of bounds (len 12)".to_string()));
            assert_eq!(answered(BOXED, "caller", "caller(0, 2, 3, 3)"), Err("index 6 out of bounds (len 6)".to_string()));
            assert_eq!(answered(BOXED, "caller", "caller(10, 0 - 4, 2, 3)"), ok("[0, 0, 6, 7, 0, 0, 4, 5, 0, 0, 2, 3]"));
            assert_eq!(answered(BOXED, "caller", "caller(10, 0 - 4, 1, 4)"), ok("[0, 0, 4, 0, 0, 0, 3, 0, 0, 0, 5, 0]"));
            let corners = |src: &str| {
                let clif = super::integer_clif(src, "caller");
                (clif.matches("uload8").count(), clif.matches("= smulhi").count())
            };
            assert_eq!(corners(BOXED), (2, 4));
            let moving = BOXED.replace("let x = 0", "let x = y - y");
            assert_eq!(answered(&moving, "caller", "caller(0, 3, 3, 2)"), ok("[2, 3, 4, 5, 6, 7, 0, 0, 0, 0, 0, 0]"));
            assert_eq!(corners(&moving), (2, 2));
            let far = BOXED.replace("fn caller(at, stride, w, h) {\n", "fn caller(at, w, h) {\n    let stride = 2^62\n");
            assert_eq!(answered(&far, "caller", "caller(0, 2, 3)"), Err("index 4611686018427387904 out of bounds (len 12)".to_string()));
        }

        const SUMMED_DC: &str = "fn dc(e, n) {\n    let a = map(range(0, 2), |k| 0)\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + e[i]\n        i = i + 1\n    }\n    a[0] = s\n    return a\n}\nfn caller(m) {\n    return dc(map(range(0, 8), |k| 255), PASSES)\n}";

        #[test]
        fn a_sum_over_counted_passes_is_stored_at_the_width_it_reaches() {
            let counted = SUMMED_DC.replace("PASSES", "8");
            assert_eq!(answered(&counted, "caller", "caller(0)"), ok("[2040, 0]"));
            assert_eq!(super::integer_clif(&counted, "caller").matches("istore16").count(), 1);
            let open = SUMMED_DC.replace("PASSES", "m");
            assert_eq!(answered(&open, "caller", "caller(8)"), ok("[2040, 0]"));
            assert_eq!(super::integer_clif(&open, "caller").matches("istore16").count(), 0);
        }

        const COPIED: &str ="fn copy(dst, src, d, s, a, n) {\n    let k = a\n    while (k < n) {\n        dst[d + k] = src[s + k]\n        k = k + 1\n    }\n    return dst[0] * 1000 + dst[7] * 100 + dst[2] * 10 + k\n}\nfn caller(d, s, a, n) {\n    return copy(map(range(0, 8), |i| 0), [1, 2, 3, 4, 5, 6, 7, 8], d, s, a, n)\n}\nfn twice(d, s, n) {\n    let v = [1, 2, 3, 4, 5, 6, 7, 8]\n    return copy(v, v, d, s, 0, n) * 10 + v[1]\n}\nfn mixed(d, s, n) {\n    return copy(map(range(0, 8), |i| i * 0.5), [1, 2, 3, 4, 5, 6, 7, 8], d, s, 0, n)\n}";

        #[test]
        fn a_loop_copying_one_array_into_another_is_one_copy_of_its_passes() {
            assert_eq!(answered(COPIED, "caller", "caller(2, 1, 0, 4)"), ok("24"));
            assert_eq!(answered(COPIED, "caller", "caller(4, 2, 1, 4)"), ok("604"));
            assert_eq!(answered(COPIED, "caller", "caller(1, 0, 0, 0)"), ok("0"));
            assert_eq!(answered(COPIED, "caller", "caller(0 - 1, 0, 0, 2)"), ok("2102"));
            assert_eq!(answered(COPIED, "caller", "caller(5, 0, 0, 4)"), Err("index 8 out of bounds (len 8)".to_string()));
            assert_eq!(answered(COPIED, "caller", "caller(0, 6, 0, 3)"), Err("index 8 out of bounds (len 8)".to_string()));
            assert_eq!(answered(COPIED, "twice", "twice(1, 0, 3)"), ok("18232"));
            assert_eq!(answered(COPIED, "mixed", "mixed(2, 1, 4)"), ok("374"));
            assert_eq!(super::integer_clif(COPIED, "caller").matches("acord_arr_copy").count(), 1);
            let added = COPIED.replace("= src[s + k]", "= src[s + k] + 0");
            assert_eq!(answered(&added, "caller", "caller(2, 1, 0, 4)"), ok("24"));
            assert_eq!(super::integer_clif(&added, "caller").matches("acord_arr_copy").count(), 0);
        }

        const TABLE: &str = "fn pick(i) {\n    let t = [5, 7, 11, 13]\n    return t[i % 4]\n}\nfn bump(i) {\n    let t = [5, 7, 11, 13]\n    t[i % 4] = t[i % 4] + 100\n    return t[0] + t[1] + t[2] + t[3]\n}\nfn made(i) {\n    let t = [5, 7, 11, i]\n    return t[i % 4]\n}";

        #[test]
        fn an_array_literal_of_constants_is_made_once_and_a_write_to_it_copies_it_first() {
            assert_eq!([allocated(TABLE, "pick", "pick(2)"), allocated(TABLE, "made", "made(2)")], [(ok("11"), 0), (ok("11"), 2)]);
            let jit = Rc::new(build(TABLE).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(TABLE).expect("the program runs");
            interp.set_compiled_dispatch(jit);
            let answers = ["bump(1)", "bump(1)", "pick(1)"].map(|call| interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string()));
            assert_eq!(answers, [ok("136"), ok("136"), ok("7")]);
        }

        const COPIED_TWENTY: &str ="fn copy(dst, src) {\n    let k = 0\n    while (k < 20) {\n        dst[k] = src[k]\n        k = k + 1\n    }\n    return dst[0] * 1000 + dst[19] * 100 + k\n}\nfn caller(n) {\n    let zeros = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]\n    let src = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]\n    src[0] = n\n    return copy(zeros, src)\n}";

        #[test]
        fn a_copying_loop_its_passes_fit_the_limit_is_one_copy_and_one_past_the_limit_stops_where_the_interpreter_does() {
            let roomy = Limits { call_depth: None, iterations: Some(1000), number_digits: None };
            let tight = Limits { call_depth: None, iterations: Some(10), number_digits: None };
            let one = [Value::Number(1.0)];
            let answers = [roomy, tight].map(|limits| (super::compiled_with(COPIED_TWENTY, "caller", &one, limits), super::interpreted_with(COPIED_TWENTY, "caller(1)", limits)));
            let (fits, past) = (Ok("3020".to_string()), Err("loop exceeded 10 iterations".to_string()));
            assert_eq!(answers, [(Some(fits.clone()), fits), (Some(past.clone()), past)]);
            let copies = |limits: Limits| {
                let clif = super::integer_clif_under(COPIED_TWENTY, "copy<NumArray,NumArray>", limits);
                let callee = clif.lines().find(|line| line.trim_end().ends_with("; acord_arr_copy")).and_then(|line| line.split_whitespace().next()).map(String::from);
                callee.map_or(0, |callee| clif.matches(&format!("call {callee}(")).count())
            };
            assert_eq!([copies(roomy), copies(tight)], [1, 0]);
        }

        const FILLED: &str = "fn fill(dst, d, a, n, x) {\n    let k = a\n    while (k < n) {\n        dst[d + k] = STORED\n        k = k + 1\n    }\n    return dst\n}\nfn caller(d, a, n, x) {\n    return fill(map(range(0, 20), |i| START), d, a, n, VALUE)\n}";

        fn filled(stored: &str, start: &str, value: &str) -> String {
            FILLED.replace("STORED", stored).replace("START", start).replace("VALUE", value)
        }

        fn repeated(src: &str) -> [usize; 3] {
            let clif = super::integer_clif(src, "caller");
            ["0x0101_0101_0101_0101", "0x0001_0001_0001_0001", "0x0001_0000_0001"].map(|pattern| clif.matches(&format!("iconst.i64 {pattern}")).count())
        }

        #[test]
        fn a_loop_storing_one_value_at_each_place_fills_them_eight_bytes_at_a_time_and_the_rest_one_by_one() {
            let bytes = filled("x", "i % 7", "abs(x) % 256");
            assert_eq!(answered(&bytes, "caller", "caller(3, 0, 13, 300)"), ok("[0, 1, 2, 44, 44, 44, 44, 44, 44, 44, 44, 44, 44, 44, 44, 44, 2, 3, 4, 5]"));
            assert_eq!(answered(&bytes, "caller", "caller(3, 2, 2, 300)"), ok("[0, 1, 2, 3, 4, 5, 6, 0, 1, 2, 3, 4, 5, 6, 0, 1, 2, 3, 4, 5]"));
            assert_eq!(answered(&bytes, "caller", "caller(5, 1, 4, 7)"), ok("[0, 1, 2, 3, 4, 5, 7, 7, 7, 2, 3, 4, 5, 6, 0, 1, 2, 3, 4, 5]"));
            assert_eq!(answered(&bytes, "caller", "caller(10, 0, 11, 1)"), Err("index 20 out of bounds (len 20)".to_string()));
            assert_eq!(repeated(&bytes), [1, 0, 0]);
            let halves = filled("x", "i % 7", "abs(x) % 60000");
            assert_eq!(answered(&halves, "caller", "caller(3, 0, 13, 70000)"), ok("[0, 1, 2, 10000, 10000, 10000, 10000, 10000, 10000, 10000, 10000, 10000, 10000, 10000, 10000, 10000, 2, 3, 4, 5]"));
            assert_eq!(repeated(&halves), [0, 1, 0]);
            let quarters = filled("x", "i % 7", "abs(x) % 4000000000");
            let far = "3000000000, ".repeat(13);
            assert_eq!(answered(&quarters, "caller", "caller(3, 0, 13, 7000000000)"), Ok(format!("[0, 1, 2, {far}2, 3, 4, 5]")));
            assert_eq!(repeated(&quarters), [0, 0, 1]);
            let words = filled("x", "i % 7", "x");
            assert_eq!(answered(&words, "caller", "caller(3, 0, 13, 0 - 5)"), ok("[0, 1, 2, -5, -5, -5, -5, -5, -5, -5, -5, -5, -5, -5, -5, -5, 2, 3, 4, 5]"));
            let floats = filled("x", "i * 0.5", "x * 0.5");
            assert_eq!(answered(&floats, "caller", "caller(3, 0, 13, 3)"), ok("[0, 0.5, 1, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 8, 8.5, 9, 9.5]"));
            let varying = filled("x + k", "i % 7", "abs(x) % 256");
            assert_eq!(answered(&varying, "caller", "caller(3, 0, 13, 300)"), ok("[0, 1, 2, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 2, 3, 4, 5]"));
            assert_eq!(repeated(&varying), [0, 0, 0]);
        }

        const TAPPED: &str = "fn taps(src, t, n, w) {\n    let out = map(range(0, 20), |k| 0)\n    let x = 0\n    while (x < n) {\n        let s = 0\n        let i = 0\n        while (i < TAPS) {\n            s = s + t[i] * src[x + i]\n            i = i + 1\n        }\n        out[x] = s + t[w]\n        x = x + 1\n    }\n    return out\n}\nfn caller(n, w) {\n    return taps(map(range(0, 40), |k| k % 7), [3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5, 8, 9, 7, 9, 3, 2, 3, 8, 4], n, w)\n}";

        fn most_loads_in_a_block(src: &str) -> usize {
            super::integer_clif(src, "caller").split("\nblock").map(|block| block.matches("uload8").count()).max().unwrap_or(0)
        }

        #[test]
        fn a_read_the_loop_does_not_change_is_loaded_once_where_the_loop_begins_and_fails_only_where_the_loop_reads_it() {
            let three = TAPPED.replace("TAPS", "3");
            assert_eq!(answered(&three, "caller", "caller(5, 4)"), ok("[14, 22, 30, 38, 46, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]"));
            assert_eq!(answered(&three, "caller", "caller(5, 30)"), Err("index 30 out of bounds (len 20)".to_string()));
            assert_eq!(answered(&three, "caller", "caller(0, 30)"), ok("[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]"));
            let twenty = TAPPED.replace("TAPS", "20");
            assert_eq!(answered(&twenty, "caller", "caller(5, 4)"), ok("[307, 341, 284, 234, 268, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]"));
            assert_eq!((most_loads_in_a_block(&three), most_loads_in_a_block(&twenty)), (4, 2));
            let reused = TAPPED.replace("TAPS", "3").replace("        out[x] = s + t[w]", "        i = 0\n        while (i < 18) {\n            s = s + t[i]\n            i = i + 1\n        }\n        out[x] = s + t[w]");
            assert_eq!(answered(&reused, "caller", "caller(2, 4)"), ok("[99, 107, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]"));
        }

        const PLACES_KEPT: &str = "fn f(n, m) {\n    let a = map(range(0, 4), |k| 0)\n    let b = map(range(0, 2), |k| 0)\n    let y = 0\n    while (y < 4) {\n        a[y] = a[y] + n % 7\n        y = y + 1\n    }\n    STORE\n    b[0] = a[0] * 1000000\n    return b\n}";

        #[test]
        fn elements_at_known_places_are_stored_narrow_and_a_store_at_an_unknown_place_widens_what_it_may_reach() {
            let kept = PLACES_KEPT.replace("STORE", "let k = 0");
            assert_eq!(answered(&kept, "f", "f(3, 0)"), ok("[3000000, 0]"));
            assert_eq!(super::integer_clif(&kept, "f").matches("istore32").count(), 1);
            let unknown = PLACES_KEPT.replace("STORE", "a[m % 4] = 1000000");
            assert_eq!(answered(&unknown, "f", "f(3, 0)"), ok("[1000000000000, 0]"));
            assert_eq!(answered(&unknown, "f", "f(3, 1)"), ok("[3000000, 0]"));
        }

        const STORED_THEN_READ: &str = "fn f(n, m) {\n    let a = map(range(0, 8), |k| 0)\n    a[2] = n % 16\n    BETWEEN\n    a[3] = 0 - a[2] * 1000\n    return a\n}";

        #[test]
        fn an_element_read_where_it_was_just_stored_is_stored_narrow_and_one_a_store_between_may_change_is_not() {
            let forwarded = STORED_THEN_READ.replace("BETWEEN", "let k = m");
            assert_eq!(answered(&forwarded, "f", "f(7, 0)"), ok("[0, 0, 7, -7000, 0, 0, 0, 0]"));
            assert_eq!(answered(&forwarded, "f", "f(0 - 15, 0)"), ok("[0, 0, -15, 15000, 0, 0, 0, 0]"));
            assert_eq!(super::integer_clif(&forwarded, "f").matches("istore16").count(), 2);
            let between = STORED_THEN_READ.replace("BETWEEN", "a[m] = 1000");
            assert_eq!(answered(&between, "f", "f(5, 2)"), ok("[0, 0, 1000, -1000000, 0, 0, 0, 0]"));
            assert_eq!(answered(&between, "f", "f(5, 0)"), ok("[1000, 0, 5, -5000, 0, 0, 0, 0]"));
            assert_eq!(super::integer_clif(&between, "f").matches("istore16").count(), 0);
        }

        const COUNTED: &str = "fn copy(dst, src, d, s, x) {\n    let k = 0\n    while (k < COUNT) {\n        dst[d + k] = STORED\n        k = k + 1\n    }\n    return dst\n}\nfn caller(d, s, x) {\n    let src = map(range(0, 100), |i| (i * 37 + abs(x)) % WIDTH)\n    let v = copy(map(range(0, 100), |i| i % 7), src, d, s, abs(x) % WIDTH)\n    let sum = 0\n    let i = 0\n    while (i < 100) {\n        sum = (sum * 7 + v[i]) % 1000000007\n        i = i + 1\n    }\n    return sum\n}";

        fn counted(count: &str, stored: &str, width: &str) -> String {
            COUNTED.replace("COUNT", count).replace("STORED", stored).replace("WIDTH", width)
        }

        #[test]
        fn a_copy_or_fill_of_a_few_known_bytes_is_written_out_word_by_word_and_a_longer_one_is_not() {
            let bytes = counted("13", "src[s + k]", "256");
            assert_eq!(answered(&bytes, "caller", "caller(3, 50, 9)"), ok("216069189"));
            assert_eq!(super::integer_clif(&bytes, "caller").matches("acord_arr_copy").count(), 0);
            let halves = counted("7", "src[s + k]", "60000");
            assert_eq!(answered(&halves, "caller", "caller(90, 1, 70000)"), ok("86805627"));
            let long = counted("70", "src[s + k]", "256");
            assert_eq!(answered(&long, "caller", "caller(20, 5, 9)"), ok("539587923"));
            assert_eq!(super::integer_clif(&long, "caller").matches("acord_arr_copy").count(), 1);
            let placed = |src: &str| super::integer_clif(src, "caller").lines().filter(|l| l.contains("istore8") && l.contains('+')).count();
            let fill = counted("13", "x", "256");
            assert_eq!(answered(&fill, "caller", "caller(3, 50, 300)"), ok("426908065"));
            assert_eq!(placed(&fill), 5);
            let fill_halves = counted("7", "x", "60000");
            assert_eq!(answered(&fill_halves, "caller", "caller(93, 1, 70000)"), ok("878578609"));
            let fill_long = counted("70", "x", "256");
            assert_eq!(answered(&fill_long, "caller", "caller(20, 5, 300)"), ok("682363525"));
            assert_eq!(placed(&fill_long), 0);
            assert_eq!(answered(&bytes, "caller", "caller(88, 50, 9)"), Err("index 100 out of bounds (len 100)".to_string()));
        }

        const SHORT: &str ="fn total(v, a, n) {\n    let s = 0\n    let k = START\n    while (k < 4) {\n        s = s + v[k + n]\n        k = k + 1\n    }\n    return s\n}\nfn caller(a, n) {\n    return total([1, 2, 4, 8, 16], a, n)\n}";

        #[test]
        fn a_loop_of_a_few_literal_passes_is_lowered_pass_by_pass_with_its_reads_checked_once() {
            let unrolled = SHORT.replace("START", "0");
            assert_eq!(answered(&unrolled, "caller", "caller(0, 0)"), ok("15"));
            assert_eq!(answered(&unrolled, "caller", "caller(0, 1)"), ok("30"));
            assert_eq!(answered(&unrolled, "caller", "caller(0, 2)"), Err("index 5 out of bounds (len 5)".to_string()));
            assert_eq!(copies_and_checks(&unrolled, "caller"), (5, 1));
            let counted = SHORT.replace("START", "a");
            assert_eq!(answered(&counted, "caller", "caller(2, 1)"), ok("24"));
            assert_eq!(copies_and_checks(&counted, "caller"), (2, 1));
        }

        const PROVED_PASSES: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn total(v, from, to, n) {\n    if (n < 0) { return none() }\n    let s = 0\n    let k = from\n    while (k < to) {\n        s = s + v[k + n]\n        CHANGE\n        k = k + 1\n    }\n    return s\n}\nfn caller(n) {\n    return total([1, 2, 4, 8, 16], 0, 4, n % 2)\n}";

        #[test]
        fn a_loop_whose_start_and_bound_are_proved_to_one_value_is_lowered_pass_by_pass_and_one_whose_bound_may_change_is_not() {
            let total = "total<NumArray,Num,Num,Num>";
            let proved = PROVED_PASSES.replace("CHANGE", "");
            assert_eq!(["caller(0)", "caller(1)"].map(|call| answered(&proved, "caller", call)), [ok("15"), ok("30")]);
            let moved = PROVED_PASSES.replace("CHANGE", "if (k == 1) { to = 2 }");
            assert_eq!(answered(&moved, "caller", "caller(0)"), ok("3"));
            let two = format!("{proved}\nfn other(n) {{\n    return total([1, 2, 4, 8, 16], 0, 3, n % 2)\n}}");
            assert_eq!([copies_and_checks(&proved, total), copies_and_checks(&moved, total), copies_and_checks(&two, total)], [(5, 0), (1, 0), (2, 1)]);
        }

        const MEASURED: &str = "enable f64\nenable i64\nfn picked(w, i, j) {\n    let v = map(range(0, 4), |k| k + 1)\n    let at = (i % 4 + 4) % 4\n    let past = (j % 5 + 5) % 5\n    return v[at] * 100 + w[at] * 10 + v[past]\n}\nfn caller(i, j) {\n    return picked(map(range(0, 4), |k| k + 1), i, j)\n}";

        #[test]
        fn a_read_inside_an_array_of_proved_length_is_unchecked_and_one_that_may_reach_its_length_is_checked() {
            let answers = ["caller(6, 3)", "caller(6, 4)"].map(|call| answered(MEASURED, "caller", call));
            assert_eq!(answers, [ok("334"), Err("index 4 out of bounds (len 4)".to_string())]);
            assert_eq!(answered(MEASURED, "picked", "picked([1, 2, 3], 7, 0)"), Err("index 3 out of bounds (len 3)".to_string()));
            assert_eq!(copies_and_checks(MEASURED, "picked<NumArray,Num,Num>").1, 1);
        }

        const PARAMETER_LENGTH: &str = "fn g(n) {\n    let a = range(0, n)\n    return a[3] + none()\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn f() {\n    return g(5)\n}";

        #[test]
        fn a_length_proved_from_what_compiled_callers_pass_is_trusted_where_the_arguments_are_checked_and_not_in_floats() {
            let answers = ["f()", "g(2)"].map(|call| answered(PARAMETER_LENGTH, "g", call));
            assert_eq!(answers, [ok("3"), Err("index 3 out of bounds (len 2)".to_string())]);
            assert_eq!(super::integer_clif(PARAMETER_LENGTH, "g").matches(" ult ").count(), 0);
        }

        const PAST_EXACT_INDEX: &str = "enable f64\nfn f() {\n    let a = range(0, 64)\n    return a[(2^TOP + 100) - 2^TOP - 50]\n}";

        #[test]
        fn an_index_proved_not_negative_by_floats_that_stay_exact_never_counts_from_the_end_and_one_whose_sum_passes_two_to_the_fifty_three_does() {
            let [exact, rounded] = ["40", "60"].map(|top| PAST_EXACT_INDEX.replace("TOP", top));
            assert_eq!([answered(&exact, "f", "f()"), answered(&rounded, "f", "f()")], [ok("50"), ok("14")]);
            let from_end = |src: &str| super::strings::float_clif(src, "f").matches(" sge ").count();
            assert_eq!([from_end(&exact), from_end(&rounded)], [0, 1]);
        }

        const STORED_TERM: &str = "enable f64\nenable i64\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn pick(pals, at, n) {\n    if (n < 0) { return none() }\n    let v = map(range(0, 16), |k| k * 7 % 100)\n    let s = 0\n    let x = 0\n    while (x < n) {\n        s = s + pals[at + v[x] % 8]\n        x = x + 1\n    }\n    return s\n}\nfn given(v, pals, at, n) {\n    if (n < 0) { return none() }\n    let s = 0\n    let x = 0\n    while (x < n) {\n        s = s + pals[at + v[x] % 8]\n        x = x + 1\n    }\n    return s\n}\nfn picked(at, n) {\n    return pick(map(range(0, 24), |k| k + 1), at, n)\n}\nfn passed(at, n) {\n    return given(map(range(0, 16), |k| k * 7 % 100), map(range(0, 24), |k| k + 1), at, n)\n}";

        #[test]
        fn a_read_past_a_steady_base_by_a_term_proved_from_what_the_program_stores_is_checked_once_and_one_from_an_array_passed_in_is_not() {
            let past = Err("index 24 out of bounds (len 24)".to_string());
            let answers = ["picked", "passed"].map(|caller| ["16", "17", "0 - 1"].map(|at| answered(STORED_TERM, caller, &format!("{caller}({at}, 16)"))));
            assert_eq!(answers, [[ok("332"), past.clone(), ok("108")], [ok("332"), past, ok("108")]]);
            let checks = |function: &str| copies_and_checks(STORED_TERM, function).1;
            assert_eq!([checks("pick<NumArray,Num,Num>"), checks("given<NumArray,NumArray,Num,Num>")], [2, 3]);
        }

        const SPLIT_BASE: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn window(v, b, d, n) {\n    if (n < 0) { return none() }\n    let s = 0\n    let k = 0\n    while (k < n) {\n        s = s + v[floor(b / 16) + b % BY + k]\n        k = k + 1\n    }\n    return s\n}\nfn caller(b, d, n) {\n    return window(map(range(0, 40), |k| k + 1), b, d, n)\n}";

        #[test]
        fn a_loop_reading_past_a_base_of_remainders_and_quotients_by_literals_checks_its_reach_once_and_one_by_a_variable_does_not() {
            let window = "window<NumArray,Num,Num,Num>";
            let literal = SPLIT_BASE.replace("BY", "16");
            let calls = ["caller(37, 3, 5)", "caller(37, 3, 34)", "caller(0 - 37, 3, 2)"];
            let answers = calls.map(|call| answered(&literal, "caller", call));
            assert_eq!(answers, [ok("50"), Err("index 40 out of bounds (len 40)".to_string()), ok("67")]);
            let variable = SPLIT_BASE.replace("BY", "d");
            assert_eq!(answered(&variable, "caller", "caller(37, 3, 5)"), ok("30"));
            assert_eq!([copies_and_checks(&literal, window), copies_and_checks(&variable, window)], [(2, 1), (1, 1)]);
        }

        const ONLY_SPREAD: &str = "fn pick(pals, at, n) {\n    let s = 0\n    let x = 0\n    while (x < n) {\n        s = s + pals[at + x % 8]\n        x = x + 1\n    }\n    return s\n}\nfn caller(at, n) {\n    return pick(map(range(0, 24), |k| k + 1), at, n)\n}";
        const ONLY_HOIST: &str = "fn steady(v, k, n) {\n    let s = 0\n    let x = 0\n    while (x < n) {\n        s = s + v[k]\n        x = x + 1\n    }\n    return s\n}\nfn caller(k, n) {\n    return steady(map(range(0, 24), |j| j + 1), k, n)\n}";

        fn marked_stores(src: &str, function: &str) -> usize {
            super::integer_clif(src, function).lines().filter(|line| line.contains("store") && line.contains(" checked ")).count()
        }

        #[test]
        fn a_write_the_fast_copy_leaves_unchecked_is_marked_for_the_fact_checker_as_are_a_computed_literals_stores_and_a_short_fills() {
            assert_eq!(marked_stores(BOXED, "copy<NumArray,NumArray,Num,Num,Num,Num>"), 1, "the write at the base plus the row and column");
            let computed = "fn f(n) {\n    return [n, n + 1, n + 2]\n}\nfn caller(n) {\n    return f(n)[1]\n}";
            assert_eq!(marked_stores(computed, "f"), 3, "the three stores of a computed literal");
            assert_eq!(marked_stores(&counted("13", "x", "256"), "caller"), 6, "the word and the five bytes of a thirteen-byte fill");
            assert_eq!(marked_stores(&counted("70", "x", "256"), "caller"), 0, "a long fill walks a pointer and is not yet marked");
            let pushed = "fn f(n) {\n    let a = [1]\n    a = push(a, n)\n    return len(a)\n}\nfn caller(n) {\n    return f(n)\n}";
            assert_eq!(marked_stores(pushed, "f"), 1, "the element a push stores at the old length");
        }

        #[test]
        fn a_loop_with_only_a_spread_or_a_steady_read_to_check_still_gets_its_unchecked_copy() {
            let spread = ["caller(16, 16)", "caller(17, 16)", "caller(0, 3)"].map(|call| answered(ONLY_SPREAD, "caller", call));
            assert_eq!(spread, [ok("328"), Err("index 24 out of bounds (len 24)".to_string()), ok("6")]);
            let hoist = ["caller(3, 5)", "caller(24, 5)", "caller(24, 0)"].map(|call| answered(ONLY_HOIST, "caller", call));
            assert_eq!(hoist, [ok("20"), Err("index 24 out of bounds (len 24)".to_string()), ok("0")]);
            let loops = |src: &str, function: &str| super::back_edges(&super::integer_clif(src, function)).len();
            assert_eq!([loops(ONLY_SPREAD, "pick<NumArray,Num,Num>"), loops(ONLY_HOIST, "steady<NumArray,Num,Num>")], [2, 2]);
            let unknown_reach = ONLY_SPREAD.replace("x % 8", "x % n");
            assert_eq!(answered(&unknown_reach, "caller", "caller(16, 8)"), ok("164"));
            assert_eq!(loops(&unknown_reach, "pick<NumArray,Num,Num>"), 1);
            let pick = "pick<NumArray,Num,Num>";
            assert_eq!(marked_for_the_checker(ONLY_SPREAD, pick), 2, "the length load and the read at the base plus the remainder");
            let by_seven = ONLY_SPREAD.replace("x % 8", "x % 7");
            assert_eq!(answered(&by_seven, "caller", "caller(17, 16)"), ok("331"));
            assert_eq!(marked_for_the_checker(&by_seven, pick), 2, "the length load and the read at the base plus a remainder by seven");
            let signed = ONLY_SPREAD.replace("x % 8", "(x - 3) % 8");
            assert_eq!(answered(&signed, "caller", "caller(7, 16)"), ok("160"));
            assert_eq!(marked_for_the_checker(&signed, pick), 2, "the length load and the read at the base plus a signed remainder by eight");
            let signed_by_seven = ONLY_SPREAD.replace("x % 8", "(x - 3) % 7");
            assert_eq!(answered(&signed_by_seven, "caller", "caller(6, 16)"), ok("142"));
            assert_eq!(marked_for_the_checker(&signed_by_seven, pick), 2, "the length load and the read at the base plus a signed remainder by seven");
        }

        const DECIDED: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn summed(v, mode, n) {\n    if (n < 0) { return none() }\n    let m = 2\n    if (CONDITION) { m = 4 }\n    let s = 0\n    let k = 0\n    while (k < m) {\n        s = s + v[k + n]\n        k = k + 1\n    }\n    return s\n}\nfn caller(n) {\n    return summed([1, 2, 4, 8, 16], 1, n % 2)\n}";

        #[test]
        fn an_if_decided_by_proved_values_lowers_the_side_it_takes_and_one_that_reads_an_element_is_not_decided() {
            let summed = "summed<NumArray,Num,Num>";
            let decided = DECIDED.replace("CONDITION", "mode == 1");
            assert_eq!(["caller(0)", "caller(1)"].map(|call| answered(&decided, "caller", call)), [ok("15"), ok("30")]);
            let undecided = format!("{decided}\nfn other(n) {{\n    return summed([1, 2, 4, 8, 16], 0, n % 2)\n}}");
            assert_eq!([copies_and_checks(&decided, summed), copies_and_checks(&undecided, summed)], [(5, 0), (2, 0)]);
            let read = DECIDED.replace("CONDITION", "v[n + 5] >= 0");
            assert_eq!(answered(&read, "caller", "caller(0)"), Err("index 5 out of bounds (len 5)".to_string()));
        }

        const STEPPED_PASSES: &str = "fn odd(v, m) {\n    let s = 0\n    let k = 1\n    while (k < 8) {\n        if (v[k] == 0) { return 0 - k }\n        s = s * m + v[k]\n        k = k + 2\n    }\n    return s\n}\nfn caller(z, m) {\n    let v = map(range(0, 8), |i| i + 1)\n    if (z < 8) { v[z] = 0 }\n    return odd(v, m)\n}";

        #[test]
        fn a_few_literal_passes_lowered_one_by_one_return_early_and_carry_past_64_bits_as_the_loop_does() {
            assert_eq!(answered(STEPPED_PASSES, "caller", "caller(9, 1000)"), ok("2004006008"));
            assert_eq!(answered(STEPPED_PASSES, "caller", "caller(5, 1000)"), ok("-5"));
            assert_eq!(answered(STEPPED_PASSES, "caller", "caller(9, 10000000000)"), ok("2000000000400000000060000000008"));
        }

        const STALE: &str ="fn walk(v, h, w) {\n    let t = 0\n    let b = 0\n    let y = 0\n    while (y < h) {\n        let x = 0\n        while (x < w) {\n            t = t * 10 + v[b + x]\n            x = x + 1\n        }\n        let b = y * 4 + 4\n        y = y + 1\n    }\n    return t\n}\nfn caller(h, w) {\n    return walk([1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 1, 2], h, w)\n}";

        #[test]
        fn a_nested_read_through_a_name_set_after_it_keeps_its_own_check() {
            assert_eq!(answered(STALE, "caller", "caller(2, 2)"), ok("1256"));
            assert_eq!(answered(STALE, "caller", "caller(3, 2)"), ok("125690"));
        }

        const PICKED: &str = "fn pick(s, k) {\n    let c = 858993459 * 4294967297\n    return s[c * K + k]\n}\nfn caller(k) {\n    return pick(\"abc\", k)\n}";

        #[test]
        fn text_indexed_past_64_bits_is_refused_as_a_bigint_index() {
            let wide = PICKED.replace("K", "5");
            assert_eq!(answered(&wide, "caller", "caller(1)"), Err("cannot index str with bigint".to_string()));
            let fitting = PICKED.replace("K", "0");
            assert_eq!(answered(&fitting, "caller", "caller(1)"), ok("b"));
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

        const FAILED_PAST_EXACT: &str = "fn f(n) {\n    let big = n * n * n * n\n    let d = (big + n) - big\n    return n / d + none()\n}\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn caller() {\n    return f(5)\n}";

        #[test]
        fn a_float_run_that_fails_after_passing_two_to_the_fifty_three_is_answered_exactly_and_one_that_fails_below_it_keeps_its_error() {
            let answers = ["f(300000)", "f(0)"].map(|call| answered(FAILED_PAST_EXACT, "f", call));
            assert_eq!(answers, [ok("1"), Err("division by zero".to_string())]);
        }

        const PAST_EXACT_FRACTION: &str = "fn f(x, n) {\n    let big = n * n * n * n\n    let d = (big + n) - big\n    return d + x\n}";

        #[test]
        fn a_float_run_given_a_fraction_that_passes_two_to_the_fifty_three_is_answered_exactly_and_one_below_it_as_it_ran() {
            let answers = ["f(0.5, 3)", "f(0.5, 300000)"].map(|call| answered(PAST_EXACT_FRACTION, "f", call));
            assert_eq!(answers, [ok("3.5"), ok("300000.5")]);
        }


        #[test]
        fn a_call_before_the_line_that_enables_f64_answers_exactly_and_one_after_it_rounds() {
            let answered = |enabled: bool| {
                let mut interp = Interpreter::new();
                interp.exec(PAST_EXACT_FRACTION).expect("the program runs");
                if enabled {
                    interp.exec("enable f64").expect("f64 is enabled");
                }
                interp.set_compiled_dispatch(Rc::new(build(&format!("{PAST_EXACT_FRACTION}\nenable f64")).expect("the program builds")));
                interp.eval("f(0.5, 300000)").map(|v| v.display()).map_err(|e| e.to_string())
            };
            assert_eq!([answered(false), answered(true)], [ok("300000.5"), ok("0.5")]);
        }

        const PAST_NUMBERS: &str ="fn spanned(n) {\n    let b = n * 1099511627776\n    return len(range(b, b + 3))\n}\nfn counted(n) {\n    let b = n * 1099511627776\n    let s = 0\n    for i in b..b + 3 {\n        s = s + 1\n    }\n    return s\n}\nfn dotted(n) {\n    let m = n * n\n    for i in 0..m {\n        return i\n    }\n    return 0\n}\nfn squared(n) {\n    let m = n * n\n    return len(range(0, m))\n}";

        #[test]
        fn a_range_is_refused_where_the_interpreter_refuses_its_bounds_as_bignums_and_answered_where_it_takes_them() {
            let expects = Err("range() expects numbers".to_string());
            let calls = [("spanned", "spanned(5)"), ("spanned", "spanned(1048576)"), ("counted", "counted(1048576)"), ("dotted", "dotted(4294967296)"), ("squared", "squared(4294967296)")];
            let answers = calls.map(|(name, call)| answered(PAST_NUMBERS, name, call));
            assert_eq!(answers, [ok("3"), expects.clone(), ok("3"), Err("range requires two numbers".to_string()), expects]);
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

        const TINY: &str = "fn tiny(n) {\n    return \"eps \" + n / 1000000000000\n}";

        #[test]
        fn a_small_number_joined_to_text_reads_as_the_interpreter_shows_it() {
            assert_eq!(answered(TINY, "tiny", "tiny(8.854187812)"), ok("eps 0.000000000008854187812"));
            assert_eq!(answered(TINY, "tiny", "tiny(3000000000000)"), ok("eps 3"));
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
        const HEX_SWAPPED: &str = "fn to_hex(n) {\n    let digits = \"0123456789abcdef\"\n    let x = n\n    let out = \"\"\n    while (x > 0) {\n        out = digits[x % 16] + out\n        digits = \"fedcba9876543210\"\n        x = floor(x / 16)\n    }\n    return out\n}";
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
            assert_eq!(answered(HEX_SWAPPED, "to_hex", "to_hex(906609)"), interpreted(HEX_SWAPPED, "to_hex(906609)"));
            assert_eq!(marks_and_checks(&integer_clif(HEX_SWAPPED, "to_hex")), (2, 1));
            assert_eq!(answered(HEX_PAST, "to_hex", "to_hex(16)"), Err("index 16 out of bounds (len 16)".to_string()));
            assert_eq!(marks_and_checks(&integer_clif(HEX_PAST, "to_hex")), (0, 1));
        }

        const PAST_EXACT_LETTER: &str =
            "enable f64\nfn f() {\n    let letters = \"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.,\"\n    let out = \"!\"\n    out = letters[(2^TOP + 100) - 2^TOP - 50] + out\n    return out\n}";

        #[test]
        fn a_letter_at_a_place_proved_by_floats_that_stay_exact_is_read_unchecked_and_one_whose_sum_passes_two_to_the_fifty_three_is_checked() {
            let [exact, rounded] = ["40", "60"].map(|top| PAST_EXACT_LETTER.replace("TOP", top));
            assert_eq!([answered(&exact, "f", "f()"), answered(&rounded, "f", "f()")], [ok("O!"), ok("e!")]);
            let checks = |src: &str| float_clif(src, "f").matches(" ult ").count();
            assert_eq!([checks(&exact), checks(&rounded)], [0, 1]);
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

        pub(super) fn float_clif(src: &str, function: &str) -> String {
            let text = Decomposer::disassemble(parse_program(src).unwrap(), Limits::default()).unwrap();
            let heading = format!("== {function} clif ==");
            let start = text.find(&heading).expect("the float lowering's CLIF is shown");
            let section = &text[start + heading.len()..];
            section[..section.find("\n== ").unwrap_or(section.len())].to_string()
        }

        fn marks(clif: &str) -> (usize, usize, usize) {
            let lengths = clif.lines().filter(|line| line.contains("load.i64") && line.trim_end().ends_with("+8")).count();
            (clif.lines().filter(|line| line.contains(" = load") && line.contains(" readonly ") && line.trim_end().ends_with("+24")).count(), clif.matches("fcvt_to_sint").count(), lengths)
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
            assert_eq!(integer_clif(REMAINDERS, "build<Str,Num>").matches(" sge ").count(), 0);
            assert_eq!(integer_clif(REMAINDERS, "back<Str,Num>").matches(" sge ").count(), 1);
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
        use super::arrays::{answered, ok};
        use super::strings::float_clif;
        use crate::decomposer::arrt::live;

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

        #[cfg(target_arch = "aarch64")]
        #[test]
        fn a_clamp_at_zero_selects_the_zero_register_and_a_clamp_at_one_holds_its_bound_in_a_register() {
            let clamp = |at: &str| format!("fn clamped(v) {{\n    if (v < {at}) {{ v = {at} }}\n    return v\n}}\nfn caller(v) {{\n    return clamped(v)\n}}");
            let (at_zero, at_one) = (clamp("0"), clamp("1"));
            let answers = ["0 - 5", "5"].map(|v| [answered(&at_zero, "caller", &format!("caller({v})")), answered(&at_one, "caller", &format!("caller({v})"))]);
            assert_eq!(answers, [[ok("0"), ok("1")], [ok("5"), ok("5")]]);
            let zero_selects = |src: &str| integer_machine_code(src, "clamped").lines().filter(|line| line.trim_end().ends_with(", xzr, gt")).count();
            assert_eq!([zero_selects(&at_zero), zero_selects(&at_one)], [1, 0]);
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
        fn a_document_that_enables_f64_compiles_its_float_lowering_without_noting_two_to_the_fifty_third() {
            let notes = |src: &str| float_clif(src, "power").matches("= fabs ").count();
            assert_eq!((notes(POWER), notes(&floats(POWER))), (2, 0));
        }

        #[test]
        fn a_document_that_enables_f64_runs_a_default_mode_call_on_its_integer_lowering_without_a_trial() {
            let mixed = format!("enable f64\nenable i64\n{POWER}");
            let (shown, jit, _) = through_jit(&mixed, "power(36)");
            assert_eq!((shown, jit.whole_runs("power")), (3u128.pow(36).to_string(), 0));
            let (shown, jit, _) = through_jit(POWER, "power(36)");
            assert_eq!((shown, jit.whole_runs("power")), (3u128.pow(36).to_string(), 1));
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

        const REMAINDER: &str = "fn scaled(a, b) {\n    let r = a % b\n    return r * 1000000007 * 1000000007\n}";

        #[test]
        fn a_remainder_by_a_variable_is_whole_past_two_to_the_fifty_third_and_a_zero_divisor_fails() {
            assert_eq!(answered(REMAINDER, "scaled", "scaled(5, 3)"), ok("2000000028000000098"));
            assert_eq!(answered(REMAINDER, "scaled", "scaled(0 - 5, 3)"), ok("-2000000028000000098"));
            assert_eq!(answered(REMAINDER, "scaled", "scaled(5, 0)"), Err("modulo by zero".to_string()));
        }

        const POWERED: &str = "fn powered(b, e) {\n    return b ^ e\n}\nfn doubled(e) {\n    return 2 ^ e\n}";

        #[test]
        fn a_power_by_a_variable_is_whole_past_each_width_and_a_negative_exponent_leaves_for_a_fraction() {
            assert_eq!(answered(POWERED, "powered", "powered(3, 39)"), ok("4052555153018976267"));
            assert_eq!(answered(POWERED, "powered", "powered(3, 40)"), ok("12157665459056928801"));
            assert_eq!(answered(POWERED, "powered", "powered(0 - 3, 41)"), ok("-36472996377170786403"));
            assert_eq!(answered(POWERED, "powered", "powered(3, 81)"), ok("443426488243037769948249630619149892803"));
            assert_eq!(answered(POWERED, "powered", "powered(0, 0)"), ok("1"));
            assert_eq!(answered(POWERED, "powered", "powered(2, 0 - 3)"), ok("0.125"));
            assert_eq!(answered(POWERED, "doubled", "doubled(62)"), ok("4611686018427387904"));
            assert_eq!(answered(POWERED, "doubled", "doubled(63)"), ok("9223372036854775808"));
            assert_eq!(answered(POWERED, "doubled", "doubled(0 - 1)"), ok("0.5"));
        }

        const SIGNED: &str = "fn sign_of(a, b) {\n    return copysign(1, a % b)\n}";

        #[test]
        fn a_zero_remainder_has_no_sign_in_either_lowering_until_enable_f64() {
            assert_eq!(answered(SIGNED, "sign_of", "sign_of(0 - 6, 3)"), ok("1"));
            assert_eq!(answered(&format!("enable f64\n{SIGNED}"), "sign_of", "sign_of(0 - 6, 3)"), ok("-1"));
        }

        const AFTER_OVERFLOW: &str = "fn after(a, z) {\n    let x = a * a * a * a * a\n    let r = 7 % z\n    if (x > 0) { return r }\n    return 0\n}";

        #[test]
        fn a_whole_local_carried_past_two_slots_is_the_number_the_interpreter_holds() {
            assert_eq!(answered(AFTER_OVERFLOW, "after", "after(1073741824, 5)"), ok("2"));
            assert_eq!(answered(AFTER_OVERFLOW, "after", "after(1073741824, 0)"), Err("modulo by zero".to_string()));
        }

        const CLAMPED: &str = "fn clamped(n) {\n    let big = 1\n    let i = 0\n    let v = 5\n    while (i < n) {\n        big = big * 1000\n        v = v - 1\n        if (v < 0) { v = 0 }\n        i = i + 1\n    }\n    return big + v\n}";

        #[test]
        fn a_clamp_chosen_without_a_branch_carries_into_two_slots() {
            assert_eq!(shown(CLAMPED, "clamped(3)"), "1000000002");
            assert_eq!(shown(CLAMPED, "clamped(9)"), 10u128.pow(27).to_string());
        }

        const DIVIDED: &str = "fn divided(a, b, n) {\n    let big = 1\n    let i = 0\n    while (i < n) {\n        big = big * 1000\n        i = i + 1\n    }\n    return [floor(a / b), ceil(a / b), a % b, floor(big / b) % 1000, big % b, a * b, 2^(n * 18)]\n}";

        #[test]
        fn a_division_a_product_and_a_power_of_two_in_two_slots_agree_with_one_slot_and_past_two_slots() {
            assert_eq!(answered(DIVIDED, "divided", "divided(0 - 7, 0 - 3, 0)"), ok("[2, 3, -1, -1, 1, 21, 1]"));
            let power = (1u128 << 126).to_string();
            assert_eq!(answered(DIVIDED, "divided", "divided(0 - 7, 0 - 3, 7)"), Ok(format!("[2, 3, -1, -334, 1, 21, {power}]")));
            let past = DIVIDED.replace("2^(n * 18)", "2^(n * 19)");
            assert_eq!(answered(&past, "divided", "divided(0 - 7, 0 - 3, 7)"), Ok(format!("[2, 3, -1, -334, 1, 21, {}]", "10889035741470030830827987437816582766592")));
        }

        const SCALED: &str = "fn scaled(values) {\n    let running = 0.0\n    let k = 1\n    while k < len(values) {\n        if running > 0 {\n            return k / running\n        }\n        k = k + 1\n    }\n    return 0\n}";

        #[test]
        fn a_division_under_a_guard_that_cannot_hold_builds_and_one_under_a_guard_that_holds_divides() {
            assert_eq!(answered(SCALED, "scaled", "scaled([1, 2, 3])"), ok("0"));
            let held = SCALED.replace("let running = 0.0", "let running = 2.0");
            assert_eq!(answered(&held, "scaled", "scaled([1, 2, 3])"), ok("0.5"));
        }

        fn typed_on(src: &str, name: &str, call: &str) -> (Result<String, String>, bool) {
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            let through = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            assert_eq!(through, interpreted(src, call), "{call} answers as the interpreter does");
            (through, !jit.compiled_types(&interp, name).is_empty())
        }

        const STATED_FLOAT: &str = "fn difference(signal, lag: float) -> float {\n    let total: float = 0.0\n    let i = 0\n    while i + lag < len(signal) {\n        let d = signal[i] - signal[i + lag]\n        total = total + d * d\n        i = i + 1\n    }\n    return total\n}";

        #[test]
        fn a_function_whose_stated_types_are_all_float_is_compiled_with_types_and_one_stated_str_is_not() {
            assert_eq!(answered(STATED_FLOAT, "difference", "difference([1, 4, 2, 8], 1)"), ok("49"));
            let numbered = STATED_FLOAT.replace("-> float", "-> number");
            assert_eq!(answered(&numbered, "difference", "difference([1, 4, 2, 8], 1)"), ok("49"));
            let text = STATED_FLOAT.replace("-> float", "-> str");
            assert_eq!(typed_on(&text, "difference", "difference([1, 4, 2, 8], 1)"), (ok("49"), false));
        }

        const GROWN: &str = "fn grow(n) {\n    let s: float = 9007199254740990\n    let i = 0\n    while i < n {\n        s = s + 1\n        i = i + 1\n    }\n    return s\n}";

        #[test]
        fn a_local_stated_float_refuses_a_whole_number_past_two_to_the_53_and_an_untyped_one_holds_it() {
            let refused = Err("cannot assign 9007199254740993 to 's' (declared float); value left unchanged".to_string());
            assert_eq!(answered(GROWN, "grow", "grow(5)"), refused);
            assert_eq!(answered(GROWN, "grow", "grow(2)"), ok("9007199254740992"));
            let untyped = GROWN.replace("let s: float", "let s");
            assert_eq!(answered(&untyped, "grow", "grow(5)"), ok("9007199254740995"));
        }

        const CIRCLED: &str = "fn circle(r) {\n    return 2 * pi * r + e\n}\nfn own(r) {\n    let pi = 3\n    return pi * r\n}";

        #[test]
        fn a_function_reading_pi_and_e_is_compiled_with_types_and_a_variable_named_pi_sends_the_call_back() {
            assert_eq!(answered(CIRCLED, "circle", "circle(1)"), ok("9.0014671356"));
            assert_eq!(answered(CIRCLED, "own", "own(2)"), ok("6"));
            let shadowed = format!("let pi = 3\n{CIRCLED}");
            assert_eq!(typed_on(&shadowed, "circle", "circle(1)"), (ok("8.7182818285"), false));
        }

        const CLAMPED_TO_ONE: &str = "fn clamp(x) {\n    return min(1, max(0, x))\n}";

        #[test]
        fn min_and_max_of_two_numbers_compile_with_types_and_a_nan_loses_to_the_number() {
            assert_eq!(answered(CLAMPED_TO_ONE, "clamp", "clamp(0.5)"), ok("0.5"));
            assert_eq!(answered(CLAMPED_TO_ONE, "clamp", "clamp(3)"), ok("1"));
            assert_eq!(answered(CLAMPED_TO_ONE, "clamp", "clamp(0 - 3)"), ok("0"));
            assert_eq!(compiled(CLAMPED_TO_ONE, "clamp", &[Value::Number(f64::NAN)]), Some(ok("0")));
        }

        const COUNTED: &str = "fn count(n: int) -> int {\n    let total: int = 0\n    let i: int = 0\n    while i < n {\n        total = total + i\n        i = i + 1\n    }\n    return total\n}";

        #[test]
        fn a_function_whose_stated_ints_are_proved_whole_is_compiled_with_types_and_one_halving_its_int_is_not() {
            assert_eq!(answered(COUNTED, "count", "count(10)"), ok("45"));
            let halved = COUNTED.replace("total = total + i", "total = total + i / 2");
            let refused = Err("cannot assign 0.5 to 'total' (declared int); value left unchanged".to_string());
            assert_eq!(typed_on(&halved, "count", "count(10)"), (refused, false));
        }

        const TOTALLED: &str = "fn total(xs) -> int {\n    let s: int = 0\n    for x in xs {\n        s = s + x\n    }\n    return s\n}";

        #[test]
        fn a_stated_int_proved_through_a_whole_array_given_a_fraction_raises_the_interpreters_error() {
            let refused = Err("cannot assign 1.5 to 's' (declared int); value left unchanged".to_string());
            assert_eq!(typed_on(TOTALLED, "total", "total([1.5, 2])"), (refused, true));
            assert_eq!(typed_on(TOTALLED, "total", "total([1, 2])"), (ok("3"), true));
        }

        #[test]
        fn a_stated_int_given_a_fraction_raises_the_interpreters_error_and_given_a_whole_number_runs_typed() {
            let refused = Err("count(): parameter 'n': cannot coerce number 2.5 to int".to_string());
            assert_eq!(typed_on(COUNTED, "count", "count(2.5)"), (interpreted(COUNTED, "count(2.5)"), true));
            assert_eq!(interpreted(COUNTED, "count(2.5)"), refused);
            assert_eq!(typed_on(COUNTED, "count", "count(3)"), (ok("3"), true));
        }

        const LABELLED: &str = "fn label(on: bool, name: str) -> str {\n    if on {\n        return name + \"!\"\n    }\n    return name\n}";

        #[test]
        fn a_function_stated_bool_and_str_is_compiled_with_types_and_given_a_number_for_the_bool_runs_dynamic() {
            assert_eq!(answered(LABELLED, "label", "label(true, \"a\")"), ok("a!"));
            assert_eq!(typed_on(LABELLED, "label", "label(false, \"a\")"), (ok("a"), true));
            assert_eq!(typed_on(LABELLED, "label", "label(1, \"a\")"), (ok("a!"), false));
        }

        #[test]
        fn a_stated_float_given_a_bool_or_text_is_converted_as_the_interpreter_converts_it() {
            let flag = "fn one() {\n    let x: float = true\n    return x + 1\n}";
            assert_eq!(typed_on(flag, "one", "one()"), (ok("2"), false));
            let half = "fn half(x: float) {\n    return x / 2\n}";
            assert_eq!(typed_on(half, "half", "half(\"3\")"), (ok("1.5"), true));
            assert_eq!(typed_on(half, "half", "half(3)"), (ok("1.5"), true));
        }

        const WINDOW: &str = "fn step(state, at) {\n    state[at] = state[at] % 2^62 * 5 + at + 1\n    return state\n}\nfn run(n) {\n    let state = map(range(0, 2), |k| 5)\n    let c = 0\n    while (c < n) {\n        state = step(state, c % 2)\n        c = c + 1\n    }\n    return state[0] % 1000 + state[1]\n}";

        fn compiled_on(src: &str, call: &str) -> (Result<String, String>, usize) {
            let jit = Rc::new(build(src).expect("the program builds"));
            let mut interp = Interpreter::new();
            interp.exec(src).expect("the program runs");
            interp.set_compiled_dispatch(jit.clone());
            let before = live();
            let through = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            let again = interp.eval(call).map(|v| v.display()).map_err(|e| e.to_string());
            assert_eq!(live(), before, "{call} leaves no array behind");
            assert_eq!(through, interpreted(src, call), "{call} answers as the interpreter does");
            assert_eq!(again, through, "{call} answers the same once its arrays have learned two slots");
            (through, jit.continued_on_dynamic_values())
        }

        #[test]
        fn a_value_past_two_to_the_sixty_third_stored_in_an_array_keeps_the_call_in_two_slots() {
            let mut state = [5u128, 5];
            for c in 0..100 {
                state[c % 2] = state[c % 2] % (1 << 62) * 5 + c as u128 % 2 + 1;
            }
            assert_eq!(compiled_on(WINDOW, "run(100)"), (Ok((state[0] % 1000 + state[1]).to_string()), 0));
            let past = WINDOW.replace("% 2^62 * 5", "* 5");
            assert_eq!(compiled_on(&past, "run(140)").1, 2);
        }

        #[test]
        fn a_call_made_in_two_slots_goes_straight_to_the_callees_two_slot_variant() {
            let (_, jit, _) = through_jit(WINDOW, "run(100)");
            assert_eq!(jit.entered_through_rust(), 0);
            let half = "fn half(n) {\n    return floor(n / 2)\n}";
            let (shown, jit, _) = through_jit(half, "half(1e19)");
            assert_eq!((shown, jit.entered_through_rust()), ("5000000000000000000".to_string(), 1));
        }

        const PAST_HALF: &str = "fn walk(n, top) {\n    let x = 0\n    let k = 0\n    while (k < n) {\n        x = x + 2^60\n        k = k + 1\n    }\n    x = x - top * 2^60\n    return x % 1000 + k\n}";

        fn walked(call: &str) -> (Result<String, String>, usize, usize) {
            let (shown, jit, _) = through_jit(PAST_HALF, call);
            assert_eq!(Ok(shown.clone()), interpreted(PAST_HALF, call), "{call} answers as the interpreter does");
            (Ok(shown), jit.continued(Target::Narrow), jit.continued(Target::Wide))
        }

        #[test]
        fn a_sum_past_two_to_the_sixty_three_runs_on_in_one_unsigned_slot_and_one_past_two_to_the_sixty_four_or_below_zero_goes_to_two() {
            let left = ((12u128 - 5) << 60) % 1000 + 12;
            assert_eq!(walked("walk(12, 5)"), (Ok(left.to_string()), 1, 0), "below 2^64, every round past 2^63 is one slot");
            assert_eq!(walked("walk(20, 5)").2, 1, "past 2^64 the sum goes on in two slots");
            assert_eq!(walked("walk(12, 13)").2, 1, "a difference below 0 goes on in two slots");
        }

        const LITERAL: &str = "fn step(state, at) {\n    let next = state[at] % 2^62 * 5 + at + 1\n    if (at == 0) { return [next, state[1]] }\n    return [state[0], next]\n}";
        const MAPPED: &str = "fn step(state, at) {\n    return map(range(0, 2), |k| state[k] % 2^62 * 5 + k + 1)\n}";

        fn stepping(step: &str) -> String {
            let (_, run) = WINDOW.split_once("\nfn run").expect("the window program has a run");
            format!("{step}\nfn run{run}")
        }

        #[test]
        fn a_value_past_two_to_the_sixty_third_made_into_a_literal_or_a_map_keeps_the_call_in_two_slots() {
            let mut paired = [5u128, 5];
            let mut both = [5u128, 5];
            for c in 0..100 {
                paired[c % 2] = paired[c % 2] % (1 << 62) * 5 + c as u128 % 2 + 1;
                both = [both[0] % (1 << 62) * 5 + 1, both[1] % (1 << 62) * 5 + 2];
            }
            assert_eq!(compiled_on(&stepping(LITERAL), "run(100)"), (Ok((paired[0] % 1000 + paired[1]).to_string()), 0));
            assert_eq!(compiled_on(&stepping(MAPPED), "run(100)"), (Ok((both[0] % 1000 + both[1]).to_string()), 0));
            let past = |step: &str| stepping(&step.replace("% 2^62 * 5", "* 5"));
            assert_eq!((compiled_on(&past(LITERAL), "run(140)").1, compiled_on(&past(MAPPED), "run(70)").1), (2, 2));
        }

        const PUSHED: &str = "fn f(n) {\n    let a = [1]\n    let x = n * n\n    a = push(a, x)\n    return len(a)\n}";
        const PUSHED_BACK: &str = "fn f(n) {\n    let a = [1]\n    return push(a, n * n)\n}";

        #[test]
        fn a_push_of_a_value_past_one_slot_hands_over_the_array_it_moves() {
            let answers = [compiled_on(PUSHED, "f(5)").0, compiled_on(PUSHED, "f(4294967296)").0, compiled_on(PUSHED_BACK, "f(4294967296)").0];
            assert_eq!(answers, [Ok("2".to_string()), Ok("2".to_string()), Ok("[1, 18446744073709551616]".to_string())]);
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
            let past_two_slots = (0..90).fold(1u64, |x, _| x * 3 % 1000) + 7;
            assert_eq!(shown(src, "grow(90)"), past_two_slots.to_string(), "the rounds left are cut again inside the rounds a cut left");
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
        fn a_remainder_by_zero_fails_a_test_of_being_a_multiple() {
            let src = "fn divides(n, d) {\n    if (n % d == 0) { return 1 }\n    return 0\n}";
            assert_eq!(answered(src, "divides", "divides(6, 0)"), Err("modulo by zero".to_string()));
            assert_eq!(shown(src, "divides(6, 3)"), "1");
        }

        #[test]
        fn a_remainder_that_is_not_zero_is_told_apart_from_one_that_is() {
            let by_variable = "fn odd(n, d) {\n    if (n % d != 0) { return 1 }\n    return 0\n}";
            assert_eq!(shown(by_variable, "odd(7, 2)"), "1");
            assert_eq!(shown(by_variable, "odd(8, 2)"), "0");
            assert_eq!(answered(by_variable, "odd", "odd(8, 0)"), Err("modulo by zero".to_string()));
            let by_literal = "fn odd(n) {\n    if (n % 3 != 0) { return 1 }\n    return 0\n}";
            assert_eq!(shown(by_literal, "odd(7)"), "1");
            assert_eq!(shown(by_literal, "odd(9)"), "0");
        }

        #[test]
        fn floor_division_rounds_toward_negative_infinity() {
            let src = "fn quarter(a) {\n    return floor(a / 4)\n}";
            assert_eq!(shown(src, "quarter(-7)"), "-2");
            assert_eq!(shown(src, "quarter(7)"), "1");
            assert_eq!(shown(src, "quarter(-8)"), "-2");
            assert_eq!(shown(src, "quarter(8)"), "2");
            let against = "fn against(a) {\n    return floor(a / -4)\n}";
            assert_eq!(shown(against, "against(7)"), "-2");
            assert_eq!(shown(against, "against(-7)"), "1");
        }

        #[test]
        fn ceiling_division_rounds_toward_positive_infinity() {
            let src = "fn quarter(a) {\n    return ceil(a / 4)\n}";
            assert_eq!(shown(src, "quarter(-7)"), "-1");
            assert_eq!(shown(src, "quarter(7)"), "2");
            assert_eq!(shown(src, "quarter(-8)"), "-2");
            assert_eq!(shown(src, "quarter(8)"), "2");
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
            let refused = Err("fn 'each' cannot read 'xs' from the function around it; use a closure, which captures it".to_string());
            assert_eq!(served(unlowered, "twice([1, 2])"), (refused, 0));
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
        fn a_typed_function_given_a_tuple_it_has_no_operation_for_answers_typed_on_values() {
            let src = "fn twice(n) {\n    return n + n\n}\nfn f(xs) {\n    return twice([xs.len(), \"a\"])\n}";
            assert_eq!(tiered(src, "twice(4)"), (Ok("8".to_string()), 1, 0));
            assert_eq!(tiered(src, "twice([1, \"a\"])"), (interpreted(src, "twice([1, \"a\"])"), 1, 0));
            assert_eq!(tiered(src, "f([1])"), (interpreted(src, "f([1])"), 1, 0));
            assert_eq!(interpreted(src, "f([1])"), Ok("[1, \"a\", 1, \"a\"]".to_string()));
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
                assert_eq!(session(missing, &["f([1])"]), (vec![err("undefined variable 'h'")], 1));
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
            fn a_name_a_loop_solves_for_is_read_through_the_interpreter_inside_and_after_the_loop() {
                let after = "fn square(x) {\n    return x * x\n}\nfn f(xs) {\n    let inv = xs.len()\n    for k in xs {\n        let inv = solve!(x, square)\n    }\n    return inv\n}";
                let inside = "fn square(x) {\n    return x * x\n}\nfn f(xs) {\n    let inv = xs.len()\n    let seen = 0\n    for k in xs {\n        seen = inv\n        let inv = solve!(x, square)\n    }\n    return seen\n}";
                let looped = "fn square(x) {\n    return x * x\n}\nfn f(xs) {\n    let inv = xs.len()\n    let seen = 0\n    let k = 0\n    while (k < xs.len()) {\n        seen = inv\n        let inv = solve!(x, square)\n        k = k + 1\n    }\n    return seen\n}";
                let calls = ["f([])", "f([1, 2])"];
                let unbound = vec![ok("0"), ok("fn inv")];
                let programs = [after, inside, looped];
                assert_eq!(programs.map(|src| session(src, &calls)), [(unbound.clone(), 2), (unbound.clone(), 2), (unbound.clone(), 2)]);
                assert_eq!(programs.map(|src| reference(src, &calls)), [unbound.clone(), unbound.clone(), unbound]);
            }

            #[test]
            fn a_nested_fn_is_defined_and_one_naming_a_local_of_its_maker_is_refused() {
                let apart = "fn outer(xs) {\n    fn twice(v) {\n        return v * 2\n    }\n    return twice(xs.len())\n}";
                assert_eq!(session(apart, &["outer([1, 2])"]), (vec![ok("4")], 1));
                let sharing = "fn outer(xs) {\n    fn twice() {\n        return xs.len() * 2\n    }\n    return twice()\n}";
                let refused = Err("fn 'twice' cannot read 'xs' from the function around it; use a closure, which captures it".to_string());
                assert_eq!(session(sharing, &["outer([1, 2])"]), (vec![refused], 0));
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
            fn a_nested_fn_shadowing_a_compiled_function_ends_with_its_maker() {
                let src = "fn helper() {\n    return 1\n}\nfn setup(xs) {\n    fn helper() {\n        return 2\n    }\n    return xs.len() + helper()\n}";
                let calls = ["helper()", "setup([1])", "helper()"];
                assert_eq!(session(src, &calls), (vec![ok("1"), ok("3"), ok("1")], 3));
                assert_eq!(reference(src, &calls), vec![ok("1"), ok("3"), ok("1")]);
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
                assert_eq!(served(typed, "outer([1, 2])"), (Ok("8".to_string()), 1));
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
                assert_eq!((fast.eval("outer([1, 2])").unwrap().display(), count.get()), ("200".to_string(), 0));
            }

            #[test]
            fn a_redefined_callee_is_called_as_redefined() {
                let mut interp = Interpreter::new();
                interp.exec(NESTED_CALLS).unwrap();
                let count = counting::count_dispatch(&mut interp, Rc::new(build(NESTED_CALLS).unwrap()));
                interp.exec("fn inner(xs) {\n    return xs.len() * 10\n}").unwrap();
                assert_eq!((interp.eval("outer([1, 2])").unwrap().display(), count.get()), ("40".to_string(), 0));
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
                let refused = Err("fn 'size' cannot read 'self' from the function around it; use a closure, which captures it".to_string());
                assert_eq!(served(unlowered, "f([1, 2, 3, 4])"), (refused, 2));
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
            fn a_method_parameter_refuses_naming_the_method_as_a_function_does() {
                let src = "impl P {\n    fn scale(self, k: int) {\n        return self.x * k\n    }\n}\nfn f(xs) {\n    let p = {__type: \"P\", x: xs.len()}\n    return p.scale(2.5)\n}";
                let refused = Err("P::scale(): parameter 'k': cannot coerce number 2.5 to int".to_string());
                assert_eq!(interpreted(src, "f([1])"), refused);
                assert_eq!(served(src, "f([1])"), (refused, 2));
                let fits = src.replace("2.5", "2");
                assert_eq!(served(&fits, "f([1])"), (Ok("2".to_string()), 2));
            }

            #[test]
            fn a_method_return_type_is_applied_as_a_function_does() {
                let src = "impl P {\n    fn half(self) -> int {\n        return self.x / 2\n    }\n}\nfn f(xs) {\n    let p = {__type: \"P\", x: xs.len()}\n    return p.half()\n}";
                let refused = Err("P::half() return: cannot coerce number 0.5 to int".to_string());
                assert_eq!(interpreted(src, "f([1])"), refused);
                assert_eq!(served(src, "f([1])"), (refused, 2));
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
                assert_eq!(typed_report(words, calls), (interpreted(words, calls), vec![("any".to_string(), Some("array of str".to_string()))]));
            }

            #[test]
            fn a_depth_limit_counts_each_typed_closure_call() {
                let src = "fn f(xs) {\n    return fold(xs, 0, |a, v| a + v)\n}";
                let pair = Value::Array(vec![Value::Number(1.0), Value::Number(2.0)]);
                type Ran = Result<String, String>;
                let outcomes: Vec<(Option<Ran>, Ran)> = (1..=3)
                    .map(|depth| {
                        let limits = Limits { call_depth: Some(depth), iterations: None, number_digits: None };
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
                        let limits = Limits { call_depth: Some(depth), iterations: None, number_digits: None };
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
                        let limits = Limits { call_depth: Some(depth), iterations: None, number_digits: None };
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
                assert_eq!(reference, Ok("method recv 1".to_string()));
            }
        }
    }
}
