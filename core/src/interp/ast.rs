use std::rc::Rc;

use super::stack::grown;

use dashu::integer::IBig;
use dashu::rational::RBig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Add, Sub, Mul, Div, Mod, Pow,
    Eq, Neq, Lt, Gt, Lte, Gte,
    And, Or, Not, Neg,
    Strip,
    BitAnd, BitOr, Xor, Shl, Shr, BitNot,
    RustDiv,
}

impl Op {
    pub fn is_bitwise(self) -> bool {
        matches!(self, Op::BitAnd | Op::BitOr | Op::Xor | Op::Shl | Op::Shr)
    }

    /// maps an operator to its overload method name.
    pub fn overload_method(self) -> Option<&'static str> {
        Some(match self {
            Op::Add => "add",
            Op::Sub => "sub",
            Op::Mul => "mul",
            Op::Div | Op::RustDiv => "div",
            Op::Mod => "rem",
            Op::Pow => "pow",
            Op::Eq => "eq",
            Op::Neq => "ne",
            Op::Lt => "lt",
            Op::Gt => "gt",
            Op::Lte => "le",
            Op::Gte => "ge",
            Op::Neg => "neg",
            Op::Not => "not",
            Op::Strip => "strip",
            Op::BitAnd => "bitand",
            Op::BitOr => "bitor",
            Op::Xor => "bitxor",
            Op::Shl => "shl",
            Op::Shr => "shr",
            Op::BitNot => "not",
            Op::And | Op::Or => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Hash)]
pub enum Stmt {
    Let(String, Option<String>, Expr),
    Const(String, Option<String>, Expr),
    Assign(String, Expr),
    PathAssign(Expr, Expr),
    While(Expr, Vec<Stmt>),
    IfElse(Expr, Vec<Stmt>, Option<Vec<Stmt>>),
    ForLoop(String, Expr, Vec<Stmt>),
    FnDef {
        name: String,
        params: Vec<(String, Option<String>)>,
        return_type: Option<String>,
        body: Vec<Stmt>,
        doc: Doc,
        public: bool,
    },
    Return(Expr),
    Use(Vec<String>, bool, Option<String>),
    Enable(String, bool),
    CellAssign {
        block: Option<String>,
        table: String,
        cell: (u32, u32),
        value: Expr,
    },
    SolveDef {
        name: String,
        params: Vec<String>,
        target_var: String,
        source_fn: String,
        source_args: Vec<String>,
        result_var: String,
    },
    ExprStmt(Expr),
    TraitDef {
        name: String,
        methods: Vec<String>,
        doc: Doc,
        public: bool,
    },
    ImplBlock {
        type_name: String,
        trait_name: Option<String>,
        methods: Vec<Stmt>,
    },
    StructDef {
        name: String,
        fields: Vec<(String, Option<String>)>,
        doc: Doc,
        public: bool,
    },
    EnumDef {
        name: String,
        variants: Vec<String>,
        doc: Doc,
        public: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Hash)]
pub struct Doc {
    pub text: Option<String>,
    pub members: Vec<(String, String)>,
    pub locals: Vec<(String, String)>,
    pub returns: Option<String>,
}

impl Doc {
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.members.is_empty() && self.locals.is_empty() && self.returns.is_none()
    }

    pub fn member(&self, name: &str) -> Option<&str> {
        self.members.iter().find(|(n, _)| n == name).map(|(_, d)| d.as_str())
    }

    pub fn local(&self, name: &str) -> Option<&str> {
        self.locals.iter().find(|(n, _)| n == name).map(|(_, d)| d.as_str())
    }

    pub fn returned<'a>(&'a self, body: &[Stmt]) -> Option<&'a str> {
        self.returns.as_deref().or_else(|| tail_ident(body).and_then(|name| self.local(name)))
    }

    pub fn inheriting(&self, trait_doc: Option<&Doc>, method: &str) -> Doc {
        let mut doc = self.clone();
        if doc.text.is_none() {
            doc.text = trait_doc.and_then(|t| t.member(method)).map(str::to_string);
        }
        doc
    }
}

pub fn tail_ident(body: &[Stmt]) -> Option<&str> {
    match body.last() {
        Some(Stmt::ExprStmt(Expr::Ident(name))) => Some(name),
        _ => None,
    }
}

impl Stmt {
    pub(crate) fn with_doc_text(mut self, text: Option<String>) -> Stmt {
        if let Some(text) = text {
            match &mut self {
                Stmt::FnDef { doc, .. }
                | Stmt::StructDef { doc, .. }
                | Stmt::EnumDef { doc, .. }
                | Stmt::TraitDef { doc, .. } => {
                    doc.text = Some(text);
                }
                _ => {}
            }
        }
        self
    }

    pub(crate) fn undocumented(&self) -> Stmt {
        match self.clone() {
            Stmt::ImplBlock { type_name, trait_name, methods } => Stmt::ImplBlock {
                type_name,
                trait_name,
                methods: methods.iter().map(Stmt::undocumented).collect(),
            },
            Stmt::FnDef { name, params, return_type, body, public, .. } => Stmt::FnDef {
                name,
                params,
                return_type,
                body: body.iter().map(Stmt::undocumented).collect(),
                doc: Doc::default(),
                public,
            },
            Stmt::StructDef { name, fields, public, .. } => {
                Stmt::StructDef { name, fields, doc: Doc::default(), public }
            }
            Stmt::EnumDef { name, variants, public, .. } => {
                Stmt::EnumDef { name, variants, doc: Doc::default(), public }
            }
            Stmt::TraitDef { name, methods, public, .. } => {
                Stmt::TraitDef { name, methods, doc: Doc::default(), public }
            }
            other => other,
        }
    }

    pub fn visit_exprs<F: FnMut(&Expr)>(&self, f: &mut F) {
        let body = |stmts: &[Stmt], f: &mut F| stmts.iter().for_each(|s| s.visit_exprs(f));
        match self {
            Stmt::Let(_, _, e)
            | Stmt::Const(_, _, e)
            | Stmt::Assign(_, e)
            | Stmt::Return(e)
            | Stmt::ExprStmt(e)
            | Stmt::CellAssign { value: e, .. } => e.visit(f),
            Stmt::PathAssign(target, e) => {
                target.visit(f);
                e.visit(f);
            }
            Stmt::While(c, stmts) | Stmt::ForLoop(_, c, stmts) => {
                c.visit(f);
                body(stmts, f);
            }
            Stmt::IfElse(c, then, els) => {
                c.visit(f);
                body(then, f);
                body(els.as_deref().unwrap_or_default(), f);
            }
            Stmt::FnDef { body: stmts, .. } | Stmt::ImplBlock { methods: stmts, .. } => body(stmts, f),
            Stmt::Use(..)
            | Stmt::Enable(..)
            | Stmt::SolveDef { .. }
            | Stmt::TraitDef { .. }
            | Stmt::StructDef { .. }
            | Stmt::EnumDef { .. } => {}
        }
    }

    pub(crate) fn made_public(mut self) -> Stmt {
        if let Stmt::FnDef { public, .. }
        | Stmt::StructDef { public, .. }
        | Stmt::EnumDef { public, .. }
        | Stmt::TraitDef { public, .. } = &mut self
        {
            *public = true;
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Hash)]
pub enum CellRefTarget {
    Whole,
    Cell(u32, u32),
    Range(u32, u32, u32, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct LambdaDef {
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub identity: u64,
}

impl LambdaDef {
    pub fn new(params: Vec<String>, body: Vec<Stmt>) -> LambdaDef {
        let identity = crate::interp::compiled::closure_identity(&params, &body);
        LambdaDef { params, body, identity }
    }
}

#[derive(Debug)]
pub enum Expr {
    Lambda(Rc<LambdaDef>),
    If(Box<Expr>, Vec<Stmt>, Vec<Stmt>),
    Num(f64),
    ComplexPair(Box<Expr>, Box<Expr>),
    BigInt(IBig),
    Rational(RBig),
    Spice(f64, String),
    Str(String),
    Bool(bool),
    Ident(String),
    BinOp(Op, Box<Expr>, Box<Expr>),
    UnaryOp(Op, Box<Expr>),
    Call(String, Vec<Expr>),
    Array(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Range(Box<Expr>, Box<Expr>),
    IsCheck(Box<Expr>, String),
    CellRef {
        block: Option<String>,
        table: Option<String>,
        target: CellRefTarget,
    },
    SolveMacro {
        var: String,
        source_fn: String,
    },
    Struct(Vec<(String, Expr)>),
    Field(Box<Expr>, String),
    MethodCall(Box<Expr>, String, Vec<Expr>),
    StaticCall(String, String, Vec<Expr>),
    Qualified(String, String),
    Path {
        segments: Vec<String>,
        type_args: Vec<String>,
        args: Option<Vec<Expr>>,
    },
}

impl Clone for Expr {
    fn clone(&self) -> Self {
        grown(|| match self {
            Expr::Lambda(def) => Expr::Lambda(Rc::clone(def)),
            Expr::If(c, then, els) => Expr::If(c.clone(), then.clone(), els.clone()),
            Expr::Num(n) => Expr::Num(*n),
            Expr::ComplexPair(a, b) => Expr::ComplexPair(a.clone(), b.clone()),
            Expr::BigInt(n) => Expr::BigInt(n.clone()),
            Expr::Rational(r) => Expr::Rational(r.clone()),
            Expr::Spice(n, unit) => Expr::Spice(*n, unit.clone()),
            Expr::Str(s) => Expr::Str(s.clone()),
            Expr::Bool(b) => Expr::Bool(*b),
            Expr::Ident(name) => Expr::Ident(name.clone()),
            Expr::BinOp(op, a, b) => Expr::BinOp(*op, a.clone(), b.clone()),
            Expr::UnaryOp(op, a) => Expr::UnaryOp(*op, a.clone()),
            Expr::Call(name, args) => Expr::Call(name.clone(), args.clone()),
            Expr::Array(items) => Expr::Array(items.clone()),
            Expr::Index(a, b) => Expr::Index(a.clone(), b.clone()),
            Expr::Range(a, b) => Expr::Range(a.clone(), b.clone()),
            Expr::IsCheck(a, kind) => Expr::IsCheck(a.clone(), kind.clone()),
            Expr::CellRef { block, table, target } => Expr::CellRef { block: block.clone(), table: table.clone(), target: target.clone() },
            Expr::SolveMacro { var, source_fn } => Expr::SolveMacro { var: var.clone(), source_fn: source_fn.clone() },
            Expr::Struct(fields) => Expr::Struct(fields.clone()),
            Expr::Field(a, name) => Expr::Field(a.clone(), name.clone()),
            Expr::MethodCall(receiver, name, args) => Expr::MethodCall(receiver.clone(), name.clone(), args.clone()),
            Expr::StaticCall(owner, name, args) => Expr::StaticCall(owner.clone(), name.clone(), args.clone()),
            Expr::Qualified(base, segment) => Expr::Qualified(base.clone(), segment.clone()),
            Expr::Path { segments, type_args, args } => Expr::Path { segments: segments.clone(), type_args: type_args.clone(), args: args.clone() },
        })
    }
}

impl PartialEq for Expr {
    fn eq(&self, other: &Self) -> bool {
        grown(|| match (self, other) {
            (Expr::Lambda(a), Expr::Lambda(b)) => a == b,
            (Expr::If(c, t, e), Expr::If(d, u, f)) => c == d && t == u && e == f,
            (Expr::Num(a), Expr::Num(b)) => a == b,
            (Expr::ComplexPair(a, b), Expr::ComplexPair(c, d)) => a == c && b == d,
            (Expr::BigInt(a), Expr::BigInt(b)) => a == b,
            (Expr::Rational(a), Expr::Rational(b)) => a == b,
            (Expr::Spice(a, u), Expr::Spice(b, v)) => a == b && u == v,
            (Expr::Str(a), Expr::Str(b)) => a == b,
            (Expr::Bool(a), Expr::Bool(b)) => a == b,
            (Expr::Ident(a), Expr::Ident(b)) => a == b,
            (Expr::BinOp(o, a, b), Expr::BinOp(p, c, d)) => o == p && a == c && b == d,
            (Expr::UnaryOp(o, a), Expr::UnaryOp(p, b)) => o == p && a == b,
            (Expr::Call(n, a), Expr::Call(m, b)) => n == m && a == b,
            (Expr::Array(a), Expr::Array(b)) => a == b,
            (Expr::Index(a, b), Expr::Index(c, d)) => a == c && b == d,
            (Expr::Range(a, b), Expr::Range(c, d)) => a == c && b == d,
            (Expr::IsCheck(a, k), Expr::IsCheck(b, l)) => a == b && k == l,
            (Expr::CellRef { block: a, table: t, target: g }, Expr::CellRef { block: b, table: u, target: h }) => a == b && t == u && g == h,
            (Expr::SolveMacro { var: a, source_fn: f }, Expr::SolveMacro { var: b, source_fn: g }) => a == b && f == g,
            (Expr::Struct(a), Expr::Struct(b)) => a == b,
            (Expr::Field(a, n), Expr::Field(b, m)) => a == b && n == m,
            (Expr::MethodCall(r, n, a), Expr::MethodCall(s, m, b)) => r == s && n == m && a == b,
            (Expr::StaticCall(o, n, a), Expr::StaticCall(p, m, b)) => o == p && n == m && a == b,
            (Expr::Qualified(a, b), Expr::Qualified(c, d)) => a == c && b == d,
            (Expr::Path { segments: s, type_args: t, args: a }, Expr::Path { segments: u, type_args: v, args: b }) => s == u && t == v && a == b,
            _ => false,
        })
    }
}

impl std::hash::Hash for Expr {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        grown(|| {
            std::mem::discriminant(self).hash(state);
            match self {
                Expr::Lambda(def) => {
                    def.params.hash(state);
                    def.body.hash(state);
                }
                Expr::If(c, then, els) => {
                    c.hash(state);
                    then.hash(state);
                    els.hash(state);
                }
                Expr::Num(n) => n.to_bits().hash(state),
                Expr::BigInt(n) => n.hash(state),
                Expr::Rational(r) => r.hash(state),
                Expr::Spice(n, unit) => {
                    n.to_bits().hash(state);
                    unit.hash(state);
                }
                Expr::Str(s) | Expr::Ident(s) => s.hash(state),
                Expr::Bool(b) => b.hash(state),
                Expr::ComplexPair(a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
                    a.hash(state);
                    b.hash(state);
                }
                Expr::BinOp(op, a, b) => {
                    op.hash(state);
                    a.hash(state);
                    b.hash(state);
                }
                Expr::UnaryOp(op, a) => {
                    op.hash(state);
                    a.hash(state);
                }
                Expr::Call(name, args) => {
                    name.hash(state);
                    args.hash(state);
                }
                Expr::Array(items) => items.hash(state),
                Expr::IsCheck(a, kind) => {
                    a.hash(state);
                    kind.hash(state);
                }
                Expr::CellRef { block, table, target } => {
                    block.hash(state);
                    table.hash(state);
                    target.hash(state);
                }
                Expr::SolveMacro { var, source_fn } => {
                    var.hash(state);
                    source_fn.hash(state);
                }
                Expr::Struct(fields) => fields.hash(state),
                Expr::Field(a, name) => {
                    a.hash(state);
                    name.hash(state);
                }
                Expr::MethodCall(receiver, name, args) => {
                    receiver.hash(state);
                    name.hash(state);
                    args.hash(state);
                }
                Expr::StaticCall(owner, name, args) => {
                    owner.hash(state);
                    name.hash(state);
                    args.hash(state);
                }
                Expr::Qualified(base, segment) => {
                    base.hash(state);
                    segment.hash(state);
                }
                Expr::Path { segments, type_args, args } => {
                    segments.hash(state);
                    type_args.hash(state);
                    args.hash(state);
                }
            }
        })
    }
}

impl Drop for Expr {
    fn drop(&mut self) {
        grown(|| match self {
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
                drop(emptied(a));
                drop(emptied(b));
            }
            Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) | Expr::Field(a, _) => drop(emptied(a)),
            Expr::Call(_, items) | Expr::Array(items) | Expr::StaticCall(_, _, items) => drop(std::mem::take(items)),
            Expr::MethodCall(receiver, _, args) => {
                drop(emptied(receiver));
                drop(std::mem::take(args));
            }
            Expr::Struct(fields) => drop(std::mem::take(fields)),
            Expr::Path { args: Some(args), .. } => drop(std::mem::take(args)),
            Expr::If(c, then, els) => {
                drop(emptied(c));
                drop(std::mem::take(then));
                drop(std::mem::take(els));
            }
            _ => {}
        })
    }
}

fn emptied(held: &mut Expr) -> Expr {
    std::mem::replace(held, Expr::Bool(false))
}

impl Expr {
    pub fn visit<F: FnMut(&Expr)>(&self, f: &mut F) {
        f(self);
        match self {
            Expr::Lambda(def) => def.body.iter().for_each(|s| s.visit_exprs(f)),
            Expr::If(c, then, els) => {
                c.visit(f);
                then.iter().chain(els).for_each(|s| s.visit_exprs(f));
            }
            Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => {
                a.visit(f);
                b.visit(f);
            }
            Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) | Expr::Field(a, _) => a.visit(f),
            Expr::Call(_, items) | Expr::Array(items) | Expr::StaticCall(_, _, items) => items.iter().for_each(|e| e.visit(f)),
            Expr::MethodCall(receiver, _, args) => {
                receiver.visit(f);
                args.iter().for_each(|e| e.visit(f));
            }
            Expr::Struct(fields) => fields.iter().for_each(|(_, e)| e.visit(f)),
            Expr::Path { args, .. } => args.iter().flatten().for_each(|e| e.visit(f)),
            Expr::Num(_)
            | Expr::BigInt(_)
            | Expr::Rational(_)
            | Expr::Spice(..)
            | Expr::Str(_)
            | Expr::Bool(_)
            | Expr::Ident(_)
            | Expr::CellRef { .. }
            | Expr::SolveMacro { .. }
            | Expr::Qualified(..) => {}
        }
    }
}

/// checks whether an expression names a writable lvalue.
pub(crate) fn is_lvalue(expr: &Expr) -> bool {
    match expr {
        Expr::Ident(_) => true,
        Expr::Qualified(_, _) => true,
        Expr::Field(inner, _) => is_lvalue(inner),
        Expr::Index(inner, _) => is_lvalue(inner),
        _ => false,
    }
}

pub enum PathLink<'a> {
    Field(&'a str),
    Index(&'a Expr),
}

pub fn path_root(place: &Expr) -> &Expr {
    match place {
        Expr::Field(inner, _) | Expr::Index(inner, _) => path_root(inner),
        root => root,
    }
}

pub fn assigned_root(place: &Expr) -> Option<&str> {
    match path_root(place) {
        Expr::Ident(name) => Some(name),
        _ => None,
    }
}

pub fn path_links(place: &Expr) -> Vec<PathLink<'_>> {
    let mut links = Vec::new();
    let mut at = place;
    loop {
        at = match at {
            Expr::Field(inner, name) => {
                links.push(PathLink::Field(name));
                inner
            }
            Expr::Index(inner, index) => {
                links.push(PathLink::Index(index));
                inner
            }
            _ => break,
        };
    }
    links.reverse();
    links
}

