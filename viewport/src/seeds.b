```rust
fn read_back(said: &str) -> Vec<String> {
    read(said)
        .into_iter()
        .map(|m| format!("{} {} {:?} {:?} {}:{}", m.line, m.function, m.seed, m.breaking, m.test.display(), m.test_line))
        .collect()
}
```

seed read {
    make read_back("12\tParser::f\tpassing\tnot-passing\t/p/src/lib.b\t3\t6\n") when ["11 Parser::f Passing NotPassing /p/src/lib.b:3"]
    break read_back("12\tParser::f\tpassed\tnot-passing\t/p/src/lib.b\t3\t6\n") when ["11 Parser::f Passing NotPassing /p/src/lib.b:3"]
}
