use crate::interp::ast::Expr;

use super::lower::{neg, product, sum};
use super::simplify::simplify;
use super::term::{OpaqueTable, Term};
use super::CasError;

pub(crate) fn solve(
    result_sym: &str,
    body: Term,
    var: &str,
    tab: &OpaqueTable,
) -> Result<Term, CasError> {
    if var_in_opaque(&body, var, tab) {
        return Err(CasError::NoClosedForm(var.to_string()));
    }
    let occ = count_var(&body, var);
    if occ == 0 {
        return Err(CasError::NotPresent(var.to_string()));
    }
    if occ == 1 {
        let solved = invert(&body, Term::Var(result_sym.to_string()), var)?;
        return Ok(simplify(solved));
    }
    super::poly::solve_polynomial(body, result_sym, var, tab)
}

fn invert(container: &Term, rhs: Term, var: &str) -> Result<Term, CasError> {
    if let Term::Var(s) = container {
        if s == var {
            return Ok(rhs);
        }
    }
    match container {
        Term::Sum(parts) => {
            let idx = parts
                .iter()
                .position(|p| count_var(p, var) > 0)
                .ok_or_else(|| CasError::NotPresent(var.to_string()))?;
            let others: Vec<Term> = drop_index(parts, idx);
            let others_sum = simplify(sum(others));
            let new_rhs = simplify(sum(vec![rhs, neg(others_sum)]));
            invert(&parts[idx], new_rhs, var)
        }
        Term::Product(parts) => {
            let idx = parts
                .iter()
                .position(|p| count_var(p, var) > 0)
                .ok_or_else(|| CasError::NotPresent(var.to_string()))?;
            let others: Vec<Term> = drop_index(parts, idx);
            let others_prod = simplify(product(others));
            let new_rhs = if others_prod.is_const(1.0) {
                rhs
            } else if others_prod.is_const(-1.0) {
                simplify(product(vec![rhs, Term::con(-1.0)]))
            } else {
                simplify(product(vec![
                    rhs,
                    Term::Power(Box::new(others_prod), Box::new(Term::con(-1.0))),
                ]))
            };
            invert(&parts[idx], new_rhs, var)
        }
        Term::Power(base, exp) => {
            let in_base = count_var(base, var) > 0;
            let in_exp = count_var(exp, var) > 0;
            if in_base && in_exp {
                return Err(CasError::NoClosedForm(var.to_string()));
            }
            if in_base {
                let inv_exp = match exp.as_const() {
                    Some(n) => {
                        let recip = 1.0 / n;
                        if recip.is_finite() && recip * n == 1.0 {
                            Term::con(recip)
                        } else {
                            Term::Power(Box::new(Term::con(n)), Box::new(Term::con(-1.0)))
                        }
                    }
                    None => Term::Power(Box::new((**exp).clone()), Box::new(Term::con(-1.0))),
                };
                let new_rhs = Term::Power(Box::new(rhs), Box::new(inv_exp));
                invert(base, simplify(new_rhs), var)
            } else {
                let new_rhs =
                    Term::Func("log".to_string(), vec![rhs, (**base).clone()]);
                invert(exp, simplify(new_rhs), var)
            }
        }
        Term::Func(name, args) => {
            if args.len() != 1 {
                return Err(CasError::NoClosedForm(var.to_string()));
            }
            let inv = inverse_func(name, rhs)?;
            invert(&args[0], simplify(inv), var)
        }
        _ => Err(CasError::NoClosedForm(var.to_string())),
    }
}

fn inverse_func(name: &str, rhs: Term) -> Result<Term, CasError> {
    let out = match name {
        "sin" => Term::Func("asin".to_string(), vec![rhs]),
        "cos" => Term::Func("acos".to_string(), vec![rhs]),
        "tan" => Term::Func("atan".to_string(), vec![rhs]),
        "asin" => Term::Func("sin".to_string(), vec![rhs]),
        "acos" => Term::Func("cos".to_string(), vec![rhs]),
        "atan" => Term::Func("tan".to_string(), vec![rhs]),
        "sqrt" => Term::Power(Box::new(rhs), Box::new(Term::con(2.0))),
        "ln" => Term::Power(Box::new(Term::Var("e".to_string())), Box::new(rhs)),
        "log" => Term::Power(Box::new(Term::con(10.0)), Box::new(rhs)),
        _ => return Err(CasError::NoClosedForm(name.to_string())),
    };
    Ok(out)
}

fn drop_index(parts: &[Term], idx: usize) -> Vec<Term> {
    parts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != idx)
        .map(|(_, p)| p.clone())
        .collect()
}

pub(super) fn count_var(t: &Term, var: &str) -> usize {
    match t {
        Term::Var(s) => usize::from(s == var),
        Term::Const(_) | Term::Opaque(_) => 0,
        Term::Sum(ps) | Term::Product(ps) | Term::Func(_, ps) => {
            ps.iter().map(|p| count_var(p, var)).sum()
        }
        Term::Power(b, e) => count_var(b, var) + count_var(e, var),
    }
}

pub(super) fn var_in_opaque(t: &Term, var: &str, tab: &OpaqueTable) -> bool {
    match t {
        Term::Opaque(id) => expr_contains_var(tab.get(*id), var),
        Term::Sum(ps) | Term::Product(ps) | Term::Func(_, ps) => {
            ps.iter().any(|p| var_in_opaque(p, var, tab))
        }
        Term::Power(b, e) => var_in_opaque(b, var, tab) || var_in_opaque(e, var, tab),
        _ => false,
    }
}

fn expr_contains_var(e: &Expr, var: &str) -> bool {
    match e {
        Expr::Ident(s) => s == var,
        Expr::Num(_) | Expr::Spice(_, _) | Expr::Str(_) | Expr::Bool(_) => false,
        Expr::BinOp(_, l, r) => expr_contains_var(l, var) || expr_contains_var(r, var),
        Expr::UnaryOp(_, x) => expr_contains_var(x, var),
        Expr::Call(_, args) | Expr::Array(args) => args.iter().any(|a| expr_contains_var(a, var)),
        Expr::Index(a, b) | Expr::Range(a, b) => {
            expr_contains_var(a, var) || expr_contains_var(b, var)
        }
        Expr::IsCheck(x, _) => expr_contains_var(x, var),
        Expr::Field(x, _) => expr_contains_var(x, var),
        Expr::MethodCall(recv, _, args) => {
            expr_contains_var(recv, var) || args.iter().any(|a| expr_contains_var(a, var))
        }
        Expr::StaticCall(_, _, args) => args.iter().any(|a| expr_contains_var(a, var)),
        Expr::Struct(fields) => fields.iter().any(|(_, v)| expr_contains_var(v, var)),
        _ => false,
    }
}
