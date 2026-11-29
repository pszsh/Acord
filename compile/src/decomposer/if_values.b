```rust
use std::rc::Rc;
use acord_core::interp::limits::Limits;
use acord_core::interp::{parse_program, CompiledDispatch, Interpreter};

type Answers = (Vec<String>, Vec<String>, Vec<(Option<String>, String)>);

fn answered(source: &str) -> Result<Answers, String> {
    let jit = Rc::new(crate::decomposer::engine::Decomposer::build(parse_program(source).map_err(|d| d.message)?, Limits::default())?);
    let mut compiled = Interpreter::new();
    compiled.exec(source).map_err(|d| d.message)?;
    compiled.set_compiled_dispatch(jit.clone());
    let mut interpreted = Interpreter::new();
    interpreted.exec(source).map_err(|d| d.message)?;
    let mut by_jit = Vec::new();
    let mut by_interpreter = Vec::new();
    for x in ["-3", "0", "4"] {
        by_jit.push(compiled.eval(&format!("sign({x})")).map_err(|d| d.message)?.display());
        by_interpreter.push(interpreted.eval(&format!("sign({x})")).map_err(|d| d.message)?.display());
    }
    let types = jit.compiled_types(&compiled, "sign").into_iter().map(|t| (t.vars.get("s").cloned(), t.returns)).collect();
    Ok((by_jit, by_interpreter, types))
}

const CHAINED: &str = "fn sign(x) {
    let s = if (x < 0) { -1 } else if (x == 0) { 0 } else { 1 }
    return s * 10
}";
const INSIDE: &str = "fn sign(x) {
    let s = 10 * if (x < 0) { -1 } else if (x == 0) { 0 } else { 1 }
    return s
}";

fn source(inside_an_operand: bool) -> &'static str {
    if inside_an_operand { INSIDE } else { CHAINED }
}

fn by_jit(inside_an_operand: bool) -> Result<Vec<String>, String> {
    Ok(answered(source(inside_an_operand))?.0)
}

fn by_interpreter(inside_an_operand: bool) -> Result<Vec<String>, String> {
    Ok(answered(source(inside_an_operand))?.1)
}

fn compiled_types(inside_an_operand: bool) -> Result<Vec<String>, String> {
    Ok(answered(source(inside_an_operand))?.2.into_iter().map(|(s, returns)| format!("s {}, returns {returns}", s.unwrap_or_else(|| "unknown".to_string()))).collect())
}
```

seed as_statements {
    make by_jit(false) when ["-10", "0", "10"]
    make by_interpreter(false) when ["-10", "0", "10"]
    make compiled_types(false) when ["s a64, returns a64"]
    break compiled_types(true) when ["s a64, returns a64"]
}
