use dashu::rational::RBig;

use super::term::Term;

pub(crate) fn simplify(t: Term) -> Term {
    match t {
        Term::Sum(parts) => simplify_sum(parts),
        Term::Product(parts) => simplify_product(parts),
        Term::Power(b, e) => simplify_power(simplify(*b), simplify(*e)),
        Term::Func(name, args) => Term::Func(name, args.into_iter().map(simplify).collect()),
        other => other,
    }
}

fn simplify_sum(parts: Vec<Term>) -> Term {
    let mut flat = Vec::new();
    let mut c = RBig::ZERO;
    for p in parts {
        match simplify(p) {
            Term::Sum(inner) => {
                for q in inner {
                    match q.as_rational().cloned() {
                        Some(v) => c = c + v,
                        None => flat.push(q),
                    }
                }
            }
            Term::Const(n) => c = c + n.0,
            other => flat.push(other),
        }
    }
    if c != RBig::ZERO {
        flat.push(Term::con_rat(c));
    }
    match flat.len() {
        0 => Term::con(0.0),
        1 => flat.pop().unwrap(),
        _ => {
            flat.sort();
            Term::Sum(flat)
        }
    }
}

fn simplify_product(parts: Vec<Term>) -> Term {
    let mut flat = Vec::new();
    let mut c = RBig::ONE;
    for p in parts {
        match simplify(p) {
            Term::Product(inner) => {
                for q in inner {
                    match q.as_rational().cloned() {
                        Some(v) => c = c * v,
                        None => flat.push(q),
                    }
                }
            }
            Term::Const(n) => c = c * n.0,
            other => flat.push(other),
        }
    }
    if c == RBig::ZERO {
        return Term::con(0.0);
    }
    flat = combine_like_factors(flat);
    if c != RBig::ONE && flat.len() == 1 {
        if let Term::Sum(parts) = &flat[0] {
            let distributed: Vec<Term> = parts
                .iter()
                .map(|p| simplify(Term::Product(vec![Term::con_rat(c.clone()), p.clone()])))
                .collect();
            return simplify(Term::Sum(distributed));
        }
    }
    if c != RBig::ONE {
        flat.push(Term::con_rat(c));
    }
    match flat.len() {
        0 => Term::con(1.0),
        1 => flat.pop().unwrap(),
        _ => {
            flat.sort();
            Term::Product(flat)
        }
    }
}

fn combine_like_factors(factors: Vec<Term>) -> Vec<Term> {
    let mut groups: Vec<(Term, Vec<Term>)> = Vec::new();
    for f in factors {
        let (base, exp) = match f {
            Term::Power(b, e) => (*b, *e),
            other => (other, Term::con(1.0)),
        };
        if let Some(g) = groups.iter_mut().find(|(gb, _)| *gb == base) {
            g.1.push(exp);
        } else {
            groups.push((base, vec![exp]));
        }
    }
    let mut out = Vec::new();
    for (base, exps) in groups {
        let total = if exps.len() == 1 {
            exps.into_iter().next().unwrap()
        } else {
            simplify(Term::Sum(exps))
        };
        if total.is_const(0.0) {
            continue;
        }
        if total.is_const(1.0) {
            out.push(base);
        } else {
            out.push(simplify_power(base, total));
        }
    }
    out
}

fn simplify_power(base: Term, exp: Term) -> Term {
    if exp.is_const(1.0) {
        return base;
    }
    if exp.is_const(0.0) {
        return Term::con(1.0);
    }
    if base.is_const(1.0) {
        return Term::con(1.0);
    }
    if let (Some(b), Some(e)) = (base.as_rational(), exp.as_const()) {
        if e == e.trunc() && e.abs() < 64.0 && (e >= 0.0 || *b != RBig::ZERO) {
            let mut val = b.pow(e.abs() as usize);
            if e < 0.0 {
                val = RBig::ONE / val;
            }
            return Term::con_rat(val);
        }
    }
    Term::Power(Box::new(base), Box::new(exp))
}
