```rust
fn refused_definition(text: &str) -> Result<DocumentResult, String> {
    run_cord(&mut Interpreter::new(), text)
}
```

seed run_cord {
    make refused_definition("fn f() {\n    let a = = 1\n}\n/= f()") when Err("line 2: unexpected token: `=`")
    break refused_definition("fn f() { let a = = 1\n}\n/= f()") when Err("line 2: unexpected token: `=`")
}
