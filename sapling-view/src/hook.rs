use std::collections::BTreeMap;

use acord_core::tree::{Act, Lead, Role, Tree, TreeNode};

use sapling_plot::session::Walked;

pub const CENTRE: &str = "centre";
pub const SINGLE: &str = "single";

fn grouped(plot: &[Walked]) -> Vec<&Walked> {
    let mut by_seed: BTreeMap<&str, BTreeMap<&str, &Walked>> = BTreeMap::new();
    for w in plot {
        by_seed.entry(w.seed.as_str()).or_default().insert(w.claim.as_str(), w);
    }
    by_seed.into_values().flat_map(|grown| grown.into_values()).collect()
}

fn links(tests: &[&Walked]) -> Vec<Vec<usize>> {
    let claim_at: BTreeMap<&str, usize> =
        tests.iter().enumerate().map(|(i, w)| (w.claim.as_str(), i)).collect();
    let mut grown_on: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, w) in tests.iter().enumerate() {
        if !w.seed.contains(" + ") && !claim_at.contains_key(w.seed.as_str()) {
            grown_on.entry(w.seed.as_str()).or_default().push(i);
        }
    }
    let mut out = vec![Vec::new(); tests.len()];
    for (to, w) in tests.iter().enumerate() {
        let names: Vec<&str> = w.seed.split(" + ").collect();
        for name in &names {
            match (claim_at.get(name), names.len()) {
                (Some(&from), _) => out[from].push(to),
                (None, 1) => {}
                (None, _) => {
                    for &from in grown_on.get(name).map(Vec::as_slice).unwrap_or(&[]) {
                        out[from].push(to);
                    }
                }
            }
        }
    }
    out
}

fn diagram(plot: &[Walked], node: impl Fn(&Walked) -> TreeNode) -> (Tree, Vec<&Walked>) {
    let tests = grouped(plot);
    let linked = links(&tests);
    let tree = Tree {
        nodes: tests.iter().zip(linked).map(|(w, to)| node(w).linked_to(to)).collect(),
        lead: Lead::Tips,
    };
    (tree, tests)
}

pub fn role_of(verdict: &str) -> Role {
    match verdict {
        "passed" => Role::Good,
        "failed" => Role::Bad,
        "rejected" => Role::Warning,
        _ => Role::Muted,
    }
}

pub fn sequence(plot: &[Walked]) -> Vec<Walked> {
    let (tree, tests) = diagram(plot, |w| TreeNode::new(w.claim.clone()));
    tree.tiers().into_iter().flatten().map(|i| tests[i].clone()).collect()
}

pub fn plotted(plot: &[Walked], open: &[String]) -> Tree {
    diagram(plot, |w| growth(w, open.contains(&w.claim))).0
}

fn growth(w: &Walked, open: bool) -> TreeNode {
    let label = match w.reason.is_empty() {
        true => w.claim.clone(),
        false => format!("{}\n{}", w.claim, w.reason),
    };
    let node = TreeNode::new(label)
        .role(role_of(&w.verdict))
        .badge(w.verdict.clone())
        .on_click(Act::new(CENTRE, vec![w.claim.clone()]))
        .on_double(Act::new(SINGLE, vec![w.claim.clone()]));
    match open {
        true => node.marked(),
        false => node,
    }
}

/// every verdict on a page, as an error unless all of them passed
pub fn reported(walked: &[Walked]) -> Result<String, String> {
    let results: Vec<String> = walked
        .iter()
        .map(|w| match w.reason.is_empty() {
            true => format!("{}  {}", w.claim, w.verdict),
            false => format!("{}  {}  {}", w.claim, w.verdict, w.reason),
        })
        .collect();
    match walked.iter().all(|w| w.verdict == "passed") {
        true => Ok(results.join("\n")),
        false => Err(results.join("\n")),
    }
}
