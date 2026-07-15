use acord_compile::CraneliftJit;
use acord_core::interp::Interpreter;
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
fn count_primes(limit) {
    let count = 0
    let i = 0
    while (i < limit) {
        count = count + is_prime(i)
        i = i + 1
    }
    return count
}
count_primes(50000)
"#;

fn build_jit(program: &str) -> Option<Rc<CraneliftJit>> {
    CraneliftJit::build(program).ok().map(Rc::new)
}

fn bench(name: &str, src: &str, jit: Option<Rc<CraneliftJit>>, runs: u32) {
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

fn bench_compile(name: &str, src: &str, runs: u32) {
    let _ = CraneliftJit::build(src);
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let t = Instant::now();
        let _ = CraneliftJit::build(src);
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    println!("{name:<28} {best:>12.4} ms   (in-process, no cargo)");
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
    println!("Cordial interpreter vs Cranelift JIT vs hand-written Rust (best of {runs})\n");

    println!("-- fib(30) --");
    bench("  interp", FIB, None, runs);
    let fib_jit = build_jit(FIB);
    bench("  cranelift jit", FIB, fib_jit, runs);
    bench_native("  rust", || fib_native(std::hint::black_box(30)), runs);
    bench_compile("  cranelift compile", FIB, 50);

    println!("\n-- count_primes(<50k) --");
    bench("  interp", PRIMES, None, runs);
    let primes_jit = build_jit(PRIMES);
    bench("  cranelift jit (region)", PRIMES, primes_jit, runs);
    bench_native("  rust", count_primes_native, runs);
    bench_compile("  cranelift compile", PRIMES, 50);

    println!("\nnote: count_primes now compiles as a whole and calls is_prime natively (phase 3 region codegen);");
    println!("only the single top-level count_primes(50000) entry crosses the interpreter boundary.");
}
