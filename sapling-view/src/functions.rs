use std::collections::HashMap;
use std::path::{Path, PathBuf};

use acord_core::tree::{Act, Lead, Role, Tree, TreeNode};
use sapling_plot::seeding::{is_seeded, names, same_file, Scanned, NOT_RUN};
use sapling_plot::session::Walked;
use sapling_plot::stage;
use sapling_plot::surface::Item;

use crate::hook::{role_of, CENTRE};

pub const PLANT: &str = "plant";
pub const MAKE_SEED: &str = "Make a seed";
pub const ADD_TEST: &str = "Add a test";
const WORST_FIRST: [&str; 4] = ["failed", "rejected", NOT_RUN, "passed"];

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
    match sapling_plot::paths::project_root(source) {
        Ok(root) => sapling_plot::paths::tests_for(&root, source),
        Err(_) => source.with_extension(sapling_plot::test_file::EXTENSION),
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
