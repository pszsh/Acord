use std::path::{Path, PathBuf};

use spore_cli::{Called, called};

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

const PINNED: &str = "[toolchain]\nchannel = \"nightly\"\n";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("spore-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("the scratch package's directory is created");
    std::fs::write(dir.join("rust-toolchain.toml"), PINNED).expect("the scratch package's toolchain is pinned");
    dir
}

fn package(name: &str, main: &str, dependencies: &str) -> PathBuf {
    let dir = scratch(name);
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\n{dependencies}\n[workspace]\n");
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("the scratch package's manifest is written");
    std::fs::write(dir.join("src").join("main.rs"), main).expect("the scratch package's main is written");
    dir
}

fn asked(dir: &Path, args: &[&str]) -> Called {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    called(dir, &args, &["CARGO_TARGET_DIR"])
}

fn names(manifest: &Path, name: &str) -> bool {
    std::fs::read_to_string(manifest).unwrap_or_default().lines().any(|line| line.starts_with(&format!("{name} =")))
}

#[test]
fn a_command_runs_in_the_directory_it_was_given() {
    let helper = scratch("host-helper");
    std::fs::write(helper.join("Cargo.toml"), "[package]\nname = \"helper\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\n")
        .expect("the helper's manifest is written");
    std::fs::write(helper.join("src").join("lib.rs"), "").expect("the helper's library is written");
    let dir = package("host-removes", "fn main() {}\n", "helper = { path = \"../host-helper\" }\n");
    let removed = asked(&dir, &["remove", "helper"]);
    is((removed.succeeded, names(&dir.join("Cargo.toml"), "helper")), (true, false), "removing helper from the package that has it")
        .map_err(|why| format!("{why}\n{}", removed.said))
        .expect("spore reads and changes the manifest in the directory it was given, not the test's own");

    let other = package("host-has-none", "fn main() {}\n", "");
    is(
        asked(&other, &["remove", "helper"]),
        Called {
            succeeded: false,
            said: "    Removing helper from dependencies\nthe dependency `helper` could not be found in `dependencies`\n".to_string(),
        },
        "removing helper from a package that never had it",
    )
    .expect("a package without helper gets cargo's own refusal, word for word");
    for dir in [helper, dir, other] {
        std::fs::remove_dir_all(dir).ok();
    }
}

fn warnings(said: &str) -> Vec<String> {
    said.lines().filter(|line| line.starts_with("warning:")).map(str::to_string).collect()
}

#[test]
fn what_rustc_says_is_kept() {
    let dir = package("host-warns", "fn main() {\n    let unused = 1;\n}\n", "");
    let built = asked(&dir, &["build"]);
    is(
        (built.succeeded, warnings(&built.said), dir.join("target").join("spore").join("host-warns").is_file()),
        (true, vec!["warning: unused variable: `unused`".to_string(), "warning: 1 warning emitted".to_string()], true),
        "building a package with an unused variable",
    )
    .map_err(|why| format!("{why}\n{}", built.said))
    .expect("rustc's warning comes back in what spore said, and the build lands in the package's own target directory");
    std::fs::remove_dir_all(dir).ok();

    let dir = package("host-warns-about-nothing", "fn main() {}\n", "");
    let built = asked(&dir, &["build"]);
    is((built.succeeded, warnings(&built.said)), (true, Vec::new()), "building a package with nothing to warn about")
        .map_err(|why| format!("{why}\n{}", built.said))
        .expect("a clean package says no warning");
    std::fs::remove_dir_all(dir).ok();
}

const PRINTS_WHAT_IT_READ: &str = "fn main() {\n    println!(\"{} through {}\", env!(\"READ_NAME\"), env!(\"ASKED\"));\n}\n";

fn asks(command: &str) -> String {
    format!(
        "fn main() {{\n    let cargo = std::env::var(\"CARGO\").unwrap();\n    let out = std::process::Command::new(&cargo).args([{command}]).output().unwrap();\n    assert!(out.status.success(), \"{{}}\", String::from_utf8_lossy(&out.stderr));\n    let json = String::from_utf8(out.stdout).unwrap();\n    let name = json.split(\"\\\"name\\\":\\\"\").nth(1).unwrap().split('\"').next().unwrap();\n    let asked = std::path::Path::new(&cargo).file_name().unwrap().to_str().unwrap();\n    println!(\"cargo:rustc-env=READ_NAME={{name}}\");\n    println!(\"cargo:rustc-env=ASKED={{asked}}\");\n}}\n"
    )
}

fn reading_itself(name: &str, command: &str) -> PathBuf {
    let dir = package(name, PRINTS_WHAT_IT_READ, "");
    std::fs::write(dir.join("build.rs"), asks(command)).expect("the package's build script is written");
    dir
}

fn build_script_panic(said: &str) -> String {
    let mut lines = said.lines().skip_while(|line| !line.contains("panicked at"));
    lines.nth(1).unwrap_or_default().trim_start().to_string()
}

#[test]
fn a_build_script_s_cargo_is_this_program_answering_as_spore_with_nothing_in_main() {
    let dir = reading_itself("host-asks-for-more", "\"locate-project\"");
    let templates = Path::new(&std::env::var("HOME").expect("the tests run with a HOME")).join(".spore").join("templates");
    let ran = asked(&dir, &["build", "."]);
    is(
        (ran.succeeded, build_script_panic(&ran.said)),
        (false, format!("spore has no `locate-project` command, and no template in {} has one", templates.display())),
        "the same build script asking for `locate-project`",
    )
    .map_err(|why| format!("{why}\n{}", ran.said))
    .expect("what answered is spore, which has no `locate-project`, so the build script stops there");
    std::fs::remove_dir_all(dir).ok();
}
