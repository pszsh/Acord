```rust
fn plot(name: &str, alias: &str) -> Result<(PathBuf, PathBuf), String> {
    let parent = std::env::temp_dir().join("spore-aliases").join(name);
    let _ = std::fs::remove_dir_all(&parent);
    let child = parent.join("child");
    let write = |path: PathBuf, text: &str| -> Result<(), String> {
        std::fs::create_dir_all(path.parent().ok_or("a scratch file has a folder")?).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    write(parent.join(".cargo/config.toml"), &format!("[alias]\nxtask = \"{alias}\"\n"))?;
    write(parent.join("home/.keep"), "")?;
    write(child.join("Cargo.toml"), "[package]\nname = \"child\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")?;
    write(child.join("src/main.rs"), "fn main() {}\n")?;
    Ok((parent, child))
}

fn handed_on(name: &str, alias: &str) -> Result<(Vec<String>, PathBuf), String> {
    let (parent, child) = plot(name, alias)?;
    let call = Call { here: child, ..Call::terminal()? };
    match found("install", &["sdr".to_string()], &call, &parent.join("home"))? {
        Found::Alias(alias, args) => Ok((alias.expanded(&args), alias.base.strip_prefix(&parent).map_err(|e| e.to_string())?.to_path_buf())),
        Found::Bash(_) => Err("a script ran".to_string()),
    }
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

fn run_scope(args: &str) -> Result<(crate::Input, Vec<String>), String> {
    let named = crate::named("run", &words(args), "Cord, directory, package or crate")?;
    let input = crate::named_input(&named, Path::new("/child"), Some(Path::new("/parent")), "run", "Cord, directory, package or crate")?;
    Ok((input, named.program_args))
}

fn handed_words(name: &str, alias: &str) -> Result<Vec<String>, String> {
    Ok(handed_on(name, alias)?.0)
}

fn handed_base(name: &str, alias: &str) -> Result<String, String> {
    Ok(handed_on(name, alias)?.1.display().to_string())
}

fn scope_of(args: &str) -> Result<String, String> {
    Ok(format!("{:?}", run_scope(args)?.0))
}

fn program_args(args: &str) -> Result<Vec<String>, String> {
    Ok(run_scope(args)?.1)
}
```

seed found {
    make handed_words("runner", "run --release --package xtask --") when ["run", "--release", "--package", "xtask", "--", "install", "sdr"]
    make handed_base("runner", "run --release --package xtask --") when ""
    break handed_words("no-runner", "run --release --package xtask") when ["run", "--release", "--package", "xtask", "--", "install", "sdr"]
}

seed crate::named_input {
    make scope_of("--release --package xtask -- install sdr") when "Scope(Package { at: \"/parent\", names: [\"xtask\"] })"
    make program_args("--release --package xtask -- install sdr") when ["install", "sdr"]
    break scope_of("--profile dev --package xtask -- install sdr") when "Scope(Package { at: \"/parent\", names: [\"xtask\"] })"
}
