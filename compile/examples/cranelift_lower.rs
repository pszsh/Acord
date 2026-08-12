
use std::collections::HashMap;
use std::time::Instant;

use acord_core::interp::{parse_program, Expr, Op, Stmt};
use cranelift_codegen::ir::condcodes::FloatCC;
use cranelift_codegen::ir::immediates::Ieee64;
use cranelift_codegen::ir::{types, AbiParam, Block, FuncRef, InstBuilder, UserFuncName, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};

const F64: types::Type = types::F64;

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

struct Lower<'a> {
    fb: FunctionBuilder<'a>,
    vars: HashMap<String, Variable>,
    self_name: String,
    self_ref: FuncRef,
    exit: Block,
    retval: Variable,
    terminated: bool,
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

    fn run(&mut self, entry: Block, params: &[String], body: &[Stmt]) {
        let args: Vec<Value> = self.fb.block_params(entry).to_vec();
        for (i, p) in params.iter().enumerate() {
            let v = self.fb.declare_var(F64);
            self.fb.def_var(v, args[i]);
            self.vars.insert(p.clone(), v);
        }
        let zero = self.fb.ins().f64const(Ieee64::with_float(0.0));
        self.fb.def_var(self.retval, zero);

        self.lower_seq(body);
        if !self.terminated {
            self.fb.ins().jump(self.exit, &[]);
        }
        self.fb.switch_to_block(self.exit);
        self.fb.seal_block(self.exit);
        let rv = self.fb.use_var(self.retval);
        self.fb.ins().return_(&[rv]);
    }

    fn lower_seq(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            if self.terminated {
                break;
            }
            self.lower_stmt(s);
        }
    }

    fn lower_stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(name, _, e) | Stmt::Assign(name, e) => {
                let val = self.lower_expr(e);
                let v = self.var_for(name);
                self.fb.def_var(v, val);
            }
            Stmt::Return(e) => {
                let val = self.lower_expr(e);
                self.fb.def_var(self.retval, val);
                self.fb.ins().jump(self.exit, &[]);
                self.terminated = true;
            }
            Stmt::ExprStmt(e) => {
                let _ = self.lower_expr(e);
            }
            Stmt::IfElse(c, then, els) => self.lower_if(c, then, els),
            Stmt::While(c, body) => self.lower_while(c, body),
            other => panic!("unsupported statement in numeric lowering: {other:?}"),
        }
    }

    fn lower_if(&mut self, cond: &Expr, then: &[Stmt], els: &Option<Vec<Stmt>>) {
        let c = self.lower_cond(cond);
        let then_b = self.fb.create_block();
        let else_b = self.fb.create_block();
        let merge_b = self.fb.create_block();
        self.fb.ins().brif(c, then_b, &[], else_b, &[]);

        self.fb.switch_to_block(then_b);
        self.fb.seal_block(then_b);
        self.terminated = false;
        self.lower_seq(then);
        if !self.terminated {
            self.fb.ins().jump(merge_b, &[]);
        }
        let then_term = self.terminated;

        self.fb.switch_to_block(else_b);
        self.fb.seal_block(else_b);
        self.terminated = false;
        if let Some(e) = els {
            self.lower_seq(e);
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
    }

    fn lower_while(&mut self, cond: &Expr, body: &[Stmt]) {
        let header = self.fb.create_block();
        let body_b = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let c = self.lower_cond(cond);
        self.fb.ins().brif(c, body_b, &[], after, &[]);

        self.fb.switch_to_block(body_b);
        self.fb.seal_block(body_b);
        self.terminated = false;
        self.lower_seq(body);
        if !self.terminated {
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
    }

    fn lower_cond(&mut self, e: &Expr) -> Value {
        if let Expr::BinOp(op, a, b) = e {
            if let Some(cc) = float_cc(op) {
                let la = self.lower_expr(a);
                let lb = self.lower_expr(b);
                return self.fb.ins().fcmp(cc, la, lb);
            }
        }
        let v = self.lower_expr(e);
        let zero = self.fb.ins().f64const(Ieee64::with_float(0.0));
        self.fb.ins().fcmp(FloatCC::NotEqual, v, zero)
    }

    fn lower_expr(&mut self, e: &Expr) -> Value {
        match e {
            Expr::Num(n) => self.fb.ins().f64const(Ieee64::with_float(*n)),
            Expr::Ident(name) => {
                let v = *self.vars.get(name).unwrap_or_else(|| panic!("unknown var {name}"));
                self.fb.use_var(v)
            }
            Expr::UnaryOp(Op::Neg, a) => {
                let v = self.lower_expr(a);
                self.fb.ins().fneg(v)
            }
            Expr::BinOp(op, a, b) => {
                let la = self.lower_expr(a);
                let lb = self.lower_expr(b);
                match op {
                    Op::Add => self.fb.ins().fadd(la, lb),
                    Op::Sub => self.fb.ins().fsub(la, lb),
                    Op::Mul => self.fb.ins().fmul(la, lb),
                    Op::Div => self.fb.ins().fdiv(la, lb),
                    Op::Mod => {
                        let q = self.fb.ins().fdiv(la, lb);
                        let qt = self.fb.ins().trunc(q);
                        let prod = self.fb.ins().fmul(qt, lb);
                        self.fb.ins().fsub(la, prod)
                    }
                    _ if float_cc(op).is_some() => {
                        let c = self.fb.ins().fcmp(float_cc(op).unwrap(), la, lb);
                        let one = self.fb.ins().f64const(Ieee64::with_float(1.0));
                        let zero = self.fb.ins().f64const(Ieee64::with_float(0.0));
                        self.fb.ins().select(c, one, zero)
                    }
                    other => panic!("unsupported binop {other:?}"),
                }
            }
            Expr::Call(name, args) if *name == self.self_name => {
                let arg_vals: Vec<Value> = args.iter().map(|a| self.lower_expr(a)).collect();
                let call = self.fb.ins().call(self.self_ref, &arg_vals);
                self.fb.inst_results(call)[0]
            }
            other => panic!("unsupported expression: {other:?}"),
        }
    }
}

fn jit_from_cordial(module: &mut JITModule, fbctx: &mut FunctionBuilderContext, src: &str) -> (String, usize, *const u8, f64) {
    let stmts = parse_program(src).expect("parse");
    let (name, params, body) = stmts
        .iter()
        .find_map(|s| match s {
            Stmt::FnDef { name, params, body, .. } => Some((name.clone(), params.clone(), body.clone())),
            _ => None,
        })
        .expect("no fn def");
    let param_names: Vec<String> = params.iter().map(|(p, _)| p.clone()).collect();

    let t = Instant::now();
    let mut sig = module.make_signature();
    for _ in &param_names {
        sig.params.push(AbiParam::new(F64));
    }
    sig.returns.push(AbiParam::new(F64));
    let id = module.declare_function(&name, Linkage::Export, &sig).unwrap();

    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    ctx.func.name = UserFuncName::user(0, id.as_u32());
    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, fbctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let self_ref = module.declare_func_in_func(id, fb.func);
        let exit = fb.create_block();
        let retval = fb.declare_var(F64);
        let mut lower = Lower {
            fb,
            vars: HashMap::new(),
            self_name: name.clone(),
            self_ref,
            exit,
            retval,
            terminated: false,
        };
        lower.fb.switch_to_block(entry);
        lower.run(entry, &param_names, &body);
        lower.fb.finalize(module.target_config());
    }
    module.define_function(id, &mut ctx).unwrap();
    module.clear_context(&mut ctx);
    module.finalize_definitions().unwrap();
    let compile_ms = t.elapsed().as_secs_f64() * 1000.0;

    (name, param_names.len(), module.get_finalized_function(id), compile_ms)
}

fn make_module() -> JITModule {
    let mut flags = settings::builder();
    flags.set("use_colocated_libcalls", "false").unwrap();
    flags.set("is_pic", "false").unwrap();
    flags.set("opt_level", "speed").unwrap();
    let isa = cranelift_native::builder().unwrap().finish(settings::Flags::new(flags)).unwrap();
    JITModule::new(JITBuilder::with_isa(isa, default_libcall_names()))
}

const SQ: &str = "fn sq(x) {\n    return x * x\n}";
const FIB: &str = "fn fib(n) {\n    if (n < 2) { return n }\n    return fib(n - 1) + fib(n - 2)\n}";
const IS_PRIME: &str = "fn is_prime(n) {\n    if (n < 2) { return 0 }\n    let d = 2\n    while (d * d <= n) {\n        if (n % d == 0) { return 0 }\n        d = d + 1\n    }\n    return 1\n}";

fn main() {
    let runs = 3;
    let mut module = make_module();
    let mut fbctx = FunctionBuilderContext::new();

    println!("Cordial -> Cranelift lowering (real AST -> IR -> JIT), opt_level=speed\n");

    let (_, _, sq_code, sq_ms) = jit_from_cordial(&mut module, &mut fbctx, SQ);
    let sq: extern "C" fn(f64) -> f64 = unsafe { std::mem::transmute(sq_code) };
    println!("compile sq        {sq_ms:>9.4} ms      sq(9) = {}", sq(9.0));

    let (_, _, fib_code, fib_ms) = jit_from_cordial(&mut module, &mut fbctx, FIB);
    let fib: extern "C" fn(f64) -> f64 = unsafe { std::mem::transmute(fib_code) };
    let mut best = f64::INFINITY;
    let mut fibres = 0.0;
    for _ in 0..runs {
        let t = Instant::now();
        fibres = fib(30.0);
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    println!("compile fib       {fib_ms:>9.4} ms      fib(30) exec {best:>8.4} ms -> {fibres}");

    let (_, _, isp_code, isp_ms) = jit_from_cordial(&mut module, &mut fbctx, IS_PRIME);
    let is_prime: extern "C" fn(f64) -> f64 = unsafe { std::mem::transmute(isp_code) };
    let mut best_cp = f64::INFINITY;
    let mut cp = 0.0;
    for _ in 0..runs {
        let t = Instant::now();
        let mut count = 0.0;
        let mut i = 0.0;
        while i < 50000.0 {
            count += is_prime(i);
            i += 1.0;
        }
        cp = count;
        best_cp = best_cp.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    println!("compile is_prime  {isp_ms:>9.4} ms      count_primes (native loop) {best_cp:>8.4} ms -> {cp}");

    println!("\nreference:  fib30  interp 1422 | cdylib-JIT 41 | Python 61 | native 1.4   (this should ~match the 5.78ms spike)");
    println!("            primes native 0.74 ms");
}
