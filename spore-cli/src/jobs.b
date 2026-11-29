```rust
fn first_line_of_an_announced_build(name: &str, built_before: bool) -> Result<String, String> {
    let dir = std::env::temp_dir().join("spore-announced").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Cargo.toml"), format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").map_err(|e| e.to_string())?;
    let call = crate::call::Call::kept(&dir, &["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"])?;
    let compiler = crate::plain_compiler(&call)?;
    let settings = crate::workspace::Settings { announced: Some("the build is announced"), target_dir: Some(dir.join("target")), ..crate::workspace::Settings::spore(call.clone()) };
    let scope = crate::workspace::Scope::Directory(dir.clone());
    if built_before {
        crate::workspace::build(crate::workspace::Task::Build, &scope, &compiler, &settings)?;
        call.said();
    }
    crate::workspace::build(crate::workspace::Task::Build, &scope, &compiler, &settings)?;
    let said = call.said();
    let first = said.lines().find(|line| *line == "the build is announced" || line.trim_start().starts_with("Compiling"));
    Ok(first.unwrap_or_default().to_string())
}
```

seed execute {
    make first_line_of_an_announced_build("announced_first", false) when "the build is announced"
    break first_line_of_an_announced_build("announced_again", true) when "the build is announced"
}
