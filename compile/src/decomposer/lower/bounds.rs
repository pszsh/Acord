use std::collections::{HashMap, HashSet};

use acord_core::interp::{Expr, Op, Stmt};

use super::{Kind, Lower, Width, EXACT_DIV};
use crate::decomposer::integral::whole_literal;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Interval {
    pub least: Option<i64>,
    pub most: Option<i64>,
}

pub(super) type Bounds = HashMap<String, Interval>;

impl Interval {
    fn exactly(k: i64) -> Interval {
        Interval { least: Some(k), most: Some(k) }
    }

    fn is_unknown(self) -> bool {
        self.least.is_none() && self.most.is_none()
    }

    fn fits(self) -> bool {
        self.least.is_some() && self.most.is_some()
    }

    fn tightened(self, fact: Interval) -> Interval {
        Interval {
            least: self.least.max(fact.least),
            most: match (self.most, fact.most) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        }
    }

    pub(super) fn widened(self, other: Interval) -> Interval {
        Interval {
            least: self.least.zip(other.least).map(|(a, b)| a.min(b)),
            most: self.most.zip(other.most).map(|(a, b)| a.max(b)),
        }
    }
}

fn literal(e: &Expr) -> Option<i64> {
    match e {
        Expr::Num(n) if whole_literal(*n) => Some(*n as i64),
        Expr::UnaryOp(Op::Neg, a) => literal(a).and_then(i64::checked_neg),
        _ => None,
    }
}

fn both(a: Option<i64>, b: Option<i64>, f: impl Fn(i64, i64) -> Option<i64>) -> Option<i64> {
    a.zip(b).and_then(|(a, b)| f(a, b))
}

fn combined(op: Op, a: Interval, b: Interval) -> Interval {
    match op {
        Op::Add => Interval { least: both(a.least, b.least, i64::checked_add), most: both(a.most, b.most, i64::checked_add) },
        Op::Sub => Interval { least: both(a.least, b.most, i64::checked_sub), most: both(a.most, b.least, i64::checked_sub) },
        Op::Mul => product(a, b),
        _ => Interval::default(),
    }
}

fn product(a: Interval, b: Interval) -> Interval {
    let corners: Option<Vec<i64>> = [(a.least, b.least), (a.least, b.most), (a.most, b.least), (a.most, b.most)]
        .into_iter()
        .map(|(x, y)| both(x, y, i64::checked_mul))
        .collect();
    match corners {
        Some(corners) => Interval { least: corners.iter().min().copied(), most: corners.iter().max().copied() },
        None => Interval {
            least: both(a.least, b.least, |x, y| if x >= 0 && y >= 0 { x.checked_mul(y) } else { None }),
            most: None,
        },
    }
}

fn quotient(a: Interval, by: i64) -> Interval {
    match by > 0 {
        true => Interval { least: a.least.map(|k| k.div_euclid(by)), most: a.most.map(|k| k.div_euclid(by)) },
        false => Interval::default(),
    }
}

fn remainder(a: Interval, by: i64) -> Interval {
    if by <= 0 || a.is_unknown() {
        return Interval::default();
    }
    let least = match a.least.is_some_and(|k| k >= 0) {
        true => 0,
        false => 1 - by,
    };
    Interval { least: Some(least), most: Some(by - 1) }
}

fn remainder_by_any(a: Interval) -> Interval {
    match a.least.is_some_and(|k| k >= 0) {
        true => Interval { least: Some(0), most: a.most },
        false => Interval::default(),
    }
}

fn flipped(op: Op) -> Op {
    match op {
        Op::Lt => Op::Gt,
        Op::Gt => Op::Lt,
        Op::Lte => Op::Gte,
        Op::Gte => Op::Lte,
        other => other,
    }
}

fn negated(op: Op) -> Option<Op> {
    Some(match op {
        Op::Lt => Op::Gte,
        Op::Lte => Op::Gt,
        Op::Gt => Op::Lte,
        Op::Gte => Op::Lt,
        Op::Eq => Op::Neq,
        Op::Neq => Op::Eq,
        _ => return None,
    })
}

pub(super) fn meet(a: &Bounds, b: &Bounds) -> Bounds {
    a.iter()
        .filter_map(|(name, &x)| b.get(name).map(|&y| (name.clone(), x.widened(y))))
        .filter(|(_, range)| !range.is_unknown())
        .collect()
}

pub(super) fn range_ends(iter: &Expr) -> Option<(&Expr, &Expr)> {
    match iter {
        Expr::Range(a, b) => Some((&**a, &**b)),
        Expr::Call(name, args) if name == "range" && args.len() == 2 => Some((&args[0], &args[1])),
        _ => None,
    }
}

enum Assigned<'e> {
    To(&'e Expr),
    Over(&'e Expr, &'e Expr),
    Unknown,
}

fn assignments<'e>(body: &'e [Stmt], out: &mut Vec<(&'e str, Assigned<'e>)>) {
    for s in body {
        match s {
            Stmt::Let(name, _, e) | Stmt::Assign(name, e) => out.push((name, Assigned::To(e))),
            Stmt::While(_, inner) => assignments(inner, out),
            Stmt::IfElse(_, then, els) => {
                assignments(then, out);
                if let Some(els) = els {
                    assignments(els, out);
                }
            }
            Stmt::ForLoop(var, iter, inner) => {
                let over = match range_ends(iter) {
                    Some((from, to)) => Assigned::Over(from, to),
                    None => Assigned::Unknown,
                };
                out.push((var, over));
                assignments(inner, out);
            }
            _ => {}
        }
    }
}

pub(super) fn assigned_names(body: &[Stmt]) -> HashSet<&str> {
    let mut found = Vec::new();
    assignments(body, &mut found);
    found.into_iter().map(|(name, _)| name).collect()
}

pub(super) fn assigned_once(body: &[Stmt]) -> HashSet<&str> {
    let mut found = Vec::new();
    assignments(body, &mut found);
    let names: Vec<&str> = found.iter().map(|(name, _)| *name).collect();
    names.iter().filter(|name| names.iter().filter(|other| other == name).count() == 1).copied().collect()
}

fn rises(name: &str, e: &Expr) -> bool {
    let Expr::BinOp(Op::Add, a, b) = e else { return false };
    match (&**a, &**b) {
        (Expr::Ident(n), step) | (step, Expr::Ident(n)) if n == name => literal(step).is_some_and(|k| k >= 1),
        _ => false,
    }
}

pub(super) fn steps_every_pass(name: &str, body: &[Stmt]) -> bool {
    let mut found = Vec::new();
    assignments(body, &mut found);
    let once = found.iter().filter(|(n, _)| *n == name).count() == 1;
    once && body.iter().any(|s| matches!(s, Stmt::Assign(n, step) if n == name && rises(name, step)))
}

impl Lower<'_, '_> {
    pub(super) fn interval_of(&self, e: &Expr) -> Interval {
        self.interval_in(e, &self.bounds)
    }

    fn interval_in(&self, e: &Expr, bounds: &Bounds) -> Interval {
        if let Some(k) = literal(e) {
            return Interval::exactly(k);
        }
        let of = |e: &Expr| self.interval_in(e, bounds);
        match e {
            Expr::Ident(name) => {
                let known = bounds.get(name).copied().unwrap_or_default();
                match self.width != Width::Wide && self.kind_of(name) == Kind::Int {
                    true => Interval { least: known.least.or(Some(i64::MIN)), most: known.most.or(Some(i64::MAX)) },
                    false => known,
                }
            }
            Expr::UnaryOp(Op::Neg, a) => {
                let a = of(a);
                Interval { least: a.most.and_then(i64::checked_neg), most: a.least.and_then(i64::checked_neg) }
            }
            Expr::BinOp(op @ (Op::Add | Op::Sub | Op::Mul), a, b) => combined(*op, of(a), of(b)),
            Expr::BinOp(Op::Mod, a, b) => match literal(b) {
                Some(by) => remainder(of(a), by),
                None => remainder_by_any(of(a)),
            },
            Expr::Call(name, args) => match (name.as_str(), args.as_slice()) {
                ("floor", [Expr::BinOp(Op::Div, a, b)]) => {
                    literal(b).map_or_else(Interval::default, |by| quotient(of(a), by))
                }
                (EXACT_DIV, [a, b]) => literal(b).map_or_else(Interval::default, |by| quotient(of(a), by)),
                ("len", [_]) => Interval { least: Some(0), most: Some(i64::MAX) },
                _ => Interval::default(),
            },
            _ => Interval::default(),
        }
    }

    pub(super) fn range_interval(&self, from: &Expr, to: &Expr) -> Interval {
        self.over(from, to, &self.bounds)
    }

    fn over(&self, from: &Expr, to: &Expr, bounds: &Bounds) -> Interval {
        Interval {
            least: self.interval_in(from, bounds).least,
            most: self.interval_in(to, bounds).most.and_then(|k| k.checked_sub(1)),
        }
    }

    pub(super) fn facts_when(&self, cond: &Expr, holds: bool) -> Vec<(String, Interval)> {
        match cond {
            Expr::BinOp(Op::And, a, b) if holds => [self.facts_when(a, true), self.facts_when(b, true)].concat(),
            Expr::BinOp(Op::Or, a, b) if !holds => [self.facts_when(a, false), self.facts_when(b, false)].concat(),
            Expr::UnaryOp(Op::Not, a) => self.facts_when(a, !holds),
            Expr::BinOp(op, a, b) => {
                let Some(op) = (if holds { Some(*op) } else { negated(*op) }) else { return Vec::new() };
                let mut facts = Vec::new();
                if let Expr::Ident(name) = &**a {
                    facts.extend(self.bound_by(name, op, b));
                }
                if let Expr::Ident(name) = &**b {
                    facts.extend(self.bound_by(name, flipped(op), a));
                }
                facts
            }
            _ => Vec::new(),
        }
    }

    fn bound_by(&self, name: &str, op: Op, other: &Expr) -> Option<(String, Interval)> {
        let o = self.interval_of(other);
        let fact = match op {
            Op::Lt => Interval { least: None, most: o.most.and_then(|k| k.checked_sub(1)) },
            Op::Lte => Interval { least: None, most: o.most },
            Op::Gt => Interval { least: o.least.and_then(|k| k.checked_add(1)), most: None },
            Op::Gte => Interval { least: o.least, most: None },
            Op::Eq => o,
            _ => return None,
        };
        (!fact.is_unknown()).then(|| (name.to_string(), fact))
    }

    pub(super) fn assume(&mut self, facts: Vec<(String, Interval)>) {
        for (name, fact) in facts {
            if self.kind_of(&name) != Kind::Int {
                continue;
            }
            let held = self.bounds.entry(name).or_default();
            *held = held.tightened(fact);
        }
    }

    pub(super) fn learn(&mut self, name: &str, value: &Expr) {
        let found = self.interval_of(value);
        self.learn_interval(name, found);
    }

    pub(super) fn learn_interval(&mut self, name: &str, found: Interval) {
        match self.kind_of(name) == Kind::Int && !found.is_unknown() {
            true => self.bounds.insert(name.to_string(), found),
            false => self.bounds.remove(name),
        };
    }

    pub(super) fn kept_through(&self, body: &[Stmt]) -> Bounds {
        let mut found = Vec::new();
        assignments(body, &mut found);
        let mut kept = self.bounds.clone();
        loop {
            let mut changed = false;
            for (name, assigned) in &found {
                let Some(&held) = kept.get(*name) else { continue };
                let got = match assigned {
                    Assigned::To(e) => self.interval_in(e, &kept),
                    Assigned::Over(from, to) => self.over(from, to, &kept),
                    Assigned::Unknown => Interval::default(),
                };
                let still = Interval {
                    least: held.least.filter(|&k| got.least.is_some_and(|g| g >= k)),
                    most: held.most.filter(|&k| got.most.is_some_and(|g| g <= k)),
                };
                if still != held {
                    changed = true;
                    match still.is_unknown() {
                        true => kept.remove(*name),
                        false => kept.insert(name.to_string(), still),
                    };
                }
            }
            if !changed {
                return kept;
            }
        }
    }

    pub(super) fn nonnegative_through(&self, name: &str, body: &[Stmt]) -> bool {
        let kept = self.kept_through(body);
        self.interval_in(&Expr::Ident(name.to_string()), &kept).least.is_some_and(|k| k >= 0)
    }

    pub(super) fn fits(&self, op: Op, a: &Expr, b: &Expr) -> bool {
        combined(op, self.interval_of(a), self.interval_of(b)).fits()
    }

    pub(super) fn nonnegative(&self, e: &Expr) -> bool {
        self.interval_of(e).least.is_some_and(|k| k >= 0)
    }

    pub(super) fn positive(&self, e: &Expr) -> bool {
        self.interval_of(e).least.is_some_and(|k| k >= 1)
    }
}
