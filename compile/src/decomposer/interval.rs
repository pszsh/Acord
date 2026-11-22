use acord_core::interp::{Expr, Op, Stmt};

use super::arrt::Stored;
use super::integral::{whole_literal, EXACT_INT_LIMIT};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Interval {
    pub least: Option<i64>,
    pub most: Option<i64>,
    pub modulus: i64,
    pub residue: i64,
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Interval {
    pub const fn new(least: Option<i64>, most: Option<i64>) -> Interval {
        Interval { least, most, modulus: 0, residue: 0 }
    }

    pub fn congruence(self) -> Option<(i128, i128)> {
        match (self.least, self.most) {
            (Some(a), Some(b)) if a == b => Some((0, a as i128)),
            _ if self.modulus >= 1 => Some((self.modulus as i128, self.residue as i128)),
            _ => None,
        }
    }

    pub fn congruent(self, congruence: Option<(i128, i128)>) -> Interval {
        let (modulus, residue) = match congruence {
            None => (0, 0),
            Some((m, r)) => match i64::try_from(m) {
                Ok(m) if m >= 1 => (m, r.rem_euclid(m as i128) as i64),
                _ => (1, 0),
            },
        };
        Interval { modulus, residue, ..self }.settled()
    }

    pub fn whole(self) -> Interval {
        match self.modulus {
            0 => Interval { modulus: 1, residue: 0, ..self }.settled(),
            _ => self,
        }
    }

    fn settled(self) -> Interval {
        match (self.least, self.most) {
            (Some(a), Some(b)) if a == b => Interval::new(self.least, self.most),
            _ => self,
        }
    }

    pub const WHOLE: Interval = Interval::new(Some(i64::MIN), Some(i64::MAX));

    pub fn exactly(k: i64) -> Interval {
        Interval::new(Some(k), Some(k))
    }

    pub fn between(least: i64, most: i64) -> Interval {
        Interval::new(Some(least), Some(most))
    }

    pub fn held_by(stored: Stored) -> Interval {
        let (least, most) = stored.range();
        Interval::new(i64::try_from(least).ok(), i64::try_from(most).ok())
    }

    pub fn holds(self, k: i128) -> bool {
        self.least.is_none_or(|least| k >= least as i128) && self.most.is_none_or(|most| k <= most as i128)
    }

    pub fn is_unknown(self) -> bool {
        self.least.is_none() && self.most.is_none()
    }

    pub fn fits(self) -> bool {
        self.least.is_some() && self.most.is_some()
    }

    pub fn exact_in_floats(self) -> Interval {
        let exact = |k: &i64| (k.unsigned_abs() as f64) < EXACT_INT_LIMIT;
        Interval::new(self.least.filter(exact), self.most.filter(exact))
    }

    pub fn tightened(self, fact: Interval) -> Interval {
        let most = match (self.most, fact.most) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let known = if fact.modulus > self.modulus { fact } else { self };
        Interval { least: self.least.max(fact.least), most, modulus: known.modulus, residue: known.residue }.settled()
    }

    pub fn widened(self, other: Interval) -> Interval {
        let joined = self.congruence().zip(other.congruence()).map(|((m, r), (n, s))| (gcd(gcd(m, n), r - s), r));
        Interval::new(self.least.zip(other.least).map(|(a, b)| a.min(b)), self.most.zip(other.most).map(|(a, b)| a.max(b))).congruent(joined)
    }
}

pub fn range_ends(iter: &Expr) -> Option<(&Expr, &Expr)> {
    match iter {
        Expr::Range(a, b) => Some((&**a, &**b)),
        Expr::Call(name, args) if name == "range" && args.len() == 2 => Some((&args[0], &args[1])),
        _ => None,
    }
}

pub fn literal(e: &Expr) -> Option<i64> {
    match e {
        Expr::Num(n) if whole_literal(*n) => Some(*n as i64),
        Expr::UnaryOp(Op::Neg, a) => literal(a).and_then(i64::checked_neg),
        _ => None,
    }
}

fn both(a: Option<i64>, b: Option<i64>, f: impl Fn(i64, i64) -> Option<i64>) -> Option<i64> {
    a.zip(b).and_then(|(a, b)| f(a, b))
}

pub fn negative(a: Interval) -> Interval {
    Interval::new(a.most.and_then(i64::checked_neg), a.least.and_then(i64::checked_neg))
}

pub fn power(base: Interval, times: u32) -> Interval {
    (0..times).fold(Interval::exactly(1), |acc, _| combined(Op::Mul, acc, base))
}

pub fn two_to(exponent: Interval) -> Interval {
    match (exponent.least, exponent.most) {
        (Some(least), Some(most)) if (0..=62).contains(&least) && (0..=62).contains(&most) => {
            Interval::between(1 << least, 1 << most)
        }
        _ => Interval::default(),
    }
}

pub fn blended<'e>(e: &'e Expr, of: &mut dyn FnMut(&'e Expr) -> Interval) -> Option<Interval> {
    let mut terms = Vec::new();
    summands(e, true, &mut terms);
    let mut used = vec![false; terms.len()];
    let mut total = Interval::exactly(0);
    let mut paired = false;
    for at in 0..terms.len() {
        let (true, Expr::BinOp(Op::Mul, a, b)) = terms[at] else { continue };
        let Some((whole, weight, value)) = complement(a).map(|(k, m)| (k, m, &**b)).or_else(|| complement(b).map(|(k, m)| (k, m, &**a))) else {
            continue;
        };
        if !same_each_time(weight) {
            continue;
        }
        let partner = (0..terms.len()).find_map(|other| match terms[other] {
            (true, Expr::BinOp(Op::Mul, c, d)) if other != at && !used[other] => {
                let weight = format!("{weight:?}");
                match (format!("{c:?}") == weight, format!("{d:?}") == weight) {
                    (true, _) => Some((other, &**d)),
                    (_, true) => Some((other, &**c)),
                    _ => None,
                }
            }
            _ => None,
        });
        let Some((other, partner)) = partner else { continue };
        let reach = of(weight);
        if !(reach.least.is_some_and(|k| k >= 0) && reach.most.is_some_and(|k| k <= whole)) {
            continue;
        }
        let (u, v) = (of(value), of(partner));
        let (Some(low), Some(high)) = (u.least.zip(v.least).map(|(x, y)| x.min(y)), u.most.zip(v.most).map(|(x, y)| x.max(y))) else {
            continue;
        };
        let (Some(least), Some(most)) = (low.checked_mul(whole), high.checked_mul(whole)) else { continue };
        used[at] = true;
        used[other] = true;
        paired = true;
        total = combined(Op::Add, total, Interval::between(least, most));
    }
    for (&(positive, term), _) in terms.iter().zip(&used).filter(|(_, used)| !**used) {
        total = combined(if positive { Op::Add } else { Op::Sub }, total, of(term));
    }
    paired.then_some(total)
}

fn floored_by(e: &Expr) -> Option<(&Expr, &Expr)> {
    match e {
        Expr::Call(name, args) if name == "floor" => match args.as_slice() {
            [Expr::BinOp(Op::Div, a, b)] => Some((&**a, &**b)),
            _ => None,
        },
        _ => None,
    }
}

fn hull(a: Interval, b: Interval) -> Interval {
    Interval::new(a.least.zip(b.least).map(|(x, y)| x.min(y)), a.most.zip(b.most).map(|(x, y)| x.max(y)))
}

pub fn toward<'e>(e: &'e Expr, of: &mut dyn FnMut(&'e Expr) -> Interval) -> Option<Interval> {
    let same = |a: &Expr, b: &Expr| same_each_time(a) && format!("{a:?}") == format!("{b:?}");
    let at_least_one = |d: Interval| d.least.is_some_and(|k| k >= 1);
    match e {
        Expr::BinOp(Op::Add, a, b) => {
            let (x, step) = match (floored_by(b), floored_by(a)) {
                (Some(step), _) => (&**a, step),
                (None, Some(step)) => (&**b, step),
                (None, None) => return None,
            };
            let (Expr::BinOp(Op::Sub, target, from), by) = step else { return None };
            (same(from, x) && at_least_one(of(by))).then(|| hull(of(x), of(target)))
        }
        Expr::BinOp(Op::Sub, x, b) => {
            let (from, by) = floored_by(b)?;
            (same(from, x) && at_least_one(of(by))).then(|| hull(of(x), Interval::exactly(0)))
        }
        _ => None,
    }
}

fn same_each_time(e: &Expr) -> bool {
    match e {
        Expr::Num(_) | Expr::Ident(_) => true,
        Expr::BinOp(_, a, b) | Expr::Index(a, b) => same_each_time(a) && same_each_time(b),
        Expr::UnaryOp(_, a) => same_each_time(a),
        _ => false,
    }
}

fn summands<'e>(e: &'e Expr, positive: bool, out: &mut Vec<(bool, &'e Expr)>) {
    match e {
        Expr::BinOp(Op::Add, a, b) => {
            summands(a, positive, out);
            summands(b, positive, out);
        }
        Expr::BinOp(Op::Sub, a, b) => {
            summands(a, positive, out);
            summands(b, !positive, out);
        }
        other => out.push((positive, other)),
    }
}

fn complement(e: &Expr) -> Option<(i64, &Expr)> {
    match e {
        Expr::BinOp(Op::Sub, whole, weight) => literal(whole).filter(|&k| k >= 1).map(|k| (k, &**weight)),
        _ => None,
    }
}

pub fn combined(op: Op, a: Interval, b: Interval) -> Interval {
    let pair = a.congruence().zip(b.congruence());
    match op {
        Op::Add => Interval::new(both(a.least, b.least, i64::checked_add), both(a.most, b.most, i64::checked_add))
            .congruent(pair.map(|((m, r), (n, s))| (gcd(m, n), r + s))),
        Op::Sub => Interval::new(both(a.least, b.most, i64::checked_sub), both(a.most, b.least, i64::checked_sub))
            .congruent(pair.map(|((m, r), (n, s))| (gcd(m, n), r - s))),
        Op::Mul => product(a, b).congruent(pair.map(|((m, r), (n, s))| (gcd(gcd(m * n, m * s), n * r), r * s))),
        _ => Interval::default(),
    }
}

fn product(a: Interval, b: Interval) -> Interval {
    let corners: Option<Vec<i64>> = [(a.least, b.least), (a.least, b.most), (a.most, b.least), (a.most, b.most)]
        .into_iter()
        .map(|(x, y)| both(x, y, i64::checked_mul))
        .collect();
    match corners {
        Some(corners) => Interval::new(corners.iter().min().copied(), corners.iter().max().copied()),
        None => Interval::new(both(a.least, b.least, |x, y| if x >= 0 && y >= 0 { x.checked_mul(y) } else { None }), None),
    }
}

pub fn quotient(a: Interval, by: i64) -> Interval {
    match by > 0 {
        true => Interval::new(a.least.map(|k| k.div_euclid(by)), a.most.map(|k| k.div_euclid(by))),
        false => Interval::default(),
    }
}

pub fn divided(a: Interval, by: Interval) -> Interval {
    let positive = by.least.filter(|&d| d >= 1 && by.most.is_none_or(|far| far >= d));
    let (Some(lo), Some(hi), Some(near)) = (a.least, a.most, positive) else {
        return Interval::default();
    };
    let corners: Vec<(i64, i64)> = [(lo, near), (hi, near)].into_iter().chain(by.most.into_iter().flat_map(|far| [(lo, far), (hi, far)])).collect();
    let floors = corners.iter().map(|&(n, d)| n.div_euclid(d));
    let ceilings = corners.iter().map(|&(n, d)| n.div_euclid(d) + i64::from(n.rem_euclid(d) != 0));
    let (least, most) = (floors.min(), ceilings.max());
    match by.most {
        Some(_) => Interval::new(least, most),
        None => Interval::new(least.map(|k| k.min(0)), most.map(|k| k.max(0))),
    }
}

pub fn ceiling(a: Interval, by: i64) -> Interval {
    let up = |k: i64| k.div_euclid(by) + i64::from(k.rem_euclid(by) != 0);
    match by > 0 {
        true => Interval::new(a.least.map(up), a.most.map(up)),
        false => Interval::default(),
    }
}

pub fn remainder(a: Interval, by: i64) -> Interval {
    if by <= 0 || a.is_unknown() {
        return Interval::default();
    }
    let least = match a.least.is_some_and(|k| k >= 0) {
        true => 0,
        false => 1 - by,
    };
    Interval::new(Some(least), Some(by - 1))
}

pub fn remainder_by_any(a: Interval, by: Interval, whole: bool) -> Interval {
    let reach = by
        .least
        .zip(by.most)
        .and_then(|(lo, hi)| lo.checked_abs().zip(hi.checked_abs()))
        .map(|(lo, hi)| lo.max(hi) - i64::from(whole));
    let least = match a.least {
        Some(k) if k >= 0 => Some(0),
        k => match (k, reach) {
            (Some(k), Some(r)) => Some(k.max(-r)),
            (k, None) => k,
            (None, Some(r)) => Some(-r),
        },
    };
    let most = match a.most {
        Some(k) if k <= 0 => Some(0),
        k => match (k, reach) {
            (Some(k), Some(r)) => Some(k.min(r)),
            (k, None) => k,
            (None, Some(r)) => Some(r),
        },
    };
    Interval::new(least, most)
}

pub fn magnitude(a: Interval) -> Interval {
    match (a.least, a.most) {
        (Some(lo), _) if lo >= 0 => a,
        (_, Some(hi)) if hi <= 0 => negative(a),
        (Some(lo), Some(hi)) => Interval::new(Some(0), lo.checked_neg().map(|k| k.max(hi))),
        _ => Interval::new(Some(0), None),
    }
}

pub fn least_of(a: Interval, b: Interval) -> Interval {
    Interval::new(a.least.zip(b.least).map(|(x, y)| x.min(y)), match (a.most, b.most) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (x, y) => x.or(y),
        })
}

pub fn most_of(a: Interval, b: Interval) -> Interval {
    Interval::new(match (a.least, b.least) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (x, y) => x.or(y),
        }, a.most.zip(b.most).map(|(x, y)| x.max(y)))
}

pub fn flipped(op: Op) -> Op {
    match op {
        Op::Lt => Op::Gt,
        Op::Gt => Op::Lt,
        Op::Lte => Op::Gte,
        Op::Gte => Op::Lte,
        other => other,
    }
}

pub fn negated(op: Op) -> Option<Op> {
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

pub fn bound(op: Op, other: Interval, whole: bool) -> Option<Interval> {
    let step = i64::from(whole);
    let fact = match op {
        Op::Lt => Interval::new(None, other.most.and_then(|k| k.checked_sub(step))),
        Op::Lte => Interval::new(None, other.most),
        Op::Gt => Interval::new(other.least.and_then(|k| k.checked_add(step)), None),
        Op::Gte => Interval::new(other.least, None),
        Op::Eq => other,
        _ => return None,
    };
    (!fact.is_unknown()).then_some(fact)
}

fn moved_part_way(step: &str) -> Result<Option<Interval>, String> {
    let source = format!("fn f(x, y, r) {{\n    return {step}\n}}\n");
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let Some(Stmt::FnDef { body, .. }) = program.first() else { return Err(format!("{source:?} opens with no function")) };
    let Some(Stmt::Return(e)) = body.first() else { return Err(format!("{source:?} returns nothing")) };
    Ok(toward(e, &mut |term| match term {
        Expr::Ident(name) if name == "x" || name == "y" => Interval::between(0, 32768),
        Expr::BinOp(Op::Pow, _, _) => Interval::between(1, 1 << 62),
        other => literal(other).map_or_else(Interval::default, Interval::exactly),
    }))
}

fn stays_between(step: &str, what: &str) -> Result<(), String> {
    let got = moved_part_way(step);
    match got == Ok(Some(Interval::between(0, 32768))) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(Some(0 to 32768))")),
    }
}

#[sapling::seed(toward)]
fn a_value_moved_part_way_toward_a_target_stays_between_the_two() -> Result<(), String> {
    stays_between("x + floor((32768 - x) / 2^r)", "x + floor((32768 - x) / 2^r), x in 0 to 32768")
}

#[sapling::breaks(a_value_moved_part_way_toward_a_target_stays_between_the_two)]
fn a_value_moved_by_how_far_another_is_from_the_target_is_not_held() -> Result<(), String> {
    stays_between("x + floor((32768 - y) / 2^r)", "x + floor((32768 - y) / 2^r)")
}
