use super::lower::{neg, product, sum};
use super::simplify::simplify;
use super::solve::{count_var, var_in_opaque};
use super::term::{OpaqueTable, Term};
use super::CasError;

pub(super) fn solve_polynomial(
    body: Term,
    result_sym: &str,
    var: &str,
    tab: &OpaqueTable,
) -> Result<Term, CasError> {
    let equation = simplify(sum(vec![body, neg(Term::Var(result_sym.to_string()))]));
    let cleared = clear_denominators(equation, var, tab);
    let expanded = expand(cleared);
    let coeffs = extract_coeffs(&expanded, var, tab)?;
    let deg = coeffs
        .iter()
        .rposition(|c| !c.is_const(0.0))
        .ok_or_else(|| CasError::NotPresent(var.to_string()))?;
    match deg {
        0 => Err(CasError::NotPresent(var.to_string())),
        1 => Ok(solve_linear(&coeffs)),
        2 => Ok(solve_quadratic(&coeffs)),
        3 => Ok(solve_cubic(&coeffs)),
        4 => Ok(solve_quartic(&coeffs)),
        n => Err(CasError::DegreeTooHigh(n)),
    }
}

fn solve_linear(coeffs: &[Term]) -> Term {
    let a = coeffs[1].clone();
    let b = coeffs.first().cloned().unwrap_or_else(|| Term::con(0.0));
    simplify(product(vec![neg(b), reciprocal(a)]))
}

fn solve_quadratic(coeffs: &[Term]) -> Term {
    let a = coeffs[2].clone();
    let b = coeffs.get(1).cloned().unwrap_or_else(|| Term::con(0.0));
    let c = coeffs.first().cloned().unwrap_or_else(|| Term::con(0.0));
    let b_sq = simplify(product(vec![b.clone(), b.clone()]));
    let four_ac = simplify(product(vec![Term::con(4.0), a.clone(), c]));
    let disc = simplify(sum(vec![b_sq, neg(four_ac)]));
    let root = Term::Func("sqrt".to_string(), vec![disc]);
    let numer = simplify(sum(vec![neg(b), root]));
    let denom = simplify(product(vec![Term::con(2.0), a]));
    simplify(product(vec![numer, reciprocal(denom)]))
}

fn solve_cubic(coeffs: &[Term]) -> Term {
    let a = coeffs[3].clone();
    let b = coeffs.get(2).cloned().unwrap_or_else(|| Term::con(0.0));
    let c = coeffs.get(1).cloned().unwrap_or_else(|| Term::con(0.0));
    let d = coeffs.first().cloned().unwrap_or_else(|| Term::con(0.0));

    let a2 = mul(a.clone(), a.clone());
    let a3 = mul(a2.clone(), a.clone());

    let p = simplify(sub(
        div(c.clone(), a.clone()),
        div(mul(b.clone(), b.clone()), mul(Term::con(3.0), a2.clone())),
    ));
    let q = simplify(sum(vec![
        div(mul(Term::con(2.0), cube(b.clone())), mul(Term::con(27.0), a3)),
        neg(div(mul(b.clone(), c), mul(Term::con(3.0), a2))),
        div(d, a.clone()),
    ]));

    let disc = simplify(sum(vec![
        div(mul(q.clone(), q.clone()), Term::con(4.0)),
        div(cube(p.clone()), Term::con(27.0)),
    ]));
    let root = Term::Func("sqrt".to_string(), vec![disc]);
    let inner = simplify(sum(vec![neg(div(q, Term::con(2.0))), root]));
    let u = Term::Func("cbrt".to_string(), vec![inner]);
    let t = sub(u.clone(), div(p, mul(Term::con(3.0), u)));
    let shift = div(b, mul(Term::con(3.0), a));
    simplify(sub(t, shift))
}

fn solve_quartic(coeffs: &[Term]) -> Term {
    let a = coeffs[4].clone();
    let b = coeffs.get(3).cloned().unwrap_or_else(|| Term::con(0.0));
    let c = coeffs.get(2).cloned().unwrap_or_else(|| Term::con(0.0));
    let d = coeffs.get(1).cloned().unwrap_or_else(|| Term::con(0.0));
    let e = coeffs.first().cloned().unwrap_or_else(|| Term::con(0.0));

    let a2 = mul(a.clone(), a.clone());
    let a3 = mul(a2.clone(), a.clone());
    let a4 = mul(a2.clone(), a2.clone());
    let b2 = mul(b.clone(), b.clone());
    let b3 = mul(b2.clone(), b.clone());
    let b4 = mul(b2.clone(), b2.clone());

    let p = simplify(div(
        sub(mul(Term::con(8.0), mul(a.clone(), c.clone())), mul(Term::con(3.0), b2.clone())),
        mul(Term::con(8.0), a2.clone()),
    ));
    let q = simplify(div(
        sum(vec![
            b3,
            neg(mul(Term::con(4.0), mul(a.clone(), mul(b.clone(), c.clone())))),
            mul(Term::con(8.0), mul(a2.clone(), d.clone())),
        ]),
        mul(Term::con(8.0), a3.clone()),
    ));
    let r = simplify(div(
        sum(vec![
            neg(mul(Term::con(3.0), b4)),
            mul(Term::con(256.0), mul(a3, e)),
            neg(mul(Term::con(64.0), mul(a2.clone(), mul(b.clone(), d)))),
            mul(Term::con(16.0), mul(a.clone(), mul(b2, c))),
        ]),
        mul(Term::con(256.0), a4),
    ));

    let shift = div(b, mul(Term::con(4.0), a));

    if q.is_const(0.0) {
        let disc = sub(mul(p.clone(), p.clone()), mul(Term::con(4.0), r));
        let root = Term::Func("sqrt".to_string(), vec![simplify(disc)]);
        let z = div(sum(vec![neg(p), root]), Term::con(2.0));
        let y = Term::Func("sqrt".to_string(), vec![simplify(z)]);
        return simplify(sub(y, shift));
    }

    let q2 = mul(q.clone(), q.clone());
    let resolvent = [
        neg(q2),
        sub(mul(p.clone(), p.clone()), mul(Term::con(4.0), r.clone())),
        mul(Term::con(2.0), p.clone()),
        Term::con(1.0),
    ];
    let u = solve_cubic(&resolvent);
    let alpha = Term::Func("sqrt".to_string(), vec![u.clone()]);
    let beta = div(
        sum(vec![p, u, neg(div(q, alpha.clone()))]),
        Term::con(2.0),
    );
    let inner = sub(mul(alpha.clone(), alpha.clone()), mul(Term::con(4.0), beta));
    let root = Term::Func("sqrt".to_string(), vec![simplify(inner)]);
    let y = div(sum(vec![neg(alpha), root]), Term::con(2.0));
    simplify(sub(y, shift))
}

fn mul(a: Term, b: Term) -> Term {
    product(vec![a, b])
}

fn div(a: Term, b: Term) -> Term {
    product(vec![a, reciprocal(b)])
}

fn sub(a: Term, b: Term) -> Term {
    sum(vec![a, neg(b)])
}

fn cube(a: Term) -> Term {
    Term::Power(Box::new(a), Box::new(Term::con(3.0)))
}

fn reciprocal(t: Term) -> Term {
    Term::Power(Box::new(t), Box::new(Term::con(-1.0)))
}

fn expand(t: Term) -> Term {
    match t {
        Term::Sum(parts) => {
            let mut out = Vec::new();
            for p in parts {
                match expand(p) {
                    Term::Sum(inner) => out.extend(inner),
                    other => out.push(other),
                }
            }
            Term::Sum(out)
        }
        Term::Product(parts) => {
            let mut acc: Vec<Term> = vec![Term::con(1.0)];
            for f in parts {
                let terms = match expand(f) {
                    Term::Sum(inner) => inner,
                    other => vec![other],
                };
                let mut next = Vec::with_capacity(acc.len() * terms.len());
                for a in &acc {
                    for ft in &terms {
                        next.push(product(vec![a.clone(), ft.clone()]));
                    }
                }
                acc = next;
            }
            Term::Sum(acc)
        }
        Term::Power(base, exp) => {
            let b = expand(*base);
            if let Some(n) = exp.as_const() {
                if n == n.trunc() && (2.0..=8.0).contains(&n) {
                    let mut acc = b.clone();
                    for _ in 1..(n as usize) {
                        acc = expand(product(vec![acc, b.clone()]));
                    }
                    return acc;
                }
            }
            Term::Power(Box::new(b), exp)
        }
        other => other,
    }
}

fn extract_coeffs(e: &Term, var: &str, tab: &OpaqueTable) -> Result<Vec<Term>, CasError> {
    let monomials = match e {
        Term::Sum(parts) => parts.clone(),
        other => vec![other.clone()],
    };
    let mut coeffs: Vec<Term> = Vec::new();
    for m in monomials {
        let (power, coeff) = monomial(&m, var, tab)?;
        while coeffs.len() <= power {
            coeffs.push(Term::con(0.0));
        }
        coeffs[power] = simplify(sum(vec![coeffs[power].clone(), coeff]));
    }
    Ok(coeffs)
}

fn monomial(m: &Term, var: &str, tab: &OpaqueTable) -> Result<(usize, Term), CasError> {
    let factors = match m {
        Term::Product(parts) => parts.clone(),
        other => vec![other.clone()],
    };
    let mut power = 0usize;
    let mut coeff_factors: Vec<Term> = Vec::new();
    for f in factors {
        if matches!(&f, Term::Var(s) if s == var) {
            power += 1;
            continue;
        }
        if let Term::Power(base, exp) = &f {
            if matches!(&**base, Term::Var(s) if s == var) {
                match exp.as_const() {
                    Some(k) if k == k.trunc() && k >= 0.0 => {
                        power += k as usize;
                        continue;
                    }
                    _ => return Err(CasError::NoClosedForm(var.to_string())),
                }
            }
        }
        if count_var(&f, var) > 0 || var_in_opaque(&f, var, tab) {
            return Err(CasError::NoClosedForm(var.to_string()));
        }
        coeff_factors.push(f);
    }
    let coeff = if coeff_factors.is_empty() {
        Term::con(1.0)
    } else {
        simplify(product(coeff_factors))
    };
    Ok((power, coeff))
}

fn clear_denominators(e: Term, var: &str, tab: &OpaqueTable) -> Term {
    let mut denoms: Vec<Term> = Vec::new();
    collect_denoms(&e, var, tab, &mut denoms);
    if denoms.is_empty() {
        return e;
    }
    let terms = match e {
        Term::Sum(parts) => parts,
        other => vec![other],
    };
    let mut cleared = Vec::with_capacity(terms.len());
    for t in terms {
        let mut prod = t;
        for d in &denoms {
            prod = product(vec![prod, d.clone()]);
        }
        cleared.push(simplify(prod));
    }
    simplify(sum(cleared))
}

fn collect_denoms(t: &Term, var: &str, tab: &OpaqueTable, out: &mut Vec<Term>) {
    match t {
        Term::Power(base, exp) if matches!(exp.as_const(), Some(e) if e < 0.0) => {
            if (count_var(base, var) > 0 || var_in_opaque(base, var, tab))
                && !out.iter().any(|d| d == &**base)
            {
                out.push((**base).clone());
            }
            collect_denoms(base, var, tab, out);
        }
        Term::Sum(ps) | Term::Product(ps) | Term::Func(_, ps) => {
            for p in ps {
                collect_denoms(p, var, tab, out);
            }
        }
        Term::Power(base, exp) => {
            collect_denoms(base, var, tab, out);
            collect_denoms(exp, var, tab, out);
        }
        _ => {}
    }
}
