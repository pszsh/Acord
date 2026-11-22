use std::collections::{HashMap, HashSet};

use acord_core::interp::{Expr, Op, Stmt};

use super::{Kind, Lower, Width, EXACT_DIV};
use crate::decomposer::integral::exponent_literal;
use crate::decomposer::interval::{
    blended, toward, bound, combined, divided, flipped, literal, negated, negative, power, quotient, remainder, remainder_by_any, two_to,
};
pub(super) use crate::decomposer::interval::{range_ends, Interval};

pub(super) type Bounds = HashMap<String, Interval>;

pub(super) fn meet(a: &Bounds, b: &Bounds) -> Bounds {
    a.iter()
        .filter_map(|(name, &x)| b.get(name).map(|&y| (name.clone(), x.widened(y))))
        .filter(|(_, range)| !range.is_unknown())
        .collect()
}

pub enum Assigned<'e> {
    To(&'e Expr),
    Over(&'e Expr, &'e Expr),
    Unknown,
}

fn copy_sets<'e>(found: &[(&'e str, Assigned<'e>)]) -> Vec<HashSet<&'e str>> {
    let changed: HashSet<&str> = found.iter().map(|(name, _)| *name).collect();
    let mut groups: Vec<HashSet<&str>> = Vec::new();
    for (name, assigned) in found {
        let Assigned::To(Expr::Ident(from)) = assigned else { continue };
        if !changed.contains(from.as_str()) {
            continue;
        }
        let joined: Vec<usize> = groups.iter().enumerate().filter(|(_, g)| g.contains(name) || g.contains(from.as_str())).map(|(at, _)| at).collect();
        let mut group: HashSet<&str> = [*name, from.as_str()].into_iter().collect();
        for at in joined.into_iter().rev() {
            group.extend(groups.remove(at));
        }
        groups.push(group);
    }
    groups
}

fn values_read(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Ident(name) => out.push(name.clone()),
        Expr::Index(..) => {}
        Expr::BinOp(_, a, b) => {
            values_read(a, out);
            values_read(b, out);
        }
        Expr::UnaryOp(_, a) => values_read(a, out),
        Expr::Call(_, args) => args.iter().for_each(|a| values_read(a, out)),
        _ => out.push(String::new()),
    }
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

pub(in crate::decomposer) fn assigned_names(body: &[Stmt]) -> HashSet<&str> {
    let mut found = Vec::new();
    assignments(body, &mut found);
    found.into_iter().map(|(name, _)| name).collect()
}

pub(in crate::decomposer) fn assignment_sites(body: &[Stmt]) -> HashMap<&str, usize> {
    let mut found = Vec::new();
    assignments(body, &mut found);
    let mut sites = HashMap::new();
    for (name, _) in found {
        *sites.entry(name).or_insert(0) += 1;
    }
    sites
}

pub(super) fn lets_in(body: &[Stmt], once: &HashSet<&str>, out: &mut HashMap<String, Expr>) {
    for s in body {
        match s {
            Stmt::Let(name, None, e) if once.contains(name.as_str()) => {
                out.insert(name.clone(), e.clone());
            }
            Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) => lets_in(inner, once, out),
            Stmt::IfElse(_, then, els) => {
                lets_in(then, once, out);
                if let Some(els) = els {
                    lets_in(els, once, out);
                }
            }
            _ => {}
        }
    }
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

pub(super) fn powers_of_two(params: &[String], body: &[Stmt]) -> HashSet<String> {
    let mut found = Vec::new();
    assignments(body, &mut found);
    let given = |name: &str| params.iter().any(|p| p == name);
    let always = |name: &str| found.iter().filter(|(n, _)| *n == name).all(|(_, a)| matches!(a, Assigned::To(e) if doubled(e, name)));
    found.iter().map(|(name, _)| *name).filter(|name| !given(name) && always(name)).map(String::from).collect()
}

fn doubled(e: &Expr, name: &str) -> bool {
    let named = |e: &Expr| matches!(e, Expr::Ident(n) if n == name);
    match e {
        Expr::BinOp(Op::Mul, a, b) => (named(a) && power_of_two(b)) || (named(b) && power_of_two(a)),
        other => power_of_two(other),
    }
}

fn power_of_two(e: &Expr) -> bool {
    match e {
        Expr::BinOp(Op::Pow, base, _) => literal(base) == Some(2),
        other => literal(other).is_some_and(|k| k >= 1 && k & (k - 1) == 0),
    }
}

pub(in crate::decomposer) enum Growth {
    Adds,
    Multiplies(i128),
}

pub(in crate::decomposer) fn growth(name: &str, body: &[Stmt]) -> Option<Growth> {
    if steps_every_pass(name, body) {
        return Some(Growth::Adds);
    }
    let mut found = Vec::new();
    assignments(body, &mut found);
    if found.iter().filter(|(n, _)| *n == name).count() != 1 {
        return None;
    }
    body.iter().find_map(|s| match s {
        Stmt::Assign(n, Expr::BinOp(Op::Mul, a, b)) if n == name => match (&**a, &**b) {
            (Expr::Ident(x), by) | (by, Expr::Ident(x)) if x == name => literal(by).filter(|&k| k >= 2).map(|k| Growth::Multiplies(k.into())),
            _ => None,
        },
        _ => None,
    })
}

pub(super) enum Repeats<'e> {
    While(&'e Expr),
    Over(&'e Expr),
}

pub(in crate::decomposer) fn moved(entry: Interval, passes: i128, least: i128, most: i128) -> Option<Interval> {
    let low = i128::from(entry.least?).checked_add(passes.checked_mul(least)?)?;
    let high = i128::from(entry.most?).checked_add(passes.checked_mul(most)?)?;
    Some(Interval::new(Some(i64::try_from(low).ok()?), Some(i64::try_from(high).ok()?)))
}

pub(in crate::decomposer) fn multiplied(entry: Interval, passes: i128, by: i128) -> Option<Interval> {
    let least = entry.least.filter(|&k| k >= 0)?;
    let mut most = i128::from(entry.most?);
    for _ in 0..passes {
        most = most.checked_mul(by).filter(|&k| k <= i128::from(i64::MAX))?;
    }
    Some(Interval::new(Some(least), Some(i64::try_from(most).ok()?)))
}

pub(in crate::decomposer) fn reads(e: &Expr, name: &str) -> bool {
    match e {
        Expr::Ident(n) => n == name,
        Expr::Num(_) | Expr::Bool(_) | Expr::Str(_) => false,
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => reads(a, name) || reads(b, name),
        Expr::UnaryOp(_, a) => reads(a, name),
        Expr::Call(_, args) | Expr::Array(args) => args.iter().any(|a| reads(a, name)),
        _ => true,
    }
}

fn infallible(e: &Expr) -> bool {
    match e {
        Expr::Ident(_) | Expr::Num(_) | Expr::Bool(_) => true,
        Expr::UnaryOp(Op::Not | Op::Neg, a) => infallible(a),
        Expr::BinOp(Op::Add | Op::Sub | Op::Mul | Op::Lt | Op::Lte | Op::Gt | Op::Gte | Op::Eq | Op::Neq | Op::And | Op::Or, a, b) => {
            infallible(a) && infallible(b)
        }
        _ => false,
    }
}

fn compared(op: Op, x: Interval, y: Interval) -> Option<bool> {
    let (xl, xm, yl, ym) = (x.least?, x.most?, y.least?, y.most?);
    match op {
        Op::Lt if xm < yl => Some(true),
        Op::Lt if xl >= ym => Some(false),
        Op::Lte if xm <= yl => Some(true),
        Op::Lte if xl > ym => Some(false),
        Op::Gt => compared(Op::Lt, y, x),
        Op::Gte => compared(Op::Lte, y, x),
        Op::Eq if xl == xm && yl == ym && xl == yl => Some(true),
        Op::Eq if xm < yl || ym < xl => Some(false),
        Op::Neq => compared(Op::Eq, x, y).map(|equal| !equal),
        _ => None,
    }
}

pub(super) fn rising_step(name: &str, body: &[Stmt]) -> Option<i64> {
    if !steps_every_pass(name, body) {
        return None;
    }
    body.iter().find_map(|s| match s {
        Stmt::Assign(n, Expr::BinOp(Op::Add, a, b)) if n == name => match (&**a, &**b) {
            (Expr::Ident(c), step) | (step, Expr::Ident(c)) if c == name => literal(step),
            _ => None,
        },
        _ => None,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Rise {
    By(i64),
    Leaves,
}

impl Rise {
    fn then(self, next: Rise) -> Rise {
        match (self, next) {
            (Rise::By(a), Rise::By(b)) => Rise::By(a.saturating_add(b)),
            _ => Rise::Leaves,
        }
    }

    fn least(self, other: Rise) -> Rise {
        match (self, other) {
            (Rise::Leaves, r) | (r, Rise::Leaves) => r,
            (Rise::By(a), Rise::By(b)) => Rise::By(a.min(b)),
        }
    }
}

#[derive(Clone, Default)]
struct Path<'b> {
    assigned: HashSet<&'b str>,
    literals: HashMap<&'b str, i64>,
}

impl<'b> Path<'b> {
    fn set(&mut self, name: &'b str, to: Option<&Expr>) {
        self.assigned.insert(name);
        match to.and_then(literal) {
            Some(k) => self.literals.insert(name, k),
            None => self.literals.remove(name),
        };
    }

    fn changed_within(&mut self, body: &'b [Stmt]) {
        let mut within = Vec::new();
        assignments(body, &mut within);
        for (name, _) in within {
            self.set(name, None);
        }
    }
}

pub(super) fn least_rise(name: &str, cond: &Expr, body: &[Stmt]) -> Option<i64> {
    match rise_through(name, cond, body, &mut Path::default())? {
        Rise::By(k) => Some(k),
        Rise::Leaves => Some(i64::MAX),
    }
}

fn raised_by(name: &str, e: &Expr) -> Option<i64> {
    let Expr::BinOp(Op::Add, a, b) = e else { return None };
    match (&**a, &**b) {
        (Expr::Ident(c), step) | (step, Expr::Ident(c)) if c == name => literal(step).filter(|&k| k >= 0),
        _ => None,
    }
}

fn set_to_what_it_tests(c: &Expr, path: &Path) -> bool {
    let Expr::BinOp(Op::Eq, a, b) = c else { return false };
    match (&**a, &**b) {
        (Expr::Ident(flag), k) | (k, Expr::Ident(flag)) => literal(k).is_some_and(|k| path.literals.get(flag.as_str()) == Some(&k)),
        _ => false,
    }
}

fn holds_on_entry(c: &Expr, entered: &Expr, path: &Path) -> bool {
    if set_to_what_it_tests(c, path) {
        return true;
    }
    let counted = match entered {
        Expr::BinOp(Op::And, left, _) => &**left,
        _ => entered,
    };
    let shown = format!("{c:?}");
    let mut read = Vec::new();
    super::arrays::names_in(c, &mut read);
    (shown == format!("{entered:?}") || shown == format!("{counted:?}")) && !read.iter().any(|n| path.assigned.contains(n.as_str()))
}

fn rise_through<'b>(name: &str, entered: &Expr, body: &'b [Stmt], path: &mut Path<'b>) -> Option<Rise> {
    let mut total = Rise::By(0);
    for s in body {
        let rise = match s {
            Stmt::Assign(n, e) if n == name => {
                path.set(n, None);
                Rise::By(raised_by(name, e)?)
            }
            Stmt::Let(n, ..) | Stmt::ForLoop(n, ..) if n == name => return None,
            Stmt::Let(n, _, e) | Stmt::Assign(n, e) => {
                path.set(n, Some(e));
                Rise::By(0)
            }
            Stmt::IfElse(_, then, other) => {
                let rise_then = rise_through(name, entered, then, &mut path.clone())?;
                let rise_other = match other {
                    Some(other) => rise_through(name, entered, other, &mut path.clone())?,
                    None => Rise::By(0),
                };
                path.changed_within(then);
                if let Some(other) = other {
                    path.changed_within(other);
                }
                rise_then.least(rise_other)
            }
            Stmt::While(c, inner) => {
                let pass = rise_through(name, c, inner, &mut Path::default())?;
                let runs = holds_on_entry(c, entered, path);
                path.changed_within(inner);
                match runs {
                    true => pass,
                    false => Rise::By(0),
                }
            }
            Stmt::ForLoop(v, _, inner) => {
                rise_through(name, entered, inner, &mut Path::default())?;
                path.set(v, None);
                path.changed_within(inner);
                Rise::By(0)
            }
            Stmt::Return(_) => Rise::Leaves,
            _ => Rise::By(0),
        };
        total = total.then(rise);
        if total == Rise::Leaves {
            return Some(Rise::Leaves);
        }
    }
    Some(total)
}

pub(in crate::decomposer) fn steps_every_pass(name: &str, body: &[Stmt]) -> bool {
    let mut found = Vec::new();
    assignments(body, &mut found);
    let once = found.iter().filter(|(n, _)| *n == name).count() == 1;
    once && body.iter().any(|s| matches!(s, Stmt::Assign(n, step) if n == name && rises(name, step)))
}

impl Lower<'_, '_> {
    pub(super) fn interval_of(&self, e: &Expr) -> Interval {
        self.interval_in(e, &self.bounds)
    }

    fn chained(&self, e: &Expr, bounds: &Bounds) -> Interval {
        match e {
            Expr::BinOp(op @ (Op::Add | Op::Sub), a, b) => combined(*op, self.chained(a, bounds), self.chained(b, bounds)),
            other => self.interval_in(other, bounds),
        }
    }

    pub(super) fn interval_in(&self, e: &Expr, bounds: &Bounds) -> Interval {
        let found = self.interval_found(e, bounds);
        match self.width {
            Width::Float => found.exact_in_floats(),
            Width::Narrow | Width::Wide => found,
        }
    }

    fn interval_found(&self, e: &Expr, bounds: &Bounds) -> Interval {
        if let Some(k) = literal(e) {
            return Interval::exactly(k);
        }
        let of = |e: &Expr| self.interval_in(e, bounds);
        match e {
            Expr::Ident(name) => {
                let known = bounds.get(name).copied().unwrap_or_default();
                match self.width != Width::Wide && self.kind_of(name) == Kind::Int {
                    true => Interval::new(known.least.or(Some(i64::MIN)), known.most.or(Some(i64::MAX))),
                    false => known,
                }
            }
            Expr::UnaryOp(Op::Neg, a) => negative(of(a)),
            Expr::BinOp(op @ (Op::Add | Op::Sub), a, b) => {
                let summed = combined(*op, self.chained(a, bounds), self.chained(b, bounds));
                let summed = match blended(e, &mut |term| self.interval_in(term, bounds)) {
                    Some(blend) => summed.tightened(blend),
                    None => summed,
                };
                match toward(e, &mut |term| self.interval_in(term, bounds)) {
                    Some(between) => summed.tightened(between),
                    None => summed,
                }
            }
            Expr::BinOp(Op::Mul, a, b) => combined(Op::Mul, of(a), of(b)),
            Expr::BinOp(Op::Pow, a, b) => match exponent_literal(b).filter(|&n| n <= 63) {
                Some(n) => power(of(a), n),
                None if literal(a) == Some(2) => two_to(of(b)),
                None => Interval::default(),
            },
            Expr::BinOp(Op::Mod, a, b) => match (literal(b), of(a)) {
                (Some(by), x) => remainder(x, by),
                (None, x) if x.is_unknown() => x,
                (None, x) => remainder_by_any(x, of(b), true),
            },
            Expr::Index(base, at) => match &**base {
                Expr::Ident(array) if let Kind::IntArray(stored) = self.kind_of(array) => {
                    let field = self.ranges.field(self.fn_name, array, at);
                    match self.width {
                        Width::Narrow => {
                            let held = Interval::held_by(stored).tightened(self.ranges.held(self.fn_name, array)).tightened(field);
                            let held = match self.elements_in_32_bits(array) {
                                Some(_) => held.tightened(Interval::between(i64::from(i32::MIN), i64::from(i32::MAX))),
                                None => held,
                            };
                            let within = |run: &crate::decomposer::ranges::OffsetRun, offset: &Expr| {
                                let given = self.interval_in(offset, bounds);
                                given.least.is_some_and(|k| k >= run.least) && given.most.is_some_and(|k| k <= run.most)
                            };
                            let rung = self.ranges.rung(self.fn_name, array, at).filter(|_| self.ranges.rung_trusted(self.fn_name, array));
                            let run = self.offset_within(array, at).filter(|(run, offset)| within(run, offset)).map(|(run, _)| run.values);
                            match rung.or(run) {
                                Some(rung) => held.tightened(rung),
                                None => held,
                            }
                        }
                        _ => Interval::held_by(stored).tightened(field),
                    }
                }
                _ => Interval::default(),
            },
            Expr::Call(name, args) if self.width != Width::Float && self.typed.contains(name) => {
                let given: Vec<Interval> = args.iter().map(of).collect();
                self.ranges.returns(self.integral, name, &given)
            }
            Expr::Call(name, args) => match (name.as_str(), args.as_slice()) {
                ("floor", [Expr::BinOp(Op::Div, a, b)]) => self.floored(a, b, bounds),
                (EXACT_DIV, [a, b]) => self.floored(a, b, bounds),
                ("len", [_]) => Interval::new(Some(0), Some(i64::MAX)),
                ("abs", [x]) => crate::decomposer::interval::magnitude(of(x)),
                ("min", [x, y]) => crate::decomposer::interval::least_of(of(x), of(y)),
                ("max", [x, y]) => crate::decomposer::interval::most_of(of(x), of(y)),
                _ => Interval::default(),
            },
            _ => Interval::default(),
        }
    }

    fn floored(&self, a: &Expr, b: &Expr, bounds: &Bounds) -> Interval {
        let numerator = self.interval_in(a, bounds);
        match literal(b) {
            Some(by) => quotient(numerator, by),
            None => divided(numerator, self.interval_in(b, bounds)),
        }
    }

    pub(super) fn range_interval(&self, from: &Expr, to: &Expr) -> Interval {
        self.over(from, to, &self.bounds)
    }

    fn over(&self, from: &Expr, to: &Expr, bounds: &Bounds) -> Interval {
        Interval::new(self.interval_in(from, bounds).least, self.interval_in(to, bounds).most.and_then(|k| k.checked_sub(1)))
    }

    pub(super) fn decided(&self, cond: &Expr) -> Option<bool> {
        match infallible(cond) {
            true => self.decided_in(cond),
            false => None,
        }
    }

    fn decided_in(&self, cond: &Expr) -> Option<bool> {
        match cond {
            Expr::Bool(b) => Some(*b),
            Expr::UnaryOp(Op::Not, a) => self.decided_in(a).map(|held| !held),
            Expr::BinOp(Op::And, a, b) => match (self.decided_in(a), self.decided_in(b)) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            },
            Expr::BinOp(Op::Or, a, b) => match (self.decided_in(a), self.decided_in(b)) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
            Expr::BinOp(op, a, b) => compared(*op, self.interval_of(a), self.interval_of(b)),
            _ => None,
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
        bound(op, self.interval_of(other), true).map(|fact| (name.to_string(), fact))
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
        for (name, held) in self.copy_groups(&found) {
            kept.insert(name, held);
        }
        loop {
            let mut changed = false;
            let seen = self.with_locals(&found, &kept);
            for (name, assigned) in &found {
                let Some(&held) = kept.get(*name) else { continue };
                let got = match assigned {
                    Assigned::To(e) => self.interval_in(e, &seen),
                    Assigned::Over(from, to) => self.over(from, to, &kept),
                    Assigned::Unknown => Interval::default(),
                };
                let still = Interval::new(held.least.filter(|&k| got.least.is_some_and(|g| g >= k)), held.most.filter(|&k| got.most.is_some_and(|g| g <= k)));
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

    fn copy_groups<'e>(&self, found: &[(&'e str, Assigned<'e>)]) -> Vec<(String, Interval)> {
        let changed: HashSet<&str> = found.iter().map(|(name, _)| *name).collect();
        let copied = |e: &'e Expr| -> Option<&'e str> {
            match e {
                Expr::Ident(from) if changed.contains(from.as_str()) => Some(from.as_str()),
                _ => None,
            }
        };
        let groups = copy_sets(found);
        let mut out = Vec::new();
        for group in groups {
            let hull = group.iter().try_fold(None::<Interval>, |hull, &member| {
                let entry = *self.bounds.get(member)?;
                entry.least.zip(entry.most)?;
                let mut hull = Some(hull.map_or(entry, |h| h.widened(entry)));
                for (_, assigned) in found.iter().filter(|(n, _)| *n == member) {
                    let Assigned::To(e) = assigned else { return None };
                    if copied(e).is_some_and(|from| group.contains(from)) {
                        continue;
                    }
                    let mut read = Vec::new();
                    values_read(e, &mut read);
                    if read.iter().any(|n| changed.contains(n.as_str())) {
                        return None;
                    }
                    let got = self.interval_in(e, &self.bounds);
                    got.least.zip(got.most)?;
                    hull = hull.map(|h| h.widened(got));
                }
                Some(hull)
            });
            if let Some(Some(hull)) = hull {
                out.extend(group.iter().map(|member| (member.to_string(), hull)));
            }
        }
        out
    }

    fn with_locals(&self, found: &[(&str, Assigned)], kept: &Bounds) -> Bounds {
        let changed: HashSet<&str> = found.iter().map(|(name, _)| *name).collect();
        let mut seen = kept.clone();
        for &name in &changed {
            if kept.contains_key(name) {
                continue;
            }
            let held = found.iter().filter(|(n, _)| *n == name).try_fold(None::<Interval>, |hull, (_, assigned)| {
                let Assigned::To(e) = assigned else { return None };
                let mut read = Vec::new();
                values_read(e, &mut read);
                if read.iter().any(|n| changed.contains(n.as_str())) {
                    return None;
                }
                let got = self.interval_in(e, kept);
                got.least.zip(got.most)?;
                Some(Some(hull.map_or(got, |h| h.widened(got))))
            });
            if let Some(Some(held)) = held {
                seen.insert(name.to_string(), held);
            }
        }
        seen
    }

    pub(super) fn carried_through(&self, repeats: Repeats, body: &[Stmt]) -> Bounds {
        let mut kept = self.kept_through(body);
        let passes = match repeats {
            Repeats::While(cond) => self.while_passes(cond, body, &self.bounds, &kept),
            Repeats::Over(iter) => self.range_passes(iter, &kept),
        };
        let Some(passes) = passes else { return kept };
        let mut carried: Vec<&str> = assigned_names(body).into_iter().collect();
        carried.sort_unstable();
        loop {
            let mut tightened = false;
            for &name in &carried {
                let Some(&entry) = self.bounds.get(name) else { continue };
                let held = kept.get(name).copied();
                if held == Some(entry) || self.kind_of(name) != Kind::Int {
                    continue;
                }
                let over = match self.drift(name, body, &mut kept.clone()) {
                    Some((least, most)) => moved(entry, passes, least.min(0), most.max(0)),
                    None => match growth(name, body) {
                        Some(Growth::Multiplies(by)) => multiplied(entry, passes, by),
                        _ => None,
                    },
                };
                let Some(over) = over else { continue };
                let over = held.map_or(over, |held| held.tightened(over));
                if held != Some(over) {
                    kept.insert(name.to_string(), over);
                    tightened = true;
                }
            }
            if !tightened {
                return kept;
            }
        }
    }

    pub(super) fn while_passes(&self, cond: &Expr, body: &[Stmt], start: &Bounds, within: &Bounds) -> Option<i128> {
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
        let first = i128::from(self.interval_in(&Expr::Ident(counter.clone()), start).least?);
        let last = i128::from(self.interval_in(bound, within).most?) + inclusive;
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

    pub(super) fn range_passes(&self, iter: &Expr, within: &Bounds) -> Option<i128> {
        let (from, to) = range_ends(iter)?;
        let first = self.interval_in(from, within).least?;
        let last = self.interval_in(to, within).most?;
        Some((i128::from(last) - i128::from(first)).max(0))
    }

    fn drift(&self, name: &str, body: &[Stmt], at: &mut Bounds) -> Option<(i128, i128)> {
        let mut total = (0i128, 0i128);
        for s in body {
            let (least, most) = match s {
                Stmt::Let(bound, _, e) | Stmt::Assign(bound, e) if bound == name => self.step(name, e, at)?,
                Stmt::Let(bound, _, e) | Stmt::Assign(bound, e) => {
                    let found = self.interval_in(e, at);
                    match self.kind_of(bound) == Kind::Int && !found.is_unknown() {
                        true => at.insert(bound.clone(), found),
                        false => at.remove(bound),
                    };
                    (0, 0)
                }
                Stmt::While(cond, inner) => {
                    let inside = self.forgetting(at, inner);
                    let changed = match assigned_names(inner).contains(name) {
                        true => self.repeated(self.while_passes(cond, inner, at, &inside)?, name, inner, inside)?,
                        false => (0, 0),
                    };
                    *at = self.forgetting(at, inner);
                    changed
                }
                Stmt::ForLoop(var, iter, inner) => {
                    let inside = self.forgetting(at, inner);
                    let changed = match assigned_names(inner).contains(name) {
                        true => self.repeated(self.range_passes(iter, at)?, name, inner, inside)?,
                        false => (0, 0),
                    };
                    *at = self.forgetting(at, inner);
                    at.remove(var);
                    changed
                }
                Stmt::IfElse(_, then, other) => {
                    let one = self.drift(name, then, &mut at.clone())?;
                    let two = match other {
                        Some(other) => self.drift(name, other, &mut at.clone())?,
                        None => (0, 0),
                    };
                    *at = self.forgetting(at, then);
                    if let Some(other) = other {
                        *at = self.forgetting(at, other);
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

    fn repeated(&self, passes: i128, name: &str, inner: &[Stmt], mut inside: Bounds) -> Option<(i128, i128)> {
        let (least, most) = self.drift(name, inner, &mut inside)?;
        Some((passes.checked_mul(least.min(0))?, passes.checked_mul(most.max(0))?))
    }

    fn step(&self, name: &str, e: &Expr, at: &Bounds) -> Option<(i128, i128)> {
        let (by, sign) = match e {
            Expr::BinOp(Op::Add, a, b) if matches!(&**a, Expr::Ident(n) if n == name) => (&**b, 1),
            Expr::BinOp(Op::Add, a, b) if matches!(&**b, Expr::Ident(n) if n == name) => (&**a, 1),
            Expr::BinOp(Op::Sub, a, b) if matches!(&**a, Expr::Ident(n) if n == name) => (&**b, -1),
            _ => return None,
        };
        if reads(by, name) {
            return None;
        }
        let k = self.interval_in(by, at);
        let (least, most) = (i128::from(k.least?), i128::from(k.most?));
        Some(match sign {
            1 => (least, most),
            _ => (-most, -least),
        })
    }

    fn forgetting(&self, at: &Bounds, body: &[Stmt]) -> Bounds {
        let changed = assigned_names(body);
        at.iter().filter(|(name, _)| !changed.contains(name.as_str())).map(|(name, k)| (name.clone(), *k)).collect()
    }

    pub(super) fn nonnegative_through(&self, name: &str, body: &[Stmt]) -> bool {
        let kept = self.kept_through(body);
        self.interval_in(&Expr::Ident(name.to_string()), &kept).least.is_some_and(|k| k >= 0)
    }

    pub(super) fn fits(&self, op: Op, a: &Expr, b: &Expr) -> bool {
        let (ia, ib) = (self.interval_of(a), self.interval_of(b));
        let switch = |i: Interval| i.least.is_some_and(|k| k >= 0) && i.most.is_some_and(|k| k <= 1);
        (op == Op::Mul && (switch(ia) || switch(ib))) || combined(op, ia, ib).fits()
    }

    pub(super) fn nonnegative(&self, e: &Expr) -> bool {
        self.interval_of(e).least.is_some_and(|k| k >= 0)
    }

    pub(super) fn positive(&self, e: &Expr) -> bool {
        self.interval_of(e).least.is_some_and(|k| k >= 1)
    }
}

fn checked_products(switch: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn pick(x, c) {{\n    let r = 0\n    if (c > 0) {{ r = {switch} }}\n    return r * x\n}}\npick(3, 1)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble(program, acord_core::interp::limits::Limits::default())?;
    let heading = "== pick as i64 clif ==";
    let start = text.find(heading).ok_or_else(|| format!("no {heading} in the disassembly"))?;
    let section = &text[start + heading.len()..];
    let section = &section[..section.find("\n== ").unwrap_or(section.len())];
    Ok(section.matches("= smulhi").count())
}

fn multiplies_unchecked(switch: &str, what: &str) -> Result<(), String> {
    let got = checked_products(switch);
    match got == Ok(0) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} overflow checks, wanted Ok(0)")),
    }
}

#[sapling::seed(combined)]
fn a_product_by_a_value_that_is_zero_or_one_is_never_checked() -> Result<(), String> {
    multiplies_unchecked("1", "r * x with r 0 or 1")
}

#[sapling::breaks(a_product_by_a_value_that_is_zero_or_one_is_never_checked)]
fn a_product_by_a_value_that_is_zero_or_two_is_checked() -> Result<(), String> {
    multiplies_unchecked("2", "r * x with r 0 or 2")
}

fn divisions_by(step: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn bits(vm) {{\n    let y = 1\n    let n = 0\n    while (vm >= y) {{\n        if (floor(vm / y) % 2 == 1) {{ n = n + 1 }}\n        y = y * {step}\n    }}\n    return n\n}}\nbits(5)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble(program, acord_core::interp::limits::Limits::default())?;
    let heading = "== bits as i64 clif ==";
    let start = text.find(heading).ok_or_else(|| format!("no {heading} in the disassembly"))?;
    let section = &text[start + heading.len()..];
    let section = &section[..section.find("\n== ").unwrap_or(section.len())];
    Ok(section.matches("= sdiv").count() + section.matches("= udiv").count())
}

fn divides_nowhere(step: &str, what: &str) -> Result<(), String> {
    let got = divisions_by(step);
    match got == Ok(0) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} division instructions, wanted Ok(0)")),
    }
}

#[sapling::seed(powers_of_two)]
fn a_division_by_a_name_that_only_doubles_is_a_shift_however_many_passes_it_takes() -> Result<(), String> {
    divides_nowhere("2", "floor(vm / y) with y doubling while vm >= y")
}

#[sapling::breaks(a_division_by_a_name_that_only_doubles_is_a_shift_however_many_passes_it_takes)]
fn a_division_by_a_name_that_triples_divides() -> Result<(), String> {
    divides_nowhere("3", "floor(vm / y) with y tripling while vm >= y")
}

fn exits_in(function: &str, source: &str) -> Result<usize, String> {
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let named = text.find(&format!("== {function} as i64 clif ==")).or_else(|| text.find(&format!("== {function}<")));
    let start = named.ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches("ssub_overflow").count())
}

fn spread_exits(diff: &str) -> Result<usize, String> {
    exits_in("run", &format!(
        "enable i64\nfn imin(a, b) {{\n    if (a < b) {{ return a }}\n    return b\n}}\nfn imax(a, b) {{\n    if (a > b) {{ return a }}\n    return b\n}}\nfn constrain(diff, threshold, shift) {{\n    let adiff = abs(diff)\n    let v = imin(adiff, imax(0, threshold - floor(adiff / 2^shift)))\n    if (diff < 0) {{ return 0 - v }}\n    return v\n}}\nfn run(xs, n, t, s) {{\n    let sum = 0\n    let i = 0\n    while (i < n) {{\n        sum = sum + constrain({diff}, t, s)\n        i = i + 1\n    }}\n    return sum\n}}\nfn caller(n) {{\n    let xs = map(range(0, 8), |k| (k * 37 + n) % 256)\n    return run(xs, 8, n % 4 + 1, n % 3)\n}}\ncaller(5)"
    ))
}

fn one_checked_subtraction(diff: &str, what: &str) -> Result<(), String> {
    let got = spread_exits(diff);
    match got == Ok(1) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} checked subtractions, wanted Ok(1), the sum's own")),
    }
}

#[sapling::seed(magnitude)]
fn the_magnitude_of_a_bounded_difference_is_bounded_so_the_threshold_less_its_quotient_is_unchecked() -> Result<(), String> {
    one_checked_subtraction("xs[i] - xs[0]", "constrain(xs[i] - xs[0], t, s) with xs holding bytes")
}

#[sapling::breaks(the_magnitude_of_a_bounded_difference_is_bounded_so_the_threshold_less_its_quotient_is_unchecked)]
fn the_magnitude_of_an_unbounded_difference_keeps_the_threshold_less_its_quotient_checked() -> Result<(), String> {
    one_checked_subtraction("xs[i] - xs[0] + sum", "constrain(xs[i] - xs[0] + sum, t, s), sum unbounded")
}

fn window_checks(next: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn win(xs, n, m) {{\n    let d = xs[0]\n    let p = 0\n    let i = 0\n    while (i < n) {{\n        let e = {next}\n        p = d * 1099511627776\n        d = e\n        i = i + 1\n    }}\n    return p\n}}\nfn caller(v) {{\n    return win(map(range(0, 8), |k| (k * v) % 256), v % 8, v)\n}}\ncaller(5)"
    );
    Ok(super::integer_clif_of("caller", &source)?.matches(" cold:").count())
}

fn rotation_checks(last: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rot(h, w) {{\n    let r0 = 0\n    let r1 = 0\n    let r2 = 1\n    let r3 = 2\n    let r4 = 3\n    let ab0 = 0\n    let ab1 = 1\n    let t0 = 0\n    let t1 = 0\n    let s = 0\n    while (h > 0) {{\n        s = (s + r3 * 400 + ab1 * 400) % w\n        t0 = r0\n        t1 = r1\n        r0 = r2\n        r1 = r3\n        r2 = r4\n        r3 = t0\n        r4 = {last}\n        t0 = ab0\n        ab0 = ab1\n        ab1 = t0\n        h = h - 1\n    }}\n    return s\n}}\nfn caller(v) {{\n    return rot(v, v % 1000 + 1)\n}}\ncaller(5)"
    );
    Ok(super::integer_clif_of("caller", &source)?.matches(" cold:").count())
}

fn window_bounded(next: &str, what: &str) -> Result<(), String> {
    let got = window_checks(next);
    match got == Ok(1) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} cold exits, wanted Ok(1), the loop's own and none for d * 2^40")),
    }
}

#[sapling::seed(values_read)]
fn a_name_copied_each_pass_from_a_bounded_local_keeps_its_bound() -> Result<(), String> {
    window_bounded("xs[i]", "d = e each pass, e = xs[i] with xs holding bytes")
}

#[sapling::breaks(a_name_copied_each_pass_from_a_bounded_local_keeps_its_bound)]
fn a_name_copied_from_a_local_holding_a_parameter_loses_its_bound() -> Result<(), String> {
    window_bounded("m", "d = e each pass, e = m, an unbounded parameter")
}

fn rotation_bounded(last: &str, what: &str) -> Result<(), String> {
    let got = rotation_checks(last);
    match got == Ok(4) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} cold exits, wanted Ok(4), none for r3 * 400")),
    }
}

#[sapling::seed(copy_sets)]
fn names_rotated_among_themselves_hold_the_hull_of_their_starts() -> Result<(), String> {
    rotation_bounded("t1", "r0 to r4 and ab0, ab1 rotated through t0 and t1, starting at 0 to 3")
}

#[sapling::breaks(names_rotated_among_themselves_hold_the_hull_of_their_starts)]
fn a_rotation_one_member_of_which_takes_a_changing_sum_holds_no_hull() -> Result<(), String> {
    rotation_bounded("t1 + h", "the same rotation with r4 = t1 + h")
}
