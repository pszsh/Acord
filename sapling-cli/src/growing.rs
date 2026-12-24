use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::reach::{Place, Reached};
use crate::session::Entry;
use crate::score::{award, bonus, depth, SEED};
use crate::test_file::{Block, Entry as Part, Kind, TestFile};

const NOT_RUN: &str = "not run";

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

pub struct Grown {
    pub ok: bool,
    pub entries: Vec<Entry>,
    pub report: String,
}

fn spore() -> Result<PathBuf, String> {
    let cargo_home = match std::env::var_os("CARGO_HOME") {
        Some(home) => PathBuf::from(home),
        None => std::env::home_dir().ok_or("there is no home folder to find spore in")?.join(".cargo"),
    };
    let spore = cargo_home.join("bin").join(format!("spore{}", std::env::consts::EXE_SUFFIX));
    match spore.is_file() {
        true => Ok(spore),
        false => Err(format!("Sapling runs its tests with spore, and there is no {}", spore.display())),
    }
}

/// verdict and reason per test, keyed by .b file and line
fn reported(root: &Path, report: &str) -> BTreeMap<(PathBuf, usize), (String, String)> {
    report
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            let file = root.join(fields.next()?);
            let at = fields.next()?.parse().ok()?;
            Some(((file, at), (fields.next()?.to_string(), fields.next().unwrap_or("").to_string())))
        })
        .collect()
}

fn entries_of(root: &Path, test: &TestFile, blocks: &[Block], verdicts: &BTreeMap<(PathBuf, usize), (String, String)>, into: &mut Vec<Entry>) {
    let shown = test.path.strip_prefix(root).unwrap_or(&test.path).display().to_string();
    for block in blocks {
        let (verdict, reason) = verdicts
            .get(&(root.join(&shown), block.line))
            .cloned()
            .unwrap_or_else(|| (NOT_RUN.to_string(), String::new()));
        into.push(Entry {
            seed: block.targets.join(" + "),
            claim: format!("{shown}:{} {}", block.line, block.targets.join(", ")),
            breaks: String::new(),
            source: test.path.display().to_string(),
            line: block.line,
            verdict,
            reason,
            text: test.text_of(block),
        });
        entries_of(root, test, &nested(block), verdicts, into);
    }
}

fn nested(block: &Block) -> Vec<Block> {
    block
        .body
        .iter()
        .filter_map(|part| match part {
            Part::Block(inner) => Some(inner.clone()),
            _ => None,
        })
        .collect()
}

fn holds_a_branch(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| block.kind == Kind::Branch || holds_a_branch(&nested(block)))
}

struct Earned {
    credit: f64,
    highest: usize,
    planted: BTreeSet<String>,
}

fn earned(root: &Path, test: &TestFile, blocks: &[Block], level: usize, verdicts: &BTreeMap<(PathBuf, usize), (String, String)>, into: &mut Earned) {
    for block in blocks {
        into.planted.extend(block.targets.iter().cloned());
        let produced = match block.kind {
            Kind::Seed => level,
            Kind::Branch => level + 1,
        };
        let shown = test.path.strip_prefix(root).unwrap_or(&test.path);
        if verdicts.get(&(root.join(shown), block.line)).is_some_and(|(verdict, _)| verdict == "passed") {
            into.credit += match block.kind {
                Kind::Seed => award(level),
                Kind::Branch => block.targets.len() as f64 * bonus(level),
            };
            into.highest = into.highest.max(produced);
        }
        earned(root, test, &nested(block), produced, verdicts, into);
    }
}

fn settled(n: f64) -> f64 {
    let whole = n.round();
    if whole == 0.0 { 0.0 } else { whole }
}

pub fn run(root: &Path, stage: &Path, files: &[crate::SourceFile], within: Option<&Path>) -> Result<Option<Grown>, String> {
    let planted = plant(root, files, within)?;
    if planted.is_empty() {
        return Ok(None);
    }
    let mut surface = None;
    if planted.iter().any(|p| holds_a_branch(&p.test.blocks)) {
        let scanned = surface.insert(crate::Surface::scan(files)?);
        let unconnected = crate::connecting::refusals(&planted, scanned);
        if !unconnected.is_empty() {
            return Err(crate::codes::refused(crate::codes::Code::UnconnectedBranch, "A branch does not go through where its roots meet.", &unconnected));
        }
    }
    std::fs::create_dir_all(stage).map_err(|e| format!("{}: {e}", stage.display()))?;
    let report_file = stage.join("report.tsv");
    let _ = std::fs::remove_file(&report_file);
    let carried = match crate::prepare::declared(stage) {
        Some(said) => Some(crate::prepare::run(root, &said).map_err(|why| {
            crate::codes::refused(crate::codes::Code::NotPrepared, "Running .sapling/prepare failed.", &[why])
        })?),
        None => None,
    };
    let spore = spore()?;
    let crates: BTreeSet<&PathBuf> = planted.iter().filter(|p| p.chosen).map(|p| &p.place.crate_root).collect();
    let mut ok = true;
    let mut report = String::new();
    for crate_root in crates {
        let mut testing = std::process::Command::new(&spore);
        if let Some(carried) = &carried {
            carried.onto(&mut testing);
        }
        let ran = testing
            .args(["test", "--sapling", "--quiet", "--manifest-path"])
            .arg(std::path::absolute(crate_root.join("Cargo.toml")).map_err(|e| format!("{}: {e}", crate_root.display()))?)
            .arg("--")
            .arg(format!("--report={}", report_file.display()))
            .current_dir(root)
            .output()
            .map_err(|e| format!("{}: {e}", spore.display()))?;
        ok &= ran.status.success();
        report.push_str(&String::from_utf8_lossy(&ran.stdout));
        if !ran.status.success() {
            report.push_str(&String::from_utf8_lossy(&ran.stderr));
        }
    }
    let verdicts = reported(root, &std::fs::read_to_string(&report_file).unwrap_or_default());
    let mut entries = Vec::new();
    for planted in planted.iter().filter(|p| p.chosen) {
        entries_of(root, &planted.test, &planted.test.blocks, &verdicts, &mut entries);
    }
    if ok {
        let debt = match surface {
            Some(scanned) => scanned.total_debt(),
            None => crate::Surface::scan(files)?.total_debt(),
        };
        let mut earning = Earned { credit: 0.0, highest: 0, planted: BTreeSet::new() };
        for planted in planted.iter().filter(|p| p.chosen) {
            earned(root, &planted.test, &planted.test.blocks, 0, &verdicts, &mut earning);
        }
        let credit = earning.planted.len() as f64 * SEED + earning.credit;
        report.push_str(&format!(
            "score: {:.0} | {:.0} | {:.0}, {}\n",
            settled(-debt),
            settled(credit),
            settled(credit - debt),
            depth(earning.highest)
        ));
    }
    Ok(Some(Grown { ok, entries, report }))
}
