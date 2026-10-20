use std::rc::Rc;

use dashu::integer::IBig;
use dashu::rational::RBig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Add, Sub, Mul, Div, Mod, Pow,
    Eq, Neq, Lt, Gt, Lte, Gte,
    And, Or, Not, Neg,
    Strip,
}

impl Op {
    /// maps an operator to its overload method name.
    pub fn overload_method(self) -> Option<&'static str> {
        Some(match self {
            Op::Add => "add",
            Op::Sub => "sub",
            Op::Mul => "mul",
            Op::Div => "div",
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
            Op::And | Op::Or => return None,
        })
    }
}

#[derive(Debug, Clone)]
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
}

#[derive(Debug, Clone, Default, PartialEq)]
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
        match &mut self {
            Stmt::FnDef { doc, .. } | Stmt::StructDef { doc, .. } | Stmt::TraitDef { doc, .. } => {
                doc.text = text;
            }
            _ => {}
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
            Stmt::Use(..) | Stmt::Enable(..) | Stmt::SolveDef { .. } | Stmt::TraitDef { .. } | Stmt::StructDef { .. } => {}
        }
    }

    pub(crate) fn made_public(mut self) -> Stmt {
        if let Stmt::FnDef { public, .. } | Stmt::StructDef { public, .. } | Stmt::TraitDef { public, .. } =
            &mut self
        {
            *public = true;
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CellRefTarget {
    Whole,
    Cell(u32, u32),
    Range(u32, u32, u32, u32),
}

#[derive(Debug, Clone)]
pub struct LambdaDef {
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub identity: u64,
}

impl LambdaDef {
    pub fn new(params: Vec<String>, body: Vec<Stmt>) -> LambdaDef {
        let identity = crate::interp::jit::closure_identity(&params, &body);
        LambdaDef { params, body, identity }
    }
}

#[derive(Debug, Clone)]
pub enum Expr {
    Lambda(Rc<LambdaDef>),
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

impl Expr {
    pub fn visit<F: FnMut(&Expr)>(&self, f: &mut F) {
        f(self);
        match self {
            Expr::Lambda(def) => def.body.iter().for_each(|s| s.visit_exprs(f)),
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

