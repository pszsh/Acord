use acord_core::interp::Interpreter;
use std::time::Instant;

const LARGEST_UNIT_RESOLVABLE_FACTORIAL: &str = r#"
fn fact(k) {
    let acc = 1
    let i = 2
    while (i <= k) {
        acc = acc * i
        i = i + 1
    }
    return acc
}
fn largest_exact() {
    let k = 1
    while (k < 30) {
        let f = fact(k)
        if (f + 1 == f) { return k - 1 }
        k = k + 1
    }
    return 0
}
largest_exact()
"#;

const TENTH_SUM_F64: &str = r#"
fn tenths() {
    let s = 0
    let i = 0
    while (i < 10) {
        s = s + 0.1
        i = i + 1
    }
    if (s == 1) { return 1 }
    return 0
}
tenths()
"#;

const TENTH_SUM_EXACT: &str = r#"
enable bignum
fn tenths() {
    let s = 0
    let i = 0
    while (i < 10) {
        s = s + 1/10
        i = i + 1
    }
    if (s == 1) { return 1 }
    return 0
}
tenths()
"#;

const FACT_100_EXACT: &str = r#"
enable bignum
fn fact(k) {
    let acc = 1
    let i = 2
    while (i <= k) {
        acc = acc * i
        i = i + 1
    }
    return acc
}
fact(100)
"#;

const EULER25_EXACT: &str = r#"
enable bignum
fn euler25() {
    let a = 1
    let b = 1
    let idx = 2
    let limit = 10 ^ 999
    while (b < limit) {
        let c = a + b
        a = b
        b = c
        idx = idx + 1
    }
    return idx
}
euler25()
"#;

fn run(src: &str) -> String {
    let mut interp = Interpreter::new();
    match interp.exec(src) {
        Ok(Some(v)) => v.display(),
        Ok(None) => "(void)".into(),
        Err(e) => format!("ERR: {e}"),
    }
}

fn timed(name: &str, src: &str, runs: u32) {
    let mut best = f64::INFINITY;
    let mut out = String::new();
    for _ in 0..runs {
        let t = Instant::now();
        out = run(src);
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    let shown = if out.len() > 40 { format!("{}… ({} digits)", &out[..40], out.len()) } else { out };
    println!("{name:<44} {best:>10.2} ms   -> {shown}");
}

fn main() {
    println!("Cordial precision\n");

    println!("-- default: every number is f64 --");
    println!("{:<44} {}", "largest k where k! + 1 != k!", run(LARGEST_UNIT_RESOLVABLE_FACTORIAL));
    println!("{:<44} {}", "0.1 summed ten times == 1", run(TENTH_SUM_F64));
    println!("{:<44} {}", "literal 2^53 + 1", run("let n = 9007199254740993\nn"));

    println!("\n-- enable bignum: exact tower --");
    println!("{:<44} {}", "1/10 summed ten times == 1", run(TENTH_SUM_EXACT));
    timed("100! exact", FACT_100_EXACT, 3);
    timed("euler 25: first 1000-digit fibonacci", EULER25_EXACT, 3);

    println!("\n-- rust, for reference --");
    println!("{:<44} {}", "f64: 0.1 summed ten times == 1", {
        let mut s = 0.0f64;
        for _ in 0..10 {
            s += 0.1;
        }
        s == 1.0
    });
    let two_53 = std::hint::black_box(9007199254740992.0f64);
    println!("{:<44} {}", "f64: 2^53 + 1 == 2^53", two_53 + 1.0 == two_53);
    println!("{:<44} {}", "i64::MAX", i64::MAX);
}
