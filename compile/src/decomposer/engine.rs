use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::{
    definition_fingerprints, is_pure_numeric_body, parse_program, CompiledDispatch, ExternHandle,
    Expr, Stmt, Value,
};
use cranelift_codegen::ir::AbiParam;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};

use super::integral::Integrality;
use super::lower::{declare_libm, declare_runtime, lower_function, signature_for, FnPlan, LowerCtx};
use super::resolve::{self, Kind, LayoutRegistry};

const MAX_ARITY: usize = 4;

struct Candidate {
    name: String,
    params: Vec<String>,
    body: Vec<Stmt>,
    callees: HashSet<String>,
}

struct CandInfo {
    params: Vec<String>,
    body: Vec<Stmt>,
}

pub struct Decomposer {
    module: RefCell<JITModule>,
    _lib: Option<std::sync::Arc<libloading::Library>>,
    lits: RefCell<Vec<Box<str>>>,
    candidates: HashMap<String, CandInfo>,
    fn_ret: HashMap<String, Kind>,
    base_fn_ids: HashMap<String, FuncId>,
    libm: HashMap<&'static str, FuncId>,
    rt: HashMap<&'static str, FuncId>,
    crate_ids: HashMap<String, FuncId>,
    name_counter: RefCell<u32>,
    slots: RefCell<HashMap<(String, Vec<Kind>), (*const u8, Kind)>>,
    failed: RefCell<HashSet<(String, Vec<Kind>)>>,
    layouts: RefCell<LayoutRegistry>,
    integral: Integrality,
    compiled: HashMap<String, u64>,
    current: RefCell<HashMap<String, u64>>,
}

impl Decomposer {
    pub fn build(source: &str) -> Result<Self, String> {
        Self::build_with_crate(source, &[], None)
    }

    pub fn build_with_shim(source: &str, shim: &LoadedShim) -> Result<Self, String> {
        Self::build_with_crate(source, &shim.symbols, Some(shim.lib.clone()))
    }

    pub fn disassemble(source: &str) -> Result<String, String> {
        let sink: RefCell<Vec<(String, String)>> = RefCell::new(Vec::new());
        Self::compile_source(source, &[], None, Some(&sink))?;
        let mut out = String::new();
        for (name, text) in sink.borrow().iter() {
            out.push_str(&format!("== {name} ==\n{text}\n"));
        }
        Ok(out)
    }

    pub fn build_with_crate(
        source: &str,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<libloading::Library>>,
    ) -> Result<Self, String> {
        Self::compile_source(source, crate_symbols, lib, None)
    }

    fn compile_source(
        source: &str,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::sync::Arc<libloading::Library>>,
        disasm: Option<&RefCell<Vec<(String, String)>>>,
    ) -> Result<Self, String> {
        let mut stmts = parse_program(source).map_err(|e| e.to_string())?;
        let fps = definition_fingerprints(&stmts);
        super::crate_shim::resolve_crate_aliases(&mut stmts);
        let module = make_module(crate_symbols)?;

        let mut jit = Decomposer {
            module: RefCell::new(module),
            _lib: lib,
            lits: RefCell::new(Vec::new()),
            candidates: HashMap::new(),
            fn_ret: HashMap::new(),
            base_fn_ids: HashMap::new(),
            libm: HashMap::new(),
            rt: HashMap::new(),
            crate_ids: HashMap::new(),
            name_counter: RefCell::new(0),
            slots: RefCell::new(HashMap::new()),
            failed: RefCell::new(HashSet::new()),
            layouts: RefCell::new(LayoutRegistry::default()),
            integral: Integrality::default(),
            compiled: HashMap::new(),
            current: RefCell::new(fps.clone()),
        };

        if crate::source_enables_dashu(&stmts) {
            return Ok(jit);
        }

        let all_fns: HashSet<String> = stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::FnDef { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let is_user_fn = |n: &str| all_fns.contains(n);

        let mut definition_counts: HashMap<&str, usize> = HashMap::new();
        for s in &stmts {
            if let Stmt::FnDef { name, .. } = s {
                *definition_counts.entry(name.as_str()).or_default() += 1;
            }
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        for s in &stmts {
            if let Stmt::FnDef { name, params, return_type, body } = s {
                if return_type.is_some() || params.len() > MAX_ARITY {
                    continue;
                }
                if definition_counts.get(name.as_str()).copied().unwrap_or(0) > 1 {
                    continue;
                }
                if params.iter().any(|(_, t)| t.is_some()) {
                    continue;
                }
                if !is_pure_numeric_body(body, name, &is_user_fn) {
                    continue;
                }
                let mut callees = HashSet::new();
                for stmt in body {
                    collect_calls_stmt(stmt, &all_fns, &mut callees);
                }
                candidates.push(Candidate {
                    name: name.clone(),
                    params: params.iter().map(|(p, _)| p.clone()).collect(),
                    body: body.clone(),
                    callees,
                });
            }
        }

        let crate_calls = super::crate_shim::collect_crate_calls(&stmts);
        let crate_kinds = query_crate_kinds(&crate_calls, &jit._lib);
        let fn_ret = resolve_fixpoint(&candidates, &crate_kinds, &jit.layouts);

        let integral_view: Vec<(&str, &[String], &[Stmt])> = candidates
            .iter()
            .map(|c| (c.name.as_str(), c.params.as_slice(), c.body.as_slice()))
            .collect();
        jit.integral = Integrality::analyze(&integral_view);

        {
            let mut module = jit.module.borrow_mut();
            jit.libm = declare_libm(&mut module)?;
            jit.rt = declare_runtime(&mut module)?;
            let pt = module.target_config().pointer_type();
            for c in &crate_calls {
                let mut sig = module.make_signature();
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                if let Ok(id) = module.declare_function(&c.mangled, Linkage::Import, &sig) {
                    jit.crate_ids.insert(c.mangled.clone(), id);
                }
            }
        }

        let mut fn_ids: HashMap<String, FuncId> = HashMap::new();
        let clean: HashSet<String>;
        {
            let mut module = jit.module.borrow_mut();
            for c in &candidates {
                if let Some(&rk) = fn_ret.get(&c.name) {
                    let sig = signature_for(&module, c.params.len(), rk);
                    let id = module
                        .declare_function(&c.name, Linkage::Export, &sig)
                        .map_err(|e| e.to_string())?;
                    fn_ids.insert(c.name.clone(), id);
                }
            }

            let ctx = LowerCtx {
                libm: &jit.libm,
                rt: &jit.rt,
                fn_ids: &fn_ids,
                crate_ids: &jit.crate_ids,
                fn_ret: &fn_ret,
                layouts: &jit.layouts,
                integral: &jit.integral,
                disasm,
            };
            let mut succeeded: HashSet<String> = HashSet::new();
            {
                let mut lits = jit.lits.borrow_mut();
                for (ci, c) in candidates.iter().enumerate() {
                    let Some(&rk) = fn_ret.get(&c.name) else { continue };
                    let Some(resolved) = resolve::resolve(&c.params, &c.body, &fn_ret, &jit.layouts)
                    else {
                        continue;
                    };
                    if resolved.ret_kind != rk {
                        continue;
                    }
                    let plan = FnPlan {
                        name: &c.name,
                        memo: memo_slot(c, rk, ci),
                        var_kinds: &resolved.var_kinds,
                        ret_kind: rk,
                        params: &c.params,
                        body: &c.body,
                    };
                    if lower_function(&mut module, &ctx, &plan, fn_ids[&c.name], &mut lits).is_ok() {
                        succeeded.insert(c.name.clone());
                    }
                }
            }
            module.finalize_definitions().map_err(|e| e.to_string())?;

            clean = clean_set(&candidates, succeeded);
            for c in &candidates {
                let Some(&rk) = fn_ret.get(&c.name) else { continue };
                if clean.contains(&c.name) {
                    let ptr = module.get_finalized_function(fn_ids[&c.name]);
                    let key = (c.name.clone(), vec![Kind::Num; c.params.len()]);
                    jit.slots.borrow_mut().insert(key, (ptr, rk));
                }
            }
        }

        for c in candidates {
            if clean.contains(&c.name) {
                jit.base_fn_ids.insert(c.name.clone(), fn_ids[&c.name]);
            }
            if let Some(&fp) = fps.get(&c.name) {
                jit.compiled.insert(c.name.clone(), fp);
            }
            jit.candidates.insert(c.name.clone(), CandInfo { params: c.params, body: c.body });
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
            Some(s) => {
                self.slots.borrow_mut().insert(key, s);
                Some(s)
            }
            None => {
                self.failed.borrow_mut().insert(key);
                None
            }
        }
    }

    fn compile_variant(&self, name: &str, arg_kinds: &[Kind]) -> Option<(*const u8, Kind)> {
        let cand = self.candidates.get(name)?;
        if arg_kinds.len() != cand.params.len() {
            return None;
        }
        let resolved =
            resolve::resolve_with(&cand.params, arg_kinds, &cand.body, &self.fn_ret, &self.layouts)?;

        let mut module = self.module.borrow_mut();
        let variant_name = {
            let mut c = self.name_counter.borrow_mut();
            *c += 1;
            format!("{name}${}", *c)
        };
        let sig = signature_for(&module, cand.params.len(), resolved.ret_kind);
        let id = module.declare_function(&variant_name, Linkage::Export, &sig).ok()?;
        let ctx = LowerCtx {
            libm: &self.libm,
            rt: &self.rt,
            fn_ids: &self.base_fn_ids,
            crate_ids: &self.crate_ids,
            fn_ret: &self.fn_ret,
            layouts: &self.layouts,
            integral: &self.integral,
            disasm: None,
        };
        let plan = FnPlan {
            name,
            memo: None,
            var_kinds: &resolved.var_kinds,
            ret_kind: resolved.ret_kind,
            params: &cand.params,
            body: &cand.body,
        };
        let ok = {
            let mut lits = self.lits.borrow_mut();
            lower_function(&mut module, &ctx, &plan, id, &mut lits).is_ok()
        };
        module.finalize_definitions().ok()?;
        if !ok {
            return None;
        }
        Some((module.get_finalized_function(id), resolved.ret_kind))
    }

    pub fn set_current(&self, current: HashMap<String, u64>) {
        *self.current.borrow_mut() = current;
    }

    fn value_kind(&self, v: &Value) -> Option<Kind> {
        match v {
            Value::Number(_) => Some(Kind::Num),
            Value::Bool(_) => Some(Kind::Bool),
            Value::Str(_) => Some(Kind::Str),
            Value::Array(items) => match items.first() {
                Some(Value::Str(_)) => Some(Kind::StrArray),
                Some(Value::Bool(_)) => Some(Kind::BoolArray),
                Some(Value::Number(_)) | None => Some(Kind::NumArray),
                _ => None,
            },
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

    fn marshal_value(&self, v: &Value) -> Option<f64> {
        Some(match v {
            Value::Number(n) => *n,
            Value::Bool(b) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            Value::Str(s) => super::strrt::intern(s.clone()) as f64,
            Value::Array(items) => {
                let mut nums = Vec::with_capacity(items.len());
                match items.first() {
                    Some(Value::Str(_)) => {
                        for it in items {
                            match it {
                                Value::Str(s) => nums.push(super::strrt::intern(s.clone()) as f64),
                                _ => return None,
                            }
                        }
                    }
                    Some(Value::Bool(_)) => {
                        for it in items {
                            match it {
                                Value::Bool(b) => nums.push(if *b { 1.0 } else { 0.0 }),
                                _ => return None,
                            }
                        }
                    }
                    _ => {
                        for it in items {
                            match it {
                                Value::Number(n) => nums.push(*n),
                                _ => return None,
                            }
                        }
                    }
                }
                super::arrt::intern(nums) as f64
            }
            Value::Struct(map) => {
                let m = map.borrow();
                let mut slots = Vec::with_capacity(m.len());
                for (_, fv) in m.iter() {
                    slots.push(self.marshal_value(fv)?);
                }
                super::arrt::intern(slots) as f64
            }
            Value::Extern(h) => h.id as f64,
            _ => return None,
        })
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
        let slots = super::arrt::get(id)?;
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

    fn reset_shim_retbuf(&self) {
        if let Some(lib) = self._lib.as_ref() {
            if let Ok(f) = unsafe { lib.get::<unsafe extern "C" fn()>(b"acord__retbuf_reset") } {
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((m.clone(), ptr));
        }
        Ok(LoadedShim { lib: std::sync::Arc::new(lib), symbols, path: path.to_path_buf() })
    }
}

fn memo_slot(c: &Candidate, ret: Kind, index: usize) -> Option<u32> {
    let branching = super::lower::self_call_count(&c.body, &c.name) >= 2;
    (branching && ret == Kind::Num && c.params.len() == 1).then_some(index as u32)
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

fn make_module(crate_symbols: &[(String, *const u8)]) -> Result<JITModule, String> {
    let mut flags = settings::builder();
    flags.set("use_colocated_libcalls", "false").map_err(|e| e.to_string())?;
    flags.set("is_pic", "false").map_err(|e| e.to_string())?;
    flags.set("opt_level", "speed").map_err(|e| e.to_string())?;
    let isa = cranelift_native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;
    let mut jb = JITBuilder::with_isa(isa, default_libcall_names());
    for sym in super::strrt::symbols()
        .into_iter()
        .chain(super::arrt::symbols())
        .chain(super::mathrt::symbols())
        .chain(super::memort::symbols())
    {
        jb.symbol(sym.name, sym.ptr);
    }
    for (name, ptr) in crate_symbols {
        jb.symbol(name.clone(), *ptr);
    }
    Ok(JITModule::new(jb))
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

fn collect_calls_stmt(s: &Stmt, fns: &HashSet<String>, out: &mut HashSet<String>) {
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
    fn call(&self, name: &str, args: &[Value]) -> Option<Value> {
        if args.len() > MAX_ARITY {
            return None;
        }
        let baked = self.compiled.get(name)?;
        if self.current.borrow().get(name) != Some(baked) {
            return None;
        }
        for (needs_int, v) in self.integral.integral_params(name).iter().zip(args) {
            if *needs_int && !is_exact_integer(v) {
                return None;
            }
        }
        for (needs_bound, v) in self.integral.bounded_params(name).iter().zip(args) {
            if *needs_bound && !is_bounded_integer(v) {
                return None;
            }
        }
        let mut arg_kinds = [Kind::Num; MAX_ARITY];
        for (slot, v) in arg_kinds.iter_mut().zip(args) {
            *slot = self.value_kind(v)?;
        }
        let ak = &arg_kinds[..args.len()];
        let (ptr, ret) = self.variant(name, ak)?;

        super::strrt::reset();
        super::arrt::reset();
        super::memort::reset();
        self.reset_shim_retbuf();
        let mut fargs = [0.0f64; MAX_ARITY];
        for (slot, v) in fargs.iter_mut().zip(args) {
            *slot = self.marshal_value(v)?;
        }
        let a = &fargs[..args.len()];
        match ret {
            Kind::Num => {
                let r = unsafe { call_by_arity(ptr, a) };
                r.is_finite().then_some(Value::Number(r))
            }
            Kind::Bool => {
                let r = unsafe { call_by_arity(ptr, a) };
                r.is_finite().then_some(Value::Bool(r != 0.0))
            }
            Kind::Str => {
                let id = unsafe { call_by_arity_i64(ptr, a) };
                super::strrt::get(id).map(Value::Str)
            }
            Kind::NumArray => {
                let id = unsafe { call_by_arity_i64(ptr, a) };
                super::arrt::get(id)
                    .map(|v| Value::Array(v.into_iter().map(Value::Number).collect()))
            }
            Kind::StrArray => {
                let id = unsafe { call_by_arity_i64(ptr, a) };
                super::arrt::get(id).map(|v| {
                    Value::Array(
                        v.into_iter()
                            .map(|f| Value::Str(super::strrt::get(f as i64).unwrap_or_default()))
                            .collect(),
                    )
                })
            }
            Kind::BoolArray => {
                let id = unsafe { call_by_arity_i64(ptr, a) };
                super::arrt::get(id)
                    .map(|v| Value::Array(v.into_iter().map(|f| Value::Bool(f != 0.0)).collect()))
            }
            Kind::Handle => {
                let id = unsafe { call_by_arity_i64(ptr, a) };
                let kind = self.query_obj_typename(id).unwrap_or_else(|| "crate".to_string());
                Some(Value::Extern(ExternHandle { kind, id: id as u64 }))
            }
            Kind::Struct(lid) => {
                let id = unsafe { call_by_arity_i64(ptr, a) };
                self.rebuild_struct(lid, id)
            }
            Kind::Unit => {
                let r = unsafe { call_by_arity(ptr, a) };
                r.is_finite().then_some(Value::Void)
            }
        }
    }
}

impl Decomposer {
    #[cfg(test)]
    fn call_num(&self, name: &str, args: &[f64]) -> Option<f64> {
        let vs: Vec<Value> = args.iter().map(|&n| Value::Number(n)).collect();
        match self.call(name, &vs)? {
            Value::Number(n) => Some(n),
            Value::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
            _ => None,
        }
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
        if let Ok(f) = unsafe { lib.get::<unsafe extern "C" fn() -> u8>(sym.as_bytes()) } {
            let tag = unsafe { f() };
            let k = match tag {
                2 => Kind::Bool,
                3 => Kind::Str,
                4 => Kind::Handle,
                5 => Kind::NumArray,
                6 => Kind::Unit,
                _ => Kind::Num,
            };
            out.insert(c.mangled.clone(), k);
        }
    }
    out
}

fn resolve_fixpoint(
    candidates: &[Candidate],
    crate_kinds: &HashMap<String, Kind>,
    layouts: &RefCell<LayoutRegistry>,
) -> HashMap<String, Kind> {
    let mut fn_ret: HashMap<String, Kind> = crate_kinds.clone();
    for c in candidates {
        fn_ret.insert(c.name.clone(), Kind::Num);
    }
    let cap = candidates.len() + 2;
    for _ in 0..cap {
        let mut changed = false;
        for c in candidates {
            match resolve::resolve(&c.params, &c.body, &fn_ret, layouts) {
                Some(r) => {
                    if fn_ret.get(&c.name) != Some(&r.ret_kind) {
                        fn_ret.insert(c.name.clone(), r.ret_kind);
                        changed = true;
                    }
                }
                None => {
                    if fn_ret.remove(&c.name).is_some() {
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    fn_ret
}

unsafe fn call_by_arity(ptr: *const u8, args: &[f64]) -> f64 {
    unsafe {
        match args.len() {
            0 => std::mem::transmute::<*const u8, extern "C" fn() -> f64>(ptr)(),
            1 => std::mem::transmute::<*const u8, extern "C" fn(f64) -> f64>(ptr)(args[0]),
            2 => std::mem::transmute::<*const u8, extern "C" fn(f64, f64) -> f64>(ptr)(args[0], args[1]),
            3 => std::mem::transmute::<*const u8, extern "C" fn(f64, f64, f64) -> f64>(ptr)(
                args[0], args[1], args[2],
            ),
            _ => std::mem::transmute::<*const u8, extern "C" fn(f64, f64, f64, f64) -> f64>(ptr)(
                args[0], args[1], args[2], args[3],
            ),
        }
    }
}

unsafe fn call_by_arity_i64(ptr: *const u8, args: &[f64]) -> i64 {
    unsafe {
        match args.len() {
            0 => std::mem::transmute::<*const u8, extern "C" fn() -> i64>(ptr)(),
            1 => std::mem::transmute::<*const u8, extern "C" fn(f64) -> i64>(ptr)(args[0]),
            2 => std::mem::transmute::<*const u8, extern "C" fn(f64, f64) -> i64>(ptr)(args[0], args[1]),
            3 => std::mem::transmute::<*const u8, extern "C" fn(f64, f64, f64) -> i64>(ptr)(
                args[0], args[1], args[2],
            ),
            _ => std::mem::transmute::<*const u8, extern "C" fn(f64, f64, f64, f64) -> i64>(ptr)(
                args[0], args[1], args[2], args[3],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::Interpreter;
    use std::rc::Rc;

    const FIB: &str = "fn fib(n) {\n    if (n < 2) { return n }\n    return fib(n - 1) + fib(n - 2)\n}";
    const IS_PRIME: &str = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}";

    #[test]
    fn fib_compiles_and_is_correct() {
        let jit = Decomposer::build(FIB).unwrap();
        assert_eq!(jit.call_num("fib", &[10.0]), Some(55.0));
        assert_eq!(jit.call_num("fib", &[20.0]), Some(6765.0));
        assert_eq!(jit.call_num("fib", &[30.0]), Some(832040.0));
    }

    #[test]
    fn is_prime_while_and_mod_are_correct() {
        let jit = Decomposer::build(IS_PRIME).unwrap();
        assert_eq!(jit.call_num("is_prime", &[7.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[9.0]), Some(0.0));
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[1.0]), Some(0.0));
    }

    #[test]
    fn round_is_half_away_from_zero_not_half_even() {
        let jit = Decomposer::build("fn r(x) {\n    return round(x)\n}").unwrap();
        assert_eq!(jit.call_num("r", &[2.5]), Some(3.0));
        assert_eq!(jit.call_num("r", &[3.5]), Some(4.0));
        assert_eq!(jit.call_num("r", &[-2.5]), Some(-3.0));
    }

    #[test]
    fn scalar_builtins_match_std() {
        let jit = Decomposer::build(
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
        let jit = Decomposer::build(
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
        let jit = Decomposer::build("fn s(x) {\n    return \"hi\"\n}").unwrap();
        assert_eq!(jit.call_num("s", &[1.0]), None);
        let jit2 = Decomposer::build("fn viahelper(x) {\n    return other(x)\n}").unwrap();
        assert_eq!(jit2.call_num("viahelper", &[1.0]), None);
    }

    #[test]
    fn dashu_source_compiles_nothing() {
        let jit = Decomposer::build("use dashu\nfn h(x) {\n    return x * x\n}").unwrap();
        assert_eq!(jit.call_num("h", &[3.0]), None);
    }

    #[test]
    fn stale_fingerprint_declines() {
        let jit = Decomposer::build("fn k(x) {\n    return x + 1\n}").unwrap();
        assert_eq!(jit.call_num("k", &[4.0]), Some(5.0));
        let newer = acord_core::interp::definition_fingerprints(
            &parse_program("fn k(x) {\n    return x + 2\n}").unwrap(),
        );
        jit.set_current(newer);
        assert_eq!(jit.call_num("k", &[4.0]), None);
    }

    #[test]
    fn interpreter_routes_through_the_jit() {
        let src = "fn sq(x) {\n    return x * x\n}\nfn cube(x) {\n    return x * x * x\n}";
        let jit = Rc::new(Decomposer::build(src).unwrap());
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
        let jit = Decomposer::build(src).unwrap();
        assert_eq!(jit.call_num("dbl", &[5.0]), Some(10.0));
        assert_eq!(jit.call_num("quad", &[5.0]), Some(20.0));
    }

    #[test]
    fn mutual_recursion_compiles() {
        let src = "fn is_even(n) {\n    if (n == 0) { return 1 }\n    return is_odd(n - 1)\n}\nfn is_odd(n) {\n    if (n == 0) { return 0 }\n    return is_even(n - 1)\n}";
        let jit = Decomposer::build(src).unwrap();
        assert_eq!(jit.call_num("is_even", &[10.0]), Some(1.0));
        assert_eq!(jit.call_num("is_even", &[7.0]), Some(0.0));
        assert_eq!(jit.call_num("is_odd", &[3.0]), Some(1.0));
    }

    #[test]
    fn caller_of_stubbed_callee_declines() {
        let src = "fn bad(x) {\n    return sum(x)\n}\nfn caller(x) {\n    return bad(x) + 1\n}";
        let jit = Decomposer::build(src).unwrap();
        assert_eq!(jit.call_num("bad", &[3.0]), None);
        assert_eq!(jit.call_num("caller", &[3.0]), None);
    }

    #[test]
    fn count_primes_is_fully_native_via_cross_fn() {
        let src = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}\nfn count_primes(limit) {\n    let count = 0\n    let i = 0\n    while (i < limit) {\n        count = count + is_prime(i)\n        i = i + 1\n    }\n    return count\n}";
        let jit = Decomposer::build(src).unwrap();
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("count_primes", &[50000.0]), Some(5133.0));
    }

    #[test]
    fn user_fn_shadows_builtin_name() {
        let jit = Decomposer::build("fn sin(x) {\n    return x + 1\n}").unwrap();
        assert_eq!(jit.call_num("sin", &[3.0]), Some(4.0));
    }

    fn jit_matches_interp(src: &str, call: &str) {
        let jit = Rc::new(Decomposer::build(src).unwrap());
        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        let interp = a.eval(call).unwrap().display();
        let mut b = Interpreter::new();
        b.exec(src).unwrap();
        b.set_compiled_dispatch(jit);
        let jitted = b.eval(call).unwrap().display();
        assert_eq!(interp, jitted, "src={src:?} call={call:?} interp={interp} jit={jitted}");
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
        let jit = Rc::new(Decomposer::build(src).unwrap());
        let mut plain = Interpreter::new();
        let mut jitted = Interpreter::new();
        jitted.set_compiled_dispatch(jit);
        assert_eq!(plain.exec(src).unwrap().unwrap().display(), "10015");
        assert_eq!(jitted.exec(src).unwrap().unwrap().display(), "10015");
    }

    #[test]
    fn redefinition_invalidates_through_callers() {
        let src = "fn f(n) { return n * 2 }\nfn g(n) { return f(n) + 1 }\nlet a = g(5)\nfn f(n) { return n * 3 }\nlet b = g(5)\na * 1000 + b\n";
        let jit = Rc::new(Decomposer::build(src).unwrap());
        let mut plain = Interpreter::new();
        let mut jitted = Interpreter::new();
        jitted.set_compiled_dispatch(jit);
        let want = plain.exec(src).unwrap().unwrap().display();
        assert_eq!(want, "11016");
        assert_eq!(jitted.exec(src).unwrap().unwrap().display(), want);
    }

    #[test]
    fn a_redefined_memoized_function_does_not_serve_stale_results() {
        let src = "fn h(n) {\n if (n < 2) { return n }\n return h(n - 1) + h(n - 2)\n}\nlet a = h(10)\nfn h(n) {\n if (n < 2) { return n * 10 }\n return h(n - 1) + h(n - 2)\n}\nlet b = h(10)\na * 1000 + b\n";
        let jit = Rc::new(Decomposer::build(src).unwrap());
        let mut plain = Interpreter::new();
        let mut jitted = Interpreter::new();
        jitted.set_compiled_dispatch(jit);
        let want = plain.exec(src).unwrap().unwrap().display();
        assert_eq!(jitted.exec(src).unwrap().unwrap().display(), want);
    }

    #[test]
    fn tree_recursion_memoizes_and_matches_the_interpreter() {
        let fib = "fn fib(n) {\n    if (n < 2) { return n }\n    return fib(n - 1) + fib(n - 2)\n}";
        for call in ["fib(0)", "fib(1)", "fib(10)", "fib(25)", "fib(30)"] {
            jit_matches_interp(fib, call);
        }
        let trib = "fn t(n) {\n    if (n < 3) { return 1 }\n    return t(n - 1) + t(n - 2) + t(n - 3)\n}";
        jit_matches_interp(trib, "t(20)");
    }

    #[test]
    fn memo_keys_on_bits_so_signed_zero_stays_distinct() {
        let src = "fn f(n) {\n    if (n > 0) { return 1 }\n    return f(n + 1) + copysign(1, n)\n}";
        jit_matches_interp(src, "f(0)");
        jit_matches_interp(src, "f(-0.0)");
    }

    #[test]
    fn linear_recursion_is_not_memoized() {
        let fact = "fn fact(n) {\n    if (n < 2) { return 1 }\n    return n * fact(n - 1)\n}";
        assert_eq!(super::super::lower::self_call_count_for_test(fact, "fact"), 1);
        for call in ["fact(1)", "fact(10)", "fact(20)"] {
            jit_matches_interp(fact, call);
        }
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
        let build = std::process::Command::new("cargo")
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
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
        let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };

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
        let build = std::process::Command::new("cargo")
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Rc::new(Decomposer::build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap());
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
        let build = std::process::Command::new("cargo")
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Decomposer::build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap();
        match jit.call("v", &[Value::Number(2.0)]) {
            Some(Value::Extern(h)) => {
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
        let build = std::process::Command::new("cargo")
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Decomposer::build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap();
        let handle = match jit.call("mk", &[Value::Number(2.0)]) {
            Some(v @ Value::Extern(_)) => v,
            other => panic!("mk should return a foreign handle, got {other:?}"),
        };
        match jit.call("lensq", &[handle]) {
            Some(Value::Number(n)) => {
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
        let build = std::process::Command::new("rustc")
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Decomposer::build_with_crate(src, &symbols, Some(lib.clone())).unwrap();
        match jit.call("drain", &[]) {
            Some(Value::Array(a)) => {
                assert_eq!(a.len(), 3, "drain should return 3 elements, got {a:?}");
                assert!(matches!(a[0], Value::Number(n) if n == 1.0), "{a:?}");
                assert!(matches!(a[1], Value::Number(n) if n == 2.0), "{a:?}");
                assert!(matches!(a[2], Value::Number(n) if n == 3.0), "{a:?}");
            }
            other => panic!("bulk array should drain through the JIT to [1,2,3], got {other:?}"),
        }
        let arr = Value::Array(vec![Value::Number(10.0), Value::Number(20.0), Value::Number(30.0)]);
        match jit.call("sum", &[arr]) {
            Some(Value::Number(n)) => assert!((n - 60.0).abs() < 1e-9, "sum = {n}"),
            other => panic!("array arg should cross to the shim and sum to 60, got {other:?}"),
        }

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
        let build = std::process::Command::new("rustc")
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Decomposer::build_with_crate(src, &symbols, Some(lib.clone())).unwrap();
        match jit.call("redraw", &[Value::Number(0.0)]) {
            Some(Value::Void) => {}
            other => panic!("a unit-returning side-effecting verb must yield Value::Void, got {other:?}"),
        }
        match jit.call("ticks", &[Value::Number(0.0)]) {
            Some(Value::Number(n)) => assert_eq!(n, 3.0, "redraw ran its three verbs exactly once"),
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
        let build = std::process::Command::new("rustc")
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Decomposer::build_with_crate(src, &symbols, Some(lib.clone())).unwrap();
        match jit.call("greet", &[]) {
            Some(Value::Str(s)) => assert_eq!(s, "hi", "String return should cross to Value::Str"),
            other => panic!("String return should cross the shim to Value::Str(\"hi\"), got {other:?}"),
        }
        match jit.call("shout", &[Value::Str("abc".to_string())]) {
            Some(Value::Str(s)) => assert_eq!(s, "ABC", "String arg should cross in and upcase"),
            other => panic!("String arg should cross to the shim and upcase to ABC, got {other:?}"),
        }

        drop(jit);
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bool_returning_fn_dispatches_as_bool() {
        let jit = Decomposer::build("fn positive(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(jit.call_num("positive", &[5.0]), Some(1.0));
        assert_eq!(jit.call_num("positive", &[-3.0]), Some(0.0));
        assert!(matches!(jit.call("positive", &[Value::Number(5.0)]), Some(Value::Bool(true))));
        assert!(matches!(jit.call("positive", &[Value::Number(-3.0)]), Some(Value::Bool(false))));
        jit_matches_interp("fn positive(x) {\n    return x > 0\n}", "positive(5)");
    }

    #[test]
    fn mixed_return_kind_declines() {
        let jit = Decomposer::build("fn m(x) {\n    if (x > 100) { return 1 }\n    return x > 0\n}").unwrap();
        assert_eq!(jit.call_num("m", &[5.0]), None);
        assert!(jit.call("m", &[Value::Number(5.0)]).is_none());
    }

    #[test]
    fn division_by_zero_declines_so_interpreter_errors() {
        let src = "fn recip(x) {\n    return 1 / x\n}";
        let jit = Rc::new(Decomposer::build(src).unwrap());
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
        let jit = Decomposer::build("fn label(n) {\n    return \"row \" + n\n}").unwrap();
        assert!(
            matches!(jit.call("label", &[Value::Number(5.0)]), Some(Value::Str(ref s)) if s == "row 5")
        );
    }

    #[test]
    fn string_param_dispatches_via_monomorphization() {
        let jit = Decomposer::build("fn f(n) {\n    return \"x\" + n\n}").unwrap();
        assert!(
            matches!(jit.call("f", &[Value::Str("hi".to_string())]), Some(Value::Str(ref s)) if s == "xhi")
        );
        assert!(
            matches!(jit.call("f", &[Value::Number(5.0)]), Some(Value::Str(ref s)) if s == "x5")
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
    fn numeric_variant_unaffected_and_invalid_string_op_declines() {
        let jit = Decomposer::build("fn f(n) {\n    return n * 2\n}").unwrap();
        assert_eq!(jit.call_num("f", &[4.0]), Some(8.0));
        assert!(jit.call("f", &[Value::Str("x".to_string())]).is_none());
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
        let jit = Decomposer::build("fn make() {\n    return [1, 2, 3]\n}").unwrap();
        match jit.call("make", &[]) {
            Some(Value::Array(a)) => {
                assert_eq!(a.len(), 3);
                assert!(matches!(a[1], Value::Number(n) if n == 2.0));
            }
            other => panic!("expected array, got {other:?}"),
        }
        jit_matches_interp("fn make() {\n    return [1, 2, 3]\n}", "make()");
    }

    #[test]
    fn array_out_of_bounds_declines_so_interpreter_errors() {
        let src = "fn oob() {\n    let a = [1]\n    return a[5]\n}";
        let jit = Decomposer::build(src).unwrap();
        assert!(jit.call("oob", &[]).is_none());
        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        assert!(a.eval("oob()").is_err());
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
        let jit = Decomposer::build("fn total(a) {\n    return sum(a)\n}").unwrap();
        let arr = Value::Array(vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)]);
        assert!(matches!(jit.call("total", &[arr]), Some(Value::Number(n)) if n == 6.0));
        assert!(jit.call("total", &[Value::Number(5.0)]).is_none());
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
    fn heterogeneous_array_declines_matches_interpreter() {
        jit_matches_interp("fn mixed() {\n    return [1, \"a\"]\n}", "mixed()");
        let jit = Decomposer::build("fn mixed() {\n    return [1, \"a\"]\n}").unwrap();
        assert!(jit.call("mixed", &[]).is_none());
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
    fn avg_of_empty_array_declines_so_interpreter_errors() {
        let src = "fn f() {\n    return avg([])\n}";
        let jit = Decomposer::build(src).unwrap();
        assert!(jit.call("f", &[]).is_none());
        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        assert!(a.eval("f()").is_err());
    }

    #[test]
    fn monomorphization_num_and_str_variants_coexist() {
        let src = "fn dup(x) {\n    return x + x\n}";
        let jit = Rc::new(Decomposer::build(src).unwrap());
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
        let jit = Decomposer::build("fn mk(x) {\n    return {x: x, y: x * 2}\n}").unwrap();
        match jit.call("mk", &[Value::Number(3.0)]) {
            Some(Value::Struct(m)) => {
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
        let jit = Rc::new(Decomposer::build(src).unwrap());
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
    fn struct_field_write_declines_to_interpreter() {
        let src = "fn f(x) {\n    let p = {a: x}\n    p.a = x + 1\n    return p.a\n}";
        let jit = Rc::new(Decomposer::build(src).unwrap());
        assert!(jit.call("f", &[Value::Number(5.0)]).is_none());
        let mut a = Interpreter::new();
        a.exec(src).unwrap();
        let interp = a.eval("f(5)").unwrap().display();
        let mut b = Interpreter::new();
        b.exec(src).unwrap();
        b.set_compiled_dispatch(jit);
        assert_eq!(interp, b.eval("f(5)").unwrap().display());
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

        let dir = std::env::temp_dir().join(format!("acord-probe-argkinds-{}", std::process::id()));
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
        let build = std::process::Command::new("cargo")
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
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
        let build = std::process::Command::new("cargo")
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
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
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((cc.mangled.clone(), ptr));
        }

        let jit = Decomposer::build_with_crate(src, &symbols, Some(std::sync::Arc::new(lib))).unwrap();
        match jit.call("f", &[Value::Number(2.0)]) {
            Some(Value::Number(n)) => {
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
        let build = std::process::Command::new("rustc")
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
    #[ignore = "rustc-compiles two cdylibs and pins why each shim build needs its own path; run with --ignored"]
    fn a_replaced_artifact_path_serves_the_image_it_first_loaded() {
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

        // the two-phase build once wrote both shims here, and the second load answered from the
        // first image: dyld keys by path and dlclose leaves it resident.
        std::fs::copy(&real, &shared).unwrap();
        let reused = LoadedShim::load(&shared, &["acord__wrapper_sym".to_string()]);
        if cfg!(target_os = "macos") {
            assert!(
                reused.is_err(),
                "reusing the artifact path must be assumed to serve the stale image"
            );
        }

        let staged = dir.join(format!("acord_shim_{:016x}.dylib", 0xabcdu64));
        std::fs::copy(&real, &staged).unwrap();
        let fresh = LoadedShim::load(&staged, &["acord__wrapper_sym".to_string()]);
        assert!(fresh.is_ok(), "a path of its own must load: {:?}", fresh.err());

        drop(first);
        drop(fresh);
        std::fs::remove_dir_all(&dir).ok();
    }
}
