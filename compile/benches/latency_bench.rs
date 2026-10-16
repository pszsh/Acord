use acord_compile::Decomposer;
use acord_core::interp::parse_program;
use std::time::Instant;

const PROG_A: &str = r#"
fn work(n) {
    let s = 0
    let i = 0
    while (i < n) {
        s = s + i * 2
        i = i + 1
    }
    return s
}
work(100)
"#;

const PROG_B: &str = r#"
fn work(n) {
    let s = 0
    let i = 0
    while (i < n) {
        s = s + i * 3
        i = i + 1
    }
    return s
}
work(100)
"#;

fn compile_ms(program: &str) -> f64 {
    let t = Instant::now();
    let _ = Decomposer::build(parse_program(program).expect("parse"), acord_core::interp::limits::Limits::default()).expect("build");
    t.elapsed().as_secs_f64() * 1000.0
}

fn best_of(program: &str, runs: u32) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        best = best.min(compile_ms(program));
    }
    best
}

fn main() {
    println!("resident Cranelift in-process compile, one-definition edit\n");

    let cold = compile_ms(PROG_A);
    let warm = best_of(PROG_A, 50);
    let incr = best_of(PROG_B, 50);

    println!("cold (first build)       {cold:>10.4} ms");
    println!("warm (rebuild, best/50)  {warm:>10.4} ms");
    println!("1-def edit (best/50)     {incr:>10.4} ms");
    println!("\nfor comparison, the retired cargo cdylib path was ~145 ms debug / ~277 ms release.");
}
