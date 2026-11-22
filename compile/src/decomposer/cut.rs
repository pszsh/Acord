use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use acord_core::interp::{Expr, Op, Stmt};

use super::integral::address;
use super::interval::Interval;
use super::lower::{Width, EXACT_DIV};
use super::resolve::Kind;

pub struct Owner {
    pub name: String,
    pub of: String,
    pub params: Vec<String>,
    pub body: Rc<Vec<Stmt>>,
    pub kinds: HashMap<String, Kind>,
    pub ret: Kind,
    pub unsigned: Unsigned,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Unsigned {
    pub names: HashSet<String>,
    pub fields: HashSet<(usize, i64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Target {
    Wide,
    Narrow,
    Big,
}

#[derive(Clone)]
pub enum FrameShape {
    Range { at: String, hi: String },
    Array { items: String, idx: String },
}

#[derive(Clone)]
pub struct FrameSpec {
    pub shape: FrameShape,
    pub before: Option<String>,
}

#[derive(Clone)]
pub struct Called {
    pub at: usize,
    pub kind: Kind,
    pub callee: String,
}

pub struct Site {
    pub owner: Rc<Owner>,
    pub path: Vec<usize>,
    pub locals: Vec<(String, Kind)>,
    pub frames: Vec<FrameSpec>,
    pub call: Option<Called>,
    pub width: Width,
    pub target: Target,
    pub expects: Kind,
    pub learns: Option<Learn>,
    pub enters: bool,
    pub given: Vec<Interval>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Learn {
    TwoSlots(usize),
    Field(usize, i64),
    Unguarded(usize),
}

pub const CARRIED: &str = "ret$";

pub fn entry_site(sites: &RefCell<Vec<Rc<Site>>>, owner: &Rc<Owner>, expects: Kind) -> usize {
    let found = sites.borrow().iter().position(|s| Rc::ptr_eq(&s.owner, owner) && s.enters && s.expects == expects);
    if let Some(at) = found {
        return at;
    }
    let locals = owner
        .params
        .iter()
        .map(|p| (p.clone(), owner.kinds.get(p).copied().unwrap_or(Kind::Num)))
        .collect();
    let site = Site {
        owner: owner.clone(),
        path: vec![0],
        locals,
        frames: Vec::new(),
        call: None,
        width: Width::Wide,
        target: Target::Wide,
        expects,
        learns: None,
        enters: true,
        given: Vec::new(),
    };
    let mut sites = sites.borrow_mut();
    sites.push(Rc::new(site));
    sites.len() - 1
}

pub struct Cut {
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
}

pub fn cut(site: &Site, target: Target) -> Cut {
    let mut params: Vec<String> = site.locals.iter().map(|(name, _)| name.clone()).collect();
    if site.call.is_some() {
        params.push(CARRIED.to_string());
    }
    let mut frames = site.frames.iter();
    let body = cut_block(&site.owner.body, &site.path, &mut frames, site.call.as_ref().map(|c| c.at));
    let body = match target {
        Target::Wide | Target::Narrow => body,
        Target::Big => body.iter().map(unmark_stmt).collect(),
    };
    Cut { params, body }
}

fn cut_block(
    block: &[Stmt],
    path: &[usize],
    frames: &mut std::slice::Iter<FrameSpec>,
    call: Option<usize>,
) -> Vec<Stmt> {
    let here = &block[path[0]];
    let mut out = match path.get(1) {
        None => resumed(here, call),
        Some(&branch) => {
            let deeper = &path[2..];
            match here {
                Stmt::IfElse(_, then, els) => {
                    let inner = match branch {
                        0 => then,
                        _ => els.as_ref().expect("the path names an else branch that exists"),
                    };
                    cut_block(inner, deeper, frames, call)
                }
                Stmt::While(_, body) => {
                    let mut inner = cut_block(body, deeper, frames, call);
                    inner.push(here.clone());
                    inner
                }
                Stmt::ForLoop(var, _, body) => {
                    let frame = frames.next().expect("every loop on the path has its frame");
                    let mut inner = cut_block(body, deeper, frames, call);
                    inner.push(remaining(var, body, frame));
                    if let Some(before) = &frame.before {
                        inner.push(Stmt::Assign(var.clone(), Expr::Ident(before.clone())));
                    }
                    inner
                }
                _ => unreachable!(),
            }
        }
    };
    out.extend(block[path[0] + 1..].iter().cloned());
    out
}

pub fn statement_at<'a>(block: &'a [Stmt], path: &[usize]) -> &'a Stmt {
    let here = &block[path[0]];
    match (path.get(1), here) {
        (None, _) => here,
        (Some(0), Stmt::IfElse(_, then, _)) => statement_at(then, &path[2..]),
        (Some(_), Stmt::IfElse(_, _, els)) => statement_at(els.as_ref().expect("the path names an else branch that exists"), &path[2..]),
        (Some(_), Stmt::While(_, body) | Stmt::ForLoop(_, _, body)) => statement_at(body, &path[2..]),
        _ => unreachable!(),
    }
}

fn resumed(here: &Stmt, call: Option<usize>) -> Vec<Stmt> {
    let Some(at) = call else { return vec![here.clone()] };
    match here {
        Stmt::While(c, body) => {
            let mut first = body.clone();
            first.push(here.clone());
            vec![Stmt::IfElse(swap(c, at), first, None)]
        }
        other => vec![swap_stmt(other, at)],
    }
}

fn remaining(var: &str, body: &[Stmt], frame: &FrameSpec) -> Stmt {
    let next = |counter: &str| {
        Box::new(Expr::BinOp(Op::Add, Box::new(Expr::Ident(counter.to_string())), Box::new(Expr::Num(1.0))))
    };
    match &frame.shape {
        FrameShape::Range { at, hi } => {
            Stmt::ForLoop(var.to_string(), Expr::Range(next(at), Box::new(Expr::Ident(hi.clone()))), body.to_vec())
        }
        FrameShape::Array { items, idx } => {
            let index = format!("{idx}i");
            let mut each = vec![Stmt::Let(
                var.to_string(),
                None,
                Expr::Index(Box::new(Expr::Ident(items.clone())), Box::new(Expr::Ident(index.clone()))),
            )];
            each.extend(body.iter().cloned());
            let end = Expr::Call("len".to_string(), vec![Expr::Ident(items.clone())]);
            Stmt::ForLoop(index, Expr::Range(next(idx), Box::new(end)), each)
        }
    }
}

fn swap_stmt(s: &Stmt, at: usize) -> Stmt {
    let block = |b: &[Stmt]| b.iter().map(|s| swap_stmt(s, at)).collect::<Vec<_>>();
    match s {
        Stmt::Let(n, ann, e) => Stmt::Let(n.clone(), ann.clone(), swap(e, at)),
        Stmt::Assign(n, e) => Stmt::Assign(n.clone(), swap(e, at)),
        Stmt::Return(e) => Stmt::Return(swap(e, at)),
        Stmt::ExprStmt(e) => Stmt::ExprStmt(swap(e, at)),
        Stmt::While(c, b) => Stmt::While(swap(c, at), block(b)),
        Stmt::IfElse(c, t, e) => Stmt::IfElse(swap(c, at), block(t), e.as_deref().map(block)),
        Stmt::ForLoop(v, it, b) => Stmt::ForLoop(v.clone(), swap(it, at), block(b)),
        Stmt::PathAssign(target, e) => Stmt::PathAssign(swap(target, at), swap(e, at)),
        other => other.clone(),
    }
}

fn swap(e: &Expr, at: usize) -> Expr {
    if address(e) == at {
        return Expr::Ident(CARRIED.to_string());
    }
    rebuild(e, &mut |child| swap(child, at))
}

pub(super) fn rebuild(e: &Expr, each: &mut dyn FnMut(&Expr) -> Expr) -> Expr {
    match e {
        Expr::BinOp(op, a, b) => Expr::BinOp(*op, Box::new(each(a)), Box::new(each(b))),
        Expr::UnaryOp(op, a) => Expr::UnaryOp(*op, Box::new(each(a))),
        Expr::Call(name, args) => Expr::Call(name.clone(), args.iter().map(&mut *each).collect()),
        Expr::Array(items) => Expr::Array(items.iter().map(&mut *each).collect()),
        Expr::Index(a, b) => Expr::Index(Box::new(each(a)), Box::new(each(b))),
        Expr::Range(a, b) => Expr::Range(Box::new(each(a)), Box::new(each(b))),
        Expr::ComplexPair(a, b) => Expr::ComplexPair(Box::new(each(a)), Box::new(each(b))),
        Expr::Struct(fields) => Expr::Struct(fields.iter().map(|(n, v)| (n.clone(), each(v))).collect()),
        Expr::Field(a, name) => Expr::Field(Box::new(each(a)), name.clone()),
        Expr::IsCheck(a, kind) => Expr::IsCheck(Box::new(each(a)), kind.clone()),
        Expr::MethodCall(recv, name, args) => Expr::MethodCall(Box::new(each(recv)), name.clone(), args.iter().map(&mut *each).collect()),
        Expr::StaticCall(of, name, args) => Expr::StaticCall(of.clone(), name.clone(), args.iter().map(&mut *each).collect()),
        Expr::Path { segments, type_args, args: Some(args) } => {
            Expr::Path { segments: segments.clone(), type_args: type_args.clone(), args: Some(args.iter().map(&mut *each).collect()) }
        }
        other => other.clone(),
    }
}

pub fn live_in(body: &[Stmt]) -> HashSet<String> {
    block_live(body, HashSet::new())
}

fn block_live(body: &[Stmt], after: HashSet<String>) -> HashSet<String> {
    body.iter().rev().fold(after, |live, s| stmt_live(s, live))
}

fn stmt_live(s: &Stmt, after: HashSet<String>) -> HashSet<String> {
    let mut live = after.clone();
    match s {
        Stmt::Let(name, _, e) | Stmt::Assign(name, e) => {
            live.remove(name);
            reads(e, &mut live);
        }
        Stmt::Return(e) => {
            live.clear();
            reads(e, &mut live);
        }
        Stmt::ExprStmt(e) => reads(e, &mut live),
        Stmt::PathAssign(target, e) => {
            reads(target, &mut live);
            reads(e, &mut live);
        }
        Stmt::IfElse(c, then, els) => {
            live = block_live(then, after.clone());
            live.extend(block_live(els.as_deref().unwrap_or(&[]), after));
            reads(c, &mut live);
        }
        Stmt::While(c, body) => loop {
            let mut next = block_live(body, live.clone());
            next.extend(after.iter().cloned());
            reads(c, &mut next);
            if next == live {
                break;
            }
            live = next;
        },
        Stmt::ForLoop(var, iter, body) => {
            loop {
                let mut next = block_live(body, live.clone());
                next.remove(var);
                next.extend(after.iter().cloned());
                if next == live {
                    break;
                }
                live = next;
            }
            reads(iter, &mut live);
        }
        other => {
            live.extend(super::dynlower::mentioned_names(std::slice::from_ref(other)));
        }
    }
    live
}

fn reads(e: &Expr, out: &mut HashSet<String>) {
    match e {
        Expr::Ident(name) => {
            out.insert(name.clone());
        }
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            reads(a, out);
            reads(b, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => reads(a, out),
        Expr::Call(_, args) | Expr::Array(args) => args.iter().for_each(|a| reads(a, out)),
        Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| reads(a, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| reads(v, out)),
        Expr::Lambda(def) => out.extend(super::dynlower::mentioned_names(&def.body)),
        _ => {}
    }
}

pub fn mark_exact(body: &[Stmt], exact: &HashSet<usize>) -> Vec<Stmt> {
    body.iter().map(|s| map_stmt(s, &mut |e| mark(e, exact))).collect()
}

fn mark(e: &Expr, exact: &HashSet<usize>) -> Expr {
    if let Expr::BinOp(Op::Div, a, b) = e
        && exact.contains(&address(e))
    {
        return Expr::Call(EXACT_DIV.to_string(), vec![mark(a, exact), mark(b, exact)]);
    }
    rebuild(e, &mut |child| mark(child, exact))
}

fn unmark_stmt(s: &Stmt) -> Stmt {
    map_stmt(s, &mut unmark)
}

fn unmark(e: &Expr) -> Expr {
    if let Expr::Call(name, args) = e
        && name == EXACT_DIV
        && let [a, b] = args.as_slice()
    {
        return Expr::BinOp(Op::Div, Box::new(unmark(a)), Box::new(unmark(b)));
    }
    rebuild(e, &mut unmark)
}

fn map_stmt(s: &Stmt, f: &mut dyn FnMut(&Expr) -> Expr) -> Stmt {
    match s {
        Stmt::Let(n, ann, e) => Stmt::Let(n.clone(), ann.clone(), f(e)),
        Stmt::Assign(n, e) => Stmt::Assign(n.clone(), f(e)),
        Stmt::Return(e) => Stmt::Return(f(e)),
        Stmt::ExprStmt(e) => Stmt::ExprStmt(f(e)),
        Stmt::While(c, b) => Stmt::While(f(c), b.iter().map(|s| map_stmt(s, f)).collect()),
        Stmt::IfElse(c, t, e) => Stmt::IfElse(
            f(c),
            t.iter().map(|s| map_stmt(s, f)).collect(),
            e.as_ref().map(|e| e.iter().map(|s| map_stmt(s, f)).collect()),
        ),
        Stmt::ForLoop(v, it, b) => Stmt::ForLoop(v.clone(), f(it), b.iter().map(|s| map_stmt(s, f)).collect()),
        Stmt::PathAssign(target, e) => Stmt::PathAssign(f(target), f(e)),
        other => other.clone(),
    }
}
