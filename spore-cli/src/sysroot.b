```rust
use cranelift_codegen::settings::Configurable;
use cranelift_module::Module;

fn digits_crate() -> String {
    "#[unsafe(no_mangle)]\npub extern \"C\" fn digits(n: i64) -> i64 {\n    format!(\"{n}\").len() as i64\n}\n".to_string()
}

fn halved_crate() -> String {
    "fn halved_inner(n: i64) -> i64 {\n    if n % 2 != 0 {\n        panic!(\"{n} is odd\");\n    }\n    n / 2\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn halved(n: i64) -> i64 {\n    match std::panic::catch_unwind(|| halved_inner(n)) {\n        Ok(half) => half,\n        Err(_) => -1,\n    }\n}\n".to_string()
}

fn doubled_crate() -> String {
    "#[unsafe(no_mangle)]\npub extern \"C\" fn doubled(n: i64) -> i64 {\n    let twice: i64;\n    unsafe { core::arch::asm!(\"add {0}, {1}, {1}\", out(reg) twice, in(reg) n) };\n    twice\n}\n".to_string()
}

fn in_the_jit(source: &str, root: &str, with_the_standard_library: bool, n: i64) -> Result<i64, String> {
    in_the_jit_keeping(source, root, with_the_standard_library, true, n)
}

fn in_the_jit_keeping(source: &str, root: &str, with_the_standard_library: bool, with_its_assembly: bool, n: i64) -> Result<i64, String> {
    let dir = std::env::temp_dir().join(format!("spore-adopts-{root}-{with_the_standard_library}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("lib.rs");
    std::fs::write(&file, source).map_err(|e| e.to_string())?;
    let call = Call { code_generator: crate::call::CodeGenerator::Installed(crate::call::installed_spore()?), ..Call::kept(&dir, &[])? };
    let compiler = crate::spore_compiler(&call)?;
    let sysroot = compiler.sysroot.clone().ok_or("spore's compiler carries no standard library")?;
    let out = std::process::Command::new(&compiler.rustc)
        .args(["--edition", "2024", "--crate-type", "lib", "--crate-name", root, "-Copt-level=3", "-Ccodegen-units=1", "--emit", "obj"])
        .arg(format!("-Cllvm-args={}", clif_module::FLAG))
        .args(&compiler.rustflags)
        .arg("--sysroot")
        .arg(&sysroot)
        .arg("--out-dir")
        .arg(&dir)
        .arg(&file)
        .env(crate::command::dylib_path_var(), &compiler.libraries)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let wanted = |e: &std::ffi::OsStr| e == clif_module::EXTENSION || (with_its_assembly && e == clif_module::ASM_EXTENSION);
    let mut kept: Vec<PathBuf> = crate::fresh::files_under(&dir).into_iter().filter(|p| p.extension().is_some_and(wanted)).collect();
    if with_the_standard_library {
        let unwinding = |path: &PathBuf| !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("panic_abort-"));
        kept.extend(crate::fresh::files_under(&units_of_the_standard_library(&sysroot)).into_iter().filter(unwinding));
    }
    let (units, assembled) = clif_module::read_kept(&kept)?;
    let _ = std::fs::remove_dir_all(&dir);
    let mut flags = cranelift_codegen::settings::builder();
    flags.set("opt_level", "speed").map_err(|e| e.to_string())?;
    let isa = cranelift_native::builder().map_err(|e| e.to_string())?.finish(cranelift_codegen::settings::Flags::new(flags)).map_err(|e| e.to_string())?;
    let mut builder = cranelift_jit::JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    builder.symbol(clif_module::THREAD_LOCAL, clif_module::thread_local_copy as *const u8);
    let mut module = cranelift_jit::JITModule::new(builder);
    let roots: Vec<&str> = std::iter::once(root).chain(with_the_standard_library.then_some("rust_eh_personality")).collect();
    let adopted = clif_module::adopt(units, &assembled, &roots, &mut module)?;
    let mut frames = clif_module::Frames::default();
    for (id, body) in adopted.bodies {
        let mut context = module.make_context();
        context.func = body.func;
        module.define_function(id, &mut context).map_err(|e| e.to_string())?;
        frames.add(id, &context, module.isa())?;
    }
    module.finalize_definitions().map_err(|e| e.to_string())?;
    let personality = module.get_finalized_function(adopted.exported["rust_eh_personality"]);
    let _registered = unsafe { frames.register(module.isa(), personality, |id| module.get_finalized_function(id)) }?;
    let entry: extern "C" fn(i64) -> i64 = unsafe { std::mem::transmute(module.get_finalized_function(adopted.exported[root])) };
    Ok(entry(n))
}
```

seed units_of_the_standard_library {
    make in_the_jit(digits_crate(), "digits", true, 12345) when 5
    break in_the_jit(digits_crate(), "digits", false, 12345) when 5

    seed units_of_the_standard_library {
        make in_the_jit(halved_crate(), "halved", true, 3) when -1
        break in_the_jit(halved_crate(), "halved", true, 8) when -1
    }

    seed units_of_the_standard_library {
        make in_the_jit_keeping(doubled_crate(), "doubled", true, true, 21) when 42
        break in_the_jit_keeping(doubled_crate(), "doubled", true, false, 21) when 42
    }
}
