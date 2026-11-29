```rust
use cranelift_module::Module;

fn host_isa() -> Result<cranelift_codegen::isa::OwnedTargetIsa, String> {
    cranelift_native::builder()
        .map_err(|e| e.to_string())?
        .finish(cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder()))
        .map_err(|e| e.to_string())
}

fn read_function(text: &str, convention: cranelift_codegen::isa::CallConv) -> Result<Function, String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| e.to_string())?.remove(0);
    func.signature.call_conv = convention;
    for signature in func.dfg.signatures.values_mut() {
        signature.call_conv = convention;
    }
    Ok(func)
}

fn exported(name: &str, id: u32, func: Function) -> CompiledFunction {
    CompiledFunction { id: FuncId::from_u32(id), name: Some(name.to_string()), linkage: Linkage::Export, signature: func.signature.clone(), body: Some(Body { func, limit: 0 }) }
}

fn finished(units: Vec<Compiled>, wanted: &str) -> Result<(cranelift_jit::JITModule, *const u8), String> {
    let mut builder = cranelift_jit::JITBuilder::with_isa(host_isa()?, cranelift_module::default_libcall_names());
    builder.symbol(THREAD_LOCAL, thread_local_copy as *const u8);
    let mut module = cranelift_jit::JITModule::new(builder);
    let adopted = adopt(units, &[], &[wanted], &mut module)?;
    for (id, body) in adopted.bodies {
        let mut context = module.make_context();
        context.func = body.func;
        module.define_function(id, &mut context).map_err(|e| e.to_string())?;
    }
    module.finalize_definitions().map_err(|e| e.to_string())?;
    let code = module.get_finalized_function(adopted.exported[wanted]);
    Ok((module, code))
}

fn ran_through(callee: &str, x: i64) -> Result<i64, String> {
    let convention = host_isa()?.default_call_conv();
    let text = "function u0:0(i64) -> i64 {\n    sig0 = (i64) -> i64\n    fn0 = u0:1 sig0\nblock0(v0: i64):\n    v1 = call fn0(v0)\n    return v1\n}\n";
    let func = read_function(text, convention)?;
    let signature = func.signature.clone();
    let unit = Compiled {
        functions: vec![
            exported("calls_out", 0, func),
            CompiledFunction { id: FuncId::from_u32(1), name: Some(callee.to_string()), linkage: Linkage::Import, signature, body: None },
        ],
        data: Vec::new(),
    };
    let (_module, code) = finished(vec![unit], "calls_out")?;
    let calls_out: extern "C" fn(i64) -> i64 = unsafe { std::mem::transmute(code) };
    Ok(calls_out(x))
}

fn counted(third_on_a_new_thread: bool, image_inside: bool) -> Result<Vec<i64>, String> {
    let convention = host_isa()?.default_call_conv();
    let text = "function u0:0() -> i64 {\n    gv0 = symbol tls u1:0\nblock0:\n    v0 = tls_value.i64 gv0\n    v1 = load.i64 v0\n    v3 = iconst.i64 1\n    v2 = iadd v1, v3\n    store v2, v0\n    return v2\n}\n";
    let mut image = cranelift_module::DataDescription::new();
    image.define(7i64.to_le_bytes().to_vec().into_boxed_slice());
    image.set_align(8);
    let counter = CompiledData { id: DataId::from_u32(0), name: Some("counter".to_string()), linkage: Linkage::Export, writable: true, tls: true, contents: image_inside.then_some(image) };
    let unit = Compiled { functions: vec![exported("bump", 0, read_function(text, convention)?)], data: vec![counter] };
    let (_module, code) = finished(vec![unit], "bump")?;
    let bump: extern "C" fn() -> i64 = unsafe { std::mem::transmute(code) };
    let mut seen = vec![bump(), bump()];
    seen.push(match third_on_a_new_thread {
        true => std::thread::spawn(move || bump()).join().map_err(|_| "the thread panicked".to_string())?,
        false => bump(),
    });
    Ok(seen)
}

fn answered_by(copies: i64) -> Result<i64, String> {
    let convention = host_isa()?.default_call_conv();
    let mut units = Vec::new();
    for copy in 0..copies {
        let text = format!("function u0:0() -> i64 {{\nblock0:\n    v0 = iconst.i64 {}\n    return v0\n}}\n", 41 + copy);
        units.push(Compiled { functions: vec![exported("answer", 0, read_function(&text, convention)?)], data: Vec::new() });
    }
    let (_module, code) = finished(units, "answer")?;
    let answer: extern "C" fn() -> i64 = unsafe { std::mem::transmute(code) };
    Ok(answer())
}
```

seed adopt {
    make ran_through("labs", -5) when 5
    break ran_through("_RNvCs0_4demo4labs", -5) when 5

    seed adopt {
        make counted(true, true) when [8, 9, 8]
        break counted(false, true) when [8, 9, 8]
    }

    seed adopt {
        make counted(true, false) when Err("counter is a thread-local outside the adopted code, so there is no image to give each thread a copy of")
        break counted(true, true) when Err("counter is a thread-local outside the adopted code, so there is no image to give each thread a copy of")
    }

    seed adopt {
        make answered_by(2) when Err("answer is defined in more than one adopted unit, so which one runs would be a guess")
        break answered_by(1) when Err("answer is defined in more than one adopted unit, so which one runs would be a guess")
    }
}
