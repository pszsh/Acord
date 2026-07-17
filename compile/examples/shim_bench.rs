
use std::path::PathBuf;
use std::time::Instant;

use acord_compile::{crate_shim, Decomposer, LoadedShim};
use acord_core::interp::{parse_program, CompiledDispatch, Value};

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

fn build_shim(dir: &PathBuf, calls: &[crate_shim::CrateCall]) -> Option<LoadedShim> {
    let shim = crate_shim::emit_shim(calls);
    let lib_src = format!(
        "{shim}\npub mod bench {{\n\
         \x20   pub fn op(a: f64, b: f64) -> f64 {{ a * b + 1.0 }}\n\
         \x20   pub fn take_n(k: f64) -> Vec<f64> {{ (0..k as usize).map(|i| i as f64).collect() }}\n\
         \x20   pub fn sum(v: Vec<f64>) -> f64 {{ v.iter().sum() }}\n\
         }}\n"
    );
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).ok()?;
    let src = dir.join("lib.rs");
    std::fs::write(&src, lib_src).ok()?;
    let out = dir.join(if cfg!(target_os = "macos") {
        "libbench.dylib"
    } else if cfg!(target_os = "windows") {
        "bench.dll"
    } else {
        "libbench.so"
    });
    let build = std::process::Command::new("rustc")
        .args(["--crate-name", "bench", "--crate-type", "cdylib", "--edition", "2021", "-O"])
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .output()
        .ok()?;
    if !build.status.success() {
        eprintln!("shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        return None;
    }
    let mangled: Vec<String> = calls.iter().map(|c| c.mangled.clone()).collect();
    LoadedShim::load(&out, &mangled).ok()
}

fn num(v: Value) -> f64 {
    match v {
        Value::Number(n) => n,
        other => panic!("expected a number (JIT dispatch), got {other:?}"),
    }
}

fn main() {
    let src = "\
fn viashim(n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + crate::bench::op(i, i)\n        i = i + 1\n    }\n    return s\n}\n\
fn inline(n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + (i * i + 1)\n        i = i + 1\n    }\n    return s\n}\n\
fn drain(k) {\n    return crate::bench::take_n(k)\n}\n\
fn arrsum(v) {\n    return crate::bench::sum(v)\n}";

    let stmts = parse_program(src).expect("parse");
    let calls = crate_shim::collect_crate_calls(&stmts);
    let dir = std::env::temp_dir().join("acord-shim-bench");
    let Some(shim) = build_shim(&dir, &calls) else {
        eprintln!("could not co-compile the shim (no rustc?); skipping");
        return;
    };
    let jit = Decomposer::build_with_shim(src, &shim).expect("build jit");

    for name in ["viashim", "inline", "drain", "arrsum"] {
        let arg = if name == "arrsum" {
            Value::Array(vec![Value::Number(1.0), Value::Number(2.0)])
        } else {
            Value::Number(5.0)
        };
        match jit.call(name, &[arg]) {
            Some(v) => println!("  [dispatch check] {name}(..) = {v:?}"),
            None => println!("  [dispatch check] {name} DECLINED to the interpreter"),
        }
    }

    println!("\nCrate-shim crossing speed (best of 5)\n");

    const N: f64 = 20_000_000.0;
    let (viashim, r1) = best_ms(5, || jit.call("viashim", &[Value::Number(N)]).unwrap());
    let (inline, r2) = best_ms(5, || jit.call("inline", &[Value::Number(N)]).unwrap());
    assert_eq!(num(r1.clone()), num(r2.clone()), "shim and inline must agree");
    let native = best_ms_native(5, || {
        let mut s = 0.0f64;
        let mut i = 0.0f64;
        while i < N {
            s = std::hint::black_box(s + (i * i + 1.0));
            i += 1.0;
        }
        s
    });
    let per_call_ns = ((viashim - inline) / N * 1e6).max(0.0);
    println!("-- scalar crate call, {} iterations --", N as u64);
    println!("  jit, calling crate::bench::op   {viashim:9.2} ms");
    println!("  jit, same math inlined          {inline:9.2} ms");
    println!("  native rust loop                {native:9.2} ms");
    println!("  => shim crossing overhead       {per_call_ns:9.2} ns / call");
    println!("     ({:.2} ns/call all-in through the shim)\n", viashim / N * 1e6);

    const K: f64 = 1_000_000.0;
    let (drain_ms, dv) = best_ms(5, || jit.call("drain", &[Value::Number(K)]).unwrap());
    let drained = match &dv {
        Value::Array(a) => a.len(),
        other => panic!("drain returned {other:?}"),
    };
    println!("-- bulk Vec<f64> return (drain of {} elems) --", K as u64);
    println!("  jit drain (shim build + copy + Value::Array)  {drain_ms:9.2} ms  -> {drained} elems");
    println!("  => {:.2} ns / element\n", drain_ms / K * 1e6);

    let big: Vec<Value> = (0..K as usize).map(|i| Value::Number(i as f64)).collect();
    let (arg_ms, sv) = best_ms(5, || jit.call("arrsum", &[Value::Array(big.clone())]).unwrap());
    println!("-- bulk Vec<f64> arg ({} elems crossing in) --", K as u64);
    println!("  jit arrsum (Value::Array + ptr/len + native sum)  {arg_ms:9.2} ms  -> {}", num(sv));
    println!("  => {:.2} ns / element (incl. the Value::Array clone)\n", arg_ms / K * 1e6);

    let _ = std::fs::remove_dir_all(&dir);
}
