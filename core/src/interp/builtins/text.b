```rust
fn printed(program: &str, expr: &str) -> Result<String, String> {
    let mut interp = Interpreter::new();
    interp.exec(program).map_err(|d| d.message)?;
    interp.eval(expr).map(|v| v.display()).map_err(|d| d.message)
}
```

seed try_call {
    make printed("", "println!(\"total: {}\", 2 + 3)") when "total: 5"
    break printed("", "println!(\"total: {}\", 2 + 4)") when "total: 5"
}

seed try_call {
    make printed("", "format!(\"{} + {} = {}\", 1, 2, 3)") when "1 + 2 = 3"
    break printed("", "format!(\"{} + {}\", 1, 2)") when "1 + 2 = 3"
}

seed try_call {
    make printed("", "format!(\"{}\", 1.5)") when "1.5"
    break printed("", "format!(\"{}\", 2.5)") when "1.5"
}

seed try_call {
    make printed("", "format!(\"{:?}\", \"hi\")") when "\"hi\""
    break printed("", "format!(\"{}\", \"hi\")") when "\"hi\""
}

seed try_call {
    make printed("", "format!(\"{1} {0}\", 1, 2)") when "2 1"
    break printed("", "format!(\"{0} {1}\", 1, 2)") when "2 1"
}

seed try_call {
    make printed("", "format!(\"{0} {}\", 1)") when "1 1"
    break printed("", "format!(\"{0} {}\", 1)") when "1 2"
}

seed try_call {
    make printed("", "format!(\"{{}}\")") when "{}"
    break printed("", "format!(\"{{\")") when "{}"
}

seed try_call {
    make printed("let total = 7", "format!(\"sum: {}\", total)") when "sum: 7"
    break printed("let total = 8", "format!(\"sum: {}\", total)") when "sum: 7"
}

seed try_call {
    make printed("", "println!(\"[{}]\", format!(\"{}-{}\", 1, 2))") when "[1-2]"
    break printed("", "println!(\"[{}]\", format!(\"{}-{}\", 1, 2))") when "[-]"
}

seed try_call {
    make printed("", "format!(\"{} {}\", 1)") when Err("format!: no argument 1 for `{}`")
    break printed("", "format!(\"{} {}\", 1, 2)") when Err("format!: no argument 1 for `{}`")
}

seed try_call {
    make printed("", "format!(\"none\", 1)") when Err("format!: the format string never uses argument 1")
    break printed("", "format!(\"{}\", 1)") when Err("format!: the format string never uses argument 1")
}

seed try_call {
    make printed("", "format!(\"{:x}\", 1)") when Err("format!: `{:x}` has an unsupported format spec")
    break printed("", "format!(\"{:?}\", 1)") when Err("format!: `{:x}` has an unsupported format spec")
}

seed try_call {
    make printed("", "println!()") when Err("println! needs a format string")
    break printed("", "println!(\"\")") when Err("println! needs a format string")
}

seed try_call {
    make printed("", "format!(1)") when Err("format! needs a format string, not 1")
    break printed("", "format!(\"{}\", 1)") when Err("format! needs a format string, not 1")
}
