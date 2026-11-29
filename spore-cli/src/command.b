```rust
fn lto_asked_of_rustc(name: &str, on_llvm: bool) -> Result<Vec<String>, String> {
    let words = words_given_rustc(name, on_llvm)?;
    Ok(words.windows(2).filter(|pair| pair[0] == "-C" && pair[1].starts_with("lto")).map(|pair| pair[1].to_string()).collect())
}

fn mir_level_given_rustc(name: &str, on_llvm: bool) -> Result<Vec<String>, String> {
    let words = words_given_rustc(name, on_llvm)?;
    Ok(words.into_iter().filter(|word| word.starts_with("-Zmir-opt-level")).collect())
}

fn words_given_rustc(name: &str, on_llvm: bool) -> Result<Vec<String>, String> {
    let dir = std::env::temp_dir().join("spore-lto").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[profile.release]\nlto = true\n");
    std::fs::write(dir.join("Cargo.toml"), manifest).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").map_err(|e| e.to_string())?;
    let call = Call { code_generator: crate::call::CodeGenerator::Installed(crate::call::installed_spore()?), ..Call::kept(&dir, &["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"])? };
    let compiler = Compiler { llvm_for: on_llvm.then(|| name.to_string()), ..crate::spore_compiler(&call)? };
    let settings = crate::workspace::Settings { target_dir: Some(dir.join("target")), ..crate::workspace::Settings::spore(call.clone()) };
    let built = crate::workspace::build(crate::workspace::Task::Build, &crate::workspace::Scope::Directory(dir.clone()), &compiler, &settings)
        .map_err(|why| format!("{why}\n{}", call.said()))?;
    let line = built.compiles.iter().find(|line| line.contains(&format!("--crate-name {name} "))).ok_or_else(|| format!("{name} was not compiled"))?;
    Ok(line.split_whitespace().map(str::to_string).collect())
}

fn externs_of_z(written: &[&str]) -> Result<Vec<String>, String> {
    let dir = std::env::temp_dir().join("spore-externs").join(written.join("-"));
    let _ = std::fs::remove_dir_all(&dir);
    let members = ["x", "y", "z"];
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Cargo.toml"), "[workspace]\nmembers = [\"x\", \"y\", \"z\"]\nresolver = \"3\"\n").map_err(|e| e.to_string())?;
    for member in members {
        let deps: String = match member {
            "z" => written.iter().map(|dep| format!("{dep} = {{ path = \"../{dep}\" }}\n")).collect(),
            _ => String::new(),
        };
        std::fs::create_dir_all(dir.join(member).join("src")).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(member).join("Cargo.toml"), format!("[package]\nname = \"{member}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n{deps}")).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(member).join("src/lib.rs"), "").map_err(|e| e.to_string())?;
    }
    let call = Call { code_generator: crate::call::CodeGenerator::Installed(crate::call::installed_spore()?), ..Call::kept(&dir, &["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"])? };
    let compiler = crate::spore_compiler(&call)?;
    let settings = crate::workspace::Settings { target_dir: Some(dir.join("target")), ..crate::workspace::Settings::spore(call.clone()) };
    let built = crate::workspace::build(crate::workspace::Task::Build, &crate::workspace::Scope::Directory(dir.clone()), &compiler, &settings)
        .map_err(|why| format!("{why}\n{}", call.said()))?;
    let line = built.compiles.iter().find(|line| line.contains("--crate-name z ")).ok_or_else(|| "z was not compiled".to_string())?;
    let words: Vec<&str> = line.split_whitespace().collect();
    Ok(words.windows(2).filter(|pair| pair[0] == "--extern").filter_map(|pair| pair[1].split_once('=')).map(|(name, _)| name.to_string()).collect())
}
```

seed Plan::lto_for {
    make lto_asked_of_rustc("lto_cranelift", false) when ["lto=off"]
    break lto_asked_of_rustc("lto_llvm", true) when ["lto=off"]
}

seed Plan::compile as externs_in_name_order {
    make externs_of_z(["y", "x"]) when ["x", "y"]
    break externs_of_z(["y", "x"]) when ["y", "x"]
}

seed Plan::rustflags as rustc_does_not_optimize {
    make mir_level_given_rustc("mir_cranelift", false) when ["-Zmir-opt-level=0"]
    break mir_level_given_rustc("mir_llvm", true) when ["-Zmir-opt-level=0"]
}
