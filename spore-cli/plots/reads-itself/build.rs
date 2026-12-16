fn main() {
    let cargo = std::env::var("CARGO").expect("a build script is given $CARGO");
    let answer = std::process::Command::new(&cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .expect("$CARGO starts");
    let json = String::from_utf8_lossy(&answer.stdout);
    let named = json.contains("\"name\":\"reads-itself\"");
    let by_spore = std::env::var_os("SPORE_ANSWERS").is_some();
    assert!(answer.status.success() && named && by_spore, "$CARGO metadata named this package: {named}; spore answered: {by_spore}; {cargo} said {:?} and {:?}", json, String::from_utf8_lossy(&answer.stderr));
}
