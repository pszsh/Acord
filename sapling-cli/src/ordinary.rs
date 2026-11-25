use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::SourceFile;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scanned {
    pub package: String,
    pub path: String,
    pub file: String,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    Ignored,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Outcome::Passed => "passed",
            Outcome::Failed => "failed",
            Outcome::Ignored => "ignored",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    pub package: String,
    pub source: String,
    pub path: String,
    pub outcome: Outcome,
}

const WRAPPED: &str = "_must_come_out_false";

pub fn find(files: &[SourceFile], sapling: &[String]) -> Result<Vec<Scanned>, String> {
    let mut owners: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut out = Vec::new();
    for file in files {
        let root = crate::paths::crate_root(Path::new(&file.module))?;
        let package = match owners.get(&root) {
            Some(p) => p.clone(),
            None => {
                let p = crate::sandbox::package_name(&root)?;
                owners.insert(root.clone(), p.clone());
                p
            }
        };
        out.extend(in_file(file, &package, &root).into_iter().filter(|s| !sapling.iter().any(|n| s.path.rsplit("::").next() == Some(n))));
    }
    Ok(out)
}

pub fn in_file(file: &SourceFile, package: &str, root: &Path) -> Vec<Scanned> {
    let Ok(parsed) = syn::parse_file(&file.text) else { return Vec::new() };
    let Some(module) = crate::sandbox::module_of(root, &file.module) else { return Vec::new() };
    let relative = Path::new(&file.module).strip_prefix(root).map(|p| p.display().to_string()).unwrap_or_else(|_| file.module.clone());
    let mut out = Vec::new();
    walk(&parsed.items, &module, &mut |path, line| out.push(Scanned { package: package.to_string(), path, file: relative.clone(), line }));
    out
}

fn walk(items: &[syn::Item], module: &str, found: &mut dyn FnMut(String, usize)) {
    let within = |name: &str| if module.is_empty() { name.to_string() } else { format!("{module}::{name}") };
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    walk(inner, &within(&m.ident.to_string()), found);
                }
            }
            syn::Item::Fn(f) if f.attrs.iter().any(|a| a.path().is_ident("test")) => found(within(&f.sig.ident.to_string()), f.sig.ident.span().start().line),
            _ => {}
        }
    }
}

pub fn outcomes(stdout: &str) -> Vec<(String, Outcome)> {
    stdout
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("test ")?;
            let (path, said) = rest.split_once(" ... ")?;
            if path.contains(' ') {
                return None;
            }
            let outcome = match said.split(',').next()?.trim() {
                "ok" => Outcome::Passed,
                "FAILED" => Outcome::Failed,
                "ignored" => Outcome::Ignored,
                _ => return None,
            };
            Some((path.to_string(), outcome))
        })
        .collect()
}

struct Binary {
    executable: PathBuf,
    root: PathBuf,
    source: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub package: String,
    pub root: PathBuf,
    pub within: String,
}

impl Point {
    pub fn holds(&self, package: &str, path: &str) -> bool {
        package == self.package && (self.within.is_empty() || path == self.within || path.starts_with(&format!("{}::", self.within)))
    }

    pub fn holds_seed(&self, seed: &crate::stage::Planted) -> bool {
        let Some(module) = crate::sandbox::module_of(&self.root, &seed.source) else { return false };
        let name = seed.path.rsplit("::").next().unwrap_or_default();
        let path = if module.is_empty() { name.to_string() } else { format!("{module}::{name}") };
        self.holds(&self.package, &path)
    }
}

pub fn packages(files: &[SourceFile]) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut out = BTreeMap::new();
    for file in files {
        let root = crate::paths::crate_root(Path::new(&file.module))?;
        if !out.values().any(|r| *r == root) {
            out.insert(crate::sandbox::package_name(&root)?, root);
        }
    }
    Ok(out)
}

pub fn point(named: &str, packages: &BTreeMap<String, PathBuf>) -> Option<Point> {
    if named.ends_with(".rs") {
        let file = std::fs::canonicalize(named).ok()?;
        let (package, root) = packages.iter().find(|(_, root)| file.starts_with(root))?;
        let within = crate::sandbox::module_of(root, &file.display().to_string())?;
        return Some(Point { package: package.clone(), root: root.clone(), within });
    }
    let (package, within) = named.split_once("::").unwrap_or((named, ""));
    packages.get(package).map(|root| Point { package: package.to_string(), root: root.clone(), within: within.to_string() })
}

fn binaries(plot: &Path, at: Option<&Point>) -> Result<Vec<Binary>, String> {
    let reach: Vec<&str> = match at {
        Some(point) => vec!["-p", point.package.as_str()],
        None => vec!["--workspace"],
    };
    let built = Command::new("cargo")
        .arg("test")
        .args(&reach)
        .args(["--no-run", "--lib", "--bins", "--tests", "--message-format", "json"])
        .current_dir(plot)
        .output()
        .map_err(|e| format!("cargo would not start: {e}"))?;
    if !built.status.success() {
        let said = String::from_utf8_lossy(&built.stdout);
        let errors: Vec<String> = said
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|m| m.get("message").and_then(|m| m.get("rendered")).and_then(|r| r.as_str()).map(str::to_string))
            .collect();
        return Err(format!("the ordinary tests did not build:\n{}{}", errors.join(""), String::from_utf8_lossy(&built.stderr)));
    }
    Ok(test_binaries(&String::from_utf8_lossy(&built.stdout)))
}

fn test_binaries(said: &str) -> Vec<Binary> {
    said.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m.get("reason").and_then(|r| r.as_str()) == Some("compiler-artifact"))
        .filter(|m| m.get("profile").and_then(|p| p.get("test")).and_then(|t| t.as_bool()) == Some(true))
        .filter_map(|m| {
            let executable = m.get("executable")?.as_str()?;
            let manifest = m.get("manifest_path")?.as_str()?;
            let root = Path::new(manifest).parent()?.to_path_buf();
            let source = m.get("target")?.get("src_path")?.as_str()?;
            let source = Path::new(source).strip_prefix(&root).ok()?.display().to_string();
            Some(Binary { executable: PathBuf::from(executable), root, source })
        })
        .collect()
}

pub fn run(plot: &Path, at: Option<&Point>) -> Result<Vec<Ran>, String> {
    let mut ran = Vec::new();
    for binary in binaries(plot, at)? {
        let package = crate::sandbox::package_name(&binary.root)?;
        let filter: Vec<&str> = at.map(|p| p.within.as_str()).filter(|w| !w.is_empty()).into_iter().collect();
        let output = Command::new(&binary.executable)
            .args(&filter)
            .current_dir(&binary.root)
            .env("CARGO_MANIFEST_DIR", &binary.root)
            .output()
            .map_err(|e| format!("{} would not start: {e}", binary.executable.display()))?;
        for (path, outcome) in outcomes(&String::from_utf8_lossy(&output.stdout)) {
            if path.ends_with(WRAPPED) || at.is_some_and(|p| !p.holds(&package, &path)) {
                continue;
            }
            ran.push(Ran { package: package.clone(), source: binary.source.clone(), path, outcome });
        }
    }
    Ok(ran)
}

pub type Tree = BTreeMap<String, BTreeMap<String, Vec<(usize, String, Outcome)>>>;

pub fn grouped(scanned: &[Scanned], ran: &[Ran], sapling: &[String]) -> Tree {
    let mut tree = Tree::new();
    for one in ran.iter().filter(|r| !sapling.iter().any(|n| r.path.rsplit("::").next() == Some(n))) {
        let at = scanned.iter().find(|s| s.package == one.package && s.path == one.path);
        let (file, line, name) = match at {
            Some(s) => (s.file.clone(), s.line, one.path.rsplit("::").next().unwrap_or(&one.path).to_string()),
            None => (one.source.clone(), 0, one.path.clone()),
        };
        tree.entry(one.package.clone()).or_default().entry(file).or_default().push((line, name, one.outcome));
    }
    for files in tree.values_mut() {
        for tests in files.values_mut() {
            tests.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        }
    }
    tree
}

fn counted(tree: &Tree) -> (usize, usize, usize) {
    let all = || tree.values().flat_map(|f| f.values()).flatten();
    let of = |o: Outcome| all().filter(|t| t.2 == o).count();
    (of(Outcome::Passed), of(Outcome::Failed), of(Outcome::Ignored))
}

pub fn passed(tree: &Tree) -> bool {
    counted(tree).1 == 0
}

fn tally(tree: &Tree) -> String {
    let (passed, failed, ignored) = counted(tree);
    format!("ordinary: {passed} passed; {failed} failed; {ignored} ignored")
}

pub fn text(tree: &Tree) -> String {
    let mut out = String::from("ordinary tests\n");
    for (package, files) in tree {
        out.push_str(&format!("\n{package}\n"));
        for (file, tests) in files {
            out.push_str(&format!("  {file}\n"));
            for (_, name, outcome) in tests {
                out.push_str(&format!("    {name:<72} {}\n", outcome.word()));
            }
        }
    }
    out.push_str(&format!("\n{}\n", tally(tree)));
    out
}

pub fn markdown(tree: &Tree) -> String {
    let mark = |o: Outcome| match o {
        Outcome::Passed => "✓",
        Outcome::Failed => "✗",
        Outcome::Ignored => "–",
    };
    let mut out = String::from("\n## Ordinary tests\n\n");
    for (package, files) in tree {
        out.push_str(&format!("- {package}\n"));
        for (file, tests) in files {
            out.push_str(&format!("  - {file}\n"));
            for (_, name, outcome) in tests {
                out.push_str(&format!("    - {} {name}\n", mark(*outcome)));
            }
        }
    }
    out.push_str(&format!("\n{}\n", tally(tree)));
    out
}

fn source(text: &str) -> SourceFile {
    SourceFile { module: "/plot/src/fonts.rs".to_string(), text: text.to_string(), publishable: true }
}

const TESTED: &str = "fn helper() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn second_in_name() {}\n    #[test]\n    fn first_in_name() {}\n}\n";

fn finds(text: &str) -> Result<(), String> {
    let got: Vec<(String, usize)> = in_file(&source(text), "plot", Path::new("/plot")).into_iter().map(|s| (s.path, s.line)).collect();
    let wanted = vec![("fonts::tests::second_in_name".to_string(), 5), ("fonts::tests::first_in_name".to_string(), 7)];
    if got == wanted {
        return Ok(());
    }
    Err(format!("the tests found in a file's test module, with their lines: got {got:?}, wanted {wanted:?}"))
}

#[sapling::seed(in_file)]
fn tests_in_a_test_module_are_found_in_source_order_under_their_module_path() -> Result<(), String> {
    finds(TESTED)
}

#[sapling::breaks(tests_in_a_test_module_are_found_in_source_order_under_their_module_path)]
fn functions_not_marked_test_are_not_found() -> Result<(), String> {
    finds(&TESTED.replace("#[test]\n", ""))
}

const RAN: &str = "running 3 tests\ntest fonts::tests::a ... ok\ntest fonts::tests::b ... FAILED\ntest fonts::tests::c ... ignored, slow\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored\n";

fn reads(stdout: &str) -> Result<(), String> {
    let got = outcomes(stdout);
    let wanted = vec![("fonts::tests::a".to_string(), Outcome::Passed), ("fonts::tests::b".to_string(), Outcome::Failed), ("fonts::tests::c".to_string(), Outcome::Ignored)];
    if got == wanted {
        return Ok(());
    }
    Err(format!("the outcomes read from a test binary's output: got {got:?}, wanted {wanted:?}"))
}

#[sapling::seed(outcomes)]
fn each_test_line_a_binary_prints_is_read_as_passed_failed_or_ignored() -> Result<(), String> {
    reads(RAN)
}

#[sapling::breaks(each_test_line_a_binary_prints_is_read_as_passed_failed_or_ignored)]
fn doc_test_lines_are_not_ordinary_tests() -> Result<(), String> {
    reads(&RAN.replace("test fonts::tests::", "test src/fonts.rs - "))
}

fn reaches(named: &str) -> Result<(), String> {
    let packages: BTreeMap<String, PathBuf> = [("acord-viewport".to_string(), PathBuf::from("/plot/viewport"))].into();
    let at = point(named, &packages).ok_or_else(|| format!("{named} names no place in a plot holding acord-viewport"))?;
    let got: Vec<bool> = [("acord-viewport", "fonts::tests::a"), ("acord-viewport", "fonts"), ("acord-viewport", "fonts_more::b"), ("foundry", "fonts::tests::a")].iter().map(|(p, path)| at.holds(p, path)).collect();
    let wanted = vec![true, true, false, false];
    if got == wanted {
        return Ok(());
    }
    Err(format!("whether {named} holds fonts::tests::a, fonts, fonts_more::b, then foundry's fonts::tests::a: got {got:?}, wanted {wanted:?}"))
}

#[sapling::seed(point)]
fn a_place_in_the_tree_holds_the_tests_under_its_module_and_nothing_beside_it() -> Result<(), String> {
    reaches("acord-viewport::fonts")
}

#[sapling::breaks(a_place_in_the_tree_holds_the_tests_under_its_module_and_nothing_beside_it)]
fn a_place_must_start_with_a_package_of_the_plot() -> Result<(), String> {
    reaches("viewport::fonts")
}

fn reaches_the_seed_in(source: &str) -> Result<(), String> {
    let packages: BTreeMap<String, PathBuf> = [("acord-viewport".to_string(), PathBuf::from("/plot/viewport")), ("foundry".to_string(), PathBuf::from("/plot/foundry"))].into();
    let at = point("acord-viewport", &packages).ok_or("acord-viewport names no place in the plot")?;
    let seed = crate::stage::Planted { label: "with_bundled".to_string(), path: "fonts::with_bundled".to_string(), within: "fonts::with_bundled".to_string(), source: source.to_string() };
    match at.holds_seed(&seed) {
        true => Ok(()),
        false => Err(format!("whether the place acord-viewport reaches the seed fonts::with_bundled in {source}: got false, wanted true")),
    }
}

#[sapling::seed(point)]
fn a_package_reaches_a_seed_in_its_own_sources_however_the_seed_path_is_spelled() -> Result<(), String> {
    reaches_the_seed_in("/plot/viewport/src/fonts.rs")
}

#[sapling::breaks(a_package_reaches_a_seed_in_its_own_sources_however_the_seed_path_is_spelled)]
fn a_package_does_not_reach_a_seed_in_another_package() -> Result<(), String> {
    reaches_the_seed_in("/plot/foundry/src/fonts.rs")
}

fn artifact(name: &str, test: bool) -> String {
    format!(
        r#"{{"reason":"compiler-artifact","manifest_path":"/plot/Cargo.toml","target":{{"name":"{name}","src_path":"/plot/src/main.rs"}},"profile":{{"test":{test}}},"executable":"/plot/target/debug/{name}"}}"#
    )
}

fn runs_only(said: &str) -> Result<(), String> {
    let got: Vec<PathBuf> = test_binaries(said).into_iter().map(|b| b.executable).collect();
    let wanted = vec![PathBuf::from("/plot/target/debug/agent-1f2e")];
    if got == wanted {
        return Ok(());
    }
    Err(format!("the binaries run as tests: got {got:?}, wanted {wanted:?}"))
}

#[sapling::seed(test_binaries)]
fn only_artifacts_built_as_tests_are_run_and_the_program_itself_is_not() -> Result<(), String> {
    runs_only(&format!("{}\n{}\n", artifact("agent", false), artifact("agent-1f2e", true)))
}

#[sapling::breaks(only_artifacts_built_as_tests_are_run_and_the_program_itself_is_not)]
fn a_program_built_as_a_test_is_run() -> Result<(), String> {
    runs_only(&format!("{}\n{}\n", artifact("agent", true), artifact("agent-1f2e", true)))
}
