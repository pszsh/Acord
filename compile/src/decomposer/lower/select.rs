use std::collections::HashSet;

use acord_core::interp::{Expr, Op, Stmt};
use cranelift_codegen::ir::{InstBuilder, Value};

use super::bounds::Interval;
use super::{Kind, Lower, Width, EXACT_DIV};
use crate::decomposer::integral::{nonzero_literal, whole_literal};
use crate::decomposer::interval::{least_of, most_of};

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extreme {
    SignedLeast,
    SignedMost,
    UnsignedLeast,
    UnsignedMost,
}

impl Extreme {
    const ALL: [Extreme; 4] = [Extreme::SignedLeast, Extreme::SignedMost, Extreme::UnsignedLeast, Extreme::UnsignedMost];

    fn of(self, x: i64, y: i64) -> i64 {
        match self {
            Extreme::SignedLeast => x.min(y),
            Extreme::SignedMost => x.max(y),
            Extreme::UnsignedLeast => (x as u64).min(y as u64) as i64,
            Extreme::UnsignedMost => (x as u64).max(y as u64) as i64,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Operand<'e> {
    Name(&'e str),
    Zero,
}

enum Pick<'e> {
    Operand(Operand<'e>),
    Branch(&'e Expr, Box<Pick<'e>>, Box<Pick<'e>>),
}

fn operand(e: &Expr) -> Option<Operand<'_>> {
    match e {
        Expr::Ident(n) => Some(Operand::Name(n.as_str())),
        Expr::Num(k) if *k == 0.0 => Some(Operand::Zero),
        _ => None,
    }
}

fn pick<'e>(block: &'e [Stmt], target: &mut Option<&'e str>, operands: &mut Vec<Operand<'e>>) -> Option<Pick<'e>> {
    match block {
        [Stmt::Let(bound, None, e) | Stmt::Assign(bound, e)] => {
            let found = operand(e)?;
            if target.is_some_and(|named| named != bound.as_str()) || found == Operand::Name(bound.as_str()) {
                return None;
            }
            *target = Some(bound.as_str());
            if !operands.contains(&found) {
                operands.push(found);
            }
            Some(Pick::Operand(found))
        }
        [Stmt::IfElse(c, then, Some(els))] => {
            let yes = pick(then, target, operands)?;
            let no = pick(els, target, operands)?;
            Some(Pick::Branch(c, Box::new(yes), Box::new(no)))
        }
        _ => None,
    }
}

fn valued(o: Operand, (a, b): (Operand, Operand), (x, y): (i64, i64)) -> i64 {
    match o {
        Operand::Zero => 0,
        o if o == a => x,
        o if o == b => y,
        _ => unreachable!("a picked operand is one of the two the tree picks between"),
    }
}

fn term(e: &Expr, operands: (Operand, Operand), at: (i64, i64)) -> Option<i64> {
    let found = operand(e)?;
    (found == Operand::Zero || found == operands.0 || found == operands.1).then(|| valued(found, operands, at))
}

fn holds(c: &Expr, operands: (Operand, Operand), at: (i64, i64)) -> Option<bool> {
    let Expr::BinOp(op, l, r) = c else {
        return match c {
            Expr::UnaryOp(Op::Not, inner) => holds(inner, operands, at).map(|t| !t),
            _ => None,
        };
    };
    match op {
        Op::And => Some(holds(l, operands, at)? && holds(r, operands, at)?),
        Op::Or => Some(holds(l, operands, at)? || holds(r, operands, at)?),
        _ => {
            let (p, q) = (term(l, operands, at)?, term(r, operands, at)?);
            match op {
                Op::Lt => Some(p < q),
                Op::Gt => Some(p > q),
                Op::Lte => Some(p <= q),
                Op::Gte => Some(p >= q),
                Op::Eq => Some(p == q),
                Op::Neq => Some(p != q),
                _ => None,
            }
        }
    }
}

fn picked(p: &Pick, operands: (Operand, Operand), at: (i64, i64)) -> Option<i64> {
    match p {
        Pick::Operand(o) => Some(valued(*o, operands, at)),
        Pick::Branch(c, yes, no) => match holds(c, operands, at)? {
            true => picked(yes, operands, at),
            false => picked(no, operands, at),
        },
    }
}

const ORDERINGS: [i64; 5] = [-2, -1, 0, 1, 2];

fn extreme_picked(p: &Pick, operands: (Operand, Operand)) -> Option<Extreme> {
    let ys: &[i64] = match operands.1 {
        Operand::Zero => &[0],
        Operand::Name(_) => &ORDERINGS,
    };
    let mut results = Vec::new();
    for x in ORDERINGS {
        for &y in ys {
            results.push(((x, y), picked(p, operands, (x, y))?));
        }
    }
    Extreme::ALL.into_iter().find(|extreme| results.iter().all(|&((x, y), got)| extreme.of(x, y) == got))
}

pub(in crate::decomposer) fn extreme_of_if<'e>(cond: &'e Expr, then: &'e [Stmt], els: &'e [Stmt]) -> Option<(Extreme, &'e str, Operand<'e>, Operand<'e>)> {
    let (mut target, mut operands) = (None, Vec::new());
    let yes = pick(then, &mut target, &mut operands)?;
    let no = pick(els, &mut target, &mut operands)?;
    let (pair, Some(target)) = (operands.as_slice(), target) else { return None };
    let (a, b) = match pair {
        [Operand::Zero, b] | [b, Operand::Zero] => (*b, Operand::Zero),
        [a, b] => (*a, *b),
        _ => return None,
    };
    let whole = Pick::Branch(cond, Box::new(yes), Box::new(no));
    extreme_picked(&whole, (a, b)).map(|extreme| (extreme, target, a, b))
}

fn negated(e: &Expr) -> Option<&str> {
    match e {
        Expr::BinOp(Op::Sub, zero, v) if matches!(&**zero, Expr::Num(k) if *k == 0.0) => match &**v {
            Expr::Ident(n) => Some(n.as_str()),
            _ => None,
        },
        Expr::UnaryOp(Op::Neg, v) => match &**v {
            Expr::Ident(n) => Some(n.as_str()),
            _ => None,
        },
        _ => None,
    }
}

fn one_value(block: &[Stmt]) -> Option<(&str, &Expr)> {
    match block {
        [Stmt::Let(bound, None, e) | Stmt::Assign(bound, e)] => Some((bound.as_str(), e)),
        _ => None,
    }
}

pub(in crate::decomposer) fn sign_chosen<'e>(then: &'e [Stmt], els: &'e [Stmt]) -> Option<(&'e str, &'e str, bool)> {
    let ((target, yes), (other, no)) = (one_value(then)?, one_value(els)?);
    if target != other {
        return None;
    }
    let (v, negated_first) = match (yes, no) {
        (Expr::Ident(v), e) if negated(e) == Some(v.as_str()) => (v.as_str(), false),
        (e, Expr::Ident(v)) if negated(e) == Some(v.as_str()) => (v.as_str(), true),
        _ => return None,
    };
    (v != target).then_some((target, v, negated_first))
}

enum Choice<'e> {
    Value(&'e Expr),
    Branch(&'e Expr, Box<Choice<'e>>, Box<Choice<'e>>),
}

fn choice<'e>(block: &'e [Stmt], name: &mut Option<&'e str>, float: bool, values: &mut usize) -> Option<Choice<'e>> {
    match block {
        [Stmt::Let(bound, None, e) | Stmt::Assign(bound, e)] => {
            if name.is_some_and(|named| named != bound.as_str()) {
                return None;
            }
            *name = Some(bound.as_str());
            *values += 1;
            (*values <= 4 && matches!(e, Expr::Ident(_) | Expr::Num(_))).then_some(Choice::Value(e))
        }
        [Stmt::IfElse(c, then, Some(els))] => {
            if !cheap(c, float, &mut BUDGET.clone()) {
                return None;
            }
            let yes = choice(then, name, float, values)?;
            let no = choice(els, name, float, values)?;
            Some(Choice::Branch(c, Box::new(yes), Box::new(no)))
        }
        _ => None,
    }
}

fn return_chain(stmts: &[Stmt]) -> Option<(Vec<(&Expr, &Expr)>, &Expr)> {
    let (last, guards) = stmts.split_last()?;
    let (Stmt::Return(otherwise) | Stmt::ExprStmt(otherwise)) = last else { return None };
    if guards.is_empty() {
        return None;
    }
    let guards = guards
        .iter()
        .map(|s| match s {
            Stmt::IfElse(c, then, None) => match then.as_slice() {
                [Stmt::Return(returned)] => Some((c, returned)),
                _ => None,
            },
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some((guards, otherwise))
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
        if let Some(els) = els
            && let Some((extreme, target, a, b)) = extreme_of_if(cond, then, els)
            && self.lower_extreme(extreme, target, a, b)
        {
            return Ok(true);
        }
        if let Some(els) = els
            && let Some((target, v, negated_first)) = sign_chosen(then, els)
            && self.lower_sign_chosen(cond, target, v, negated_first)?
        {
            return Ok(true);
        }
        let float = self.width == Width::Float;
        let Some(yes) = assignments(then, float) else { return self.select_choice(cond, then, els) };
        let no = match els {
            Some(block) => match assignments(block, float) {
                Some(found) => found,
                None => return self.select_choice(cond, then, els),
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
            self.set(var, value);
        }
        self.learn_chosen(&yes, &no);
        Ok(true)
    }

    fn lower_extreme(&mut self, extreme: Extreme, target: &str, a: Operand, b: Operand) -> bool {
        if self.width != Width::Narrow || self.kind_of(target) != Kind::Int {
            return false;
        }
        let (Some(x), Some(y)) = (self.whole_operand(a), self.whole_operand(b)) else { return false };
        let v = match extreme {
            Extreme::SignedLeast => self.fb.ins().smin(x, y),
            Extreme::SignedMost => self.fb.ins().smax(x, y),
            Extreme::UnsignedLeast => self.fb.ins().umin(x, y),
            Extreme::UnsignedMost => self.fb.ins().umax(x, y),
        };
        let (ra, rb) = (self.operand_interval(a), self.operand_interval(b));
        let neither_negative = ra.least.is_some_and(|k| k >= 0) && rb.least.is_some_and(|k| k >= 0);
        let range = match extreme {
            Extreme::SignedLeast => least_of(ra, rb),
            Extreme::SignedMost => most_of(ra, rb),
            Extreme::UnsignedLeast if neither_negative => least_of(ra, rb),
            Extreme::UnsignedMost if neither_negative => most_of(ra, rb),
            Extreme::UnsignedLeast | Extreme::UnsignedMost => ra.widened(rb),
        };
        let var = self.var_for(target);
        self.set(var, v);
        self.learn_interval(target, range);
        true
    }

    fn lower_sign_chosen(&mut self, cond: &Expr, target: &str, v: &str, negated_first: bool) -> Result<bool, String> {
        let name = Expr::Ident(v.to_string());
        let unchecked = self.width == Width::Narrow && self.fits(Op::Sub, &Expr::Num(0.0), &name);
        if !unchecked || self.kind_of(target) != Kind::Int || !cheap(cond, false, &mut BUDGET.clone()) {
            return Ok(false);
        }
        let Some(x) = self.whole_operand(Operand::Name(v)) else { return Ok(false) };
        let c = self.lower_cond(cond)?;
        let flipped = self.fb.ins().ineg(x);
        let chosen = match negated_first {
            true => self.fb.ins().select(c, flipped, x),
            false => self.fb.ins().select(c, x, flipped),
        };
        let range = self.interval_of(&name).widened(self.interval_of(&Expr::BinOp(Op::Sub, Box::new(Expr::Num(0.0)), Box::new(name.clone()))));
        let var = self.var_for(target);
        self.set(var, chosen);
        self.learn_interval(target, range);
        Ok(true)
    }

    fn whole_operand(&mut self, o: Operand) -> Option<Value> {
        let name = match o {
            Operand::Zero => return Some(self.int_const(0)),
            Operand::Name(name) => name,
        };
        if !self.vars.contains_key(name) || self.kind_of(name) != Kind::Int {
            return None;
        }
        let v = self.get(self.vars[name]);
        (!self.tagged.contains(&v)).then_some(v)
    }

    fn operand_interval(&self, o: Operand) -> Interval {
        match o {
            Operand::Zero => Interval::between(0, 0),
            Operand::Name(name) => self.interval_of(&Expr::Ident(name.to_string())),
        }
    }

    fn learn_chosen(&mut self,yes: &[(&str, &Expr)], no: &[(&str, &Expr)]) {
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

    fn select_choice(&mut self, cond: &Expr, then: &[Stmt], els: &Option<Vec<Stmt>>) -> Result<bool, String> {
        let float = self.width == Width::Float;
        let Some(els) = els else { return Ok(false) };
        let (mut name, mut values) = (None, 0);
        if !cheap(cond, float, &mut BUDGET.clone()) {
            return Ok(false);
        }
        let (Some(yes), Some(no)) = (choice(then, &mut name, float, &mut values), choice(els, &mut name, float, &mut values)) else {
            return Ok(false);
        };
        let Some(name) = name.filter(|_| values > 2) else { return Ok(false) };
        let kind = self.kind_of(name);
        if !matches!(kind, Kind::Num | Kind::Int | Kind::Bool) {
            return Ok(false);
        }
        let whole = Choice::Branch(cond, Box::new(yes), Box::new(no));
        let range = self.chosen_range(&whole);
        let value = self.chosen(&whole, kind)?;
        let var = self.var_for(name);
        self.set(var, value);
        self.learn_interval(name, range);
        Ok(true)
    }

    fn chosen(&mut self, choice: &Choice, kind: Kind) -> Result<Value, String> {
        match choice {
            Choice::Value(e) => {
                let (v, k) = self.lower_expr(e)?;
                self.coerce(v, k, kind)
            }
            Choice::Branch(c, yes, no) => {
                let c = self.lower_cond(c)?;
                let yes = self.chosen(yes, kind)?;
                let no = self.chosen(no, kind)?;
                Ok(self.fb.ins().select(c, yes, no))
            }
        }
    }

    fn chosen_range(&self, choice: &Choice) -> Interval {
        match choice {
            Choice::Value(e) => self.interval_of(e),
            Choice::Branch(_, yes, no) => self.chosen_range(yes).widened(self.chosen_range(no)),
        }
    }

    pub(super) fn select_returns(&mut self, stmts: &[Stmt]) -> Result<bool, String> {
        let Some((guards, otherwise)) = return_chain(stmts) else { return Ok(false) };
        let float = self.width == Width::Float;
        let (target, slot, kind) = self.returning.unwrap_or((self.exit, self.retval, self.ret_kind));
        let plain = |l: &Self, e: &Expr| match e {
            Expr::Ident(name) => l.vars.contains_key(name) && l.kind_of(name) == kind,
            Expr::Num(n) => match kind {
                Kind::Int => whole_literal(*n),
                Kind::Num => true,
                _ => false,
            },
            _ => false,
        };
        let cheap_guard = |c: &Expr| cheap(c, float, &mut BUDGET.clone());
        if !matches!(kind, Kind::Num | Kind::Int) || !plain(self, otherwise) {
            return Ok(false);
        }
        if guards.iter().any(|(c, returned)| !cheap_guard(c) || !plain(self, returned)) {
            return Ok(false);
        }
        let mut chosen = self.returned_value(otherwise, kind);
        for (c, returned) in guards.into_iter().rev() {
            let cond = self.lower_cond(c)?;
            let value = self.returned_value(returned, kind);
            chosen = self.fb.ins().select(cond, value, chosen);
        }
        self.set(slot, chosen);
        self.fb.ins().jump(target, &[]);
        self.terminated = true;
        Ok(true)
    }

    fn returned_value(&mut self, e: &Expr, kind: Kind) -> Value {
        match e {
            Expr::Ident(name) => self.get(self.vars[name]),
            Expr::Num(n) if kind == Kind::Int => self.int_const(*n as i64),
            Expr::Num(n) => self.fb.ins().f64const(*n),
            _ => unreachable!("a returned value in a chain of returns is a name or a number"),
        }
    }

    fn arm(&mut self, arm: &[(&str, &Expr)], name: &str) -> Result<Value, String> {
        match arm.iter().find(|(n, _)| *n == name) {
            Some((_, e)) => {
                let (v, k) = self.lower_expr(e)?;
                self.coerce(v, k, self.kind_of(name))
            }
            None => Ok(self.get(self.vars[name])),
        }
    }
}

fn picked_extreme(source: &str) -> Result<Option<Extreme>, String> {
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let [Stmt::IfElse(cond, then, Some(els))] = program.as_slice() else { return Err(format!("{source} is not one if with an else")) };
    Ok(extreme_of_if(cond, then, els).map(|(extreme, ..)| extreme))
}

fn picks(source: &str, wanted: Extreme, what: &str) -> Result<(), String> {
    let got = picked_extreme(source);
    match got == Ok(Some(wanted)) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(Some({wanted:?}))")),
    }
}

const UNSIGNED_LEAST: &str = "if (a >= 0 && b < 0) { r = a } else { if (a < 0 && b >= 0) { r = b } else { if (a < b) { r = a } else { r = b } } }";

#[sapling::seed(extreme_of_if)]
fn a_tree_of_ifs_picking_the_unsigned_least_of_two_names_is_found() -> Result<(), String> {
    picks(UNSIGNED_LEAST, Extreme::UnsignedLeast, "the two sign tests, then a < b")
}

#[sapling::breaks(a_tree_of_ifs_picking_the_unsigned_least_of_two_names_is_found)]
fn a_tree_picking_the_wrong_name_for_one_ordering_is_not() -> Result<(), String> {
    picks(&UNSIGNED_LEAST.replacen("{ r = b }", "{ r = a }", 1), Extreme::UnsignedLeast, "a negative a against a non-negative b picks a")
}

#[sapling::seed(extreme_of_if)]
fn a_literal_zero_picked_against_a_name_is_an_operand() -> Result<(), String> {
    picks("if (0 > b) { r = 0 } else { r = b }", Extreme::SignedMost, "imax(0, b) inlined")
}

#[sapling::breaks(a_literal_zero_picked_against_a_name_is_an_operand)]
fn a_literal_other_than_zero_is_not() -> Result<(), String> {
    picks("if (1 > b) { r = 1 } else { r = b }", Extreme::SignedMost, "imax(1, b) inlined")
}

fn negations(bound: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn none() {{\n    for k in range(0, 1) {{\n        return k\n    }}\n    return 0\n}}\nfn constrain(d) {{\n    let v = {bound}\n    if (d < 0) {{ return 0 - v }}\n    return v\n}}\nfn total(xs, n) {{\n    if (n < 0) {{ return none() }}\n    let s = 0\n    let i = 0\n    while (i < n) {{\n        s = s + constrain(xs[i])\n        i = i + 1\n    }}\n    return s\n}}\nfn caller(n) {{\n    return total([n, 0 - n, n + 1, 0 - 2], n)\n}}\ncaller(4)"
    );
    Ok(crate::decomposer::lower::integer_clif_of("total", &source)?.matches(" ineg").count())
}

fn negated_in_each_copy(bound: &str, what: &str) -> Result<(), String> {
    let got = negations(bound);
    match got == Ok(2) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} negations, wanted Ok(2), a select between v and its negation in each copy of the loop")),
    }
}

#[sapling::seed(sign_chosen)]
fn a_value_or_its_negation_chosen_by_a_sign_is_one_select_where_the_negation_cannot_overflow() -> Result<(), String> {
    negated_in_each_copy("abs(d) % 16", "v = abs(d) % 16, never below 0")
}

#[sapling::breaks(a_value_or_its_negation_chosen_by_a_sign_is_one_select_where_the_negation_cannot_overflow)]
fn a_value_whose_negation_may_overflow_keeps_its_branch() -> Result<(), String> {
    negated_in_each_copy("d", "v = d, an element nothing bounds")
}
