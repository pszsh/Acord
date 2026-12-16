use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use acord_core::interp::{Interpreter, Value};

use crate::reach::{Place, Reached};
use crate::structure::{check, Check, GrowthId, Item, NodeId, Tests};
use crate::session::Entry;
use crate::test_file::{Block, Entry as Part, Kind, Numbered, TestFile};

pub struct Planted {
    pub test: TestFile,
    pub place: Place,
    pub reached: Reached,
    pub chosen: bool,
}

pub fn test_files(root: &Path, files: &[crate::SourceFile]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let mut out = Vec::new();
    for file in files {
        let source = PathBuf::from(&file.module);
        let beside = source.with_extension(crate::test_file::EXTENSION);
        let staged = source
            .strip_prefix(root)
            .ok()
            .map(|rest| root.join(crate::paths::STAGE).join(rest).with_extension(crate::test_file::EXTENSION));
        match (beside.is_file(), staged.as_ref().filter(|s| s.is_file())) {
            (true, Some(staged)) => {
                return Err(format!(
                    "{} has tests in two places, {} and {}. Keep one.",
                    source.display(),
                    beside.display(),
                    staged.display()
                ));
            }
            (true, None) => out.push((source, beside)),
            (false, Some(staged)) => out.push((source, staged.clone())),
            (false, None) => {}
        }
    }
    Ok(out)
}

pub fn plant(root: &Path, files: &[crate::SourceFile], within: Option<&Path>) -> Result<Vec<Planted>, String> {
    let mut found = Vec::new();
    for (source, test) in test_files(root, files)? {
        let chosen = within.is_none_or(|within| source.starts_with(within) || test.starts_with(within));
        found.push((Place::of(&source)?, test, chosen));
    }
    let crates: BTreeSet<PathBuf> = found.iter().filter(|(_, _, chosen)| *chosen).map(|(place, _, _)| place.crate_root.clone()).collect();
    let mut planted = Vec::new();
    for (place, test, chosen) in found {
        if !crates.contains(&place.crate_root) {
            continue;
        }
        let test = crate::test_file::read(&test)?;
        let reached = crate::reach::reach(&test, &place)?;
        planted.push(Planted { test, place, reached, chosen });
    }
    Ok(planted)
}

pub struct Loaded {
    pub libraries: BTreeMap<PathBuf, Arc<dyn acord_scion::Symbols>>,
    pub held: std::fs::File,
}

pub fn staged_at(root: &Path) -> Result<PathBuf, String> {
    Ok(crate::paths::cache_dir(root)?.join(format!("{}.b", root.file_name().and_then(|n| n.to_str()).unwrap_or("plot"))))
}

pub fn build(root: &Path, stage: &Path, planted: &[Planted]) -> Result<Loaded, String> {
    let into = staged_at(root)?;
    let held = crate::sandbox::held(&into)?;
    let fresh = into.with_extension("next");
    crate::sandbox::copied(root, &fresh)?;
    let staged = |path: &Path| -> Result<PathBuf, String> {
        path.strip_prefix(root)
            .map(|rest| fresh.join(rest))
            .map_err(|_| format!("{} sits outside {}", path.display(), root.display()))
    };
    let crates: BTreeSet<PathBuf> = planted.iter().map(|p| p.place.crate_root.clone()).collect();
    for planted in planted {
        for (beside, module) in &planted.reached.modules {
            append(&staged(beside)?, module)?;
        }
    }
    for crate_root in &crates {
        let lib = ["lib.rs", "main.rs"]
            .iter()
            .map(|file| crate_root.join("src").join(file))
            .find(|file| file.is_file())
            .ok_or_else(|| format!("{} has no src/lib.rs or src/main.rs, so its tests have nothing to load", crate_root.display()))?;
        let binary = lib.ends_with("main.rs");
        let fields: BTreeSet<String> = planted
            .iter()
            .filter(|p| &p.place.crate_root == crate_root)
            .flat_map(|p| crate::reach::cordial_texts(&p.test))
            .flat_map(|text| crate::reach::fields_read(&text))
            .collect();
        let dependencies = crate::reach::dependency_field_readers(crate_root, root, &fields)?;
        let root_text = std::fs::read_to_string(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
        append(&staged(&lib)?, &crate::reach::abi_module(&crate_name_of(planted, crate_root)?, &dependencies, crate::reach::without_std(&root_text)))?;
        for (source, readers) in crate::reach::field_readers(crate_root, &fields)? {
            append(&staged(&source)?, &readers)?;
        }
        let manifest = staged(&crate_root.join("Cargo.toml"))?;
        let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let made = crate::manifest::a_library_of_its_tests(&text, &manifest, binary)?;
        std::fs::write(&manifest, made).map_err(|e| format!("{}: {e}", manifest.display()))?;
    }
    let stage_named = stage_name(&into)?;
    let feature = crate::manifest::stage_feature(&stage_named);
    let mut tested = Vec::new();
    for crate_root in &crates {
        let manifest = staged(&crate_root.join("Cargo.toml"))?;
        let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let featured = crate::manifest::with_feature(&text, &manifest, &feature)?;
        std::fs::write(&manifest, featured).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let within = crate_root.strip_prefix(root).map_err(|_| format!("{} sits outside {}", crate_root.display(), root.display()))?;
        let path = Path::new("..").join("..").join(within);
        tested.push((crate::sandbox::package_name(crate_root)?, path.display().to_string()));
    }
    for crate_root in &crates {
        let package = crate::sandbox::package_name(crate_root)?;
        loader_planted(&fresh, &stage_named, &package, &crate_name_of(planted, crate_root)?, &tested, &feature)?;
    }
    crate::sandbox::settled(&fresh, &into)?;
    std::fs::remove_dir_all(&fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;

    let carried = match crate::prepare::declared(stage) {
        Some(said) => Some(crate::prepare::run(root, &said).map_err(|why| {
            crate::codes::refused(crate::codes::Code::NotPrepared, "Running .sapling/prepare failed.", &[why])
        })?),
        None => None,
    };
    let target = crate::paths::target_dir(root)?;
    let mut libraries: BTreeMap<PathBuf, Arc<dyn acord_scion::Symbols>> = BTreeMap::new();
    for crate_root in crates {
        let package = crate::sandbox::package_name(&crate_root)?;
        let loader = crate::manifest::loader_name(&stage_name(&into)?, &package);
        let manifest = into.join(crate::manifest::LOADERS).join(&loader).join("Cargo.toml");
        let asked = crate::building::Asked { workspace: &into, manifest: &manifest, into: &target, carried: carried.as_ref() };
        let held_at = into.with_file_name(&loader).with_extension(std::env::consts::DLL_EXTENSION);
        let library = loaded(&asked, &held_at, &crate_name_of(planted, &crate_root)?)?;
        libraries.insert(crate_root, Arc::new(library));
    }
    Ok(Loaded { libraries, held })
}

fn loaded(asked: &crate::building::Asked, held_at: &Path, crate_name: &str) -> Result<Exported, String> {
    let built = crate::building::library(asked).map_err(|why| crate::codes::refused(crate::codes::Code::StagedBuild, "The tests did not build.", &[why]))?;
    std::fs::copy(&built, held_at).map_err(|e| format!("{} to {}: {e}", built.display(), held_at.display()))?;
    let library = unsafe { libloading::Library::new(held_at) }.map_err(|e| format!("{}: {e}", held_at.display()))?;
    Ok(Exported { library, crate_name: crate_name.to_string() })
}

struct Exported {
    library: libloading::Library,
    crate_name: String,
}

impl acord_scion::Symbols for Exported {
    fn address(&self, name: &str) -> Option<*const u8> {
        let named = match crate::reach::PRELUDE_EXPORTS.contains(&name) {
            true => crate::reach::exported_for(&self.crate_name, name),
            false => name.to_string(),
        };
        self.library.address(&named)
    }
}

fn stage_name(into: &Path) -> Result<String, String> {
    into.file_stem().and_then(|s| s.to_str()).map(str::to_string).ok_or_else(|| format!("{} names no stage", into.display()))
}

fn loader_planted(plot: &Path, stage: &str, package: &str, crate_name: &str, tested: &[(String, String)], feature: &str) -> Result<(), String> {
    let name = crate::manifest::loader_name(stage, package);
    let dir = plot.join(crate::manifest::LOADERS).join(&name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (manifest, lib) = crate::manifest::loader(&name, crate_name, tested, feature);
    std::fs::write(dir.join("Cargo.toml"), manifest).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(dir.join("lib.rs"), lib).map_err(|e| format!("{}: {e}", dir.display()))?;
    let root = plot.join("Cargo.toml");
    let text = std::fs::read_to_string(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let member = format!("{}/{name}", crate::manifest::LOADERS);
    std::fs::write(&root, crate::manifest::with_member(&text, &root, &member)?).map_err(|e| format!("{}: {e}", root.display()))
}

fn crate_name_of(planted: &[Planted], crate_root: &Path) -> Result<String, String> {
    planted
        .iter()
        .find(|one| one.place.crate_root == crate_root)
        .map(|one| one.place.crate_name.clone())
        .ok_or_else(|| format!("{} has no tests planted", crate_root.display()))
}

fn append(path: &Path, text: &str) -> Result<(), String> {
    let mut held = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    held.push_str(text);
    std::fs::write(path, held).map_err(|e| format!("{}: {e}", path.display()))
}

struct Runner {
    path: PathBuf,
    library: Arc<dyn acord_scion::Symbols>,
    wrappers: Arc<[String]>,
    paths: BTreeMap<String, Vec<String>>,
    values: BTreeSet<String>,
    preamble: Vec<Numbered>,
}

struct Reaching {
    layer: acord_scion::CrateLayer,
    kind: acord_core::interp::Kind<acord_scion::Handle>,
}

impl acord_core::interp::Names for Reaching {
    fn call_path(&self, _interp: &mut Interpreter, segments: &[&str], args: &[Value], _depth: u32) -> Option<Result<Value, String>> {
        if segments.first() != Some(&"crate") {
            return None;
        }
        Some(self.layer.call_path(&self.kind, segments, args).unwrap_or_else(|| Err(format!("`{}` names no function of the program that takes these arguments", segments.join("::")))))
    }
}

const CHECKED: &str = "__sapling_check";
const WANTED: &str = "__sapling_wanted";

fn through_crate(text: &str, paths: &BTreeMap<String, Vec<String>>, values: &BTreeSet<String>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '"' {
            let start = at;
            at += 1;
            while at < chars.len() && chars[at] != '"' {
                at += if chars[at] == '\\' { 2 } else { 1 };
            }
            at = (at + 1).min(chars.len());
            out.extend(&chars[start..at]);
            continue;
        }
        let starts_word = (chars[at].is_alphabetic() || chars[at] == '_' || chars[at] == '<')
            && (at == 0 || !(chars[at - 1].is_alphanumeric() || chars[at - 1] == '_' || chars[at - 1] == '.' || chars[at - 1] == ':'));
        if starts_word {
            let rest: String = chars[at..].iter().collect();
            let ends_path = |name: &str| !rest[name.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == ':' || c == '(');
            let found = paths
                .iter()
                .filter(|(name, _)| match values.contains(*name) {
                    true => rest.starts_with(name.as_str()) && ends_path(name),
                    false => rest.starts_with(&format!("{name}(")),
                })
                .max_by_key(|(name, _)| name.len());
            if let Some((name, path)) = found {
                let called = if values.contains(name) { "()" } else { "" };
                out.push_str(&format!("crate::{}{called}", path.join("::")));
                at += name.chars().count();
                continue;
            }
        }
        out.push(chars[at]);
        at += 1;
    }
    out
}

impl Runner {
    fn at(&self, line: usize, why: &str) -> String {
        format!("{}:{line}: {why}", self.path.display())
    }

    fn judge(&self, context: &[Numbered], check: &crate::test_file::Check) -> Result<(), String> {
        let outcome = self.judged(context, check);
        for export in ["acord__obj_reset", "acord__strbuf_reset"] {
            if let Some(reset) = self.library.address(export) {
                let reset: unsafe extern "C" fn() = unsafe { std::mem::transmute(reset) };
                unsafe { reset() };
            }
        }
        outcome
    }

    fn prepared(&self, context: &[Numbered], check: &crate::test_file::Check, wanted: Option<&str>) -> Result<Interpreter, String> {
        let rewritten = |text: &str| through_crate(text, &self.paths, &self.values);
        let lines: String = self.preamble.iter().chain(context).map(|line| format!("    {}\n", rewritten(&line.text))).collect();
        let mut source = format!("fn {CHECKED}() {{\n{lines}    return {}\n}}\n", rewritten(&check.expr));
        if let Some(wanted) = wanted {
            source.push_str(&format!("fn {WANTED}() {{\n{lines}    return {}\n}}\n", rewritten(wanted)));
        }
        let mut interp = Interpreter::new();
        let layer = self.layer();
        let reaching = Reaching { kind: layer.kind(), layer };
        interp.extend(acord_core::interp::Extension::new("reaching").names(reaching)).map_err(|why| self.at(check.line, &why))?;
        interp.exec(&source).map_err(|d| self.at(check.line, &d.message))?;
        Ok(interp)
    }

    fn ran(interp: &mut Interpreter, named: &str) -> Result<Value, String> {
        interp.eval(&format!("{named}()")).map_err(|d| d.message)
    }

    fn layer(&self) -> acord_scion::CrateLayer {
        acord_scion::CrateLayer::new(self.library.clone(), self.wrappers.clone())
    }

    fn shown(&self, v: Value) -> Value {
        match v {
            Value::Array(items) => Value::Array(items.into_iter().map(|item| self.shown(item)).collect()),
            object @ Value::Object(_) => match acord_scion::handle_of(&object).and_then(|id| self.layer().debug(id)) {
                Some(text) => Value::Str(text),
                None => object,
            },
            other => other,
        }
    }

    fn judged(&self, context: &[Numbered], check: &crate::test_file::Check) -> Result<(), String> {
        let failing = check.when.as_deref().and_then(|w| w.strip_prefix("Err(").and_then(|w| w.strip_suffix(')')));
        let wanted_text = failing.or(check.when.as_deref());
        let mut interp = self.prepared(context, check, wanted_text)?;
        let got = Self::ran(&mut interp, CHECKED).map(|v| self.shown(v));
        if wanted_text.is_none() {
            return match got {
                Ok(Value::Bool(true) | Value::Void) => Ok(()),
                Ok(other) => Err(self.at(check.line, &format!("`{}` gave {}, not true", check.expr, other.display()))),
                Err(why) => Err(self.at(check.line, &why)),
            };
        }
        let wanted = Self::ran(&mut interp, WANTED).map(|v| self.shown(v)).map_err(|why| self.at(check.line, &why))?;
        if failing.is_some() {
            let wanted = wanted.display();
            return match got {
                Err(why) if why == wanted => Ok(()),
                Err(why) => Err(self.at(check.line, &format!("failed with {why}, wanted it to fail with {wanted}"))),
                Ok(v) => Err(self.at(check.line, &format!("got {}, wanted it to fail with {wanted}", v.display()))),
            };
        }
        match got {
            Ok(v) => match interp.same(&v, &wanted).map_err(|why| self.at(check.line, &why))? {
                true => Ok(()),
                false => Err(self.at(check.line, &format!("got {}, wanted {}", v.display(), wanted.display()))),
            },
            Err(why) => Err(self.at(check.line, &format!("{why}, wanted {}", wanted.display()))),
        }
    }
}

struct Pairs {
    makes: Vec<(Vec<Numbered>, crate::test_file::Check)>,
    breaks: Vec<(Vec<Numbered>, crate::test_file::Check)>,
}

fn pairs(block: &Block, context: &[Numbered], path: &Path) -> Result<Pairs, String> {
    let mut lines = context.to_vec();
    let mut makes = Vec::new();
    let mut breaks = Vec::new();
    let mut waiting = false;
    for entry in &block.body {
        match entry {
            Part::Statement(s) => lines.push(s.clone()),
            Part::Check(c) if c.making => {
                makes.push((lines.clone(), c.clone()));
                waiting = block.kind == Kind::Seed;
            }
            Part::Check(c) => {
                if block.kind == Kind::Seed && makes.is_empty() {
                    return Err(format!("{}:{}: this `break` has no `make` before it", path.display(), c.line));
                }
                breaks.push((lines.clone(), c.clone()));
                waiting = false;
            }
            Part::Block(_) => {}
        }
    }
    let word = block.kind.word();
    if makes.is_empty() {
        return Err(format!("{}:{}: this `{word}` has no `make`", path.display(), block.line));
    }
    if waiting {
        return Err(format!("{}:{}: this `{word}`'s last `make` has no `break`", path.display(), block.line));
    }
    Ok(Pairs { makes, breaks })
}

fn checks(runner: &Arc<Runner>, list: Vec<(Vec<Numbered>, crate::test_file::Check)>) -> Vec<Check> {
    list.into_iter()
        .map(|(context, one)| {
            let runner = runner.clone();
            check(move || runner.judge(&context, &one))
        })
        .collect()
}

fn all_of(checks: Vec<Check>) -> Check {
    check(move || checks.iter().try_for_each(|c| c()))
}

pub fn grow(root: &Path, planted: &[Planted], loaded: &Loaded) -> Result<(Tests, Vec<Entry>), String> {
    let mut tests = Tests::new();
    let mut entries = Vec::new();
    let mut nodes: BTreeMap<String, NodeId> = BTreeMap::new();
    for one in planted.iter().filter(|one| one.chosen) {
        let library = loaded
            .libraries
            .get(&one.place.crate_root)
            .cloned()
            .ok_or_else(|| format!("{} was never built", one.place.crate_root.display()))?;
        let runner = Arc::new(Runner {
            path: one.test.path.strip_prefix(root).map(Path::to_path_buf).unwrap_or_else(|_| one.test.path.clone()),
            library,
            wrappers: one.reached.symbols.values().cloned().collect(),
            paths: one.reached.paths.clone(),
            values: one.reached.values.clone(),
            preamble: one.test.preamble.clone(),
        });
        let module = one.place.module.join("::");
        let mut growing = Growing { tests: &mut tests, nodes: &mut nodes, entries: &mut entries, runner: &runner, module: &module, file: &one.test };
        for block in &one.test.blocks {
            growing.block(block, None, &[])?;
        }
    }
    Ok((tests, entries))
}

struct Growing<'g> {
    tests: &'g mut Tests,
    nodes: &'g mut BTreeMap<String, NodeId>,
    entries: &'g mut Vec<Entry>,
    runner: &'g Arc<Runner>,
    module: &'g str,
    file: &'g TestFile,
}

impl Growing<'_> {
    fn block(&mut self, block: &Block, under: Option<GrowthId>, context: &[Numbered]) -> Result<(), String> {
        let name = grow_block(self.tests, self.nodes, self.runner, self.module, block, under, context)?;
        self.entries.push(Entry {
            seed: block.targets.join(" + "),
            claim: name,
            breaks: String::new(),
            source: self.file.path.display().to_string(),
            line: block.line,
            verdict: NOT_RUN.to_string(),
            reason: String::new(),
            text: self.file.text_of(block),
        });
        let Some(grown) = self.tests.growths.len().checked_sub(1).filter(|_| block.kind == Kind::Seed).map(GrowthId) else {
            return Ok(());
        };
        let mut lines = context.to_vec();
        for entry in &block.body {
            match entry {
                Part::Statement(s) => lines.push(s.clone()),
                Part::Block(inner) => self.block(inner, Some(grown), &lines)?,
                Part::Check(_) => {}
            }
        }
        Ok(())
    }
}

const NOT_RUN: &str = "not run";

fn node_for(tests: &mut Tests, nodes: &mut BTreeMap<String, NodeId>, module: &str, target: &str) -> NodeId {
    let label = match module.is_empty() {
        true => target.to_string(),
        false => format!("{module}::{target}"),
    };
    *nodes.entry(label.clone()).or_insert_with(|| tests.root(&label))
}

#[allow(clippy::too_many_arguments)]
fn grow_block(
    tests: &mut Tests,
    nodes: &mut BTreeMap<String, NodeId>,
    runner: &Arc<Runner>,
    module: &str,
    block: &Block,
    under: Option<GrowthId>,
    context: &[Numbered],
) -> Result<String, String> {
    let pairs = pairs(block, context, &runner.path)?;
    let passing = all_of(checks(runner, pairs.makes));
    match block.kind {
        Kind::Seed => {
            let target = &block.targets[0];
            let name = format!("{}:{} {target}", runner.path.display(), block.line);
            let on: Item = match under {
                Some(parent) => parent.into(),
                None => node_for(tests, nodes, module, target).into(),
            };
            let failing = checks(runner, pairs.breaks);
            tests.grow_checks(on, name.clone(), passing, failing);
            Ok(name)
        }
        Kind::Branch => {
            if under.is_some() {
                return Err(format!("{}:{}: a `branch` goes at the top of the file, outside every `seed`", runner.path.display(), block.line));
            }
            let mut by_target: Vec<Option<(Vec<Numbered>, crate::test_file::Check)>> = vec![None; block.targets.len()];
            for (context, one) in pairs.breaks {
                let called: BTreeSet<String> = crate::reach::called(&one.expr).into_iter().collect();
                let named: Vec<usize> = block.aliases.iter().enumerate().filter(|(_, a)| called.contains(*a)).map(|(i, _)| i).collect();
                let [at] = named[..] else {
                    return Err(format!(
                        "{}:{}: a `break` in a `branch` calls exactly one of {}, to say which function it is for",
                        runner.path.display(),
                        one.line,
                        block.aliases.join(", ")
                    ));
                };
                if by_target[at].is_some() {
                    return Err(format!("{}:{}: `{}` already has its `break`", runner.path.display(), one.line, block.aliases[at]));
                }
                by_target[at] = Some((context, one));
            }
            let mut failing = Vec::new();
            for (at, held) in by_target.into_iter().enumerate() {
                let held = held.ok_or_else(|| {
                    format!("{}:{}: `{}` has no `break` in this `branch`", runner.path.display(), block.line, block.aliases[at])
                })?;
                failing.extend(checks(runner, vec![held]));
            }
            let items: Vec<Item> = block.targets.iter().map(|t| node_for(tests, nodes, module, t).into()).collect();
            let name = format!("{}:{} [{}]", runner.path.display(), block.line, block.targets.join(", "));
            tests.join_checks(name.clone(), &items, passing, failing);
            Ok(name)
        }
    }
}

pub struct Grown {
    pub ok: bool,
    pub entries: Vec<Entry>,
    pub report: String,
}

pub fn run(root: &Path, stage: &Path, files: &[crate::SourceFile], within: Option<&Path>) -> Result<Option<Grown>, String> {
    let planted = plant(root, files, within)?;
    if planted.is_empty() {
        return Ok(None);
    }
    let surface = crate::Surface::scan(files)?;
    let unconnected = crate::connecting::refusals(&planted, &surface);
    if !unconnected.is_empty() {
        return Err(crate::codes::refused(crate::codes::Code::UnconnectedBranch, "A branch does not go through where its roots meet.", &unconnected));
    }
    let loaded = build(root, stage, &planted)?;
    let (tests, mut entries) = grow(root, &planted, &loaded)?;
    let report = crate::run::run(&tests);
    let debt = surface.total_debt();
    let rendered = crate::run::render(&tests, &report, debt);
    let names = tests.growths.iter().map(|g| &g.name).chain(tests.connectors.iter().map(|c| &c.name));
    let verdicts: BTreeMap<&String, &crate::run::Verdict> =
        names.zip(report.growths.iter().chain(&report.connectors)).filter_map(|(name, verdict)| Some((name, verdict.as_ref()?))).collect();
    for entry in entries.iter_mut() {
        if let Some(verdict) = verdicts.get(&entry.claim) {
            entry.verdict = verdict.label().to_string();
            entry.reason = verdict.why().to_string();
        }
    }
    Ok(Some(Grown { ok: report.ok(), entries, report: rendered }))
}
