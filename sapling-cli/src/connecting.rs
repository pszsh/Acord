use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;

use crate::codes::{refused, Code};
use crate::extract::Found;
use crate::sandbox::Paired;
use crate::seeding::planted_on;
use crate::stage::Planted;
use crate::surface::Surface;

const DEEPEST: usize = 32;
const SHOWN: usize = 6;

pub struct Graph<'a> {
    surface: &'a Surface,
    found: &'a [Found],
    planted: &'a [Planted],
    program: HashMap<String, Vec<String>>,
    from_tests: HashMap<String, BTreeSet<String>>,
    functions: Vec<String>,
    reached: RefCell<HashMap<String, HashSet<String>>>,
}

fn test_key(f: &Found) -> String {
    format!("{}#{}", f.source, f.name)
}

pub fn shown(key: &str) -> String {
    match key.split_once('#') {
        Some((module, name)) => {
            let stem = Path::new(module).file_stem().and_then(|s| s.to_str()).unwrap_or(module);
            format!("{stem}::{name}")
        }
        None => key.to_string(),
    }
}

impl<'a> Graph<'a> {
    pub fn new(surface: &'a Surface, found: &'a [Found], planted: &'a [Planted]) -> Self {
        let tests: HashSet<String> = found.iter().map(test_key).collect();
        let mut program: HashMap<String, Vec<String>> = HashMap::new();
        let mut from_tests: HashMap<String, BTreeSet<String>> = HashMap::new();
        for (caller, callee) in surface.calls() {
            match tests.contains(&caller) {
                true => {
                    from_tests.entry(caller).or_default().insert(callee);
                }
                false => program.entry(caller).or_default().push(callee),
            }
        }
        let functions: Vec<String> =
            surface.items.iter().map(|i| i.key()).filter(|k| !tests.contains(k)).collect();
        Graph { surface, found, planted, program, from_tests, functions, reached: RefCell::new(HashMap::new()) }
    }

    fn reach(&self, from: &str) -> HashSet<String> {
        if let Some(known) = self.reached.borrow().get(from) {
            return known.clone();
        }
        let mut seen: HashSet<String> = HashSet::from([from.to_string()]);
        let mut next: VecDeque<String> = VecDeque::from([from.to_string()]);
        while let Some(at) = next.pop_front() {
            for callee in self.program.get(&at).map(Vec::as_slice).unwrap_or(&[]) {
                if seen.insert(callee.clone()) {
                    next.push_back(callee.clone());
                }
            }
        }
        self.reached.borrow_mut().insert(from.to_string(), seen.clone());
        seen
    }

    fn called_by(&self, test: &Found) -> BTreeSet<String> {
        self.from_tests.get(&test_key(test)).cloned().unwrap_or_default()
    }

    fn seed_function(&self, seed: &Planted) -> Option<String> {
        let last = seed.within.rsplit("::").next().unwrap_or(&seed.within);
        self.surface
            .items
            .iter()
            .filter(|i| i.name == last)
            .find(|i| planted_on(i, std::slice::from_ref(seed)).is_some())
            .map(|i| i.key())
    }

    pub fn meeting(&self, roots: &[BTreeSet<String>]) -> BTreeSet<String> {
        self.functions
            .iter()
            .filter(|f| {
                let reached = self.reach(f);
                roots.iter().all(|r| r.iter().any(|root| reached.contains(root)))
            })
            .cloned()
            .collect()
    }

    pub fn nearest(&self, meet: &BTreeSet<String>) -> BTreeSet<String> {
        meet.iter()
            .filter(|f| {
                let below = self.reach(f);
                !meet.iter().any(|other| other != *f && below.contains(other))
            })
            .cloned()
            .collect()
    }

    fn is_branch(&self, name: &str) -> bool {
        self.found.iter().any(|f| f.name == name && f.roots().len() > 1)
    }

    pub fn roots_of(&self, name: &str, depth: usize) -> BTreeSet<String> {
        if depth > DEEPEST {
            return BTreeSet::new();
        }
        if let Some(seed) = self.planted.iter().find(|p| p.label == name) {
            return self.seed_function(seed).into_iter().collect();
        }
        let Some(claim) = self.found.iter().find(|f| f.name == name && !f.roots().is_empty()) else {
            return BTreeSet::new();
        };
        match claim.roots() {
            [one] => self.roots_of(one, depth + 1),
            many => {
                let joined: Vec<BTreeSet<String>> = many.iter().map(|n| self.roots_of(n, depth + 1)).collect();
                let meet = self.meeting(&joined);
                self.called_by(claim).intersection(&meet).cloned().collect()
            }
        }
    }

    fn judge(&self, branch: &Paired<'_>) -> Vec<String> {
        let names = &branch.seeds;
        let roots: Vec<BTreeSet<String>> = names.iter().map(|n| self.roots_of(n, 0)).collect();
        let listed = names
            .iter()
            .zip(&roots)
            .map(|(n, r)| format!("{n} ({})", r.iter().map(|k| shown(k)).collect::<Vec<_>>().join(", ")))
            .collect::<Vec<_>>()
            .join(" and ");
        let heading = format!("    {} joins {listed}", branch.claim.name);

        if let Some((name, _)) = names.iter().zip(&roots).find(|(_, r)| r.is_empty()) {
            let why = match self.is_branch(name) {
                true => format!("        {name} is a branch that does not go through where its own roots meet"),
                false => format!("        {name} does not lead back to a function in the program"),
            };
            return vec![heading, why];
        }
        let every: BTreeSet<&String> = roots.iter().flatten().collect();
        if every.len() < 2 {
            let only = every.iter().next().map(|k| shown(k)).unwrap_or_default();
            return vec![heading, format!("        everything it joins roots in `{only}`; a branch joins different functions")];
        }
        let meet = self.meeting(&roots);
        if meet.is_empty() {
            return vec![heading, "        nothing in the program calls into all of them".to_string()];
        }
        let mut out = Vec::new();
        for test in std::iter::once(branch.claim).chain(branch.breaks.iter().copied()) {
            if self.called_by(test).is_disjoint(&meet) {
                out.push(format!("        {} calls none of the functions where they meet", test.name));
            }
        }
        if out.is_empty() {
            return out;
        }
        let nearest = self.nearest(&meet);
        let mut shown_meet: Vec<String> = nearest.iter().take(SHOWN).map(|k| shown(k)).collect();
        if nearest.len() > SHOWN {
            shown_meet.push(format!("and {} more", nearest.len() - SHOWN));
        }
        out.insert(0, heading);
        out.push(format!("        they meet in {}", shown_meet.join(", ")));
        out
    }
}

pub fn check(surface: &Surface, found: &[Found], planted: &[Planted], paired: &[Paired<'_>]) -> Result<(), String> {
    let graph = Graph::new(surface, found, planted);
    let unconnected: Vec<String> =
        paired.iter().filter(|p| p.seeds.len() >= 2).flat_map(|p| graph.judge(p)).collect();
    match unconnected.is_empty() {
        true => Ok(()),
        false => Err(refused(
            Code::UnconnectedBranch,
            "A branch has to go through the function where the things it joins meet. These do not:",
            &unconnected,
        )),
    }
}
