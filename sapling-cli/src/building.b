```rust
fn declared_in(text: &str) -> Result<Vec<String>, String> {
    let stage = std::env::temp_dir().join(format!("sapling-declared-{}-{}", std::process::id(), text.len()));
    std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
    std::fs::write(stage.join(DECLARED), text).map_err(|e| e.to_string())?;
    let said = declared(&stage);
    let _ = std::fs::remove_dir_all(&stage);
    said
}
```

seed declared {
    make declared_in("spore build --features fast") when ["--features", "fast"]
    break declared_in("cargo build --features fast") when ["--features", "fast"]
}
