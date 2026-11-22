use acord_benchmarks::PROGRAMS;
use acord_compile::{check_facts, Decomposer};
use acord_core::interp::limits::Limits;
use acord_core::interp::parse_program;

fn definitions(cord: &str) -> &str {
    cord.trim_end().rsplit_once('\n').expect("a program ends in its eval line").0
}

fn main() {
    check_facts(true);
    let only: Vec<String> = std::env::args().skip(1).collect();
    if let Some(path) = only.first().filter(|p| p.ends_with(".cord")) {
        let source = std::fs::read_to_string(path).expect("the program reads");
        let started = std::time::Instant::now();
        let built = Decomposer::build(parse_program(&source).expect("the program parses"), Limits::default());
        println!("{path}: {:?} in {:.2}s", built.err(), started.elapsed().as_secs_f64());
        return;
    }
    let mut refused = 0;
    for program in PROGRAMS.iter().filter(|p| only.is_empty() || only.iter().any(|o| o == p.name)) {
        let source = format!("enable f64\nenable i64\n{}\n", definitions(program.cord));
        let started = std::time::Instant::now();
        let built = Decomposer::build(parse_program(&source).expect("the program parses"), Limits::default());
        let took = started.elapsed().as_secs_f64();
        match built {
            Ok(_) => println!("{:<24} builds  {took:>6.2}s", program.name),
            Err(why) => {
                refused += 1;
                println!("{:<24} REFUSED {took:>6.2}s  {why}", program.name);
            }
        }
    }
    println!("{refused} refused");
}
