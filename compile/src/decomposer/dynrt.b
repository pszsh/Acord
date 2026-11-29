```rust
const PACKED: &str = "fn packed(x) {\n    return ((x >> 3) & 255) xor (x << 2)\n}";

fn compiled_call(program: &str, name: &str, x: f64) -> Result<String, String> {
    let parsed = acord_core::interp::parse_program(program).map_err(|d| d.message)?;
    let jit = crate::decomposer::engine::Decomposer::build(parsed, acord_core::interp::limits::Limits::default())?;
    let mut interp = Interpreter::new();
    interp.exec(program).map_err(|d| d.message)?;
    match acord_core::interp::CompiledDispatch::call(&jit, &mut interp, 0, name, &[Value::Number(x)]) {
        Some(ran) => ran.map(|v| v.display()),
        None => Err(format!("{name} was not compiled")),
    }
}

fn packed_compiled(x: f64) -> Result<String, String> {
    compiled_call(PACKED, "packed", x)
}

fn flipped_compiled(ending: &str) -> Result<String, String> {
    compiled_call(&format!("fn flipped(x) {{\n    let m = !x{ending}\n    return m\n}}"), "flipped", 5.0)
}
```

seed op_code {
    make flipped_compiled(";") when "-6"
    break flipped_compiled("") when "-6"
}

seed op_code {
    make packed_compiled(-1000) when "-3869"
    break packed_compiled(-1000.5) when "-3869"
}
