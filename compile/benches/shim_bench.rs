
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use acord_compile::Decomposer;
use acord_scion::{crate_shim, LoadedShim};
use acord_core::interp::{parse_program, CompiledDispatch, Value};

#[inline(always)]
fn op_inline(a: f64, b: f64) -> f64 {
    a * 0.5 + b
}

fn best_ms(runs: usize, mut f: impl FnMut() -> Value) -> (f64, Value) {
    let mut best = f64::INFINITY;
    let mut last = Value::Void;
    for _ in 0..runs {
        let t = Instant::now();
        last = f();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if ms < best {
            best = ms;
        }
    }
    (best, last)
}

fn best_ms_native(runs: usize, mut f: impl FnMut() -> f64) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let t = Instant::now();
        std::hint::black_box(f());
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if ms < best {
            best = ms;
        }
    }
    best
}

fn build_shim(dir: &PathBuf, calls: &[crate_shim::CrateCall]) -> Option<PathBuf> {
    build_lib(dir, "bench", &crate_shim::emit_shim(calls))
}

fn build_probe(dir: &PathBuf, calls: &[crate_shim::CrateCall]) -> Option<PathBuf> {
    build_lib(dir, "probe", &crate_shim::emit_probe_shim(calls))
}

fn build_lib(dir: &PathBuf, name: &str, shim: &str) -> Option<PathBuf> {
    let lib_src = format!(
        "{shim}\npub mod bench {{\n\
         \x20   pub fn op(a: f64, b: f64) -> f64 {{ a * 0.5 + b }}\n\
         \x20   pub fn take_n(k: f64) -> Vec<f64> {{ (0..k as usize).map(|i| i as f64).collect() }}\n\
         \x20   pub fn sum(v: Vec<f64>) -> f64 {{ v.iter().sum() }}\n\
         }}\n#[no_mangle]\npub extern \"C\" fn bench_op_ffi(a: f64, b: f64) -> f64 {{ a * 0.5 + b }}\n"
    );
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).ok()?;
    let src = dir.join("lib.rs");
    std::fs::write(&src, lib_src).ok()?;
    let out = dir.join(if cfg!(target_os = "macos") {
        format!("lib{name}.dylib")
    } else if cfg!(target_os = "windows") {
        format!("{name}.dll")
    } else {
        format!("lib{name}.so")
    });
    let build = acord_scion::crate_shim::shim_rustc()
        .args(["--crate-name", name, "--crate-type", "cdylib", "--edition", "2021", "-O"])
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .output()
        .ok()?;
    if !build.status.success() {
        eprintln!("shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        return None;
    }
    Some(out)
}

fn num(v: Value) -> f64 {
    match v {
        Value::Number(n) => n,
        other => panic!("expected a number (JIT dispatch), got {other:?}"),
    }
}

fn main() {
    let src = "\
fn viashim(n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = crate::bench::op(s, i)\n        i = i + 1\n    }\n    return s\n}\n\
fn inline(n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s * 0.5 + i\n        i = i + 1\n    }\n    return s\n}\n\
fn drain(k) {\n    return crate::bench::take_n(k)\n}\n\
fn arrsum(v) {\n    return crate::bench::sum(v)\n}";

    let stmts = parse_program(src).expect("parse");
    let mut calls = crate_shim::collect_crate_calls(&stmts);

    let probe_dir = std::env::temp_dir().join("acord-shim-bench-probe");
    let Some(probe_path) = build_probe(&probe_dir, &calls) else {
        eprintln!("could not co-compile the probe shim (no rustc?); skipping");
        return;
    };
    crate_shim::classify_arg_kinds_from_path(&probe_path, &mut calls);
    let _ = std::fs::remove_dir_all(&probe_dir);

    let dir = std::env::temp_dir().join("acord-shim-bench");
    let Some(path) = build_shim(&dir, &calls) else {
        eprintln!("could not co-compile the shim (no rustc?); skipping");
        return;
    };
    let lib = Arc::new(unsafe { libloading::Library::new(&path) }.expect("load"));
    let mut symbols: Vec<(String, *const u8)> = Vec::new();
    for cc in &calls {
        let sym: libloading::Symbol<unsafe extern "C" fn()> =
            unsafe { lib.get(cc.mangled.as_bytes()) }.unwrap();
        symbols.push((cc.mangled.clone(), *sym as *const u8));
        let flat = format!("{}__flat", cc.mangled);
        if let Ok(fsym) = unsafe { lib.get::<unsafe extern "C" fn()>(flat.as_bytes()) } {
            symbols.push((flat, *fsym as *const u8));
        }
    }
    let flat_count = symbols.len() - calls.len();
    println!("  [flat wrappers emitted] {flat_count} of {}", calls.len());
    let ffi: libloading::Symbol<unsafe extern "C" fn(f64, f64) -> f64> =
        unsafe { lib.get(b"bench_op_ffi") }.unwrap();
    let names: Vec<String> = symbols.iter().map(|(name, _)| name.clone()).collect();
    let shim = LoadedShim::load(&path, &names).expect("load the shim");
    let jit = Decomposer::build_with_shim(parse_program(src).expect("parse"), &shim, acord_core::interp::limits::Limits::default()).expect("build jit");

    for name in ["viashim", "inline", "drain", "arrsum"] {
        let arg = if name == "arrsum" {
            Value::Array(vec![Value::Number(1.0), Value::Number(2.0)])
        } else {
            Value::Number(5.0)
        };
        match jit.call(&mut acord_core::interp::Interpreter::new(), 0, name, &[arg]) {
            Some(v) => println!("  [dispatch check] {name}(..) = {v:?}"),
            None => println!("  [dispatch check] {name} DECLINED to the interpreter"),
        }
    }

    println!("\nCrate-shim crossing speed (best of 5)\n");

    const N: f64 = 20_000_000.0;
    let (viashim, r1) = best_ms(5, || jit.call(&mut acord_core::interp::Interpreter::new(), 0, "viashim", &[Value::Number(N)]).unwrap().expect("the compiled call succeeds"));
    let (inline, r2) = best_ms(5, || jit.call(&mut acord_core::interp::Interpreter::new(), 0, "inline", &[Value::Number(N)]).unwrap().expect("the compiled call succeeds"));
    assert_eq!(num(r1.clone()), num(r2.clone()), "shim and inline must agree");
    let native_inline = best_ms_native(5, || {
        let mut s = std::hint::black_box(0.0f64);
        let mut i = 0.0f64;
        while i < N {
            s = op_inline(s, i);
            i += 1.0;
        }
        std::hint::black_box(s)
    });
    let native_ffi = best_ms_native(5, || {
        let mut s = 0.0f64;
        let mut i = 0.0f64;
        while i < N {
            s = unsafe { ffi(s, i) };
            i += 1.0;
        }
        std::hint::black_box(s)
    });
    let per = |ms: f64| ms / N * 1e6;
    println!("-- scalar op `s = op(s, i)`, {} iterations --", N as u64);
    println!("  native Rust, crate INLINED (the normal case)  {native_inline:8.2} ms   {:6.2} ns/call", per(native_inline));
    println!("  JIT, op inlined (no crate crossing)           {inline:8.2} ms   {:6.2} ns/call", per(inline));
    println!("  native Rust, op via C FFI (dylib boundary)    {native_ffi:8.2} ms   {:6.2} ns/call", per(native_ffi));
    println!("  JIT, op via the Abi shim (crate crossing)     {viashim:8.2} ms   {:6.2} ns/call", per(viashim));
    println!(
        "  => shim call is {:.2}x native-inlined ({:+.2} ns/call), {:.2}x native-FFI\n",
        viashim / native_inline,
        per(viashim) - per(native_inline),
        viashim / native_ffi
    );

    const K: f64 = 1_000_000.0;
    let (drain_ms, dv) = best_ms(5, || jit.call(&mut acord_core::interp::Interpreter::new(), 0, "drain", &[Value::Number(K)]).unwrap().expect("the compiled call succeeds"));
    let drained = match &dv {
        Value::Array(a) => a.len(),
        other => panic!("drain returned {other:?}"),
    };
    println!("-- bulk Vec<f64> return (drain of {} elems) --", K as u64);
    println!("  jit drain (shim build + copy + Value::Array)  {drain_ms:9.2} ms  -> {drained} elems");
    println!("  => {:.2} ns / element\n", drain_ms / K * 1e6);

    let big: Vec<Value> = (0..K as usize).map(|i| Value::Number(i as f64)).collect();
    let (arg_ms, sv) = best_ms(5, || jit.call(&mut acord_core::interp::Interpreter::new(), 0, "arrsum", &[Value::Array(big.clone())]).unwrap().expect("the compiled call succeeds"));
    println!("-- bulk Vec<f64> arg ({} elems crossing in) --", K as u64);
    println!("  jit arrsum (Value::Array + ptr/len + native sum)  {arg_ms:9.2} ms  -> {}", num(sv));
    println!("  => {:.2} ns / element (incl. the Value::Array clone)\n", arg_ms / K * 1e6);

    let _ = std::fs::remove_dir_all(&dir);
}
