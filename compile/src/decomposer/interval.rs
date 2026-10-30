use acord_core::interp::{Expr, Op};

use super::arrt::Stored;
use super::integral::{whole_literal, EXACT_INT_LIMIT};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Interval {
    pub least: Option<i64>,
    pub most: Option<i64>,
}

impl Interval {
    pub const WHOLE: Interval = Interval { least: Some(i64::MIN), most: Some(i64::MAX) };

    pub fn exactly(k: i64) -> Interval {
        Interval { least: Some(k), most: Some(k) }
    }

    pub fn between(least: i64, most: i64) -> Interval {
        Interval { least: Some(least), most: Some(most) }
    }

    pub fn held_by(stored: Stored) -> Interval {
        let (least, most) = stored.range();
        Interval { least: i64::try_from(least).ok(), most: i64::try_from(most).ok() }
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
        Interval { least: self.least.filter(exact), most: self.most.filter(exact) }
    }

    pub fn tightened(self, fact: Interval) -> Interval {
        Interval {
            least: self.least.max(fact.least),
            most: match (self.most, fact.most) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        }
    }

    pub fn widened(self, other: Interval) -> Interval {
        Interval {
            least: self.least.zip(other.least).map(|(a, b)| a.min(b)),
            most: self.most.zip(other.most).map(|(a, b)| a.max(b)),
        }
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
    Interval { least: a.most.and_then(i64::checked_neg), most: a.least.and_then(i64::checked_neg) }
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

pub fn quotient(a: Interval, by: i64) -> Interval {
    match by > 0 {
        true => Interval { least: a.least.map(|k| k.div_euclid(by)), most: a.most.map(|k| k.div_euclid(by)) },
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
        Some(_) => Interval { least, most },
        None => Interval { least: least.map(|k| k.min(0)), most: most.map(|k| k.max(0)) },
    }
}

pub fn ceiling(a: Interval, by: i64) -> Interval {
    let up = |k: i64| k.div_euclid(by) + i64::from(k.rem_euclid(by) != 0);
    match by > 0 {
        true => Interval { least: a.least.map(up), most: a.most.map(up) },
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
    Interval { least: Some(least), most: Some(by - 1) }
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
    Interval { least, most }
}

pub fn magnitude(a: Interval) -> Interval {
    match (a.least, a.most) {
        (Some(lo), _) if lo >= 0 => a,
        (_, Some(hi)) if hi <= 0 => negative(a),
        (Some(lo), Some(hi)) => Interval { least: Some(0), most: lo.checked_neg().map(|k| k.max(hi)) },
        _ => Interval { least: Some(0), most: None },
    }
}

pub fn least_of(a: Interval, b: Interval) -> Interval {
    Interval {
        least: a.least.zip(b.least).map(|(x, y)| x.min(y)),
        most: match (a.most, b.most) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (x, y) => x.or(y),
        },
    }
}

pub fn most_of(a: Interval, b: Interval) -> Interval {
    Interval {
        least: match (a.least, b.least) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (x, y) => x.or(y),
        },
        most: a.most.zip(b.most).map(|(x, y)| x.max(y)),
    }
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
        Op::Lt => Interval { least: None, most: other.most.and_then(|k| k.checked_sub(step)) },
        Op::Lte => Interval { least: None, most: other.most },
        Op::Gt => Interval { least: other.least.and_then(|k| k.checked_add(step)), most: None },
        Op::Gte => Interval { least: other.least, most: None },
        Op::Eq => other,
        _ => return None,
    };
    (!fact.is_unknown()).then_some(fact)
}
