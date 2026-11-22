use std::rc::Rc;

use acord_benchmarks::{Program, Truth, PROGRAMS};
use acord_compile::Decomposer;
use acord_core::interp::limits::Limits;
use acord_core::interp::{parse_program, Interpreter};

const FEW: usize = 100;
const MANY: usize = 1100;
const TRIES: usize = 5;
const WITHIN: f64 = 1.4;

fn instructions() -> u64 {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, (&mut info as *mut libc::rusage_info_v4).cast()) };
    assert_eq!(read, 0, "the process reads its own instructions retired");
    info.ri_instructions
}

fn least(run: &mut dyn FnMut(usize) -> Vec<u8>, calls: usize) -> u64 {
    (0..TRIES)
        .map(|_| {
            let at = instructions();
            run(calls);
            instructions() - at
        })
        .min()
        .expect("every count is tried")
}

fn per_call(mut run: impl FnMut(usize) -> Vec<u8>) -> f64 {
    run(FEW);
    run(MANY);
    let (few, many) = (least(&mut run, FEW), least(&mut run, MANY));
    (many as f64 - few as f64) / (MANY - FEW) as f64
}

fn definitions(cord: &str) -> &str {
    cord.trim_end().rsplit_once('\n').expect("a program ends in its eval line").0
}

fn compiled(program: &Program) -> Interpreter {
    let source = format!("enable f64\nenable i64\n{}\n", definitions(program.cord));
    let jit = Decomposer::build(parse_program(&source).expect("the program parses"), Limits::default()).expect("the program compiles");
    let mut interp = Interpreter::new();
    interp.exec(&source).expect("the program defines");
    interp.set_compiled_dispatch(Rc::new(jit));
    interp
}

fn main() {
    let only: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let mut within = 0;
    let mut counted = 0;
    for program in PROGRAMS.iter().filter(|p| matches!(p.truth, Truth::Dav1d(_))) {
        if !only.is_empty() && !only.iter().any(|o| o == program.name) {
            continue;
        }
        let native = program.natives.iter().find(|(label, _)| *label == "rust scalar").expect("every dav1d program has a scalar Rust").1;
        let mut interp = compiled(program);
        let mut cordial = |calls: usize| {
            let shown = interp.eval(&format!("{}({calls})", program.name)).expect("the program runs").display();
            (program.shape)(&shown, calls)
        };
        assert_eq!(cordial(FEW), native(FEW), "{} answers as the scalar Rust does", program.name);
        let (ours, rust) = (per_call(&mut cordial), per_call(native));
        let ratio = ours / rust;
        counted += 1;
        if ratio <= WITHIN {
            within += 1;
        }
        println!("{:<24} {:>14.0} {:>14.0} {:>8.2}", program.name, ours, rust, ratio);
    }
    println!("{within} of {counted} within {WITHIN} times scalar Rust's instructions a call");
}
