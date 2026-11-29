```rust
fn source(text: &str) -> SourceFile {
    SourceFile { module: "/plot/src/fonts.rs".to_string(), text: text.to_string(), publishable: true }
}

const TESTED: &str = "fn helper() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn second_in_name() {}\n    #[test]\n    fn first_in_name() {}\n}\n";

const RAN: &str = "running 3 tests\ntest fonts::tests::a ... ok\ntest fonts::tests::b ... FAILED\ntest fonts::tests::c ... ignored, slow\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored\n";

fn artifact(name: &str, test: bool) -> String {
    format!(
        r#"{{"reason":"compiler-artifact","manifest_path":"/plot/Cargo.toml","target":{{"name":"{name}","src_path":"/plot/src/main.rs"}},"profile":{{"test":{test}}},"executable":"/plot/target/debug/{name}"}}"#
    )
}

fn found_in(marked: bool) -> Vec<String> {
    let text = if marked { TESTED.to_string() } else { TESTED.replace("#[test]\n", "") };
    in_file(&source(&text), "plot", Path::new("/plot")).into_iter().map(|s| format!("{}:{}", s.path, s.line)).collect()
}

fn read_from(doc_tests: bool) -> Vec<String> {
    let said = if doc_tests { RAN.replace("test fonts::tests::", "test src/fonts.rs - ") } else { RAN.to_string() };
    outcomes(&said).into_iter().map(|(name, outcome)| format!("{name} {outcome:?}")).collect()
}

fn held_by(named: &str) -> Result<Vec<bool>, String> {
    let packages: BTreeMap<String, PathBuf> = [("acord-viewport".to_string(), PathBuf::from("/plot/viewport"))].into();
    let at = point(named, &packages).ok_or_else(|| format!("{named} names no place in a plot holding acord-viewport"))?;
    Ok([("acord-viewport", "fonts::tests::a"), ("acord-viewport", "fonts"), ("acord-viewport", "fonts_more::b"), ("foundry", "fonts::tests::a")].iter().map(|(p, path)| at.holds(p, path)).collect())
}

fn run_as_tests(the_program_too: bool) -> Vec<String> {
    let said = format!("{}\n{}\n", artifact("agent", the_program_too), artifact("agent-1f2e", true));
    test_binaries(&said).into_iter().map(|b| b.executable.display().to_string()).collect()
}
```

seed in_file {
    make found_in(true) when ["fonts::tests::second_in_name:5", "fonts::tests::first_in_name:7"]
    break found_in(false) when ["fonts::tests::second_in_name:5", "fonts::tests::first_in_name:7"]
}

seed outcomes {
    make read_from(false) when ["fonts::tests::a Passed", "fonts::tests::b Failed", "fonts::tests::c Ignored"]
    break read_from(true) when ["fonts::tests::a Passed", "fonts::tests::b Failed", "fonts::tests::c Ignored"]
}

seed point {
    make held_by("acord-viewport::fonts") when [true, true, false, false]
    break held_by("viewport::fonts") when [true, true, false, false]
}

seed test_binaries {
    make run_as_tests(false) when ["/plot/target/debug/agent-1f2e"]
    break run_as_tests(true) when ["/plot/target/debug/agent-1f2e"]
}
