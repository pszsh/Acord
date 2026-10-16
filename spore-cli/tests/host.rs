use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use acord_core::eval::evaluate_document_with_interp;
use acord_viewport::{EditorState, Spore};
use spore_cli::{Called, called};

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("spore-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("the scratch package's directory is created");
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

fn outcome(ran: &Called) -> (bool, String, String) {
    (ran.succeeded, ran.said.lines().last().unwrap_or_default().to_string(), build_script_panic(&ran.said))
}

#[test]
fn a_build_script_s_cargo_is_this_program_answering_as_spore_with_nothing_in_main() {
    let this = std::env::current_exe().expect("the test program knows its executable");
    let this = this.file_name().expect("an executable has a file name").to_string_lossy().into_owned();
    let dir = reading_itself("host-reads-itself", "\"metadata\", \"--format-version\", \"1\", \"--no-deps\"");
    let ran = asked(&dir, &["run", "."]);
    is(outcome(&ran), (true, format!("host-reads-itself through {this}"), String::new()), "a build script reading its name from `$CARGO metadata`")
        .map_err(|why| format!("{why}\n{}", ran.said))
        .expect("the build script's `$CARGO` is this test program, which answers as spore before its own main runs");
    std::fs::remove_dir_all(dir).ok();

    let dir = reading_itself("host-asks-for-more", "\"locate-project\"");
    let templates = Path::new(&std::env::var("HOME").expect("the tests run with a HOME")).join(".spore").join("templates");
    let ran = asked(&dir, &["run", "."]);
    is(
        (ran.succeeded, build_script_panic(&ran.said)),
        (false, format!("spore has no `locate-project` command, and no template in {} has one", templates.display())),
        "the same build script asking for `locate-project`",
    )
    .map_err(|why| format!("{why}\n{}", ran.said))
    .expect("what answered is spore, which has no `locate-project`, so the build script stops there");
    std::fs::remove_dir_all(dir).ok();
}

const USES_LIBM: &str = "use crate::libm\nfn root(x) {\n    return crate::libm::sqrt(x)\n}\n/= root(16)\n";

fn evaluated(editor: &EditorState, document: &str) -> Option<String> {
    let mut interp = editor.new_eval_interpreter();
    let done = evaluate_document_with_interp(&mut interp, document);
    match done.errors.is_empty() {
        true => done.results.last().map(|r| r.result.clone()),
        false => None,
    }
}

fn settled(editor: &mut EditorState, document: &str, wanted: &str, limit: Duration) -> Option<String> {
    let started = Instant::now();
    loop {
        editor.tick();
        let found = evaluated(editor, document);
        if found.as_deref() == Some(wanted) || started.elapsed() > limit {
            return found;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_crate_tier_builds_through_the_linked_spore() {
    let dir = scratch("host-crate-tier");
    let mut editor = EditorState::new();
    editor.set_crate_cache_dir(dir.join("compilercache"));
    editor.load_doc(USES_LIBM);
    is(settled(&mut editor, USES_LIBM, "4", Duration::from_secs(600)), Some("4".to_string()), "a note calling libm's sqrt with the spore the editor links")
        .expect("the editor's default spore is the linked one, which adds libm and builds the shim");
    std::fs::remove_dir_all(dir).ok();

    let dir = scratch("host-crate-tier-packaged");
    let mut editor = EditorState::new();
    editor.set_crate_cache_dir(dir.join("compilercache"));
    editor.set_spore(Spore::Packaged);
    editor.load_doc(USES_LIBM);
    is(settled(&mut editor, USES_LIBM, "4", Duration::from_secs(5)), Some("4".to_string()), "the same note with the spore beside the test program")
        .expect_err("no spore executable sits beside the test program, so only the linked one could have built the crate");
    std::fs::remove_dir_all(dir).ok();
}
