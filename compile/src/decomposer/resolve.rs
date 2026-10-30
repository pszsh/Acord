use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use acord_core::interp::{builtin_constant, held_annotation, typed_higher, Expr, LambdaDef, Op, Stmt, TypedHigher};

use super::arrt::Stored;
use super::lower::is_numeric_builtin;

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
            Kind::NumArray | Kind::IntArray(_) | Kind::StrArray | Kind::BoolArray | Kind::Array(_) | Kind::Tuple(_) => {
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
    pub reached: Option<&'a RefCell<HashSet<Call>>>,
    own: Option<(&'a str, &'a [Kind])>,
    nests_itself: Cell<bool>,
}

impl Ctx<'_> {
    fn returns(&self, of: &str, kinds: Vec<Kind>) -> Option<Kind> {
        let found = self.fn_ret.get(&variant_name(of, &kinds)).copied();
        if let Some(reached) = self.reached {
            reached.borrow_mut().insert((of.to_string(), kinds));
        }
        found
    }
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
    reached: Option<&RefCell<HashSet<Call>>>,
) -> Option<Resolved> {
    let ctx = Ctx { fn_ret, layouts, reached, own: Some((of, param_kinds)), nests_itself: Cell::new(false) };
    let mut vars: HashMap<String, Kind> =
        params.iter().zip(param_kinds).map(|(p, &k)| (p.clone(), k)).collect();

    let cap = 1 + count_assigns(body);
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

    let ret_kind = validate_ret(body, &vars, &ctx)?;
    validate_stmts(body, &vars, &ctx)?;
    if ctx.nests_itself.get() && ret_kind != layouts.borrow_mut().itself() {
        return None;
    }
    Some(Resolved { var_kinds: vars, ret_kind })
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
    expr_kind(e, vars, &Ctx { fn_ret, layouts, reached: None, own: None, nests_itself: Cell::new(false) })
}

fn expr_kind(e: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<Kind> {
    match e {
        Expr::Num(_) => Some(Kind::Num),
        Expr::Bool(_) => Some(Kind::Bool),
        Expr::Str(_) => Some(Kind::Str),
        Expr::Ident(x) => vars.get(x).copied().or_else(|| builtin_constant(x).map(|_| Kind::Num)),
        Expr::UnaryOp(Op::Neg, a) => (expr_kind(a, vars, ctx)? == Kind::Num).then_some(Kind::Num),
        Expr::UnaryOp(Op::Not, a) => {
            matches!(expr_kind(a, vars, ctx)?, Kind::Num | Kind::Bool).then_some(Kind::Bool)
        }
        Expr::BinOp(op, a, b) => {
            let ka = expr_kind(a, vars, ctx)?;
            let kb = expr_kind(b, vars, ctx)?;
            binop_kind(*op, ka, kb)
        }
        Expr::Array(xs) => {
            if !xs.is_empty() && xs.iter().all(|x| calls_itself(x, vars, ctx)) {
                ctx.nests_itself.set(true);
                return Some(ctx.layouts.borrow_mut().itself());
            }
            let kinds = xs.iter().map(|x| expr_kind(x, vars, ctx)).collect::<Option<Vec<Kind>>>()?;
            match kinds.split_first() {
                None => Some(Kind::NumArray),
                Some((first, rest)) if rest.iter().all(|k| k == first) => ctx.layouts.borrow_mut().array_of(*first),
                Some(_) if kinds.iter().all(|k| matches!(k, Kind::Num | Kind::Str | Kind::Bool)) => {
                    Some(ctx.layouts.borrow_mut().tuple(kinds))
                }
                Some(_) => None,
            }
        }
        Expr::Index(a, i) => {
            let ka = expr_kind(a, vars, ctx)?;
            if let Kind::Tuple(id) = ka {
                let layouts = ctx.layouts.borrow();
                let kinds = layouts.tuple_kinds(id);
                let at = constant_index(i)?;
                let at = if at < 0 { kinds.len() as i64 + at } else { at };
                return kinds.get(usize::try_from(at).ok()?).copied();
            }
            let ki = expr_kind(i, vars, ctx)?;
            if ki != Kind::Num {
                return None;
            }
            if ka == Kind::Str {
                return Some(Kind::Str);
            }
            ctx.layouts.borrow().element(ka)
        }
        Expr::Struct(fields) => {
            let mut layout = Vec::with_capacity(fields.len());
            for (name, fe) in fields {
                if layout.iter().any(|(n, _)| n == name) {
                    return None;
                }
                let k = expr_kind(fe, vars, ctx)?;
                match k {
                    Kind::Num | Kind::Bool | Kind::Str | Kind::Struct(_) => {}
                    _ => return None,
                }
                layout.push((name.clone(), k));
            }
            Some(Kind::Struct(ctx.layouts.borrow_mut().intern(layout)))
        }
        Expr::Field(target, name) => {
            let lid = match expr_kind(target, vars, ctx)? {
                Kind::Struct(lid) => lid,
                _ => return None,
            };
            ctx.layouts.borrow().field(lid, name).map(|(_, k)| k)
        }
        Expr::Call(name, args) if typed_higher(name, args).is_some() => {
            let (higher, def) = typed_higher(name, args)?;
            higher_kind(higher, def, args, vars, ctx)
        }
        Expr::Call(name, args) => {
            let kinds = args.iter().map(|a| expr_kind(a, vars, ctx)).collect::<Option<Vec<Kind>>>()?;
            if is_numeric_builtin(name) || name == super::inline::INLINED_DEPTH {
                Some(Kind::Num)
            } else {
                ctx.returns(name, kinds.clone()).or_else(|| array_builtin(name, &kinds, ctx))
            }
        }
        Expr::Path { segments, type_args, args: Some(args) }
            if segments.first().map(|s| s.as_str()) == Some("crate") =>
        {
            for a in args {
                expr_kind(a, vars, ctx)?;
            }
            let m = super::crate_shim::mangle_with(&segments[1..], type_args);
            ctx.fn_ret.get(&m).copied()
        }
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
    closure_kind(def, vars, &Ctx { fn_ret, layouts, reached: None, own: None, nests_itself: Cell::new(false) })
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
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => vec![e],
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
                    match vars.get(p) {
                        Some(&prev) if prev != k => *conflict = true,
                        Some(_) => {}
                        None => {
                            vars.insert(p.clone(), k);
                            *changed = true;
                        }
                    }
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
            Stmt::Let(x, ann, e) => {
                if ann.is_some() && held_annotation(ann.as_deref()).is_none() {
                    *conflict = true;
                    return;
                }
                learn_var(x, e, vars, ctx, changed, conflict);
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
                    match vars.get(v) {
                        Some(&prev) if prev != ek => {
                            *conflict = true;
                            return;
                        }
                        Some(_) => {}
                        None => {
                            vars.insert(v.clone(), ek);
                            *changed = true;
                        }
                    }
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

fn learn_var(
    x: &str,
    e: &Expr,
    vars: &mut HashMap<String, Kind>,
    ctx: &Ctx,
    changed: &mut bool,
    conflict: &mut bool,
) {
    learn_pushes(e, vars, ctx, changed);
    if is_empty_array(e) {
        return;
    }
    if let Some(k) = expr_kind(e, vars, ctx) {
        match vars.get(x) {
            Some(&prev) if prev != k => *conflict = true,
            Some(_) => {}
            None => {
                vars.insert(x.to_string(), k);
                *changed = true;
            }
        }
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
        Some(k) if k != tail => None,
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
                    Some(prev) if *prev != k => return None,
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
            (kt == ke).then_some(kt)
        }
        _ => None,
    }
}

fn validate_stmts(stmts: &[Stmt], vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
    for s in stmts {
        match s {
            Stmt::Let(_, ann, e) => {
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
    matches!(expr_kind(c, vars, ctx)?, Kind::Num | Kind::Bool).then_some(())
}

fn range_ok(it: &Expr, vars: &HashMap<String, Kind>, ctx: &Ctx) -> Option<()> {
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
    match iter {
        Expr::Range(_, _) => Some(Kind::Num),
        Expr::Call(name, args) if name == "range" && args.len() == 2 => Some(Kind::Num),
        _ => {
            let kind = expr_kind(iter, vars, ctx)?;
            ctx.layouts.borrow().element(kind)
        }
    }
}

fn count_assigns(stmts: &[Stmt]) -> usize {
    let mut n = 0;
    for s in stmts {
        for e in stmt_exprs(s) {
            each_closure(e, &mut |_, def, _| n += def.params.len() + count_assigns(&def.body));
        }
        match s {
            Stmt::Let(..) | Stmt::Assign(..) => n += 1,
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
        resolve_with("", params, &vec![Kind::Num; params.len()], body, fn_ret, layouts, None)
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
        let ret = resolve_with(name, &params, &kinds, body, &fn_ret, &layouts, None).map(|r| r.ret_kind);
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
        assert_eq!(named(AT, |layouts| vec![tuple(layouts), Kind::Num], &[]).0, None);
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
    fn mixed_kind_var_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    let s = \"a\"\n    s = 5\n    return s\n}"), None);
    }

    #[test]
    fn mixed_return_kinds_decline() {
        assert_eq!(
            ret_kind("fn f(x) {\n    if (x > 100) { return 1 }\n    return x > 0\n}"),
            None
        );
    }

    #[test]
    fn array_return_resolves_numarray() {
        assert_eq!(ret_kind("fn f(x) {\n    return [x]\n}"), Some(Kind::NumArray));
    }

    #[test]
    fn str_lt_declines() {
        assert_eq!(ret_kind("fn f(x) {\n    return \"a\" < \"b\"\n}"), None);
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
