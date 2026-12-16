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
    pub why: String,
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

pub fn failures(stdout: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, Vec<&str>)> = Vec::new();
    let mut reading = false;
    for line in stdout.lines() {
        if let Some(path) = line.strip_prefix("---- ").and_then(|rest| rest.strip_suffix(" stdout ----")) {
            found.push((path.to_string(), Vec::new()));
            reading = true;
        } else if line == "failures:" || line.starts_with("test result: ") {
            reading = false;
        } else if reading && !line.starts_with("note: run with `RUST_BACKTRACE=1`") {
            found.last_mut().expect("a block is read only after its heading").1.push(line);
        }
    }
    found.into_iter().map(|(path, lines)| (path, lines.join("\n").trim().to_string())).collect()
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

pub fn point_at(path: &Path, packages: &BTreeMap<String, PathBuf>) -> Option<Point> {
    let (package, root) = packages.iter().filter(|(_, root)| path.starts_with(root)).max_by_key(|(_, root)| root.components().count())?;
    let within = match path.is_file() {
        true => crate::sandbox::module_of(root, &path.with_extension("rs").display().to_string()).unwrap_or_default(),
        false => String::new(),
    };
    Some(Point { package: package.clone(), root: root.clone(), within })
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
        .args(["--no-run", "--tests", "--message-format", "json"])
        .args(spore::profile::Profile::Tested.cargo_args())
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
        let said = String::from_utf8_lossy(&output.stdout);
        let failed = failures(&said);
        for (path, outcome) in outcomes(&said) {
            if path.ends_with(WRAPPED) || at.is_some_and(|p| !p.holds(&package, &path)) {
                continue;
            }
            let why = failed.iter().find(|(failing, _)| *failing == path).map(|(_, why)| why.clone()).unwrap_or_default();
            ran.push(Ran { package: package.clone(), source: binary.source.clone(), path, outcome, why });
        }
    }
    Ok(ran)
}

pub type Tree = BTreeMap<String, BTreeMap<String, Vec<(usize, String, Outcome, String)>>>;

pub fn grouped(scanned: &[Scanned], ran: &[Ran], sapling: &[String]) -> Tree {
    let mut tree = Tree::new();
    for one in ran.iter().filter(|r| !sapling.iter().any(|n| r.path.rsplit("::").next() == Some(n))) {
        let at = scanned.iter().find(|s| s.package == one.package && s.path == one.path);
        let (file, line, name) = match at {
            Some(s) => (s.file.clone(), s.line, one.path.rsplit("::").next().unwrap_or(&one.path).to_string()),
            None => (one.source.clone(), 0, one.path.clone()),
        };
        tree.entry(one.package.clone()).or_default().entry(file).or_default().push((line, name, one.outcome, one.why.clone()));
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
            for (_, name, outcome, why) in tests {
                out.push_str(&format!("    {name:<72} {}\n", outcome.word()));
                for line in why.lines() {
                    out.push_str(&format!("        {line}\n"));
                }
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
            for (_, name, outcome, why) in tests {
                out.push_str(&format!("    - {} {name}\n", mark(*outcome)));
                for line in why.lines() {
                    out.push_str(&format!("      {line}\n"));
                }
            }
        }
    }
    out.push_str(&format!("\n{}\n", tally(tree)));
    out
}
