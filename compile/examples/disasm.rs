use acord_compile::Decomposer;
use acord_core::interp::limits::Limits;
use acord_core::interp::parse_program;

const COLLATZ: &str = r#"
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
collatz_len(27)
"#;

fn limit(arg: Option<String>) -> Option<u64> {
    arg.map(|n| n.parse().expect("a limit is a whole number"))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let src = match args.next() {
        Some(path) => std::fs::read_to_string(path).expect("read source"),
        None => COLLATZ.to_string(),
    };
    let limits = Limits {
        call_depth: limit(args.next()).map(|n| n as u32),
        iterations: limit(args.next()).map(|n| n as usize),
        number_digits: None,
    };
    match Decomposer::disassemble(parse_program(&src).expect("parse"), limits) {
        Ok(text) => print!("{text}"),
        Err(e) => eprintln!("error: {e}"),
    }
}
