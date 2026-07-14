use acord_compile::{decompose_library, CompiledJit, CompiledLibrary};
use acord_core::interp::{definition_fingerprints, parse_program, Interpreter};
use std::rc::Rc;
use std::time::Instant;

const FIB: &str = r#"
fn fib(n) {
    if (n < 2) { return n }
    return fib(n - 1) + fib(n - 2)
}
fib(30)
"#;

const PRIMES: &str = r#"
fn is_prime(n) {
    if (n < 2) { return 0 }
    let d = 2
    while (d * d <= n) {
        if (n % d == 0) { return 0 }
        d = d + 1
    }
    return 1
}
let count = 0
let i = 0
while (i < 50000) {
    count = count + is_prime(i)
    i = i + 1
}
count
"#;

fn build_jit(program: &str) -> Option<Rc<CompiledJit>> {
    let stmts = parse_program(program).ok()?;
    let fps = definition_fingerprints(&stmts);
    let d = decompose_library(program).ok()?;

    let dir = std::env::temp_dir().join(format!("acord-jitbench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).ok()?;
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"jb\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[profile.release]\nopt-level = 3\n",
    )
    .ok()?;
    std::fs::write(dir.join("src").join("lib.rs"), &d.code).ok()?;

    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "--quiet"])
        .current_dir(&dir)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    let libpath = std::fs::read_dir(dir.join("target").join("release"))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .map(|x| matches!(x, "dylib" | "so" | "dll"))
                .unwrap_or(false)
        })?;
    let lib = unsafe { CompiledLibrary::load(&libpath) }.ok()?;
    let jit = CompiledJit::new(lib, fps.clone());
    jit.set_current(fps);
    Some(Rc::new(jit))
}

fn bench(name: &str, src: &str, jit: Option<Rc<CompiledJit>>, runs: u32) {
    let mut best = f64::INFINITY;
    let mut result = String::new();
    for _ in 0..runs {
        let mut interp = Interpreter::new();
        if let Some(j) = &jit {
            interp.set_compiled_dispatch(j.clone());
        }
        let t = Instant::now();
        let r = interp.exec(src);
        let dt = t.elapsed().as_secs_f64() * 1000.0;
        best = best.min(dt);
        result = match r {
            Ok(Some(v)) => v.display(),
            Ok(None) => "(void)".into(),
            Err(e) => format!("ERR: {e}"),
        };
    }
    println!("{name:<28} {best:>12.2} ms   -> {result}");
}

fn fib_native(n: i64) -> i64 {
    if n < 2 {
        return n;
    }
    fib_native(n - 1) + fib_native(n - 2)
}

fn is_prime_native(n: i64) -> i64 {
    if n < 2 {
        return 0;
    }
    let mut d = 2i64;
    while d * d <= n {
        if n % d == 0 {
            return 0;
        }
        d += 1;
    }
    1
}

fn count_primes_native() -> i64 {
    let mut count = 0i64;
    let mut i = 0i64;
    while i < 50000 {
        count += is_prime_native(i);
        i += 1;
    }
    count
}

fn bench_native(name: &str, f: impl Fn() -> i64, runs: u32) {
    use std::hint::black_box;
    let mut best = f64::INFINITY;
    let mut result = 0;
    for _ in 0..runs {
        let t = Instant::now();
        result = black_box(f());
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    println!("{name:<28} {best:>12.4} ms   -> {result}");
}

fn main() {
    let runs = 3;
    println!("Cordial interpreter vs JIT vs hand-written Rust (best of {runs})\n");

    println!("-- fib(30) --");
    bench("  interp", FIB, None, runs);
    let fib_jit = build_jit(FIB);
    bench("  jit", FIB, fib_jit, runs);
    bench_native("  rust", || fib_native(std::hint::black_box(30)), runs);

    println!("\n-- count_primes(<50k) --");
    bench("  interp", PRIMES, None, runs);
    let primes_jit = build_jit(PRIMES);
    bench("  jit", PRIMES, primes_jit, runs);
    bench_native("  rust", count_primes_native, runs);
}
