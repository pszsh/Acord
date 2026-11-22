use std::collections::HashSet;

use acord_core::interp::{Expr, Op, Stmt};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{InstBuilder, Value};

use super::arrays::{is_array, is_buffer, whole_product, written_in_body, Access, Reach};
use super::bounds::{reads, rising_step};
use super::{holds_loop, unrolled_size, unrolls_at, Kind, Lower, Width, UNROLLED_PASSES};
use crate::decomposer::interval::literal;

const HOISTED: usize = 16;

#[derive(Clone)]
pub(super) struct Hoist {
    array: String,
    index: Expr,
    counters: Vec<String>,
}

impl Hoist {
    pub(super) fn reads(&self, array: &str, at: &Expr) -> bool {
        self.array == array && format!("{:?}", self.index) == format!("{at:?}")
    }
}

pub(super) struct Hoisted {
    array: String,
    key: String,
    counters: Vec<String>,
    value: (Value, Kind),
}

#[derive(Clone)]
struct Counter {
    name: String,
    values: Vec<i64>,
}

fn unrolled_counter(before: Option<&Stmt>, cond: &Expr, body: &[Stmt]) -> Option<Counter> {
    if matches!(body, [Stmt::PathAssign(..), Stmt::Assign(..)]) {
        return None;
    }
    let Some(Stmt::Let(name, _, start)) = before else { return None };
    let from = literal(start)?;
    let Expr::BinOp(Op::Lt, counter, bound) = cond else { return None };
    if !matches!(&**counter, Expr::Ident(n) if n == name) {
        return None;
    }
    let to = whole_product(bound)?;
    let step = rising_step(name, body).filter(|&s| s >= 1)?;
    let values: Vec<i64> = (from..to).step_by(step as usize).collect();
    let passes = values.len() as i128;
    let unrolled = (1..=UNROLLED_PASSES).contains(&passes) && unrolled_size(body).is_some_and(|n| unrolls_at(passes, n)) && !holds_loop(body);
    unrolled.then(|| Counter { name: name.clone(), values })
}

fn steady(e: &Expr, assigned: &HashSet<&str>, counters: &[Counter]) -> bool {
    match e {
        Expr::Num(_) => true,
        Expr::Ident(name) => !assigned.contains(name.as_str()) || counters.iter().any(|c| c.name == *name),
        Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => steady(a, assigned, counters) && steady(b, assigned, counters),
        Expr::UnaryOp(Op::Neg, a) => steady(a, assigned, counters),
        _ => false,
    }
}

fn substituted(e: &Expr, name: &str, value: i64) -> Expr {
    match e {
        Expr::Ident(n) if n == name => Expr::Num(value as f64),
        Expr::BinOp(op, a, b) => Expr::BinOp(*op, Box::new(substituted(a, name, value)), Box::new(substituted(b, name, value))),
        Expr::Index(a, b) => Expr::Index(Box::new(substituted(a, name, value)), Box::new(substituted(b, name, value))),
        Expr::UnaryOp(op, a) => Expr::UnaryOp(*op, Box::new(substituted(a, name, value))),
        other => other.clone(),
    }
}

fn holds_closure(body: &[Stmt]) -> bool {
    fn in_expr(e: &Expr) -> bool {
        match e {
            Expr::Lambda(_) => true,
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => in_expr(a) || in_expr(b),
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => in_expr(a),
            Expr::Call(_, items) | Expr::Array(items) | Expr::StaticCall(_, _, items) => items.iter().any(in_expr),
            Expr::MethodCall(receiver, _, args) => in_expr(receiver) || args.iter().any(in_expr),
            Expr::Path { args, .. } => args.iter().flatten().any(in_expr),
            Expr::Struct(fields) => fields.iter().any(|(_, v)| in_expr(v)),
            _ => false,
        }
    }
    body.iter().any(|s| match s {
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::ExprStmt(e) | Stmt::Return(e) => in_expr(e),
        Stmt::PathAssign(target, e) => in_expr(target) || in_expr(e),
        Stmt::IfElse(c, then, els) => in_expr(c) || holds_closure(then) || els.as_deref().is_some_and(holds_closure),
        Stmt::While(c, inner) => in_expr(c) || holds_closure(inner),
        Stmt::ForLoop(_, iter, inner) => in_expr(iter) || holds_closure(inner),
        _ => true,
    })
}

fn unrolled_in(body: &[Stmt], out: &mut Vec<Counter>) {
    for (at, s) in body.iter().enumerate() {
        match s {
            Stmt::While(c, inner) => {
                let before = at.checked_sub(1).and_then(|b| body.get(b));
                out.extend(unrolled_counter(before, c, inner));
                unrolled_in(inner, out);
            }
            Stmt::IfElse(_, then, els) => {
                unrolled_in(then, out);
                if let Some(els) = els {
                    unrolled_in(els, out);
                }
            }
            Stmt::ForLoop(_, _, inner) => unrolled_in(inner, out),
            _ => {}
        }
    }
}

pub(super) fn reads_an_element(e: &Expr) -> bool {
    match e {
        Expr::Index(..) => true,
        Expr::BinOp(_, a, b) => reads_an_element(a) || reads_an_element(b),
        Expr::UnaryOp(_, a) => reads_an_element(a),
        _ => false,
    }
}

pub(super) fn per_pass(body: &[Stmt], reaches: Vec<Reach>) -> Vec<Reach> {
    let mut counters = Vec::new();
    unrolled_in(body, &mut counters);
    let mut out = Vec::new();
    for reach in reaches {
        if !reads_an_element(&reach.base) {
            out.push(reach);
            continue;
        }
        let used: Vec<&Counter> = counters.iter().filter(|c| reads(&reach.base, &c.name)).collect();
        let mut expanded = vec![reach];
        for counter in used {
            expanded = expanded
                .iter()
                .flat_map(|r| {
                    counter.values.iter().map(|&v| Reach {
                        array: r.array.clone(),
                        base: substituted(&r.base, &counter.name, v),
                        scale: r.scale.clone(),
                        read: substituted(&r.read, &counter.name, v),
                        computed: substituted(&r.computed, &counter.name, v),
                    })
                })
                .collect();
        }
        out.extend(expanded);
    }
    out
}

pub(super) fn pinned(e: &Expr, exact: &dyn Fn(&str) -> Option<i64>) -> Expr {
    match e {
        Expr::Ident(n) => match exact(n) {
            Some(v) => Expr::Num(v as f64),
            None => e.clone(),
        },
        Expr::BinOp(op, a, b) => Expr::BinOp(*op, Box::new(pinned(a, exact)), Box::new(pinned(b, exact))),
        Expr::UnaryOp(op, a) => Expr::UnaryOp(*op, Box::new(pinned(a, exact))),
        Expr::Index(a, b) => Expr::Index(a.clone(), Box::new(pinned(b, exact))),
        other => other.clone(),
    }
}

struct Hoisting<'a> {
    assigned: &'a HashSet<&'a str>,
    written: HashSet<String>,
    found: Vec<Hoist>,
}

impl Lower<'_, '_> {
    pub(super) fn hoists_in(&self, body: &[Stmt], assigned: &HashSet<&str>) -> Vec<Hoist> {
        if self.width != Width::Narrow || holds_closure(body) {
            return Vec::new();
        }
        let mut written = HashSet::new();
        written_in_body(body, &mut written);
        let mut hoisting = Hoisting { assigned, written, found: Vec::new() };
        self.hoists_through(body, &[], &mut hoisting);
        hoisting.found
    }

    fn hoists_through(&self, body: &[Stmt], counters: &[Counter], hoisting: &mut Hoisting) {
        for (at, s) in body.iter().enumerate() {
            match s {
                Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::ExprStmt(e) | Stmt::Return(e) => self.reads_through(e, counters, hoisting),
                Stmt::PathAssign(target, e) => {
                    if let Expr::Index(_, index) = target {
                        self.reads_through(index, counters, hoisting);
                    }
                    self.reads_through(e, counters, hoisting);
                }
                Stmt::IfElse(c, _, _) => self.reads_through(c, counters, hoisting),
                Stmt::While(c, inner) => {
                    self.reads_through(c, counters, hoisting);
                    let before = at.checked_sub(1).and_then(|b| body.get(b));
                    match unrolled_counter(before, c, inner) {
                        Some(counter) => {
                            let inside: Vec<Counter> = counters.iter().cloned().chain([counter]).collect();
                            self.hoists_through(inner, &inside, hoisting);
                        }
                        None => self.hoists_through(inner, counters, hoisting),
                    }
                }
                Stmt::ForLoop(_, iter, inner) => {
                    self.reads_through(iter, counters, hoisting);
                    self.hoists_through(inner, counters, hoisting);
                }
                _ => {}
            }
        }
    }

    fn reads_through(&self, e: &Expr, counters: &[Counter], hoisting: &mut Hoisting) {
        match e {
            Expr::Index(base, index) => {
                if let Expr::Ident(array) = &**base {
                    self.hoist(array, index, counters, hoisting);
                }
                self.reads_through(base, counters, hoisting);
                self.reads_through(index, counters, hoisting);
            }
            Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                self.reads_through(a, counters, hoisting);
                self.reads_through(b, counters, hoisting);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => self.reads_through(a, counters, hoisting),
            Expr::Call(_, items) | Expr::Array(items) => items.iter().for_each(|x| self.reads_through(x, counters, hoisting)),
            _ => {}
        }
    }

    fn hoist(&self, array: &str, index: &Expr, counters: &[Counter], hoisting: &mut Hoisting) {
        let kind = self.kind_of(array);
        let plain = is_array(kind) && !matches!(kind, Kind::Tuple(_)) && self.element(kind).is_some_and(|e| !is_buffer(e));
        if !plain || hoisting.assigned.contains(array) || hoisting.written.contains(array) || !steady(index, hoisting.assigned, counters) {
            return;
        }
        let used: Vec<&Counter> = counters.iter().filter(|c| reads(index, &c.name)).collect();
        let mut concrete = vec![index.clone()];
        for counter in &used {
            concrete = concrete.iter().flat_map(|e| counter.values.iter().map(|&v| substituted(e, &counter.name, v))).collect();
        }
        let names: Vec<String> = used.iter().map(|c| c.name.clone()).collect();
        for index in concrete {
            let key = format!("{index:?}");
            if hoisting.found.iter().any(|h| h.array == array && format!("{:?}", h.index) == key) {
                continue;
            }
            if hoisting.found.len() >= HOISTED {
                return;
            }
            hoisting.found.push(Hoist { array: array.to_string(), index, counters: names.clone() });
        }
    }

    pub(super) fn hoists_checked(&mut self, hoists: Vec<Hoist>, checks: &mut Vec<Value>) -> Result<Vec<Hoist>, String> {
        let mut kept = Vec::new();
        for hoist in hoists {
            if self.covered(&hoist.array, &hoist.index) {
                kept.push(hoist);
                continue;
            }
            if !self.interval_of(&hoist.index).fits() {
                continue;
            }
            self.array_var(&hoist.array)?;
            let (at, kind) = self.lower_expr(&hoist.index)?;
            if kind != Kind::Int {
                continue;
            }
            let len = self.get(self.spans[hoist.array.as_str()].len);
            checks.push(self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, at, 0));
            checks.push(self.fb.ins().icmp(IntCC::SignedLessThan, at, len));
            kept.push(hoist);
        }
        Ok(kept)
    }

    pub(super) fn load_hoisted(&mut self, hoists: Vec<Hoist>) -> Result<(), String> {
        for hoist in hoists {
            let kind = self.kind_of(&hoist.array);
            let elem = self.element(kind).ok_or_else(|| format!("'{}' is not an array", hoist.array))?;
            self.array_var(&hoist.array)?;
            let data = self.get(self.spans[hoist.array.as_str()].data);
            let (at, _) = self.lower_expr(&hoist.index)?;
            let access = self.access(&hoist.array, &hoist.index);
            if let Access::Unknown(class) = access {
                self.leave_for_two_slots(class);
            }
            let loaded = match access {
                Access::Raw => self.load_element(data, at, kind),
                _ => self.read_element(Some(&hoist.array), data, at, kind),
            };
            if access == Access::Raw {
                self.tagged.insert(loaded);
            }
            let value = (loaded, elem);
            self.hoisted.push(Hoisted { array: hoist.array, key: format!("{:?}", hoist.index), counters: hoist.counters, value });
        }
        Ok(())
    }

    pub(super) fn hoisted_read(&self, base: &Expr, index: &Expr) -> Option<(Value, Kind)> {
        let Expr::Ident(array) = base else { return None };
        self.hoisted.iter().rev().find_map(|h| {
            if h.array != *array {
                return None;
            }
            let mut concrete = index.clone();
            for counter in h.counters.iter().filter(|c| reads(index, c)) {
                let known = self.interval_of(&Expr::Ident(counter.clone()));
                let (Some(least), Some(most)) = (known.least, known.most) else { return None };
                if least != most {
                    return None;
                }
                concrete = substituted(&concrete, counter, least);
            }
            (format!("{concrete:?}") == h.key).then_some(h.value)
        })
    }
}

fn exits_in_taps(written: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn taps(hor, ptrs, n) {{\n    let s = 0\n    let i = 0\n    while (i < n) {{\n        let k = 0\n        while (k < 3) {{\n            s = s + hor[ptrs[k] + i]\n            k = k + 1\n        }}\n{written}        i = i + 1\n    }}\n    return s\n}}\nfn caller(n) {{\n    return taps(map(range(0, 40), |j| j), [0, 10, 20], n)\n}}\ncaller(5)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let start = text.find("== taps<").ok_or("no taps in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for taps")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}

fn exits_once_per_overflow(written: &str, what: &str) -> Result<(), String> {
    let got = exits_in_taps(written);
    match got == Ok(7) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} cold exits, wanted Ok(7): the overflow of each pass's sum in both copies of the loop and the read of ptrs where nothing is hoisted")),
    }
}

#[sapling::seed(per_pass)]
fn a_read_past_a_base_the_loop_reads_from_an_array_it_never_writes_is_checked_once_for_each_pass() -> Result<(), String> {
    exits_once_per_overflow("", "hor[ptrs[k] + i] with k unrolled and ptrs never written")
}

#[sapling::breaks(a_read_past_a_base_the_loop_reads_from_an_array_it_never_writes_is_checked_once_for_each_pass)]
fn a_base_read_from_an_array_the_loop_writes_keeps_a_check_at_every_read() -> Result<(), String> {
    exits_once_per_overflow("        ptrs[0] = ptrs[0]\n", "hor[ptrs[k] + i] with ptrs written in the loop")
}
