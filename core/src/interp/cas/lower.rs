use dashu::integer::{IBig, UBig};
use dashu::rational::RBig;

use crate::interp::ast::{Expr, Op};

use super::term::{OpaqueTable, Term};
use super::is_invertible;

pub(crate) fn to_term(e: &Expr, tab: &mut OpaqueTable) -> Term {
    match e {
        Expr::Num(n) => Term::con(*n),
        Expr::BigInt(i) => Term::con_rat(RBig::from(i.clone())),
        Expr::Rational(r) => Term::con_rat(r.clone()),
        Expr::Ident(s) => Term::Var(s.clone()),
        Expr::BinOp(op, l, r) => {
            let lt = to_term(l, tab);
            let rt = to_term(r, tab);
            match op {
                Op::Add => sum(vec![lt, rt]),
                Op::Sub => sum(vec![lt, neg(rt)]),
                Op::Mul => product(vec![lt, rt]),
                Op::Div => product(vec![lt, Term::Power(Box::new(rt), Box::new(Term::con(-1.0)))]),
                Op::Pow => Term::Power(Box::new(lt), Box::new(rt)),
                _ => Term::Opaque(tab.intern(e.clone())),
            }
        }
        Expr::UnaryOp(Op::Neg, x) => neg(to_term(x, tab)),
        Expr::Call(name, args) if is_invertible(name) => {
            Term::Func(name.clone(), args.iter().map(|a| to_term(a, tab)).collect())
        }
        _ => Term::Opaque(tab.intern(e.clone())),
    }
}

pub(crate) fn neg(t: Term) -> Term {
    product(vec![Term::con(-1.0), t])
}

pub(crate) fn sum(parts: Vec<Term>) -> Term {
    let mut flat = Vec::new();
    for p in parts {
        match p {
            Term::Sum(inner) => flat.extend(inner),
            other => flat.push(other),
        }
    }
    Term::Sum(flat)
}

pub(crate) fn product(parts: Vec<Term>) -> Term {
    let mut flat = Vec::new();
    for p in parts {
        match p {
            Term::Product(inner) => flat.extend(inner),
            other => flat.push(other),
        }
    }
    Term::Product(flat)
}

fn int_to_expr(i: &IBig) -> Expr {
    let f = i.to_f64().value();
    if f.is_finite() && f.abs() < 2f64.powi(53) {
        Expr::Num(f)
    } else {
        Expr::BigInt(i.clone())
    }
}

fn const_to_expr(r: &RBig) -> Expr {
    if r.denominator() == &UBig::ONE {
        int_to_expr(r.numerator())
    } else {
        Expr::BinOp(
            Op::Div,
            Box::new(int_to_expr(r.numerator())),
            Box::new(int_to_expr(&IBig::from(r.denominator().clone()))),
        )
    }
}

pub(crate) fn from_term(t: &Term, tab: &OpaqueTable) -> Expr {
    match t {
        Term::Const(n) => const_to_expr(&n.0),
        Term::Var(s) => Expr::Ident(s.clone()),
        Term::Opaque(id) => tab.get(*id).clone(),
        Term::Func(name, args) => {
            Expr::Call(name.clone(), args.iter().map(|a| from_term(a, tab)).collect())
        }
        Term::Power(base, exp) => {
            if exp.as_const() == Some(0.5) {
                return Expr::Call("sqrt".into(), vec![from_term(base, tab)]);
            }
            Expr::BinOp(
                Op::Pow,
                Box::new(from_term(base, tab)),
                Box::new(from_term(exp, tab)),
            )
        }
        Term::Sum(parts) => from_sum(parts, tab),
        Term::Product(parts) => from_product(parts, tab),
    }
}

fn from_sum(parts: &[Term], tab: &OpaqueTable) -> Expr {
    if parts.is_empty() {
        return Expr::Num(0.0);
    }
    let mut acc: Option<Expr> = None;
    for p in parts {
        let (negated, body) = split_sign(p, tab);
        acc = Some(match acc {
            None => {
                if negated {
                    Expr::UnaryOp(Op::Neg, Box::new(body))
                } else {
                    body
                }
            }
            Some(prev) => {
                let op = if negated { Op::Sub } else { Op::Add };
                Expr::BinOp(op, Box::new(prev), Box::new(body))
            }
        });
    }
    acc.unwrap()
}

fn split_sign(t: &Term, tab: &OpaqueTable) -> (bool, Expr) {
    match t {
        Term::Const(n) if n.0 < RBig::ZERO => (true, const_to_expr(&(-n.0.clone()))),
        Term::Product(parts) => {
            let neg_count = parts.iter().filter(|p| p.is_const(-1.0)).count();
            if neg_count == 1 {
                let rest: Vec<Term> = parts.iter().filter(|p| !p.is_const(-1.0)).cloned().collect();
                let inner = if rest.len() == 1 {
                    from_term(&rest[0], tab)
                } else {
                    from_product(&rest, tab)
                };
                (true, inner)
            } else {
                (false, from_term(t, tab))
            }
        }
        other => (false, from_term(other, tab)),
    }
}

fn from_product(parts: &[Term], tab: &OpaqueTable) -> Expr {
    let mut coeff = RBig::ONE;
    let mut num: Vec<Expr> = Vec::new();
    let mut den: Vec<Expr> = Vec::new();
    for p in parts {
        match p {
            Term::Const(n) => coeff = coeff * n.0.clone(),
            Term::Power(base, exp) if matches!(exp.as_const(), Some(e) if e < 0.0) => {
                let e = exp.as_const().unwrap();
                if e == -1.0 {
                    den.push(from_term(base, tab));
                } else {
                    den.push(Expr::BinOp(
                        Op::Pow,
                        Box::new(from_term(base, tab)),
                        Box::new(Expr::Num(-e)),
                    ));
                }
            }
            other => num.push(from_term(other, tab)),
        }
    }
    let mut negate = false;
    if coeff < RBig::ZERO {
        negate = true;
        coeff = -coeff;
    }
    if coeff != RBig::ONE || num.is_empty() {
        num.insert(0, const_to_expr(&coeff));
    }
    let num_expr = fold_mul(num);
    let mut result = if den.is_empty() {
        num_expr
    } else {
        Expr::BinOp(Op::Div, Box::new(num_expr), Box::new(fold_mul(den)))
    };
    if negate {
        result = Expr::UnaryOp(Op::Neg, Box::new(result));
    }
    result
}

fn fold_mul(mut factors: Vec<Expr>) -> Expr {
    if factors.is_empty() {
        return Expr::Num(1.0);
    }
    let mut acc = factors.remove(0);
    for f in factors {
        acc = Expr::BinOp(Op::Mul, Box::new(acc), Box::new(f));
    }
    acc
}
