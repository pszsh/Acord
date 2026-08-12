
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, UserFuncName};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};
use std::time::Instant;

fn make_module() -> JITModule {
    let mut flags = settings::builder();
    flags.set("use_colocated_libcalls", "false").unwrap();
    flags.set("is_pic", "false").unwrap();
    flags.set("opt_level", "speed").unwrap();
    let isa = cranelift_native::builder()
        .unwrap()
        .finish(settings::Flags::new(flags))
        .unwrap();
    let builder = JITBuilder::with_isa(isa, default_libcall_names());
    JITModule::new(builder)
}

fn main() {
    let runs = 3;

    let t = Instant::now();
    let mut module = make_module();
    let mut fbctx = FunctionBuilderContext::new();
    let engine_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    let mut sig = module.make_signature();
    sig.params.push(AbiParam::new(types::I64));
    sig.returns.push(AbiParam::new(types::I64));
    let fib_id = module.declare_function("fib", Linkage::Export, &sig).unwrap();

    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    ctx.func.name = UserFuncName::user(0, fib_id.as_u32());
    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let n = fb.block_params(entry)[0];

        let two = fb.ins().iconst(types::I64, 2);
        let cond = fb.ins().icmp(IntCC::SignedLessThan, n, two);
        let base = fb.create_block();
        let rec = fb.create_block();
        fb.ins().brif(cond, base, &[], rec, &[]);

        fb.switch_to_block(base);
        fb.seal_block(base);
        fb.ins().return_(&[n]);

        fb.switch_to_block(rec);
        fb.seal_block(rec);
        let fib_ref = module.declare_func_in_func(fib_id, fb.func);
        let one = fb.ins().iconst(types::I64, 1);
        let n1 = fb.ins().isub(n, one);
        let c1 = fb.ins().call(fib_ref, &[n1]);
        let r1 = fb.inst_results(c1)[0];
        let n2 = fb.ins().isub(n, two);
        let c2 = fb.ins().call(fib_ref, &[n2]);
        let r2 = fb.inst_results(c2)[0];
        let sum = fb.ins().iadd(r1, r2);
        fb.ins().return_(&[sum]);
        fb.finalize(module.target_config());
    }
    module.define_function(fib_id, &mut ctx).unwrap();
    module.clear_context(&mut ctx);
    module.finalize_definitions().unwrap();
    let fib_compile_ms = t.elapsed().as_secs_f64() * 1000.0;

    let fib: extern "C" fn(i64) -> i64 =
        unsafe { std::mem::transmute(module.get_finalized_function(fib_id)) };
    let mut best = f64::INFINITY;
    let mut result = 0;
    for _ in 0..runs {
        let t = Instant::now();
        result = fib(30);
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }

    let t = Instant::now();
    let mut sig2 = module.make_signature();
    sig2.params.push(AbiParam::new(types::I64));
    sig2.returns.push(AbiParam::new(types::I64));
    let sq_id = module.declare_function("sq", Linkage::Export, &sig2).unwrap();
    let mut ctx2 = module.make_context();
    ctx2.func.signature = sig2;
    ctx2.func.name = UserFuncName::user(0, sq_id.as_u32());
    {
        let mut fb = FunctionBuilder::new(&mut ctx2.func, &mut fbctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let x = fb.block_params(entry)[0];
        let r = fb.ins().imul(x, x);
        fb.ins().return_(&[r]);
        fb.finalize(module.target_config());
    }
    module.define_function(sq_id, &mut ctx2).unwrap();
    module.clear_context(&mut ctx2);
    module.finalize_definitions().unwrap();
    let sq_compile_ms = t.elapsed().as_secs_f64() * 1000.0;
    let sq: extern "C" fn(i64) -> i64 =
        unsafe { std::mem::transmute(module.get_finalized_function(sq_id)) };

    println!("cranelift-jit spike (opt_level=speed)\n");
    println!("engine setup (one-time)   {engine_ms:>10.4} ms");
    println!("compile fib (recursive)   {fib_compile_ms:>10.4} ms   [build IR + codegen + finalize]");
    println!("compile sq  (warm, triv)  {sq_compile_ms:>10.4} ms");
    println!();
    println!("fib(30) exec              {best:>10.4} ms   -> {result}");
    println!("sq(9)                     -> {}", sq(9));
    println!("\nreference: interp 1422ms | cdylib-JIT 41ms | Python 61ms | native rust 1.4ms");
}
