use crate::interp::*;

pub(super) fn eval(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    let mut tagged: Vec<(usize, &str, bool)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let is_eval = line.trim().starts_with("/=");
        let is_comment = line.trim().starts_with("//");
        if !is_eval && !is_comment && !line.trim().is_empty() && !line.trim().starts_with('#') {
            tagged.push((i, line, false));
        } else if is_eval {
            tagged.push((i, line, true));
        }
    }
    let results = interpret_document(&tagged);
    results.iter()
        .filter_map(|r| r.value.as_ref().map(|v| v.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn eval_one(input: &str) -> String {
    let mut interp = Interpreter::new();
    match interp.eval_expr_str(input) {
        Ok(v) => v.display(),
        Err(e) => format!("error: {}", e),
    }
}

pub(super) fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

pub(super) fn solve_interp() -> Interpreter {
    let mut i = Interpreter::new();
    i.exec_line("fn square(x) { x * x }").unwrap();
    i
}
