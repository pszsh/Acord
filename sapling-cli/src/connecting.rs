use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::growing::Planted;
use crate::reach::Program;
use crate::surface::{Item, Surface};
use crate::test_file::{Block, Entry, Kind};

struct Graph<'s> {
    items: &'s [Item],
    calls: BTreeMap<String, BTreeSet<String>>,
}

impl<'s> Graph<'s> {
    fn of(surface: &'s Surface) -> Graph<'s> {
        let mut calls: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (from, to) in surface.calls() {
            calls.entry(from).or_default().insert(to);
        }
        Graph { items: surface.items(), calls }
    }

    fn key(&self, program: &Program) -> Option<String> {
        let compact = |text: &str| text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let file = program.file.canonicalize().ok();
        self.items
            .iter()
            .find(|item| {
                item.name == program.name
                    && match (&item.owner, &program.owner) {
                        (Some(owner), Some(wanted)) => compact(owner) == compact(wanted),
                        (None, None) => file.is_some() && Path::new(&item.module).canonicalize().ok() == file,
                        _ => false,
                    }
            })
            .map(Item::key)
    }

    fn reached_from(&self, from: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::from([from.to_string()]);
        let mut stack = vec![from.to_string()];
        while let Some(at) = stack.pop() {
            for next in self.calls.get(&at).into_iter().flatten() {
                if seen.insert(next.clone()) {
                    stack.push(next.clone());
                }
            }
        }
        seen
    }

    fn shown(&self, key: &str) -> String {
        self.items
            .iter()
            .find(|item| item.key() == key)
            .map(|item| match &item.owner {
                Some(owner) => format!("{owner}::{}", item.name),
                None => item.name.clone(),
            })
            .unwrap_or_else(|| key.to_string())
    }
}

pub fn refusals(planted: &[Planted], surface: &Surface) -> Vec<String> {
    let graph = Graph::of(surface);
    let mut out = Vec::new();
    for one in planted.iter().filter(|one| one.chosen) {
        for block in &one.test.blocks {
            walk(block, one, &graph, &mut out);
        }
    }
    out
}

fn walk(block: &Block, one: &Planted, graph: &Graph, out: &mut Vec<String>) {
    if block.kind == Kind::Branch
        && let Err(why) = connected(block, one, graph)
    {
        out.push(format!("{}:{}: branch [{}]\n{why}", one.test.path.display(), block.line, block.targets.join(", ")));
    }
    for entry in &block.body {
        if let Entry::Block(inner) = entry {
            walk(inner, one, graph, out);
        }
    }
}

fn keys_of(name: &str, one: &Planted, graph: &Graph) -> BTreeSet<String> {
    one.reached.stands_for.get(name).into_iter().flatten().filter_map(|program| graph.key(program)).collect()
}

fn connected(block: &Block, one: &Planted, graph: &Graph) -> Result<(), String> {
    let mut roots: BTreeSet<String> = BTreeSet::new();
    for target in &block.targets {
        let found = keys_of(target, one, graph);
        if found.len() != 1 {
            return Err(format!("`{target}` leads back to no one function of the program"));
        }
        roots.extend(found);
    }
    if roots.len() < 2 {
        return Err(format!("everything it joins roots in `{}`, so there is nothing between them to connect", roots.iter().map(|r| graph.shown(r)).collect::<Vec<_>>().join("`, `")));
    }
    let shown_roots = roots.iter().map(|r| format!("`{}`", graph.shown(r))).collect::<Vec<_>>().join(", ");
    let meeting: BTreeSet<String> = graph.items.iter().map(Item::key).filter(|key| roots.is_subset(&graph.reached_from(key))).collect();
    if meeting.is_empty() {
        return Err(format!("nothing in the program calls into all of {shown_roots}"));
    }
    let nearest: Vec<String> = meeting
        .iter()
        .filter(|key| !meeting.iter().any(|other| other != *key && graph.reached_from(key).contains(other)))
        .map(|key| format!("`{}`", graph.shown(key)))
        .collect();
    for entry in &block.body {
        let Entry::Check(check) = entry else { continue };
        let called: BTreeSet<String> = crate::reach::called(&check.expr).iter().flat_map(|name| keys_of(name, one, graph)).collect();
        if called.is_disjoint(&meeting) {
            let which = if check.making { "the claim" } else { "a breaking case" };
            return Err(format!(
                "line {}: {which} calls none of the functions where {shown_roots} meet; the nearest are {}",
                check.line,
                nearest.join(", ")
            ));
        }
    }
    Ok(())
}
