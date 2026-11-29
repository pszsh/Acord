use std::path::{Path, PathBuf};

use quote::ToTokens;

use crate::test_file::{Block, Entry, Kind, TestFile};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Defined {
    pub line: usize,
    pub name: String,
    pub owner: Option<String>,
}

impl Defined {
    pub fn seeded_as(&self) -> String {
        match &self.owner {
            Some(owner) => format!("{owner}::{}", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Absent,
    Passing,
    NotPassing,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Absent => "absent",
            State::Passing => "passing",
            State::NotPassing => "not-passing",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub line: usize,
    pub function: String,
    pub seed: State,
    pub breaking: State,
    pub test: PathBuf,
    pub test_line: usize,
    pub test_end: usize,
}

impl Mark {
    pub fn row(&self) -> String {
        format!("{}\t{}\t{}\t{}\t{}\t{}\t{}", self.line, self.function, self.seed.word(), self.breaking.word(), self.test.display(), self.test_line, self.test_end)
    }
}

pub fn defined(text: &str) -> Result<Vec<Defined>, String> {
    let file = syn::parse_file(text).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    walk(&file.items, &mut out);
    out.sort_by_key(|d| d.line);
    Ok(out)
}

fn walk(items: &[syn::Item], out: &mut Vec<Defined>) {
    for item in items {
        match item {
            syn::Item::Fn(f) => out.push(Defined { line: f.sig.ident.span().start().line, name: f.sig.ident.to_string(), owner: None }),
            syn::Item::Impl(imp) => {
                let owner = match &*imp.self_ty {
                    syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
                    other => Some(other.to_token_stream().to_string()),
                };
                for inner in &imp.items {
                    if let syn::ImplItem::Fn(f) = inner {
                        out.push(Defined { line: f.sig.ident.span().start().line, name: f.sig.ident.to_string(), owner: owner.clone() });
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    walk(inner, out);
                }
            }
            _ => {}
        }
    }
}

fn names(target: &str, defined: &Defined) -> bool {
    let parts: Vec<&str> = target.split("::").map(str::trim).filter(|s| !s.is_empty() && *s != "crate").collect();
    let Some((name, above)) = parts.split_last() else { return false };
    let bare = |owner: &str| owner.trim_start_matches('<').split(['<', ' ']).next().unwrap_or(owner).trim().to_string();
    *name == defined.name
        && match (above.last(), &defined.owner) {
            (None, None) => true,
            (Some(owner), Some(theirs)) => bare(owner) == bare(theirs),
            (Some(_), None) => false,
            (None, Some(_)) => false,
        }
}

fn seeds(file: &TestFile) -> Vec<&Block> {
    fn of<'a>(block: &'a Block, out: &mut Vec<&'a Block>) {
        if block.kind == Kind::Seed {
            out.push(block);
        }
        for entry in &block.body {
            if let Entry::Block(inner) = entry {
                of(inner, out);
            }
        }
    }
    let mut out = Vec::new();
    for block in &file.blocks {
        of(block, &mut out);
    }
    out
}

fn breaks_in(block: &Block) -> bool {
    block.body.iter().any(|entry| matches!(entry, Entry::Check(c) if !c.making))
}

pub fn marks(root: &Path, source: &Path) -> Result<Vec<Mark>, String> {
    let text = std::fs::read_to_string(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let defined = defined(&text).map_err(|why| format!("{}: {why}", source.display()))?;
    let test = crate::paths::tests_for(root, source);
    let read = match test.is_file() {
        true => Some(crate::test_file::read(&test)?),
        false => None,
    };
    let held = read.as_ref().map(seeds).unwrap_or_default();
    let shown = test.strip_prefix(root).unwrap_or(&test).display().to_string();
    let verdicts = crate::session::verdicts(&root.join(crate::paths::STAGE));
    let ends_at = read.as_ref().map(|r| r.text.lines().count() + 2).unwrap_or(1);
    Ok(defined
        .iter()
        .map(|one| {
            let Some(block) = held.iter().find(|block| block.targets.iter().any(|t| names(t, one))) else {
                return Mark { line: one.line, function: one.seeded_as(), seed: State::Absent, breaking: State::Absent, test: test.clone(), test_line: ends_at, test_end: ends_at };
            };
            let claim = format!("{shown}:{} {}", block.line, block.targets.join(", "));
            let verdict = verdicts.get(&claim).map(String::as_str).unwrap_or("not run");
            let seed = match verdict {
                "passed" | "rejected" => State::Passing,
                _ => State::NotPassing,
            };
            let breaking = match (breaks_in(block), verdict) {
                (false, _) => State::Absent,
                (true, "passed") => State::Passing,
                (true, _) => State::NotPassing,
            };
            Mark { line: one.line, function: one.seeded_as(), seed, breaking, test: test.clone(), test_line: block.line, test_end: block.end }
        })
        .collect())
}
