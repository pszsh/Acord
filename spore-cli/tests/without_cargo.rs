use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

const SAYS_HELLO: &str = "fn main() {\n    let args: Vec<String> = std::env::args().skip(1).collect();\n    println!(\"hello {}\", args.join(\" \"));\n}\n";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("spore-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).expect("the scratch package's directory is created");
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\n");
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("the scratch package's manifest is written");
    std::fs::write(dir.join("src").join("main.rs"), SAYS_HELLO).expect("the scratch package's main is written");
    dir
}

fn path_without_cargo(dir: &Path) -> String {
    let stub = dir.join("no-cargo");
    std::fs::create_dir_all(&stub).expect("the stub's directory is created");
    let cargo = stub.join("cargo");
    std::fs::write(&cargo, "#!/bin/sh\necho cargo was started >&2\nexit 97\n").expect("the stub cargo is written");
    let mut permissions = std::fs::metadata(&cargo).expect("the stub cargo exists").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&cargo, permissions).expect("the stub cargo is executable");
    let rest = std::env::var("PATH").expect("the tests run with a PATH");
    format!("{}:{rest}", stub.display())
}

const LIBRARY_SEARCH: &str = if cfg!(target_os = "macos") { "DYLD_FALLBACK_LIBRARY_PATH" } else { "LD_LIBRARY_PATH" };

fn spore(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spore"))
        .args(args)
        .current_dir(dir)
        .env("PATH", path_without_cargo(dir))
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .env_remove(LIBRARY_SEARCH)
        .output()
        .expect("spore starts")
}

fn printed(out: &Output) -> (bool, String) {
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn spore_builds_and_runs_a_package_when_cargo_cannot_start() {
    let dir = scratch("without-cargo");
    let ran = spore(&dir, &["run", ".", "--", "from", "spore"]);
    is(printed(&ran), (true, "hello from spore\n".to_string()), "spore run with a cargo that fails if started")
        .expect("spore reads the package, compiles it and runs it without starting cargo");

    let path = path_without_cargo(&dir);
    let cargo = Command::new("cargo").arg("build").current_dir(&dir).env("PATH", &path).output().expect("the stub starts");
    is(printed(&cargo), (true, String::new()), "cargo build with the same PATH")
        .expect_err("the cargo on that PATH fails as soon as it starts, so a build that started it would fail");
    std::fs::remove_dir_all(&dir).ok();
}

fn opened_from_the_finder(dir: &Path, cargo_home: Option<&Path>) -> Output {
    let home = std::env::var("HOME").expect("the tests run with a HOME");
    let mut spore = Command::new(env!("CARGO_BIN_EXE_spore"));
    spore
        .args(["run", ".", "--", "from", "the", "finder"])
        .current_dir(dir)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("CARGO_TARGET_DIR", dir.join("target"));
    if let Some(cargo_home) = cargo_home {
        spore.env("CARGO_HOME", cargo_home);
    }
    spore.output().expect("spore starts")
}

#[test]
fn spore_finds_rustup_in_cargo_s_home_with_no_rustup_on_the_path() {
    let dir = scratch("rustup-off-the-path");
    is(printed(&opened_from_the_finder(&dir, None)), (true, "hello from the finder\n".to_string()), "spore run with only /usr/bin and /bin on the path")
        .expect("spore finds rustup in cargo's home, as it has to when a program opened from the Finder starts it");

    let empty = dir.join("empty-cargo-home");
    std::fs::create_dir_all(&empty).expect("the empty cargo home is made");
    let out = opened_from_the_finder(&dir, Some(&empty));
    let rustup = empty.join("bin").join("rustup");
    is(
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned()),
        (false, format!("spore could not start rustup at {}: No such file or directory (os error 2)\n", rustup.display())),
        "spore run with a cargo home that holds no rustup",
    )
    .expect("spore looks for rustup in cargo's home alone, and names where it looked");
    std::fs::remove_dir_all(&dir).ok();
}

mod from_spore_builds_and_runs_a_package_when_cargo_cannot_start {
    use super::*;

    const WARNS: &str = "fn main() {\n    let unused = 1;\n}\n";

    fn warnings(out: &Output) -> Vec<String> {
        String::from_utf8_lossy(&out.stderr).lines().filter(|line| line.starts_with("warning:")).map(str::to_string).collect()
    }

    #[test]
    fn a_build_reports_the_packages_own_warnings_and_no_others() {
        let dir = scratch("warns-about-nothing");
        is(warnings(&spore(&dir, &["build", "."])), Vec::new(), "the warnings of a package that has none")
            .expect("rustc's own tools, such as the one that strips a binary's debug information, find the toolchain's libraries, so nothing fails beside the package");
        std::fs::remove_dir_all(&dir).ok();

        let dir = scratch("warns");
        std::fs::write(dir.join("src").join("main.rs"), WARNS).expect("the package's main is written");
        is(
            warnings(&spore(&dir, &["build", "."])),
            vec!["warning: unused variable: `unused`".to_string(), "warning: 1 warning emitted".to_string()],
            "the warnings of a package with an unused variable",
        )
        .expect("the package's own warning comes through, and only it");
        std::fs::remove_dir_all(&dir).ok();
    }

    const PRINTS_WHAT_IT_READ: &str = "fn main() {\n    println!(\"{} through {}\", env!(\"READ_NAME\"), env!(\"ASKED\"));\n}\n";

    fn asks(command: &str) -> String {
        format!(
            "fn main() {{\n    let cargo = std::env::var(\"CARGO\").unwrap();\n    let out = std::process::Command::new(&cargo).args([{command}]).output().unwrap();\n    assert!(out.status.success(), \"{{}}\", String::from_utf8_lossy(&out.stderr));\n    let json = String::from_utf8(out.stdout).unwrap();\n    let name = json.split(\"\\\"name\\\":\\\"\").nth(1).unwrap().split('\"').next().unwrap();\n    let asked = std::path::Path::new(&cargo).file_name().unwrap().to_str().unwrap();\n    println!(\"cargo:rustc-env=READ_NAME={{name}}\");\n    println!(\"cargo:rustc-env=ASKED={{asked}}\");\n}}\n"
        )
    }

    fn reading_itself(name: &str, command: &str) -> PathBuf {
        let dir = scratch(name);
        std::fs::write(dir.join("src").join("main.rs"), PRINTS_WHAT_IT_READ).expect("the package's main is written");
        std::fs::write(dir.join("build.rs"), asks(command)).expect("the package's build script is written");
        dir
    }

    fn build_script_panic(out: &Output) -> String {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let mut lines = stderr.lines().skip_while(|line| !line.contains("panicked at"));
        lines.nth(1).unwrap_or_default().trim_start().to_string()
    }

    fn outcome(out: &Output) -> (bool, String, String) {
        let (success, stdout) = printed(out);
        (success, stdout, build_script_panic(out))
    }

    #[test]
    fn a_build_script_asking_cargo_for_metadata_is_answered_by_spore() {
        let dir = reading_itself("reads-itself", "\"metadata\", \"--format-version\", \"1\", \"--no-deps\"");
        is(
            outcome(&spore(&dir, &["run", "."])),
            (true, "reads-itself through spore\n".to_string(), String::new()),
            "a package whose build script reads its own name from `$CARGO metadata`",
        )
        .expect("the build script's `$CARGO` is spore, and spore answers `metadata` as cargo does");
        std::fs::remove_dir_all(&dir).ok();

        let dir = reading_itself("asks-for-more", "\"locate-project\"");
        let templates = Path::new(&std::env::var("HOME").expect("the tests run with a HOME")).join(".spore").join("templates");
        is(
            outcome(&spore(&dir, &["run", "."])),
            (
                false,
                String::new(),
                format!("spore has no `locate-project` command, and no template in {} has one", templates.display()),
            ),
            "the same build script asking for `locate-project`",
        )
        .expect("the build script's `$CARGO` is spore, which answers no `locate-project`, so the build script stops there");
        std::fs::remove_dir_all(&dir).ok();
    }
}
