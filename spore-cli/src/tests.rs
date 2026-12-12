use std::process::Command;

use acord_core::eval::evaluate_document;

use super::templates::{Project, Values};
use super::workspace::Settings;
use super::*;

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

const SQUARES: &str = "fn sq(x) {\n    return x * x\n}\n/= sq(3)\n/= sq";
const COMPILED_PAGE: &str = "fn sq(x) -> value\n\nArguments\n  x  a64\n\nReturns\n  a64";

#[test]
fn spore_run_compiles_the_cord_before_it_runs() {
    let compiled = Printed { out: format!("9\n{COMPILED_PAGE}\n"), err: String::new() };
    is(run_text("squares.cord", SQUARES), Ok(compiled), "the eval lines of squares.cord")
        .expect("spore compiles sq before the eval lines run, so its page says a64");

    let interpreted = printed("squares.cord", &evaluate_document(SQUARES));
    let compiled = Printed { out: format!("9\n{COMPILED_PAGE}\n"), err: String::new() };
    is(interpreted, compiled, "the same Cord through the interpreter alone")
        .expect_err("nothing is compiled when the interpreter runs the Cord alone, so sq's page says any");
}

const BROKEN: &str = "fn sq(x) {\n    return x * x\n}\n/= sq(3)\n/= nope(2)";
const MENDED: &str = "fn sq(x) {\n    return x * x\n}\n/= sq(3)\n/= sq(2)";

#[test]
fn an_error_goes_to_stderr_with_its_file_and_line() {
    let broken = Printed { out: "9\n".to_string(), err: "broken.cord:5: undefined function 'nope'\n".to_string() };
    is(run_text("broken.cord", BROKEN), Ok(broken), "a Cord calling a function it never defines")
        .expect("the result still prints, and the error names the file and the line it is on, counted from 1");

    let broken = Printed { out: "9\n".to_string(), err: "broken.cord:5: undefined function 'nope'\n".to_string() };
    is(run_text("broken.cord", MENDED), Ok(broken), "the same Cord calling sq instead")
        .expect_err("call a function the Cord defines and nothing reaches stderr");
}

const NOTES: &str = "pub fn cents(x) {\n    return x * 2\n}";
const USES_NOTES: &str = "use notes::cents\n/= cents(3)";

#[test]
fn a_cord_uses_a_cord_beside_it_by_name_and_one_with_nothing_beside_it_does_not_find_it() {
    let dir = scratch_dir("cord-beside");
    std::fs::write(dir.join("notes.cord"), NOTES).expect("notes.cord is written");
    std::fs::write(dir.join("main.cord"), USES_NOTES).expect("main.cord is written");
    let found = Printed { out: "6\n".to_string(), err: String::new() };
    let main = dir.join("main.cord");
    is(run_file(&main), Ok(found), "main.cord using cents from notes.cord").expect("a Cord beside it is a module by its name");

    std::fs::remove_file(dir.join("notes.cord")).expect("notes.cord is removed");
    let missing = Printed { out: String::new(), err: format!("{}:2: undefined function 'cents'\n", main.display()) };
    is(run_file(&main), Ok(missing), "main.cord with nothing beside it").expect("with no notes.cord there is no cents");
}

const FAILS_FIRST: &str = "fn sq(x) {\n    return x * x\n}\n/= nope(2)\n/= sq(3)";

#[test]
fn a_run_stops_at_its_first_failing_line_and_one_with_no_failure_runs_every_line() {
    let stopped = Printed { out: String::new(), err: "first.cord:4: undefined function 'nope'\n".to_string() };
    is(run_text("first.cord", FAILS_FIRST), Ok(stopped), "a Cord whose first eval line fails").expect("nothing after the failing line runs");
    let mended = FAILS_FIRST.replace("nope(2)", "sq(2)");
    let every = Printed { out: "4\n9\n".to_string(), err: String::new() };
    is(run_text("first.cord", &mended), Ok(every), "the same Cord with nothing failing").expect("every line runs when none fails");
}

#[test]
fn a_cord_reads_a_file_beside_it_as_text_or_bytes_and_a_missing_one_names_the_path() {
    let dir = scratch_dir("cord-reads");
    std::fs::write(dir.join("data.txt"), "hi").expect("data.txt is written");
    std::fs::write(dir.join("main.cord"), "/= read_to_string(\"data.txt\")\n/= read(\"data.txt\")").expect("main.cord is written");
    let read = Printed { out: "hi\n[104, 105]\n".to_string(), err: String::new() };
    is(run_file(&dir.join("main.cord")), Ok(read), "main.cord reading data.txt").expect("a path is read from beside the Cord");

    std::fs::remove_file(dir.join("data.txt")).expect("data.txt is removed");
    let main = dir.join("main.cord");
    let wanted = format!("{}:1: {}: No such file or directory (os error 2)\n", main.display(), dir.join("data.txt").display());
    let missing = Printed { out: String::new(), err: wanted };
    is(run_file(&main), Ok(missing), "main.cord with no data.txt").expect("a missing file is an error naming where it was looked for");
}

#[test]
fn a_name_that_is_not_on_disk_is_a_package_unless_it_is_spelled_like_a_file() {
    is(input(Some("geometry"), Path::new(".")), Input::Scope(Scope::Package { at: PathBuf::from("."), names: vec!["geometry".to_string()] }), "what `geometry` names")
        .expect("a bare name with nothing on disk by that name is a package");

    is(input(Some("geometry.cord"), Path::new(".")), Input::Scope(Scope::Package { at: PathBuf::from("."), names: vec!["geometry.cord".to_string()] }), "what `geometry.cord` names")
        .expect_err("a name with an extension is a Cord, so a missing one is reported as a missing file");
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("spore-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory is created");
    dir
}

fn scratch_package(name: &str, main: &str) -> PathBuf {
    let dir = scratch_dir(name);
    std::fs::create_dir_all(dir.join("src")).expect("the scratch package's directory is created");
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\n");
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("the scratch package's manifest is written");
    std::fs::write(dir.join("src").join("main.rs"), main).expect("the scratch package's main is written");
    dir
}

fn finished(cargo: &mut Command, dir: &Path) -> Result<(String, String), String> {
    let out = cargo.env("CARGO_TARGET_DIR", dir.join("target")).output().map_err(|e| format!("cargo did not start: {e}"))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    match out.status.success() {
        true => Ok((text(&out.stdout), text(&out.stderr))),
        false => Err(format!("cargo failed:\n{}", text(&out.stderr))),
    }
}

fn backend_of(log: &str, name: &str) -> Option<String> {
    let line = log.lines().find(|l| l.contains(&format!("--crate-name {name} ")))?;
    let at = line.find("codegen-backend=")? + "codegen-backend=".len();
    Some(line[at..].split_whitespace().next()?.to_string())
}

fn terminal() -> Call {
    Call::terminal().expect("spore reads where it runs")
}

fn spore_settings(dir: &Path) -> Settings<'static> {
    Settings { quiet: true, target_dir: Some(dir.join("target")), ..Settings::spore(terminal()) }
}

fn staged_backend(compiler: &Compiler) -> String {
    let flag = compiler.rustflags.iter().find_map(|flag| flag.strip_prefix("-Zcodegen-backend="));
    flag.expect("spore's compiler names its code generator").to_string()
}

fn nightly_cargo(task: &str, dir: &Path) -> Command {
    let mut cargo = Command::new("cargo");
    cargo.arg(format!("+{}", toolchain::TOOLCHAIN)).args([task, "--release", "--manifest-path"]).arg(dir.join("Cargo.toml"));
    cargo
}

#[test]
fn spore_build_compiles_the_package_through_spores_own_code_generator() {
    let compiler = spore_compiler(&terminal()).expect("spore provides its toolchain and builds its code generator");
    let backend = staged_backend(&compiler);
    let dir = scratch_package("built", "fn main() {}\n");
    let built = workspace::build(Task::Build, &Scope::Directory(dir.clone()), &compiler, &spore_settings(&dir))
        .expect("spore builds the scratch package");
    is(backend_of(&built.compiles.join("\n"), "built"), Some(backend.clone()), "the code generator rustc was given")
        .expect("spore build hands the package to rustc with the code generator spore built");

    let mut cargo = nightly_cargo("build", &dir);
    let (_, log) = finished(cargo.arg("-v"), &dir).expect("cargo builds the scratch package");
    is(backend_of(&log, "built"), Some(backend), "the code generator under cargo build --release")
        .expect_err("cargo's own release build leaves the package to LLVM");
    std::fs::remove_dir_all(&dir).ok();
}

mod from_spore_build_compiles_the_package_through_spores_own_code_generator {
    use super::*;

    fn sysroot_of(log: &str, name: &str) -> Option<String> {
        let line = log.lines().find(|l| l.contains(&format!("--crate-name {name} ")))?;
        let at = line.find("--sysroot ")? + "--sysroot ".len();
        Some(line[at..].split_whitespace().next()?.to_string())
    }

    #[test]
    fn the_package_links_the_standard_library_spore_built_through_the_same_code_generator() {
        let compiler = spore_compiler(&terminal()).expect("spore provides its toolchain, its code generator and its standard library");
        let ours = compiler.sysroot.clone().expect("spore's compiler names spore's standard library").display().to_string();
        let staged = PathBuf::from(staged_backend(&compiler));
        let dir = scratch_package("linked", "fn main() {}\n");
        let built = workspace::build(Task::Build, &Scope::Directory(dir.clone()), &compiler, &spore_settings(&dir))
            .expect("spore builds the scratch package");
        is(
            (sysroot_of(&built.compiles.join("\n"), "linked"), PathBuf::from(&ours).file_name().map(|n| n.to_owned())),
            (Some(ours.clone()), staged.parent().and_then(Path::file_name).map(|n| n.to_owned())),
            "the standard library rustc was given, and the code generator it is named after",
        )
        .expect("spore build hands the package to rustc with the standard library spore built through the code generator it compiles with");

        let mut cargo = nightly_cargo("build", &dir);
        let (_, log) = finished(cargo.arg("-v"), &dir).expect("cargo builds the scratch package");
        is(sysroot_of(&log, "linked"), Some(ours), "the standard library under cargo build --release")
            .expect_err("cargo's own release build links the toolchain's standard library, which LLVM compiled");
        std::fs::remove_dir_all(&dir).ok();
    }

    const GLUE_MAIN: &str = "fn checked(x: f64) -> f64 {\n    std::panic::catch_unwind(|| inner::root(x)).unwrap_or(-1.0)\n}\n\nfn main() {\n    std::panic::set_hook(Box::new(|_| {}));\n    println!(\"{} {} {}\", checked(9.0), checked(-9.0), inner::dropped());\n}\n";
    const INNER_LIB: &str = "use std::sync::atomic::{AtomicUsize, Ordering};\n\nstatic DROPPED: AtomicUsize = AtomicUsize::new(0);\n\nstruct Kept;\n\nimpl Drop for Kept {\n    fn drop(&mut self) {\n        DROPPED.fetch_add(1, Ordering::SeqCst);\n    }\n}\n\npub fn dropped() -> usize {\n    DROPPED.load(Ordering::SeqCst)\n}\n\npub fn root(x: f64) -> f64 {\n    let _kept = Kept;\n    if x < 0.0 {\n        panic!(\"no root of {x}\")\n    }\n    x.sqrt()\n}\n";

    fn split(name: &str) -> PathBuf {
        let dir = scratch_dir(name);
        written(
            &dir,
            &[
                ("Cargo.toml", "[package]\nname = \"glue\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ninner = { path = \"inner\" }\n\n[workspace]\n"),
                ("src/main.rs", GLUE_MAIN),
                ("inner/Cargo.toml", "[package]\nname = \"inner\"\nversion = \"0.0.0\"\nedition = \"2021\"\n"),
                ("inner/src/lib.rs", INNER_LIB),
            ],
        );
        dir
    }

    fn split_run(dir: &Path, compiler: &Compiler) -> (Option<String>, Option<String>, bool, String) {
        let built = workspace::build(Task::Run, &Scope::Directory(dir.to_path_buf()), compiler, &spore_settings(dir))
            .expect("spore builds the split workspace");
        let log = built.compiles.join("\n");
        let ran = workspace::process(&built, &[]).expect("spore made one binary").output().expect("the binary starts");
        (backend_of(&log, "inner"), backend_of(&log, "glue"), ran.status.success(), String::from_utf8_lossy(&ran.stdout).into_owned())
    }

    #[test]
    fn a_panic_raised_in_code_the_fork_compiled_drops_what_its_frames_held_and_is_caught_by_either_code_generator() {
        let compiler = spore_compiler(&terminal()).expect("spore provides its toolchain, its code generator and its standard library");
        let backend = staged_backend(&compiler);
        let dir = split("split");
        let glue = Compiler { llvm_for: Some("glue".to_string()), ..spore_compiler(&terminal()).expect("spore provides its compiler again") };
        is(split_run(&dir, &glue), (Some(backend.clone()), None, true, "3 -1 2\n".to_string()), "the split build with glue on LLVM")
            .expect("inner compiles through the fork and glue through LLVM, inner drops what it held on the way out, and glue's catch_unwind catches the panic");
        std::fs::remove_dir_all(&dir).ok();

        let dir = split("whole");
        is(split_run(&dir, &compiler), (Some(backend.clone()), Some(backend), true, "3 -1 2\n".to_string()), "the same program built wholly through the fork")
            .expect("the fork's own catch_unwind catches the panic, after inner drops what it held");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn a_code_generator_that_changed_is_staged_at_a_new_path() {
    let dir = scratch_dir("staged");
    let built = dir.join("librustc_codegen_cranelift.dylib");
    std::fs::write(&built, "first build").expect("the first build is written");
    let first = backend::staged(&dir, &built).expect("the first build is staged");
    is(backend::staged(&dir, &built), Ok(first.clone()), "where the same build is staged again")
        .expect("an unchanged build keeps its path, so nothing built through it is rebuilt");

    std::fs::write(&built, "second build").expect("the second build is written");
    is(backend::staged(&dir, &built), Ok(first), "where a changed build is staged")
        .expect_err("a changed build gets a new path, so cargo rebuilds everything built through the old one");
    std::fs::remove_dir_all(&dir).ok();
}

fn archived(files: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default()));
    for (name, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        archive.append_data(&mut header, name, text.as_bytes()).expect("the test archive takes the file");
    }
    archive.into_inner().and_then(flate2::write::GzEncoder::finish).expect("the test archive is written")
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path).and_then(|meta| meta.modified()).expect("the file has a date modified")
}

#[test]
fn writing_out_the_carried_source_touches_only_what_changed() {
    let root = scratch_dir("carried");
    let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    for (name, text) in [("same.rs", "kept"), ("changed.rs", "old")] {
        std::fs::write(root.join(name), text).expect("the file is written");
        let file = std::fs::File::options().write(true).open(root.join(name)).expect("the file opens");
        file.set_modified(long_ago).expect("the file's date modified is set");
    }
    std::fs::write(root.join("stale.rs"), "gone").expect("the stale file is written");
    backend::written(&archived(&[("same.rs", "kept"), ("changed.rs", "new")]), &root).expect("spore writes out the source");

    is(modified(&root.join("same.rs")), long_ago, "the date modified of a file whose bytes match")
        .expect("a file whose bytes already match is left alone, so nothing built from it is rebuilt");
    is(modified(&root.join("changed.rs")), long_ago, "the date modified of a file whose bytes changed")
        .expect_err("a file whose bytes changed is rewritten");
    is(std::fs::read_to_string(root.join("changed.rs")).ok(), Some("new".to_string()), "what the changed file holds")
        .expect("the rewritten file holds the carried bytes");
    is(root.join("stale.rs").exists(), false, "whether a file the archive does not hold is still there")
        .expect("a file the archive does not hold is removed");
    is(root.join("same.rs").exists(), false, "whether a file the archive holds is still there")
        .expect_err("a file the archive holds stays");
    std::fs::remove_dir_all(&root).ok();
}

const TWO_ARRAYS: &str = "use std::hint::black_box;

#[inline(never)]
fn here() -> usize {
    let mark = 0u8;
    black_box(&mark) as *const u8 as usize
}

#[inline(never)]
fn apart(n: usize, top: usize) -> usize {
    if n == 0 {
        let a = [1u8; 4096];
        black_box(&a);
        top - here()
    } else {
        let b = [2u8; 4096];
        black_box(&b);
        top - here()
    }
}

#[inline(never)]
fn together(top: usize) -> usize {
    let a = [1u8; 4096];
    let b = [2u8; 4096];
    black_box(&a);
    black_box(&b);
    top - here()
}

fn main() {
    let top = here();
    println!(\"{} {}\", apart(black_box(1), top) / 4096, together(top) / 4096);
}
";

fn pages_held(backend: &str, dir: &Path) -> String {
    std::fs::write(dir.join("main.rs"), TWO_ARRAYS).expect("the scratch program is written");
    let built = Command::new("rustc")
        .arg(format!("+{}", toolchain::TOOLCHAIN))
        .arg(format!("-Zcodegen-backend={backend}"))
        .arg("--edition=2024")
        .arg(format!("-Copt-level={}", crate::OPT_LEVEL))
        .arg(crate::RUSTC_UNOPTIMIZED)
        .arg("-o")
        .arg(dir.join("pages"))
        .arg(dir.join("main.rs"))
        .output()
        .expect("rustc starts");
    assert!(built.status.success(), "rustc builds the scratch program:\n{}", String::from_utf8_lossy(&built.stderr));
    let ran = Command::new(dir.join("pages")).output().expect("the scratch program runs");
    String::from_utf8_lossy(&ran.stdout).trim().to_string()
}

#[test]
fn locals_never_live_together_share_a_slot_and_locals_live_together_do_not() {
    let backend = backend::provide(&terminal(), &spore_home().expect("HOME is set")).expect("spore builds its code generator");
    let dir = scratch_dir("storage");
    let pages = pages_held(&backend, &dir);
    let (apart, together) = pages.split_once(' ').expect("the program prints two page counts");
    is(apart, "1", "whole pages of stack under a function holding a 4096-byte array in each of two branches")
        .expect("the two arrays are never live at once, so they take one place");
    is(together, "1", "whole pages of stack under a function holding both arrays at once")
        .expect_err("two arrays live at the same time each keep a place of their own");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn spore_clean_removes_what_spore_built_and_leaves_what_cargo_built() {
    let compiler = spore_compiler(&terminal()).expect("spore provides its toolchain and builds its code generator");
    let dir = scratch_package("cleaned", "fn main() {}\n");
    workspace::build(Task::Build, &Scope::Directory(dir.clone()), &compiler, &spore_settings(&dir))
        .expect("spore builds the scratch package");
    let release = dir.join("target").join("release");
    std::fs::create_dir_all(&release).expect("cargo's release directory is made");
    std::fs::write(release.join("kept"), "cargo built this").expect("a file of cargo's is written");
    let spore_output = dir.join("target").join(workspace::PROFILE);
    is(spore_output.is_dir(), false, "whether spore's profile has output before the clean")
        .expect_err("spore build writes into the spore profile's directory");

    workspace::clean(&Scope::Directory(dir.clone()), &compiler, &spore_settings(&dir)).expect("spore cleans the scratch package");
    is(spore_output.is_dir(), false, "whether spore's profile has output after the clean")
        .expect("spore clean removes the spore profile's output");
    is(release.join("kept").is_file(), true, "whether cargo's release output survives the clean")
        .expect("spore clean leaves the profiles spore did not build");
    std::fs::remove_dir_all(&dir).ok();
}

const SAYS_WHERE_IT_RUNS: &str = "fn main() {\n    let exe = std::env::current_exe().unwrap();\n    let built_in = exe.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned();\n    let args: Vec<String> = std::env::args().skip(1).collect();\n    println!(\"{built_in} {}\", args.join(\" \"));\n}\n";

#[test]
fn spore_run_runs_what_spore_built_with_the_arguments_after_the_dashes() {
    let compiler = spore_compiler(&terminal()).expect("spore provides its toolchain and builds its code generator");
    let dir = scratch_package("ran", SAYS_WHERE_IT_RUNS);
    let args = ["fib".to_string(), "30".to_string()];
    let built = workspace::build(Task::Run, &Scope::Directory(dir.clone()), &compiler, &spore_settings(&dir))
        .expect("spore builds the scratch package");
    let ran = workspace::process(&built, &args).expect("spore made one binary").output().expect("the binary runs");
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();
    is(out.as_str(), "spore fib 30\n", "what the package prints when spore runs it")
        .expect("spore run runs the binary from spore's profile and hands it fib and 30");

    let mut cargo = nightly_cargo("run", &dir);
    let (out, _) = finished(cargo.args(["--", "fib", "30"]), &dir).expect("cargo runs the scratch package");
    is(out.as_str(), "spore fib 30\n", "what the package prints when cargo runs it")
        .expect_err("cargo run --release runs the binary LLVM built, from the release directory");
    std::fs::remove_dir_all(&dir).ok();
}

const NIGHTLY_COMPONENTS: &str = "cargo-aarch64-apple-darwin\nclippy-aarch64-apple-darwin\nrust-docs-aarch64-apple-darwin\nrust-std-aarch64-apple-darwin\nrustc-aarch64-apple-darwin\nrustc-codegen-cranelift-aarch64-apple-darwin\nrustc-dev-aarch64-apple-darwin\nrustfmt-aarch64-apple-darwin\n";

#[test]
fn rustc_dev_is_found_under_the_name_rustup_lists_it_by() {
    is(toolchain::missing(NIGHTLY_COMPONENTS), vec!["rust-src"], "what nightly's installed components lack")
        .expect("rustup lists rustc-dev as rustc-dev-<host>, and spore recognises it, so only rust-src is missing");

    let without = NIGHTLY_COMPONENTS.replace("rustc-dev-aarch64-apple-darwin\n", "");
    is(toolchain::missing(&without), vec!["rust-src"], "what the same listing without that line lacks")
        .expect_err("with the component's line gone, rustc's own line does not count, and spore has rustc-dev added");

    let with_source = format!("{NIGHTLY_COMPONENTS}rust-src\n");
    is(toolchain::missing(&with_source), Vec::<&str>::new(), "what the listing with rust-src lacks")
        .expect("rustup lists rust-src under its own name, with no host after it, and spore recognises that too");
}

fn template(home: &Path, name: &str, detect: &str, install: &str) {
    let dir = home.join("templates").join(name);
    std::fs::create_dir_all(&dir).expect("the template's directory is created");
    std::fs::write(dir.join("detect.sh"), detect).expect("the template's detect.sh is written");
    std::fs::write(dir.join("install.sh"), install).expect("the template's install.sh is written");
}

fn named(pairs: &[(&str, &str)]) -> Values {
    pairs.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()
}

#[test]
fn a_template_key_with_no_value_stops_the_run() {
    let values = named(&[("name", "Acord")]);
    is(templates::render("cp -R {{nmae}}.app /Applications", &values), Err("`{{nmae}}` has no value".to_string()), "the line with a misspelt key")
        .expect("a key with no value is refused by name rather than left in the script or emptied");

    is(templates::render("cp -R {{name}}.app /Applications", &values), Err("`{{name}}` has no value".to_string()), "the line with the key spelled right")
        .expect_err("name has a value, so the line renders");
}

#[test]
fn the_one_template_whose_detection_fits_is_chosen() {
    let home = scratch_dir("home-choose");
    let root = scratch_dir("root-choose");
    template(&home, "fits", "echo name=Acord\n", "echo {{name}}\n");
    template(&home, "other", "exit 1\n", "echo other\n");
    let project = Project { file: home.join("projects").join("root-choose"), values: Values::new() };
    let chosen = |home: &Path| templates::choose(home, &root, "install", &project, &terminal()).map(|c| (c.template, c.values));
    is(chosen(&home), Ok(("fits".to_string(), named(&[("name", "Acord")]))), "the template chosen for install")
        .expect("only fits's detection exits 0, so fits is chosen with the values it printed");

    template(&home, "other", "echo name=Other\n", "echo other\n");
    is(chosen(&home), Ok(("fits".to_string(), named(&[("name", "Acord")]))), "the template chosen when other fits as well")
        .expect_err("two templates that both fit are refused, so neither is guessed at");
    std::fs::remove_dir_all(&home).ok();
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn the_project_file_wins_over_detection() {
    let home = scratch_dir("home-project");
    let root = scratch_dir("Spored");
    template(&home, "fits", "echo name=Acord\n", "echo \"{{name}} at {{root}} to $1\"\n");
    std::fs::create_dir_all(home.join("projects")).expect("the projects directory is created");
    std::fs::write(home.join("projects").join("Spored"), "name=Spored\n").expect("the project file is written");
    let printed = |home: &Path| {
        let mut bash = templates::prepare(home, &root, Path::new("target"), "install", &["dest".to_string()], &terminal())?;
        let out = bash.output().map_err(|e| e.to_string())?;
        Ok::<String, String>(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let wanted = format!("Spored at {} to dest\n", root.display());
    is(printed(&home), Ok(wanted.clone()), "what the install script prints")
        .expect("the project file's name replaces the one detection printed, and the argument reaches the script");

    std::fs::remove_file(home.join("projects").join("Spored")).expect("the project file is removed");
    is(printed(&home), Ok(wanted), "what the install script prints with no project file")
        .expect_err("without the project file the script says the detected name, Acord");
    std::fs::remove_dir_all(&home).ok();
    std::fs::remove_dir_all(&root).ok();
}

fn project_file(home: &Path, name: &str, text: &str) -> PathBuf {
    std::fs::create_dir_all(home.join("projects")).expect("the projects directory is created");
    let file = home.join("projects").join(name);
    std::fs::write(&file, text).expect("the project file is written");
    file
}

#[test]
fn a_project_file_naming_the_workspace_by_path_wins_over_the_one_named_after_it() {
    let home = scratch_dir("home-path");
    let root = scratch_dir("Pathed");
    project_file(&home, "Pathed", "name=ByName\n");
    let claiming = |claimed: &Path| {
        let text = format!("path={}\nname=ByPath\n", claimed.display());
        let file = project_file(&home, "elsewhere", &text);
        Project { file, values: templates::values(&text).expect("the project file is key=value lines") }
    };
    let elsewhere = claiming(&root.join("..").join("Pathed"));
    is(templates::project(&home, &root), Ok(elsewhere), "the project file that applies to Pathed")
        .expect("elsewhere's path= names the workspace, spelled another way, so it applies over the file named Pathed");

    let elsewhere = claiming(&home);
    is(templates::project(&home, &root), Ok(elsewhere), "the project file that applies to Pathed when elsewhere names another directory")
        .expect_err("a file whose path= names another directory does not apply here, so the file named Pathed does");
    std::fs::remove_dir_all(&home).ok();
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn two_project_files_claiming_one_workspace_are_refused_by_name() {
    let home = scratch_dir("home-claims");
    let root = scratch_dir("Claimed");
    let first = project_file(&home, "first", &format!("path={}\n", root.display()));
    let refusal = |second: &Path| -> Result<Project, String> {
        Err(format!("{}, {} all claim {} with `path=`", first.display(), second.display(), root.display()))
    };
    let second = project_file(&home, "second", &format!("path={}\n", root.display()));
    is(templates::project(&home, &root), refusal(&second), "the project for Claimed")
        .expect("two files whose path= names one workspace are refused, each by name, rather than one guessed at");

    let second = project_file(&home, "second", &format!("path={}\n", home.display()));
    is(templates::project(&home, &root), refusal(&second), "the project for Claimed when second names another directory")
        .expect_err("with second naming another directory only first claims Claimed, so it applies");
    std::fs::remove_dir_all(&home).ok();
    std::fs::remove_dir_all(&root).ok();
}

const DECLARES: &str = "export CARGO_TARGET_DIR=\"${CARGO_TARGET_DIR:-/tmp/declared-target}\"\nmkdir -p \"$CARGO_TARGET_DIR\"\n";
const DECLARES_NOTHING: &str = "true\n";

fn workspace_with_script(name: &str, script: &str) -> PathBuf {
    let root = scratch_dir(name);
    std::fs::create_dir_all(root.join("scripts")).expect("the scripts directory is created");
    std::fs::write(root.join("scripts").join("dirs.sh"), script).expect("the workspace's script is written");
    root
}

#[test]
fn a_target_dir_a_workspace_script_declares_is_found() {
    let declared = Ok(Some(PathBuf::from("/tmp/declared-target")));
    let root = workspace_with_script("declared", DECLARES);
    is(workspace::declared_target_dir(&root), declared.clone(), "the target directory the workspace declares")
        .expect("the script's CARGO_TARGET_DIR assignment, evaluated alone, names /tmp/declared-target");

    let root = workspace_with_script("declared", &format!("#{DECLARES}"));
    is(workspace::declared_target_dir(&root), declared, "the target directory with the assignment commented out")
        .expect_err("a commented-out assignment declares nothing");

    let root = workspace_with_script("declared", DECLARES_NOTHING);
    is(workspace::declared_target_dir(&root), Ok(None), "the target directory of a workspace whose script sets none")
        .expect("a workspace with no assignment declares no target directory");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_workspace_script_decides_only_when_cargo_reports_the_default() {
    let root = PathBuf::from("/work/acord");
    let declared = Some(PathBuf::from("/tmp/acord/target"));
    is(workspace::chosen_target_dir(&root, root.join("target"), declared.clone()), PathBuf::from("/tmp/acord/target"), "the target directory chosen over cargo's default")
        .expect("with nothing set in the environment or cargo's config, the workspace's script decides");

    let configured = PathBuf::from("/tmp/configured");
    is(workspace::chosen_target_dir(&root, configured, declared), PathBuf::from("/tmp/acord/target"), "the target directory chosen when cargo reports one of its own")
        .expect_err("a directory set in the environment or in .cargo/config.toml wins over the script");
}

fn locked_version(dir: &Path, name: &str) -> Option<String> {
    let lock = std::fs::read_to_string(dir.join("target").join(".spore").join("Cargo.lock")).ok()?;
    let at = lock.find(&format!("name = \"{name}\"\n"))?;
    let version = lock[at..].lines().nth(1)?.strip_prefix("version = \"")?.strip_suffix('"')?;
    Some(version.to_string())
}

fn manifest_line(dir: &Path, name: &str) -> Option<String> {
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).expect("the scratch manifest reads");
    manifest.lines().find(|line| line.starts_with(&format!("{name} ="))).map(str::to_string)
}

#[test]
fn spore_add_writes_the_version_spore_resolved_and_remove_takes_it_out() {
    let compiler = plain_compiler(&terminal()).expect("spore provides its toolchain");
    let dir = scratch_package("adds", "fn main() {}\n");
    workspace::add(&Scope::Directory(dir.clone()), &["itoa".to_string()], &compiler, &spore_settings(&dir)).expect("spore adds itoa");
    let locked = locked_version(&dir, "itoa").expect("spore's lockfile holds itoa");
    is(
        (manifest_line(&dir, "itoa"), dir.join("Cargo.lock").exists()),
        (Some(format!("itoa = \"{locked}\"")), false),
        "the manifest's itoa line, and whether the project has a lockfile of its own",
    )
    .expect("spore add writes the newest version, the one spore's own lockfile resolved, and writes no lockfile into the project");

    workspace::remove(&Scope::Directory(dir.clone()), &["itoa".to_string()], &compiler, &spore_settings(&dir)).expect("spore removes itoa");
    is((manifest_line(&dir, "itoa"), locked_version(&dir, "itoa")), (None, None), "itoa after spore remove")
        .expect("spore remove takes itoa out of the manifest and out of spore's lockfile");

    is(
        workspace::remove(&Scope::Directory(dir.clone()), &["never-added".to_string()], &compiler, &spore_settings(&dir)),
        Err("the dependency `never-added` could not be found in `dependencies`".to_string()),
        "removing a crate the package never had",
    )
    .expect("a crate that is not there is refused by name");
    std::fs::remove_dir_all(&dir).ok();
}

fn written(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().expect("a file sits in a directory")).expect("the file's directory is created");
        std::fs::write(&path, text).expect("the file is written");
    }
}

const LIB: &str = "pub fn one() -> u32 { 1 }\n";

fn read_workspace(name: &str) -> PathBuf {
    let dir = scratch_dir(name);
    written(
        &dir,
        &[
            ("Cargo.toml", "[workspace]\nmembers = [\"app\"]\ndefault-members = [\"app\"]\nresolver = \"2\"\n"),
            (
                "app/Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nhelper = { path = \"../helper\", features = [\"fast\"] }\nrenamed = { package = \"other\", path = \"../other\" }\nmacros = { path = \"../macros\" }\n\n[build-dependencies]\nhelper = { path = \"../helper\" }\n\n[target.'cfg(unix)'.dependencies]\nnear = { path = \"../near\" }\n\n[target.'cfg(not(unix))'.dependencies]\nfar = { path = \"../far\" }\n",
            ),
            ("app/src/main.rs", "fn main() {}\n"),
            ("app/build.rs", "fn main() {}\n"),
            ("helper/Cargo.toml", "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nfast = []\nslow = []\n"),
            ("helper/src/lib.rs", LIB),
            ("other/Cargo.toml", "[package]\nname = \"other\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            ("other/src/lib.rs", LIB),
            ("near/Cargo.toml", "[package]\nname = \"near\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            ("near/src/lib.rs", LIB),
            ("far/Cargo.toml", "[package]\nname = \"far\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            ("far/src/lib.rs", LIB),
            ("macros/Cargo.toml", "[package]\nname = \"macros\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nproc-macro = true\n"),
            ("macros/src/lib.rs", "use proc_macro::TokenStream;\n\n#[proc_macro]\npub fn same(input: TokenStream) -> TokenStream {\n    input\n}\n"),
        ],
    );
    dir
}

fn package<'r>(read: &'r read::Read, name: &str) -> &'r read::Package {
    read.packages.iter().find(|p| p.name == name).expect("the package was read")
}

fn used(read: &read::Read, package: &read::Package) -> Vec<(String, String, Vec<read::Edge>)> {
    package.groups.iter().map(|g| (read.packages[g.to].name.clone(), g.extern_name.clone(), g.edges.clone())).collect()
}

fn plain_edge(build: bool) -> read::Edge {
    read::Edge { build, transitive: true, platform: true, active: read::Facing { normal: true, host: true } }
}

#[test]
fn a_workspace_is_read_as_cargo_resolves_it() {
    let dir = read_workspace("read");
    let read = read::read(&Scope::Directory(dir.clone()), &plain_compiler(&terminal()).expect("spore provides its toolchain"), &spore_settings(&dir))
        .expect("spore reads the scratch workspace");
    let (present, absent) = if cfg!(unix) { ("near", "far") } else { ("far", "near") };
    let mut names: Vec<&str> = read.packages.iter().map(|p| p.name.as_str()).collect();
    names.sort();
    let mut wanted = vec!["app", "helper", "macros", "other", present];
    wanted.sort();
    is(names.contains(&absent), false, "whether the dependency for another platform is read")
        .expect("a dependency whose cfg does not hold on this host is never read");
    is(names, wanted, "the packages read").expect("the member and every dependency it uses on this host are read");

    let app = package(&read, "app");
    let mut groups = used(&read, app);
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    let mut wanted = vec![
        ("helper".to_string(), "helper".to_string(), vec![plain_edge(false), plain_edge(true)]),
        ("macros".to_string(), "macros".to_string(), vec![plain_edge(false)]),
        ("other".to_string(), "renamed".to_string(), vec![plain_edge(false)]),
        (present.to_string(), present.to_string(), vec![plain_edge(false)]),
    ];
    wanted.sort_by(|a, b| a.0.cmp(&b.0));
    is(groups, wanted, "what app uses")
        .expect("helper is used both as a dependency and as a build dependency under its own name, other under the name app renames it to");

    let helper = package(&read, "helper");
    is(helper.features.clone(), read::Facing { normal: vec!["fast".to_string()], host: Vec::new() }, "helper's features")
        .expect("the dependency asks for fast and the build dependency for nothing, and the two are kept apart");
    is(helper.declared_features.clone(), vec!["fast".to_string(), "slow".to_string()], "the features helper declares")
        .expect("every feature helper declares is read, enabled or not");

    let kinds: Vec<(String, read::Kind)> = app.targets.iter().map(|t| (t.name.clone(), t.kind.clone())).collect();
    is(kinds, vec![("app".to_string(), read::Kind::Bin), ("build-script-build".to_string(), read::Kind::Script)], "app's targets")
        .expect("app is a binary with a build script");
    is(
        helper.targets.iter().map(|t| t.kind.clone()).collect::<Vec<_>>(),
        vec![read::Kind::Lib { crate_types: vec!["lib".to_string()], proc_macro: false }],
        "helper's targets",
    )
    .expect("helper is a plain library");
    std::fs::remove_dir_all(&dir).ok();
}

mod from_a_workspace_is_read_as_cargo_resolves_it {
    use super::*;
    use crate::units::{Role, Units};

    type Described = (String, String, bool, Role, Vec<String>);

    fn described(read: &read::Read, units: &Units, at: usize) -> Described {
        let unit = &units.units[at];
        let package = &read.packages[unit.package];
        (package.name.clone(), package.targets[unit.target].name.clone(), unit.run, unit.role, unit.features.clone())
    }

    fn unit_of(name: &str, target: &str, run: bool, role: Role, features: &[&str]) -> Described {
        (name.to_string(), target.to_string(), run, role, features.iter().map(|f| f.to_string()).collect())
    }

    #[test]
    fn every_unit_takes_the_role_cargo_gives_it() {
        let dir = read_workspace("units");
        let read = read::read(&Scope::Directory(dir.clone()), &plain_compiler(&terminal()).expect("spore provides its toolchain"), &spore_settings(&dir))
            .expect("spore reads the scratch workspace");
        let units = crate::units::units(&read, workspace::Task::Build).expect("spore plans the scratch workspace");
        let present = if cfg!(unix) { "near" } else { "far" };
        let mut all: Vec<Described> = (0..units.units.len()).map(|at| described(&read, &units, at)).collect();
        all.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        let mut wanted = vec![
            unit_of("app", "app", false, Role::Normal, &[]),
            unit_of("app", "build-script-build", true, Role::Script, &[]),
            unit_of("app", "build-script-build", false, Role::Script, &[]),
            unit_of("helper", "helper", false, Role::Normal, &["fast"]),
            unit_of("helper", "helper", false, Role::Host, &[]),
            unit_of("macros", "macros", false, Role::Host, &[]),
            unit_of("other", "other", false, Role::Normal, &[]),
            unit_of(present, present, false, Role::Normal, &[]),
        ];
        wanted.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        is(all, wanted, "the units of the scratch workspace")
            .expect("helper compiles once for app with fast and once for app's build script with nothing, the proc macro for the host, and other, used only by app, once");

        let mut edges: Vec<(Described, Described, Option<String>)> = Vec::new();
        for (at, unit) in units.units.iter().enumerate() {
            for dep in &unit.deps {
                edges.push((described(&read, &units, at), described(&read, &units, dep.unit), dep.extern_name.clone()));
            }
        }
        edges.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        let app = unit_of("app", "app", false, Role::Normal, &[]);
        let run = unit_of("app", "build-script-build", true, Role::Script, &[]);
        let script = unit_of("app", "build-script-build", false, Role::Script, &[]);
        let mut wanted = vec![
            (app.clone(), unit_of("helper", "helper", false, Role::Normal, &["fast"]), Some("helper".to_string())),
            (app.clone(), unit_of("macros", "macros", false, Role::Host, &[]), Some("macros".to_string())),
            (app.clone(), unit_of("other", "other", false, Role::Normal, &[]), Some("renamed".to_string())),
            (app.clone(), unit_of(present, present, false, Role::Normal, &[]), Some(present.to_string())),
            (app.clone(), run.clone(), None),
            (run, script.clone(), None),
            (script, unit_of("helper", "helper", false, Role::Host, &[]), Some("helper".to_string())),
        ];
        wanted.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        is(edges, wanted, "what each unit depends on")
            .expect("app links its four libraries under the names it uses and runs its build script first, and the build script links the host's helper");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn only_a_unit_whose_functions_are_loaded_is_asked_to_keep_them() {
        let dir = read_workspace("kept-by-role");
        let call = terminal();
        let plain = plain_compiler(&call).expect("spore provides its toolchain");
        let keep = format!("-Cllvm-args={}", clif_module::FLAG);
        let keeping = Compiler { rustflags: vec![keep.clone()], ..plain_compiler(&call).expect("spore provides its toolchain") };
        let settings = spore_settings(&dir);
        let read = read::read(&Scope::Directory(dir.clone()), &plain, &settings).expect("spore reads the scratch workspace");
        let units = crate::units::units(&read, workspace::Task::Build).expect("spore plans the scratch workspace");
        let plan = crate::command::Plan::new(&read, &units, &keeping, &call, 1);
        let asked = |keeping: bool| {
            let mut asked: Vec<Described> =
                (0..units.units.len()).filter(|&at| plan.rustflags(&units.units[at]).contains(&keep) == keeping).map(|at| described(&read, &units, at)).collect();
            asked.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
            asked
        };
        let present = if cfg!(unix) { "near" } else { "far" };
        let sorted = |mut list: Vec<Described>| {
            list.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
            list
        };
        is(
            asked(true),
            sorted(vec![
                unit_of("app", "app", false, Role::Normal, &[]),
                unit_of("helper", "helper", false, Role::Normal, &["fast"]),
                unit_of("other", "other", false, Role::Normal, &[]),
                unit_of(present, present, false, Role::Normal, &[]),
            ]),
            "the units asked to keep their functions",
        )
        .expect("every library and binary built for the target keeps its functions");
        is(
            asked(false),
            sorted(vec![
                unit_of("app", "build-script-build", true, Role::Script, &[]),
                unit_of("app", "build-script-build", false, Role::Script, &[]),
                unit_of("helper", "helper", false, Role::Host, &[]),
                unit_of("macros", "macros", false, Role::Host, &[]),
            ]),
            "the units not asked",
        )
        .expect("the build script, the proc macro and helper built for the host keep nothing, since nothing loads them");
        std::fs::remove_dir_all(&dir).ok();
    }

    mod from_every_unit_takes_the_role_cargo_gives_it {
        use super::*;

        const HELPER_SCRIPT: &str = "fn main() {\n    println!(\"cargo:value=from-helper\");\n    println!(\"cargo:rustc-cfg=helper_built\");\n    println!(\"cargo:rustc-check-cfg=cfg(helper_built)\");\n    println!(\"cargo:rustc-env=HELPER_NOTE=noted\");\n}\n";
        const HELPER_LIB: &str = "pub fn fast() -> bool { cfg!(feature = \"fast\") }\npub fn slow() -> bool { cfg!(feature = \"slow\") }\npub fn note() -> &'static str { env!(\"HELPER_NOTE\") }\npub fn built() -> bool { cfg!(helper_built) }\n";
        const APP_SCRIPT: &str = "fn main() {\n    let dep = std::env::var(\"DEP_HELPERLINKS_VALUE\").unwrap();\n    let os = std::env::var(\"CARGO_CFG_TARGET_OS\").unwrap();\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(std::path::Path::new(&out).join(\"generated.rs\"), format!(\"pub const FROM_DEP: &str = {dep:?};\\npub const OS: &str = {os:?};\\n\")).unwrap();\n    println!(\"cargo:rustc-cfg=app_built\");\n    println!(\"cargo:rustc-check-cfg=cfg(app_built)\");\n}\n";
        const APP_MAIN: &str = "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n\nfn main() {\n    println!(\"fast={} slow={} note={} dep={FROM_DEP} os={OS} renamed={} macro={} app_built={} helper_built={}\", helper::fast(), helper::slow(), helper::note(), renamed::one(), macros::same!(7), cfg!(app_built), helper::built());\n}\n";

        fn built_workspace(name: &str, feature: &str) -> PathBuf {
            let dir = read_workspace(name);
            let app = format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nhelper = {{ path = \"../helper\", features = [\"{feature}\"] }}\nrenamed = {{ package = \"other\", path = \"../other\" }}\nmacros = {{ path = \"../macros\" }}\n\n[build-dependencies]\nhelper = {{ path = \"../helper\" }}\n"
            );
            written(
                &dir,
                &[
                    ("app/Cargo.toml", app.as_str()),
                    ("app/build.rs", APP_SCRIPT),
                    ("app/src/main.rs", APP_MAIN),
                    ("helper/Cargo.toml", "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2021\"\nlinks = \"helperlinks\"\n\n[features]\nfast = []\nslow = []\n"),
                    ("helper/build.rs", HELPER_SCRIPT),
                    ("helper/src/lib.rs", HELPER_LIB),
                ],
            );
            dir
        }

        fn printed_by_spore(dir: &Path) -> String {
            let compiler = spore_compiler(&terminal()).expect("spore provides its toolchain and builds its code generator");
            let built = workspace::build(workspace::Task::Run, &Scope::Directory(dir.to_path_buf()), &compiler, &spore_settings(dir))
                .expect("spore builds the scratch workspace");
            let ran = workspace::process(&built, &[]).expect("spore made one binary").output().expect("the binary runs");
            String::from_utf8_lossy(&ran.stdout).into_owned()
        }

        fn printed_by_cargo(dir: &Path) -> String {
            let mut cargo = nightly_cargo("run", dir);
            finished(cargo.arg("--quiet"), dir).expect("cargo runs the scratch workspace").0
        }

        #[test]
        fn a_built_program_sees_what_cargo_would_give_it() {
            let os = std::env::consts::OS;
            let dir = built_workspace("sees", "fast");
            let wanted = format!("fast=true slow=false note=noted dep=from-helper os={os} renamed=1 macro=7 app_built=true helper_built=true\n");
            is(printed_by_cargo(&dir), wanted.clone(), "what the program prints when cargo builds it")
                .expect("cargo gives the program its features, its scripts' cfgs and environment, the metadata passed through links, and its renamed and proc-macro dependencies");
            is(printed_by_spore(&dir), wanted, "what the same program prints when spore builds it")
                .expect("spore gives the program everything cargo gives it");
            std::fs::remove_dir_all(&dir).ok();

            let dir = built_workspace("sees-slow", "slow");
            is(printed_by_spore(&dir), format!("fast=false slow=true note=noted dep=from-helper os={os} renamed=1 macro=7 app_built=true helper_built=true\n"), "the program when app asks helper for slow")
                .expect("the feature app asks for is the one helper compiles with");
            std::fs::remove_dir_all(&dir).ok();
        }

        mod from_a_built_program_sees_what_cargo_would_give_it {
            use super::*;

            fn rebuilt(dir: &Path, compiler: &Compiler) -> (usize, Vec<String>) {
                let built = workspace::build(workspace::Task::Build, &Scope::Directory(dir.to_path_buf()), compiler, &spore_settings(dir))
                    .expect("spore builds the scratch workspace");
                let mut crates: Vec<String> = built
                    .compiles
                    .iter()
                    .filter_map(|line| line.split_once("--crate-name ").map(|(_, rest)| rest.split_whitespace().next().unwrap_or_default().to_string()))
                    .collect();
                crates.sort();
                (built.ran, crates)
            }

            #[test]
            fn a_second_build_runs_nothing_and_an_edited_file_reruns_only_what_stands_on_it() {
                let compiler = spore_compiler(&terminal()).expect("spore provides its toolchain and builds its code generator");
                let dir = built_workspace("fresh", "fast");
                let (first, _) = rebuilt(&dir, &compiler);
                let (second, _) = rebuilt(&dir, &compiler);
                is((first, second), (11, 0), "the steps run by a first build and by a second of the same workspace")
                    .expect("the first build runs all eleven steps and the second finds every one of them fresh");

                let lib = dir.join("helper").join("src").join("lib.rs");
                let text = std::fs::read_to_string(&lib).expect("helper's library reads");
                std::fs::write(&lib, format!("{text}\n")).expect("helper's library is edited");
                let wanted = ["app", "build_script_build", "helper", "helper"].map(str::to_string).to_vec();
                is(rebuilt(&dir, &compiler), (7, wanted), "the steps run after helper's library changes")
                    .expect("helper's two script runs and two libraries rebuild, then app's build script, its run and app; other, macros and helper's two script compiles stay fresh");
                std::fs::remove_dir_all(&dir).ok();
            }
        }
    }
}
