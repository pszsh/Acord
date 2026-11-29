```rust
fn refused_for(joined: &str, checks: &str) -> Result<Vec<String>, String> {
    let root = std::env::temp_dir().join(format!("sapling-connecting-{}-{}", std::process::id(), checks.len() + joined.len()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).map_err(|e| e.to_string())?;
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"painted\"\nversion = \"0.1.0\"\nedition = \"2024\"\n").map_err(|e| e.to_string())?;
    std::fs::write(
        root.join("src/lib.rs"),
        "pub fn shade(x: i64) -> i64 {\n    x + 1\n}\n\npub fn tint(x: i64) -> i64 {\n    x * 2\n}\n\npub fn paint(x: i64) -> i64 {\n    shade(x) + tint(x)\n}\n",
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(root.join("src/lib.b"), format!("branch [{joined}] as [s, t] {{\n{checks}}}\n")).map_err(|e| e.to_string())?;
    let files = crate::read_rust_files(&[root.display().to_string().as_str()]);
    let refused = files.and_then(|files| Ok(refusals(&crate::growing::plant(&root, &files, None)?, &crate::Surface::scan(&files)?)));
    let _ = std::fs::remove_dir_all(&root);
    Ok(refused?.iter().map(|refusal| refusal.lines().last().unwrap_or_default().to_string()).collect())
}

fn through_paint() -> String {
    "    make paint(1) when 4\n    break paint(2) when 4\n    break paint(3) when 4\n".to_string()
}

fn side_by_side() -> String {
    "    make s(1) + t(1) when 4\n    break s(2) when 4\n    break t(2) when 4\n".to_string()
}
```

seed refusals {
    make refused_for("shade, tint", through_paint()) when []
    break refused_for("shade, tint", side_by_side()) when []

    seed refusals {
        make refused_for("shade, tint", side_by_side()) when ["line 2: the claim calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
        break refused_for("shade, tint", through_paint()) when ["line 2: the claim calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
    }

    seed refusals {
        make refused_for("shade, tint", "    make paint(1) when 4\n    break paint(2) when 4\n    break s(2) when 4\n") when ["line 4: a breaking case calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
        break refused_for("shade, tint", through_paint()) when ["line 4: a breaking case calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
    }

    seed refusals {
        make refused_for("shade, shade", through_paint()) when ["everything it joins roots in `shade`, so there is nothing between them to connect"]
        break refused_for("shade, tint", through_paint()) when ["everything it joins roots in `shade`, so there is nothing between them to connect"]
    }
}
