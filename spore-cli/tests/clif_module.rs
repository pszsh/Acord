use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

use clif_module::{Adopted, Kept, adopt};
use clif_optimize::{CALLEE_LIMIT, Hold, Overlaps, Unit, inline_bottom_up};
use cranelift_codegen::Context;
use cranelift_codegen::ir::{AbiParam, ExternalName, Function, InstBuilder, InstructionData, UserExternalName, UserFuncName, types};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module, default_libcall_names};
use spore_cli::call::Call;

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("spore-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory is created");
    dir
}

fn compiled(name: &str, source: &str) -> Vec<Kept> {
    let dir = scratch(name);
    let file = dir.join("lib.rs");
    std::fs::write(&file, source).expect("the crate's source is written");
    let call = Call::kept(&dir, &[]).expect("spore is called in the scratch directory");
    let compiler = spore_cli::spore_compiler(&call).unwrap_or_else(|why| panic!("{why}\n{}", call.said()));
    let sysroot = compiler.sysroot.expect("spore's compiler carries the standard library its fork compiled");
    let out = Command::new(&compiler.rustc)
        .args(["--edition", "2024", "--crate-type", "lib", "--crate-name", name, "-Copt-level=3", "-Cpanic=abort", "-Ccodegen-units=1", "--emit", "obj"])
        .arg(format!("-Cllvm-args={}", clif_module::FLAG))
        .args(&compiler.rustflags)
        .arg("--sysroot")
        .arg(&sysroot)
        .arg("--out-dir")
        .arg(&dir)
        .arg(&file)
        .env(spore_cli::command::dylib_path_var(), &compiler.libraries)
        .output()
        .expect("rustc starts");
    is(out.status.success(), true, "the fork compiling the crate")
        .map_err(|why| format!("{why}\n{}", String::from_utf8_lossy(&out.stderr)))
        .expect("the fork compiles the crate and keeps its module");
    let mut kept: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("the scratch directory lists")
        .map(|entry| entry.expect("every entry lists").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == clif_module::EXTENSION))
        .collect();
    kept.sort();
    kept.iter().map(|path| Kept::read(path).expect("the kept module reads back")).collect()
}

fn isa(opt_level: &str) -> OwnedTargetIsa {
    let mut flags = settings::builder();
    flags.set("use_colocated_libcalls", "false").expect("the flag exists");
    flags.set("is_pic", "false").expect("the flag exists");
    flags.set("opt_level", opt_level).expect("the level exists");
    cranelift_native::builder().expect("the host has an ISA").finish(settings::Flags::new(flags)).expect("the host ISA builds")
}

fn jit() -> JITModule {
    let mut module = JITModule::new(JITBuilder::with_isa(isa("none"), default_libcall_names()));
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I64));
    for name in ["labs", "llabs"] {
        module.declare_function(name, Linkage::Import, &signature).expect("the JIT declares a function of its own");
    }
    for name in ["environ", "optarg"] {
        module.declare_data(name, Linkage::Import, false, false).expect("the JIT declares a static of its own");
    }
    module
}

fn units(adopted: Adopted) -> Vec<Unit> {
    adopted.bodies.into_iter().map(|(id, body)| Unit { id: id.as_u32(), func: body.func, limit: body.limit, overlaps: Overlaps::default(), no_alias: Vec::new(), shareable: false }).collect()
}

fn exported(adopted: &Adopted, name: &str) -> FuncId {
    adopted.exported.get(name).copied().unwrap_or_else(|| panic!("{name} is exported"))
}

fn ran(mut module: JITModule, units: Vec<Unit>, entry: FuncId, n: i64) -> i64 {
    for unit in units {
        module.define_function(FuncId::from_u32(unit.id), &mut Context::for_function(unit.func)).expect("the JIT compiles every unit");
    }
    module.finalize_definitions().expect("the JIT finishes what it compiled");
    let entry: extern "C" fn(i64) -> i64 = unsafe { std::mem::transmute(module.get_finalized_function(entry)) };
    entry(n)
}

fn weighted(attribute: &str) -> String {
    format!(
        "static WEIGHTS: [i64; 4] = [3, 5, 7, 11];\n\n#[inline(never)]\nfn weight(at: usize) -> i64 {{\n    unsafe {{ core::ptr::read_volatile(WEIGHTS.as_ptr().add(at)) }}\n}}\n\n{attribute}#[unsafe(no_mangle)]\npub extern \"C\" fn weighted(n: i64) -> i64 {{\n    let mut total = 0;\n    for at in 0..4 {{\n        total += weight(at) * n + 1;\n    }}\n    total\n}}\n"
    )
}

const HALVED: &str = "#[unsafe(no_mangle)]\npub extern \"C\" fn halved(n: i64) -> i64 {\n    100 / n\n}\n";

#[test]
fn a_function_the_fork_kept_runs_in_the_jit_with_everything_it_reaches_in_its_crate() {
    let mut module = jit();
    let adopted = adopt(compiled("weighted", &weighted("")), &[], &["weighted"], &mut module).expect("everything weighted reaches is inside its crate");
    let entry = exported(&adopted, "weighted");
    is(ran(module, units(adopted), entry, 2), 56, "weighted(2), adopted into the JIT")
        .expect("the JIT runs weighted with the static it reads and the function it calls, as the fork compiled them");

    let mut module = jit();
    is(
        adopt(compiled("halved", HALVED), &[], &["halved"], &mut module).map(|_| ()),
        Err("the Rust code reaches core::panicking::panic_const::panic_const_div_by_zero, which is outside it".to_string()),
        "adopting halved",
    )
    .expect("a crate whose code reaches outside it is refused, by the name of what it reaches");
}

fn caller(module: &mut JITModule, callee: FuncId) -> (FuncId, Function) {
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I64));
    let id = module.declare_function("caller", Linkage::Export, &signature).expect("the caller is declared");
    let mut func = Function::with_name_signature(UserFuncName::user(0, id.as_u32()), signature);
    let mut context = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut func, &mut context);
    let block = builder.create_block();
    builder.append_block_params_for_function_params(block);
    builder.switch_to_block(block);
    builder.seal_block(block);
    let n = builder.block_params(block)[0];
    let callee = module.declare_func_in_func(callee, builder.func);
    let call = builder.ins().call(callee, &[n]);
    let returned = builder.inst_results(call)[0];
    let one_more = builder.ins().iadd_imm_s(returned, 1);
    builder.ins().return_(&[one_more]);
    builder.finalize(module.target_config());
    (id, func)
}

fn calls_to(func: &Function, callee: FuncId) -> usize {
    let named = UserExternalName::new(0, callee.as_u32());
    func.layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| match func.dfg.insts[inst] {
            InstructionData::Call { func_ref, .. } => match func.dfg.ext_funcs[func_ref].name {
                ExternalName::User(name) => func.params.user_named_funcs()[name] == named,
                _ => false,
            },
            _ => false,
        })
        .count()
}

fn called_through_the_unit_pass(name: &str, attribute: &str) -> (usize, i64) {
    let mut module = jit();
    let adopted = adopt(compiled(name, &weighted(attribute)), &[], &["weighted"], &mut module).expect("everything weighted reaches is inside its crate");
    let weighted = exported(&adopted, "weighted");
    let (caller, func) = caller(&mut module, weighted);
    let mut units = units(adopted);
    units.push(Unit { id: caller.as_u32(), func, limit: CALLEE_LIMIT, overlaps: Overlaps::default(), no_alias: Vec::new(), shareable: false });
    inline_bottom_up(&mut units, &*isa("speed"), &mut HashMap::new(), Hold::WhileNeeded, &Default::default(), None, &mut |_, _, _| {});
    let left = calls_to(&units.last().expect("the caller is a unit").func, weighted);
    (left, ran(module, units, caller, 2))
}

#[test]
fn the_unit_pass_inlines_an_adopted_function_exactly_where_rust_lets_it() {
    is(called_through_the_unit_pass("weighted_inlined", ""), (0, 57), "a JIT function calling weighted, after the unit pass")
        .expect("weighted is inlined into its caller and still computes what rustc compiled");

    is(called_through_the_unit_pass("weighted_kept", "#[inline(never)]\n"), (1, 57), "the same caller, with weighted marked #[inline(never)]")
        .expect("Rust's #[inline(never)] reaches the JIT, so the call stays a call");
}
