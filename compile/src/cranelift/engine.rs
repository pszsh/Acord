use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use acord_core::interp::{
    definition_fingerprints, is_pure_numeric_body, parse_program, CompiledDispatch, Expr, Stmt,
};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};

use super::lower::{cordial_signature, declare_libm, lower_function};

const MAX_ARITY: usize = 4;

struct Candidate {
    name: String,
    params: Vec<String>,
    body: Vec<Stmt>,
    callees: HashSet<String>,
}

pub struct CraneliftJit {
    _module: JITModule,
    slots: HashMap<String, (*const u8, usize)>,
    bool_names: HashSet<String>,
    compiled: HashMap<String, u64>,
    current: RefCell<HashMap<String, u64>>,
}

impl CraneliftJit {
    pub fn build(source: &str) -> Result<Self, String> {
        let stmts = parse_program(source).map_err(|e| e.to_string())?;
        let fps = definition_fingerprints(&stmts);
        let mut slots: HashMap<String, (*const u8, usize)> = HashMap::new();
        let mut bool_names: HashSet<String> = HashSet::new();
        let mut compiled: HashMap<String, u64> = HashMap::new();
        let mut module = make_module()?;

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

            let mut num_fns: HashSet<String> = candidates.iter().map(|c| c.name.clone()).collect();
            loop {
                let drop: Vec<String> = num_fns
                    .iter()
                    .filter(|name| {
                        candidates.iter().find(|c| &c.name == *name).is_some_and(|c| {
                            !super::analyze::numeric_returning(&c.params, &c.body, &num_fns)
                        })
                    })
                    .cloned()
                    .collect();
                if drop.is_empty() {
                    break;
                }
                for n in drop {
                    num_fns.remove(&n);
                }
            }

            let mut bool_fns: HashSet<String> = candidates.iter().map(|c| c.name.clone()).collect();
            loop {
                let drop: Vec<String> = bool_fns
                    .iter()
                    .filter(|name| {
                        candidates
                            .iter()
                            .find(|c| &c.name == *name)
                            .is_some_and(|c| !super::analyze::bool_returning(&c.body, &bool_fns))
                    })
                    .cloned()
                    .collect();
                if drop.is_empty() {
                    break;
                }
                for n in drop {
                    bool_fns.remove(&n);
                }
            }

            let libm = declare_libm(&mut module)?;

            let mut fn_ids: HashMap<String, FuncId> = HashMap::new();
            for c in &candidates {
                let sig = cordial_signature(&module, c.params.len());
                let id = module
                    .declare_function(&c.name, Linkage::Export, &sig)
                    .map_err(|e| e.to_string())?;
                fn_ids.insert(c.name.clone(), id);
            }

            let mut succeeded: HashSet<String> = HashSet::new();
            for c in &candidates {
                let id = fn_ids[&c.name];
                if lower_function(&mut module, &libm, &fn_ids, id, &c.params, &c.body).is_ok() {
                    succeeded.insert(c.name.clone());
                }
            }
            module.finalize_definitions().map_err(|e| e.to_string())?;

            let clean = clean_set(&candidates, succeeded);
            for c in &candidates {
                let is_num = num_fns.contains(&c.name);
                let is_bool = !is_num && bool_fns.contains(&c.name);
                if clean.contains(&c.name) && (is_num || is_bool) {
                    let ptr = module.get_finalized_function(fn_ids[&c.name]);
                    slots.insert(c.name.clone(), (ptr, c.params.len()));
                    if is_bool {
                        bool_names.insert(c.name.clone());
                    }
                    if let Some(&fp) = fps.get(&c.name) {
                        compiled.insert(c.name.clone(), fp);
                    }
                }
            }
        }

        Ok(CraneliftJit {
            _module: module,
            slots,
            bool_names,
            compiled,
            current: RefCell::new(fps),
        })
    }

    pub fn set_current(&self, current: HashMap<String, u64>) {
        *self.current.borrow_mut() = current;
    }
}

fn make_module() -> Result<JITModule, String> {
    let mut flags = settings::builder();
    flags.set("use_colocated_libcalls", "false").map_err(|e| e.to_string())?;
    flags.set("is_pic", "false").map_err(|e| e.to_string())?;
    flags.set("opt_level", "speed").map_err(|e| e.to_string())?;
    let isa = cranelift_native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;
    Ok(JITModule::new(JITBuilder::with_isa(isa, default_libcall_names())))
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
    fn call_num(&self, name: &str, args: &[f64]) -> Option<f64> {
        let &(ptr, arity) = self.slots.get(name)?;
        let baked = self.compiled.get(name)?;
        if self.current.borrow().get(name) != Some(baked) {
            return None;
        }
        if args.len() != arity || arity > MAX_ARITY {
            return None;
        }
        let r = unsafe { call_by_arity(ptr, args) };
        r.is_finite().then_some(r)
    }

    fn returns_bool(&self, name: &str) -> bool {
        self.bool_names.contains(name)
    }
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
    fn bool_returning_fn_dispatches_as_bool() {
        let jit = CraneliftJit::build("fn positive(x) {\n    return x > 0\n}").unwrap();
        assert_eq!(jit.call_num("positive", &[5.0]), Some(1.0));
        assert_eq!(jit.call_num("positive", &[-3.0]), Some(0.0));
        assert!(jit.returns_bool("positive"));
        jit_matches_interp("fn positive(x) {\n    return x > 0\n}", "positive(5)");
    }

    #[test]
    fn mixed_return_kind_declines() {
        let jit = CraneliftJit::build("fn m(x) {\n    if (x > 100) { return 1 }\n    return x > 0\n}").unwrap();
        assert_eq!(jit.call_num("m", &[5.0]), None);
        assert!(!jit.returns_bool("m"));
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
}

