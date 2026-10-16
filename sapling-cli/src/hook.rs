use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use acord_core::interp::{
    Act, DisplayFormat, ExternHandle, Interpreter, InterpreterHook, Lead, Role, Tree, TreeNode, Value,
};

use crate::session::Walked;

const PLOT: &str = "Plot";
const FUNCTIONS: &str = "Functions";
pub const CENTRE: &str = "centre";
pub const SINGLE: &str = "single";

pub struct SaplingHook {
    walked: Vec<Walked>,
    plot: Vec<Walked>,
    open: Vec<String>,
    map: Tree,
}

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

impl SaplingHook {
    pub fn install(interp: &mut Interpreter, walked: Vec<Walked>) -> Result<Rc<Self>, String> {
        let plot = walked.clone();
        Self::over(interp, walked, plot, Vec::new(), Tree::default())
    }

    pub fn over(
        interp: &mut Interpreter,
        walked: Vec<Walked>,
        plot: Vec<Walked>,
        open: Vec<String>,
        map: Tree,
    ) -> Result<Rc<Self>, String> {
        let hook = Rc::new(SaplingHook { walked, plot, open, map });
        interp.register_hook(hook.clone())?;
        Ok(hook)
    }

    fn standing(w: &Walked) -> Value {
        Value::Str(match w.reason.is_empty() {
            true => w.verdict.clone(),
            false => format!("{}  {}", w.verdict, w.reason),
        })
    }

    fn nested(&self) -> Value {
        let mut by_seed: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
        for w in &self.plot {
            by_seed
                .entry(w.seed.clone())
                .or_default()
                .insert(w.claim.clone(), Self::standing(w));
        }
        let mut out: BTreeMap<String, Value> = BTreeMap::new();
        for (seed, grown) in by_seed {
            out.insert(seed, Value::Struct(Rc::new(RefCell::new(grown))));
        }
        Value::Struct(Rc::new(RefCell::new(out)))
    }

    fn growth(&self, w: &Walked) -> TreeNode {
        let label = match w.reason.is_empty() {
            true => w.claim.clone(),
            false => format!("{}\n{}", w.claim, w.reason),
        };
        let node = TreeNode::new(label)
            .role(role_of(&w.verdict))
            .badge(w.verdict.clone())
            .on_click(Act::new(CENTRE, vec![w.claim.clone()]))
            .on_double(Act::new(SINGLE, vec![w.claim.clone()]));
        match self.open.contains(&w.claim) {
            true => node.marked(),
            false => node,
        }
    }

    fn drawn(&self) -> Tree {
        diagram(&self.plot, |w| self.growth(w)).0
    }

    fn results(&self) -> String {
        self.walked
            .iter()
            .map(|e| match e.reason.is_empty() {
                true => format!("{}  {}", e.claim, e.verdict),
                false => format!("{}  {}  {}", e.claim, e.verdict, e.reason),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn settled(&self) -> bool {
        self.walked.iter().all(|e| e.verdict == "passed")
    }
}

impl InterpreterHook for SaplingHook {
    fn name(&self) -> &str {
        "sapling"
    }

    fn priority(&self) -> i32 {
        10
    }

    fn provides(&self) -> &[&str] {
        &["test", "structure", "functions"]
    }

    fn acts(&self) -> &[&str] {
        &[CENTRE, SINGLE, crate::seeding::PLANT]
    }

    fn resolve_ident(&self, _i: &Interpreter, name: &str) -> Option<Result<Value, String>> {
        match name {
            "structure" => Some(Ok(Value::Extern(ExternHandle { kind: PLOT.to_string(), id: 0 }))),
            "functions" => Some(Ok(Value::Extern(ExternHandle { kind: FUNCTIONS.to_string(), id: 0 }))),
            "test" => Some(match self.settled() {
                true => Ok(Value::Str(self.results())),
                false => Err(self.results()),
            }),
            _ => None,
        }
    }

    fn classify_line(&self, _trimmed: &str) -> Option<bool> {
        Some(false)
    }

    fn build_tree(&self, h: &ExternHandle) -> Option<Tree> {
        match h.kind.as_str() {
            PLOT => Some(self.drawn()),
            FUNCTIONS => Some(self.map.clone()),
            _ => None,
        }
    }

    fn display_extern(&self, h: &ExternHandle, _fmt: DisplayFormat) -> Option<Value> {
        (h.kind == PLOT).then(|| self.nested())
    }
}
