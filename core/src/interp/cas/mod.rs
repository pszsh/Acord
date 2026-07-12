mod lower;
mod poly;
mod simplify;
mod solve;
mod term;

use crate::interp::ast::Expr;
use term::OpaqueTable;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CasError {
    NotPresent(String),
    NoClosedForm(String),
    DegreeTooHigh(usize),
}

impl std::fmt::Display for CasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CasError::NotPresent(v) => {
                write!(f, "'{}' does not appear in the equation", v)
            }
            CasError::NoClosedForm(v) => write!(f, "no closed-form inverse for '{}'", v),
            CasError::DegreeTooHigh(n) => {
                write!(f, "degree-{} polynomial has no supported closed form", n)
            }
        }
    }
}

pub(crate) fn is_invertible(name: &str) -> bool {
    matches!(
        name,
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sqrt" | "ln" | "log"
    )
}

pub(crate) fn solve_expr(
    body: &Expr,
    solve_for: &str,
    result_sym: &str,
) -> Result<Expr, CasError> {
    let mut tab = OpaqueTable::new();
    let body_term = lower::to_term(body, &mut tab);
    let solved = solve::solve(result_sym, body_term, solve_for, &tab)?;
    Ok(lower::from_term(&solved, &tab))
}

#[cfg(test)]
mod tests;
