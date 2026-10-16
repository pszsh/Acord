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

