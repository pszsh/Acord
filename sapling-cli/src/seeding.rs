use std::collections::HashMap;
use std::path::Path;

use acord_core::interp::{Act, Lead, Role, Tree, TreeNode};

use crate::extract::Found;
use crate::hook::{role_of, CENTRE};
use crate::session::{Entry, Session, Walked};
use crate::stage::{self, Planted, Stage};
use crate::surface::{Item, Surface};

pub const PLANT: &str = "plant";
pub const MAKE_SEED: &str = "Make a seed";
pub const ADD_TEST: &str = "Add a test";
const NOT_RUN: &str = "not run";
const WORST_FIRST: [&str; 4] = ["failed", "rejected", NOT_RUN, "passed"];

pub struct Scanned {
    pub surface: Surface,
    pub found: Vec<Found>,
    pub planted: Vec<Planted>,
}

pub fn scan(stage: &Stage) -> Result<Scanned, String> {
    let root = stage.root.display().to_string();
    let files = crate::read_rust_files(&[root.as_str()])?;
    Ok(Scanned {
        surface: Surface::scan(&files)?,
        found: crate::extract::find(&files)?,
        planted: stage.planted()?,
    })
}

fn is_test(item: &Item, found: &[Found]) -> bool {
    item.owner.is_none() && found.iter().any(|f| f.source == item.module && f.name == item.name)
}

fn same_file(a: &str, b: &str) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

pub fn planted_on<'a>(item: &Item, planted: &'a [Planted]) -> Option<&'a Planted> {
    planted
        .iter()
        .filter(|p| same_file(&p.source, &item.module))
        .find(|p| stage::within(item).ok().as_deref() == Some(p.within.as_str()))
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

fn card(item: &Item, planted: Option<&Planted>, plot: &[Walked]) -> TreeNode {
    let named = TreeNode::new(stage::qualified(item));
    let Some(seed) = planted else {
        return named.role(Role::Muted).action(MAKE_SEED, plant_act(item));
    };
    let grown: Vec<&Walked> = plot.iter().filter(|w| w.seed == seed.label).collect();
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

pub fn function_map(scanned: &Scanned, plot: &[Walked]) -> Tree {
    let functions: Vec<&Item> =
        scanned.surface.items.iter().filter(|i| !is_test(i, &scanned.found)).collect();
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
            .map(|(item, to)| card(item, planted_on(item, &scanned.planted), plot).linked_to(to))
            .collect(),
        lead: Lead::Tips,
    }
}

fn bare(owner: &str) -> &str {
    owner.split('<').next().unwrap_or(owner).trim()
}

fn slot(what: &str) -> String {
    format!("todo!(\"{}\")", what.replace('{', "{{").replace('}', "}}").replace('"', "\\\""))
}

pub fn call_of(item: &Item) -> String {
    let mut args: Vec<String> =
        item.signature.args.iter().map(|(p, t)| slot(&format!("{p}: {t}"))).collect();
    match (&item.owner, &item.signature.receiver) {
        (None, _) => format!("{}({})", item.name, args.join(", ")),
        (Some(owner), None) => format!("{}::{}({})", bare(owner), item.name, args.join(", ")),
        (Some(owner), Some(_)) => {
            args.insert(0, slot(&format!("the {}", bare(owner))));
            format!("{}::{}({})", bare(owner), item.name, args.join(", "))
        }
    }
}

pub fn wrapper(item: &Item, label: &str, claim: &str, breaks: &str) -> String {
    let call = call_of(item);
    let name = &item.name;
    let holds = slot(&format!("check what {name} returned, and return Ok when it is right"));
    let breaks_it = slot(&format!("check what {name} returned in the case that breaks {claim}"));
    format!(
        "#[{marker}({label})]
fn {claim}() -> Result<(), String> {{
    let got = {call};
    {holds}
}}

#[sapling::breaks({claim})]
fn {breaks}() -> Result<(), String> {{
    let got = {call};
    {breaks_it}
}}",
        marker = stage::MARKER,
    )
}

pub fn placed(source: &str, at: usize, pair: &str) -> (String, usize) {
    let line = source[..at].matches('\n').count() + 3;
    (format!("{}\n\n{pair}{}", &source[..at], &source[at..]), line)
}

fn unused(wanted: &str, source: &str, found: &[Found]) -> String {
    let taken = |name: &str| source.contains(&format!("fn {name}(")) || found.iter().any(|f| f.name == name);
    std::iter::once(wanted.to_string())
        .chain((2..).map(|n| format!("{wanted}_{n}")))
        .find(|name| !taken(name))
        .expect("the numbered names never run out")
}

fn free_label(item: &Item, planted: &[Planted]) -> String {
    let stem = Path::new(&item.module).file_stem().and_then(|s| s.to_str()).unwrap_or("here");
    let owner = item.owner.as_deref().map(|o| bare(o).to_lowercase());
    let tried = [
        Some(item.name.clone()),
        Some(format!("{stem}_{}", item.name)),
        owner.map(|o| format!("{stem}_{o}_{}", item.name)),
    ];
    let free = |label: &str| planted.iter().all(|p| p.label != label);
    tried
        .into_iter()
        .flatten()
        .chain((2..).map(|n| format!("{}_{n}", item.name)))
        .find(|label| free(label))
        .expect("the numbered labels never run out")
}

pub struct Seeded {
    pub label: String,
    pub claim: String,
    pub planted_now: bool,
}

pub fn seed_from_map(project: &Path, session: &Path, module: &str, key: &str) -> Result<Seeded, String> {
    let stage = Stage::open(project)?;
    let scanned = scan(&stage)?;
    let item = scanned
        .surface
        .items
        .iter()
        .find(|i| i.module == module && i.key() == key)
        .ok_or_else(|| format!("`{key}` is no longer in {module}; re-run to pick up the change"))?;
    let (seed, planted_now) = match planted_on(item, &scanned.planted) {
        Some(seed) => (seed.clone(), false),
        None => {
            let within = stage::within(item)?;
            let seed = Planted {
                label: free_label(item, &scanned.planted),
                path: within.clone(),
                within,
                source: item.module.clone(),
            };
            stage.plant(&seed)?;
            (seed, true)
        }
    };

    let source = std::fs::read_to_string(module).map_err(|e| format!("{module}: {e}"))?;
    let claim = unused(&format!("{}_holds", seed.label), &source, &scanned.found);
    let breaks = unused(&format!("{}_breaks", seed.label), &source, &scanned.found);
    let pair = wrapper(item, &seed.label, &claim, &breaks);
    let (written, line) = placed(&source, item.room_after, &pair);
    std::fs::write(module, written).map_err(|e| format!("{module}: {e}"))?;

    Session::append(
        session,
        &Entry {
            seed: seed.label.clone(),
            claim: claim.clone(),
            breaks,
            source: module.to_string(),
            line,
            verdict: NOT_RUN.to_string(),
            reason: String::new(),
            text: pair,
        },
    )?;
    Ok(Seeded { label: seed.label, claim, planted_now })
}
