```rust
fn ran_from(release: bool, name: &str) -> Result<String, String> {
    let dir = std::env::temp_dir().join("spore-as-cargo").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Cargo.toml"), format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/main.rs"), "fn main() {\n    println!(\"placed\");\n}\n").map_err(|e| e.to_string())?;
    let call = Call { code_generator: crate::call::CodeGenerator::Installed(crate::call::installed_spore()?), ..Call::kept(&dir, &["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"])? };
    let args: Vec<String> = if release { vec!["--release".to_string()] } else { Vec::new() };
    cargo_build(&args, &call).map_err(|why| format!("{why}\n{}", call.said()))?;
    let program = dir.join("target").join("release").join(name);
    let out = std::process::Command::new(&program).output().map_err(|e| format!("{}: {e}", program.display()))?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
```

seed cargo_build {
    make ran_from(true, "placed_release") when "placed\n"
    break ran_from(false, "placed_debug") when "placed\n"
}
