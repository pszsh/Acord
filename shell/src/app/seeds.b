```rust
fn shown_under(seed: &str, from: usize, to: usize) -> Vec<String> {
    let test = std::env::temp_dir().join(format!("acord-inline-{}-{from}.b", std::process::id()));
    let _ = std::fs::write(&test, "seed f {\n    make f() when 1\n    break f() when 2\n}\n");
    let marks = acord_viewport::seeds::read(&format!("3\tf\t{seed}\tabsent\t{}\t{from}\t{to}\n", test.display()));
    let shown = inline_tests(&marks).into_iter().map(|(line, text)| format!("{line}: {text}")).collect();
    let _ = std::fs::remove_file(&test);
    shown
}
```

seed inline_tests {
    make shown_under("passing", 1, 4) when ["2: seed f {\n    make f() when 1\n    break f() when 2\n}"]
    break shown_under("absent", 1, 4) when ["2: seed f {\n    make f() when 1\n    break f() when 2\n}"]

    seed inline_tests {
        make shown_under("not-passing", 2, 3) when ["2:     make f() when 1\n    break f() when 2"]
        break shown_under("not-passing", 2, 2) when ["2:     make f() when 1\n    break f() when 2"]
    }
}
