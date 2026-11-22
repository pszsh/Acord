use std::collections::{HashMap, HashSet};

use acord_core::interp::{typed_higher, Expr, LambdaDef, Op, Stmt, TypedHigher};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::pcc::Fact;
use cranelift_codegen::ir::{types, InstBuilder, MemFlagsData, StackSlot, StackSlotData, StackSlotKind, Type, Value};
use cranelift_frontend::Variable;

use super::bounds::{assigned_names, assigned_once};
use super::{as_resolved, Kind, Lower, Spelling, Width, F64};
use crate::decomposer::arrt::{constant_cell, empty_header, unit, Count, Stored, CAP, DATA, EVERY, HOLDS, LEN, REFS, TUPLE_SLOTS};
use crate::decomposer::callrt::{ARRAY_INDEX_TOO_WIDE, INDEX_NOT_WHOLE, INDEX_OUT_OF_BOUNDS, LENGTH_NOT_PROVED, TEXT_INDEX_TOO_WIDE};
use crate::decomposer::integral::{address, whole_literal, EXACT_INT_LIMIT};
use crate::decomposer::resolve::{array_of, constant_index, is_empty_array, kind_in};
use crate::decomposer::interval::Interval;
use crate::decomposer::ranges::OffsetRun;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Access {
    Plain,
    Raw,
    Unknown(usize),
}

#[derive(Clone, Copy)]
pub(super) struct Span {
    pub data: Variable,
    pub len: Variable,
}

pub(super) struct Borrowed {
    pub data: Value,
    pub len: Value,
    pub kind: Kind,
    temp: Option<String>,
    named: Option<String>,
}

pub(super) fn is_array(kind: Kind) -> bool {
    matches!(kind, Kind::NumArray | Kind::IntArray(_) | Kind::StrArray | Kind::BoolArray | Kind::Array(_) | Kind::Tuple(_))
}

pub(super) fn stored_in(array: Kind) -> Stored {
    match array {
        Kind::IntArray(stored) => stored,
        _ => Stored::I64,
    }
}

fn number_of(e: &Expr) -> Option<f64> {
    match e {
        Expr::Num(n) => Some(*n),
        Expr::UnaryOp(Op::Neg, a) => number_of(a).map(|n| -n),
        _ => None,
    }
}

fn constant_numbers(xs: &[Expr]) -> Option<Vec<f64>> {
    match xs.is_empty() {
        true => None,
        false => xs.iter().map(number_of).collect(),
    }
}

pub(super) fn made_kind(want: Option<Kind>, made: Kind) -> Kind {
    match (want, made) {
        (Some(wanted @ Kind::IntArray(_)), Kind::IntArray(_)) => wanted,
        _ => made,
    }
}

pub(super) fn is_buffer(kind: Kind) -> bool {
    is_array(kind) || kind == Kind::Str
}

pub(super) fn slot_type(elem: Kind) -> Type {
    super::cl_type(elem)
}

pub(super) fn is_hidden(name: &str) -> bool {
    name.starts_with("tmp$") || name.starts_with("held$") || name.starts_with("made$")
}

pub(super) fn made_name(items: &Expr) -> String {
    format!("made${}", address(items))
}

fn temp_name(e: &Expr) -> String {
    format!("tmp${}", address(e))
}

pub(super) fn holder_name(e: &Expr) -> String {
    format!("held${}", address(e))
}

const FRAME_BYTES: i64 = 2048;
const REDUCTIONS: &[&str] = &["sum", "avg", "min", "max", "len", "count"];

fn is_range(e: &Expr) -> bool {
    matches!(e, Expr::Range(_, _)) || matches!(e, Expr::Call(name, args) if name == "range" && args.len() == 2)
}

fn hidden_in_expr(e: &Expr, arrays: &dyn Fn(&Expr) -> bool, out: &mut Vec<String>) {
    let borrowed = |inner: &Expr, out: &mut Vec<String>| {
        if !matches!(inner, Expr::Ident(_)) && arrays(inner) {
            out.push(temp_name(inner));
        }
    };
    match e {
        Expr::Index(base, index) => {
            borrowed(base, out);
            hidden_in_expr(base, arrays, out);
            hidden_in_expr(index, arrays, out);
        }
        Expr::Call(name, args) => {
            if let Some((_, def)) = typed_higher(name, args) {
                borrowed(&args[0], out);
                out.push(made_name(&args[0]));
                hidden_in_body(&def.body, arrays, out);
            } else {
                args.iter()
                    .filter(|a| REDUCTIONS.contains(&name.as_str()) || !element_of_named(a))
                    .for_each(|a| borrowed(a, out));
            }
            args.iter().for_each(|a| hidden_in_expr(a, arrays, out));
        }
        Expr::Path { args: Some(args), .. } => {
            for a in args {
                borrowed(a, out);
                hidden_in_expr(a, arrays, out);
            }
        }
        Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            hidden_in_expr(a, arrays, out);
            hidden_in_expr(b, arrays, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => hidden_in_expr(a, arrays, out),
        Expr::Array(xs) => xs.iter().for_each(|x| hidden_in_expr(x, arrays, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| hidden_in_expr(v, arrays, out)),
        _ => {}
    }
}

pub(super) fn indexed_by(body: &[Stmt], counter: &str, out: &mut Vec<String>) {
    fn in_expr(e: &Expr, counter: &str, out: &mut Vec<String>) {
        if let Expr::Index(base, at) = e
            && let (Expr::Ident(array), Expr::Ident(index)) = (&**base, &**at)
            && index == counter
        {
            out.push(array.clone());
        }
        match e {
            Expr::Index(a, b) | Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                in_expr(a, counter, out);
                in_expr(b, counter, out);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => in_expr(a, counter, out),
            Expr::Call(_, args) | Expr::Array(args) => args.iter().for_each(|a| in_expr(a, counter, out)),
            _ => {}
        }
    }
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => in_expr(e, counter, out),
            Stmt::PathAssign(target, e) => {
                in_expr(target, counter, out);
                in_expr(e, counter, out);
            }
            Stmt::While(c, b) => {
                in_expr(c, counter, out);
                indexed_by(b, counter, out);
            }
            Stmt::IfElse(c, t, e) => {
                in_expr(c, counter, out);
                indexed_by(t, counter, out);
                if let Some(e) = e {
                    indexed_by(e, counter, out);
                }
            }
            Stmt::ForLoop(_, iter, b) => {
                in_expr(iter, counter, out);
                indexed_by(b, counter, out);
            }
            _ => {}
        }
    }
}

fn terms(e: &Expr, positive: bool, times: i64, defs: &HashMap<String, Expr>, open: &mut Vec<String>, out: &mut Vec<(bool, Expr)>) {
    let multiple = |a: &Expr, b: &Expr| match (a, b) {
        (Expr::Num(k), other) | (other, Expr::Num(k)) if whole_literal(*k) && *k != 0.0 => Some((*k as i64, other.clone())),
        _ => None,
    };
    match e {
        Expr::BinOp(Op::Add, a, b) => {
            terms(a, positive, times, defs, open, out);
            terms(b, positive, times, defs, open, out);
        }
        Expr::BinOp(Op::Sub, a, b) => {
            terms(a, positive, times, defs, open, out);
            terms(b, !positive, times, defs, open, out);
        }
        Expr::BinOp(Op::Mul, a, b)
            if let Some((k, other)) = multiple(a, b)
                && let Some(times) = times.checked_mul(k.abs()).filter(|t| (*t as f64) < EXACT_INT_LIMIT) =>
        {
            terms(&other, positive == (k > 0), times, defs, open, out)
        }
        Expr::Ident(n) if !open.contains(n) && let Some(def) = defs.get(n) => {
            open.push(n.clone());
            terms(def, positive, times, defs, open, out);
            open.pop();
        }
        other if times == 1 => out.push((positive, other.clone())),
        other => out.push((positive, Expr::BinOp(Op::Mul, Box::new(Expr::Num(times as f64)), Box::new(other.clone())))),
    }
}

pub(super) fn split(at: &Expr, defs: &HashMap<String, Expr>) -> Vec<(bool, Expr)> {
    let mut found = Vec::new();
    terms(at, true, 1, defs, &mut Vec::new(), &mut found);
    found
}

pub(super) fn summed<'e>(found: impl Iterator<Item = &'e (bool, Expr)>) -> Option<Expr> {
    found.fold(None, |base, (positive, e)| {
        let e = Box::new(e.clone());
        Some(match (base, positive) {
            (None, true) => *e,
            (None, false) => Expr::BinOp(Op::Sub, Box::new(Expr::Num(0.0)), e),
            (Some(b), true) => Expr::BinOp(Op::Add, Box::new(b), e),
            (Some(b), false) => Expr::BinOp(Op::Sub, Box::new(b), e),
        })
    })
}

pub(super) fn normal(e: &Expr, defs: &HashMap<String, Expr>) -> String {
    format!("{:?}", summed(split(e, defs).iter()).unwrap_or(Expr::Num(0.0)))
}

fn only_stride(found: &[(bool, Expr)], counter: &str) -> Option<Option<Option<Expr>>> {
    let mut counted = found.iter().filter_map(|(positive, e)| stride(e, counter).map(|scale| (*positive, scale)));
    match (counted.next(), counted.next()) {
        (None, _) => Some(None),
        (Some((true, scale)), None) => Some(Some(scale)),
        _ => None,
    }
}

pub(super) fn counted_base(at: &Expr, counter: &str, defs: &HashMap<String, Expr>) -> Option<(Expr, Option<Expr>)> {
    let found = split(at, defs);
    let scale = only_stride(&found, counter)??;
    let base = summed(found.iter().filter(|(_, e)| stride(e, counter).is_none()));
    match (base, scale) {
        (Some(base), scale) => Some((base, scale)),
        (None, Some(scale)) => Some((Expr::Num(0.0), Some(scale))),
        (None, None) => None,
    }
}

pub(super) fn box_form(at: &Expr, counters: &[String], defs: &HashMap<String, Expr>) -> Option<(Expr, Vec<Option<Expr>>)> {
    let found = split(at, defs);
    let mentions = |e: &Expr| {
        let mut names = Vec::new();
        names_in(e, &mut names);
        names.iter().any(|n| counters.contains(n))
    };
    let mut scales = Vec::new();
    for counter in counters {
        let scale = match only_stride(&found, counter)? {
            None => Some(Expr::Num(0.0)),
            Some(scale) => scale,
        };
        if scale.as_ref().is_some_and(mentions) {
            return None;
        }
        scales.push(scale);
    }
    let rest: Vec<&(bool, Expr)> = found.iter().filter(|(_, e)| counters.iter().all(|c| stride(e, c).is_none())).collect();
    if rest.iter().any(|(_, e)| mentions(e)) {
        return None;
    }
    Some((summed(rest.into_iter()).unwrap_or(Expr::Num(0.0)), scales))
}

fn product_factors<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
    match e {
        Expr::BinOp(Op::Mul, a, b) => {
            product_factors(a, out);
            product_factors(b, out);
        }
        other => out.push(other),
    }
}

fn stride(e: &Expr, counter: &str) -> Option<Option<Expr>> {
    let mut factors = Vec::new();
    product_factors(e, &mut factors);
    let at = factors.iter().position(|f| matches!(f, Expr::Ident(c) if c == counter))?;
    factors.remove(at);
    let steady = factors.iter().all(|f| {
        let mut names = Vec::new();
        names_in(f, &mut names);
        !names.iter().any(|n| n == counter)
    });
    steady.then(|| factors.into_iter().cloned().reduce(|a, b| Expr::BinOp(Op::Mul, Box::new(a), Box::new(b))))
}

pub(super) fn reaches_in(body: &[Stmt], out: &mut Vec<(String, Expr)>) {
    fn in_expr(e: &Expr, out: &mut Vec<(String, Expr)>) {
        if let Expr::Index(root, at) = e
            && let Expr::Ident(array) = &**root
        {
            out.push((array.clone(), (**at).clone()));
        }
        match e {
            Expr::Index(a, b) | Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                in_expr(a, out);
                in_expr(b, out);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => in_expr(a, out),
            Expr::Call(_, args) | Expr::Array(args) => args.iter().for_each(|a| in_expr(a, out)),
            _ => {}
        }
    }
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => in_expr(e, out),
            Stmt::PathAssign(target, e) => {
                in_expr(target, out);
                in_expr(e, out);
            }
            Stmt::IfElse(c, t, e) => {
                in_expr(c, out);
                reaches_in(t, out);
                if let Some(e) = e {
                    reaches_in(e, out);
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone)]
pub struct Reach {
    pub(super) array: String,
    pub(super) base: Expr,
    pub(super) scale: Option<Expr>,
    pub(super) read: Expr,
    pub(super) computed: Expr,
}

#[derive(Clone, Copy, PartialEq)]
enum Taken {
    AtEntry,
    InBody,
}

#[derive(Clone, Copy)]
pub(super) enum Indexed {
    Array,
    Text,
}

impl Indexed {
    fn too_wide(self) -> i64 {
        match self {
            Indexed::Array => ARRAY_INDEX_TOO_WIDE,
            Indexed::Text => TEXT_INDEX_TOO_WIDE,
        }
    }
}

pub(super) struct Affine {
    pub(super) constant: i64,
    pub(super) factors: Vec<(String, Expr, i64)>,
}

impl Affine {
    pub(super) fn coefficient(&self, key: &str) -> i64 {
        self.factors.iter().find(|(k, _, _)| k == key).map_or(0, |(_, _, c)| *c)
    }

    fn add(&mut self, e: &Expr, times: i64) -> Option<()> {
        if let Some(k) = whole_product(e) {
            self.constant = self.constant.checked_add(k.checked_mul(times)?)?;
            return Some(());
        }
        match e {
            Expr::BinOp(Op::Add, a, b) => {
                self.add(a, times)?;
                self.add(b, times)
            }
            Expr::BinOp(Op::Sub, a, b) => {
                self.add(a, times)?;
                self.add(b, times.checked_neg()?)
            }
            Expr::UnaryOp(Op::Neg, a) => self.add(a, times.checked_neg()?),
            Expr::BinOp(Op::Mul, a, b) => match (whole_product(a), whole_product(b)) {
                (Some(k), _) => self.add(b, times.checked_mul(k)?),
                (_, Some(k)) => self.add(a, times.checked_mul(k)?),
                _ => self.factor(e, times),
            },
            _ => self.factor(e, times),
        }
    }

    fn factor(&mut self, e: &Expr, times: i64) -> Option<()> {
        let key = format!("{e:?}");
        match self.factors.iter_mut().find(|(k, _, _)| *k == key) {
            Some((_, _, c)) => *c = c.checked_add(times)?,
            None => self.factors.push((key, e.clone(), times)),
        }
        Some(())
    }

    fn varying(spanned: &[&Affine]) -> usize {
        let same = |values: Vec<i64>| values.iter().all(|&v| v == values[0]);
        let mut keys: Vec<&str> = spanned.iter().flat_map(|f| f.factors.iter().map(|(k, _, _)| k.as_str())).collect();
        keys.sort_unstable();
        keys.dedup();
        let factors = keys.iter().filter(|&&k| !same(spanned.iter().map(|f| f.coefficient(k)).collect())).count();
        factors + usize::from(!same(spanned.iter().map(|f| f.constant).collect()))
    }
}

pub(super) fn affine(e: &Expr) -> Option<Affine> {
    let mut form = Affine { constant: 0, factors: Vec::new() };
    form.add(e, 1)?;
    form.factors.retain(|(_, _, c)| *c != 0);
    let exact = |n: i64| (n.unsigned_abs() as f64) < EXACT_INT_LIMIT;
    (exact(form.constant) && form.factors.iter().all(|(_, _, c)| exact(*c))).then_some(form)
}

pub(super) fn exact_spans(forms: &[Affine]) -> Vec<Vec<usize>> {
    let mut spans: Vec<Vec<usize>> = Vec::new();
    for (i, form) in forms.iter().enumerate() {
        let joins = |span: &Vec<usize>| {
            let spanned: Vec<&Affine> = span.iter().map(|&j| &forms[j]).chain([form]).collect();
            Affine::varying(&spanned) <= 1
        };
        match spans.iter().position(joins) {
            Some(at) => spans[at].push(i),
            None => spans.push(vec![i]),
        }
    }
    spans
}

pub(super) fn whole_product(e: &Expr) -> Option<i64> {
    match e {
        Expr::Num(n) if whole_literal(*n) => Some(*n as i64),
        Expr::BinOp(Op::Mul, a, b) => whole_product(a)?.checked_mul(whole_product(b)?),
        _ => None,
    }
}

pub(super) fn offset_by(body: &[Stmt], counter: &str, defs: &HashMap<String, Expr>, out: &mut Vec<Reach>) {
    fn in_expr(e: &Expr, counter: &str, defs: &HashMap<String, Expr>, out: &mut Vec<Reach>) {
        if let Expr::Index(root, at) = e
            && let Expr::Ident(array) = &**root
            && let Some((base, scale)) = counted_base(at, counter, defs)
        {
            out.push(Reach { array: array.clone(), base, scale, read: (**at).clone(), computed: seen_through(at, defs, &mut Vec::new()) });
        }
        match e {
            Expr::Index(a, b) | Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                in_expr(a, counter, defs, out);
                in_expr(b, counter, defs, out);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => in_expr(a, counter, defs, out),
            Expr::Call(_, args) | Expr::Array(args) => args.iter().for_each(|a| in_expr(a, counter, defs, out)),
            _ => {}
        }
    }
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => in_expr(e, counter, defs, out),
            Stmt::PathAssign(target, e) => {
                in_expr(target, counter, defs, out);
                in_expr(e, counter, defs, out);
            }
            Stmt::While(c, b) => {
                in_expr(c, counter, defs, out);
                offset_by(b, counter, defs, out);
            }
            Stmt::IfElse(c, t, e) => {
                in_expr(c, counter, defs, out);
                offset_by(t, counter, defs, out);
                if let Some(e) = e {
                    offset_by(e, counter, defs, out);
                }
            }
            Stmt::ForLoop(_, iter, b) => {
                in_expr(iter, counter, defs, out);
                offset_by(b, counter, defs, out);
            }
            _ => {}
        }
    }
}

pub(super) fn unbranched_accesses<'e>(body: &'e [Stmt], out: &mut Vec<(&'e str, &'e Expr)>) {
    fn in_expr<'e>(e: &'e Expr, out: &mut Vec<(&'e str, &'e Expr)>) {
        if let Expr::Index(root, at) = e
            && let Expr::Ident(array) = &**root
        {
            out.push((array, at));
        }
        match e {
            Expr::BinOp(Op::And | Op::Or, a, _) => in_expr(a, out),
            Expr::Index(a, b) | Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                in_expr(a, out);
                in_expr(b, out);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => in_expr(a, out),
            Expr::Call(_, args) | Expr::Array(args) => args.iter().for_each(|a| in_expr(a, out)),
            _ => {}
        }
    }
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => in_expr(e, out),
            Stmt::PathAssign(target, e) => {
                in_expr(target, out);
                in_expr(e, out);
            }
            Stmt::While(c, b) | Stmt::ForLoop(_, c, b) => {
                in_expr(c, out);
                unbranched_accesses(b, out);
            }
            Stmt::IfElse(c, _, _) => in_expr(c, out),
            _ => {}
        }
    }
}

pub(super) fn arrays_read(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Index(root, _) => match &**root {
            Expr::Ident(array) => out.push(array.clone()),
            other => arrays_read(other, out),
        },
        Expr::BinOp(_, a, b) => {
            arrays_read(a, out);
            arrays_read(b, out);
        }
        Expr::UnaryOp(_, a) => arrays_read(a, out),
        Expr::Call(_, args) => args.iter().for_each(|a| arrays_read(a, out)),
        _ => {}
    }
}

pub(super) fn spread_key(index: &Expr) -> usize {
    index as *const Expr as usize
}

pub(super) fn seen_through(e: &Expr, defs: &HashMap<String, Expr>, open: &mut Vec<String>) -> Expr {
    match e {
        Expr::Ident(n) if !open.contains(n) && let Some(def) = defs.get(n) => {
            open.push(n.clone());
            let seen = seen_through(def, defs, open);
            open.pop();
            seen
        }
        Expr::BinOp(op, a, b) => Expr::BinOp(*op, Box::new(seen_through(a, defs, open)), Box::new(seen_through(b, defs, open))),
        Expr::UnaryOp(op, a) => Expr::UnaryOp(*op, Box::new(seen_through(a, defs, open))),
        Expr::Index(a, b) => Expr::Index(Box::new(seen_through(a, defs, open)), Box::new(seen_through(b, defs, open))),
        Expr::Call(name, args) => Expr::Call(name.clone(), args.iter().map(|a| seen_through(a, defs, open)).collect()),
        other => other.clone(),
    }
}

pub(super) fn names_in(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Ident(n) => out.push(n.clone()),
        Expr::BinOp(_, a, b) => {
            names_in(a, out);
            names_in(b, out);
        }
        Expr::UnaryOp(_, a) => names_in(a, out),
        Expr::Call(_, args) => args.iter().for_each(|a| names_in(a, out)),
        _ => {}
    }
}

fn element_of_named(e: &Expr) -> bool {
    matches!(e, Expr::Index(base, _) if matches!(&**base, Expr::Ident(_)))
}

pub(super) fn hidden_in_body(body: &[Stmt], arrays: &dyn Fn(&Expr) -> bool, out: &mut Vec<String>) {
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => hidden_in_expr(e, arrays, out),
            Stmt::PathAssign(target, e) => {
                hidden_in_expr(target, arrays, out);
                hidden_in_expr(e, arrays, out);
            }
            Stmt::While(c, b) => {
                hidden_in_expr(c, arrays, out);
                hidden_in_body(b, arrays, out);
            }
            Stmt::IfElse(c, t, e) => {
                hidden_in_expr(c, arrays, out);
                hidden_in_body(t, arrays, out);
                if let Some(e) = e {
                    hidden_in_body(e, arrays, out);
                }
            }
            Stmt::ForLoop(_, iter, b) => {
                if !is_range(iter) {
                    out.push(holder_name(iter));
                }
                hidden_in_expr(iter, arrays, out);
                hidden_in_body(b, arrays, out);
            }
            _ => {}
        }
    }
}

pub(crate) type Lending = HashMap<String, Vec<bool>>;

fn consumed_in_expr(e: &Expr, lent: bool, writes: bool, lending: &Lending, out: &mut HashSet<String>) {
    match e {
        Expr::Ident(n) => {
            if !lent {
                out.insert(n.clone());
            }
        }
        Expr::Index(base, index) => {
            consumed_in_expr(base, true, writes, lending, out);
            consumed_in_expr(index, false, writes, lending, out);
        }
        Expr::Call(name, args) => {
            if let Some((_, def)) = typed_higher(name, args) {
                consumed_in_expr(&args[0], true, writes, lending, out);
                args[1..args.len() - 1].iter().for_each(|a| consumed_in_expr(a, false, writes, lending, out));
                consumed_in_body(&def.body, writes, lending, out);
            } else {
                let reduces = REDUCTIONS.contains(&name.as_str()) && args.len() == 1;
                let kept = lending.get(name.as_str());
                for (at, a) in args.iter().enumerate() {
                    let lends = reduces || kept.is_some_and(|kept| kept.get(at) == Some(&false));
                    consumed_in_expr(a, lends, writes, lending, out);
                }
            }
        }
        Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| consumed_in_expr(a, true, writes, lending, out)),
        Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            consumed_in_expr(a, false, writes, lending, out);
            consumed_in_expr(b, false, writes, lending, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => consumed_in_expr(a, false, writes, lending, out),
        Expr::Array(xs) => xs.iter().for_each(|x| consumed_in_expr(x, false, writes, lending, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| consumed_in_expr(v, false, writes, lending, out)),
        Expr::Lambda(def) => consumed_in_body(&def.body, writes, lending, out),
        _ => {}
    }
}

fn consumed_in_body(body: &[Stmt], writes: bool, lending: &Lending, out: &mut HashSet<String>) {
    for s in body {
        match s {
            Stmt::PathAssign(Expr::Index(root, at), e) => {
                if writes && let Expr::Ident(n) = &**root {
                    out.insert(n.clone());
                }
                consumed_in_expr(at, false, writes, lending, out);
                consumed_in_expr(e, false, writes, lending, out);
            }
            Stmt::Let(n, _, e) | Stmt::Assign(n, e) => {
                out.insert(n.clone());
                consumed_in_expr(e, false, writes, lending, out);
            }
            Stmt::Return(e) | Stmt::ExprStmt(e) => consumed_in_expr(e, false, writes, lending, out),
            Stmt::While(c, b) => {
                consumed_in_expr(c, false, writes, lending, out);
                consumed_in_body(b, writes, lending, out);
            }
            Stmt::IfElse(c, t, e) => {
                consumed_in_expr(c, false, writes, lending, out);
                consumed_in_body(t, writes, lending, out);
                if let Some(e) = e {
                    consumed_in_body(e, writes, lending, out);
                }
            }
            Stmt::ForLoop(v, iter, b) => {
                out.insert(v.clone());
                consumed_in_expr(iter, true, writes, lending, out);
                consumed_in_body(b, writes, lending, out);
            }
            _ => {}
        }
    }
}

pub(crate) fn lending(fns: &[(&str, &[String], &[Stmt])]) -> Lending {
    let mut kept: Lending = fns.iter().map(|(name, params, _)| (name.to_string(), vec![false; params.len()])).collect();
    loop {
        let next: Lending = fns
            .iter()
            .map(|(name, params, body)| {
                let mut consumed = HashSet::new();
                consumed_in_body(body, true, &kept, &mut consumed);
                (name.to_string(), params.iter().map(|p| consumed.contains(p)).collect())
            })
            .collect();
        if next == kept {
            return kept;
        }
        kept = next;
    }
}

pub(super) fn shared_in_body(body: &[Stmt]) -> HashSet<String> {
    let mut shared = HashSet::new();
    consumed_in_body(body, false, &Lending::new(), &mut shared);
    shared
}

pub(super) fn written_in_body(body: &[Stmt], out: &mut HashSet<String>) {
    for s in body {
        match s {
            Stmt::PathAssign(Expr::Index(root, _), _) => {
                if let Expr::Ident(n) = &**root {
                    out.insert(n.clone());
                }
            }
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => written_in_body(b, out),
            Stmt::IfElse(_, t, e) => {
                written_in_body(t, out);
                if let Some(e) = e {
                    written_in_body(e, out);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn lent_params(params: &[String], kinds: &[Kind], body: &[Stmt], lending: &Lending) -> Vec<bool> {
    let mut consumed = HashSet::new();
    consumed_in_body(body, true, lending, &mut consumed);
    params.iter().zip(kinds).map(|(p, &k)| is_buffer(k) && !consumed.contains(p)).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Reads {
    Counted,
    Passed,
}

fn occurrences(e: &Expr, name: &str, reads: Reads) -> usize {
    let of = |e: &Expr| occurrences(e, name, reads);
    match e {
        Expr::Ident(n) => usize::from(n == name),
        Expr::Index(base, at) if reads == Reads::Passed && matches!(&**base, Expr::Ident(n) if n == name) => of(at),
        Expr::Index(a, b) | Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => of(a) + of(b),
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => of(a),
        Expr::Call(_, args) | Expr::Array(args) => args.iter().map(of).sum(),
        Expr::Path { args: Some(args), .. } => args.iter().map(of).sum(),
        Expr::Struct(fields) => fields.iter().map(|(_, v)| of(v)).sum(),
        Expr::Lambda(def) => usize::from(mentions(def, name)),
        _ => 0,
    }
}

fn mentions(def: &LambdaDef, name: &str) -> bool {
    crate::decomposer::dynlower::mentioned_names(&def.body).contains(name)
}

pub(super) fn movable(statement_root: &Expr, candidates: &[&str], typed: &HashSet<String>) -> HashSet<String> {
    let direct: Vec<&str> = match statement_root {
        Expr::Ident(n) => vec![n.as_str()],
        Expr::BinOp(Op::Add, a, b) => [a, b].iter().filter_map(|side| if let Expr::Ident(n) = &***side { Some(n.as_str()) } else { None }).collect(),
        Expr::Call(_, args) => args.iter().filter_map(|a| if let Expr::Ident(n) = a { Some(n.as_str()) } else { None }).collect(),
        _ => Vec::new(),
    };
    let reads = match statement_root {
        Expr::Call(callee, _) if typed.contains(callee) => Reads::Passed,
        _ => Reads::Counted,
    };
    candidates
        .iter()
        .filter(|name| direct.contains(name) && occurrences(statement_root, name, reads) == 1)
        .map(|name| name.to_string())
        .collect()
}

impl Lower<'_, '_> {
    pub(super) fn declare_arrays(&mut self, params: &[String], body: &[Stmt]) -> Result<(), String> {
        let assigned = assigned_names(body);
        self.steady = params.iter().filter(|p| self.kind_of(p) == Kind::Str && self.own_lent.contains(p.as_str()) && !assigned.contains(p.as_str())).cloned().collect();
        let once = assigned_once(body);
        self.texts = body
            .iter()
            .filter_map(|s| match s {
                Stmt::Let(name, None, Expr::Str(text)) if once.contains(name.as_str()) && !params.contains(name) => {
                    Some((name.clone(), text.clone()))
                }
                _ => None,
            })
            .collect();
        let mut names: Vec<String> = self.var_kinds.iter().filter(|(_, k)| is_buffer(**k)).map(|(n, _)| n.clone()).collect();
        let kinds = self.resolved_kinds();
        let arrays = |e: &Expr| kind_in(e, &kinds, self.fn_ret, self.layouts).is_none_or(is_buffer);
        hidden_in_body(body, &arrays, &mut names);
        names.sort();
        names.dedup();
        for name in names {
            let data = self.fb.declare_var(types::I64);
            let len = self.fb.declare_var(types::I64);
            self.spans.insert(name.clone(), Span { data, len });
            if params.contains(&name) {
                let held = self.get(self.vars[&name]);
                match self.result {
                    Some(_) => self.refresh_unset(&name, held)?,
                    None => self.refresh(&name, held, Taken::AtEntry)?,
                }
                self.assigned.insert(name);
                continue;
            }
            let var = self.fb.declare_var(types::I64);
            self.vars.insert(name.clone(), var);
            self.clear_array(&name);
        }
        Ok(())
    }

    fn refresh(&mut self, name: &str, handle: Value, taken: Taken) -> Result<(), String> {
        let Some(&len) = self.known.lengths.get(&handle) else {
            let rooted = is_array(self.kind_of(name)) && self.proved_length(name).is_none();
            let flags = if rooted { MemFlagsData::trusted().with_checked() } else { MemFlagsData::trusted() };
            let len = self.fb.ins().load(types::I64, flags, handle, LEN);
            self.keep_span(name, handle, len);
            if rooted {
                self.rooted.insert(name.to_string());
            }
            return self.length_as_proved(name, len, taken);
        };
        self.keep_span(name, handle, len);
        if is_array(self.kind_of(name)) {
            self.rooted.insert(name.to_string());
        }
        Ok(())
    }

    fn length_as_proved(&mut self, name: &str, len: Value, taken: Taken) -> Result<(), String> {
        let Some(k) = self.proved_length(name).filter(|_| self.ranges.passed_in_class(self.fn_name, name)) else { return Ok(()) };
        let proved = self.fb.ins().iconst(types::I64, k);
        let same = self.fb.ins().icmp(IntCC::Equal, len, proved);
        self.length_guarded(same, len, proved, taken)
    }

    fn length_guarded(&mut self, ok: Value, len: Value, proved: Value, taken: Taken) -> Result<(), String> {
        if taken == Taken::InBody || self.frame_births.is_empty() {
            let (found, wanted) = (self.fb.ins().fcvt_from_sint(F64, len), self.fb.ins().fcvt_from_sint(F64, proved));
            self.guard(ok, LENGTH_NOT_PROVED, found, wanted);
            return Ok(());
        }
        let (fail, cont) = (self.fb.create_block(), self.fb.create_block());
        self.fb.set_cold_block(fail);
        self.fb.ins().brif(ok, cont, &[], fail, &[]);
        self.fb.switch_to_block(fail);
        self.fb.seal_block(fail);
        let (found, wanted) = (self.fb.ins().fcvt_from_sint(F64, len), self.fb.ins().fcvt_from_sint(F64, proved));
        self.fail_in_place(LENGTH_NOT_PROVED, found, wanted)?;
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
        Ok(())
    }

    fn refresh_unset(&mut self, name: &str, handle: Value) -> Result<(), String> {
        let unset = self.fb.ins().icmp_imm_s(IntCC::Equal, handle, 0);
        let empty = self.fb.ins().iconst(types::I64, empty_header());
        let readable = self.fb.ins().select(unset, empty, handle);
        let len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), readable, LEN);
        self.keep_span(name, handle, len);
        let Some(k) = self.proved_length(name).filter(|_| self.ranges.passed_in_class(self.fn_name, name)) else { return Ok(()) };
        let proved = self.fb.ins().iconst(types::I64, k);
        let same = self.fb.ins().icmp(IntCC::Equal, len, proved);
        let ok = self.fb.ins().bor(unset, same);
        self.length_guarded(ok, len, proved, Taken::AtEntry)
    }

    fn keep_span(&mut self, name: &str, handle: Value, len: Value) {
        let span = self.spans[name];
        let len = match self.proved_length(name) {
            Some(k) => self.fb.ins().iconst(types::I64, k),
            None => len,
        };
        let data = self.fb.ins().iadd_imm_s(handle, DATA as i64);
        self.set(span.data, data);
        self.set(span.len, len);
        self.rooted.remove(name);
    }

    pub(super) fn clear_array(&mut self, name: &str) {
        self.unique.remove(name);
        self.rooted.remove(name);
        let span = self.spans[name];
        let past_header = self.fb.ins().iconst(types::I64, DATA as i64);
        let zero = self.fb.ins().iconst(types::I64, 0);
        self.set(span.data, past_header);
        self.set(span.len, zero);
    }

    pub(super) fn handle(&mut self, name: &str) -> Value {
        let data = self.get(self.spans[name].data);
        self.fb.ins().iadd_imm_s(data, -(DATA as i64))
    }

    pub(super) fn put_array(&mut self, name: &str, handle: Value) -> Result<(), String> {
        self.refresh(name, handle, Taken::InBody)?;
        self.assigned.insert(name.to_string());
        self.unique.remove(name);
        Ok(())
    }

    fn put_fresh(&mut self, name: &str, handle: Value) -> Result<(), String> {
        self.put_array(name, handle)?;
        self.unique.insert(name.to_string());
        Ok(())
    }

    fn is_fresh(&self, e: &Expr) -> bool {
        match e {
            Expr::Array(xs) => constant_numbers(xs).is_none(),
            Expr::Call(name, _) => {
                !self.typed.contains(name) && matches!(name.as_str(), "push" | "range" | "map" | "filter")
            }
            _ => false,
        }
    }

    pub(super) fn make_unique(&mut self, name: &str) -> Result<(), String> {
        if self.unique.contains(name) {
            return Ok(());
        }
        let held = self.handle(name);
        let refs = self.fb.ins().load(types::I64, MemFlagsData::trusted(), held, REFS);
        let shared = self.fb.ins().icmp_imm_s(IntCC::NotEqual, refs, 1);
        let copy = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.set_cold_block(copy);
        self.fb.ins().brif(shared, copy, &[], after, &[]);
        self.fb.switch_to_block(copy);
        self.fb.seal_block(copy);
        let kind = self.kind_of(name);
        let own = self.copied_array(kind, held);
        let len = self.get(self.spans[name].len);
        self.known.lengths.insert(own, len);
        self.put_array(name, own)?;
        self.fb.ins().jump(after, &[]);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.unique.insert(name.to_string());
        Ok(())
    }

    pub(super) fn element(&self, kind: Kind) -> Option<Kind> {
        self.layouts.borrow().element(kind)
    }

    pub(super) fn write_element(&mut self, name: &str, index: &Expr, value: &Expr) -> Result<(), String> {
        let kind = self.kind_of(name);
        let elem = self.element(kind).ok_or_else(|| format!("'{name}' is not an array"))?;
        match self.access(name, index) {
            Access::Unknown(class) => self.leave_for_two_slots(class),
            Access::Plain if self.raw_fields(name).is_some() => self.keep_in_offset_run(name, index)?,
            _ => {}
        }
        let v = match self.unsigned_field(name, index) {
            true => {
                let v = self.lower_unsigned(value)?;
                self.unsigned_slot(v, kind, self.named_class(name))?
            }
            false => {
                let (v, k) = self.owned_array(value)?;
                if k == Kind::Int {
                    self.keep_in_field_range(name, index, value, v);
                }
                self.slot_in(v, k, kind, self.named_class(name))?
            }
        };
        self.array_var(name)?;
        let len = self.get(self.spans[name].len);
        let at = self.position(name, index, len)?;
        self.count_from_base(name, index, at)?;
        self.make_unique(name)?;
        let data = self.get(self.spans[name].data);
        if is_buffer(elem) {
            let old = self.load_element(data, at, kind);
            self.release(old);
        }
        self.store_element(data, at, v, kind);
        Ok(())
    }

    pub(super) fn holding(&self, kind: Kind, slots: &[Kind]) -> Result<u64, String> {
        match kind {
            Kind::Tuple(_) => slots.iter().enumerate().filter(|(_, k)| is_buffer(**k)).try_fold(0u64, |mask, (at, _)| match at < TUPLE_SLOTS {
                true => Ok(mask | 1 << at),
                false => Err("a tuple holding a string past its fifty-eighth place is not lowered".to_string()),
            }),
            Kind::IntArray(stored) => Ok(stored.holds()),
            _ => Ok(match self.element(kind).is_some_and(is_buffer) {
                true => EVERY,
                false => 0,
            }),
        }
    }

    pub(super) fn unique_through(&mut self, body: &[Stmt]) -> Result<HashSet<String>, String> {
        let shared = shared_in_body(body);
        let mut written = HashSet::new();
        written_in_body(body, &mut written);
        let mut hoisted: Vec<String> = written
            .into_iter()
            .filter(|n| !shared.contains(n) && self.assigned.contains(n) && self.spans.contains_key(n))
            .collect();
        hoisted.sort();
        for name in hoisted {
            self.make_unique(&name)?;
        }
        Ok(self.unique.iter().filter(|n| !shared.contains(*n)).cloned().collect())
    }

    pub(super) fn retain(&mut self, handle: Value) {
        let refs = self.fb.ins().load(types::I64, MemFlagsData::trusted(), handle, REFS);
        let more = self.fb.ins().iadd_imm_s(refs, 1);
        self.fb.ins().store(MemFlagsData::trusted(), more, handle, REFS);
    }

    pub(super) fn release(&mut self, handle: Value) {
        let _ = self.call_rt("acord_arr_release", &[handle]);
    }

    pub(super) fn frame_held(&mut self, name: &str, held: Value) -> Value {
        let Some(slot) = self.frame_slot(name) else { return held };
        let at = self.fb.ins().stack_addr(self.ptr_type, slot, 0);
        let mine = self.fb.ins().icmp(IntCC::Equal, held, at);
        let (copy, after) = (self.fb.create_block(), self.fb.create_block());
        let out = self.fb.append_block_param(after, self.ptr_type);
        self.fb.ins().brif(mine, copy, &[], after, &[held.into()]);
        self.fb.switch_to_block(copy);
        self.fb.seal_block(copy);
        let kind = self.kind_of(name);
        let copied = self.copied_array(kind, held);
        self.fb.ins().jump(after, &[copied.into()]);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        out
    }

    pub(super) fn released_unless_frame(&mut self, name: &str, held: Value) -> Value {
        self.unless_frame(name, held)
    }

    pub(super) fn find_frames(&mut self, params: &[String], body: &[Stmt]) {
        self.multiplied = super::multiplied_arrays(body);
        let classes = super::frames::frame_classes(params, body);
        let plain = |l: &Self, name: &str| {
            let kind = l.kind_of(name);
            is_array(kind) && !matches!(kind, Kind::Tuple(_)) && l.element(kind).is_some_and(|e| !is_buffer(e))
        };
        let kept: HashSet<usize> = classes.births.keys().filter(|name| plain(self, name)).map(|name| classes.class_of[name]).collect();
        self.frame_births = classes.births.into_iter().filter(|(name, _)| kept.contains(&classes.class_of[name])).collect();
        self.frame_class = classes.class_of.into_iter().filter(|(_, class)| kept.contains(class)).collect();
        let unpinned: HashSet<usize> = self.frame_class.iter().filter(|(name, _)| !super::pinned_everywhere(body, name)).map(|(_, &class)| class).collect();
        self.pinned_frames = self.frame_class.iter().filter(|(_, class)| !unpinned.contains(class)).map(|(name, _)| name.clone()).collect();
        let fixed: Vec<(String, i64)> = self.frame_births.iter().filter_map(|(name, born)| Some((name.clone(), born.count()?))).collect();
        for (name, count) in fixed {
            if !self.frame_fits(&name, count) {
                self.forget_frame(&name);
                continue;
            }
            self.make_frame_slot(&name, count);
        }
    }

    fn frame_fits(&self, name: &str, count: i64) -> bool {
        count * stored_in(self.kind_of(name)).bytes() as i64 <= FRAME_BYTES
    }

    fn forget_frame(&mut self, name: &str) {
        let class = self.frame_class[name];
        self.frame_births.remove(name);
        self.frame_class.retain(|_, c| *c != class);
    }

    fn make_frame_slot(&mut self, name: &str, count: i64) -> StackSlot {
        let class = self.frame_class[name];
        if let Some(&slot) = self.frame_slots.get(&class) {
            return slot;
        }
        let bytes = stored_in(self.kind_of(name)).bytes() as i64;
        let size = (DATA as i64 + count * bytes + 7) & !7;
        let slot = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size as u32, 4));
        self.frame_slots.insert(class, slot);
        slot
    }

    pub(super) fn frame_slot(&self, name: &str) -> Option<StackSlot> {
        self.frame_slots.get(self.frame_class.get(name)?).copied()
    }

    fn frame_count(&self, name: &str) -> Option<i64> {
        let born = self.frame_births.get(name)?;
        let count = match born.count() {
            Some(count) => count,
            None => self.one_value(&born.to)? - self.one_value(&born.from)?,
        };
        (count >= 0 && self.frame_fits(name, count)).then_some(count)
    }

    pub(super) fn frame_block(&mut self, name: &str, count: i64) -> Value {
        let slot = self.make_frame_slot(name, count);
        let kind = self.kind_of(name);
        let size = self.fb.func.sized_stack_slots[slot].size as i32;
        let holds = self.holding(kind, &[]).expect("a frame block holds plain elements");
        let words = [(REFS, 1), (LEN, count), (CAP, count), (HOLDS, holds as i64)];
        for (at, value) in words {
            let v = self.fb.ins().iconst(types::I64, value);
            self.fb.ins().stack_store(types::I64, v, slot, at);
        }
        let zero = self.fb.ins().iconst(types::I64, 0);
        for at in (DATA..size).step_by(8) {
            self.fb.ins().stack_store(types::I64, zero, slot, at);
        }
        let handle = self.fb.ins().stack_addr(self.ptr_type, slot, 0);
        let len = self.fb.ins().iconst(types::I64, count);
        self.known.lengths.insert(handle, len);
        handle
    }

    fn unless_frame(&mut self, name: &str, handle: Value) -> Value {
        let Some(slot) = self.frame_slot(name) else { return handle };
        let at = self.fb.ins().stack_addr(self.ptr_type, slot, 0);
        let mine = self.fb.ins().icmp(IntCC::Equal, handle, at);
        let none = self.fb.ins().iconst(self.ptr_type, 0);
        self.fb.ins().select(mine, none, handle)
    }

    fn release_held(&mut self, handle: Value) {
        let held = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().brif(handle, held, &[], after, &[]);
        self.fb.switch_to_block(held);
        self.fb.seal_block(held);
        self.release(handle);
        self.fb.ins().jump(after, &[]);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
    }

    pub(super) fn release_all(&mut self) {
        let mut names: Vec<String> = self.spans.keys().filter(|n| !self.own_lent.contains(*n)).cloned().collect();
        names.sort();
        let handles: Vec<Value> = names
            .iter()
            .map(|name| {
                let held = self.handle(name);
                self.unless_frame(name, held)
            })
            .collect();
        self.release_many(&handles);
    }

    pub(super) fn temp_handles(&mut self) -> Vec<Value> {
        let mut names: Vec<String> = self.spans.keys().filter(|n| is_hidden(n) && !n.starts_with("held$")).cloned().collect();
        names.sort();
        names.iter().map(|name| self.handle(name)).collect()
    }

    pub(super) fn release_many(&mut self, handles: &[Value]) {
        let Some((&first, rest)) = handles.split_first() else { return };
        let any = rest.iter().fold(first, |acc, &h| self.fb.ins().bor(acc, h));
        let (held, after) = (self.fb.create_block(), self.fb.create_block());
        self.fb.ins().brif(any, held, &[], after, &[]);
        self.fb.switch_to_block(held);
        self.fb.seal_block(held);
        self.release_each(handles);
        self.fb.ins().jump(after, &[]);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
    }

    fn release_each(&mut self, handles: &[Value]) {
        match handles {
            [] => {}
            [one] => self.release(*one),
            many => {
                let size = (many.len() * 8) as u32;
                let slot = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3));
                for (i, &h) in many.iter().enumerate() {
                    self.fb.ins().stack_store(self.ptr_type, h, slot, (i * 8) as i32);
                }
                let at = self.fb.ins().stack_addr(self.ptr_type, slot, 0);
                let count = self.fb.ins().iconst(types::I64, many.len() as i64);
                let _ = self.call_rt("acord_arr_release_many", &[at, count]);
            }
        }
    }

    pub(super) fn array_var(&mut self, name: &str) -> Result<Value, String> {
        if !self.assigned.contains(name) {
            return Err(format!("the array '{name}' may be read before it is assigned"));
        }
        Ok(self.handle(name))
    }

    pub(super) fn owned_array_as(&mut self, e: &Expr, want: Kind, class: Option<usize>) -> Result<(Value, Kind), String> {
        if self.width == Width::Float || !matches!(want, Kind::IntArray(_)) {
            return self.owned_array(e);
        }
        let Expr::Call(name, args) = e else {
            return match e {
                Expr::Array(xs) => self.lower_array_lit(xs, Some(want), class),
                _ => self.owned_array(e),
            };
        };
        if self.typed.contains(name) {
            return self.owned_array(e);
        }
        match (name.as_str(), args.as_slice(), typed_higher(name, args)) {
            ("range", [from, to], _) => self.range_of(from, to, Some(want)),
            ("push", [items, value], _) => self.push_onto(items, value, Some(want)),
            (_, _, Some((higher @ (TypedHigher::Map | TypedHigher::Filter), def))) => {
                self.lower_higher(higher, def, args, Some(want), class)
            }
            _ => self.owned_array(e),
        }
    }

    pub(super) fn owned_array(&mut self, e: &Expr) -> Result<(Value, Kind), String> {
        if let Expr::Ident(name) = e
            && is_buffer(self.kind_of(name))
        {
            let held = self.array_var(name)?;
            if self.moving.remove(name) {
                self.clear_array(name);
                self.assigned.remove(name);
            } else {
                self.retain(held);
                self.unique.remove(name);
            }
            return Ok((held, self.kind_of(name)));
        }
        self.lower_expr(e)
    }

    pub(super) fn borrow_array(&mut self, e: &Expr) -> Result<Borrowed, String> {
        if let Expr::Ident(name) = e
            && is_buffer(self.kind_of(name))
        {
            self.array_var(name)?;
            let span = self.spans[name];
            let (data, len) = (self.get(span.data), self.get(span.len));
            return Ok(Borrowed { data, len, kind: self.kind_of(name), temp: None, named: Some(name.clone()) });
        }
        let (handle, kind) = self.lower_expr(e)?;
        self.borrow_lowered(e, handle, kind)
    }

    pub(super) fn borrow_lowered(&mut self, e: &Expr, handle: Value, kind: Kind) -> Result<Borrowed, String> {
        if !is_buffer(kind) {
            return Err(format!("{kind:?} is not an array"));
        }
        let temp = temp_name(e);
        if !self.spans.contains_key(&temp) {
            return Err(format!("the array at {temp} has no place to be held"));
        }
        self.hidden.insert(temp.clone(), kind);
        self.put_array(&temp, handle)?;
        let span = self.spans[&temp];
        let (data, len) = (self.get(span.data), self.get(span.len));
        Ok(Borrowed { data, len, kind, temp: Some(temp), named: None })
    }

    pub(super) fn bind_array(&mut self, name: &str, e: &Expr) -> Result<(), String> {
        if let Some(count) = self.frame_count(name) {
            let old = self.handle(name);
            let old = self.unless_frame(name, old);
            self.release_held(old);
            let handle = self.frame_block(name, count);
            self.put_fresh(name, handle)?;
            return Ok(());
        }
        let mut moved = false;
        let (handle, kind) = match is_empty_array(e) {
            true => {
                let kind = self.kind_of(name);
                (self.empty_of(kind), kind)
            }
            false => {
                self.moving = movable(e, &[name], self.typed);
                let offered = self.moving.contains(name);
                let owned = self.owned_array_as(e, self.kind_of(name), self.named_class(name));
                moved = offered && !self.moving.contains(name);
                self.moving.clear();
                owned?
            }
        };
        let handle = self.fit_array(handle, kind, self.kind_of(name))?;
        if !moved {
            let old = self.handle(name);
            let old = self.unless_frame(name, old);
            self.release_held(old);
        }
        match self.is_fresh(e) {
            true => self.put_fresh(name, handle),
            false => self.put_array(name, handle),
        }
    }

    pub(super) fn handle_of(&mut self, borrowed: &Borrowed) -> Value {
        self.fb.ins().iadd_imm_s(borrowed.data, -(DATA as i64))
    }

    pub(super) fn give_back(&mut self, borrowed: Borrowed) {
        if let Some(temp) = borrowed.temp {
            let held = self.handle(&temp);
            self.release(held);
            self.clear_array(&temp);
            self.assigned.remove(&temp);
        }
    }

    pub(super) fn proved_length(&self, array: &str) -> Option<i64> {
        match self.width {
            Width::Float => None,
            Width::Narrow | Width::Wide => self.ranges.length(self.fn_name, array),
        }
    }

    fn within_length(&self, array: &str, index: &Expr) -> bool {
        let Some(length) = self.proved_length(array) else { return false };
        let at = self.interval_of(index);
        at.least.is_some_and(|k| k >= 0) && at.most.is_some_and(|k| k < length)
    }

    pub(super) fn covered(&self, array: &str, index: &Expr) -> bool {
        self.offset_for(array, index).is_some()
            || self.spreads.contains(&spread_key(index))
            || self.within_length(array, index)
            || matches!(index, Expr::Ident(i) if self.unchecked.contains(&(array.to_string(), i.clone())))
    }

    fn offset_for(&self, array: &str, index: &Expr) -> Option<(Value, Option<Value>, String, bool)> {
        self.offset_matching(array, index).or_else(|| {
            let exact = |name: &str| {
                let at = self.interval_of(&Expr::Ident(name.to_string()));
                at.least.zip(at.most).filter(|(least, most)| least == most).map(|(least, _)| least)
            };
            let pinned = super::hoist::pinned(index, &exact);
            (format!("{pinned:?}") != format!("{index:?}")).then(|| self.offset_matching(array, &pinned)).flatten()
        })
    }

    fn offset_matching(&self, array: &str, index: &Expr) -> Option<(Value, Option<Value>, String, bool)> {
        let read = format!("{index:?}");
        self.offsets.iter().find_map(|o| {
            let found = counted_base(index, &o.counter, if o.boxed { &self.held } else { &self.inlined });
            let same = found.is_some_and(|(b, s)| format!("{b:?}") == o.base && s.map(|s| format!("{s:?}")) == o.scale.as_ref().map(|(s, _)| s.clone()));
            (o.array == array && o.read == read && same).then(|| (o.value, o.scale.as_ref().map(|(_, v)| *v), o.counter.clone(), o.row))
        })
    }

    pub(super) fn counted_reach(&mut self, array: &str, index: &Expr, counter: &str) -> Option<Value> {
        match self.offset_for(array, index) {
            Some((base, None, of, _)) if of == counter => Some(base),
            Some(_) => None,
            None => (matches!(index, Expr::Ident(i) if i == counter) && self.unchecked.contains(&(array.to_string(), counter.to_string())))
                .then(|| self.fb.ins().iconst(types::I64, 0)),
        }
    }

    pub(super) fn element_bytes(&self, array: Kind) -> i64 {
        stored_in(array).bytes() as i64
    }

    pub(super) fn position(&mut self, array: &str, index: &Expr, len: Value) -> Result<Value, String> {
        let (at, provable) = self.place(array, index, len)?;
        if provable && self.rooted.contains(array) {
            self.checked_at.insert(at);
        }
        Ok(at)
    }

    fn place(&mut self, array: &str, index: &Expr, len: Value) -> Result<(Value, bool), String> {
        if let Some(&at) = self.placed.get(&spread_key(index)) {
            return Ok((at, true));
        }
        if let Some((base, scale, counter, row)) = self.offset_for(array, index) {
            let (v, k) = self.lower_expr(&Expr::Ident(counter))?;
            let step = match k {
                Kind::Int => v,
                _ => self.fb.ins().fcvt_to_sint_sat(types::I64, v),
            };
            let step = match scale {
                Some(scale) => self.fb.ins().imul(step, scale),
                None => step,
            };
            let at = self.fb.ins().iadd(base, step);
            if row && k == Kind::Int {
                self.counted.insert(at, (base, step));
            }
            return Ok((at, true));
        }
        let spread = self.spreads.contains(&spread_key(index));
        if spread || self.within_length(array, index) {
            let (v, k) = self.lower_expr(index)?;
            let provable = spread || matches!(index, Expr::Num(_));
            return match (k, self.width) {
                (Kind::Int, Width::Wide) => Ok((self.fb.ins().ireduce(types::I64, v), provable)),
                (Kind::Int, _) => {
                    if let Some((a, b)) = self.summands_of(v) {
                        self.counted.insert(v, if b.as_u32() < a.as_u32() { (b, a) } else { (a, b) });
                    }
                    Ok((v, provable))
                }
                _ => Ok((self.check_index(index, v, k, len, Indexed::Array)?, false)),
            };
        }
        let Expr::Ident(counter) = index else {
            return Ok((self.index_into(index, len, Indexed::Array)?, false));
        };
        if !self.unchecked.contains(&(array.to_string(), counter.clone())) {
            return Ok((self.index_into(index, len, Indexed::Array)?, false));
        }
        let (v, k) = self.lower_expr(index)?;
        Ok(match k {
            Kind::Int => (v, true),
            _ => (self.fb.ins().fcvt_to_sint_sat(types::I64, v), true),
        })
    }

    pub(super) fn index_within(&mut self, index: &Expr, len: i64, indexed: Indexed) -> Result<Value, String> {
        let bounds = self.interval_of(index);
        if bounds.least.is_some_and(|k| k >= 0) && bounds.most.is_some_and(|k| k < len) {
            let (v, k) = self.lower_expr(index)?;
            return match (k, self.width) {
                (Kind::Int, Width::Wide) => Ok(self.fb.ins().ireduce(types::I64, v)),
                (Kind::Int, _) => Ok(v),
                (Kind::Num, _) => Ok(self.whole_slot(index, v, INDEX_NOT_WHOLE)),
                (other, _) => Err(format!("an index of {other:?} is not lowered")),
            };
        }
        let count = self.fb.ins().iconst(types::I64, len);
        self.index_into(index, count, indexed)
    }

    pub(super) fn index_into(&mut self, index: &Expr, len: Value, indexed: Indexed) -> Result<Value, String> {
        if let Some((a, b)) = self.unproved_sum(index) {
            return self.index_past_name(index, a, b, len, indexed);
        }
        let (v, k) = self.lower_expr(index)?;
        if let Some(&at) = self.known.positions.get(&(v, len)) {
            return Ok(at);
        }
        let at = self.check_index(index, v, k, len, indexed)?;
        self.known.positions.insert((v, len), at);
        Ok(at)
    }

    fn whole_name(&self, e: &Expr) -> bool {
        matches!(e, Expr::Ident(name) if self.vars.contains_key(name) && self.kind_of(name) == Kind::Int)
    }

    fn unproved_sum<'e>(&self, index: &'e Expr) -> Option<(&'e Expr, &'e Expr)> {
        let Expr::BinOp(Op::Add, a, b) = index else { return None };
        let parts = self.whole_name(a) && crate::decomposer::interval::literal(b).is_some();
        (parts && self.width == Width::Narrow && !self.fits(Op::Add, a, b)).then_some((&**a, &**b))
    }

    fn index_past_name(&mut self, index: &Expr, a: &Expr, b: &Expr, len: Value, indexed: Indexed) -> Result<Value, String> {
        let (base, _) = self.lower_expr(a)?;
        let (by, _) = self.lower_expr(b)?;
        let sum = self.fb.ins().iadd(base, by);
        if let Some(&at) = self.known.positions.get(&(sum, len)) {
            return Ok(at);
        }
        let inside = self.fb.ins().icmp(IntCC::UnsignedLessThan, sum, len);
        let (outside, found) = (self.fb.create_block(), self.fb.create_block());
        let at = self.fb.append_block_param(found, types::I64);
        self.fb.set_cold_block(outside);
        self.fb.ins().brif(inside, found, &[sum.into()], outside, &[]);
        self.fb.switch_to_block(outside);
        self.fb.seal_block(outside);
        let (_, past) = self.fb.ins().sadd_overflow(base, by);
        self.overflow(past);
        let counted = self.check_index(index, sum, Kind::Int, len, indexed)?;
        self.fb.ins().jump(found, &[counted.into()]);
        self.fb.switch_to_block(found);
        self.fb.seal_block(found);
        self.known.positions.insert((sum, len), at);
        Ok(at)
    }

    fn check_index(&mut self, index: &Expr, v: Value, k: Kind, len: Value, indexed: Indexed) -> Result<Value, String> {
        let i = match (k, self.width) {
            (Kind::Int, Width::Wide) => {
                let narrow = self.fb.ins().ireduce(types::I64, v);
                let back = self.fb.ins().sextend(types::I128, narrow);
                let fits = self.fb.ins().icmp(IntCC::Equal, back, v);
                let none = self.f64c(0.0);
                self.guard(fits, indexed.too_wide(), none, none);
                narrow
            }
            (Kind::Int, _) => v,
            (Kind::Num, _) => self.whole_slot(index, v, INDEX_NOT_WHOLE),
            (other, _) => return Err(format!("an index of {other:?} is not lowered")),
        };
        let inside = self.fb.ins().icmp(IntCC::UnsignedLessThan, i, len);
        if self.nonnegative(index) {
            self.guard_index(inside, i, len);
            return Ok(i);
        }
        let from_end = self.fb.create_block();
        let found = self.fb.create_block();
        let at = self.fb.append_block_param(found, types::I64);
        self.fb.set_cold_block(from_end);
        self.fb.ins().brif(inside, found, &[i.into()], from_end, &[]);
        self.fb.switch_to_block(from_end);
        self.fb.seal_block(from_end);
        let counted = self.fb.ins().iadd(len, i);
        let negative = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, i, 0);
        let reaches = self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, counted, 0);
        let inside = self.fb.ins().band(negative, reaches);
        self.guard_index(inside, i, len);
        self.fb.ins().jump(found, &[counted.into()]);
        self.fb.switch_to_block(found);
        self.fb.seal_block(found);
        Ok(at)
    }

    fn guard_index(&mut self, inside: Value, i: Value, len: Value) {
        let shown = self.fb.ins().fcvt_from_sint(F64, i);
        let count = self.fb.ins().fcvt_from_sint(F64, len);
        self.guard(inside, INDEX_OUT_OF_BOUNDS, shown, count);
    }

    fn element_address(&mut self, data: Value, at: Value, stored: Stored) -> Value {
        let shift = stored.bytes().trailing_zeros() as i64;
        let scaled = |l: &mut Self, v: Value| match shift {
            0 => v,
            _ => l.fb.ins().ishl_imm_u(v, shift),
        };
        if let Some(&(base, step)) = self.counted.get(&at) {
            let from = scaled(self, base);
            let row = self.fb.ins().iadd(data, from);
            let along = scaled(self, step);
            return self.fb.ins().iadd(row, along);
        }
        let offset = scaled(self, at);
        self.fb.ins().iadd(data, offset)
    }

    pub(super) fn elements_in_32_bits(&self, name: &str) -> Option<usize> {
        match (self.width, self.kind_of(name)) {
            (Width::Narrow, Kind::IntArray(Stored::I64)) if self.multiplied.contains(name) && !self.held_in_32_bits(name) => {
                self.ranges.element_guard(self.fn_name)
            }
            _ => None,
        }
    }

    fn held_in_32_bits(&self, name: &str) -> bool {
        let held = self.ranges.held(self.fn_name, name);
        held.least.is_some_and(|k| k >= i64::from(i32::MIN)) && held.most.is_some_and(|k| k <= i64::from(i32::MAX))
    }

    pub(super) fn read_element(&mut self, name: Option<&str>, data: Value, at: Value, array: Kind) -> Value {
        let value = self.load_element(data, at, array);
        if let Some(guard) = name.and_then(|name| self.elements_in_32_bits(name)) {
            let low = self.fb.ins().ireduce(types::I32, value);
            let back = self.fb.ins().sextend(types::I64, low);
            let outside = self.fb.ins().icmp(IntCC::NotEqual, value, back);
            self.outside_offset_run(outside, guard);
        }
        value
    }

    pub(super) fn load_element(&mut self, data: Value, at: Value, array: Kind) -> Value {
        let elem = self.element(array).expect("an array names its element");
        let stored = stored_in(array);
        let addr = self.element_address(data, at, stored);
        let flags = self.access_flags(at);
        let raw = match stored {
            Stored::U8 => self.fb.ins().uload8(types::I64, flags, addr, 0),
            Stored::I8 => self.fb.ins().sload8(types::I64, flags, addr, 0),
            Stored::U16 => self.fb.ins().uload16(types::I64, flags, addr, 0),
            Stored::I16 => self.fb.ins().sload16(types::I64, flags, addr, 0),
            Stored::U32 => self.fb.ins().uload32(flags, addr, 0),
            Stored::I32 => self.fb.ins().sload32(flags, addr, 0),
            Stored::I64 => self.fb.ins().load(slot_type(elem), flags, addr, 0),
            Stored::I128 => return self.two_slot_element(addr),
        };
        match (elem, self.width) {
            (Kind::Int, Width::Wide) => self.fb.ins().sextend(types::I128, raw),
            _ => raw,
        }
    }

    fn two_slot_element(&mut self, addr: Value) -> Value {
        let v = self.fb.ins().load(types::I128, MemFlagsData::trusted(), addr, 0);
        if self.width == Width::Wide {
            return v;
        }
        let (narrow, high) = self.fb.ins().isplit(v);
        let sign = self.fb.ins().sshr_imm_s(narrow, 63);
        let past = self.fb.ins().icmp(IntCC::NotEqual, high, sign);
        self.overflow(past);
        narrow
    }

    fn put(&mut self, addr: Value, offset: i32, value: Value, stored: Stored, flags: MemFlagsData) {
        let flags = match stored {
            Stored::I128 => MemFlagsData::trusted(),
            _ => flags,
        };
        let value = match (stored, self.fb.func.dfg.value_type(value)) {
            (Stored::I128, types::I64) => self.fb.ins().sextend(types::I128, value),
            _ => value,
        };
        match stored.bytes() {
            1 => self.fb.ins().istore8(flags, value, addr, offset),
            2 => self.fb.ins().istore16(flags, value, addr, offset),
            4 => self.fb.ins().istore32(flags, value, addr, offset),
            _ => self.fb.ins().store(flags, value, addr, offset),
        };
    }

    pub(super) fn slot_in(&mut self, v: Value, k: Kind, array: Kind, class: Option<usize>) -> Result<Value, String> {
        let elem = self.element(array).ok_or_else(|| format!("{array:?} is not an array"))?;
        match (array, k, self.width) {
            (Kind::IntArray(Stored::I128), Kind::Int, _) => Ok(v),
            (Kind::IntArray(Stored::I64), Kind::Int, Width::Wide) => {
                let narrow = self.fb.ins().ireduce(types::I64, v);
                let back = self.fb.ins().sextend(types::I128, narrow);
                let past = self.fb.ins().icmp(IntCC::NotEqual, back, v);
                match class.filter(|&class| !self.ranges.needs_two_slots(class)) {
                    Some(class) => self.overflow_into_two_slots(past, class),
                    None => self.overflow(past),
                }
                Ok(narrow)
            }
            _ => self.slot_for(v, k, elem),
        }
    }

    pub(super) fn named_class(&self, name: &str) -> Option<usize> {
        self.ranges.class(self.fn_name, name)
    }

    pub(super) fn slot_for(&mut self, v: Value, k: Kind, elem: Kind) -> Result<Value, String> {
        match (k, elem) {
            (Kind::Int, Kind::Num) => Ok(self.float_of(v)),
            (Kind::Int, Kind::Int) if self.width == Width::Wide => {
                let narrow = self.fb.ins().ireduce(types::I64, v);
                let back = self.fb.ins().sextend(types::I128, narrow);
                let past = self.fb.ins().icmp(IntCC::NotEqual, back, v);
                self.overflow(past);
                Ok(narrow)
            }
            (k, elem) if k == elem => Ok(v),
            (k, elem) => Err(format!("a {k:?} value is not stored as a {elem:?} element")),
        }
    }

    pub(super) fn fit_array(&mut self, v: Value, from: Kind, to: Kind) -> Result<Value, String> {
        match (from, to) {
            (from, to) if from == to => Ok(v),
            (Kind::IntArray(_), Kind::NumArray) => Ok(self.call_rt("acord_arr_floats", &[v])),
            (from, to) => Err(format!("an array of {from:?} meets an array of {to:?}")),
        }
    }

    pub(super) fn store_element(&mut self, data: Value, at: Value, value: Value, array: Kind) {
        let stored = stored_in(array);
        let addr = self.element_address(data, at, stored);
        let flags = self.store_flags(array, self.access_flags(at));
        self.put(addr, 0, value, stored, flags);
    }

    fn store_flags(&self, array: Kind, proved: MemFlagsData) -> MemFlagsData {
        match self.element(array) {
            Some(Kind::Str) => MemFlagsData::trusted(),
            _ => proved,
        }
    }

    pub(super) fn fill_elements(&mut self, from: Value, count: Value, value: Value, array: Kind) {
        let stored = stored_in(array);
        let bytes = stored.bytes() as i64;
        let word = self.word_of(value, bytes);
        let span = self.fb.ins().imul_imm_s(count, bytes);
        let end = self.fb.ins().iadd(from, span);
        let whole = self.fb.ins().band_imm_s(span, -8);
        let words_end = self.fb.ins().iadd(from, whole);
        let rest = self.each_place(from, words_end, 8, |l, at| {
            l.fb.ins().store(MemFlagsData::new().with_notrap(), word, at, 0);
        });
        self.each_place(rest, end, bytes, |l, at| l.put(at, 0, value, stored, MemFlagsData::trusted()));
    }

    pub(super) fn fill_short(&mut self, from: Value, count: i64, value: Value, array: Kind) {
        let stored = stored_in(array);
        let bytes = stored.bytes() as i64;
        let word = self.word_of(value, bytes);
        let words = count * bytes / 8;
        for at in 0..words {
            self.fb.ins().store(MemFlagsData::new().with_notrap().with_checked(), word, from, (at * 8) as i32);
        }
        for at in (words * 8..count * bytes).step_by(bytes as usize) {
            self.put(from, at as i32, value, stored, MemFlagsData::trusted().with_checked());
        }
    }

    pub(super) fn copy_short(&mut self, to: Value, from: Value, bytes: i64) {
        let flags = MemFlagsData::new().with_notrap();
        let mut at = 0;
        for size in [8, 4, 2, 1] {
            while bytes - at >= size {
                let offset = at as i32;
                match size {
                    8 => {
                        let v = self.fb.ins().load(types::I64, flags, from, offset);
                        self.fb.ins().store(flags, v, to, offset);
                    }
                    4 => {
                        let v = self.fb.ins().uload32(flags, from, offset);
                        self.fb.ins().istore32(flags, v, to, offset);
                    }
                    2 => {
                        let v = self.fb.ins().uload16(types::I64, flags, from, offset);
                        self.fb.ins().istore16(flags, v, to, offset);
                    }
                    _ => {
                        let v = self.fb.ins().uload8(types::I64, flags, from, offset);
                        self.fb.ins().istore8(flags, v, to, offset);
                    }
                }
                at += size;
            }
        }
    }

    fn word_of(&mut self, value: Value, bytes: i64) -> Value {
        match (self.fb.func.dfg.value_type(value), bytes) {
            (F64, _) => self.fb.ins().bitcast(types::I64, MemFlagsData::new(), value),
            (_, 8) => value,
            _ => {
                let held = self.fb.ins().band_imm_s(value, (1 << (8 * bytes)) - 1);
                self.fb.ins().imul_imm_s(held, (u64::MAX / ((1 << (8 * bytes)) - 1)) as i64)
            }
        }
    }

    fn each_place(&mut self, from: Value, to: Value, step: i64, mut put: impl FnMut(&mut Self, Value)) -> Value {
        let head = self.fb.create_block();
        let body = self.fb.create_block();
        let after = self.fb.create_block();
        let at = self.fb.append_block_param(head, types::I64);
        let left = self.fb.append_block_param(after, types::I64);
        self.fb.ins().jump(head, &[from.into()]);
        self.fb.switch_to_block(head);
        let more = self.fb.ins().icmp(IntCC::UnsignedLessThan, at, to);
        self.fb.ins().brif(more, body, &[], after, &[at.into()]);
        self.fb.switch_to_block(body);
        self.fb.seal_block(body);
        put(self, at);
        let next = self.fb.ins().iadd_imm_s(at, step);
        self.fb.ins().jump(head, &[next.into()]);
        self.fb.seal_block(head);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        left
    }

    fn store_at(&mut self, handle: Value, place: usize, value: Value, array: Kind) {
        let stored = stored_in(array);
        let flags = self.store_flags(array, MemFlagsData::trusted().with_checked());
        self.put(handle, DATA + (stored.bytes() * place) as i32, value, stored, flags);
    }

    pub(super) fn element_of(&mut self, borrowed: Borrowed, index: &Expr) -> Result<(Value, Kind), String> {
        if let Kind::Tuple(id) = borrowed.kind {
            return self.slot_of(borrowed, id, index);
        }
        let elem = self.element(borrowed.kind).ok_or_else(|| format!("index of {:?} declines", borrowed.kind))?;
        if let Some(name) = borrowed.named.as_deref() {
            self.keep_in_offset_run(name, index)?;
        }
        let at = match borrowed.named.clone() {
            Some(name) => self.position(&name, index, borrowed.len)?,
            None => self.index_into(index, borrowed.len, Indexed::Array)?,
        };
        if let Some(name) = borrowed.named.as_deref() {
            self.count_from_base(name, index, at)?;
        }
        if is_buffer(elem) {
            self.checked_at.insert(at);
        }
        let access = borrowed.named.as_deref().map(|name| self.access(name, index));
        let unsigned = borrowed.named.as_deref().is_some_and(|name| self.unsigned_field(name, index)) && stored_in(borrowed.kind) == Stored::I128;
        let value = match (unsigned, access) {
            (true, _) => self.unsigned_element(borrowed.data, at),
            (false, Some(Access::Raw)) => {
                let raw = self.load_element(borrowed.data, at, borrowed.kind);
                self.tagged.insert(raw);
                raw
            }
            (false, Some(Access::Unknown(class))) => {
                self.leave_for_two_slots(class);
                self.read_element(borrowed.named.as_deref(), borrowed.data, at, borrowed.kind)
            }
            _ => self.read_element(borrowed.named.as_deref(), borrowed.data, at, borrowed.kind),
        };
        if is_buffer(elem) {
            self.retain(value);
        }
        self.give_back(borrowed);
        Ok((value, elem))
    }

    pub(super) fn raw_fields(&self, name: &str) -> Option<usize> {
        if self.width != Width::Narrow || stored_in(self.kind_of(name)) != Stored::I64 || !self.ranges.rung_trusted(self.fn_name, name) {
            return None;
        }
        let class = self.named_class(name)?;
        self.unsigned.fields.iter().any(|&(held, _)| self.ranges.same_class(held, class)).then_some(class)
    }

    pub(super) fn access(&self, name: &str, index: &Expr) -> Access {
        let Some(class) = self.raw_fields(name) else { return Access::Plain };
        if self.unsigned_field(name, index) {
            return Access::Raw;
        }
        let known = self.ranges.field_of(self.fn_name, name, index).is_some() || self.offset_within(name, index).is_some();
        match known {
            true => Access::Plain,
            false => Access::Unknown(class),
        }
    }

    fn unsigned_held_raw(&self, class: usize) -> bool {
        self.width == Width::Narrow && !self.ranges.needs_two_slots(class) && self.ranges.class_trusted(class)
    }

    pub(super) fn leave_for_two_slots(&mut self, class: usize) {
        let always = self.fb.ins().iconst(types::I8, 1);
        self.overflow_into_two_slots(always, class);
    }

    pub(super) fn offset_within<'e>(&self, name: &str, index: &'e Expr) -> Option<(OffsetRun, &'e Expr)> {
        if self.width != Width::Narrow {
            return None;
        }
        let run = self.ranges.offset_run(self.fn_name, name, index)?;
        let Expr::BinOp(Op::Add, a, b) = index else { return None };
        Some((run, if run.right { b } else { a }))
    }

    fn count_from_base(&mut self, name: &str, index: &Expr, at: Value) -> Result<(), String> {
        let Some((run, offset)) = self.offset_within(name, index) else { return Ok(()) };
        let Expr::BinOp(Op::Add, a, b) = index else { return Ok(()) };
        let base = if run.right { a } else { b };
        let (from, _) = self.lower_expr(base)?;
        let (step, _) = self.lower_expr(offset)?;
        self.counted.insert(at, (from, step));
        Ok(())
    }

    fn keep_in_offset_run(&mut self, name: &str, index: &Expr) -> Result<(), String> {
        let Some((run, offset)) = self.offset_within(name, index) else { return Ok(()) };
        let given = self.interval_of(offset);
        if given.least.is_some_and(|k| k >= run.least) && given.most.is_some_and(|k| k <= run.most) {
            return Ok(());
        }
        let (k, _) = self.lower_expr(offset)?;
        let from_least = self.fb.ins().iadd_imm_s(k, run.least.wrapping_neg());
        let outside = self.fb.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, from_least, run.most - run.least);
        self.outside_offset_run(outside, run.guard);
        if let Expr::Ident(name) = offset {
            self.assume(vec![(name.clone(), Interval::between(run.least, run.most))]);
        }
        Ok(())
    }

    fn keep_in_field_range(&mut self, name: &str, index: &Expr, value: &Expr, v: Value) {
        if self.width != Width::Narrow {
            return;
        }
        let Some((class, residue, rung)) = self.ranges.rung_at(self.fn_name, name, index) else { return };
        let (Some(least), Some(most)) = (rung.least, rung.most) else { return };
        let given = self.interval_of(value);
        if given.least.is_some_and(|k| k >= least) && given.most.is_some_and(|k| k <= most) {
            return;
        }
        let from_least = self.fb.ins().iadd_imm_s(v, least.wrapping_neg());
        let outside = self.fb.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, from_least, (most - least) as u64 as i64);
        self.outside_field_range(outside, class, residue);
    }

    pub(super) fn unsigned_field(&self, name: &str, index: &Expr) -> bool {
        !self.unsigned.fields.is_empty() && self.ranges.field_of(self.fn_name, name, index).is_some_and(|field| self.unsigned.fields.contains(&field))
    }

    fn unsigned_element(&mut self, data: Value, at: Value) -> Value {
        let addr = self.element_address(data, at, Stored::I128);
        let v = self.fb.ins().load(types::I128, MemFlagsData::trusted(), addr, 0);
        let (low, high) = self.fb.ins().isplit(v);
        let past = self.fb.ins().icmp_imm_s(IntCC::NotEqual, high, 0);
        self.overflow(past);
        self.tagged.insert(low);
        low
    }

    fn unsigned_slot(&mut self, v: Value, array: Kind, class: Option<usize>) -> Result<Value, String> {
        match stored_in(array) {
            Stored::I128 => Ok(self.fb.ins().uextend(types::I128, v)),
            Stored::I64 if class.is_some_and(|class| self.unsigned_held_raw(class)) => Ok(v),
            Stored::I64 if let Some(class) = class.filter(|&class| !self.ranges.needs_two_slots(class)) => {
                let past = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, v, 0);
                self.overflow_into_two_slots(past, class);
                Ok(v)
            }
            _ => {
                self.below_two_to_63(v);
                let elem = self.element(array).ok_or_else(|| format!("{array:?} is not an array"))?;
                self.slot_for(v, Kind::Int, elem)
            }
        }
    }

    fn slot_of(&mut self, borrowed: Borrowed, id: u32, index: &Expr) -> Result<(Value, Kind), String> {
        let kinds = self.layouts.borrow().tuple_kinds(id).to_vec();
        let place = constant_index(index).ok_or("a tuple is read at a constant place")?;
        let place = if place < 0 { kinds.len() as i64 + place } else { place };
        let kind = *usize::try_from(place).ok().and_then(|at| kinds.get(at)).ok_or("a tuple's place is past its end")?;
        let value = self.fb.ins().load(slot_type(kind), MemFlagsData::trusted(), borrowed.data, 8 * place as i32);
        if is_buffer(kind) {
            self.retain(value);
        }
        self.give_back(borrowed);
        Ok((value, kind))
    }

    pub(super) fn push_onto(&mut self, items: &Expr, value: &Expr, want: Option<Kind>) -> Result<(Value, Kind), String> {
        let (handle, kind, v) = match items {
            Expr::Ident(name) => {
                let kind = self.kind_of(name);
                let (v, k) = self.owned_array(value)?;
                let v = self.slot_in(v, k, kind, self.named_class(name))?;
                let (handle, _) = self.owned_array(items)?;
                (handle, kind, v)
            }
            _ => {
                let (handle, kind) = self.push_target(items, want)?;
                let (v, k) = self.owned_array(value)?;
                (handle, kind, self.slot_in(v, k, kind, None)?)
            }
        };
        let elem = self.element(kind).ok_or_else(|| format!("pushing onto {kind:?}"))?;
        let holds = self.holding(kind, &[])?;
        let refs = self.fb.ins().load(types::I64, MemFlagsData::trusted().with_checked(), handle, REFS);
        let len = self.fb.ins().load(types::I64, MemFlagsData::trusted().with_checked(), handle, LEN);
        let cap = self.fb.ins().load(types::I64, MemFlagsData::trusted().with_checked(), handle, CAP);
        let alone = self.fb.ins().icmp_imm_s(IntCC::Equal, refs, 1);
        let room = self.fb.ins().icmp(IntCC::UnsignedLessThan, len, cap);
        let fits = self.fb.ins().band(alone, room);
        let grow = self.fb.create_block();
        let put = self.fb.create_block();
        self.fb.set_cold_block(grow);
        self.fb.append_block_param(put, types::I64);
        self.fb.ins().brif(fits, put, &[handle.into()], grow, &[]);
        self.fb.switch_to_block(grow);
        self.fb.seal_block(grow);
        let width = self.fb.ins().iconst(types::I64, holds as i64);
        let grown = match self.nested(kind) {
            Some(contract) => self.call_rt_returning("acord_arr_grow_arrays", &[handle, width], super::facts::counted_by(contract, Count::Grown(0))),
            None => self.call_rt(&format!("acord_arr_grow{}", unit(holds)), &[handle, width]),
        };
        self.fb.ins().jump(put, &[grown.into()]);
        self.fb.switch_to_block(put);
        self.fb.seal_block(put);
        let target = self.fb.block_params(put)[0];
        let longer = self.fb.ins().iadd_imm_s(len, 1);
        self.fb.ins().store(MemFlagsData::trusted(), longer, target, LEN);
        self.known.lengths.insert(target, longer);
        let data = self.fb.ins().iadd_imm_s(target, DATA as i64);
        self.checked_at.insert(len);
        self.store_element(data, len, v, kind);
        if is_buffer(elem) {
            let holds = self.fb.ins().iconst(types::I64, EVERY as i64);
            self.fb.ins().store(MemFlagsData::trusted(), holds, target, HOLDS);
        }
        Ok((target, kind))
    }

    fn push_target(&mut self, items: &Expr, want: Option<Kind>) -> Result<(Value, Kind), String> {
        if is_empty_array(items) {
            let kind = made_kind(want, Kind::NumArray);
            return Ok((self.empty_of(kind), kind));
        }
        self.owned_array(items)
    }

    pub(super) fn range_span(&mut self, from: &Expr, to: &Expr, spelling: Spelling) -> Result<(Value, Value), String> {
        let lo = self.lower_index_bound(from, spelling)?;
        let hi = self.lower_index_bound(to, spelling)?;
        let (lo, hi) = (self.narrow(lo), self.narrow(hi));
        let (flo, fhi) = (self.fb.ins().fcvt_from_sint(F64, lo), self.fb.ins().fcvt_from_sint(F64, hi));
        self.check_range_size(flo, fhi);
        let span = self.fb.ins().isub(hi, lo);
        let none = self.fb.ins().iconst(types::I64, 0);
        Ok((lo, self.fb.ins().smax(span, none)))
    }

    pub(super) fn range_item(&mut self, lo: Value, i: Value) -> Value {
        let n = self.fb.ins().iadd(lo, i);
        match self.width {
            Width::Float => self.fb.ins().fcvt_from_sint(F64, n),
            Width::Narrow => n,
            Width::Wide => self.fb.ins().sextend(types::I128, n),
        }
    }

    pub(super) fn range_kind(&self) -> Kind {
        match self.width {
            Width::Float => Kind::NumArray,
            Width::Narrow | Width::Wide => Kind::IntArray(Stored::I64),
        }
    }

    pub(super) fn range_of(&mut self, from: &Expr, to: &Expr, want: Option<Kind>) -> Result<(Value, Kind), String> {
        let kind = made_kind(want, self.range_kind());
        let (lo, count) = self.range_span(from, to, Spelling::Called)?;
        let none = self.fb.ins().iconst(types::I64, 0);
        let handle = self.new_array(count, self.holding(kind, &[])?, kind);
        let data = self.fb.ins().iadd_imm_s(handle, DATA as i64);
        let index = self.fb.declare_var(types::I64);
        self.set(index, none);
        let header = self.fb.create_block();
        let body = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);
        self.fb.switch_to_block(header);
        let i = self.get(index);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, count);
        self.fb.ins().brif(more, body, &[], after, &[]);
        self.fb.switch_to_block(body);
        self.fb.seal_block(body);
        let n = self.fb.ins().iadd(lo, i);
        let x = match self.width {
            Width::Float => self.fb.ins().fcvt_from_sint(F64, n),
            Width::Narrow | Width::Wide => n,
        };
        self.store_element(data, i, x, kind);
        let next = self.fb.ins().iadd_imm_s(i, 1);
        self.set(index, next);
        self.fb.ins().jump(header, &[]);
        self.fb.seal_block(header);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        Ok((handle, kind))
    }

    fn narrow(&mut self, v: Value) -> Value {
        match self.width {
            Width::Wide => self.fb.ins().ireduce(types::I64, v),
            Width::Float | Width::Narrow => v,
        }
    }

    pub(super) fn whole_reduction(&mut self, name: &str, items: &Borrowed) -> Value {
        let acc = self.fb.declare_var(self.ty(Kind::Int));
        let index = self.fb.declare_var(types::I64);
        let first = match name {
            "sum" => {
                let none = self.int_const(0);
                self.set(acc, none);
                0
            }
            _ => {
                let zero = self.fb.ins().iconst(types::I64, 0);
                let head = self.load_element(items.data, zero, items.kind);
                self.set(acc, head);
                1
            }
        };
        let start = self.fb.ins().iconst(types::I64, first);
        self.set(index, start);
        let header = self.fb.create_block();
        let body = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);
        self.fb.switch_to_block(header);
        let i = self.get(index);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, items.len);
        self.fb.ins().brif(more, body, &[], after, &[]);
        self.fb.switch_to_block(body);
        self.fb.seal_block(body);
        let x = self.load_element(items.data, i, items.kind);
        let held = self.get(acc);
        let next = match name {
            "sum" => self.checked(Op::Add, held, x),
            "min" => {
                let less = self.fb.ins().icmp(IntCC::SignedLessThan, x, held);
                self.fb.ins().select(less, x, held)
            }
            _ => {
                let more = self.fb.ins().icmp(IntCC::SignedGreaterThan, x, held);
                self.fb.ins().select(more, x, held)
            }
        };
        self.set(acc, next);
        let i = self.get(index);
        let step = self.fb.ins().iadd_imm_s(i, 1);
        self.set(index, step);
        self.fb.ins().jump(header, &[]);
        self.fb.seal_block(header);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.get(acc)
    }

    fn compound_lit(&mut self, lowered: Vec<(Value, Kind)>) -> Result<(Value, Kind), String> {
        let kinds: Vec<Kind> = lowered.iter().map(|&(_, k)| as_resolved(k)).collect();
        let kind = match kinds.iter().all(|&k| k == kinds[0]) {
            true => self.layouts.borrow_mut().array_of(kinds[0]),
            false if kinds.iter().all(|k| matches!(k, Kind::Num | Kind::Str | Kind::Bool)) => {
                Some(self.layouts.borrow_mut().tuple(kinds.clone()))
            }
            false => None,
        }
        .ok_or("an array of mixed arrays is not lowered")?;
        let holds = self.holding(kind, &kinds)?;
        let mut slots = Vec::with_capacity(lowered.len());
        for (&(v, k), &want) in lowered.iter().zip(&kinds) {
            slots.push(self.slot_for(v, k, want)?);
        }
        let count = self.fb.ins().iconst(types::I64, slots.len() as i64);
        let handle = self.new_array(count, holds, kind);
        let flags = self.store_flags(kind, MemFlagsData::trusted().with_checked());
        for (i, v) in slots.into_iter().enumerate() {
            self.fb.ins().store(flags, v, handle, DATA + 8 * i as i32);
        }
        Ok((handle, kind))
    }

    pub(super) fn empty_of(&mut self, kind: Kind) -> Value {
        let contract = self.contract(kind).expect("an empty array is made at an array kind");
        self.call_rt_returning("acord_arr_empty", &[], super::facts::exactly(contract, 0))
    }

    pub(super) fn new_array(&mut self, len: Value, holds: u64, kind: Kind) -> Value {
        let width = self.fb.ins().iconst(types::I64, holds as i64);
        let contract = self.contract(kind).expect("a new array is made at an array kind");
        let entry = match super::facts::holds_arrays(&contract) {
            true => "acord_arr_alloc_arrays".to_string(),
            false => format!("acord_arr_alloc{}", unit(holds)),
        };
        self.call_rt_returning(&entry, &[len, width], super::facts::counted_by(contract, Count::Argument(0)))
    }

    fn copied_array(&mut self, kind: Kind, held: Value) -> Value {
        match self.nested(kind) {
            Some(contract) => self.call_rt_returning("acord_arr_unshare_arrays", &[held], super::facts::counted_by(contract, Count::ArrayAt(0))),
            None => self.call_rt(&format!("acord_arr_unshare{}", super::facts::stride_of(kind)), &[held]),
        }
    }

    fn nested(&self, kind: Kind) -> Option<Fact> {
        self.contract(kind).filter(super::facts::holds_arrays)
    }

    fn constant_array(&mut self, numbers: &[f64], want: Option<Kind>) -> Result<(Value, Kind), String> {
        let elem = match self.width != Width::Float && numbers.iter().all(|&n| whole_literal(n)) {
            true => Kind::Int,
            false => Kind::Num,
        };
        let kind = made_kind(want, array_of(elem).ok_or_else(|| format!("array of {elem:?} is not lowered"))?);
        let stored = stored_in(kind);
        let values: Vec<i128> = numbers
            .iter()
            .map(|&n| match elem {
                Kind::Int => n as i128,
                _ => i128::from(n.to_bits() as i64),
            })
            .collect();
        if let Some(v) = values.iter().find(|&&v| !stored.holds_value(v)) {
            return Err(format!("{v} is stored in an element of {stored:?}"));
        }
        let contract = super::facts::exactly(super::facts::contract_of_stride(stored.bytes() as u32), values.len() as u64);
        let handle = self.cell_handle(*constant_cell(stored, &values), contract)?;
        self.retain(handle);
        Ok((handle, kind))
    }

    pub(super) fn lower_array_lit(&mut self, xs: &[Expr], want: Option<Kind>, class: Option<usize>) -> Result<(Value, Kind), String> {
        if let Some(numbers) = constant_numbers(xs) {
            return self.constant_array(&numbers, want);
        }
        let mut lowered: Vec<(Value, Kind)> = Vec::with_capacity(xs.len());
        for x in xs {
            lowered.push(self.owned_array(x)?);
        }
        if let Some(&(_, first)) = lowered.first()
            && (is_array(first) || lowered.iter().any(|&(_, k)| as_resolved(k) != as_resolved(first)))
        {
            return self.compound_lit(lowered);
        }
        let numbers = lowered.iter().all(|(_, k)| matches!(k, Kind::Int | Kind::Num));
        let whole = lowered.iter().all(|(_, k)| *k == Kind::Int);
        let elem = match lowered.first() {
            None => Kind::Num,
            Some(_) if whole && self.width != Width::Float => Kind::Int,
            Some(_) if numbers => Kind::Num,
            Some(&(_, k)) => k,
        };
        let kind = made_kind(want, array_of(elem).ok_or_else(|| format!("array of {elem:?} is not lowered"))?);
        let mut slots: Vec<Value> = Vec::with_capacity(xs.len());
        for (v, k) in lowered {
            slots.push(self.slot_in(v, k, kind, class).map_err(|_| "heterogeneous array literal declines".to_string())?);
        }
        if xs.is_empty() {
            let kind = match want {
                Some(wanted @ Kind::IntArray(_)) => wanted,
                _ => Kind::NumArray,
            };
            return Ok((self.empty_of(kind), kind));
        }
        let count = self.fb.ins().iconst(types::I64, xs.len() as i64);
        let handle = self.new_array(count, self.holding(kind, &[])?, kind);
        for (i, v) in slots.into_iter().enumerate() {
            self.store_at(handle, i, v, kind);
        }
        Ok((handle, kind))
    }
}

#[cfg(test)]
mod tests {
    use acord_core::interp::{parse_program, Expr, Stmt};

    use super::{affine, exact_spans};

    fn parsed(text: &str) -> Expr {
        let stmts = parse_program(&format!("let v = {text}")).expect("the index parses");
        match stmts.as_slice() {
            [Stmt::Let(_, _, e)] => e.clone(),
            other => panic!("one binding, found {other:?}"),
        }
    }

    fn key(text: &str) -> String {
        format!("{:?}", parsed(text))
    }

    fn form(text: &str) -> (i64, Vec<(String, i64)>) {
        let form = affine(&parsed(text)).expect("the index is affine");
        (form.constant, form.factors.into_iter().map(|(key, _, times)| (key, times)).collect())
    }

    fn spans(texts: &[&str]) -> Vec<Vec<usize>> {
        let forms: Vec<_> = texts.iter().map(|t| affine(&parsed(t)).expect("the index is affine")).collect();
        exact_spans(&forms)
    }

    #[test]
    fn an_index_distributes_its_whole_multiples_and_keeps_a_product_of_names_as_one_factor() {
        assert_eq!(form("(d + 2) * 2 - e"), (4, vec![(key("d"), 2), (key("e"), -1)]));
        assert_eq!(form("(d + 2) * e"), (0, vec![(key("(d + 2) * e"), 1)]));
    }

    #[test]
    fn reads_that_differ_in_one_way_share_a_span_and_reads_that_differ_in_two_do_not() {
        assert_eq!(spans(&["(d + 2) * 2", "(d + 4) * 2", "d * 2"]), vec![vec![0, 1, 2]]);
        assert_eq!(spans(&["at - 7 * s", "at", "at + 6 * s"]), vec![vec![0, 1, 2]]);
        assert_eq!(spans(&["at + 1", "at + s"]), vec![vec![0], vec![1]]);
        assert_eq!(spans(&["a * 2 + b", "b * 2 + a"]), vec![vec![0], vec![1]]);
    }
}

fn read_past(at: &str) -> Result<(Result<String, String>, usize), String> {
    let source = "enable i64\nfn f(xs, at) {\n    return xs[at + 1]\n}";
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let jit = std::rc::Rc::new(crate::decomposer::engine::Decomposer::build(program, acord_core::interp::limits::Limits::default())?);
    let mut compiled = acord_core::interp::Interpreter::new();
    compiled.exec(source).map_err(|d| d.message)?;
    compiled.set_compiled_dispatch(jit.clone());
    compiled.eval("f([1, 2, 3], 1)").map_err(|d| d.message)?;
    let answer = compiled.eval(&format!("f([1, 2, 3], {at})")).map(|v| v.display()).map_err(|d| d.message);
    Ok((answer, acord_core::interp::CompiledDispatch::compiled_types(&*jit, &compiled, "f").len()))
}

fn reads_as_bigint(at: &str, what: &str) -> Result<(), String> {
    let got = read_past(at);
    let wanted = Ok((Err("cannot index array with bigint".to_string()), 1));
    match got == wanted {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(literal)]
fn a_compiled_index_whose_sum_passes_64_bits_is_refused_as_a_bigint() -> Result<(), String> {
    reads_as_bigint("9223372036854775807", "xs[at + 1] with at the largest whole number")
}

#[sapling::breaks(a_compiled_index_whose_sum_passes_64_bits_is_refused_as_a_bigint)]
fn a_compiled_index_past_the_end_that_fits_is_refused_as_out_of_bounds() -> Result<(), String> {
    reads_as_bigint("5", "xs[at + 1] with at 5")
}
