use acord_compile::Decomposer;
use acord_core::interp::{parse_program, pow_f64, Interpreter};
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

const PALINDROME_ARITH: &str = r#"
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

const EULER4: &str = r#"
fn to_hex(n) {
    let digits = "0123456789abcdef"
    let x = n
    let out = ""
    while (x > 0) {
        let d = x % 16
        out = digits[d] + out
        x = floor(x / 16)
    }
    return out
}
fn reverse_str(s) {
    let out = ""
    let i = len(s) - 1
    while (i >= 0) {
        out = out + s[i]
        i = i - 1
    }
    return out
}
fn largest_hex_palindrome() {
    let best = 0
    let i = 100
    while (i < 1000) {
        let j = i
        while (j < 1000) {
            let p = i * j
            if (p > best) {
                let s = to_hex(p)
                if (s == reverse_str(s)) { best = p }
            }
            j = j + 1
        }
        i = i + 1
    }
    return best
}
largest_hex_palindrome()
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

fn largest_palindrome_str_native() -> i64 {
    let mut best = 0i64;
    for i in 100i64..1000 {
        for j in i..1000 {
            let p = i * j;
            if p > best {
                let s = format!("{p:x}");
                let r: String = s.chars().rev().collect();
                if s == r {
                    best = p;
                }
            }
        }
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
    let mut times: Vec<f64> = Vec::with_capacity(runs as usize);
    let mut result = 0.0;
    for _ in 0..runs {
        let t = Instant::now();
        result = black_box(f());
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let best = times.iter().cloned().fold(f64::INFINITY, f64::min);
    row3(name, times[0], times[1], best, &format!("{result}"));
}

/// the question a JIT has to answer: run the same program over and over with everything switched
/// on, exactly as the editor does, and see which run stops being interpreted. The compile happens
/// off to the side after the first eval, so run 2 is the one that should already be native.
fn converge(name: &str, src: &str, runs: usize) -> f64 {
    let mut jit: Option<Rc<Decomposer>> = None;
    let mut times: Vec<f64> = Vec::with_capacity(runs);
    let mut result = String::new();
    for _ in 0..runs {
        let mut interp = Interpreter::new();
        if let Some(j) = &jit {
            interp.set_compiled_dispatch(j.clone());
        }
        let t = Instant::now();
        let r = interp.exec(src);
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        if jit.is_none() {
            jit = build_jit(src);
        }
        result = match r {
            Ok(Some(v)) => v.display(),
            Ok(None) => "(void)".into(),
            Err(e) => format!("ERR: {e}"),
        };
    }
    let best = times.iter().cloned().fold(f64::INFINITY, f64::min);
    row3(&format!("  {name}"), times[0], times[1], best, &result);
    best
}

/// `^` on an integer exponent lowers to compensated exponentiation by squaring. Truth here is
/// exact: u128 integer powers converted once to f64, compared bit for bit.
fn bench_pow(runs: u32) {
    use std::hint::black_box;
    const EXPS: [u32; 4] = [3, 4, 8, 16];

    let mut inputs: Vec<(f64, u32, f64)> = Vec::new();
    for n in EXPS {
        let mut x = 2u128;
        while x < 200_000 {
            if let Some(p) = x.checked_pow(n) {
                if p < (1u128 << 120) {
                    inputs.push((x as f64, n, p as f64));
                }
            }
            x += 1 + (x / 97);
        }
    }

    let wrong = |f: &dyn Fn(f64, u32) -> f64| -> usize {
        inputs.iter().filter(|(x, n, truth)| f(*x, *n).to_bits() != truth.to_bits()).count()
    };
    let ours_wrong = wrong(&|x, n| pow_f64(x, n as f64));
    let powf_wrong = wrong(&|x, n| x.powf(n as f64));
    let powi_wrong = wrong(&|x, n| x.powi(n as i32));

    let time = |f: &dyn Fn(f64, u32) -> f64| -> (f64, f64, f64) {
        let mut times = Vec::with_capacity(runs as usize);
        for _ in 0..runs {
            // one sweep is ~2k calls, far under timer resolution; repeat until it is measurable
            const SWEEPS: usize = 400;
            let t = Instant::now();
            let mut acc = 0.0f64;
            for _ in 0..SWEEPS {
                for (x, n, _) in &inputs {
                    acc += black_box(f(*x, *n));
                }
            }
            black_box(acc);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let best = times.iter().cloned().fold(f64::INFINITY, f64::min);
        (times[0], times[1], best)
    };

    let cases = inputs.len();
    let calls = cases * 400;
    let (a1, a2, ab) = time(&|x, n| pow_f64(x, n as f64));
    row3("  cordial ^ (compensated)", a1, a2, ab, &format!("{ours_wrong} wrong of {cases}   ({calls} calls timed)"));
    let (b1, b2, bb) = time(&|x, n| x.powf(n as f64));
    row3("  rust f64::powf (libm)", b1, b2, bb, &format!("{powf_wrong} wrong of {cases}"));
    let (c1, c2, cb) = time(&|x, n| x.powi(n as i32));
    row3("  rust f64::powi", c1, c2, cb, &format!("{powi_wrong} wrong of {cases}"));
}

fn build_jit(program: &str) -> Option<Rc<Decomposer>> {
    Decomposer::build(parse_program(program).expect("parse")).ok().map(Rc::new)
}

fn section(title: &str, runs: usize) {
    println!("
-- {title} --");
    println!("{:<34} {:>10} {:>10} {:>12}   result", "", "run 1", "run 2", format!("best of {runs}"));
}

fn row3(name: &str, first: f64, second: f64, best: f64, tail: &str) {
    println!("{name:<34} {first:>7.2} ms {second:>7.2} ms {best:>9.2} ms   {tail}");
}



#[allow(dead_code)]
fn bench_cold(name: &str, src: &str) {
    let t = Instant::now();
    let d = Decomposer::build(parse_program(src).expect("parse")).ok().map(Rc::new);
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
    let t = Instant::now();
    let _ = Decomposer::build(parse_program(src).expect("parse"));
    let first = t.elapsed().as_secs_f64() * 1000.0;
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let t = Instant::now();
        let _ = Decomposer::build(parse_program(src).expect("parse"));
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    row3(name, first, best, best, "(in-process, no cargo)");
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
    let mut times: Vec<f64> = Vec::with_capacity(runs as usize);
    let mut result = 0;
    for _ in 0..runs {
        let t = Instant::now();
        result = black_box(f());
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let best = times.iter().cloned().fold(f64::INFINITY, f64::min);
    row3(name, times[0], times[1], best, &format!("{result}"));
}

fn main() {
    let runs = 200;
    println!("How many runs until Cordial stops being interpreted.");

    section("fib(30)", runs);   // wiki: Memoised-Pure-Functions
    converge("cordial", FIB, runs);
    bench_native("  i64 rust", || fib_native(std::hint::black_box(30)), 3);

    section("count_primes(<50k)", runs);
    converge("cordial", PRIMES, runs);
    bench_native("  i64 rust", count_primes_native, 3);

    section("euler 3: largest prime factor of 600851475143", runs);
    converge("cordial", EULER3, runs);
    bench_native("  i64 rust", || largest_prime_factor_native(std::hint::black_box(600851475143)), 3);

    section("palindrome by digit arithmetic -- NOT euler 4's method", runs);
    converge("cordial", PALINDROME_ARITH, runs);
    bench_native("  i64 rust", largest_palindrome_native, 3);
    bench_native_f64("  f64 rust", largest_palindrome_f64, 3);

    section("euler 4: largest HEX palindrome of two 3-digit numbers, by text", 10);
    converge("cordial", EULER4, 10);
    bench_native("  i64 rust", largest_palindrome_str_native, 10);

    section("euler 7: the 10001st prime", runs);
    converge("cordial", EULER7, runs);
    bench_native("  i64 rust", || nth_prime_native(std::hint::black_box(10001)), 3);

    section("in-process compile time (no cargo)", runs);
    bench_compile("  cordial compile, fib", FIB, 50);
    bench_compile("  cordial compile, collatz", EULER14, 50);

    section("x^n over 4 exponents, correctness against exact integer truth", runs);
    bench_pow(runs as u32);

    section("euler 14: longest collatz chain under 100000", runs);
    converge("cordial", EULER14, runs);
    bench_native("  i64 rust", || longest_collatz_native(std::hint::black_box(100000)), 3);
    bench_native_f64("  f64 rust", || longest_collatz_f64(std::hint::black_box(100000.0)), 3);
    println!("\n  a row in hundredths of a ms is memoised, not computed -- wiki: Memoised-Pure-Functions");
    println!("  x^n is compensated exponentiation by squaring    -- wiki: Compensated-Powers");
}
