use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

use dashu::rational::RBig;

use crate::interp::ast::Expr;

pub(crate) fn rat(v: f64) -> RBig {
    RBig::simplest_from_f64(v).unwrap_or(RBig::ZERO)
}

#[derive(Debug, Clone)]
pub(crate) struct Num(pub RBig);

impl Num {
    pub(crate) fn new(x: f64) -> Num {
        Num(rat(x))
    }
}

impl PartialEq for Num {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Num {}
impl Hash for Num {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}
impl PartialOrd for Num {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Num {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.partial_cmp(&other.0).unwrap_or(Ordering::Equal)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Term {
    Const(Num),
    Var(String),
    Sum(Vec<Term>),
    Product(Vec<Term>),
    Power(Box<Term>, Box<Term>),
    Func(String, Vec<Term>),
    Opaque(usize),
}

impl Term {
    pub(crate) fn con(x: f64) -> Term {
        Term::Const(Num::new(x))
    }

    pub(crate) fn con_rat(r: RBig) -> Term {
        Term::Const(Num(r))
    }

    pub(crate) fn as_const(&self) -> Option<f64> {
        match self {
            Term::Const(n) => Some(n.0.to_f64().value()),
            _ => None,
        }
    }

    pub(crate) fn as_rational(&self) -> Option<&RBig> {
        match self {
            Term::Const(n) => Some(&n.0),
            _ => None,
        }
    }

    pub(crate) fn is_const(&self, v: f64) -> bool {
        matches!(self, Term::Const(n) if n.0 == rat(v))
    }
}

pub(crate) struct OpaqueTable {
    items: Vec<Expr>,
}

impl OpaqueTable {
    pub(crate) fn new() -> Self {
        OpaqueTable { items: Vec::new() }
    }

    pub(crate) fn intern(&mut self, e: Expr) -> usize {
        let id = self.items.len();
        self.items.push(e);
        id
    }

    pub(crate) fn get(&self, id: usize) -> &Expr {
        &self.items[id]
    }
}
