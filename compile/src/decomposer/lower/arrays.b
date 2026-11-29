```rust
fn read_past(at: &str) -> Result<(Result<String, String>, usize), String> {
    let source = "enable i64\nfn f(xs, at) {\n    return xs[at + 1]\n}";
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let jit = std::rc::Rc::new(crate::decomposer::engine::Decomposer::build(program, acord_core::interp::limits::Limits::default())?);
    let mut compiled = acord_core::interp::Interpreter::new();
    compiled.exec(source).map_err(|d| d.message)?;
    compiled.set_compiled_dispatch(jit.clone());
    compiled.eval("f([1, 2, 3], 1)").map_err(|d| d.message)?;
    let answer = compiled.eval(&format!("f([1, 2, 3], {at})")).map(|v| v.display()).map_err(|d| d.message);
    Ok((answer, acord_core::interp::CompiledDispatch::compiled_types(&*jit, &compiled, "f").len()))
}

fn answer(at: &str) -> Result<String, String> {
    read_past(at)?.0
}

fn builds(at: &str) -> Result<usize, String> {
    Ok(read_past(at)?.1)
}
```

seed crate::decomposer::interval::literal {
    make answer("9223372036854775807") when Err("cannot index array with bigint")
    make builds("9223372036854775807") when 1
    break answer("5") when Err("cannot index array with bigint")
}
