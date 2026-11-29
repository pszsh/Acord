```rust
fn kept_for(config: &str) -> Result<String, String> {
    let root = std::env::temp_dir().join(format!("sapling-kept-{}-{}", std::process::id(), config.len()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(root.join(STAGE)).map_err(|e| e.to_string())?;
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"kept\"\nversion = \"0.1.0\"\nedition = \"2024\"\n").map_err(|e| e.to_string())?;
    std::fs::write(root.join("src/lib.rs"), "pub fn f() {}\n").map_err(|e| e.to_string())?;
    std::fs::write(root.join(STAGE).join(CONFIG), format!("tests = \"{config}\"\n")).map_err(|e| e.to_string())?;
    let kept = tests_for(&root, &root.join("src/lib.rs"));
    let shown = kept.strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_else(|_| kept.display().to_string());
    let _ = std::fs::remove_dir_all(&root);
    Ok(shown)
}
```

seed tests_for {
    make kept_for(".sapling") when ".sapling/src/lib.b"
    break kept_for("beside") when ".sapling/src/lib.b"
}
