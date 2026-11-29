```rust
fn defined_in(text: &str) -> Result<Vec<String>, String> {
    Ok(defined(text)?.into_iter().map(|d| format!("{} {}", d.line, d.seeded_as())).collect())
}

fn rows_for(verdict: &str, tests: &str) -> Result<Vec<String>, String> {
    let root = std::env::temp_dir().join(format!("sapling-marks-{}-{}", std::process::id(), verdict.len() + tests.len()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(root.join(crate::paths::STAGE)).map_err(|e| e.to_string())?;
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"marked\"\nversion = \"0.1.0\"\nedition = \"2024\"\n").map_err(|e| e.to_string())?;
    std::fs::write(root.join("src/lib.rs"), "pub fn half(n: i64) -> i64 { n / 2 }\n\npub fn twice(n: i64) -> i64 { n * 2 }\n").map_err(|e| e.to_string())?;
    std::fs::write(root.join("src/lib.b"), tests).map_err(|e| e.to_string())?;
    std::fs::write(root.join(crate::paths::STAGE).join(crate::session::VERDICTS), format!("src/lib.b:1 half\t{verdict}\n")).map_err(|e| e.to_string())?;
    let rows = marks(&root, &root.join("src/lib.rs"));
    let _ = std::fs::remove_dir_all(&root);
    Ok(rows?.into_iter().map(|m| format!("{} {} {} {} {}", m.line, m.function, m.seed.word(), m.breaking.word(), m.test_line)).collect())
}

fn halves() -> String {
    "seed half {\n    make half(7) when 3\n    break half(8) when 3\n}\n".to_string()
}
```

seed defined {
    make defined_in("fn a() {}\n\nimpl Bag {\n    fn total(&self) {}\n}\n") when ["1 a", "4 Bag::total"]
    break defined_in("fn a() {}\n\nimpl Bag {}\n\nfn total(&self) {}\n") when ["1 a", "4 Bag::total"]
}

seed marks {
    make rows_for("passed", halves()) when ["1 half passing passing 1", "3 twice absent absent 6"]
    break rows_for("rejected", halves()) when ["1 half passing passing 1", "3 twice absent absent 6"]

    seed marks {
        make rows_for("failed", halves()) when ["1 half not-passing not-passing 1", "3 twice absent absent 6"]
        break rows_for("failed", "seed half {\n    make half(7) when 3\n}\n") when ["1 half not-passing not-passing 1", "3 twice absent absent 6"]
    }
}
