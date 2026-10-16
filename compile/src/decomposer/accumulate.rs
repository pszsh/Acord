use std::collections::HashMap;

use acord_core::interp::{Expr, Op, Stmt};

use super::integral::whole_literal;
use super::resolve::Kind;

pub const ACC: &str = "acc$";

pub struct Looping<'e> {
    pub operand: &'e Expr,
    pub args: &'e [Expr],
}

pub struct Function<'f> {
    pub name: &'f str,
    pub params: &'f [String],
    pub kinds: &'f HashMap<String, Kind>,
}

impl Function<'_> {
    fn calls_itself<'e>(&self, e: &'e Expr) -> Option<&'e [Expr]> {
        match e {
            Expr::Call(name, args) if name == self.name && args.len() == self.params.len() => Some(args),
            _ => None,
        }
    }

    fn whole(&self, e: &Expr) -> bool {
        match e {
            Expr::Num(n) => whole_literal(*n),
            Expr::Ident(name) => self.kinds.get(name) == Some(&Kind::Int),
            Expr::Call(..) => self.calls_itself(e).is_some(),
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => self.whole(a) && self.whole(b),
            Expr::UnaryOp(Op::Neg, a) => self.whole(a),
            _ => false,
        }
    }

    fn cannot_fail(&self, e: &Expr) -> bool {
        match e {
            Expr::Num(_) | Expr::Ident(_) => true,
            Expr::BinOp(Op::Add | Op::Sub | Op::Mul, a, b) => self.cannot_fail(a) && self.cannot_fail(b),
            Expr::UnaryOp(Op::Neg, a) => self.cannot_fail(a),
            _ => false,
        }
    }

    fn split<'e>(&self, e: &'e Expr) -> Option<(Op, Looping<'e>)> {
        let Expr::BinOp(op @ (Op::Add | Op::Mul), left, right) = e else { return None };
        if let Some(args) = self.calls_itself(right)
            && self.whole(left)
        {
            return Some((*op, Looping { operand: left, args }));
        }
        let args = self.calls_itself(left)?;
        (self.whole(right) && self.cannot_fail(right)).then_some((*op, Looping { operand: right, args }))
    }

    pub fn looping<'e>(&self, e: &'e Expr, op: Op) -> Option<Looping<'e>> {
        let Expr::BinOp(outer, acc, inner) = e else { return None };
        if *outer != op || !matches!(&**acc, Expr::Ident(name) if name == ACC) {
            return None;
        }
        self.split(inner).filter(|(found, _)| *found == op).map(|(_, looping)| looping)
    }

    pub fn accumulator(&self, body: &[Stmt], ret: Kind) -> Option<Op> {
        if ret != Kind::Int || !always_returns(body) {
            return None;
        }
        let mut ops = Vec::new();
        self.tail_ops(body, true, &mut ops);
        let first = *ops.first()?;
        ops.iter().all(|&op| op == first).then_some(first)
    }

    fn tail_ops(&self, body: &[Stmt], tail: bool, ops: &mut Vec<Op>) {
        for (i, s) in body.iter().enumerate() {
            let last = tail && i + 1 == body.len();
            match s {
                Stmt::Return(e) => ops.extend(self.split(e).map(|(op, _)| op)),
                Stmt::ExprStmt(e) if last => ops.extend(self.split(e).map(|(op, _)| op)),
                Stmt::IfElse(_, then, els) => {
                    let last = last && els.is_some();
                    self.tail_ops(then, last, ops);
                    if let Some(els) = els {
                        self.tail_ops(els, last, ops);
                    }
                }
                Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) => self.tail_ops(inner, false, ops),
                _ => {}
            }
        }
    }
}

fn always_returns(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::Return(_) | Stmt::ExprStmt(_)) => true,
        Some(Stmt::IfElse(_, then, Some(els))) => always_returns(then) && always_returns(els),
        _ => false,
    }
}

pub fn accumulated(body: &[Stmt], op: Op) -> Vec<Stmt> {
    wrap_block(body, op, true)
}

fn onto_acc(e: &Expr, op: Op) -> Expr {
    Expr::BinOp(op, Box::new(Expr::Ident(ACC.to_string())), Box::new(e.clone()))
}

fn wrap_block(body: &[Stmt], op: Op, tail: bool) -> Vec<Stmt> {
    let count = body.len();
    body.iter().enumerate().map(|(i, s)| wrap(s, op, tail && i + 1 == count)).collect()
}

fn wrap(s: &Stmt, op: Op, tail: bool) -> Stmt {
    match s {
        Stmt::Return(e) => Stmt::Return(onto_acc(e, op)),
        Stmt::ExprStmt(e) if tail => Stmt::ExprStmt(onto_acc(e, op)),
        Stmt::IfElse(c, then, els) => {
            let tail = tail && els.is_some();
            Stmt::IfElse(c.clone(), wrap_block(then, op, tail), els.as_ref().map(|els| wrap_block(els, op, tail)))
        }
        Stmt::While(c, inner) => Stmt::While(c.clone(), wrap_block(inner, op, false)),
        Stmt::ForLoop(v, it, inner) => Stmt::ForLoop(v.clone(), it.clone(), wrap_block(inner, op, false)),
        other => other.clone(),
    }
}
