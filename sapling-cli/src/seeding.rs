use std::collections::HashMap;
use std::path::{Path, PathBuf};

use acord_core::interp::{Act, Lead, Role, Tree, TreeNode};

use crate::hook::{role_of, CENTRE};
use crate::session::{Entry, Session, Walked};
use crate::stage::{self, Stage};
use crate::surface::{Item, Surface};

pub const PLANT: &str = "plant";
pub const MAKE_SEED: &str = "Make a seed";
pub const ADD_TEST: &str = "Add a test";
const NOT_RUN: &str = "not run";
const WORST_FIRST: [&str; 4] = ["failed", "rejected", NOT_RUN, "passed"];

pub struct Seeded {
    pub source: PathBuf,
    pub target: String,
}

pub struct Scanned {
    pub surface: Surface,
    pub seeded: Vec<Seeded>,
}

pub fn scan(stage: &Stage) -> Result<Scanned, String> {
    let root = stage.root.display().to_string();
    let files = crate::read_rust_files(&[root.as_str()])?;
    let mut seeded = Vec::new();
    for (source, test) in crate::growing::test_files(&stage.root, &files)? {
        let read = crate::test_file::read(&test)?;
        for (_, target) in crate::reach::targets(&read) {
            seeded.push(Seeded { source: source.clone(), target });
        }
    }
    Ok(Scanned { surface: Surface::scan(&files)?, seeded })
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn names(target: &str, item: &Item) -> bool {
    let bare = |owner: &str| owner.split('<').next().unwrap_or(owner).trim().to_string();
    let parts: Vec<&str> = target.split("::").map(str::trim).filter(|s| !s.is_empty() && *s != "crate").collect();
    let Some((name, above)) = parts.split_last() else { return false };
    *name == item.name && above.last().is_none_or(|owner| item.owner.as_deref().map(bare).as_deref() == Some(bare(owner).as_str()) || item.owner.is_none())
}

pub fn is_seeded(item: &Item, seeded: &[Seeded]) -> bool {
    seeded.iter().any(|s| same_file(&s.source, Path::new(&item.module)) && names(&s.target, item))
}

fn plant_act(item: &Item) -> Act {
    Act::new(PLANT, vec![item.module.clone(), item.key()])
}

fn worst<'a>(grown: &[&'a Walked]) -> &'a str {
    WORST_FIRST
        .iter()
        .find(|v| grown.iter().any(|w| w.verdict == **v))
        .copied()
        .unwrap_or(NOT_RUN)
}

fn card(item: &Item, seeded: bool, plot: &[Walked]) -> TreeNode {
    let named = TreeNode::new(stage::qualified(item));
    if !seeded {
        return named.role(Role::Muted).action(MAKE_SEED, plant_act(item));
    }
    let tests = tests_beside(item);
    let grown: Vec<&Walked> = plot
        .iter()
        .filter(|w| same_file(Path::new(&w.source), &tests) && w.seed.split(" + ").any(|target| names(target, item)))
        .collect();
    let Some(first) = grown.first() else {
        return named.role(Role::Plain).badge("planted").action(ADD_TEST, plant_act(item));
    };
    let verdict = worst(&grown);
    let count = match grown.len() {
        1 => "1 test".to_string(),
        n => format!("{n} tests"),
    };
    named
        .role(role_of(verdict))
        .badge(format!("{count}, {verdict}"))
        .on_click(Act::new(CENTRE, vec![first.claim.clone()]))
        .action(ADD_TEST, plant_act(item))
}

fn tests_beside(item: &Item) -> PathBuf {
    let source = Path::new(&item.module);
    match crate::paths::project_root(source) {
        Ok(root) => crate::paths::tests_for(&root, source),
        Err(_) => source.with_extension(crate::test_file::EXTENSION),
    }
}

pub fn function_map(scanned: &Scanned, plot: &[Walked]) -> Tree {
    let functions: Vec<&Item> = scanned.surface.items.iter().collect();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (i, item) in functions.iter().enumerate() {
        at.entry(item.key()).or_insert(i);
    }
    let mut links: Vec<Vec<usize>> = vec![Vec::new(); functions.len()];
    for (caller, callee) in scanned.surface.calls() {
        if let (Some(&from), Some(&to)) = (at.get(&caller), at.get(&callee))
            && !links[from].contains(&to)
        {
            links[from].push(to);
        }
    }
    Tree {
        nodes: functions
            .iter()
            .zip(links)
            .map(|(item, to)| card(item, is_seeded(item, &scanned.seeded), plot).linked_to(to))
            .collect(),
        lead: Lead::Tips,
    }
}

pub fn skeleton(item: &Item) -> String {
    let target = stage::seeded_as(item);
    let mut arguments: Vec<String> = item.signature.args.iter().map(|(name, _)| name.clone()).collect();
    if let (Some(owner), Some(_)) = (&item.owner, &item.signature.receiver) {
        arguments.insert(0, owner.split('<').next().unwrap_or(owner).trim().to_lowercase());
    }
    let call = format!("{target}({})", arguments.join(", "));
    format!("seed {target} {{\n    make {call} when wanted\n    break {call} when wanted\n}}\n")
}

pub fn write_skeleton(root: &Path, item: &Item) -> Result<(PathBuf, usize), String> {
    let file = crate::paths::tests_for(root, Path::new(&item.module));
    let held = std::fs::read_to_string(&file).unwrap_or_default();
    let lead = match held.trim_end().is_empty() {
        true => String::new(),
        false => format!("{}\n\n", held.trim_end()),
    };
    let line = lead.lines().count() + 1;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&file, format!("{lead}{}", skeleton(item))).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok((file, line))
}

pub struct Planted {
    pub label: String,
    pub claim: String,
    pub planted_now: bool,
}

pub fn seed_from_map(project: &Path, session: &Path, module: &str, key: &str) -> Result<Planted, String> {
    let stage = Stage::open(project)?;
    let scanned = scan(&stage)?;
    let item = scanned
        .surface
        .items
        .iter()
        .find(|i| i.module == module && i.key() == key)
        .ok_or_else(|| format!("`{key}` is no longer in {module}; re-run to pick up the change"))?;
    let planted_now = !is_seeded(item, &scanned.seeded);
    let (file, line) = write_skeleton(&stage.root, item)?;
    let target = stage::seeded_as(item);
    let claim = format!("{}:{line} {target}", file.strip_prefix(&stage.root).unwrap_or(&file).display());
    Session::append(
        session,
        &Entry {
            seed: target.clone(),
            claim: claim.clone(),
            breaks: String::new(),
            source: file.display().to_string(),
            line,
            verdict: NOT_RUN.to_string(),
            reason: String::new(),
            text: skeleton(item).trim_end().to_string(),
        },
    )?;
    Ok(Planted { label: target, claim, planted_now })
}
