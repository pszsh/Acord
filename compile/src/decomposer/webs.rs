use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::{typed_higher, Expr, LambdaDef, Op, Stmt};

use super::cut::rebuild;
use super::dynlower::mentioned_in;
use std::iter::once;
use super::resolve::Kind;

pub(super) const PRIME: char = '\'';

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Def {
    Unset(usize),
    Param(usize),
    At(usize),
    Bound(usize, usize),
}

type State = HashMap<String, BTreeSet<Def>>;
type Flow = Option<State>;

struct Reach<'a> {
    locals: &'a HashSet<String>,
    unset_ids: HashMap<String, usize>,
    names: HashMap<Def, String>,
    uses: HashMap<usize, BTreeSet<Def>>,
    chained: Vec<(Def, BTreeSet<Def>)>,
    shapes: HashMap<Def, Shape>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Shape {
    Text,
    Truth,
    List,
    Record,
    Other,
}

fn shape(e: &Expr) -> Shape {
    match e {
        Expr::Str(_) => Shape::Text,
        Expr::BinOp(Op::Add, a, b) if shape(a) == Shape::Text || shape(b) == Shape::Text => Shape::Text,
        Expr::Bool(_) | Expr::UnaryOp(Op::Not, _) => Shape::Truth,
        Expr::BinOp(Op::Eq | Op::Neq | Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::And | Op::Or, _, _) => Shape::Truth,
        Expr::Array(_) => Shape::List,
        Expr::Call(name, _) if name == "push" => Shape::List,
        Expr::Struct(_) => Shape::Record,
        _ => Shape::Other,
    }
}

pub(super) fn split(params: &[String], body: &[Stmt], locals: &HashSet<String>, whole: &HashSet<String>) -> Option<Vec<Stmt>> {
    let splittable: HashSet<String> = locals.difference(whole).cloned().collect();
    let locals = &splittable;
    let mut reach = Reach { locals, unset_ids: HashMap::new(), names: HashMap::new(), uses: HashMap::new(), chained: Vec::new(), shapes: HashMap::new() };
    let mut state = State::new();
    for (i, p) in params.iter().enumerate().filter(|(_, p)| locals.contains(*p)) {
        reach.names.insert(Def::Param(i), p.clone());
        state.insert(p.clone(), BTreeSet::from([Def::Param(i)]));
    }
    let mut flow = Some(state);
    reach.block(body, &mut flow);
    let named = reach.webs()?;
    Some(Rename { named: &named, uses: &reach.uses }.block(body))
}

impl Reach<'_> {
    fn block(&mut self, stmts: &[Stmt], flow: &mut Flow) {
        for s in stmts {
            if flow.is_none() {
                return;
            }
            self.stmt(s, flow);
        }
    }

    fn stmt(&mut self, s: &Stmt, flow: &mut Flow) {
        match s {
            Stmt::Let(x, _, e) | Stmt::Const(x, _, e) | Stmt::Assign(x, e) => {
                self.expr(e, flow);
                let before = flow
                    .as_ref()
                    .and_then(|state| state.get(x))
                    .filter(|_| self.locals.contains(x) && mentioned_in(e).contains(x))
                    .cloned();
                if let Some(before) = before {
                    self.chained.push((Def::At(address(s)), before));
                }
                self.shapes.insert(Def::At(address(s)), shape(e));
                self.define(x, Def::At(address(s)), flow);
            }
            Stmt::ExprStmt(e) => self.expr(e, flow),
            Stmt::Return(e) => {
                self.expr(e, flow);
                *flow = None;
            }
            Stmt::PathAssign(target, e) => {
                self.expr(target, flow);
                self.expr(e, flow);
            }
            Stmt::IfElse(c, then, otherwise) => {
                self.expr(c, flow);
                let mut taken = flow.clone();
                self.block(then, &mut taken);
                let mut skipped = flow.clone();
                if let Some(otherwise) = otherwise {
                    self.block(otherwise, &mut skipped);
                }
                *flow = merged(taken, skipped);
            }
            Stmt::While(c, body) => {
                loop {
                    let before = flow.clone();
                    self.expr(c, flow);
                    let mut pass = flow.clone();
                    self.block(body, &mut pass);
                    *flow = merged(flow.take(), pass);
                    if *flow == before {
                        break;
                    }
                }
                self.expr(c, flow);
            }
            Stmt::ForLoop(x, items, body) => {
                self.expr(items, flow);
                let held = flow.as_ref().and_then(|state| state.get(x).cloned());
                self.repeated(flow, &[(x.clone(), Def::At(address(s)))], body);
                if let Some(state) = flow {
                    match held {
                        Some(defs) => state.insert(x.clone(), defs),
                        None => state.remove(x),
                    };
                }
            }
            _ => {}
        }
    }

    fn repeated(&mut self, flow: &mut Flow, bound: &[(String, Def)], body: &[Stmt]) {
        loop {
            let before = flow.clone();
            let mut pass = flow.clone();
            for (name, def) in bound {
                self.define(name, *def, &mut pass);
            }
            self.block(body, &mut pass);
            *flow = merged(flow.take(), pass);
            if *flow == before {
                break;
            }
        }
    }

    fn define(&mut self, x: &str, def: Def, flow: &mut Flow) {
        if !self.locals.contains(x) {
            return;
        }
        self.names.insert(def, x.to_string());
        if let Some(state) = flow {
            state.insert(x.to_string(), BTreeSet::from([def]));
        }
    }

    fn expr(&mut self, e: &Expr, flow: &mut Flow) {
        let Some(state) = flow.as_ref() else { return };
        match e {
            Expr::Ident(x) if self.locals.contains(x) => {
                let defs = match state.get(x) {
                    Some(defs) => defs.clone(),
                    None => BTreeSet::from([self.unset(x)]),
                };
                self.uses.entry(address(e)).or_default().extend(defs);
            }
            Expr::Call(name, args) if typed_higher(name, args).is_some() => {
                let (closure, rest) = args.split_last().expect("a higher-order call has its closure last");
                for a in rest {
                    self.expr(a, flow);
                }
                let Expr::Lambda(def) = closure else { unreachable!("typed_higher takes a closure last") };
                self.repeated(flow, &lambda_params(def), &def.body);
            }
            Expr::Lambda(def) => {
                let mut inside = flow.clone();
                for (name, def) in lambda_params(def) {
                    self.define(&name, def, &mut inside);
                }
                self.block(&def.body, &mut inside);
            }
            _ => {
                rebuild(e, &mut |child| {
                    self.expr(child, flow);
                    Expr::Bool(false)
                });
            }
        }
    }

    fn unset(&mut self, x: &str) -> Def {
        let next = self.unset_ids.len();
        let id = *self.unset_ids.entry(x.to_string()).or_insert(next);
        let def = Def::Unset(id);
        self.names.insert(def, x.to_string());
        def
    }

    fn webs(&self) -> Option<HashMap<Def, String>> {
        let mut parent: HashMap<Def, Def> = self.names.keys().map(|&d| (d, d)).collect();
        let chains = self.chained.iter().map(|(def, before)| once(*def).chain(before.iter().copied()).collect::<BTreeSet<Def>>());
        for defs in self.uses.values().cloned().chain(chains) {
            join(&mut parent, &defs);
        }
        let mut by_name: HashMap<&str, BTreeSet<Def>> = HashMap::new();
        for (d, name) in &self.names {
            by_name.entry(name).or_default().insert(*d);
        }
        for defs in by_name.values() {
            if !self.kinds_differ(&mut parent, defs) {
                join(&mut parent, defs);
            }
        }
        let mut roots: HashMap<&str, BTreeSet<Def>> = HashMap::new();
        for (name, defs) in &by_name {
            roots.insert(name, defs.iter().map(|&d| root(&mut parent, d)).collect());
        }
        if roots.values().all(|r| r.len() == 1) {
            return None;
        }
        let mut named: HashMap<Def, String> = HashMap::new();
        for (name, webs) in &roots {
            for (k, r) in webs.iter().enumerate() {
                let web = match k {
                    0 => name.to_string(),
                    _ => format!("{name}{PRIME}{k}"),
                };
                named.insert(*r, web);
            }
        }
        let every: Vec<Def> = self.names.keys().copied().collect();
        Some(every.into_iter().map(|d| (d, named[&root(&mut parent, d)].clone())).collect())
    }

    fn kinds_differ(&self, parent: &mut HashMap<Def, Def>, defs: &BTreeSet<Def>) -> bool {
        let mut shapes: BTreeMap<Def, BTreeSet<Shape>> = BTreeMap::new();
        for &d in defs {
            let shape = self.shapes.get(&d).copied().unwrap_or(Shape::Other);
            shapes.entry(root(parent, d)).or_default().insert(shape);
        }
        let webs: Vec<&BTreeSet<Shape>> = shapes.values().collect();
        webs.iter().any(|w| w.iter().any(|s| *s != Shape::Other)) && webs.windows(2).any(|pair| pair[0] != pair[1])
    }
}

fn join(parent: &mut HashMap<Def, Def>, defs: &BTreeSet<Def>) {
    let mut each = defs.iter();
    let Some(&first) = each.next() else { return };
    for &other in each {
        let (a, b) = (root(parent, first), root(parent, other));
        if a != b {
            parent.insert(a.max(b), a.min(b));
        }
    }
}

pub(super) fn joined<'k>(kinds: impl Iterator<Item = (&'k String, &'k Kind)>) -> HashMap<String, String> {
    let mut words: BTreeMap<String, Vec<(String, &'static str)>> = BTreeMap::new();
    for (var, kind) in kinds {
        let (name, _) = var.split_once(PRIME).unwrap_or((var, ""));
        words.entry(name.to_string()).or_default().push((var.clone(), kind.word()));
    }
    words
        .into_iter()
        .map(|(name, mut webs)| {
            webs.sort();
            let mut shown: Vec<&str> = Vec::new();
            for (_, word) in webs {
                if !shown.contains(&word) {
                    shown.push(word);
                }
            }
            (name, shown.join(" or "))
        })
        .collect()
}

fn lambda_params(def: &LambdaDef) -> Vec<(String, Def)> {
    let at = def as *const LambdaDef as usize;
    def.params.iter().enumerate().map(|(i, p)| (p.clone(), Def::Bound(at, i))).collect()
}

fn root(parent: &mut HashMap<Def, Def>, d: Def) -> Def {
    let up = parent[&d];
    if up == d {
        return d;
    }
    let top = root(parent, up);
    parent.insert(d, top);
    top
}

fn merged(a: Flow, b: Flow) -> Flow {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(mut a), Some(b)) => {
            for (name, defs) in b {
                a.entry(name).or_default().extend(defs);
            }
            Some(a)
        }
    }
}

fn address<T>(at: &T) -> usize {
    at as *const T as usize
}

struct Rename<'r> {
    named: &'r HashMap<Def, String>,
    uses: &'r HashMap<usize, BTreeSet<Def>>,
}

impl Rename<'_> {
    fn block(&self, stmts: &[Stmt]) -> Vec<Stmt> {
        stmts.iter().map(|s| self.stmt(s)).collect()
    }

    fn defined(&self, x: &str, def: Def) -> String {
        self.named.get(&def).cloned().unwrap_or_else(|| x.to_string())
    }

    fn stmt(&self, s: &Stmt) -> Stmt {
        let at = Def::At(address(s));
        match s {
            Stmt::Let(x, ann, e) => Stmt::Let(self.defined(x, at), ann.clone(), self.expr(e)),
            Stmt::Const(x, ann, e) => Stmt::Const(self.defined(x, at), ann.clone(), self.expr(e)),
            Stmt::Assign(x, e) => Stmt::Assign(self.defined(x, at), self.expr(e)),
            Stmt::ExprStmt(e) => Stmt::ExprStmt(self.expr(e)),
            Stmt::Return(e) => Stmt::Return(self.expr(e)),
            Stmt::PathAssign(target, e) => Stmt::PathAssign(self.expr(target), self.expr(e)),
            Stmt::IfElse(c, then, otherwise) => {
                Stmt::IfElse(self.expr(c), self.block(then), otherwise.as_ref().map(|o| self.block(o)))
            }
            Stmt::While(c, body) => Stmt::While(self.expr(c), self.block(body)),
            Stmt::ForLoop(x, items, body) => Stmt::ForLoop(self.defined(x, at), self.expr(items), self.block(body)),
            other => other.clone(),
        }
    }

    fn expr(&self, e: &Expr) -> Expr {
        match e {
            Expr::Ident(x) => match self.uses.get(&address(e)).and_then(|defs| defs.first()) {
                Some(def) => Expr::Ident(self.defined(x, *def)),
                None => e.clone(),
            },
            Expr::Lambda(def) => {
                let params = lambda_params(def).into_iter().map(|(p, d)| self.defined(&p, d)).collect();
                Expr::Lambda(Rc::new(LambdaDef { params, body: self.block(&def.body), identity: def.identity }))
            }
            _ => rebuild(e, &mut |child| self.expr(child)),
        }
    }
}
