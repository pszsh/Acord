use acord_compile::Decomposer;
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

const EULER3: &str = r#"
fn largest_prime_factor(n) {
    let x = n
    let f = 2
    let best = 1
    while (f * f <= x) {
        while (x % f == 0) {
            best = f
            x = x / f
        }
        f = f + 1
    }
    if (x > 1) { best = x }
    return best
}
largest_prime_factor(600851475143)
"#;

const EULER4: &str = r#"
fn reverse_num(n) {
    let r = 0
    let x = n
    while (x > 0) {
        r = r * 10 + (x % 10)
        x = floor(x / 10)
    }
    return r
}
fn largest_palindrome() {
    let best = 0
    let i = 100
    while (i < 1000) {
        let j = i
        while (j < 1000) {
            let p = i * j
            if (p > best) {
                if (p == reverse_num(p)) { best = p }
            }
            j = j + 1
        }
        i = i + 1
    }
    return best
}
largest_palindrome()
"#;

const EULER7: &str = r#"
fn is_prime(n) {
    if (n < 2) { return 0 }
    let d = 2
    while (d * d <= n) {
        if (n % d == 0) { return 0 }
        d = d + 1
    }
    return 1
}
fn nth_prime(k) {
    let count = 0
    let n = 1
    while (count < k) {
        n = n + 1
        if (is_prime(n)) { count = count + 1 }
    }
    return n
}
nth_prime(10001)
"#;

const EULER14: &str = r#"
fn collatz_len(n) {
    let x = n
    let c = 1
    while (x > 1) {
        if (x % 2 == 0) { x = x / 2 }
        else { x = 3 * x + 1 }
        c = c + 1
    }
    return c
}
fn longest_collatz(limit) {
    let best = 0
    let best_n = 0
    let i = 1
    while (i < limit) {
        let c = collatz_len(i)
        if (c > best) {
            best = c
            best_n = i
        }
        i = i + 1
    }
    return best_n
}
longest_collatz(100000)
"#;

const MOMENTS: &str = r#"
fn moments(n) {
    let s2 = 0
    let s3 = 0
    let i = 1
    while (i < n) {
        s2 = s2 + i ^ 2
        s3 = s3 + i ^ 3
        i = i + 1
    }
    return s2 + s3
}
moments(2000000)
"#;

fn largest_prime_factor_native(n: i64) -> i64 {
    let mut x = n;
    let mut f = 2i64;
    let mut best = 1i64;
    while f * f <= x {
        while x % f == 0 {
            best = f;
            x /= f;
        }
        f += 1;
    }
    if x > 1 {
        best = x;
    }
    best
}

fn reverse_num_native(n: i64) -> i64 {
    let mut r = 0i64;
    let mut x = n;
    while x > 0 {
        r = r * 10 + (x % 10);
        x /= 10;
    }
    r
}

fn largest_palindrome_native() -> i64 {
    let mut best = 0i64;
    let mut i = 100i64;
    while i < 1000 {
        let mut j = i;
        while j < 1000 {
            let p = i * j;
            if p > best && p == reverse_num_native(p) {
                best = p;
            }
            j += 1;
        }
        i += 1;
    }
    best
}

fn nth_prime_native(k: i64) -> i64 {
    let mut count = 0i64;
    let mut n = 1i64;
    while count < k {
        n += 1;
        if is_prime_native(n) == 1 {
            count += 1;
        }
    }
    n
}

fn collatz_len_native(n: i64) -> i64 {
    let mut x = n;
    let mut c = 1i64;
    while x > 1 {
        if x % 2 == 0 {
            x /= 2;
        } else {
            x = 3 * x + 1;
        }
        c += 1;
    }
    c
}

fn longest_collatz_native(limit: i64) -> i64 {
    let mut best = 0i64;
    let mut best_n = 0i64;
    let mut i = 1i64;
    while i < limit {
        let c = collatz_len_native(i);
        if c > best {
            best = c;
            best_n = i;
        }
        i += 1;
    }
    best_n
}

fn reverse_num_f64(n: f64) -> f64 {
    let mut r = 0.0f64;
    let mut x = n;
    while x > 0.0 {
        r = r * 10.0 + (x % 10.0);
        x = (x / 10.0).floor();
    }
    r
}

fn largest_palindrome_f64() -> f64 {
    let mut best = 0.0f64;
    let mut i = 100.0f64;
    while i < 1000.0 {
        let mut j = i;
        while j < 1000.0 {
            let p = i * j;
            if p > best && p == reverse_num_f64(p) {
                best = p;
            }
            j += 1.0;
        }
        i += 1.0;
    }
    best
}

fn collatz_len_f64(n: f64) -> f64 {
    let mut x = n;
    let mut c = 1.0f64;
    while x > 1.0 {
        if x % 2.0 == 0.0 {
            x /= 2.0;
        } else {
            x = 3.0 * x + 1.0;
        }
        c += 1.0;
    }
    c
}

fn longest_collatz_f64(limit: f64) -> f64 {
    let mut best = 0.0f64;
    let mut best_n = 0.0f64;
    let mut i = 1.0f64;
    while i < limit {
        let c = collatz_len_f64(i);
        if c > best {
            best = c;
            best_n = i;
        }
        i += 1.0;
    }
    best_n
}

fn bench_native_f64(name: &str, f: impl Fn() -> f64, runs: u32) {
    use std::hint::black_box;
    let mut best = f64::INFINITY;
    let mut result = 0.0;
    for _ in 0..runs {
        let t = Instant::now();
        result = black_box(f());
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    println!("{name:<28} {best:>12.4} ms   -> {result}");
}

fn build_jit(program: &str) -> Option<Rc<Decomposer>> {
    Decomposer::build(program).ok().map(Rc::new)
}

fn bench(name: &str, src: &str, jit: Option<Rc<Decomposer>>, runs: u32) {
    let mut best = f64::INFINITY;
    let mut first = f64::NAN;
    let mut result = String::new();
    for k in 0..runs {
        let mut interp = Interpreter::new();
        if let Some(j) = &jit {
            interp.set_compiled_dispatch(j.clone());
        }
        let t = Instant::now();
        let r = interp.exec(src);
        let dt = t.elapsed().as_secs_f64() * 1000.0;
        if k == 0 {
            first = dt;
        }
        best = best.min(dt);
        result = match r {
            Ok(Some(v)) => v.display(),
            Ok(None) => "(void)".into(),
            Err(e) => format!("ERR: {e}"),
        };
    }
    println!("{name:<28} {first:>10.2} {best:>10.2} ms   -> {result}");
}

fn bench_cold(name: &str, src: &str) {
    let t = Instant::now();
    let d = Decomposer::build(src).ok().map(Rc::new);
    let build_ms = t.elapsed().as_secs_f64() * 1000.0;
    let mut interp = Interpreter::new();
    if let Some(j) = &d {
        interp.set_compiled_dispatch(j.clone());
    }
    let t = Instant::now();
    let _ = interp.exec(src);
    let exec_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("{name:<28} {build_ms:>10.4} {exec_ms:>10.2} {:>10.2} ms  (build / first exec / total)", build_ms + exec_ms);
}

fn bench_compile(name: &str, src: &str, runs: u32) {
    let _ = Decomposer::build(src);
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let t = Instant::now();
        let _ = Decomposer::build(src);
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

    println!("{:<28} {:>10} {:>10}", "", "1st run", "best");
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

    println!("\n-- euler 3: largest prime factor of 600851475143 --");
    bench("  interp", EULER3, None, runs);
    let e3 = build_jit(EULER3);
    bench("  cranelift jit", EULER3, e3, runs);
    bench_native("  rust", || largest_prime_factor_native(std::hint::black_box(600851475143)), runs);
    bench_compile("  cranelift compile", EULER3, 50);

    println!("\n-- euler 4: largest palindrome from two 3-digit numbers --");
    bench("  interp", EULER4, None, runs);
    let e4 = build_jit(EULER4);
    bench("  cranelift jit", EULER4, e4, runs);
    bench_native("  rust (i64)", largest_palindrome_native, runs);
    bench_native_f64("  rust (f64, same as cordial)", largest_palindrome_f64, runs);
    bench_compile("  cranelift compile", EULER4, 50);

    println!("\n-- euler 7: the 10001st prime --");
    bench("  interp", EULER7, None, runs);
    let e7 = build_jit(EULER7);
    bench("  cranelift jit", EULER7, e7, runs);
    bench_native("  rust", || nth_prime_native(std::hint::black_box(10001)), runs);
    bench_compile("  cranelift compile", EULER7, 50);

    println!("\n-- euler 14: longest collatz chain under 100000 --");
    bench("  interp", EULER14, None, runs);
    let e14 = build_jit(EULER14);
    bench("  cranelift jit", EULER14, e14, runs);
    bench_native("  rust (i64)", || longest_collatz_native(std::hint::black_box(100000)), runs);
    bench_native_f64("  rust (f64, same as cordial)", || longest_collatz_f64(std::hint::black_box(100000.0)), runs);
    bench_compile("  cranelift compile", EULER14, 50);

    println!("\n-- moments: sum of i^2 and i^3 over 2,000,000 --");
    bench("  interp", MOMENTS, None, runs);
    let mo = build_jit(MOMENTS);
    bench("  cranelift jit", MOMENTS, mo, runs);
    bench_native_f64("  rust (f64, powi)", || moments_powi(std::hint::black_box(2000000.0)), runs);
    bench_native_f64("  rust (f64, powf)", || moments_powf(std::hint::black_box(2000000.0)), runs);
    bench_compile("  cranelift compile", MOMENTS, 50);

    println!("\nnote: count_primes now compiles as a whole and calls is_prime natively (phase 3 region codegen);");
    println!("only the single top-level count_primes(50000) entry crosses the interpreter boundary.");
    println!("note: moments uses `^`, which lowers to compensated exponentiation-by-squaring;");
    println!("it is both faster than libm pow and correctly rounded where libm pow is not.");
}

fn moments_powi(n: f64) -> f64 {
    let (mut s2, mut s3, mut i) = (0.0f64, 0.0f64, 1.0f64);
    while i < n {
        s2 += i.powi(2);
        s3 += i.powi(3);
        i += 1.0;
    }
    s2 + s3
}

fn moments_powf(n: f64) -> f64 {
    let (mut s2, mut s3, mut i) = (0.0f64, 0.0f64, 1.0f64);
    while i < n {
        s2 += i.powf(2.0);
        s3 += i.powf(3.0);
        i += 1.0;
    }
    s2 + s3
}
