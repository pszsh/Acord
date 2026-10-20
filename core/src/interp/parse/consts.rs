use std::collections::HashSet;

use crate::interp::ast::{Expr, Stmt};
use crate::interp::errors::{constant_assigned, constant_bound_again};

pub(super) struct Scopes(Vec<HashSet<String>>);

impl Scopes {
    pub(super) fn starting_with(known: &HashSet<String>) -> Scopes {
        Scopes(vec![known.clone()])
    }

    fn constant(&self, name: &str) -> bool {
        self.0.iter().any(|scope| scope.contains(name))
    }

    pub(super) fn refused(&mut self, s: &Stmt) -> Option<String> {
        match s {
            Stmt::Const(name, _, _) if self.constant(name) => Some(constant_bound_again(name)),
            Stmt::Const(name, _, _) => {
                self.0.last_mut().expect("the outermost scope stays open").insert(name.clone());
                None
            }
            Stmt::Let(name, _, _) | Stmt::ForLoop(name, _, _) if self.constant(name) => Some(constant_bound_again(name)),
            Stmt::Assign(name, _) if self.constant(name) => Some(constant_assigned(name)),
            Stmt::PathAssign(place, _) => root(place).filter(|name| self.constant(name)).map(constant_assigned),
            Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => self.first_refused(body),
            Stmt::IfElse(_, then, other) => {
                self.first_refused(then).or_else(|| other.as_deref().and_then(|other| self.first_refused(other)))
            }
            Stmt::FnDef { params, body, .. } => match params.iter().find(|(p, _)| self.constant(p)) {
                Some((p, _)) => Some(constant_bound_again(p)),
                None => {
                    self.0.push(HashSet::new());
                    let found = self.first_refused(body);
                    self.0.pop();
                    found
                }
            },
            Stmt::ImplBlock { methods, .. } => self.first_refused(methods),
            _ => None,
        }
    }

    fn first_refused(&mut self, body: &[Stmt]) -> Option<String> {
        body.iter().find_map(|s| self.refused(s))
    }
}

fn root(place: &Expr) -> Option<&str> {
    match place {
        Expr::Ident(name) => Some(name),
        Expr::Field(inner, _) | Expr::Index(inner, _) => root(inner),
        _ => None,
    }
}
