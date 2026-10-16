use acord_benchmarks::{summary, PROGRAMS};
use acord_compile::Decomposer;
use acord_core::interp::{parse_program, pow_f64, Interpreter};
use std::rc::Rc;
use std::time::Instant;

fn program(cord: &str) -> String {
    let (body, last) = cord.trim_end().rsplit_once('\n').expect("a program ends in its eval line");
    let call = last.strip_prefix("/= ").expect("the last line of a program is its eval line");
    format!("{body}\n{call}\n")
}

const FIB_WALK: &str = r#"
fn fib(n) {
    let a = 0
    let b = 1
    let i = 0
    while (i < n) {
        let t = a + b
        a = b
        b = t
        i = i + 1
    }
    return a
}
fib($N)
"#;

const FIB_BITS: &str = r#"
fn fib(n) {
    let a = 0
    let b = 1
    let bit = 1
    while (bit * 2 <= n) { bit = bit * 2 }
    while (bit >= 1) {
        let c = a * (2 * b - a)
        let d = a * a + b * b
        if (floor(n / bit) % 2 == 0) {
            a = c
            b = d
        } else {
            a = d
            b = c + d
        }
        bit = floor(bit / 2)
    }
    return a
}
fib($N)
"#;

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
            Ok(Some(v)) => summary(v.display().as_bytes()),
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
            if let Some(p) = x.checked_pow(n) && p < (1u128 << 120) {
                inputs.push((x as f64, n, p as f64));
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
    Decomposer::build(parse_program(program).expect("parse"), acord_core::interp::limits::Limits::default()).ok().map(Rc::new)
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
    let d = Decomposer::build(parse_program(src).expect("parse"), acord_core::interp::limits::Limits::default()).ok().map(Rc::new);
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
    let _ = Decomposer::build(parse_program(src).expect("parse"), acord_core::interp::limits::Limits::default());
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let t = Instant::now();
        let _ = Decomposer::build(parse_program(src).expect("parse"), acord_core::interp::limits::Limits::default());
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    println!("{:>57} {best:>7.2} ms", format!("{name} build time"));
}

fn build_rule() {
    println!("\n{}", "-".repeat(68));
}

fn both(name: &str, cord: &str, runs: usize) {
    let src = program(cord);
    converge(&format!("{name}, enable i64"), &src, runs);
    converge(&format!("{name}, enable f64"), &format!("enable f64\n{src}"), runs);
}

fn main() {
    let runs = 200;
    println!("How many runs until Cordial stops being interpreted.");

    for p in &PROGRAMS {
        section(&p.heading(), runs);
        both("cordial", &p.at_size(), runs);
    }

    for n in ["30", "300", "1400"] {
        section(&format!("fib({n}): stepping n times against walking the bits of n"), runs);
        converge("cordial, one step at a time", &FIB_WALK.replace("$N", n), runs);
        converge("cordial, by the bits of n", &FIB_BITS.replace("$N", n), runs);
    }

    section("x^n over 4 exponents, correctness against exact integer truth", runs);
    bench_pow(runs as u32);

    build_rule();
    for p in &PROGRAMS {
        bench_compile(p.name, &program(&p.at_size()), 50);
    }

    println!("\n  Rust, CPython, PyPy and Node on these programs, and every way Acord runs them: the modes bench in acord-viewport");
    println!("  x^n is compensated exponentiation by squaring    -- wiki: Compensated-Powers");
}
