```rust
fn nearest_to_expr(files: Vec<String>) -> Result<String, String> {
    nearest("/c/src/interp/parse/expr.rs", &files).ok_or_else(|| "no file is nearest".to_string())
}
```

seed nearest {
    make nearest_to_expr(["/c/src/markup/style.rs", "/c/src/interp/parse/mod.rs"]) when "/c/src/interp/parse/mod.rs"
    break nearest_to_expr(["/c/src/interp/parse/mod.rs", "/c/src/interp/parse/other.rs"]) when "/c/src/interp/parse/mod.rs"
}
