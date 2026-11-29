use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::{builtin_claims, Expr, LambdaDef, Stmt};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, Value};
use cranelift_frontend::Variable;

use super::{assigned_root, Bound, DynLower, Held, Local, Spec, INHERITED, SLOTS_PER_LOOP, UNTYPED};

const I64: types::Type = types::I64;

pub(super) const HIGHER_SLOTS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Higher {
    Map,
    Each,
    Fold,
    Reduce,
    Filter,
    Find,
    All,
    Any,
    TakeWhile,
    SkipWhile,
    Inspect,
    FlatMap,
    Scan,
    SortBy,
}

impl Higher {
    fn named(canon: &str) -> Option<Higher> {
        Some(match canon {
            "map" => Higher::Map,
            "each" => Higher::Each,
            "fold" => Higher::Fold,
            "reduce" => Higher::Reduce,
            "filter" => Higher::Filter,
            "find" => Higher::Find,
            "all" => Higher::All,
            "any" => Higher::Any,
            "take_while" => Higher::TakeWhile,
            "skip_while" => Higher::SkipWhile,
            "inspect" | "tap" => Higher::Inspect,
            "flat_map" => Higher::FlatMap,
            "scan" => Higher::Scan,
            "sort_by" => Higher::SortBy,
            _ => return None,
        })
    }

    fn arguments(self) -> usize {
        match self {
            Higher::Fold | Higher::Scan => 3,
            _ => 2,
        }
    }

    fn takes(self) -> usize {
        match self {
            Higher::Fold | Higher::Reduce | Higher::Scan => 2,
            _ => 1,
        }
    }

    fn collects(self) -> bool {
        matches!(
            self,
            Higher::Map | Higher::Filter | Higher::TakeWhile | Higher::SkipWhile | Higher::FlatMap | Higher::Scan | Higher::SortBy
        )
    }
}

pub(super) fn lowers_in_place(body: &[Stmt], in_loop: bool) -> bool {
    body.iter().all(|s| match s {
        Stmt::Let(_, _, Expr::SolveMacro { .. })
        | Stmt::SolveDef { .. }
        | Stmt::Use(..)
        | Stmt::Enable(..)
        | Stmt::TraitDef { .. }
        | Stmt::ImplBlock { .. }
        | Stmt::StructDef { .. }
        | Stmt::EnumDef { .. }
        | Stmt::FnDef { .. } => false,
        Stmt::Return(_) => !in_loop,
        Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => lowers_in_place(body, true),
        Stmt::IfElse(_, then, els) => {
            lowers_in_place(then, in_loop) && els.as_deref().is_none_or(|els| lowers_in_place(els, in_loop))
        }
        Stmt::Let(..) | Stmt::Const(..) | Stmt::Assign(..) | Stmt::PathAssign(..) | Stmt::CellAssign { .. } | Stmt::ExprStmt(_) => true,
    })
}

fn each_block<'e>(body: &'e [Stmt], f: &mut dyn FnMut(&'e [Stmt])) {
    f(body);
    for s in body {
        match s {
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => each_block(b, f),
            Stmt::IfElse(_, then, els) => {
                each_block(then, f);
                if let Some(els) = els {
                    each_block(els, f);
                }
            }
            _ => {}
        }
        each_expr_of(s, &mut |e| {
            if let Expr::Lambda(def) = e {
                each_block(&def.body, f);
            }
        });
    }
}

fn each_expr_of<'e>(s: &'e Stmt, f: &mut dyn FnMut(&'e Expr)) {
    match s {
        Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) | Stmt::CellAssign { value: e, .. } => {
            each_subexpr(e, f)
        }
        Stmt::PathAssign(lhs, e) => {
            each_subexpr(lhs, f);
            each_subexpr(e, f);
        }
        Stmt::While(c, _) | Stmt::ForLoop(_, c, _) | Stmt::IfElse(c, _, _) => each_subexpr(c, f),
        _ => {}
    }
}

fn each_subexpr<'e>(e: &'e Expr, f: &mut dyn FnMut(&'e Expr)) {
    f(e);
    match e {
        Expr::Call(_, args) | Expr::Array(args) | Expr::StaticCall(_, _, args) | Expr::Path { args: Some(args), .. } => {
            args.iter().for_each(|a| each_subexpr(a, f))
        }
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
            each_subexpr(a, f);
            each_subexpr(b, f);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => each_subexpr(a, f),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| each_subexpr(v, f)),
        Expr::MethodCall(recv, _, args) => {
            each_subexpr(recv, f);
            args.iter().for_each(|a| each_subexpr(a, f));
        }
        _ => {}
    }
}

fn bindings<'e>(params: &'e [String], body: &'e [Stmt]) -> HashMap<&'e str, usize> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for p in params {
        *count.entry(p.as_str()).or_default() += 1;
    }
    each_block(body, &mut |block| {
        for s in block {
            let bound = match s {
                Stmt::Let(name, _, _) | Stmt::Const(name, _, _) | Stmt::Assign(name, _) | Stmt::ForLoop(name, _, _) => Some(name.as_str()),
                Stmt::PathAssign(lhs, _) => assigned_root(lhs),
                _ => None,
            };
            if let Some(name) = bound {
                *count.entry(name).or_default() += 1;
            }
        }
    });
    each_block(body, &mut |block| {
        for s in block {
            each_expr_of(s, &mut |e| {
                if let Expr::Lambda(def) = e {
                    for p in &def.params {
                        *count.entry(p.as_str()).or_default() += 1;
                    }
                }
            });
        }
    });
    count
}

pub(super) fn binds(body: &[Stmt], name: &str) -> bool {
    bindings(&[], body).contains_key(name)
}

fn mentions(body: &[Stmt], name: &str) -> usize {
    let mut seen = 0;
    each_block(body, &mut |block| {
        for s in block {
            each_expr_of(s, &mut |e| match e {
                Expr::Ident(n) | Expr::Call(n, _) if n == name => seen += 1,
                _ => {}
            });
        }
    });
    seen
}

pub(crate) struct Closures<'e> {
    known: HashMap<&'e str, &'e Rc<LambdaDef>>,
    valued: HashSet<&'e str>,
}

impl<'e> Closures<'e> {
    pub(crate) fn of(params: &'e [String], body: &'e [Stmt], given: &'e [Bound]) -> Closures<'e> {
        let bound = bindings(params, body);
        let total = |name: &str| mentions(body, name);
        let mut known: HashMap<&'e str, &'e Rc<LambdaDef>> = HashMap::new();
        for b in given {
            if !bound.contains_key(b.param.as_str()) {
                known.insert(b.param.as_str(), &b.def);
            }
        }
        each_block(body, &mut |block| {
            for (at, s) in block.iter().enumerate() {
                let Stmt::Let(name, None, Expr::Lambda(def)) = s else { continue };
                let single = bound.get(name.as_str()) == Some(&1) && !builtin_claims(name);
                let dominated = mentions(&block[at + 1..], name) == total(name);
                if single && dominated && mentions(&def.body, name) == 0 && lowers_in_place(&def.body, false) {
                    known.insert(name.as_str(), def);
                }
            }
        });
        let mut closures = Closures { known, valued: HashSet::new() };
        loop {
            let mut valued = HashSet::new();
            closures.need_values(body, true, &mut valued);
            for (name, def) in &closures.known {
                closures.need_values(&def.body, !closures.valued.contains(name), &mut valued);
            }
            if valued == closures.valued {
                return closures;
            }
            closures.valued = valued;
        }
    }

    pub(super) fn slots(&self, body: &'e [Stmt]) -> usize {
        body.iter()
            .map(|s| match s {
                Stmt::ForLoop(_, it, b) => SLOTS_PER_LOOP + self.slots_in(it) + self.slots(b),
                Stmt::While(c, b) => self.slots_in(c) + self.slots(b),
                Stmt::IfElse(c, then, els) => self.slots_in(c) + self.slots(then) + els.as_deref().map_or(0, |els| self.slots(els)),
                Stmt::Let(name, None, Expr::Lambda(_)) if self.known.contains_key(name.as_str()) => 0,
                Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) | Stmt::CellAssign { value: e, .. } => {
                    self.slots_in(e)
                }
                Stmt::PathAssign(lhs, e) => self.slots_in(lhs) + self.slots_in(e),
                _ => 0,
            })
            .sum()
    }

    fn slots_in(&self, e: &'e Expr) -> usize {
        let all = |es: &'e [Expr]| es.iter().map(|a| self.slots_in(a)).sum::<usize>();
        match e {
            Expr::Call(name, args) => {
                if let Some((_, def)) = self.higher(name, args) {
                    return HIGHER_SLOTS + all(&args[..args.len() - 1]) + self.slots(&def.body);
                }
                match self.call(name, args) {
                    Some(def) => all(args) + self.slots(&def.body),
                    None => all(args),
                }
            }
            Expr::Array(args) | Expr::StaticCall(_, _, args) | Expr::Path { args: Some(args), .. } => all(args),
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => self.slots_in(a) + self.slots_in(b),
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => self.slots_in(a),
            Expr::Struct(fields) => fields.iter().map(|(_, v)| self.slots_in(v)).sum(),
            Expr::MethodCall(recv, _, args) => self.slots_in(recv) + all(args),
            _ => 0,
        }
    }

    pub(super) fn closure_arg(&self, e: &'e Expr) -> Option<&'e Rc<LambdaDef>> {
        match e {
            Expr::Lambda(def) => Some(def),
            Expr::Ident(name) => self.known.get(name.as_str()).copied(),
            _ => None,
        }
    }

    pub(super) fn higher(&self, name: &str, args: &'e [Expr]) -> Option<(Higher, &'e LambdaDef)> {
        let higher = Higher::named(&name.to_ascii_lowercase())?;
        let def: &'e LambdaDef = self.closure_arg(args.last()?)?;
        let fits = args.len() == higher.arguments() && def.params.len() == higher.takes() && lowers_in_place(&def.body, false);
        fits.then_some((higher, def))
    }

    pub(super) fn call(&self, name: &str, args: &[Expr]) -> Option<&'e LambdaDef> {
        let def: &'e LambdaDef = self.known.get(name)?;
        (def.params.len() == args.len()).then_some(def)
    }

    pub(super) fn known(&self, name: &str) -> Option<&'e LambdaDef> {
        self.known.get(name).map(|def| &***def)
    }

    pub(super) fn valued(&self, name: &str) -> bool {
        self.valued.contains(name)
    }

    fn need_values(&self, body: &'e [Stmt], native: bool, out: &mut HashSet<&'e str>) {
        for s in body {
            let native = native && !matches!(s, Stmt::FnDef { .. } | Stmt::ImplBlock { .. } | Stmt::SolveDef { .. } | Stmt::Use(..));
            match s {
                Stmt::Let(name, None, Expr::Lambda(_)) if self.known.contains_key(name.as_str()) => {}
                Stmt::FnDef { body, .. } => self.need_values(body, false, out),
                Stmt::ImplBlock { methods, .. } => self.need_values(methods, false, out),
                Stmt::While(c, b) | Stmt::ForLoop(_, c, b) => {
                    self.need_values_in(c, native, out);
                    self.need_values(b, native, out);
                }
                Stmt::IfElse(c, then, els) => {
                    self.need_values_in(c, native, out);
                    self.need_values(then, native, out);
                    if let Some(els) = els {
                        self.need_values(els, native, out);
                    }
                }
                Stmt::Let(_, _, e)
                | Stmt::Const(_, _, e)
                | Stmt::Assign(_, e)
                | Stmt::Return(e)
                | Stmt::ExprStmt(e)
                | Stmt::CellAssign { value: e, .. } => self.need_values_in(e, native, out),
                Stmt::PathAssign(lhs, e) => {
                    self.need_values_in(lhs, native, out);
                    self.need_values_in(e, native, out);
                }
                Stmt::Use(..)
                | Stmt::Enable(..)
                | Stmt::SolveDef { .. }
                | Stmt::TraitDef { .. }
                | Stmt::StructDef { .. }
                | Stmt::EnumDef { .. } => {}
            }
        }
    }

    fn need_values_in(&self, e: &'e Expr, native: bool, out: &mut HashSet<&'e str>) {
        let mut value = |name: &'e str| {
            if self.known.contains_key(name) {
                out.insert(name);
            }
        };
        match e {
            Expr::Ident(name) => value(name),
            Expr::If(c, then_body, else_body) => {
                self.need_values_in(c, native, out);
                self.need_values(then_body, native, out);
                self.need_values(else_body, native, out);
            }
            Expr::Call(name, args) if name.eq_ignore_ascii_case("spit") => {
                value(name);
                args.iter().for_each(|a| self.need_values_in(a, false, out));
            }
            Expr::Call(name, args) => {
                if let Some((_, def)) = self.higher(name, args) {
                    let (closure, rest) = args.split_last().expect("a higher-order call has its closure last");
                    match closure {
                        Expr::Ident(g) if !native => value(g),
                        Expr::Lambda(_) => self.need_values(&def.body, native, out),
                        _ => {}
                    }
                    rest.iter().for_each(|a| self.need_values_in(a, native, out));
                } else if self.call(name, args).is_some() {
                    if !native {
                        value(name);
                    }
                    args.iter().for_each(|a| self.need_values_in(a, native, out));
                } else {
                    value(name);
                    args.iter().for_each(|a| self.need_values_in(a, false, out));
                }
            }
            Expr::Lambda(def) => self.need_values(&def.body, false, out),
            Expr::MethodCall(recv, method, args) => {
                let native = native && !(method == "spit" && args.is_empty());
                self.need_values_in(recv, native, out);
                args.iter().for_each(|a| self.need_values_in(a, native, out));
            }
            Expr::StaticCall(_, _, args) => args.iter().for_each(|a| self.need_values_in(a, false, out)),
            Expr::Path { args: Some(args), .. } | Expr::Array(args) => args.iter().for_each(|a| self.need_values_in(a, native, out)),
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
                self.need_values_in(a, native, out);
                self.need_values_in(b, native, out);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => self.need_values_in(a, native, out),
            Expr::Struct(fields) => fields.iter().for_each(|(_, v)| self.need_values_in(v, native, out)),
            Expr::Num(_)
            | Expr::BigInt(_)
            | Expr::Rational(_)
            | Expr::Spice(..)
            | Expr::Str(_)
            | Expr::Bool(_)
            | Expr::CellRef { .. }
            | Expr::SolveMacro { .. }
            | Expr::Qualified(..)
            | Expr::Path { args: None, .. } => {}
        }
    }

    pub(crate) fn visit(&self, body: &'e [Stmt], f: &mut dyn FnMut(Inlined<'e>)) {
        let mut seen: HashSet<*const LambdaDef> = HashSet::new();
        self.visit_body(body, f, &mut seen);
        for def in self.known.values() {
            let def: &'e LambdaDef = def;
            if seen.insert(def as *const LambdaDef) {
                f(Inlined::Closure(def, true));
                self.visit_body(&def.body, f, &mut seen);
            }
        }
    }

    fn visit_body(&self, body: &'e [Stmt], f: &mut dyn FnMut(Inlined<'e>), seen: &mut HashSet<*const LambdaDef>) {
        for s in body {
            match s {
                Stmt::While(c, b) | Stmt::ForLoop(_, c, b) => {
                    self.visit_expr(c, f, seen);
                    self.visit_body(b, f, seen);
                }
                Stmt::IfElse(c, then, els) => {
                    self.visit_expr(c, f, seen);
                    self.visit_body(then, f, seen);
                    if let Some(els) = els {
                        self.visit_body(els, f, seen);
                    }
                }
                Stmt::Let(name, None, Expr::Lambda(_)) if self.known.contains_key(name.as_str()) => {}
                Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) | Stmt::CellAssign { value: e, .. } => {
                    self.visit_expr(e, f, seen)
                }
                Stmt::PathAssign(lhs, e) => {
                    self.visit_expr(lhs, f, seen);
                    self.visit_expr(e, f, seen);
                }
                _ => {}
            }
        }
    }

    fn visit_expr(&self, e: &'e Expr, f: &mut dyn FnMut(Inlined<'e>), seen: &mut HashSet<*const LambdaDef>) {
        if let Expr::Call(name, args) = e
            && let Some((_, def)) = self.higher(name, args)
        {
            f(Inlined::Higher(name));
            args[..args.len() - 1].iter().for_each(|a| self.visit_expr(a, f, seen));
            if matches!(args.last(), Some(Expr::Lambda(_))) && seen.insert(def as *const LambdaDef) {
                f(Inlined::Closure(def, false));
                self.visit_body(&def.body, f, seen);
            }
            return;
        }
        match e {
            Expr::Lambda(_) => {}
            Expr::Call(_, args) | Expr::Array(args) | Expr::StaticCall(_, _, args) | Expr::Path { args: Some(args), .. } => {
                args.iter().for_each(|a| self.visit_expr(a, f, seen))
            }
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
                self.visit_expr(a, f, seen);
                self.visit_expr(b, f, seen);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => self.visit_expr(a, f, seen),
            Expr::Struct(fields) => fields.iter().for_each(|(_, v)| self.visit_expr(v, f, seen)),
            Expr::MethodCall(recv, _, args) => {
                self.visit_expr(recv, f, seen);
                args.iter().for_each(|a| self.visit_expr(a, f, seen));
            }
            _ => {}
        }
    }
}

pub(crate) enum Inlined<'e> {
    Higher(&'e str),
    Closure(&'e LambdaDef, bool),
}

pub(crate) fn assumed_calls(params: &[String], body: &[Stmt], bound: &[Bound]) -> Vec<String> {
    let closures = Closures::of(params, body, bound);
    let mut names: Vec<String> = closures.known.keys().map(|name| name.to_string()).collect();
    names.sort();
    closures.visit(body, &mut |inlined| {
        if let Inlined::Higher(name) = inlined
            && !names.iter().any(|n| n == name)
        {
            names.push(name.to_string());
        }
    });
    names
}

pub(crate) fn own_names(def: &LambdaDef) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    fn walk(stmts: &[Stmt], out: &mut Vec<String>) {
        for s in stmts {
            let bound = match s {
                Stmt::Let(name, _, _) | Stmt::Const(name, _, _) | Stmt::Assign(name, _) | Stmt::ForLoop(name, _, _) => Some(name.as_str()),
                Stmt::PathAssign(lhs, _) => assigned_root(lhs),
                _ => None,
            };
            if let Some(name) = bound
                && !out.iter().any(|n| n == name)
            {
                out.push(name.to_string());
            }
            match s {
                Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => walk(b, out),
                Stmt::IfElse(_, then, els) => {
                    walk(then, out);
                    if let Some(els) = els {
                        walk(els, out);
                    }
                }
                _ => {}
            }
        }
    }
    walk(&def.body, &mut out);
    out.retain(|n| !def.params.contains(n));
    out
}

#[derive(Clone)]
pub(super) struct Own {
    params: Vec<(String, Local)>,
    names: Vec<(String, Local)>,
    captures: Vec<(String, Local)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Here,
    Captured,
}

impl DynLower<'_, '_> {
    fn fresh_local(&mut self) -> Local {
        let value = self.fb.declare_var(I64);
        let decl = self.fb.declare_var(I64);
        let null = self.null();
        self.fb.def_var(value, null);
        let inherited = self.fb.ins().iconst(I64, INHERITED);
        self.fb.def_var(decl, inherited);
        self.slots.push(value);
        Local { value, decl }
    }

    pub(super) fn give_closures_their_variables(&mut self, def: &LambdaDef, captured: bool) {
        let key = def as *const LambdaDef;
        if self.own.contains_key(&key) {
            return;
        }
        let params = def.params.iter().map(|p| (p.clone(), self.fresh_local())).collect();
        let names = own_names(def).into_iter().map(|n| (n, self.fresh_local())).collect();
        let captures = match captured {
            true => {
                let mut mentioned: Vec<String> = super::mentioned_names(&def.body).into_iter().collect();
                mentioned.sort();
                mentioned.retain(|n| !def.params.contains(n));
                mentioned.into_iter().map(|n| (n, self.fresh_local())).collect()
            }
            false => Vec::new(),
        };
        self.own.insert(key, Own { params, names, captures });
    }

    pub(super) fn capture(&mut self, def: &LambdaDef) {
        let own = self.own[&(def as *const LambdaDef)].clone();
        for (name, cap) in &own.captures {
            let old = self.fb.use_var(cap.value);
            self.call_rt("acord_dyn_drop", &[old]);
            let taken = match self.locals.get(name).copied() {
                Some(src) => {
                    let current = self.fb.use_var(src.value);
                    let decl = self.fb.use_var(src.decl);
                    self.fb.def_var(cap.decl, decl);
                    self.call_rt("acord_dyn_snapshot", &[current])
                }
                None => self.null(),
            };
            self.fb.def_var(cap.value, taken);
        }
    }

    pub(super) fn call_known(&mut self, def: &LambdaDef, args: &[Expr]) -> Result<Held, String> {
        let held = self.exprs(args)?;
        let values: Vec<Value> = held.into_iter().map(|h| self.claim(h)).collect();
        let r = self.inline_call(def, Source::Captured, &values)?;
        Ok(self.own(r))
    }

    pub(super) fn higher(&mut self, name: &str, higher: Higher, def: &LambdaDef, args: &[Expr]) -> Result<Held, String> {
        let source = match args.last() {
            Some(Expr::Lambda(_)) => Source::Here,
            _ => Source::Captured,
        };
        let items_h = self.expr(&args[0])?;
        let items_v = self.claim(items_h);
        let items = self.hidden();
        self.fb.def_var(items, items_v);
        let acc = self.hidden();
        let out = self.hidden();
        if args.len() == 3 {
            let seed = self.expr(&args[1])?;
            let seed = self.claim(seed);
            self.fb.def_var(acc, seed);
        }
        let (p, l) = self.text(&format!("{}()", name.to_ascii_lowercase()));
        let n = self.call_rt("acord_dyn_array_len", &[self.state, items_v, p, l]);
        let not_array = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, n, 0);
        self.fail_if(not_array);
        if higher.collects() {
            let empty = self.call_rt("acord_dyn_array_new", &[]);
            self.fb.def_var(out, empty);
        }
        let first = match higher {
            Higher::Reduce => {
                let empty = self.fb.ins().icmp_imm_s(IntCC::Equal, n, 0);
                self.refuse(empty, &acord_core::interp::errors::reduce_of_empty());
                let zero = self.null();
                let head = self.call_rt("acord_dyn_item", &[items_v, zero]);
                self.fb.def_var(acc, head);
                1
            }
            Higher::Find => {
                let void = self.void();
                self.fb.def_var(acc, void);
                0
            }
            Higher::All | Higher::Any => {
                let unmet = self.fb.ins().iconst(I64, (higher == Higher::All) as i64);
                let answer = self.call_rt("acord_dyn_bool", &[unmet]);
                self.fb.def_var(acc, answer);
                0
            }
            _ => 0,
        };

        let index = self.fb.declare_var(I64);
        let start = self.fb.ins().iconst(I64, first);
        self.fb.def_var(index, start);
        let dropping = self.fb.declare_var(I64);
        let yes = self.fb.ins().iconst(I64, 1);
        self.fb.def_var(dropping, yes);
        let header = self.fb.create_block();
        let body = self.fb.create_block();
        let next = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let i = self.fb.use_var(index);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, n);
        self.fb.ins().brif(more, body, &[], after, &[]);

        self.fb.switch_to_block(body);
        self.fb.seal_block(body);
        let collected = self.fb.use_var(out);
        match higher {
            Higher::Map | Higher::SortBy => {
                let item = self.call_rt("acord_dyn_item", &[items_v, i]);
                let r = self.inline_call(def, source, &[item])?;
                self.call_rt("acord_dyn_array_push", &[collected, r]);
            }
            Higher::Each | Higher::Inspect => {
                let item = self.call_rt("acord_dyn_item", &[items_v, i]);
                let r = self.inline_call(def, source, &[item])?;
                self.call_rt("acord_dyn_drop", &[r]);
            }
            Higher::FlatMap => {
                let item = self.call_rt("acord_dyn_item", &[items_v, i]);
                let r = self.inline_call(def, source, &[item])?;
                self.call_rt("acord_dyn_array_spread", &[collected, r]);
            }
            Higher::Fold | Higher::Reduce | Higher::Scan => {
                let item = self.call_rt("acord_dyn_item", &[items_v, i]);
                let held = self.fb.use_var(acc);
                let null = self.null();
                self.fb.def_var(acc, null);
                let r = self.inline_call(def, source, &[held, item])?;
                self.fb.def_var(acc, r);
                if higher == Higher::Scan {
                    let copy = self.call_rt("acord_dyn_clone", &[r]);
                    self.call_rt("acord_dyn_array_push", &[collected, copy]);
                }
            }
            Higher::Filter | Higher::TakeWhile => {
                let holds = self.holds(def, source, items_v, i)?;
                let keep = self.fb.create_block();
                let stop = if higher == Higher::Filter { next } else { after };
                self.fb.ins().brif(holds, keep, &[], stop, &[]);
                self.fb.switch_to_block(keep);
                self.fb.seal_block(keep);
                self.keep_item(collected, items_v, index);
            }
            Higher::SkipWhile => {
                let still = self.fb.use_var(dropping);
                let test = self.fb.create_block();
                let keep = self.fb.create_block();
                let stopped = self.fb.create_block();
                self.fb.ins().brif(still, test, &[], keep, &[]);
                self.fb.switch_to_block(test);
                self.fb.seal_block(test);
                let holds = self.holds(def, source, items_v, i)?;
                self.fb.ins().brif(holds, next, &[], stopped, &[]);
                self.fb.switch_to_block(stopped);
                self.fb.seal_block(stopped);
                let no = self.null();
                self.fb.def_var(dropping, no);
                self.fb.ins().jump(keep, &[]);
                self.fb.switch_to_block(keep);
                self.fb.seal_block(keep);
                self.keep_item(collected, items_v, index);
            }
            Higher::Find | Higher::All | Higher::Any => {
                let holds = self.holds(def, source, items_v, i)?;
                let decided = self.fb.create_block();
                match higher {
                    Higher::All => self.fb.ins().brif(holds, next, &[], decided, &[]),
                    _ => self.fb.ins().brif(holds, decided, &[], next, &[]),
                };
                self.fb.switch_to_block(decided);
                self.fb.seal_block(decided);
                let previous = self.fb.use_var(acc);
                self.call_rt("acord_dyn_drop", &[previous]);
                let answer = match higher {
                    Higher::Find => {
                        let i = self.fb.use_var(index);
                        self.call_rt("acord_dyn_item", &[items_v, i])
                    }
                    _ => {
                        let met = self.fb.ins().iconst(I64, (higher == Higher::Any) as i64);
                        self.call_rt("acord_dyn_bool", &[met])
                    }
                };
                self.fb.def_var(acc, answer);
                self.fb.ins().jump(after, &[]);
            }
        }
        if !matches!(higher, Higher::Find | Higher::All | Higher::Any) {
            self.fb.ins().jump(next, &[]);
        }

        self.fb.switch_to_block(next);
        self.fb.seal_block(next);
        let i = self.fb.use_var(index);
        let step = self.fb.ins().iadd_imm_s(i, 1);
        self.fb.def_var(index, step);
        self.fb.ins().jump(header, &[]);
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        let null = self.null();
        let result = match higher {
            Higher::Inspect => {
                self.fb.def_var(items, null);
                items_v
            }
            Higher::Each => {
                self.call_rt("acord_dyn_drop", &[items_v]);
                self.fb.def_var(items, null);
                self.void()
            }
            Higher::SortBy => {
                let keys = self.fb.use_var(out);
                let sorted = self.fallible("acord_dyn_sort_by_keys", &[self.state, items_v, keys]);
                self.call_rt("acord_dyn_drop", &[keys]);
                self.call_rt("acord_dyn_drop", &[items_v]);
                self.fb.def_var(out, null);
                self.fb.def_var(items, null);
                sorted
            }
            _ => {
                let kept = if higher.collects() { out } else { acc };
                let result = self.fb.use_var(kept);
                self.fb.def_var(kept, null);
                self.call_rt("acord_dyn_drop", &[items_v]);
                self.fb.def_var(items, null);
                result
            }
        };
        Ok(self.own(result))
    }

    fn holds(&mut self, def: &LambdaDef, source: Source, items_v: Value, i: Value) -> Result<Value, String> {
        let item = self.call_rt("acord_dyn_item", &[items_v, i]);
        let r = self.inline_call(def, source, &[item])?;
        let holds = self.call_rt("acord_dyn_truthy", &[r]);
        self.call_rt("acord_dyn_drop", &[r]);
        Ok(holds)
    }

    fn keep_item(&mut self, collected: Value, items_v: Value, index: Variable) {
        let i = self.fb.use_var(index);
        let kept = self.call_rt("acord_dyn_item", &[items_v, i]);
        self.call_rt("acord_dyn_array_push", &[collected, kept]);
    }

    fn inline_call(&mut self, def: &LambdaDef, source: Source, args: &[Value]) -> Result<Value, String> {
        let own = self.own[&(def as *const LambdaDef)].clone();
        for (name, local) in &own.names {
            let from = match source {
                Source::Here => self.locals.get(name).copied(),
                Source::Captured => own.captures.iter().find(|(n, _)| n == name).map(|(_, cap)| *cap),
            };
            let copy = match from {
                Some(src) => {
                    let current = self.fb.use_var(src.value);
                    self.call_rt("acord_dyn_snapshot", &[current])
                }
                None => self.null(),
            };
            self.assign_local(*local, copy);
            let decl = match self.locals.get(name).copied() {
                Some(outer) => self.fb.use_var(outer.decl),
                None => self.fb.ins().iconst(I64, INHERITED),
            };
            self.fb.def_var(local.decl, decl);
        }
        for ((_, local), &arg) in own.params.iter().zip(args) {
            self.assign_local(*local, arg);
            let untyped = self.fb.ins().iconst(I64, UNTYPED);
            self.fb.def_var(local.decl, untyped);
        }
        let mut renamed: Vec<(String, Option<Local>)> = Vec::new();
        let read_only = own.captures.iter().filter(|(n, _)| !own.names.iter().any(|(m, _)| m == n));
        for (name, local) in own.params.iter().chain(&own.names).chain(read_only) {
            renamed.push((name.clone(), self.locals.insert(name.clone(), *local)));
        }
        let before = self.bound.clone();
        for (name, _) in &renamed {
            self.bound.remove(name);
        }
        self.bound.extend(own.params.iter().map(|(name, _)| name.clone()));
        let tracked = self.limits.call_depth.is_some();
        if tracked {
            self.enter_depth();
        }
        let done = self.fb.create_block();
        let result = self.fb.declare_var(I64);
        let outer = self.returning.replace((done, result));
        let terminated = std::mem::replace(&mut self.terminated, false);
        let lowered = self.block_value(&def.body);
        self.returning = outer;
        self.terminated = terminated;
        for (name, previous) in renamed.into_iter().rev() {
            match previous {
                Some(local) => self.locals.insert(name, local),
                None => self.locals.remove(&name),
            };
        }
        self.bound = before;
        if let Some(v) = lowered? {
            self.fb.def_var(result, v);
            self.fb.ins().jump(done, &[]);
        }
        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        if tracked {
            self.leave_depth();
        }
        Ok(self.fb.use_var(result))
    }

    pub(super) fn bind_closure_param(&mut self, b: &Bound) {
        let params = b.def.params.iter().map(|p| (p.clone(), self.fresh_local())).collect();
        let names = own_names(&b.def).into_iter().map(|n| (n, self.fresh_local())).collect();
        let captures: Vec<(String, Local)> =
            b.captures.iter().enumerate().map(|(at, name)| (name.clone(), self.locals[&b.capture_param(at)])).collect();
        self.own.insert(&*b.def as *const LambdaDef, Own { params, names, captures: captures.clone() });
        if self.closures.valued(&b.param) {
            let local = self.fresh_local();
            let names: Vec<String> = captures.iter().map(|(name, _)| name.clone()).collect();
            let handles: Vec<Value> = captures.iter().map(|(_, cap)| self.fb.use_var(cap.value)).collect();
            let at = self.pooled(&Expr::Lambda(Rc::clone(&b.def)));
            let (p, l) = self.text(&names.join("\0"));
            let (ptr, n) = self.stored(&handles);
            let value = self.call_rt("acord_dyn_closure", &[self.state, at, p, l, ptr, n]);
            self.fb.def_var(local.value, value);
            self.locals.insert(b.param.clone(), local);
            self.bound.insert(b.param.clone());
        }
    }

    pub(super) fn specialize(&mut self, name: &str, args: &[Expr]) -> Result<Option<Rc<Spec>>, String> {
        let Some(specs) = self.specs else { return Ok(None) };
        let Some(source) = specs.sources.get(name) else { return Ok(None) };
        if source.params.len() != args.len() {
            return Ok(None);
        }
        let bound: Vec<(usize, &Rc<LambdaDef>)> = args
            .iter()
            .enumerate()
            .filter(|(at, _)| source.annotations.params[*at].is_none() && !binds(source.body, &source.params[*at]))
            .filter_map(|(at, a)| Some((at, self.closures.closure_arg(a).filter(|def| lowers_in_place(&def.body, false))?)))
            .collect();
        if bound.is_empty() {
            return Ok(None);
        }
        if let Some(spec) = specs.find(name, &bound, &self.name) {
            return Ok(Some(spec));
        }
        let index = specs.made.borrow().specs.len();
        let id = self.imports.declare_dynamic(&format!("{name}$spec{index}"), specs.parameters(name, &bound))?;
        Ok(Some(specs.add(name, &bound, id, &self.name)))
    }

    pub(super) fn call_specialized(&mut self, spec: &Spec, args: &[Expr]) -> Result<Held, String> {
        let mut held = Vec::new();
        for (at, a) in args.iter().enumerate() {
            if !spec.bound.iter().any(|b| b.at == at) {
                held.push(self.expr(a)?);
            }
        }
        let mut copies = Vec::new();
        for b in &spec.bound {
            let own = match &args[b.at] {
                Expr::Lambda(_) => None,
                _ => self.own.get(&(&*b.def as *const LambdaDef)).cloned(),
            };
            for name in &b.captures {
                let from = match &own {
                    None => self.locals.get(name).copied(),
                    Some(own) => own.captures.iter().find(|(n, _)| n == name).map(|(_, cap)| *cap),
                };
                let copy = match from {
                    Some(src) => {
                        let current = self.fb.use_var(src.value);
                        self.call_rt("acord_dyn_snapshot", &[current])
                    }
                    None => self.null(),
                };
                copies.push(copy);
            }
        }
        let mut passed = vec![self.state];
        for h in held {
            passed.push(self.claim(h));
        }
        passed.extend(copies);
        let fref = self.imports.get(self.fb.func, spec.id);
        let call = self.fb.ins().call(fref, &passed);
        let r = self.fb.inst_results(call)[0];
        let failed = self.fb.ins().icmp_imm_s(IntCC::Equal, r, 0);
        self.fail_if(failed);
        Ok(self.own(r))
    }
}
