```rust
fn signed(reversed: bool) -> Result<String, String> {
    let source = format!("let p = {{value: {reversed}}}\nlet su = if (p.value) {{\n    let k = 2\n    -1\n}} else {{ 1 }}\nsu * 10");
    let mut interp = Interpreter::new();
    let last = interp.exec(&source).map_err(|d| d.message)?;
    last.map(|v| v.display()).ok_or_else(|| format!("{source}: left no value"))
}

fn static_call_answered(named: &str) -> Result<String, String> {
    let mut interp = Interpreter::new();
    interp.register_builtin(named, |_, args| Ok(Value::Number(args.len() as f64 + 6.0)));
    interp.eval("Bag::new(1)").map(|v| v.display()).map_err(|d| d.message)
}
```

seed Interpreter::exec_branch {
    make signed(true) when "-10"
    break signed(false) when "-10"
}

seed Interpreter::eval_expr {
    make static_call_answered("Bag::new") when "7"
    break static_call_answered("new") when "7"
}
