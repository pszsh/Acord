```rust
fn written_back(source: &str) -> Result<String, String> {
    match crate::interp::parse_program(source).map_err(|d| d.message)?.as_slice() {
        [Stmt::ExprStmt(e)] => expr(e),
        other => Err(format!("{source}: parsed as {other:?}, not one expression")),
    }
}

fn statement_written_back(source: &str) -> Result<String, String> {
    match crate::interp::parse_program(source).map_err(|d| d.message)?.as_slice() {
        [s] => stmt(s, 0),
        other => Err(format!("{source}: parsed as {other:?}, not one statement")),
    }
}
```

seed expr {
    make written_back("(a | b) & c") when "(a | b) & c"
    break written_back("a | b & c") when "(a | b) & c"
}

seed stmt {
    make statement_written_back("let m = !x && not y;") when "let m = !x && not y;"
    break statement_written_back("let m = !x && not y") when "let m = !x && not y;"

    seed stmt {
        make statement_written_back("let m = x / 2 ^ y;") when "let m = x / 2 xor y;"
        break statement_written_back("let m = x / 2 ^ y") when "let m = x / 2 xor y;"
    }
}

seed stmt {
    let line = "let s = if a { 1 } else if b { -x } else { 3 }"
    make statement_written_back(line) when line
    break statement_written_back("let s = if a {\n    let t = 1\n    t\n} else if b { -x } else { 3 }") when "let s = if a { t } else if b { -x } else { 3 }"
}

seed stmt {
    make statement_written_back("pub enum Color {\n    /// The red one.\n    Red,\n    Green\n}") when "pub enum Color {\n    Red \\\\ The red one. \\\\,\n    Green,\n}"
    break statement_written_back("pub enum Color {\n    /// The red one.\n    Red,\n    Green\n}") when "pub enum Color {\n    Red,\n    Green,\n}"
}
