seed Call::in_full as full {
    let made = |source: &str| Call { args: vec!["--edition=cordial".to_string(), source.to_string()], cwd: PathBuf::from("note"), env: Vec::new() }
    make full(&made("src/./main.rs"), "src/main.rs").args[1].starts_with("note")
    break full(&made("src/other.rs"), "src/main.rs").args[1].starts_with("note")
}
