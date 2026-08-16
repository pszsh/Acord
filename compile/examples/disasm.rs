use acord_compile::Decomposer;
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

fn main() {
    let src = match std::env::args().nth(1) {
        Some(path) => std::fs::read_to_string(path).expect("read source"),
        None => COLLATZ.to_string(),
    };
    match Decomposer::disassemble(parse_program(&src).expect("parse")) {
        Ok(text) => print!("{text}"),
        Err(e) => eprintln!("error: {e}"),
    }
}
