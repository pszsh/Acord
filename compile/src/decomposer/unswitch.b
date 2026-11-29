```rust
fn tests_in_the_loop(test: &str) -> Result<usize, String> {
    let source = format!(
        "fn walk(n, flag) {{\n    let s = 0\n    let i = 0\n    let going = 1\n    while (going == 1) {{\n        if ({test}) {{ s = s + i }}\n        i = i + 1\n        if (i >= n) {{ going = 0 }}\n    }}\n    return s\n}}\n"
    );
    let mut program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    split_invariant_tests(&mut program);
    let Some(Stmt::FnDef { body, .. }) = program.first() else { return Err("walk is defined first".to_string()) };
    let wanted = acord_core::interp::parse_program(&format!("fn probe(flag, i) {{\n    if ({test}) {{ return 1 }}\n    return 0\n}}\n")).map_err(|d| d.message)?;
    let Some(Stmt::FnDef { body: probe, .. }) = wanted.first() else { return Err("the probe is defined".to_string()) };
    let Some(Stmt::IfElse(wanted, ..)) = probe.first() else { return Err("the probe tests first".to_string()) };
    let wanted = format!("{wanted:?}");
    fn tests(stmts: &[Stmt], inside: bool, wanted: &str) -> usize {
        stmts
            .iter()
            .map(|s| match s {
                Stmt::While(_, body) => tests(body, true, wanted),
                Stmt::IfElse(c, then, other) => {
                    usize::from(inside && format!("{c:?}") == wanted) + tests(then, inside, wanted) + other.as_deref().map_or(0, |o| tests(o, inside, wanted))
                }
                _ => 0,
            })
            .sum()
    }
    Ok(tests(body, false, &wanted))
}
```

seed split_invariant_tests {
    make tests_in_the_loop("flag == 1") when 0
    break tests_in_the_loop("i == 1") when 0
}
