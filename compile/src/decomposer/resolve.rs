use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::{builtin_constant, held_annotation, typed_higher, Expr, LambdaDef, Op, Stmt, TypedHigher, VALUE_BUILTINS};

use super::arrt::Stored;
use super::lower::is_numeric_builtin;
use super::methods::is_free_builtin;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Num,
    Int,
    Bool,
    Str,
    NumArray,
    IntArray(Stored),
    StrArray,
    BoolArray,
    Handle,
    Struct(u32),
    Array(u32),
    Tuple(u32),
    Unit,
    Value,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Num | Kind::Int => "a64",
            Kind::Bool => "bool",
            Kind::Str => "str",
            Kind::NumArray | Kind::IntArray(_) => "array of a64",
            Kind::StrArray => "array of str",
            Kind::BoolArray => "array of bool",
            Kind::Handle => "extern",
            Kind::Struct(_) => "struct",
            Kind::Array(_) => "array",
            Kind::Tuple(_) => "tuple",
            Kind::Unit => "void",
            Kind::Value => "any",
        }
    }

    pub fn array_elem(self) -> Option<Kind> {
        match self {
            Kind::NumArray => Some(Kind::Num),
            Kind::IntArray(_) => Some(Kind::Int),
            Kind::StrArray => Some(Kind::Str),
            Kind::BoolArray => Some(Kind::Bool),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Element {
    Of(Kind),
    Itself,
}

#[derive(Default)]
pub struct LayoutRegistry {
    ids: HashMap<Vec<(String, Kind)>, u32>,
    layouts: Vec<Vec<(String, Kind)>>,
    element_ids: HashMap<Element, u32>,
    elements: Vec<Element>,
    tuple_ids: HashMap<Vec<Kind>, u32>,
    tuples: Vec<Vec<Kind>>,
}

impl LayoutRegistry {
    pub fn intern(&mut self, mut fields: Vec<(String, Kind)>) -> u32 {
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some(&id) = self.ids.get(&fields) {
            return id;
        }
        let id = self.layouts.len() as u32;
        self.ids.insert(fields.clone(), id);
        self.layouts.push(fields);
        id
    }

    pub fn fields(&self, id: u32) -> &[(String, Kind)] {
        &self.layouts[id as usize]
    }

    pub fn field(&self, id: u32, name: &str) -> Option<(usize, Kind)> {
        self.layouts[id as usize]
            .iter()
            .enumerate()
            .find(|(_, (n, _))| n == name)
            .map(|(i, (_, k))| (i, *k))
    }

    fn intern_element(&mut self, element: Element) -> Kind {
        let id = match self.element_ids.get(&element) {
            Some(&id) => id,
            None => {
                let id = self.elements.len() as u32;
                self.element_ids.insert(element, id);
                self.elements.push(element);
                id
            }
        };
        Kind::Array(id)
    }

    pub fn array_of(&mut self, elem: Kind) -> Option<Kind> {
        if let Some(scalar) = array_of(elem) {
            return Some(scalar);
        }
        match elem {
            Kind::Array(id) if self.elements[id as usize] == Element::Itself => Some(elem),
            Kind::NumArray | Kind::IntArray(_) | Kind::StrArray | Kind::BoolArray | Kind::Array(_) | Kind::Tuple(_) | Kind::Struct(_) => {
                Some(self.intern_element(Element::Of(elem)))
            }
            _ => None,
        }
    }

    pub fn itself(&mut self) -> Kind {
        self.intern_element(Element::Itself)
    }

    pub fn element(&self, kind: Kind) -> Option<Kind> {
        match kind {
            Kind::Array(id) => Some(match self.elements[id as usize] {
                Element::Of(elem) => elem,
                Element::Itself => kind,
            }),
            other => other.array_elem(),
        }
    }

    pub fn tuple(&mut self, kinds: Vec<Kind>) -> Kind {
        let id = match self.tuple_ids.get(&kinds) {
            Some(&id) => id,
            None => {
                let id = self.tuples.len() as u32;
                self.tuple_ids.insert(kinds.clone(), id);
                self.tuples.push(kinds);
                id
            }
        };
        Kind::Tuple(id)
    }

    pub fn tuple_kinds(&self, id: u32) -> &[Kind] {
        &self.tuples[id as usize]
    }
}

pub type Call = (String, Vec<Kind>);

pub fn variant_name(of: &str, kinds: &[Kind]) -> String {
    if kinds.iter().all(|k| *k == Kind::Num) {
        return of.to_string();
    }
    let shown: Vec<String> = kinds.iter().map(|k| format!("{k:?}")).collect();
    format!("{of}<{}>", shown.join(","))
}

impl Kind {
    pub fn held(held: &str) -> Kind {
        match held {
            "bool" => Kind::Bool,
            "str" => Kind::Str,
            _ => Kind::Num,
        }
    }
}

pub fn variant_source(variant: &str) -> &str {
    variant.split_once('<').map_or(variant, |(of, _)| of)
}

pub struct Ctx<'a> {
    pub fn_ret: &'a HashMap<String, Kind>,
    pub layouts: &'a RefCell<LayoutRegistry>,
    pub growing: Option<&'a Growing<'a>>,
    own: Option<(&'a str, &'a [Kind])>,
    nests_itself: Cell<bool>,
    locals: Option<&'a Locals>,
    values: Cell<bool>,
    scope: Option<&'a Scope<'a>>,
}

pub struct Scope<'a> {
    pub untyped: &'a HashSet<String>,
    pub pure: &'a HashSet<String>,
    pub globals: &'a HashMap<String, Kind>,
    pub declared: &'a HashSet<String>,
    pub assumed: Rc<HashMap<String, Kind>>,
}

impl Scope<'_> {
    fn global(&self, name: &str) -> Option<Kind> {
        self.globals.get(name).copied().filter(|k| matches!(k, Kind::Num | Kind::Bool))
    }
}

#[derive(Default)]
pub struct Locals {
    names: HashSet<String>,
    params: Vec<String>,
}

pub fn stated_names(params: &[(String, Option<String>)], body: &[Stmt]) -> HashSet<String> {
    let mut stated: HashSet<String> = params.iter().filter(|(_, t)| t.is_some()).map(|(p, _)| p.clone()).collect();
    stated_in(body, &mut stated);
    stated
}

fn stated_in(stmts: &[Stmt], stated: &mut HashSet<String>) {
    for s in stmts {
        for e in stmt_exprs(s) {
            each_closure(e, &mut |_, def, _| stated_in(&def.body, stated));
        }
        match s {
            Stmt::Let(x, Some(_), _) | Stmt::Const(x, Some(_), _) => {
                stated.insert(x.clone());
            }
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => stated_in(b, stated),
            Stmt::IfElse(_, t, e) => {
                stated_in(t, stated);
                if let Some(e) = e {
                    stated_in(e, stated);
                }
            }
            _ => {}
        }
    }
}

pub fn local_names(params: &[String], body: &[Stmt]) -> HashSet<String> {
    Locals::of(params, body).names
}

impl Locals {
    fn of(params: &[String], body: &[Stmt]) -> Locals {
        let mut locals = Locals { names: params.iter().cloned().collect(), params: params.to_vec() };
        locals.gather(body);
        locals
    }

    fn gather(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            for e in stmt_exprs(s) {
                each_closure(e, &mut |_, def, _| {
                    self.names.extend(def.params.iter().cloned());
                    self.gather(&def.body);
                });
            }
            match s {
                Stmt::Let(x, _, _) | Stmt::Const(x, _, _) | Stmt::Assign(x, _) => {
                    self.names.insert(x.clone());
                }
                Stmt::ForLoop(x, _, b) => {
                    self.names.insert(x.clone());
                    self.gather(b);
                }
                Stmt::While(_, b) => self.gather(b),
                Stmt::IfElse(_, t, e) => {
                    self.gather(t);
                    if let Some(e) = e {
                        self.gather(e);
                    }
                }
                _ => {}
            }
        }
    }
}

impl Ctx<'_> {
    fn returns(&self, of: &str, kinds: Vec<Kind>) -> Option<Kind> {
        let found = self.fn_ret.get(&variant_name(of, &kinds)).copied().map(as_resolved);
        let Some(growing) = self.growing else { return found };
        let seeded = (growing.seeded)(of, &kinds);
        growing.reached.borrow_mut().insert((of.to_string(), kinds));
        found.or(seeded.then_some(Kind::Num))
    }
}

pub struct Growing<'a> {
    pub reached: RefCell<HashSet<Call>>,
    pub seeded: &'a dyn Fn(&str, &[Kind]) -> bool,
}

pub struct Resolved {
    pub var_kinds: HashMap<String, Kind>,
    pub ret_kind: Kind,
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_with(
    of: &str,
    params: &[String],
    param_kinds: &[Kind],
    body: &[Stmt],
    fn_ret: &HashMap<String, Kind>,
    layouts: &RefCell<LayoutRegistry>,
    growing: Option<&Growing>,
    scope: &Scope,
) -> Option<Resolved> {
    let locals = Locals::of(params, body);
    let ctx = Ctx { fn_ret, layouts, growing, own: Some((of, param_kinds)), nests_itself: Cell::new(false), locals: Some(&locals), values: Cell::new(false), scope: Some(scope) };
    let mut vars: HashMap<String, Kind> =
        params.iter().zip(param_kinds).map(|(p, &k)| (p.clone(), k)).collect();

    for name in unset_reads(params, body, &locals) {
        vars.insert(name, Kind::Value);
    }
    let cap = 1 + 2 * count_assigns(body);
    settle(body, &mut vars, &ctx, cap)?;
    let mut empties = Vec::new();
    empty_targets(body, &mut empties);
    let unfilled: Vec<String> = empties.into_iter().filter(|x| !vars.contains_key(x)).collect();
    if !unfilled.is_empty() {
        for x in unfilled {
            vars.insert(x, Kind::NumArray);
        }
        settle(body, &mut vars, &ctx, cap)?;
    }

    for name in super::dynlower::mentioned_names(body) {
        if let Some(kind) = scope.global(&name).filter(|_| !locals.names.contains(&name)) {
            vars.insert(name, kind);
        }
    }
    let ret_kind = match validate_ret(body, &vars, &ctx)? {
        Kind::Value => scope.assumed.get(&variant_name(of, param_kinds)).copied().unwrap_or(Kind::Value),
        settled => settled,
    };
    validate_stmts(body, &vars, &ctx)?;
    if ctx.nests_itself.get() && ret_kind != layouts.borrow_mut().itself() {
        return None;
    }
    Some(Resolved { var_kinds: vars, ret_kind })
}

fn unset_reads(params: &[String], body: &[Stmt], locals: &Locals) -> HashSet<String> {
    let mut assigned: HashSet<String> = params.iter().cloned().collect();
    let mut unset = HashSet::new();
    unset_in(body, &mut assigned, locals, &mut unset);
    unset
}

fn unset_in(stmts: &[Stmt], assigned: &mut HashSet<String>, locals: &Locals, unset: &mut HashSet<String>) -> bool {
    for s in stmts {
        match s {
            Stmt::Let(x, _, e) | Stmt::Const(x, _, e) | Stmt::Assign(x, e) => {
                read_before_set(e, assigned, locals, unset);
                assigned.insert(x.clone());
            }
            Stmt::ExprStmt(e) => read_before_set(e, assigned, locals, unset),
            Stmt::Return(e) => {
                read_before_set(e, assigned, locals, unset);
                return true;
            }
            Stmt::PathAssign(target, e) => {
                read_before_set(target, assigned, locals, unset);
                read_before_set(e, assigned, locals, unset);
            }
            Stmt::While(c, b) => {
                read_before_set(c, assigned, locals, unset);
                unset_in(b, &mut assigned.clone(), locals, unset);
            }
            Stmt::ForLoop(x, it, b) => {
                read_before_set(it, assigned, locals, unset);
                let mut inner = assigned.clone();
                inner.insert(x.clone());
                unset_in(b, &mut inner, locals, unset);
            }
            Stmt::IfElse(c, t, f) => {
                read_before_set(c, assigned, locals, unset);
                let mut then = assigned.clone();
                let then_ends = unset_in(t, &mut then, locals, unset);
                let mut otherwise = assigned.clone();
                let otherwise_ends = f.as_ref().is_some_and(|f| unset_in(f, &mut otherwise, locals, unset));
                *assigned = match (then_ends, otherwise_ends) {
                    (true, true) => return true,
                    (true, false) => otherwise,
                    (false, true) => then,
                    (false, false) => then.intersection(&otherwise).cloned().collect(),
                };
            }
            _ => {}
        }
    }
    false
}

fn read_before_set(e: &Expr, assigned: &HashSet<String>, locals: &Locals, unset: &mut HashSet<String>) {
    match e {
        Expr::Ident(x) if locals.names.contains(x) && !assigned.contains(x) => {
            unset.insert(x.clone());
        }
        Expr::Lambda(def) => {
            let mut inner = assigned.clone();
            inner.extend(def.params.iter().cloned());
            unset_in(&def.body, &mut inner, locals, unset);
        }
        _ => {
            super::cut::rebuild(e, &mut |child| {
                read_before_set(child, assigned, locals, unset);
                Expr::Bool(false)
            });
        }
    }
}

fn calls_itself(e: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> bool {
    let (Expr::Call(name, args), Some((own, kinds))) = (e, ctx.own) else { return false };
    if name != own {
        return false;
    }
    match args.iter().map(|a| expr_kind(a, vars, ctx)).collect::<Option<Vec<Kind>>>() {
        Some(given) if given.as_slice() == kinds => {
            ctx.returns(name, given);
            true
        }
        _ => false,
    }
}

pub fn constant_index(e: &Expr) -> Option<i64> {
    match e {
        Expr::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => Some(*n as i64),
        Expr::UnaryOp(Op::Neg, a) => constant_index(a).map(|k| -k),
        _ => None,
    }
}

fn settle(body: &[Stmt], vars: &mut HashMap<String, Kind>, ctx: &Ctx, cap: usize) -> Option<()> {
    for _ in 0..cap {
        let mut changed = false;
        let mut conflict = false;
        learn_stmts(body, vars, ctx, &mut changed, &mut conflict);
        if conflict {
            return None;
        }
        if !changed {
            break;
        }
    }
    Some(())
}

pub fn kind_in(
    e: &Expr,
    vars: &HashMap<String, Kind>,
    fn_ret: &HashMap<String, Kind>,
    layouts: &RefCell<LayoutRegistry>,
) -> Option<Kind> {
    let globals = Locals::default();
    expr_kind(e, vars, &Ctx { fn_ret, layouts, growing: None, own: None, nests_itself: Cell::new(false), locals: Some(&globals), values: Cell::new(false), scope: None })
}

pub fn globals_read(params: &[String], body: &[Stmt], vars: &HashMap<String, Kind>, globals: &HashMap<String, Kind>) -> Vec<String> {
    let locals = Locals::of(params, body);
    let mut read: Vec<String> = vars.keys().filter(|name| globals.contains_key(*name) && !locals.names.contains(*name)).cloned().collect();
    read.sort();
    read
}

pub fn holds_values(body: &[Stmt], vars: &HashMap<String, Kind>, fn_ret: &HashMap<String, Kind>, layouts: &RefCell<LayoutRegistry>) -> bool {
    if vars.values().any(|k| *k == Kind::Value) {
        return true;
    }
    let globals = Locals::default();
    let ctx = Ctx { fn_ret, layouts, growing: None, own: None, nests_itself: Cell::new(false), locals: Some(&globals), values: Cell::new(false), scope: None };
    let resolved: HashMap<String, Kind> = vars.iter().map(|(name, &kind)| (name.clone(), as_resolved(kind))).collect();
    let _ = validate_ret(body, &resolved, &ctx);
    let _ = validate_stmts(body, &resolved, &ctx);
    ctx.values.get()
}

pub fn as_resolved(kind: Kind) -> Kind {
    match kind {
        Kind::Int => Kind::Num,
        Kind::IntArray(_) => Kind::NumArray,
        other => other,
    }
}

fn expr_kind(e: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    let kind = kind_of_expr(e, vars, ctx);
    if kind == Some(Kind::Value) {
        ctx.values.set(true);
    }
    kind
}

fn kind_of_expr(e: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    match e {
        Expr::Num(_) => Some(Kind::Num),
        Expr::Bool(_) => Some(Kind::Bool),
        Expr::Str(_) => Some(Kind::Str),
        Expr::Ident(x) => ident_kind(x, vars, ctx),
        Expr::UnaryOp(Op::Neg, a) => Some(match expr_kind(a, vars, ctx)? {
            Kind::Num => Kind::Num,
            _ => Kind::Value,
        }),
        Expr::UnaryOp(Op::Not, a) => Some(match expr_kind(a, vars, ctx)? {
            Kind::Num | Kind::Bool => Kind::Bool,
            _ => Kind::Value,
        }),
        Expr::BinOp(op, a, b) => {
            let ka = expr_kind(a, vars, ctx)?;
            let kb = expr_kind(b, vars, ctx)?;
            Some(binop_kind(*op, ka, kb).unwrap_or(Kind::Value))
        }
        Expr::Array(xs) => {
            if !xs.is_empty() && xs.iter().all(|x| calls_itself(x, vars, ctx)) {
                ctx.nests_itself.set(true);
                return Some(ctx.layouts.borrow_mut().itself());
            }
            let kinds = xs.iter().map(|x| expr_kind(x, vars, ctx)).collect::<Option<Vec<Kind>>>()?;
            Some(match kinds.split_first() {
                None => Kind::NumArray,
                Some((first, rest)) if rest.iter().all(|k| k == first) => {
                    ctx.layouts.borrow_mut().array_of(*first).unwrap_or(Kind::Value)
                }
                Some(_) if kinds.iter().all(|k| matches!(k, Kind::Num | Kind::Str | Kind::Bool)) => {
                    ctx.layouts.borrow_mut().tuple(kinds)
                }
                Some(_) => Kind::Value,
            })
        }
        Expr::Index(a, i) => {
            let ka = expr_kind(a, vars, ctx)?;
            let ki = expr_kind(i, vars, ctx)?;
            match (ka, ki) {
                (Kind::Value, _) | (_, Kind::Value) => Some(Kind::Value),
                _ => index_kind(ka, ki, i, ctx).or_else(|| indexable(ka).then_some(Kind::Value)),
            }
        }
        Expr::Struct(fields) => {
            let kinds = fields.iter().map(|(_, fe)| expr_kind(fe, vars, ctx)).collect::<Option<Vec<Kind>>>()?;
            Some(struct_kind(fields, kinds, ctx).unwrap_or(Kind::Value))
        }
        Expr::Field(target, name) => match expr_kind(target, vars, ctx)? {
            Kind::Struct(lid) => ctx.layouts.borrow().field(lid, name).map(|(_, k)| k),
            Kind::Value => Some(Kind::Value),
            _ => None,
        },
        Expr::Call(name, args) if typed_higher(name, args).is_some() => {
            let (higher, def) = typed_higher(name, args)?;
            match higher_kind(higher, def, args, vars, ctx) {
                Some(kind) => Some(kind),
                None if !indexable(expr_kind(&args[0], vars, ctx)?) => None,
                None => settled(e, vars, ctx).then_some(Kind::Value),
            }
        }
        Expr::Call(name, args) => {
            let kinds = args.iter().map(|a| expr_kind(a, vars, ctx)).collect::<Option<Vec<Kind>>>()?;
            if is_free_builtin(name) && matches!(kinds.first(), Some(Kind::Struct(_) | Kind::Value | Kind::Handle)) {
                return None;
            }
            if kinds.contains(&Kind::Value) {
                return Some(Kind::Value);
            }
            if is_numeric_builtin(name) || name == super::inline::INLINED_DEPTH || name == super::lower::EXACT_DIV {
                Some(Kind::Num)
            } else {
                let found = ctx.returns(name, kinds.clone())
                    .or_else(|| array_builtin(name, &kinds, ctx))
                    .or_else(|| value_builtin(name, &kinds));
                match (found, ctx.locals) {
                    (Some(kind), _) => Some(kind),
                    (None, Some(_)) if ctx.scope.is_none_or(|scope| !scope.untyped.contains(name) || scope.pure.contains(name)) => Some(Kind::Value),
                    (None, _) => None,
                }
            }
        }
        Expr::Path { segments, type_args, args: Some(args) }
            if segments.first().map(|s| s.as_str()) == Some("crate") =>
        {
            for a in args {
                expr_kind(a, vars, ctx)?;
            }
            let m = acord_scion::crate_shim::mangle_with(&segments[1..], type_args);
            ctx.fn_ret.get(&m).copied()
        }
        _ => settled(e, vars, ctx).then_some(Kind::Value),
    }
}

fn ident_kind(x: &str, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    if let Some(&kind) = vars.get(x) {
        return Some(kind);
    }
    if builtin_constant(x).is_some() {
        return Some(Kind::Num);
    }
    match ctx.locals {
        Some(locals) if !locals.names.contains(x) => Some(ctx.scope.and_then(|scope| scope.global(x)).unwrap_or(Kind::Value)),
        _ => None,
    }
}

fn settled(e: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> bool {
    let Some(locals) = ctx.locals else { return false };
    super::dynlower::mentioned_in(e).iter().all(|n| vars.contains_key(n) || !locals.names.contains(n))
}

fn indexable(kind: Kind) -> bool {
    !matches!(kind, Kind::Num | Kind::Int | Kind::Bool | Kind::Unit | Kind::Handle)
}

fn index_kind(ka: Kind, ki: Kind, i: &Expr, ctx: &Ctx) -> Option<Kind> {
    if let Kind::Tuple(id) = ka {
        let layouts = ctx.layouts.borrow();
        let kinds = layouts.tuple_kinds(id);
        let at = constant_index(i)?;
        let at = if at < 0 { kinds.len() as i64 + at } else { at };
        return kinds.get(usize::try_from(at).ok()?).copied();
    }
    if ki != Kind::Num {
        return None;
    }
    if ka == Kind::Str {
        return Some(Kind::Str);
    }
    ctx.layouts.borrow().element(ka)
}

fn struct_kind(fields: &[(String, Expr)], kinds: Vec<Kind>, ctx: &Ctx) -> Option<Kind> {
    let mut layout: Vec<(String, Kind)> = Vec::with_capacity(fields.len());
    for ((name, _), k) in fields.iter().zip(kinds) {
        if layout.iter().any(|(n, _)| n == name) || !matches!(k, Kind::Num | Kind::Bool | Kind::Str | Kind::Struct(_)) {
            return None;
        }
        layout.push((name.clone(), k));
    }
    Some(Kind::Struct(ctx.layouts.borrow_mut().intern(layout)))
}

pub(super) fn value_builtin(name: &str, kinds: &[Kind]) -> Option<Kind> {
    match (VALUE_BUILTINS.contains(&name), kinds) {
        (true, [kind @ (Kind::NumArray | Kind::IntArray(_) | Kind::StrArray | Kind::BoolArray)]) => Some(*kind),
        _ => None,
    }
}

fn higher_params(higher: TypedHigher, args: &[Expr], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Vec<Kind>> {
    Some(match higher {
        TypedHigher::Fold => vec![expr_kind(&args[1], vars, ctx).filter(|k| *k == Kind::Num)?, Kind::Num],
        TypedHigher::Reduce => vec![Kind::Num, Kind::Num],
        _ => vec![Kind::Num],
    })
}

fn higher_kind(higher: TypedHigher, def: &LambdaDef, args: &[Expr], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    if expr_kind(&args[0], vars, ctx)? != Kind::NumArray {
        return None;
    }
    let params = higher_params(higher, args, vars, ctx)?;
    if def.params.iter().zip(&params).any(|(p, k)| vars.get(p) != Some(k)) {
        return None;
    }
    let body = closure_kind(def, vars, ctx)?;
    match higher {
        TypedHigher::Map => match body {
            Kind::Num => Some(Kind::NumArray),
            Kind::Bool => Some(Kind::BoolArray),
            _ => None,
        },
        TypedHigher::Filter => matches!(body, Kind::Num | Kind::Bool).then_some(Kind::NumArray),
        TypedHigher::All | TypedHigher::Any => matches!(body, Kind::Num | Kind::Bool).then_some(Kind::Bool),
        TypedHigher::Fold | TypedHigher::Reduce => (body == Kind::Num).then_some(Kind::Num),
    }
}

fn closure_kind(def: &LambdaDef, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    let kind = validate_ret(&def.body, vars, ctx)?;
    validate_stmts(&def.body, vars, ctx)?;
    Some(kind)
}

pub fn closure_result(def: &LambdaDef, vars: &HashMap<String, Kind>, fn_ret: &HashMap<String, Kind>, layouts: &RefCell<LayoutRegistry>) -> Option<Kind> {
    let globals = Locals::default();
    closure_kind(def, vars, &Ctx { fn_ret, layouts, growing: None, own: None, nests_itself: Cell::new(false), locals: Some(&globals), values: Cell::new(false), scope: None })
}
fn each_closure<'e>(e: &'e Expr, f: &mut dyn FnMut(TypedHigher, &'e LambdaDef, &'e [Expr])) {
    match e {
        Expr::Call(name, args) => {
            if let Some((higher, def)) = typed_higher(name, args) {
                f(higher, def, args);
            }
            args.iter().for_each(|a| each_closure(a, f));
        }
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
            each_closure(a, f);
            each_closure(b, f);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => each_closure(a, f),
        Expr::Array(xs) => xs.iter().for_each(|x| each_closure(x, f)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| each_closure(v, f)),
        Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| each_closure(a, f)),
        _ => {}
    }
}

fn stmt_exprs(s: &Stmt) -> Vec<&Expr> {
    match s {
        Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => vec![e],
        Stmt::While(c, _) | Stmt::IfElse(c, _, _) | Stmt::ForLoop(_, c, _) => vec![c],
        Stmt::PathAssign(target, e) => vec![target, e],
        _ => Vec::new(),
    }
}

fn learn_closures(s: &Stmt, vars: &mut HashMap<String, Kind>, ctx: &Ctx, changed: &mut bool, conflict: &mut bool) {
    for e in stmt_exprs(s) {
        let mut found: Vec<(TypedHigher, &LambdaDef, &[Expr])> = Vec::new();
        each_closure(e, &mut |higher, def, args| found.push((higher, def, args)));
        for (higher, def, args) in found {
            if let Some(kinds) = higher_params(higher, args, vars, ctx) {
                for (p, k) in def.params.iter().zip(kinds) {
                    learn_kind(p, k, vars, ctx, changed, conflict);
                }
            }
            learn_stmts(&def.body, vars, ctx, changed, conflict);
            if *conflict {
                return;
            }
        }
    }
}

fn binop_kind(op: Op, a: Kind, b: Kind) -> Option<Kind> {
    match op {
        Op::And | Op::Or => Some(Kind::Bool),
        Op::Eq | Op::Neq => matches!(
            (a, b),
            (Kind::Num, Kind::Num) | (Kind::Bool, Kind::Bool) | (Kind::Str, Kind::Str)
        )
        .then_some(Kind::Bool),
        Op::Lt | Op::Gt | Op::Lte | Op::Gte => {
            (a == Kind::Num && b == Kind::Num).then_some(Kind::Bool)
        }
        Op::Add => match (a, b) {
            (Kind::Num, Kind::Num) => Some(Kind::Num),
            (Kind::Str, Kind::Str)
            | (Kind::Str, Kind::Num)
            | (Kind::Num, Kind::Str)
            | (Kind::Str, Kind::Bool)
            | (Kind::Bool, Kind::Str) => Some(Kind::Str),
            _ => None,
        },
        Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Pow => {
            (a == Kind::Num && b == Kind::Num).then_some(Kind::Num)
        }
        _ => None,
    }
}

fn learn_stmts(
    stmts: &[Stmt],
    vars: &mut HashMap<String, Kind>,
    ctx: &Ctx,
    changed: &mut bool,
    conflict: &mut bool,
) {
    for s in stmts {
        learn_closures(s, vars, ctx, changed, conflict);
        if *conflict {
            return;
        }
        match s {
            Stmt::Let(x, ann, e) | Stmt::Const(x, ann, e) => {
                if ann.is_some() && held_annotation(ann.as_deref()).is_none() {
                    *conflict = true;
                    return;
                }
                learn_var(x, e, vars, ctx, changed, conflict);
            }
            Stmt::Assign(x, _) if ctx.scope.is_some_and(|scope| scope.declared.contains(x)) => {
                *conflict = true;
                return;
            }
            Stmt::Assign(x, e) => learn_var(x, e, vars, ctx, changed, conflict),
            Stmt::While(_, b) => learn_stmts(b, vars, ctx, changed, conflict),
            Stmt::IfElse(_, t, e) => {
                learn_stmts(t, vars, ctx, changed, conflict);
                if let Some(e) = e {
                    learn_stmts(e, vars, ctx, changed, conflict);
                }
            }
            Stmt::ForLoop(v, iter, b) => {
                if let Some(ek) = for_elem_kind(iter, vars, ctx) {
                    learn_kind(v, ek, vars, ctx, changed, conflict);
                }
                learn_stmts(b, vars, ctx, changed, conflict);
            }
            _ => {}
        }
        if *conflict {
            return;
        }
    }
}

fn given_kind(ctx: &Ctx, x: &str) -> Option<Kind> {
    let at = ctx.locals?.params.iter().position(|p| p == x)?;
    ctx.own.and_then(|(_, kinds)| kinds.get(at).copied())
}

pub fn boxes_on_entry(given: Option<Kind>) -> bool {
    matches!(given, Some(Kind::Num | Kind::Bool))
}

fn learn_var(x: &str, e: &Expr, vars: &mut HashMap<String, Kind>, ctx: &Ctx, changed: &mut bool, conflict: &mut bool) {
    learn_pushes(e, vars, ctx, changed);
    if is_empty_array(e) {
        return;
    }
    if let Some(k) = expr_kind(e, vars, ctx) {
        learn_kind(x, k, vars, ctx, changed, conflict);
    }
}

fn learn_kind(x: &str, k: Kind, vars: &mut HashMap<String, Kind>, ctx: &Ctx, changed: &mut bool, conflict: &mut bool) {
    let learned = match vars.get(x) {
        None => k,
        Some(&prev) if prev == k => return,
        Some(_) if ctx.locals.is_some_and(|l| l.params.iter().any(|p| p == x)) && !boxes_on_entry(given_kind(ctx, x)) => {
            *conflict = true;
            return;
        }
        Some(_) => Kind::Value,
    };
    if vars.insert(x.to_string(), learned) != Some(learned) {
        *changed = true;
    }
}

pub fn array_of(elem: Kind) -> Option<Kind> {
    match elem {
        Kind::Num => Some(Kind::NumArray),
        Kind::Int => Some(Kind::IntArray(Stored::I64)),
        Kind::Str => Some(Kind::StrArray),
        Kind::Bool => Some(Kind::BoolArray),
        _ => None,
    }
}

fn array_builtin(name: &str, kinds: &[Kind], ctx: &Ctx) -> Option<Kind> {
    match (name, kinds) {
        ("range", [Kind::Num, Kind::Num]) => Some(Kind::NumArray),
        ("push", [array, elem]) => (ctx.layouts.borrow().element(*array) == Some(*elem)).then_some(*array),
        _ => None,
    }
}

pub fn is_empty_array(e: &Expr) -> bool {
    matches!(e, Expr::Array(xs) if xs.is_empty())
}

fn learn_pushes(e: &Expr, vars: &mut HashMap<String, Kind>, ctx: &Ctx, changed: &mut bool) {
    let mut found: Vec<(String, Kind)> = Vec::new();
    each_push(e, &mut |target, value| {
        if let Expr::Ident(name) = target
            && !vars.contains_key(name)
            && let Some(elem) = expr_kind(value, vars, ctx)
            && let Some(kind) = ctx.layouts.borrow_mut().array_of(elem)
        {
            found.push((name.clone(), kind));
        }
    });
    for (name, kind) in found {
        if let Entry::Vacant(slot) = vars.entry(name) {
            slot.insert(kind);
            *changed = true;
        }
    }
}

fn each_push<'e>(e: &'e Expr, f: &mut dyn FnMut(&'e Expr, &'e Expr)) {
    match e {
        Expr::Call(name, args) => {
            if name == "push" && args.len() == 2 {
                f(&args[0], &args[1]);
            }
            args.iter().for_each(|a| each_push(a, f));
        }
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            each_push(a, f);
            each_push(b, f);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) => each_push(a, f),
        Expr::Array(xs) => xs.iter().for_each(|x| each_push(x, f)),
        _ => {}
    }
}

fn empty_targets(stmts: &[Stmt], out: &mut Vec<String>) {
    for s in stmts {
        match s {
            Stmt::Let(x, _, e) | Stmt::Assign(x, e) if is_empty_array(e) => out.push(x.clone()),
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => empty_targets(b, out),
            Stmt::IfElse(_, t, e) => {
                empty_targets(t, out);
                if let Some(e) = e {
                    empty_targets(e, out);
                }
            }
            _ => {}
        }
    }
}

fn validate_ret(stmts: &[Stmt], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    let mut ret: Option<Kind> = None;
    collect_ret(stmts, vars, ctx, &mut ret)?;
    let tail = tail_kind(stmts, vars, ctx, ret)?;
    match ret {
        Some(k) if k != tail => Some(Kind::Value),
        _ => Some(tail),
    }
}

fn holds_elements(kind: Kind) -> bool {
    matches!(kind, Kind::NumArray | Kind::IntArray(_) | Kind::StrArray | Kind::BoolArray | Kind::Array(_))
}

fn collect_ret(
    stmts: &[Stmt],
    vars: &HashMap<String, Kind>,
    ctx: &Ctx,
    ret: &mut Option<Kind>,
) -> Option<()> {
    for s in stmts {
        match s {
            Stmt::Return(e) if is_empty_array(e) => {}
            Stmt::Return(e) => {
                let k = expr_kind(e, vars, ctx)?;
                match ret {
                    Some(prev) if *prev != k => *ret = Some(Kind::Value),
                    _ => *ret = Some(k),
                }
            }
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => collect_ret(b, vars, ctx, ret)?,
            Stmt::IfElse(_, t, e) => {
                collect_ret(t, vars, ctx, ret)?;
                if let Some(e) = e {
                    collect_ret(e, vars, ctx, ret)?;
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn tail_kind(stmts: &[Stmt], vars: &HashMap<String, Kind>, ctx: &Ctx, ret: Option<Kind>) -> Option<Kind> {
    match stmts.last()? {
        Stmt::Return(e) | Stmt::ExprStmt(e) if is_empty_array(e) => Some(ret.filter(|k| holds_elements(*k)).unwrap_or(Kind::NumArray)),
        Stmt::Return(e) | Stmt::ExprStmt(e) => expr_kind(e, vars, ctx),
        Stmt::IfElse(_, t, Some(e)) => {
            let kt = tail_kind(t, vars, ctx, ret)?;
            let ke = tail_kind(e, vars, ctx, ret)?;
            Some(if kt == ke { kt } else { Kind::Value })
        }
        _ => None,
    }
}

fn validate_stmts(stmts: &[Stmt], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
    for s in stmts {
        match s {
            Stmt::Let(_, ann, e) | Stmt::Const(_, ann, e) => {
                let kind = expr_kind(e, vars, ctx)?;
                if ann.is_some() && held_annotation(ann.as_deref()).map(Kind::held) != Some(kind) {
                    return None;
                }
            }
            Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
                expr_kind(e, vars, ctx)?;
            }
            Stmt::While(c, b) => {
                cond_ok(c, vars, ctx)?;
                validate_stmts(b, vars, ctx)?;
            }
            Stmt::IfElse(c, t, e) => {
                cond_ok(c, vars, ctx)?;
                validate_stmts(t, vars, ctx)?;
                if let Some(e) = e {
                    validate_stmts(e, vars, ctx)?;
                }
            }
            Stmt::ForLoop(_, it, b) => {
                range_ok(it, vars, ctx)?;
                validate_stmts(b, vars, ctx)?;
            }
            Stmt::PathAssign(Expr::Index(root, at), e) => {
                let Expr::Ident(name) = &**root else { return None };
                let elem = ctx.layouts.borrow().element(*vars.get(name)?)?;
                (expr_kind(at, vars, ctx)? == Kind::Num && expr_kind(e, vars, ctx)? == elem).then_some(())?;
            }
            _ => return None,
        }
    }
    Some(())
}

fn cond_ok(c: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
    matches!(expr_kind(c, vars, ctx)?, Kind::Num | Kind::Bool | Kind::Value).then_some(())
}

fn range_ok(it: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
    if for_elem_kind(it, vars, ctx)? == Kind::Value {
        return Some(());
    }
    match it {
        Expr::Range(a, b) => {
            (expr_kind(a, vars, ctx)? == Kind::Num && expr_kind(b, vars, ctx)? == Kind::Num)
                .then_some(())
        }
        Expr::Call(name, args) if name == "range" && args.len() == 2 => {
            (expr_kind(&args[0], vars, ctx)? == Kind::Num
                && expr_kind(&args[1], vars, ctx)? == Kind::Num)
                .then_some(())
        }
        _ => {
            let kind = expr_kind(it, vars, ctx)?;
            ctx.layouts.borrow().element(kind).map(|_| ())
        }
    }
}

fn for_elem_kind(iter: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    let ends = match iter {
        Expr::Range(a, b) => Some([&**a, &**b]),
        Expr::Call(name, args) if name == "range" && args.len() == 2 => Some([&args[0], &args[1]]),
        _ => None,
    };
    if let Some(ends) = ends {
        let kinds = ends.map(|e| expr_kind(e, vars, ctx));
        return Some(match kinds {
            [Some(Kind::Value), Some(_)] | [Some(_), Some(Kind::Value)] => Kind::Value,
            _ => Kind::Num,
        });
    }
    let kind = expr_kind(iter, vars, ctx)?;
    Some(ctx.layouts.borrow().element(kind).unwrap_or(Kind::Value))
}

fn count_assigns(stmts: &[Stmt]) -> usize {
    let mut n = 0;
    for s in stmts {
        for e in stmt_exprs(s) {
            each_closure(e, &mut |_, def, _| n += def.params.len() + count_assigns(&def.body));
        }
        match s {
            Stmt::Let(..) | Stmt::Const(..) | Stmt::Assign(..) => n += 1,
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => n += count_assigns(b),
            Stmt::IfElse(_, t, e) => {
                n += count_assigns(t);
                if let Some(e) = e {
                    n += count_assigns(e);
                }
            }
            _ => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::parse_program;

    fn body_of(src: &str) -> (Vec<String>, Vec<Stmt>) {
        let stmts = parse_program(src).unwrap();
        match &stmts[0] {
            Stmt::FnDef { params, body, .. } => {
                (params.iter().map(|(p, _)| p.clone()).collect(), body.clone())
            }
            _ => panic!("not a fn"),
        }
    }

    fn resolve(
        params: &[String],
        body: &[Stmt],
        fn_ret: &HashMap<String, Kind>,
        layouts: &RefCell<LayoutRegistry>,
    ) -> Option<Resolved> {
        resolve_with("", params, &vec![Kind::Num; params.len()], body, fn_ret, layouts, None, &Scope { untyped: &HashSet::new(), pure: &HashSet::new(), globals: &HashMap::new(), declared: &HashSet::new(), assumed: Rc::default() })
    }

    fn ret_kind(src: &str) -> Option<Kind> {
        let (params, body) = body_of(src);
        let layouts = RefCell::new(LayoutRegistry::default());
        resolve(&params, &body, &HashMap::new(), &layouts).map(|r| r.ret_kind)
    }

    fn named(
        src: &str,
        kinds: impl FnOnce(&mut LayoutRegistry) -> Vec<Kind>,
        fn_ret: &[(&str, Kind)],
    ) -> (Option<Kind>, RefCell<LayoutRegistry>) {
        let stmts = parse_program(src).unwrap();
        let Stmt::FnDef { name, params, body, .. } = &stmts[0] else { panic!("not a fn") };
        let params: Vec<String> = params.iter().map(|(p, _)| p.clone()).collect();
        let layouts = RefCell::new(LayoutRegistry::default());
        let kinds = kinds(&mut layouts.borrow_mut());
        let fn_ret: HashMap<String, Kind> = fn_ret.iter().map(|(n, k)| (n.to_string(), *k)).collect();
        let ret = resolve_with(name, &params, &kinds, body, &fn_ret, &layouts, None, &Scope { untyped: &HashSet::new(), pure: &HashSet::new(), globals: &HashMap::new(), declared: &HashSet::new(), assumed: Rc::default() }).map(|r| r.ret_kind);
        (ret, layouts)
    }

    const ROWS: &str = "fn rows(n) {\n    let a = []\n    let i = 0\n    while (i < n) {\n        let row = []\n        row = push(row, 1.0)\n        a = push(a, row)\n        i = i + 1\n    }\n    return a\n}";
    const NUMBERS: &str = "fn rows(n) {\n    let a = []\n    let i = 0\n    while (i < n) {\n        a = push(a, 1.0)\n        i = i + 1\n    }\n    return a\n}";

    #[test]
    fn arrays_pushed_onto_an_empty_array_make_an_array_of_arrays_and_numbers_an_array_of_numbers() {
        let (ret, layouts) = named(ROWS, |_| vec![Kind::Num], &[]);
        assert_eq!(ret, layouts.borrow_mut().array_of(Kind::NumArray));
        assert_eq!(named(NUMBERS, |_| vec![Kind::Num], &[]).0, Some(Kind::NumArray));
    }

    const TREE: &str = "fn tree(d) {\n    if (d > 0) { return [tree(d - 1), tree(d - 1)] }\n    return []\n}";
    const COUNTS: &str = "fn count(d) {\n    if (d > 0) {\n        let t = [count(d - 1), count(d - 1)]\n        return len(t)\n    }\n    return 0\n}";
    const CHECK: &str = "fn check(t) {\n    if (len(t) == 0) { return 1 }\n    return 1 + check(t[0]) + check(t[1])\n}";

    #[test]
    fn an_array_of_a_functions_own_results_and_an_empty_one_are_an_array_of_itself() {
        let (ret, layouts) = named(TREE, |_| vec![Kind::Num], &[]);
        let itself = layouts.borrow_mut().itself();
        assert_eq!(ret, Some(itself));
        assert_eq!(layouts.borrow().element(itself), Some(itself));
        assert_eq!(named(COUNTS, |_| vec![Kind::Num], &[]).0, None);
    }

    #[test]
    fn an_element_of_an_array_of_itself_is_that_array() {
        let (ret, _) = named(CHECK, |layouts| vec![layouts.itself()], &[("check<Array(0)>", Kind::Num)]);
        assert_eq!(ret, Some(Kind::Num));
    }

    const PAIR: &str = "fn pair(s, n) {\n    return [s + \"x\", n * 2]\n}";
    const SECOND: &str = "fn second(t) {\n    return t[1] + 1\n}";
    const AT: &str = "fn at(t, i) {\n    return t[i]\n}";

    #[test]
    fn mixed_values_in_a_literal_are_a_tuple_read_at_constant_places_only() {
        let (ret, layouts) = named(PAIR, |_| vec![Kind::Str, Kind::Num], &[]);
        assert_eq!(ret, Some(layouts.borrow_mut().tuple(vec![Kind::Str, Kind::Num])));
        let tuple = |layouts: &mut LayoutRegistry| layouts.tuple(vec![Kind::Str, Kind::Num]);
        assert_eq!(named(SECOND, |layouts| vec![tuple(layouts)], &[]).0, Some(Kind::Num));
        assert_eq!(named(AT, |layouts| vec![tuple(layouts), Kind::Num], &[]).0, Some(Kind::Value));
    }

    #[test]
    fn numeric_fn_resolves_num() {
        assert_eq!(ret_kind("fn f(x) {\n    return x * x + 1\n}"), Some(Kind::Num));
    }

    #[test]
    fn comparison_fn_resolves_bool() {
        assert_eq!(ret_kind("fn f(x) {\n    return x > 0\n}"), Some(Kind::Bool));
    }

    #[test]
    fn string_literal_return_resolves_str() {
        assert_eq!(ret_kind("fn f(x) {\n    return \"hi\"\n}"), Some(Kind::Str));
    }

    #[test]
    fn concat_with_number_resolves_str() {
        assert_eq!(ret_kind("fn label(n) {\n    return \"row \" + n\n}"), Some(Kind::Str));
    }

    #[test]
    fn number_plus_string_resolves_str() {
        assert_eq!(ret_kind("fn label(n) {\n    return n + \" items\"\n}"), Some(Kind::Str));
    }

    #[test]
    fn string_var_reassigned_resolves_str() {
        assert_eq!(
            ret_kind("fn f(n) {\n    let s = \"a\"\n    s = s + n\n    return s\n}"),
            Some(Kind::Str)
        );
    }

    #[test]
    fn a_variable_assigned_two_kinds_is_a_value() {
        assert_eq!(ret_kind("fn f(x) {\n    let s = \"a\"\n    s = 5\n    return s\n}"), Some(Kind::Value));
        assert_eq!(ret_kind("fn f(x) {\n    let s = \"a\"\n    s = \"b\"\n    return s\n}"), Some(Kind::Str));
    }

    #[test]
    fn a_function_returning_two_kinds_returns_a_value() {
        assert_eq!(ret_kind("fn f(x) {\n    if (x > 100) { return 1 }\n    return x > 0\n}"), Some(Kind::Value));
        assert_eq!(ret_kind("fn f(x) {\n    if (x > 100) { return x < 1 }\n    return x > 0\n}"), Some(Kind::Bool));
    }

    #[test]
    fn a_global_is_a_value() {
        assert_eq!(ret_kind("fn f(x) {\n    return x * scale\n}"), Some(Kind::Value));
        assert_eq!(ret_kind("fn f(x, scale) {\n    return x * scale\n}"), Some(Kind::Num));
    }

    #[test]
    fn a_local_read_where_it_may_not_be_set_is_a_value_and_one_set_on_every_path_is_not() {
        let read_first = "fn f(x) {\n    let i = 0\n    while (i < 3) {\n        if (i > 1) { return t }\n        let t = x * 2\n        i = i + 1\n    }\n    return 0\n}";
        assert_eq!(ret_kind(read_first), Some(Kind::Value));
        assert_eq!(ret_kind(&read_first.replace("    let i = 0\n", "    let i = 0\n    let t = 0\n")), Some(Kind::Num));
        let branches = "fn f(x) {\n    if (x > 0) {\n        let y = 1\n    } else {\n        let y = 2\n    }\n    return y\n}";
        assert_eq!(ret_kind(branches), Some(Kind::Num));
        assert_eq!(ret_kind(&branches.replace(" else {\n        let y = 2\n    }", "")), Some(Kind::Value));
        let returned = "fn f(x) {\n    if (x > 0) {\n        return 0\n    } else {\n        let y = 2\n    }\n    return y\n}";
        assert_eq!(ret_kind(returned), Some(Kind::Num));
    }

    #[test]
    fn array_return_resolves_numarray() {
        assert_eq!(ret_kind("fn f(x) {\n    return [x]\n}"), Some(Kind::NumArray));
    }

    #[test]
    fn an_operation_no_lowering_takes_is_a_value() {
        assert_eq!(ret_kind("fn f(x) {\n    return \"a\" < \"b\"\n}"), Some(Kind::Value));
        assert_eq!(ret_kind("fn f(x) {\n    return x < 2\n}"), Some(Kind::Bool));
    }

    #[test]
    fn str_equality_resolves_bool() {
        assert_eq!(ret_kind("fn f(x) {\n    let s = \"a\" + x\n    return s == \"a5\"\n}"), Some(Kind::Bool));
    }

    #[test]
    fn cross_fn_return_kind_flows() {
        let mut fn_ret = HashMap::new();
        fn_ret.insert("label".to_string(), Kind::Str);
        let (params, body) = body_of("fn g(n) {\n    return label(n)\n}");
        let layouts = RefCell::new(LayoutRegistry::default());
        assert_eq!(
            resolve(&params, &body, &fn_ret, &layouts).map(|r| r.ret_kind),
            Some(Kind::Str)
        );
    }

    #[test]
    fn struct_literal_resolves_to_a_struct_kind() {
        assert!(matches!(
            ret_kind("fn f(x) {\n    return {a: x, b: x > 0}\n}"),
            Some(Kind::Struct(_))
        ));
    }

    #[test]
    fn struct_field_read_resolves_to_field_kind() {
        assert_eq!(
            ret_kind("fn f(x) {\n    let p = {a: x, b: \"hi\"}\n    return p.b\n}"),
            Some(Kind::Str)
        );
        assert_eq!(
            ret_kind("fn f(x) {\n    let p = {a: x, b: \"hi\"}\n    return p.a\n}"),
            Some(Kind::Num)
        );
    }

    #[test]
    fn field_order_is_layout_stable_regardless_of_source_order() {
        let layouts = RefCell::new(LayoutRegistry::default());
        let (p1, b1) = body_of("fn f(x) {\n    return {a: x, b: x}\n}");
        let (p2, b2) = body_of("fn g(x) {\n    return {b: x, a: x}\n}");
        let k1 = resolve(&p1, &b1, &HashMap::new(), &layouts).unwrap().ret_kind;
        let k2 = resolve(&p2, &b2, &HashMap::new(), &layouts).unwrap().ret_kind;
        assert_eq!(k1, k2);
    }

    #[test]
    fn unknown_field_read_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    let p = {a: x}\n    return p.missing\n}"), None);
    }
}
