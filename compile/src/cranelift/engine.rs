use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use acord_core::interp::{
    definition_fingerprints, is_pure_numeric_body, parse_program, CompiledDispatch, Expr, Stmt,
    Value,
};
use cranelift_codegen::ir::AbiParam;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};

use super::lower::{declare_libm, declare_str_runtime, lower_function, signature_for, FnPlan, LowerCtx};
use super::resolve::{self, Kind};

const MAX_ARITY: usize = 4;

struct Candidate {
    name: String,
    params: Vec<String>,
    body: Vec<Stmt>,
    callees: HashSet<String>,
}

pub struct CraneliftJit {
    _module: JITModule,
    _lib: Option<std::rc::Rc<libloading::Library>>,
    _lits: Vec<Box<str>>,
    slots: HashMap<String, (*const u8, usize, Kind)>,
    compiled: HashMap<String, u64>,
    current: RefCell<HashMap<String, u64>>,
}

impl CraneliftJit {
    pub fn build(source: &str) -> Result<Self, String> {
        Self::build_with_crate(source, &[], None)
    }

    pub fn build_with_shim(source: &str, shim: &LoadedShim) -> Result<Self, String> {
        Self::build_with_crate(source, &shim.symbols, Some(shim.lib.clone()))
    }

    pub fn build_with_crate(
        source: &str,
        crate_symbols: &[(String, *const u8)],
        lib: Option<std::rc::Rc<libloading::Library>>,
    ) -> Result<Self, String> {
        let stmts = parse_program(source).map_err(|e| e.to_string())?;
        let fps = definition_fingerprints(&stmts);
        let mut slots: HashMap<String, (*const u8, usize, Kind)> = HashMap::new();
        let mut compiled: HashMap<String, u64> = HashMap::new();
        let mut lits: Vec<Box<str>> = Vec::new();
        let mut module = make_module(crate_symbols)?;

        if !crate::source_enables_dashu(&stmts) {
            let all_fns: HashSet<String> = stmts
                .iter()
                .filter_map(|s| match s {
                    Stmt::FnDef { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            let is_user_fn = |n: &str| all_fns.contains(n);

            let mut candidates: Vec<Candidate> = Vec::new();
            for s in &stmts {
                if let Stmt::FnDef { name, params, return_type, body } = s {
                    if return_type.is_some() || params.len() > MAX_ARITY {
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

            let fn_ret = resolve_fixpoint(&candidates);

            let libm = declare_libm(&mut module)?;
            let str_rt = declare_str_runtime(&mut module)?;

            let crate_calls = super::crate_shim::collect_crate_calls(&stmts);
            let pt = module.target_config().pointer_type();
            let mut crate_ids: HashMap<String, FuncId> = HashMap::new();
            for c in &crate_calls {
                let mut sig = module.make_signature();
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                sig.params.push(AbiParam::new(pt));
                if let Ok(id) = module.declare_function(&c.mangled, Linkage::Import, &sig) {
                    crate_ids.insert(c.mangled.clone(), id);
                }
            }

            let mut fn_ids: HashMap<String, FuncId> = HashMap::new();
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
                libm: &libm,
                str_rt: &str_rt,
                fn_ids: &fn_ids,
                crate_ids: &crate_ids,
                fn_ret: &fn_ret,
            };
            let mut succeeded: HashSet<String> = HashSet::new();
            for c in &candidates {
                let Some(&rk) = fn_ret.get(&c.name) else { continue };
                let Some(resolved) = resolve::resolve(&c.params, &c.body, &fn_ret) else { continue };
                if resolved.ret_kind != rk {
                    continue;
                }
                let plan = FnPlan {
                    var_kinds: &resolved.var_kinds,
                    ret_kind: rk,
                    params: &c.params,
                    body: &c.body,
                };
                if lower_function(&mut module, &ctx, &plan, fn_ids[&c.name], &mut lits).is_ok() {
                    succeeded.insert(c.name.clone());
                }
            }
            module.finalize_definitions().map_err(|e| e.to_string())?;

            let clean = clean_set(&candidates, succeeded);
            for c in &candidates {
                let Some(&rk) = fn_ret.get(&c.name) else { continue };
                if clean.contains(&c.name) {
                    let ptr = module.get_finalized_function(fn_ids[&c.name]);
                    slots.insert(c.name.clone(), (ptr, c.params.len(), rk));
                    if let Some(&fp) = fps.get(&c.name) {
                        compiled.insert(c.name.clone(), fp);
                    }
                }
            }
        }

        Ok(CraneliftJit {
            _module: module,
            _lib: lib,
            _lits: lits,
            slots,
            compiled,
            current: RefCell::new(fps),
        })
    }

    pub fn set_current(&self, current: HashMap<String, u64>) {
        *self.current.borrow_mut() = current;
    }
}

pub struct LoadedShim {
    lib: std::rc::Rc<libloading::Library>,
    symbols: Vec<(String, *const u8)>,
}

impl LoadedShim {
    pub fn load(path: &std::path::Path, mangled: &[String]) -> Result<Self, String> {
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
        let mut symbols = Vec::new();
        for m in mangled {
            let sym: libloading::Symbol<unsafe extern "C" fn()> =
                unsafe { lib.get(m.as_bytes()) }.map_err(|e| e.to_string())?;
            let ptr: *const u8 = unsafe { std::mem::transmute(*sym) };
            symbols.push((m.clone(), ptr));
        }
        Ok(LoadedShim { lib: std::rc::Rc::new(lib), symbols })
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
    for sym in super::strrt::symbols() {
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

impl CompiledDispatch for CraneliftJit {
    fn call(&self, name: &str, args: &[Value]) -> Option<Value> {
        let &(ptr, arity, ret) = self.slots.get(name)?;
        let baked = self.compiled.get(name)?;
        if self.current.borrow().get(name) != Some(baked) {
            return None;
        }
        if args.len() != arity || arity > MAX_ARITY {
            return None;
        }
        let mut nums = [0.0f64; MAX_ARITY];
        for (slot, v) in nums.iter_mut().zip(args) {
            match v {
                Value::Number(n) => *slot = *n,
                _ => return None,
            }
        }
        let a = &nums[..arity];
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
                super::strrt::reset();
                let id = unsafe { call_by_arity_i64(ptr, a) };
                super::strrt::get(id).map(Value::Str)
            }
        }
    }
}

impl CraneliftJit {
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

fn resolve_fixpoint(candidates: &[Candidate]) -> HashMap<String, Kind> {
    let mut fn_ret: HashMap<String, Kind> =
        candidates.iter().map(|c| (c.name.clone(), Kind::Num)).collect();
    let cap = candidates.len() + 2;
    for _ in 0..cap {
        let mut changed = false;
        for c in candidates {
            match resolve::resolve(&c.params, &c.body, &fn_ret) {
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
        let jit = CraneliftJit::build(FIB).unwrap();
        assert_eq!(jit.call_num("fib", &[10.0]), Some(55.0));
        assert_eq!(jit.call_num("fib", &[20.0]), Some(6765.0));
        assert_eq!(jit.call_num("fib", &[30.0]), Some(832040.0));
    }

    #[test]
    fn is_prime_while_and_mod_are_correct() {
        let jit = CraneliftJit::build(IS_PRIME).unwrap();
        assert_eq!(jit.call_num("is_prime", &[7.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[9.0]), Some(0.0));
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("is_prime", &[1.0]), Some(0.0));
    }

    #[test]
    fn round_is_half_away_from_zero_not_half_even() {
        let jit = CraneliftJit::build("fn r(x) {\n    return round(x)\n}").unwrap();
        assert_eq!(jit.call_num("r", &[2.5]), Some(3.0));
        assert_eq!(jit.call_num("r", &[3.5]), Some(4.0));
        assert_eq!(jit.call_num("r", &[-2.5]), Some(-3.0));
    }

    #[test]
    fn scalar_builtins_match_std() {
        let jit = CraneliftJit::build(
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
        let jit = CraneliftJit::build(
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
        let jit = CraneliftJit::build("fn s(x) {\n    return \"hi\"\n}").unwrap();
        assert_eq!(jit.call_num("s", &[1.0]), None);
        let jit2 = CraneliftJit::build("fn viahelper(x) {\n    return other(x)\n}").unwrap();
        assert_eq!(jit2.call_num("viahelper", &[1.0]), None);
    }

    #[test]
    fn dashu_source_compiles_nothing() {
        let jit = CraneliftJit::build("use dashu\nfn h(x) {\n    return x * x\n}").unwrap();
        assert_eq!(jit.call_num("h", &[3.0]), None);
    }

    #[test]
    fn stale_fingerprint_declines() {
        let jit = CraneliftJit::build("fn k(x) {\n    return x + 1\n}").unwrap();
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
        let jit = Rc::new(CraneliftJit::build(src).unwrap());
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
        let jit = CraneliftJit::build(src).unwrap();
        assert_eq!(jit.call_num("dbl", &[5.0]), Some(10.0));
        assert_eq!(jit.call_num("quad", &[5.0]), Some(20.0));
    }

    #[test]
    fn mutual_recursion_compiles() {
        let src = "fn is_even(n) {\n    if (n == 0) { return 1 }\n    return is_odd(n - 1)\n}\nfn is_odd(n) {\n    if (n == 0) { return 0 }\n    return is_even(n - 1)\n}";
        let jit = CraneliftJit::build(src).unwrap();
        assert_eq!(jit.call_num("is_even", &[10.0]), Some(1.0));
        assert_eq!(jit.call_num("is_even", &[7.0]), Some(0.0));
        assert_eq!(jit.call_num("is_odd", &[3.0]), Some(1.0));
    }

    #[test]
    fn caller_of_stubbed_callee_declines() {
        let src = "fn bad(x) {\n    let a = [x]\n    return a[0]\n}\nfn caller(x) {\n    return bad(x) + 1\n}";
        let jit = CraneliftJit::build(src).unwrap();
        assert_eq!(jit.call_num("bad", &[3.0]), None);
        assert_eq!(jit.call_num("caller", &[3.0]), None);
    }

    #[test]
    fn count_primes_is_fully_native_via_cross_fn() {
        let src = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}\nfn count_primes(limit) {\n    let count = 0\n    let i = 0\n    while (i < limit) {\n        count = count + is_prime(i)\n        i = i + 1\n    }\n    return count\n}";
        let jit = CraneliftJit::build(src).unwrap();
        assert_eq!(jit.call_num("is_prime", &[97.0]), Some(1.0));
        assert_eq!(jit.call_num("count_primes", &[50000.0]), Some(5133.0));
    }

    #[test]
    fn user_fn_shadows_builtin_name() {
        let jit = CraneliftJit::build("fn sin(x) {\n    return x + 1\n}").unwrap();
        assert_eq!(jit.call_num("sin", &[3.0]), Some(4.0));
    }

    fn jit_matches_interp(src: &str, call: &str) {
        let jit = Rc::new(CraneliftJit::build(src).unwrap());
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
            fb.finalize();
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
        let calls = crate::cranelift::crate_shim::collect_crate_calls(&stmts);
        let deps = crate::cranelift::crate_shim::crate_deps(&stmts);
        let shim_src = crate::cranelift::crate_shim::emit_shim(&calls);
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

        let jit = Rc::new(CraneliftJit::build_with_crate(src, &symbols, Some(Rc::new(lib))).unwrap());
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
    fn bool_returning_fn_dispatches_as_bool() {
        let jit = CraneliftJit::build("fn positive(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(jit.call_num("positive", &[5.0]), Some(1.0));
        assert_eq!(jit.call_num("positive", &[-3.0]), Some(0.0));
        assert!(matches!(jit.call("positive", &[Value::Number(5.0)]), Some(Value::Bool(true))));
        assert!(matches!(jit.call("positive", &[Value::Number(-3.0)]), Some(Value::Bool(false))));
        jit_matches_interp("fn positive(x) {\n    return x > 0\n}", "positive(5)");
    }

    #[test]
    fn mixed_return_kind_declines() {
        let jit = CraneliftJit::build("fn m(x) {\n    if (x > 100) { return 1 }\n    return x > 0\n}").unwrap();
        assert_eq!(jit.call_num("m", &[5.0]), None);
        assert!(jit.call("m", &[Value::Number(5.0)]).is_none());
    }

    #[test]
    fn division_by_zero_declines_so_interpreter_errors() {
        let src = "fn recip(x) {\n    return 1 / x\n}";
        let jit = Rc::new(CraneliftJit::build(src).unwrap());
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
            fb.ins().stack_store(tag1, argslot, OFF_TAG);
            fb.ins().stack_store(x, argslot, OFF_NUM);

            let out_addr = fb.ins().stack_addr(pt, outslot, 0);
            let arg_addr = fb.ins().stack_addr(pt, argslot, 0);
            let n = fb.ins().iconst(pt, 1);

            let probe_ref = module.declare_func_in_func(probe_id, fb.func);
            fb.ins().call(probe_ref, &[out_addr, arg_addr, n]);

            let num = fb.ins().stack_load(types::F64, outslot, OFF_NUM);
            let handle = fb.ins().stack_load(types::I64, outslot, OFF_HANDLE);
            let handle_f = fb.ins().fcvt_from_sint(types::F64, handle);
            let sum = fb.ins().fadd(num, handle_f);
            fb.ins().return_(&[sum]);
            fb.finalize();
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
        let jit = CraneliftJit::build("fn label(n) {\n    return \"row \" + n\n}").unwrap();
        assert!(
            matches!(jit.call("label", &[Value::Number(5.0)]), Some(Value::Str(ref s)) if s == "row 5")
        );
    }

    #[test]
    fn string_arg_declines_to_interpreter() {
        let jit = CraneliftJit::build("fn f(n) {\n    return \"x\" + n\n}").unwrap();
        assert!(jit.call("f", &[Value::Str("hi".to_string())]).is_none());
    }
}

