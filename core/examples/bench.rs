use acord_core::interp::Interpreter;
use std::time::Instant;

const FIB: &str = r#"
fn fib(n) {
    if (n < 2) { return n }
    return fib(n - 1) + fib(n - 2)
}
fib(30)
"#;

const LOOP_SUM: &str = r#"
let s = 0
let i = 0
while (i < 1000000) {
    s = s + i
    i = i + 1
}
s
"#;

const NESTED: &str = r#"
let c = 0
let i = 0
while (i < 1500) {
    let j = 0
    while (j < 1500) {
        c = c + 1
        j = j + 1
    }
    i = i + 1
}
c
"#;

const PI: &str = r#"
let pi4 = 0
let k = 0
let sign = 1
while (k < 1000000) {
    pi4 = pi4 + sign / (2 * k + 1)
    sign = -sign
    k = k + 1
}
pi4 * 4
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

fn bench(name: &str, src: &str, runs: u32) {
    let mut best = f64::INFINITY;
    let mut result = String::new();
    for _ in 0..runs {
        let mut interp = Interpreter::new();
        let t = Instant::now();
        let r = interp.exec(src);
        let dt = t.elapsed().as_secs_f64() * 1000.0;
        if dt < best {
            best = dt;
        }
        result = match r {
            Ok(Some(v)) => v.display(),
            Ok(None) => "(void)".to_string(),
            Err(e) => format!("ERR: {}", e),
        };
    }
    println!("{:<22} {:>12.2} ms   -> {}", name, best, result);
}

fn main() {
    let runs = 3;
    println!("Cordial (acord-core, release opt-level 3) — best of {}", runs);
    bench("fib(30)", FIB, runs);
    bench("loop_sum(1e6)", LOOP_SUM, runs);
    bench("nested(1500^2)", NESTED, runs);
    bench("leibniz_pi(1e6)", PI, runs);
    bench("count_primes(<50k)", PRIMES, runs);
}
