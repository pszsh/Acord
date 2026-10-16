use std::collections::HashSet;

use acord_core::interp::{Expr, Op, Stmt};
use cranelift_codegen::ir::{InstBuilder, Value};

use super::bounds::Interval;
use super::{Kind, Lower, Width, EXACT_DIV};
use crate::decomposer::integral::nonzero_literal;

const BUDGET: i32 = 6;

fn cheap(e: &Expr, float: bool, budget: &mut i32) -> bool {
    *budget -= 1;
    if *budget < 0 {
        return false;
    }
    match e {
        Expr::Num(_) | Expr::Bool(_) | Expr::Ident(_) => true,
        Expr::UnaryOp(Op::Neg, a) => cheap(a, float, budget),
        Expr::BinOp(Op::Add | Op::Sub | Op::Mul | Op::Lt | Op::Gt | Op::Lte | Op::Gte | Op::Eq | Op::Neq, a, b) => {
            cheap(a, float, budget) && cheap(b, float, budget)
        }
        Expr::BinOp(Op::Div, a, b) => nonzero_literal(b).is_some() && cheap(a, float, budget),
        Expr::BinOp(Op::Mod, a, b) => {
            let by = nonzero_literal(b).map(|d| d.abs());
            let inline = match float {
                true => by.is_some_and(|d| (d as u64).is_power_of_two()),
                false => by.is_some(),
            };
            inline && cheap(a, float, budget)
        }
        Expr::Call(name, args) if name == EXACT_DIV => {
            matches!(args.as_slice(), [a, b] if nonzero_literal(b).is_some() && cheap(a, float, budget))
        }
        _ => false,
    }
}

fn reads(e: &Expr, out: &mut HashSet<String>) {
    match e {
        Expr::Ident(n) => {
            out.insert(n.clone());
        }
        Expr::UnaryOp(_, a) => reads(a, out),
        Expr::BinOp(_, a, b) => {
            reads(a, out);
            reads(b, out);
        }
        Expr::Call(_, args) => args.iter().for_each(|a| reads(a, out)),
        _ => {}
    }
}

fn assignments(block: &[Stmt], float: bool) -> Option<Vec<(&str, &Expr)>> {
    let mut out: Vec<(&str, &Expr)> = Vec::new();
    for s in block {
        let Stmt::Assign(name, e) = s else { return None };
        let mut seen = HashSet::new();
        reads(e, &mut seen);
        if out.iter().any(|(earlier, _)| seen.contains(*earlier) || *earlier == name.as_str()) {
            return None;
        }
        let mut budget = BUDGET;
        if !cheap(e, float, &mut budget) {
            return None;
        }
        out.push((name.as_str(), e));
    }
    Some(out)
}

impl Lower<'_, '_> {
    pub(super) fn select_if(&mut self, cond: &Expr, then: &[Stmt], els: &Option<Vec<Stmt>>) -> Result<bool, String> {
        let float = self.width == Width::Float;
        let Some(yes) = assignments(then, float) else { return Ok(false) };
        let no = match els {
            Some(block) => match assignments(block, float) {
                Some(found) => found,
                None => return Ok(false),
            },
            None => Vec::new(),
        };
        if yes.is_empty() && no.is_empty() || yes.len() + no.len() > 4 {
            return Ok(false);
        }
        let mut names: Vec<&str> = yes.iter().chain(&no).map(|(n, _)| *n).collect();
        names.sort();
        names.dedup();
        for name in &names {
            let kind = self.kind_of(name);
            if !matches!(kind, Kind::Num | Kind::Int | Kind::Bool) {
                return Ok(false);
            }
            let both = yes.iter().any(|(n, _)| n == name) && no.iter().any(|(n, _)| n == name);
            if !both && !self.vars.contains_key(*name) {
                return Ok(false);
            }
        }
        let c = self.lower_cond(cond)?;
        let mut picked: Vec<(&str, Value)> = Vec::new();
        for name in names {
            let then_value = self.arm(&yes, name)?;
            let else_value = self.arm(&no, name)?;
            picked.push((name, self.fb.ins().select(c, then_value, else_value)));
        }
        for (name, value) in picked {
            let var = self.var_for(name);
            self.fb.def_var(var, value);
        }
        self.learn_chosen(&yes, &no);
        Ok(true)
    }

    fn learn_chosen(&mut self, yes: &[(&str, &Expr)], no: &[(&str, &Expr)]) {
        let after = |arm: &[(&str, &Expr)], name: &str| match arm.iter().find(|(n, _)| *n == name) {
            Some((_, e)) => self.interval_of(e),
            None => self.interval_of(&Expr::Ident(name.to_string())),
        };
        let chosen: Vec<(String, Interval)> =
            yes.iter().chain(no).map(|(name, _)| (name.to_string(), after(yes, name).widened(after(no, name)))).collect();
        for (name, range) in chosen {
            self.learn_interval(&name, range);
        }
    }

    fn arm(&mut self, arm: &[(&str, &Expr)], name: &str) -> Result<Value, String> {
        match arm.iter().find(|(n, _)| *n == name) {
            Some((_, e)) => {
                let (v, k) = self.lower_expr(e)?;
                self.coerce(v, k, self.kind_of(name))
            }
            None => Ok(self.fb.use_var(self.vars[name])),
        }
    }
}
