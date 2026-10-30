use std::cell::{RefCell, RefMut};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::{typed_higher, Expr, LambdaDef, Op, Stmt, TypedHigher};

use super::arrt::Stored;
use super::resolve::variant_source;
use super::dynlower::mentioned_names;
use super::lower::bounds::{assigned_names, assignment_sites, growth, moved, multiplied, reads, Growth};
use super::lower::idioms::halved;
use super::integral::{address, exponent_literal, Integrality};
use super::resolve::Kind;
use super::interval::{
    blended, bound, ceiling, combined, divided, flipped, least_of, literal, magnitude, most_of, negated, negative, power, quotient, range_ends,
    remainder, remainder_by_any, two_to, Interval,
};

const CALL_DEPTH: usize = 8;
const PASSES_BEFORE_WIDENING: usize = 2;
const POWERS: u32 = 64;

type Values = Option<Interval>;
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Slot<'a> {
    Name(&'a str),
    Element(&'a str, i64),
}

type Env<'a> = HashMap<Slot<'a>, Values>;

const ELEMENTS: usize = 64;
const DECIDED_PASSES: usize = 4096;
pub type FnBody<'a> = (&'a str, &'a [String], &'a Rc<Vec<Stmt>>);

const UNKNOWN: Values = Some(Interval { least: None, most: None });

#[derive(Default)]
struct Classes {
    parent: Vec<usize>,
    values: Vec<Values>,
    lengths: Vec<Values>,
    elements: Vec<Option<usize>>,
    names: Vec<HashMap<String, usize>>,
    results: Vec<Option<usize>>,
    made: HashMap<usize, usize>,
    changed: bool,
}

impl Classes {
    fn sized(functions: usize) -> Classes {
        Classes { names: vec![HashMap::new(); functions], results: vec![None; functions], ..Classes::default() }
    }

    fn named(&mut self, of: usize, name: &str) -> usize {
        if let Some(&found) = self.names[of].get(name) {
            return found;
        }
        let made = self.fresh();
        self.names[of].insert(name.to_string(), made);
        made
    }

    fn result(&mut self, of: usize) -> usize {
        match self.results[of] {
            Some(found) => found,
            None => {
                let made = self.fresh();
                self.results[of] = Some(made);
                made
            }
        }
    }

    fn made_at(&mut self, at: usize) -> usize {
        if let Some(&found) = self.made.get(&at) {
            return found;
        }
        let made = self.fresh();
        self.made.insert(at, made);
        made
    }

    fn fresh(&mut self) -> usize {
        let made = self.parent.len();
        self.parent.push(made);
        self.values.push(None);
        self.lengths.push(None);
        self.elements.push(None);
        made
    }

    fn measure(&mut self, at: usize, length: Values) {
        let root = self.root(at);
        let joined = joined(self.lengths[root], length);
        if joined != self.lengths[root] {
            self.lengths[root] = joined;
            self.changed = true;
        }
    }

    fn root(&mut self, mut at: usize) -> usize {
        while self.parent[at] != at {
            self.parent[at] = self.parent[self.parent[at]];
            at = self.parent[at];
        }
        at
    }

    fn values(&mut self, at: usize) -> Values {
        let root = self.root(at);
        self.values[root]
    }

    fn store(&mut self, at: usize, v: Interval) {
        let root = self.root(at);
        let grown = grown(self.values[root], Some(v));
        if grown != self.values[root] {
            self.values[root] = grown;
            self.changed = true;
        }
    }

    fn elements(&mut self, at: usize) -> usize {
        let root = self.root(at);
        match self.elements[root] {
            Some(found) => found,
            None => {
                let made = self.fresh();
                self.elements[root] = Some(made);
                made
            }
        }
    }

    fn join(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.root(a), self.root(b));
        if ra == rb {
            return;
        }
        self.changed = true;
        self.parent[rb] = ra;
        self.values[ra] = grown(self.values[ra], self.values[rb]);
        self.lengths[ra] = joined(self.lengths[ra], self.lengths[rb]);
        match (self.elements[ra], self.elements[rb]) {
            (Some(ea), Some(eb)) => self.join(ea, eb),
            (None, eb) => self.elements[ra] = eb,
            (Some(_), None) => {}
        }
    }

    fn open_empty(&mut self) {
        for at in 0..self.parent.len() {
            if self.parent[at] == at && self.values[at].is_none() {
                self.values[at] = UNKNOWN;
            }
        }
    }

    fn width(&mut self, at: Option<usize>) -> Stored {
        match at.map(|at| self.values(at)) {
            Some(Some(Interval { least: Some(lo), most: Some(hi) })) => Stored::fitting(lo, hi),
            _ => Stored::I64,
        }
    }
}

fn joined(a: Values, b: Values) -> Values {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(a.widened(b)),
    }
}

fn grown(held: Values, more: Values) -> Values {
    match (held, more) {
        (None, first) => first,
        (Some(held), Some(more)) if held.widened(more) != held => rounded(Some(held.widened(more))),
        (held, _) => held,
    }
}

fn rounded(v: Values) -> Values {
    v.map(|i| {
        let open = Interval { least: i.least.filter(|&lo| lo >= 0).map(|_| 0), most: None };
        match (i.least, i.most) {
            (Some(lo), Some(hi)) => match Stored::fitting(lo, hi) {
                Stored::I64 => open,
                narrow => Interval::held_by(narrow),
            },
            _ => open,
        }
    })
}

fn known(env: &Env, name: &str) -> Values {
    env.get(&Slot::Name(name)).copied().unwrap_or(UNKNOWN)
}

fn without_elements(env: &mut Env, array: &str) {
    env.retain(|slot, _| !matches!(slot, Slot::Element(a, _) if *a == array));
}

fn singleton(v: Values) -> Option<i64> {
    v.and_then(|k| k.least.filter(|&least| k.most == Some(least)))
}

fn written_roots<'a>(body: &'a [Stmt], out: &mut HashSet<&'a str>) {
    for s in body {
        match s {
            Stmt::PathAssign(target, _) => {
                if let Expr::Ident(n) = root_of(target) {
                    out.insert(n);
                }
            }
            Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) => written_roots(inner, out),
            Stmt::IfElse(_, then, els) => {
                written_roots(then, out);
                if let Some(els) = els {
                    written_roots(els, out);
                }
            }
            _ => {}
        }
    }
}

fn merged<'a>(a: Option<Env<'a>>, b: Option<Env<'a>>) -> Option<Env<'a>> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(
            a.into_iter()
                .filter_map(|(name, x)| {
                    let both = joined(x, *b.get(&name)?);
                    (both != UNKNOWN).then_some((name, both))
                })
                .collect(),
        ),
    }
}

fn forgetting<'a>(at: &Env<'a>, body: &[Stmt]) -> Env<'a> {
    let changed = assigned_names(body);
    let mut written = HashSet::new();
    written_roots(body, &mut written);
    at.iter()
        .filter(|(slot, _)| match slot {
            Slot::Name(name) => !changed.contains(*name),
            Slot::Element(array, _) => !changed.contains(*array) && !written.contains(*array),
        })
        .map(|(slot, v)| (*slot, *v))
        .collect()
}

fn widened<'a>(before: &Env<'a>, after: Env<'a>) -> Env<'a> {
    after
        .into_iter()
        .map(|(name, now)| {
            let kept = match (before.get(&name).copied().flatten(), now) {
                (Some(was), Some(now)) => Some(Interval {
                    least: now.least.filter(|&k| was.least.is_some_and(|w| k >= w)),
                    most: now.most.filter(|&k| was.most.is_some_and(|w| k <= w)),
                }),
                (_, now) => now,
            };
            (name, kept)
        })
        .filter(|(_, v)| *v != UNKNOWN)
        .collect()
}

fn number(n: f64) -> Values {
    match n.is_finite() && n.abs() < 9.0e18 {
        true => Some(Interval::between(n.floor() as i64, n.ceil() as i64)),
        false => UNKNOWN,
    }
}

fn spanned(from: Values, to: Values) -> Values {
    from.zip(to).map(|(a, b)| Interval { least: a.least, most: b.most.and_then(|k| k.checked_sub(1)) })
}

fn counted(from: Values, to: Values) -> Values {
    from.zip(to).map(|(a, b)| {
        let span = combined(Op::Sub, b, a);
        Interval { least: span.least.map(|k| k.max(0)), most: span.most.map(|k| k.max(0)) }
    })
}

#[derive(Clone, Copy)]
struct Seen {
    values: Values,
    node: Option<usize>,
}

impl Seen {
    fn number(values: Values) -> Seen {
        Seen { values, node: None }
    }

    fn array(node: usize) -> Seen {
        Seen { values: None, node: Some(node) }
    }
}

struct Defined {
    name: String,
    params: Vec<String>,
    body: Rc<Vec<Stmt>>,
    loops: bool,
}

pub fn escaping(program: &[Stmt]) -> HashSet<String> {
    let mut found = Escapes { names: HashSet::new(), depth: 0 };
    found.block(program, false);
    found.names
}

struct Escapes {
    names: HashSet<String>,
    depth: usize,
}

impl Escapes {
    fn block(&mut self, body: &[Stmt], unseen: bool) {
        for s in body {
            self.stmt(s, unseen);
        }
    }

    fn stmt(&mut self, s: &Stmt, unseen: bool) {
        match s {
            Stmt::Let(_, _, e)
            | Stmt::Const(_, _, e)
            | Stmt::Assign(_, e)
            | Stmt::Return(e)
            | Stmt::ExprStmt(e)
            | Stmt::CellAssign { value: e, .. } => self.expr(e, unseen),
            Stmt::PathAssign(target, e) => {
                self.expr(target, unseen);
                self.expr(e, unseen);
            }
            Stmt::While(c, body) | Stmt::ForLoop(_, c, body) => {
                self.expr(c, unseen);
                self.block(body, unseen);
            }
            Stmt::IfElse(c, then, other) => {
                self.expr(c, unseen);
                self.block(then, unseen);
                if let Some(other) = other {
                    self.block(other, unseen);
                }
            }
            Stmt::FnDef { body, .. } => {
                let nested = self.depth > 0;
                self.depth += 1;
                self.block(body, unseen || nested);
                self.depth -= 1;
            }
            Stmt::ImplBlock { methods, .. } => self.block(methods, true),
            _ => {}
        }
    }

    fn expr(&mut self, e: &Expr, unseen: bool) {
        match e {
            Expr::Ident(name) | Expr::SolveMacro { source_fn: name, .. } => {
                self.names.insert(name.clone());
            }
            Expr::Call(name, args) => {
                if unseen {
                    self.names.insert(name.clone());
                }
                args.iter().for_each(|a| self.expr(a, unseen));
            }
            Expr::MethodCall(receiver, name, args) => {
                self.names.insert(name.clone());
                self.expr(receiver, unseen);
                args.iter().for_each(|a| self.expr(a, unseen));
            }
            Expr::Path { segments, args, .. } => {
                self.names.extend(segments.last().cloned());
                args.iter().flatten().for_each(|a| self.expr(a, unseen));
            }
            Expr::Lambda(def) => self.block(&def.body, true),
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
                self.expr(a, unseen);
                self.expr(b, unseen);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => self.expr(a, unseen),
            Expr::Array(items) | Expr::StaticCall(_, _, items) => items.iter().for_each(|a| self.expr(a, unseen)),
            Expr::Struct(fields) => fields.iter().for_each(|(_, v)| self.expr(v, unseen)),
            _ => {}
        }
    }
}

fn loops(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::While(..) | Stmt::ForLoop(..) => true,
        Stmt::IfElse(_, then, otherwise) => loops(then) || otherwise.as_deref().is_some_and(loops),
        _ => false,
    })
}

#[derive(Default)]
pub struct Ranges {
    fns: Vec<Defined>,
    index: HashMap<String, usize>,
    classes: RefCell<Classes>,
    memo: RefCell<HashMap<(usize, Vec<Values>), Values>>,
    summaries: RefCell<Vec<Values>>,
    calling: RefCell<Vec<usize>>,
    two_slots: RefCell<Vec<usize>>,
    given: RefCell<Vec<Vec<Values>>>,
    escaped: Vec<bool>,
    callers: Vec<Vec<usize>>,
    called: RefCell<Vec<bool>>,
    passed_in: HashSet<usize>,
}

impl Ranges {
    pub fn analyze(fns: &[FnBody], integral: &Integrality, escaped: &HashSet<String>) -> Ranges {
        let mut defined: Vec<Defined> = fns
            .iter()
            .map(|(name, params, body)| Defined {
                name: name.to_string(),
                params: params.to_vec(),
                body: Rc::clone(body),
                loops: loops(body),
            })
            .collect();
        defined.sort_by(|a, b| a.name.cmp(&b.name));
        let mut ranges = Ranges {
            index: defined.iter().enumerate().map(|(at, d)| (d.name.clone(), at)).collect(),
            classes: RefCell::new(Classes::sized(defined.len())),
            summaries: RefCell::new(vec![None; defined.len()]),
            given: RefCell::new(defined.iter().map(|d| vec![None; d.params.len()]).collect()),
            escaped: defined.iter().map(|d| escaped.contains(&d.name)).collect(),
            callers: defined
                .iter()
                .map(|d| (0..defined.len()).filter(|&at| defined[at].name != d.name && mentioned_names(&defined[at].body).contains(&d.name)).collect())
                .collect(),
            called: RefCell::new(vec![false; defined.len()]),
            fns: defined,
            ..Ranges::default()
        };
        ranges.settle(integral);
        ranges.classes.borrow_mut().open_empty();
        ranges.settle(integral);
        ranges.passed_in = ranges.reached_by_parameters();
        ranges
    }

    fn reached_by_parameters(&self) -> HashSet<usize> {
        let mut classes = self.classes.borrow_mut();
        let mut next: Vec<usize> = Vec::new();
        for (at, defined) in self.fns.iter().enumerate() {
            next.extend(defined.params.iter().filter_map(|p| classes.names[at].get(p).copied()));
        }
        let mut reached = HashSet::new();
        while let Some(node) = next.pop() {
            let root = classes.root(node);
            if reached.insert(root) {
                next.extend(classes.elements[root]);
            }
        }
        reached
    }

    fn waits(&self, at: usize) -> bool {
        !self.callers[at].is_empty() && !self.escaped[at] && !self.called.borrow()[at]
    }

    fn settle(&self, integral: &Integrality) {
        loop {
            self.classes.borrow_mut().changed = false;
            self.memo.borrow_mut().clear();
            let mut summarized = false;
            let given_before = self.given.borrow().clone();
            let called_before = self.called.borrow().clone();
            for (at, defined) in self.fns.iter().enumerate() {
                if self.waits(at) {
                    continue;
                }
                let mut walk = Walk::new(self, integral, at, true);
                walk.block(&defined.body, Some(self.entry(at)), true);
                let mut summaries = self.summaries.borrow_mut();
                let grown = grown(summaries[at], walk.returned);
                if grown != summaries[at] {
                    summaries[at] = grown;
                    summarized = true;
                }
            }
            if !summarized && !self.classes.borrow().changed && *self.given.borrow() == given_before && *self.called.borrow() == called_before {
                let waiting: Vec<usize> = (0..self.fns.len()).filter(|&at| self.waits(at)).collect();
                let Some(&first) = waiting.first() else { return };
                let outermost: Vec<usize> = waiting.iter().copied().filter(|&at| self.callers[at].iter().all(|c| !waiting.contains(c))).collect();
                for at in if outermost.is_empty() { vec![first] } else { outermost } {
                    self.called.borrow_mut()[at] = true;
                }
            }
        }
    }

    fn entry(&self, at: usize) -> Env<'_> {
        let params = &self.fns[at].params;
        params.iter().zip(self.parameter_values(at)).map(|(p, v)| (Slot::Name(p.as_str()), Some(v))).filter(|(_, v)| *v != UNKNOWN).collect()
    }

    fn parameter_values(&self, at: usize) -> Vec<Interval> {
        let given = &self.given.borrow()[at];
        given.iter().map(|v| v.filter(|_| !self.escaped[at]).unwrap_or_default()).collect()
    }

    fn at(&self, of: &str) -> Option<usize> {
        self.index.get(variant_source(of)).copied()
    }

    pub fn parameters(&self, of: &str) -> Vec<Interval> {
        self.at(of).map(|at| self.parameter_values(at)).unwrap_or_default()
    }

    fn record_arguments(&self, callee: usize, seen: &[Seen]) {
        if seen.iter().all(|s| s.values.is_some()) {
            self.called.borrow_mut()[callee] = true;
        }
        let mut given = self.given.borrow_mut();
        for (held, s) in given[callee].iter_mut().zip(seen) {
            *held = grown(*held, s.values);
        }
    }

    pub fn stored(&self, of: &str, name: &str) -> Stored {
        self.width(self.class(of, name))
    }

    pub fn length(&self, of: &str, name: &str) -> Option<i64> {
        let class = self.class(of, name).filter(|class| !self.passed_in.contains(class))?;
        let held = self.classes.borrow().lengths[class]?;
        held.least.filter(|&k| held.most == Some(k))
    }

    pub fn held(&self, of: &str, name: &str) -> Interval {
        match self.class(of, name) {
            Some(class) if !self.passed_in.contains(&class) && !self.in_two_slots(Some(class)) => {
                self.classes.borrow_mut().values(class).unwrap_or_default()
            }
            _ => Interval::default(),
        }
    }

    pub fn parameter(&self, of: &str, at: usize) -> Stored {
        self.width(self.parameter_class(of, at))
    }

    pub fn parameter_class(&self, of: &str, at: usize) -> Option<usize> {
        let param = self.fns[self.at(of)?].params.get(at)?;
        self.class(of, param)
    }

    pub fn returned(&self, of: &str) -> Stored {
        self.width(self.result_class(of))
    }

    pub fn class(&self, of: &str, name: &str) -> Option<usize> {
        let at = self.at(of)?;
        let mut classes = self.classes.borrow_mut();
        let node = classes.names[at].get(name).copied()?;
        Some(classes.root(node))
    }

    pub fn result_class(&self, of: &str) -> Option<usize> {
        let at = self.at(of)?;
        let mut classes = self.classes.borrow_mut();
        let node = classes.results[at]?;
        Some(classes.root(node))
    }

    pub fn learn_two_slots(&self, class: usize) -> bool {
        if self.needs_two_slots(class) {
            return false;
        }
        self.two_slots.borrow_mut().push(class);
        true
    }

    pub fn needs_two_slots(&self, class: usize) -> bool {
        self.in_two_slots(Some(class))
    }

    fn in_two_slots(&self, class: Option<usize>) -> bool {
        let Some(class) = class else { return false };
        let mut classes = self.classes.borrow_mut();
        let root = classes.root(class);
        self.two_slots.borrow().iter().any(|&learned| classes.root(learned) == root)
    }

    fn width(&self, class: Option<usize>) -> Stored {
        match self.in_two_slots(class) {
            true => Stored::I128,
            false => self.classes.borrow_mut().width(class),
        }
    }

    pub fn learned_kind(&self, of: &str, name: &str, kind: Kind) -> Kind {
        match kind {
            Kind::IntArray(_) if self.in_two_slots(self.class(of, name)) => Kind::IntArray(Stored::I128),
            other => other,
        }
    }

    pub fn learned_result(&self, of: &str, kind: Kind) -> Kind {
        match kind {
            Kind::IntArray(_) if self.in_two_slots(self.result_class(of)) => Kind::IntArray(Stored::I128),
            other => other,
        }
    }

    pub fn returns(&self, integral: &Integrality, of: &str, args: &[Interval]) -> Interval {
        let Some(at) = self.at(of) else { return Interval::default() };
        self.returned_by(integral, at, args.iter().map(|&a| Some(a)).collect()).unwrap_or_default()
    }

    fn returned_by(&self, integral: &Integrality, of: usize, args: Vec<Values>) -> Values {
        if self.fns[of].loops {
            return self.summaries.borrow()[of];
        }
        let key = (of, args);
        if let Some(&found) = self.memo.borrow().get(&key) {
            return found;
        }
        {
            let calling = self.calling.borrow();
            if calling.len() >= CALL_DEPTH || calling.contains(&of) {
                return UNKNOWN;
            }
        }
        let defined = &self.fns[of];
        let env: Env = defined
            .params
            .iter()
            .zip(&key.1)
            .filter(|(_, v)| **v != UNKNOWN)
            .map(|(param, &v)| (Slot::Name(param.as_str()), v))
            .collect();
        self.calling.borrow_mut().push(of);
        let mut walk = Walk::new(self, integral, of, false);
        walk.block(&defined.body, Some(env), true);
        let found = walk.returned;
        self.calling.borrow_mut().pop();
        self.memo.borrow_mut().insert(key, found);
        found
    }
}

struct Written<'r> {
    array: &'r str,
    index: &'r Expr,
    key: String,
    values: Values,
}

fn offset_of(e: &Expr) -> (Option<String>, Option<i64>) {
    if let Some(k) = literal(e) {
        return (None, Some(k));
    }
    match e {
        Expr::BinOp(Op::Add, x, y) => match (literal(x), literal(y)) {
            (_, Some(k)) => (Some(format!("{x:?}")), Some(k)),
            (Some(k), _) => (Some(format!("{y:?}")), Some(k)),
            _ => (Some(format!("{e:?}")), Some(0)),
        },
        Expr::BinOp(Op::Sub, x, y) if let Some(k) = literal(y) => (Some(format!("{x:?}")), k.checked_neg()),
        _ => (Some(format!("{e:?}")), Some(0)),
    }
}

fn apart(a: &Expr, b: &Expr) -> bool {
    let ((x, i), (y, j)) = (offset_of(a), offset_of(b));
    x == y && i.is_some() && j.is_some() && i != j
}

fn root_of(e: &Expr) -> &Expr {
    match e {
        Expr::Index(base, _) => root_of(base),
        other => other,
    }
}

fn lambda_writes<'a>(e: &'a Expr, out: &mut HashSet<&'a str>) {
    match e {
        Expr::Lambda(def) => written_roots(&def.body, out),
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
            lambda_writes(a, out);
            lambda_writes(b, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => lambda_writes(a, out),
        Expr::Call(_, items) | Expr::Array(items) | Expr::StaticCall(_, _, items) => items.iter().for_each(|x| lambda_writes(x, out)),
        Expr::MethodCall(receiver, _, args) => {
            lambda_writes(receiver, out);
            args.iter().for_each(|x| lambda_writes(x, out));
        }
        Expr::Path { args, .. } => args.iter().flatten().for_each(|x| lambda_writes(x, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| lambda_writes(v, out)),
        _ => {}
    }
}

fn holds_lambda(e: &Expr) -> bool {
    match e {
        Expr::Lambda(_) => true,
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => holds_lambda(a) || holds_lambda(b),
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => holds_lambda(a),
        Expr::Call(_, items) | Expr::Array(items) | Expr::StaticCall(_, _, items) => items.iter().any(holds_lambda),
        Expr::MethodCall(receiver, _, args) => holds_lambda(receiver) || args.iter().any(holds_lambda),
        Expr::Path { args, .. } => args.iter().flatten().any(holds_lambda),
        Expr::Struct(fields) => fields.iter().any(|(_, v)| holds_lambda(v)),
        _ => false,
    }
}

struct Walk<'r> {
    ranges: &'r Ranges,
    integral: &'r Integrality,
    of: usize,
    name: &'r str,
    params: &'r [String],
    recording: bool,
    returned: Values,
    closures: usize,
    bound: Vec<(&'r str, bool)>,
    written: Vec<Written<'r>>,
    budget: usize,
    mapped: Values,
}

impl<'r> Walk<'r> {
    fn new(ranges: &'r Ranges, integral: &'r Integrality, of: usize, recording: bool) -> Walk<'r> {
        let defined = &ranges.fns[of];
        Walk {
            ranges,
            integral,
            of,
            name: &defined.name,
            params: &defined.params,
            recording,
            returned: None,
            closures: 0,
            bound: Vec::new(),
            written: Vec::new(),
            budget: DECIDED_PASSES,
            mapped: None,
        }
    }

    fn seeds(&mut self, e: &'r Expr, env: &Env<'r>) -> Vec<(i64, Values)> {
        match e {
            Expr::Array(items) if items.len() <= ELEMENTS => {
                items.iter().enumerate().map(|(at, item)| (at as i64, self.quiet(item, env))).filter(|(_, v)| v.is_some()).collect()
            }
            Expr::Call(name, args) if name == "map" && args.len() == 2 => {
                let Some((from, to)) = range_ends(&args[0]) else { return Vec::new() };
                match (singleton(self.quiet(from, env)), singleton(self.quiet(to, env)), self.mapped) {
                    (Some(0), Some(n), Some(v)) if (0..=ELEMENTS as i64).contains(&n) => (0..n).map(|at| (at, Some(v))).collect(),
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn forget(&mut self, name: &str) {
        self.written.retain(|w| w.array != name && !reads(w.index, name));
    }

    fn remember(&mut self, target: &'r Expr, values: Values) {
        let (Expr::Index(base, index), Expr::Ident(array)) = (target, root_of(target)) else { return };
        let direct = matches!(&**base, Expr::Ident(_));
        self.written.retain(|w| w.array != array || direct && apart(w.index, index));
        if direct && values.is_some() {
            self.written.push(Written { array, index, key: format!("{index:?}"), values });
        }
    }

    fn forwarded(&self, base: &Expr, index: &Expr) -> Option<Values> {
        let Expr::Ident(array) = base else { return None };
        let key = format!("{index:?}");
        self.written.iter().rev().find(|w| w.array == array && w.key == key).map(|w| w.values)
    }

    fn classes(&self) -> RefMut<'r, Classes> {
        self.ranges.classes.borrow_mut()
    }

    fn named(&self, name: &str) -> usize {
        self.classes().named(self.of, name)
    }

    fn made(&self, e: &Expr) -> usize {
        self.classes().made_at(address(e))
    }

    fn outside(&self, e: &Expr) -> usize {
        let made = self.made(e);
        self.classes().store(made, Interval::default());
        self.classes().measure(made, UNKNOWN);
        made
    }

    fn whole_name(&self, name: &str) -> bool {
        if let Some(&(_, whole)) = self.bound.iter().rev().find(|(bound, _)| *bound == name) {
            return whole;
        }
        match self.params.iter().position(|p| p == name) {
            Some(at) => self.integral.whole_params(self.name).get(at).copied().unwrap_or(false),
            None => self.integral.local_is_whole(self.name, name),
        }
    }

    fn whole(&self, e: &Expr) -> bool {
        match e {
            Expr::Ident(name) => self.whole_name(name),
            _ => self.integral.expr_is_integral(e, self.name, self.params),
        }
    }

    fn block(&mut self, stmts: &'r [Stmt], start: Option<Env<'r>>, tail: bool) -> Option<Env<'r>> {
        let outer = std::mem::take(&mut self.written);
        let mut state = start;
        for (at, s) in stmts.iter().enumerate() {
            let Some(env) = state else { break };
            state = self.stmt(s, env, tail && at + 1 == stmts.len());
        }
        self.written = outer;
        state
    }

    fn stmt(&mut self, s: &'r Stmt, mut env: Env<'r>, last: bool) -> Option<Env<'r>> {
        match s {
            Stmt::Let(name, _, e) | Stmt::Assign(name, e) => {
                self.mapped = None;
                let seen = self.expr(e, &env);
                let seeds = self.seeds(e, &env);
                self.bind(name, seen, &mut env);
                self.forget(name);
                self.forget_after(e, &mut env);
                for (at, v) in seeds {
                    env.insert(Slot::Element(name, at), v);
                }
                Some(env)
            }
            Stmt::PathAssign(target, e) => {
                let seen = self.expr(e, &env);
                let (array, place) = self.written(target, &env);
                if let Some(array) = array {
                    self.store(array, seen);
                }
                self.placed(target, place, seen.values, &mut env);
                self.remember(target, seen.values);
                self.forget_after(e, &mut env);
                Some(env)
            }
            Stmt::Return(e) => {
                self.give(e, &env);
                None
            }
            Stmt::ExprStmt(e) if last => {
                self.give(e, &env);
                None
            }
            Stmt::ExprStmt(e) => {
                self.expr(e, &env);
                self.forget_after(e, &mut env);
                Some(env)
            }
            Stmt::IfElse(c, then, otherwise) => {
                self.expr(c, &env);
                self.written.clear();
                let yes = self.refined(env.clone(), c, true);
                let no = self.refined(env, c, false);
                let after_then = self.block(then, Some(yes), last);
                let after_else = match otherwise {
                    Some(b) => self.block(b, Some(no), last),
                    None => Some(no),
                };
                merged(after_then, after_else)
            }
            Stmt::While(c, body) => {
                self.written.clear();
                Some(self.looped(env, Some(c), None, body))
            }
            Stmt::ForLoop(var, iter, body) => {
                let item = self.item_of(iter, &env);
                self.written.clear();
                Some(self.looped(env, None, Some((var, item)), body))
            }
            _ => {
                self.written.clear();
                Some(Env::new())
            }
        }
    }

    fn forget_after(&mut self, e: &'r Expr, env: &mut Env<'r>) {
        if holds_lambda(e) {
            self.written.clear();
            let mut written = HashSet::new();
            lambda_writes(e, &mut written);
            env.retain(|slot, _| !matches!(slot, Slot::Element(array, _) if written.contains(*array)));
        }
    }

    fn placed(&mut self, target: &'r Expr, place: Values, values: Values, env: &mut Env<'r>) {
        let Expr::Ident(array) = root_of(target) else { return };
        let direct = matches!(target, Expr::Index(base, _) if matches!(&**base, Expr::Ident(_)));
        match (direct, singleton(place)) {
            (true, Some(k)) => {
                env.remove(&Slot::Element(array, k));
                let held = env.keys().filter(|slot| matches!(slot, Slot::Element(a, _) if *a == array.as_str())).count();
                match (values, held < ELEMENTS) {
                    (Some(_), true) => {
                        env.insert(Slot::Element(array, k), values);
                    }
                    (Some(_), false) => without_elements(env, array),
                    (None, _) => {}
                }
            }
            _ => without_elements(env, array),
        }
    }

    fn bind(&mut self, name: &'r str, seen: Seen, env: &mut Env<'r>) {
        without_elements(env, name);
        match seen.values {
            UNKNOWN => env.remove(&Slot::Name(name)),
            v => env.insert(Slot::Name(name), v),
        };
        if let Some(from) = seen.node {
            let named = self.named(name);
            self.classes().join(named, from);
        }
    }

    fn store(&mut self, array: usize, seen: Seen) {
        if !self.recording {
            return;
        }
        if let Some(v) = seen.values {
            self.classes().store(array, v);
        }
        if let Some(from) = seen.node {
            let elements = self.classes().elements(array);
            self.classes().join(elements, from);
        }
    }

    fn give(&mut self, e: &'r Expr, env: &Env<'r>) {
        let seen = self.expr(e, env);
        self.returned = joined(self.returned, seen.values);
        if self.closures == 0
            && let Some(from) = seen.node
        {
            let result = self.classes().result(self.of);
            self.classes().join(result, from);
        }
    }

    fn written(&mut self, target: &'r Expr, env: &Env<'r>) -> (Option<usize>, Values) {
        let Expr::Index(base, at) = target else { return (None, UNKNOWN) };
        let place = self.expr(at, env).values;
        (self.array_node(base, env), place)
    }

    fn array_node(&mut self, e: &'r Expr, env: &Env<'r>) -> Option<usize> {
        match e {
            Expr::Ident(name) => Some(self.named(name)),
            Expr::Index(base, at) => {
                self.expr(at, env);
                let outer = self.array_node(base, env)?;
                Some(self.classes().elements(outer))
            }
            _ => None,
        }
    }

    fn refined(&mut self, mut env: Env<'r>, c: &'r Expr, holds: bool) -> Env<'r> {
        for (name, fact) in self.facts(c, holds, &env) {
            if let Some(held) = known(&env, name) {
                env.insert(Slot::Name(name), Some(held.tightened(fact)));
            }
        }
        env
    }

    fn facts(&mut self, c: &'r Expr, holds: bool, env: &Env<'r>) -> Vec<(&'r str, Interval)> {
        match c {
            Expr::BinOp(Op::And, a, b) if holds => [self.facts(a, true, env), self.facts(b, true, env)].concat(),
            Expr::BinOp(Op::Or, a, b) if !holds => [self.facts(a, false, env), self.facts(b, false, env)].concat(),
            Expr::UnaryOp(Op::Not, a) => self.facts(a, !holds, env),
            Expr::BinOp(op, a, b) => {
                let Some(op) = (if holds { Some(*op) } else { negated(*op) }) else { return Vec::new() };
                let mut found = Vec::new();
                if let Expr::Ident(name) = &**a
                    && let Some(other) = self.expr(b, env).values
                    && let Some(fact) = bound(op, other, self.whole_name(name))
                {
                    found.push((name.as_str(), fact));
                }
                if let Expr::Ident(name) = &**b
                    && let Some(other) = self.expr(a, env).values
                    && let Some(fact) = bound(flipped(op), other, self.whole_name(name))
                {
                    found.push((name.as_str(), fact));
                }
                found
            }
            _ => Vec::new(),
        }
    }

    fn walked(&mut self, mut state: Env<'r>, cond: &'r Expr, body: &'r [Stmt]) -> (Env<'r>, bool) {
        while self.budget > 0 {
            match self.decided(cond, &state) {
                Some(false) => return (state, true),
                Some(true) => {
                    self.budget -= 1;
                    let inside = self.refined(state.clone(), cond, true);
                    match self.block(body, Some(inside), false) {
                        Some(next) => state = next,
                        None => return (state, false),
                    }
                }
                None => return (state, false),
            }
        }
        (state, false)
    }

    fn decided(&mut self, c: &'r Expr, env: &Env<'r>) -> Option<bool> {
        match c {
            Expr::BinOp(Op::And, a, b) => match (self.decided(a, env), self.decided(b, env)) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            },
            Expr::BinOp(Op::Or, a, b) => match (self.decided(a, env), self.decided(b, env)) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
            Expr::UnaryOp(Op::Not, a) => self.decided(a, env).map(|d| !d),
            Expr::BinOp(op @ (Op::Lt | Op::Lte | Op::Gt | Op::Gte | Op::Eq | Op::Neq), a, b) => {
                let (x, y) = (self.quiet(a, env)?, self.quiet(b, env)?);
                let (xl, xm, yl, ym) = (x.least?, x.most?, y.least?, y.most?);
                match op {
                    Op::Lt if xm < yl => Some(true),
                    Op::Lt if xl >= ym => Some(false),
                    Op::Lte if xm <= yl => Some(true),
                    Op::Lte if xl > ym => Some(false),
                    Op::Gt if xl > ym => Some(true),
                    Op::Gt if xm <= yl => Some(false),
                    Op::Gte if xl >= ym => Some(true),
                    Op::Gte if xm < yl => Some(false),
                    Op::Eq if xl == xm && yl == ym && xl == yl => Some(true),
                    Op::Eq if xm < yl || ym < xl => Some(false),
                    Op::Neq if xm < yl || ym < xl => Some(true),
                    Op::Neq if xl == xm && yl == ym && xl == yl => Some(false),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn looped(&mut self, entry: Env<'r>, cond: Option<&'r Expr>, each: Option<(&'r str, Seen)>, body: &'r [Stmt]) -> Env<'r> {
        let entry = match cond {
            Some(c) => match self.walked(entry, c, body) {
                (state, true) => return state,
                (state, false) => state,
            },
            None => entry,
        };
        let mut head = entry.clone();
        let mut passes = 0;
        loop {
            let mut inside = match cond {
                Some(c) => {
                    self.expr(c, &head);
                    self.refined(head.clone(), c, true)
                }
                None => head.clone(),
            };
            if let Some((var, item)) = each {
                self.bind(var, item, &mut inside);
            }
            let back = self.block(body, Some(inside), false);
            let mut next = merged(Some(entry.clone()), back).expect("a loop's entry is reached");
            if passes >= PASSES_BEFORE_WIDENING {
                next = widened(&head, next);
                if let Some(c) = cond
                    && let Some(count) = self.passes(c, body, &entry, &next)
                {
                    next = self.carried(&entry, next, count, body);
                }
            }
            if next == head {
                break;
            }
            head = next;
            passes += 1;
        }
        match (cond, each) {
            (Some(c), _) => self.refined(head, c, false),
            (None, Some((var, _))) => {
                head.remove(&Slot::Name(var));
                head
            }
            (None, None) => head,
        }
    }

    fn quiet(&mut self, e: &'r Expr, env: &Env<'r>) -> Values {
        if self.calls_user(e) {
            return UNKNOWN;
        }
        let recording = std::mem::replace(&mut self.recording, false);
        let seen = self.expr(e, env).values;
        self.recording = recording;
        seen
    }

    fn calls_user(&self, e: &Expr) -> bool {
        match e {
            Expr::Call(name, args) => self.ranges.index.contains_key(name) || typed_higher(name, args).is_some() || args.iter().any(|a| self.calls_user(a)),
            Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => self.calls_user(a) || self.calls_user(b),
            Expr::UnaryOp(_, a) => self.calls_user(a),
            Expr::Array(items) => items.iter().any(|a| self.calls_user(a)),
            Expr::Num(_) | Expr::Bool(_) | Expr::Str(_) | Expr::Ident(_) => false,
            _ => true,
        }
    }

    fn halvings(&self, cond: &Expr, body: &[Stmt], entry: &Env<'r>) -> Option<i128> {
        let named = |e: &Expr| match e {
            Expr::Ident(v) => Some(v.clone()),
            _ => None,
        };
        let (v, nonzero) = match cond {
            Expr::BinOp(Op::Eq, a, zero) if literal(zero) == Some(0) => match &**a {
                Expr::BinOp(Op::Mod, x, two) if literal(two) == Some(2) => (named(x)?, true),
                _ => return None,
            },
            Expr::BinOp(Op::Gte, x, two) if literal(two) == Some(2) => (named(x)?, false),
            Expr::BinOp(Op::Gt, x, one) if literal(one) == Some(1) => (named(x)?, false),
            _ => return None,
        };
        let halves = body.iter().any(|s| matches!(s, Stmt::Assign(n, e) if *n == v && halved(e, &v)));
        if !halves || assignment_sites(body).get(v.as_str()) != Some(&1) {
            return None;
        }
        let k = known(entry, &v)?;
        let (least, most) = (k.least?, k.most?);
        if nonzero && least <= 0 && most >= 0 {
            return None;
        }
        let reach = least.unsigned_abs().max(most.unsigned_abs());
        Some(i128::from(reach.checked_ilog2().unwrap_or(0)))
    }

    fn passes(&mut self, cond: &'r Expr, body: &'r [Stmt], entry: &Env<'r>, head: &Env<'r>) -> Option<i128> {
        if let Some(halvings) = self.halvings(cond, body, entry) {
            return Some(halvings);
        }
        let counted = match cond {
            Expr::BinOp(Op::And, left, _) => &**left,
            _ => cond,
        };
        let (counter, bound, inclusive) = match counted {
            Expr::BinOp(Op::Lt, c, b) | Expr::BinOp(Op::Gt, b, c) => (c, b, 0),
            Expr::BinOp(Op::Lte, c, b) | Expr::BinOp(Op::Gte, b, c) => (c, b, 1),
            _ => return None,
        };
        let Expr::Ident(counter) = &**counter else { return None };
        let first = i128::from(known(entry, counter)?.least?);
        let last = i128::from(self.quiet(bound, head)?.most?) + inclusive;
        match growth(counter, body)? {
            Growth::Adds => Some((last - first).max(0)),
            Growth::Multiplies(by) if first >= 1 => {
                let (mut reached, mut passes) = (first, 0);
                while reached < last {
                    reached *= by;
                    passes += 1;
                }
                Some(passes)
            }
            Growth::Multiplies(_) => None,
        }
    }

    fn carried(&mut self, entry: &Env<'r>, mut next: Env<'r>, count: i128, body: &'r [Stmt]) -> Env<'r> {
        let mut names: Vec<&'r str> = assigned_names(body).into_iter().collect();
        names.sort_unstable();
        for name in names {
            let Some(start) = known(entry, name) else { continue };
            let held = known(&next, name);
            if held == Some(start) {
                continue;
            }
            let over = match self.drift(name, body, &mut next.clone()) {
                Some((least, most)) => moved(start, count, least.min(0), most.max(0)),
                None => match growth(name, body) {
                    Some(Growth::Multiplies(by)) => multiplied(start, count, by),
                    _ => None,
                },
            };
            if let Some(over) = over {
                next.insert(Slot::Name(name), Some(held.map_or(over, |held| held.tightened(over))));
            }
        }
        next
    }

    fn drift(&mut self, name: &str, body: &'r [Stmt], at: &mut Env<'r>) -> Option<(i128, i128)> {
        let mut total = (0i128, 0i128);
        for s in body {
            let (least, most) = match s {
                Stmt::Let(bound, _, e) | Stmt::Assign(bound, e) if bound == name => self.step(name, e, at)?,
                Stmt::Let(bound, _, e) | Stmt::Assign(bound, e) => {
                    without_elements(at, bound);
                    match self.quiet(e, at) {
                        UNKNOWN => at.remove(&Slot::Name(bound.as_str())),
                        v => at.insert(Slot::Name(bound.as_str()), v),
                    };
                    (0, 0)
                }
                Stmt::While(cond, inner) => {
                    let mut inside = forgetting(at, inner);
                    let changed = match assigned_names(inner).contains(name) {
                        true => {
                            let passes = self.passes(cond, inner, at, &inside)?;
                            let (least, most) = self.drift(name, inner, &mut inside)?;
                            (passes.checked_mul(least.min(0))?, passes.checked_mul(most.max(0))?)
                        }
                        false => (0, 0),
                    };
                    *at = forgetting(at, inner);
                    changed
                }
                Stmt::IfElse(_, then, other) => {
                    let one = self.drift(name, then, &mut at.clone())?;
                    let two = match other {
                        Some(other) => self.drift(name, other, &mut at.clone())?,
                        None => (0, 0),
                    };
                    *at = forgetting(at, then);
                    if let Some(other) = other {
                        *at = forgetting(at, other);
                    }
                    (one.0.min(two.0), one.1.max(two.1))
                }
                Stmt::PathAssign(..) | Stmt::ExprStmt(_) | Stmt::Return(_) => (0, 0),
                _ => return None,
            };
            total = (total.0.checked_add(least)?, total.1.checked_add(most)?);
        }
        Some(total)
    }

    fn step(&mut self, name: &str, e: &'r Expr, at: &Env<'r>) -> Option<(i128, i128)> {
        let (by, sign) = match e {
            Expr::BinOp(Op::Add, a, b) if matches!(&**a, Expr::Ident(n) if n == name) => (&**b, 1),
            Expr::BinOp(Op::Add, a, b) if matches!(&**b, Expr::Ident(n) if n == name) => (&**a, 1),
            Expr::BinOp(Op::Sub, a, b) if matches!(&**a, Expr::Ident(n) if n == name) => (&**b, -1),
            _ => return None,
        };
        if reads(by, name) {
            return None;
        }
        let k = self.quiet(by, at)?;
        let (least, most) = (i128::from(k.least?), i128::from(k.most?));
        Some(match sign {
            1 => (least, most),
            _ => (-most, -least),
        })
    }

    fn item_of(&mut self, iter: &'r Expr, env: &Env<'r>) -> Seen {
        match range_ends(iter) {
            Some((from, to)) => {
                let (from, to) = (self.expr(from, env).values, self.expr(to, env).values);
                Seen::number(spanned(from, to))
            }
            None => {
                let source = self.expr(iter, env);
                self.element_of(source)
            }
        }
    }

    fn element_of(&mut self, source: Seen) -> Seen {
        match source.node {
            Some(array) => {
                let mut classes = self.classes();
                let values = classes.values(array);
                let elements = classes.elements(array);
                Seen { values, node: Some(elements) }
            }
            None => Seen::number(UNKNOWN),
        }
    }

    fn expr(&mut self, e: &'r Expr, env: &Env<'r>) -> Seen {
        match e {
            Expr::Num(n) => Seen::number(number(*n)),
            Expr::Bool(_) => Seen::number(Some(Interval::between(0, 1))),
            Expr::Ident(name) => Seen { values: known(env, name), node: Some(self.named(name)) },
            Expr::UnaryOp(Op::Neg, a) => Seen::number(self.expr(a, env).values.map(negative)),
            Expr::UnaryOp(Op::Not, a) => Seen::number(self.expr(a, env).values.map(|_| Interval::between(0, 1))),
            Expr::BinOp(op @ (Op::Add | Op::Sub), a, b) => {
                let summed = self.chained(a, env).zip(self.chained(b, env)).map(|(x, y)| combined(*op, x, y));
                match blended(e, &mut |term| self.expr(term, env).values.unwrap_or_default()) {
                    Some(blend) => Seen::number(summed.map(|v| v.tightened(blend))),
                    None => Seen::number(summed),
                }
            }
            Expr::BinOp(op, a, b) => self.binary(*op, a, b, env),
            Expr::Index(base, at) => {
                let array = self.expr(base, env);
                let place = self.expr(at, env).values;
                let read = self.element_of(array);
                let tracked = match (&**base, singleton(place)) {
                    (Expr::Ident(name), Some(k)) => env.get(&Slot::Element(name, k)).copied(),
                    _ => None,
                };
                match tracked.or_else(|| self.forwarded(base, at)) {
                    Some(values) => Seen { values, node: read.node },
                    None => read,
                }
            }
            Expr::Array(items) => {
                let made = self.made(e);
                let seen: Vec<Seen> = items.iter().map(|item| self.expr(item, env)).collect();
                let values = seen.iter().fold(None, |all, s| joined(all, s.values));
                self.store(made, Seen { values, node: None });
                self.classes().measure(made, Some(Interval::exactly(items.len() as i64)));
                for node in seen.into_iter().filter_map(|s| s.node) {
                    self.store(made, Seen { values: None, node: Some(node) });
                }
                Seen::array(made)
            }
            Expr::Range(from, to) => self.range(e, from, to, env),
            Expr::Call(name, args) => self.call(e, name, args, env),
            other => {
                self.within(other, env);
                Seen { values: UNKNOWN, node: Some(self.outside(e)) }
            }
        }
    }

    fn within(&mut self, e: &'r Expr, env: &Env<'r>) {
        match e {
            Expr::ComplexPair(a, b) => {
                self.expr(a, env);
                self.expr(b, env);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => {
                self.expr(a, env);
            }
            Expr::Struct(fields) => fields.iter().for_each(|(_, v)| {
                self.expr(v, env);
            }),
            Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| {
                self.expr(a, env);
            }),
            _ => {}
        }
    }

    fn chained(&mut self, e: &'r Expr, env: &Env<'r>) -> Option<Interval> {
        match e {
            Expr::BinOp(op @ (Op::Add | Op::Sub), a, b) => self.chained(a, env).zip(self.chained(b, env)).map(|(x, y)| combined(*op, x, y)),
            other => self.expr(other, env).values,
        }
    }

    fn binary(&mut self, op: Op, a: &'r Expr, b: &'r Expr, env: &Env<'r>) -> Seen {
        let (x, y) = (self.expr(a, env).values, self.expr(b, env).values);
        let pair = x.zip(y);
        Seen::number(match op {
            Op::Add | Op::Sub | Op::Mul => pair.map(|(x, y)| combined(op, x, y)),
            Op::Mod => pair.map(|(x, y)| match literal(b).and_then(i64::checked_abs).filter(|&by| by > 0) {
                Some(by) if self.whole(a) => remainder(if x.is_unknown() { Interval::WHOLE } else { x }, by),
                Some(by) => match x.least.is_some_and(|k| k >= 0) {
                    true => Interval::between(0, by),
                    false => Interval::between(-by, by),
                },
                None => remainder_by_any(x, y, self.whole(a) && self.whole(b)),
            }),
            Op::Div => pair.map(|(x, y)| match literal(b).filter(|&by| by > 0) {
                Some(by) => Interval { least: quotient(x, by).least, most: ceiling(x, by).most },
                None => divided(x, y),
            }),
            Op::Pow => pair.map(|(x, y)| match exponent_literal(b).filter(|&times| times <= POWERS) {
                Some(times) => power(x, times),
                None if literal(a) == Some(2) => two_to(y),
                None => Interval::default(),
            }),
            Op::Eq | Op::Neq | Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::And | Op::Or => pair.map(|_| Interval::between(0, 1)),
            Op::Not | Op::Neg | Op::Strip => UNKNOWN,
        })
    }

    fn range(&mut self, e: &'r Expr, from: &'r Expr, to: &'r Expr, env: &Env<'r>) -> Seen {
        let whole = self.whole(from) && self.whole(to);
        let (from, to) = (self.expr(from, env).values, self.expr(to, env).values);
        let made = self.made(e);
        self.store(made, Seen::number(spanned(from, to)));
        self.classes().measure(made, if whole { counted(from, to) } else { UNKNOWN });
        Seen::array(made)
    }

    fn call(&mut self, e: &'r Expr, name: &'r str, args: &'r [Expr], env: &Env<'r>) -> Seen {
        if let Some((higher, def)) = typed_higher(name, args) {
            return self.higher(e, higher, def, args, env);
        }
        if let Some(&callee) = self.ranges.index.get(name) {
            return self.user(callee, args, env);
        }
        if let ("floor" | "ceil", [Expr::BinOp(Op::Div, a, b)]) = (name, args)
            && let Some(by) = literal(b).filter(|&by| by > 0)
        {
            let x = self.expr(a, env).values;
            return Seen::number(x.map(|x| match name {
                "floor" => quotient(x, by),
                _ => ceiling(x, by),
            }));
        }
        if let ("range", [from, to]) = (name, args) {
            return self.range(e, from, to, env);
        }
        let seen: Vec<Seen> = args.iter().map(|a| self.expr(a, env)).collect();
        match (name, seen.as_slice()) {
            ("push", [items, value]) => {
                let target = items.node.unwrap_or_else(|| self.made(e));
                self.store(target, *value);
                self.classes().measure(target, UNKNOWN);
                Seen::array(target)
            }
            ("floor" | "ceil" | "round", [x]) => Seen::number(x.values),
            ("abs", [x]) => Seen::number(x.values.map(magnitude)),
            ("min", [x, y]) => Seen::number(x.values.zip(y.values).map(|(x, y)| least_of(x, y))),
            ("max", [x, y]) => Seen::number(x.values.zip(y.values).map(|(x, y)| most_of(x, y))),
            ("min" | "max", [items]) => Seen::number(self.element_of(*items).values),
            ("len" | "count", [_]) => Seen::number(Some(Interval::between(0, i64::MAX))),
            _ => Seen { values: UNKNOWN, node: Some(self.outside(e)) },
        }
    }

    fn user(&mut self, callee: usize, args: &'r [Expr], env: &Env<'r>) -> Seen {
        let seen: Vec<Seen> = args.iter().map(|a| self.expr(a, env)).collect();
        let ranges = self.ranges;
        if self.recording {
            ranges.record_arguments(callee, &seen);
        }
        for (param, given) in ranges.fns[callee].params.iter().zip(&seen) {
            if let Some(from) = given.node {
                let param = self.classes().named(callee, param);
                self.classes().join(param, from);
            }
        }
        let values = ranges.returned_by(self.integral, callee, seen.iter().map(|s| s.values).collect());
        let result = self.classes().result(callee);
        Seen { values, node: Some(result) }
    }

    fn higher(&mut self, e: &'r Expr, higher: TypedHigher, def: &'r LambdaDef, args: &'r [Expr], env: &Env<'r>) -> Seen {
        let (item, whole, length) = match range_ends(&args[0]) {
            Some((from, to)) => {
                let (lo, hi) = (self.expr(from, env).values, self.expr(to, env).values);
                let whole = self.whole(from) && self.whole(to);
                (Seen::number(spanned(lo, hi)), whole, if whole { counted(lo, hi) } else { UNKNOWN })
            }
            None => {
                let source = self.expr(&args[0], env);
                let length = source.node.map_or(UNKNOWN, |node| {
                    let mut classes = self.classes();
                    let root = classes.root(node);
                    classes.lengths[root]
                });
                (self.element_of(source), self.whole(&args[0]), length)
            }
        };
        let bindings: Vec<(&'r str, Seen, bool)> = match higher {
            TypedHigher::Fold | TypedHigher::Reduce => {
                if higher == TypedHigher::Fold {
                    self.expr(&args[1], env);
                }
                vec![(&def.params[0], Seen::number(UNKNOWN), false), (&def.params[1], item, whole)]
            }
            _ => vec![(&def.params[0], item, whole)],
        };
        let result = self.closure(def, bindings, env);
        match higher {
            TypedHigher::Map => {
                let made = self.made(e);
                self.store(made, Seen::number(result));
                self.classes().measure(made, length);
                self.mapped = result;
                Seen::array(made)
            }
            TypedHigher::Filter => {
                let made = self.made(e);
                self.store(made, item);
                self.classes().measure(made, UNKNOWN);
                Seen::array(made)
            }
            TypedHigher::All | TypedHigher::Any => Seen::number(Some(Interval::between(0, 1))),
            TypedHigher::Fold | TypedHigher::Reduce => Seen::number(UNKNOWN),
        }
    }

    fn closure(&mut self, def: &'r LambdaDef, bindings: Vec<(&'r str, Seen, bool)>, env: &Env<'r>) -> Values {
        let mut inner = env.clone();
        let depth = self.bound.len();
        for (param, seen, whole) in bindings {
            self.bind(param, seen, &mut inner);
            self.bound.push((param, whole));
        }
        let outer = self.returned.take();
        self.closures += 1;
        self.block(&def.body, Some(inner), true);
        self.closures -= 1;
        self.bound.truncate(depth);
        std::mem::replace(&mut self.returned, outer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::parse_program;

    fn width(src: &str, of: &str, name: &str) -> Stored {
        analyzed(src).stored(of, name)
    }

    fn analyzed(src: &str) -> Ranges {
        let stmts = parse_program(src).expect("the source parses");
        let defs: Vec<(String, Vec<String>, Rc<Vec<Stmt>>)> = stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::FnDef { name, params, body, .. } => {
                    Some((name.clone(), params.iter().map(|(p, _)| p.clone()).collect(), Rc::new(body.clone())))
                }
                _ => None,
            })
            .collect();
        let whole: Vec<(&str, &[String], &[Stmt])> = defs.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b.as_slice())).collect();
        let integral = Integrality::analyze(&whole);
        let view: Vec<FnBody> = defs.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b)).collect();
        Ranges::analyze(&view, &integral, &escaping(&stmts))
    }

    const HANDED: &str = "fn fill(a) {\n    a[0] = 1\n    return a\n}\nfn f(n) {\n    let kept = map(range(0, n), |k| k)\n    let other = map(range(0, n), |k| k)\n    kept = fill(kept)\n    return len(kept) + len(other)\n}";

    #[test]
    fn an_array_learned_to_need_two_slots_takes_them_wherever_it_flows_and_no_other_array_does() {
        let ranges = analyzed(HANDED);
        assert_eq!((ranges.stored("fill", "a"), ranges.stored("f", "other")), (Stored::I64, Stored::I64));
        let class = ranges.class("f", "kept").expect("a named array has a class");
        assert_eq!((ranges.learn_two_slots(class), ranges.learn_two_slots(class)), (true, false));
        let learned = (ranges.stored("fill", "a"), ranges.returned("fill"), ranges.stored("f", "other"));
        assert_eq!(learned, (Stored::I128, Stored::I128, Stored::I64));
    }

    const CLAMPED: &str = "fn f(n) {\n    let a = map(range(0, n), |k| 0)\n    let i = 0\n    while (i < n) {\n        let v = i * 3 - SHIFT\n        if (v > TOP) { v = TOP }\n        if (v < 0 - SHIFT) { v = 0 - SHIFT }\n        a[i] = v\n        i = i + 1\n    }\n    return a\n}";

    fn clamped(shift: &str, top: &str) -> String {
        CLAMPED.replace("SHIFT", shift).replace("TOP", top)
    }

    #[test]
    fn a_value_clamped_into_a_byte_is_stored_in_one_and_a_wider_clamp_takes_a_wider_width() {
        assert_eq!(width(&clamped("0", "255"), "f", "a"), Stored::U8);
        assert_eq!(width(&clamped("0", "256"), "f", "a"), Stored::U16);
        assert_eq!(width(&clamped("100", "127"), "f", "a"), Stored::I8);
        assert_eq!(width(&clamped("129", "27"), "f", "a"), Stored::I16);
    }

    const CLIPPED: &str = "fn iclip(v, lo, hi) {\n    if (v < lo) { return lo }\n    if (v > hi) { return hi }\n    return v\n}\nfn f(n) {\n    let a = map(range(0, n), |k| 0)\n    let i = 0\n    while (i < n) {\n        a[i] = iclip(i * 7, 0, TOP)\n        i = i + 1\n    }\n    return a\n}";

    #[test]
    fn a_call_gives_what_the_callee_returns_for_that_calls_arguments() {
        assert_eq!(width(&CLIPPED.replace("TOP", "255"), "f", "a"), Stored::U8);
        assert_eq!(width(&CLIPPED.replace("TOP", "300"), "f", "a"), Stored::U16);
    }

    const FILLED: &str = "fn fill(a, v) {\n    a[0] = v\n    return a\n}\nfn f(n) {\n    let a = [1, 2, 3]\n    a = fill(a, STORED)\n    return a\n}";

    #[test]
    fn a_parameter_stored_as_given_takes_the_width_its_callers_pass_unless_the_function_escapes() {
        let passed = ["200", "0 - 200", "100000"].map(|v| width(&FILLED.replace("STORED", v), "f", "a"));
        assert_eq!(passed, [Stored::U8, Stored::I16, Stored::U32]);
        let named = FILLED.replace("STORED", "200") + "\nfn g(n) {\n    let h = fill\n    return n\n}";
        assert_eq!(width(&named, "f", "a"), Stored::I64);
        let closed = FILLED.replace("STORED", "200") + "\nfn g(xs) {\n    return map(xs, |x| fill([x], x))\n}";
        assert_eq!(width(&closed, "f", "a"), Stored::I64);
        let inside = FILLED.replace("    a[0] = v\n", "    a[0] = iclip(v, 0, 255)\n").replace("STORED", "200")
            + "\nfn iclip(v, lo, hi) {\n    if (v < lo) { return lo }\n    if (v > hi) { return hi }\n    return v\n}";
        assert_eq!(width(&inside, "f", "a"), Stored::U8);
        assert_eq!(width(&inside, "fill", "a"), Stored::U8);
    }

    const SMOOTHED: &str = "fn f(n) {\n    let a = map(range(0, n), |k| k % 256)\n    let i = 1\n    while (i < n - 1) {\n        a[i] = NEXT\n        i = i + 1\n    }\n    return a\n}";

    #[test]
    fn an_array_read_into_its_own_elements_keeps_its_width_until_a_store_can_leave_it() {
        assert_eq!(width(&SMOOTHED.replace("NEXT", "floor((a[i - 1] + a[i + 1]) / 2)"), "f", "a"), Stored::U8);
        assert_eq!(width(&SMOOTHED.replace("NEXT", "a[i - 1] + 1"), "f", "a"), Stored::I64);
    }

    const ACCUMULATED: &str = "fn f(e, m) {\n    let a = map(range(0, 4), |k| 0)\n    let dc = 0\n    let i = 0\n    while (i < m) {\n        dc = dc + e[i]\n        i = i + 1\n    }\n    a[0] = dc\n    return a\n}\nfn g(n) {\n    return f(map(range(0, 8), |k| k % 256), PASSES)\n}";

    #[test]
    fn a_sum_over_a_loop_of_counted_passes_is_bounded_by_them_and_one_over_uncounted_passes_is_not() {
        let widths = ["8", "n"].map(|passes| width(&ACCUMULATED.replace("PASSES", passes), "f", "a"));
        assert_eq!(widths, [Stored::U16, Stored::I64]);
    }

    const PLACED: &str = "fn f(n, m) {\n    let a = map(range(0, 16), |k| 0)\n    let b = map(range(0, 2), |k| 0)\n    BETWEEN\n    let y = 0\n    while (y < BOUND) {\n        let x = 0\n        while (x < 4) {\n            a[y + x] = a[y + x] + 1\n            x = x + 1\n        }\n        y = y + 1\n    }\n    AFTER\n    b[0] = a[0] * 1000000\n    return a\n}";

    #[test]
    fn an_element_at_a_known_place_keeps_its_own_range_through_passes_walked_one_by_one_until_a_store_may_land_on_it() {
        let cases = [
            ("let k = 0", "4", "let k = 0"),
            ("let k = 0", "n", "let k = 0"),
            ("let d = map(range(0, 30), |k| k)", "4", "let k = 0"),
            ("let k = 0", "4", "a[m % 4] = 1000000"),
            ("let k = 0", "4", "let c = map(range(0, 2), |k| {\n        a[k] = 1000000\n        return k\n    })"),
        ];
        let widths = cases.map(|(between, bound, after)| {
            let ranges = analyzed(&PLACED.replace("BETWEEN", between).replace("BOUND", bound).replace("AFTER", after));
            (ranges.stored("f", "a"), ranges.stored("f", "b"))
        });
        assert_eq!(
            widths,
            [(Stored::U8, Stored::U32), (Stored::I64, Stored::I64), (Stored::U8, Stored::U32), (Stored::U32, Stored::I64), (Stored::U32, Stored::I64)]
        );
    }

    const STORED_THEN_READ: &str = "fn f(n, m) {\n    let a = map(range(0, 8), |k| 0)\n    let b = map(range(0, 2), |k| 0)\n    BODY\n    return a\n}";

    #[test]
    fn an_element_read_where_it_was_just_stored_has_the_stored_range_and_one_that_may_have_changed_does_not() {
        let bodies = [
            "a[2] = n % 16\n    a[3] = 0 - a[2] * 2",
            "a[2] = n % 16\n    a[3] = 0 - a[m] * 2",
            "a[2] = n % 16\n    a[m] = 1000\n    a[3] = 0 - a[2] * 1000",
            "let i = m % 4\n    a[i] = n % 16\n    i = (m + 1) % 4\n    a[7] = 0 - a[i] * 1000",
            "a[0] = n % 16\n    let s = 0\n    let i = 0\n    while (i < 4) {\n        s = s + a[0]\n        a[0] = a[0] * 1000\n        i = i + 1\n    }\n    b[0] = s",
        ];
        let widths = bodies.map(|body| {
            let ranges = analyzed(&STORED_THEN_READ.replace("BODY", body));
            (ranges.stored("f", "a"), ranges.stored("f", "b"))
        });
        let open = (Stored::I64, Stored::U8);
        assert_eq!(widths, [(Stored::I8, Stored::U8), open, open, open, (Stored::I64, Stored::I64)]);
    }

    const COUNTED_ON: &str = "fn f(at) {\n    return at % 300\n}\nfn g(n) {\n    let t = 0\n    let c = START\n    while (c < n) {\n        t = t + f(c)\n        c = c + 1\n    }\n    return t\n}";

    #[test]
    fn a_counter_that_only_rises_from_zero_is_passed_on_as_never_negative_and_one_from_below_zero_is_not() {
        let given = ["0", "0 - 1"].map(|start| analyzed(&COUNTED_ON.replace("START", start)).parameters("f")[0]);
        assert_eq!(given, [Interval { least: Some(0), most: None }, Interval::default()]);
    }

    const RELAYED: &str = "fn level(m) {\n    let v = 0\n    let i = 0\n    while (i < m) {\n        v = v + 1\n        i = i + 1\n    }\n    return v\n}\nfn fill(d, v) {\n    d[0] = v\n    return d\n}\nfn paint(d, m) {\n    return fill(d, level(m))\n}\nfn f(n) {\n    return paint(map(range(0, 4), |k| 0), PASSES)\n}";

    #[test]
    fn a_callee_is_walked_after_its_callers_with_the_values_they_pass_it() {
        let widths = ["4", "n"].map(|passes| width(&RELAYED.replace("PASSES", passes), "fill", "d"));
        assert_eq!(widths, [Stored::U8, Stored::I64]);
    }

    const HALVED: &str = "fn ctz(v) {\n    let n = 0\n    while (v % 2 == 0) {\n        v = v / 2\n        n = n + 1\n    }\n    return n\n}\nfn log(v) {\n    let n = 0\n    while (v > 1) {\n        v = floor(v / 2)\n        n = n + 1\n    }\n    return n\n}\nfn f(n) {\n    let a = map(range(0, 2), |k| 0)\n    a[0] = COUNTED\n    return a\n}";

    #[test]
    fn a_loop_that_halves_a_nonzero_value_counts_at_most_its_bits_and_one_that_may_halve_zero_is_open() {
        let widths = ["ctz(16)", "ctz(0)", "log(1000)", "log(n)"].map(|counted| width(&HALVED.replace("COUNTED", counted), "f", "a"));
        assert_eq!(widths, [Stored::U8, Stored::I64, Stored::U8, Stored::I64]);
    }

    const DIVIDED: &str = "fn f(n) {\n    let a = map(range(0, 2), |k| 0)\n    let d = LEAST\n    if (n > 0) { d = 4 }\n    a[0] = floor(1000 / d)\n    return a\n}";

    #[test]
    fn a_quotient_by_a_divisor_of_at_least_one_is_bounded_by_its_corners_and_one_by_a_divisor_reaching_below_is_open() {
        let widths = ["1", "-1"].map(|least| width(&DIVIDED.replace("LEAST", least), "f", "a"));
        assert_eq!(widths, [Stored::U16, Stored::I64]);
    }

    const PASSED_ON: &str = "fn g(c, lo) {\n    c[0] = lo\n    return c\n}\nfn f(c, lo) {\n    return g(c, lo)\n}\nfn h(n) {\n    return f([1, 2], ALSO)\n}";

    #[test]
    fn a_parameter_passed_on_is_proved_for_the_callee_from_what_reaches_the_caller() {
        let known = analyzed(&PASSED_ON.replace("ALSO", "5"));
        assert_eq!((known.parameters("g")[1], known.stored("g", "c")), (Interval::exactly(5), Stored::U8));
        let open = analyzed(&PASSED_ON.replace("ALSO", "5) + f([3], n"));
        assert_eq!((open.parameters("g")[1], open.stored("g", "c")), (Interval::default(), Stored::I64));
        let circle = "fn a(n) {\n    let c = [1, 2]\n    if (n > 0) { return b(n - 1) }\n    c[0] = STORED\n    return c[0]\n}\nfn b(n) {\n    return a(n)\n}";
        let widths = ["7", "n * 100000"].map(|stored| analyzed(&circle.replace("STORED", stored)).stored("a", "c"));
        assert_eq!(widths, [Stored::U8, Stored::I64]);
    }

    const TOTAL: &str = "fn total(a) {\n    return sum(a)\n}";

    #[test]
    fn a_parameter_only_an_eval_line_fills_is_i64_and_one_a_caller_fills_takes_the_callers_width() {
        assert_eq!(width(TOTAL, "total", "a"), Stored::I64);
        let called = format!("{TOTAL}\nfn f(n) {{\n    return total([1, 2, 3])\n}}");
        assert_eq!(width(&called, "total", "a"), Stored::U8);
    }

    const LEFTOVER: &str = "fn f(n) {\n    let x = N\n    let a = map(range(0, 4), |k| x % 256)\n    return a\n}";

    #[test]
    fn a_remainder_of_a_whole_value_is_below_its_divisor_and_of_a_fraction_reaches_it() {
        assert_eq!(width(&LEFTOVER.replace("N", "abs(n) * 2"), "f", "a"), Stored::U8);
        assert_eq!(width(&LEFTOVER.replace("N", "abs(n) / 2"), "f", "a"), Stored::U16);
    }

    const BLENDED: &str = "fn f(n) {\n    let masks = MASKS\n    let dst = map(range(0, 4), |k| k * 70)\n    let tmp = map(range(0, 4), |k| k * 80)\n    let i = 0\n    while (i < n) {\n        let m = masks[i % 4]\n        let a = dst[i % 4]\n        dst[i % 4] = floor((a * (64 - m) + tmp[i % 4] * m + 32) / 64)\n        i = i + 1\n    }\n    return dst\n}";

    #[test]
    fn a_blend_by_a_weight_within_its_whole_stays_between_what_it_blends_and_one_whose_weight_may_pass_it_widens() {
        let within = ["map(range(0, 4), |k| k * 21)", "[0, 19, 25, 64]"].map(|masks| width(&BLENDED.replace("MASKS", masks), "f", "dst"));
        let past = ["map(range(0, 4), |k| k * 22)", "[0, 19, 25, 65]"].map(|masks| width(&BLENDED.replace("MASKS", masks), "f", "dst"));
        assert_eq!([within, past], [[Stored::U8, Stored::U8], [Stored::I64, Stored::I64]]);
    }
}
