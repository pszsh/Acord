use std::hint::black_box;
use std::rc::Rc;

use acord_benchmarks::{Program, PROGRAMS};
use acord_compile::Decomposer;
use acord_core::interp::limits::Limits;
use acord_core::interp::{parse_program, Interpreter};

const FEW: usize = 100;
const MANY: usize = 1100;
const SETTLING: usize = 200;

fn instructions() -> u64 {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, (&mut info as *mut libc::rusage_info_v4).cast()) };
    assert_eq!(read, 0, "the process reads its own instructions retired");
    info.ri_instructions
}

fn per_call(run: &mut dyn FnMut(usize)) -> f64 {
    let mut least = |calls: usize| {
        (0..5)
            .map(|_| {
                let at = instructions();
                run(calls);
                instructions() - at
            })
            .min()
            .expect("every count is tried")
    };
    least(FEW);
    let (few, many) = (least(FEW), least(MANY));
    (many as f64 - few as f64) / (MANY - FEW) as f64
}

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn steps_begin() {
    black_box(());
}

fn definitions(cord: &str) -> &str {
    cord.trim_end().rsplit_once('\n').expect("a program ends in its eval line").0
}

fn compiled(program: &Program, passes: Option<&str>) -> Interpreter {
    let source = format!("enable f64\nenable i64\n{}\n", definitions(program.cord));
    let stmts = parse_program(&source).expect("the program parses");
    let jit = match passes {
        Some(dir) => Decomposer::build_recording_passes(stmts, Limits::default(), dir.into()),
        None => Decomposer::build(stmts, Limits::default()),
    }
    .expect("the program compiles");
    let mut interp = Interpreter::new();
    interp.exec(&source).expect("the program defines");
    interp.set_compiled_dispatch(Rc::new(jit));
    interp
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let usage = "steps count <program>: instructions a call, scalar Rust then Cordial\nsteps run <program> <rust|cordial> <calls>: one run of one side, settled first\nsteps passes <program> <directory>: each function compiled while settling, after every pass that changed it";
    let (mode, name) = match args.as_slice() {
        [mode, name, ..] => (*mode, *name),
        _ => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    };
    let program = PROGRAMS.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no program named {name}"));
    let native = program.natives.iter().find(|(label, _)| *label == "rust scalar").expect("every program has a scalar Rust").1;
    let passes = match args.as_slice() {
        ["passes", _, dir] => Some(*dir),
        _ => None,
    };
    let mut interp = compiled(program, passes);
    let mut cordial = |calls: usize| {
        black_box(interp.eval(&format!("{}({calls})", program.name)).expect("the program runs"));
    };
    match (mode, &args[2..]) {
        ("count", []) => {
            let rust = per_call(&mut |calls| {
                black_box(native(black_box(calls)));
            });
            let ours = per_call(&mut cordial);
            println!("{rust:.1} {ours:.1}");
        }
        ("run", ["rust", calls]) => {
            native(SETTLING);
            steps_begin();
            black_box(native(calls.parse().expect("a count of calls is a whole number")));
        }
        ("run", ["cordial", calls]) => {
            cordial(SETTLING);
            cordial(SETTLING);
            steps_begin();
            cordial(calls.parse().expect("a count of calls is a whole number"));
        }
        ("passes", [_]) => {
            cordial(SETTLING);
            cordial(SETTLING);
        }
        _ => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    }
}
