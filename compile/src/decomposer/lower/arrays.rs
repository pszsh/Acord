use std::collections::HashSet;

use acord_core::interp::{typed_higher, Expr, LambdaDef, Op, Stmt};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, Type, Value};
use cranelift_frontend::Variable;

use super::bounds::{assigned_names, assigned_once};
use super::{as_resolved, Kind, Lower, Width, F64};
use crate::decomposer::arrt::{empty_header, CAP, DATA, EVERY, HOLDS, LEN, REFS, TUPLE_SLOTS};
use crate::decomposer::callrt::INDEX_OUT_OF_BOUNDS;
use crate::decomposer::integral::address;
use crate::decomposer::resolve::{array_of, constant_index, is_empty_array, kind_in};

#[derive(Clone, Copy)]
pub(super) struct Span {
    pub data: Variable,
    pub len: Variable,
}

pub(super) struct Borrowed {
    pub data: Value,
    pub len: Value,
    pub kind: Kind,
    temp: Option<String>,
    named: Option<String>,
}

pub(super) fn is_array(kind: Kind) -> bool {
    matches!(kind, Kind::NumArray | Kind::IntArray | Kind::StrArray | Kind::BoolArray | Kind::Array(_) | Kind::Tuple(_))
}

pub(super) fn is_buffer(kind: Kind) -> bool {
    is_array(kind) || kind == Kind::Str
}

pub(super) fn slot_type(elem: Kind) -> Type {
    match elem {
        Kind::Str | Kind::Int => types::I64,
        elem if is_array(elem) => types::I64,
        _ => F64,
    }
}

pub(super) fn is_hidden(name: &str) -> bool {
    name.starts_with("tmp$") || name.starts_with("held$") || name.starts_with("made$")
}

pub(super) fn made_name(items: &Expr) -> String {
    format!("made${}", address(items))
}

fn temp_name(e: &Expr) -> String {
    format!("tmp${}", address(e))
}

pub(super) fn holder_name(e: &Expr) -> String {
    format!("held${}", address(e))
}

const REDUCTIONS: &[&str] = &["sum", "avg", "min", "max", "len", "count"];

fn is_range(e: &Expr) -> bool {
    matches!(e, Expr::Range(_, _)) || matches!(e, Expr::Call(name, args) if name == "range" && args.len() == 2)
}

fn hidden_in_expr(e: &Expr, arrays: &dyn Fn(&Expr) -> bool, out: &mut Vec<String>) {
    let borrowed = |inner: &Expr, out: &mut Vec<String>| {
        if !matches!(inner, Expr::Ident(_)) && arrays(inner) {
            out.push(temp_name(inner));
        }
    };
    match e {
        Expr::Index(base, index) => {
            borrowed(base, out);
            hidden_in_expr(base, arrays, out);
            hidden_in_expr(index, arrays, out);
        }
        Expr::Call(name, args) => {
            if let Some((_, def)) = typed_higher(name, args) {
                borrowed(&args[0], out);
                out.push(made_name(&args[0]));
                hidden_in_body(&def.body, arrays, out);
            } else {
                args.iter()
                    .filter(|a| REDUCTIONS.contains(&name.as_str()) || !element_of_named(a))
                    .for_each(|a| borrowed(a, out));
            }
            args.iter().for_each(|a| hidden_in_expr(a, arrays, out));
        }
        Expr::Path { args: Some(args), .. } => {
            for a in args {
                borrowed(a, out);
                hidden_in_expr(a, arrays, out);
            }
        }
        Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            hidden_in_expr(a, arrays, out);
            hidden_in_expr(b, arrays, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => hidden_in_expr(a, arrays, out),
        Expr::Array(xs) => xs.iter().for_each(|x| hidden_in_expr(x, arrays, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| hidden_in_expr(v, arrays, out)),
        _ => {}
    }
}

pub(super) fn indexed_by(body: &[Stmt], counter: &str, out: &mut Vec<String>) {
    fn in_expr(e: &Expr, counter: &str, out: &mut Vec<String>) {
        if let Expr::Index(base, at) = e
            && let (Expr::Ident(array), Expr::Ident(index)) = (&**base, &**at)
            && index == counter
        {
            out.push(array.clone());
        }
        match e {
            Expr::Index(a, b) | Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                in_expr(a, counter, out);
                in_expr(b, counter, out);
            }
            Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => in_expr(a, counter, out),
            Expr::Call(_, args) | Expr::Array(args) => args.iter().for_each(|a| in_expr(a, counter, out)),
            _ => {}
        }
    }
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => in_expr(e, counter, out),
            Stmt::PathAssign(target, e) => {
                in_expr(target, counter, out);
                in_expr(e, counter, out);
            }
            Stmt::While(c, b) => {
                in_expr(c, counter, out);
                indexed_by(b, counter, out);
            }
            Stmt::IfElse(c, t, e) => {
                in_expr(c, counter, out);
                indexed_by(t, counter, out);
                if let Some(e) = e {
                    indexed_by(e, counter, out);
                }
            }
            Stmt::ForLoop(_, iter, b) => {
                in_expr(iter, counter, out);
                indexed_by(b, counter, out);
            }
            _ => {}
        }
    }
}

fn element_of_named(e: &Expr) -> bool {
    matches!(e, Expr::Index(base, _) if matches!(&**base, Expr::Ident(_)))
}

pub(super) fn hidden_in_body(body: &[Stmt], arrays: &dyn Fn(&Expr) -> bool, out: &mut Vec<String>) {
    for s in body {
        match s {
            Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => hidden_in_expr(e, arrays, out),
            Stmt::PathAssign(target, e) => {
                hidden_in_expr(target, arrays, out);
                hidden_in_expr(e, arrays, out);
            }
            Stmt::While(c, b) => {
                hidden_in_expr(c, arrays, out);
                hidden_in_body(b, arrays, out);
            }
            Stmt::IfElse(c, t, e) => {
                hidden_in_expr(c, arrays, out);
                hidden_in_body(t, arrays, out);
                if let Some(e) = e {
                    hidden_in_body(e, arrays, out);
                }
            }
            Stmt::ForLoop(_, iter, b) => {
                if !is_range(iter) {
                    out.push(holder_name(iter));
                }
                hidden_in_expr(iter, arrays, out);
                hidden_in_body(b, arrays, out);
            }
            _ => {}
        }
    }
}

fn consumed_in_expr(e: &Expr, lent: bool, writes: bool, out: &mut HashSet<String>) {
    match e {
        Expr::Ident(n) => {
            if !lent {
                out.insert(n.clone());
            }
        }
        Expr::Index(base, index) => {
            consumed_in_expr(base, true, writes, out);
            consumed_in_expr(index, false, writes, out);
        }
        Expr::Call(name, args) => {
            if let Some((_, def)) = typed_higher(name, args) {
                consumed_in_expr(&args[0], true, writes, out);
                args[1..args.len() - 1].iter().for_each(|a| consumed_in_expr(a, false, writes, out));
                consumed_in_body(&def.body, writes, out);
            } else {
                let lends = REDUCTIONS.contains(&name.as_str()) && args.len() == 1;
                args.iter().for_each(|a| consumed_in_expr(a, lends, writes, out));
            }
        }
        Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| consumed_in_expr(a, true, writes, out)),
        Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            consumed_in_expr(a, false, writes, out);
            consumed_in_expr(b, false, writes, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => consumed_in_expr(a, false, writes, out),
        Expr::Array(xs) => xs.iter().for_each(|x| consumed_in_expr(x, false, writes, out)),
        Expr::Struct(fields) => fields.iter().for_each(|(_, v)| consumed_in_expr(v, false, writes, out)),
        Expr::Lambda(def) => consumed_in_body(&def.body, writes, out),
        _ => {}
    }
}

fn consumed_in_body(body: &[Stmt], writes: bool, out: &mut HashSet<String>) {
    for s in body {
        match s {
            Stmt::PathAssign(Expr::Index(root, at), e) => {
                if writes && let Expr::Ident(n) = &**root {
                    out.insert(n.clone());
                }
                consumed_in_expr(at, false, writes, out);
                consumed_in_expr(e, false, writes, out);
            }
            Stmt::Let(n, _, e) | Stmt::Assign(n, e) => {
                out.insert(n.clone());
                consumed_in_expr(e, false, writes, out);
            }
            Stmt::Return(e) | Stmt::ExprStmt(e) => consumed_in_expr(e, false, writes, out),
            Stmt::While(c, b) => {
                consumed_in_expr(c, false, writes, out);
                consumed_in_body(b, writes, out);
            }
            Stmt::IfElse(c, t, e) => {
                consumed_in_expr(c, false, writes, out);
                consumed_in_body(t, writes, out);
                if let Some(e) = e {
                    consumed_in_body(e, writes, out);
                }
            }
            Stmt::ForLoop(v, iter, b) => {
                out.insert(v.clone());
                consumed_in_expr(iter, true, writes, out);
                consumed_in_body(b, writes, out);
            }
            _ => {}
        }
    }
}

pub(super) fn written_in_body(body: &[Stmt], out: &mut HashSet<String>) {
    for s in body {
        match s {
            Stmt::PathAssign(Expr::Index(root, _), _) => {
                if let Expr::Ident(n) = &**root {
                    out.insert(n.clone());
                }
            }
            Stmt::While(_, b) | Stmt::ForLoop(_, _, b) => written_in_body(b, out),
            Stmt::IfElse(_, t, e) => {
                written_in_body(t, out);
                if let Some(e) = e {
                    written_in_body(e, out);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn lent_params(params: &[String], kinds: &[Kind], body: &[Stmt]) -> Vec<bool> {
    let mut consumed = HashSet::new();
    consumed_in_body(body, true, &mut consumed);
    params.iter().zip(kinds).map(|(p, &k)| is_buffer(k) && !consumed.contains(p)).collect()
}

fn occurrences(e: &Expr, name: &str) -> usize {
    match e {
        Expr::Ident(n) => usize::from(n == name),
        Expr::Index(a, b) | Expr::BinOp(_, a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            occurrences(a, name) + occurrences(b, name)
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => occurrences(a, name),
        Expr::Call(_, args) | Expr::Array(args) => args.iter().map(|a| occurrences(a, name)).sum(),
        Expr::Path { args: Some(args), .. } => args.iter().map(|a| occurrences(a, name)).sum(),
        Expr::Struct(fields) => fields.iter().map(|(_, v)| occurrences(v, name)).sum(),
        Expr::Lambda(def) => usize::from(mentions(def, name)),
        _ => 0,
    }
}

fn mentions(def: &LambdaDef, name: &str) -> bool {
    crate::decomposer::dynlower::mentioned_names(&def.body).contains(name)
}

pub(super) fn movable(statement_root: &Expr, candidates: &[&str]) -> HashSet<String> {
    let direct: Vec<&str> = match statement_root {
        Expr::Ident(n) => vec![n.as_str()],
        Expr::BinOp(Op::Add, a, b) => [a, b].iter().filter_map(|side| if let Expr::Ident(n) = &***side { Some(n.as_str()) } else { None }).collect(),
        Expr::Call(_, args) => args.iter().filter_map(|a| if let Expr::Ident(n) = a { Some(n.as_str()) } else { None }).collect(),
        _ => Vec::new(),
    };
    candidates
        .iter()
        .filter(|name| direct.contains(name) && occurrences(statement_root, name) == 1)
        .map(|name| name.to_string())
        .collect()
}

impl Lower<'_, '_> {
    pub(super) fn declare_arrays(&mut self, params: &[String], body: &[Stmt]) {
        let assigned = assigned_names(body);
        self.steady = params.iter().filter(|p| self.kind_of(p) == Kind::Str && !assigned.contains(p.as_str())).cloned().collect();
        let once = assigned_once(body);
        self.texts = body
            .iter()
            .filter_map(|s| match s {
                Stmt::Let(name, None, Expr::Str(text)) if once.contains(name.as_str()) && !params.contains(name) => {
                    Some((name.clone(), text.clone()))
                }
                _ => None,
            })
            .collect();
        let mut names: Vec<String> = self.var_kinds.iter().filter(|(_, k)| is_buffer(**k)).map(|(n, _)| n.clone()).collect();
        let kinds = self.resolved_kinds();
        let arrays = |e: &Expr| kind_in(e, &kinds, self.fn_ret, self.layouts).is_none_or(is_buffer);
        hidden_in_body(body, &arrays, &mut names);
        names.sort();
        names.dedup();
        for name in names {
            let data = self.fb.declare_var(types::I64);
            let len = self.fb.declare_var(types::I64);
            self.spans.insert(name.clone(), Span { data, len });
            if params.contains(&name) {
                let held = self.fb.use_var(self.vars[&name]);
                match self.result {
                    Some(_) => self.refresh_unset(&name, held),
                    None => self.refresh(&name, held),
                }
                self.assigned.insert(name);
                continue;
            }
            let var = self.fb.declare_var(types::I64);
            self.vars.insert(name.clone(), var);
            self.clear_array(&name);
        }
    }

    fn refresh(&mut self, name: &str, handle: Value) {
        let len = match self.known.lengths.get(&handle) {
            Some(&len) => len,
            None => self.fb.ins().load(types::I64, MemFlagsData::trusted(), handle, LEN),
        };
        self.keep_span(name, handle, len);
    }

    fn refresh_unset(&mut self, name: &str, handle: Value) {
        let unset = self.fb.ins().icmp_imm_s(IntCC::Equal, handle, 0);
        let empty = self.fb.ins().iconst(types::I64, empty_header());
        let readable = self.fb.ins().select(unset, empty, handle);
        let len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), readable, LEN);
        self.keep_span(name, handle, len);
    }

    fn keep_span(&mut self, name: &str, handle: Value, len: Value) {
        let span = self.spans[name];
        let data = self.fb.ins().iadd_imm_s(handle, DATA as i64);
        self.fb.def_var(span.data, data);
        self.fb.def_var(span.len, len);
    }

    pub(super) fn clear_array(&mut self, name: &str) {
        self.unique.remove(name);
        let span = self.spans[name];
        let past_header = self.fb.ins().iconst(types::I64, DATA as i64);
        let zero = self.fb.ins().iconst(types::I64, 0);
        self.fb.def_var(span.data, past_header);
        self.fb.def_var(span.len, zero);
    }

    pub(super) fn handle(&mut self, name: &str) -> Value {
        let data = self.fb.use_var(self.spans[name].data);
        self.fb.ins().iadd_imm_s(data, -(DATA as i64))
    }

    pub(super) fn put_array(&mut self, name: &str, handle: Value) {
        self.refresh(name, handle);
        self.assigned.insert(name.to_string());
        self.unique.remove(name);
    }

    fn put_fresh(&mut self, name: &str, handle: Value) {
        self.put_array(name, handle);
        self.unique.insert(name.to_string());
    }

    fn is_fresh(&self, e: &Expr) -> bool {
        match e {
            Expr::Array(_) => true,
            Expr::Call(name, _) => {
                !self.typed.contains(name) && matches!(name.as_str(), "push" | "range" | "map" | "filter")
            }
            _ => false,
        }
    }

    fn make_unique(&mut self, name: &str) {
        if self.unique.contains(name) {
            return;
        }
        let held = self.handle(name);
        let refs = self.fb.ins().load(types::I64, MemFlagsData::trusted(), held, REFS);
        let shared = self.fb.ins().icmp_imm_s(IntCC::NotEqual, refs, 1);
        let copy = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.set_cold_block(copy);
        self.fb.ins().brif(shared, copy, &[], after, &[]);
        self.fb.switch_to_block(copy);
        self.fb.seal_block(copy);
        let own = self.call_rt("acord_arr_unshare", &[held]);
        self.put_array(name, own);
        self.fb.ins().jump(after, &[]);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.unique.insert(name.to_string());
    }

    pub(super) fn element(&self, kind: Kind) -> Option<Kind> {
        self.layouts.borrow().element(kind)
    }

    pub(super) fn write_element(&mut self, name: &str, index: &Expr, value: &Expr) -> Result<(), String> {
        let kind = self.kind_of(name);
        let elem = self.element(kind).ok_or_else(|| format!("'{name}' is not an array"))?;
        let (v, k) = self.owned_array(value)?;
        let v = self.slot_for(v, k, elem)?;
        self.array_var(name)?;
        let len = self.fb.use_var(self.spans[name].len);
        let at = self.position(name, index, len)?;
        self.make_unique(name);
        let data = self.fb.use_var(self.spans[name].data);
        if is_buffer(elem) {
            let old = self.load_element(data, at, elem);
            self.release(old);
        }
        self.store_element(data, at, v);
        Ok(())
    }

    pub(super) fn holding(&self, kind: Kind, slots: &[Kind]) -> Result<u64, String> {
        match kind {
            Kind::Tuple(_) => slots.iter().enumerate().filter(|(_, k)| is_buffer(**k)).try_fold(0u64, |mask, (at, _)| match at < TUPLE_SLOTS {
                true => Ok(mask | 1 << at),
                false => Err("a tuple holding a string past its sixty-first place is not lowered".to_string()),
            }),
            _ => Ok(match self.element(kind).is_some_and(is_buffer) {
                true => EVERY,
                false => 0,
            }),
        }
    }

    pub(super) fn unique_through(&mut self, body: &[Stmt]) -> HashSet<String> {
        let mut shared = HashSet::new();
        consumed_in_body(body, false, &mut shared);
        let mut written = HashSet::new();
        written_in_body(body, &mut written);
        let mut hoisted: Vec<String> = written
            .into_iter()
            .filter(|n| !shared.contains(n) && self.assigned.contains(n) && self.spans.contains_key(n))
            .collect();
        hoisted.sort();
        for name in hoisted {
            self.make_unique(&name);
        }
        self.unique.iter().filter(|n| !shared.contains(*n)).cloned().collect()
    }

    pub(super) fn retain(&mut self, handle: Value) {
        let refs = self.fb.ins().load(types::I64, MemFlagsData::trusted(), handle, REFS);
        let more = self.fb.ins().iadd_imm_s(refs, 1);
        self.fb.ins().store(MemFlagsData::trusted(), more, handle, REFS);
    }

    pub(super) fn release(&mut self, handle: Value) {
        let _ = self.call_rt("acord_arr_release", &[handle]);
    }

    fn release_held(&mut self, handle: Value) {
        let held = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().brif(handle, held, &[], after, &[]);
        self.fb.switch_to_block(held);
        self.fb.seal_block(held);
        self.release(handle);
        self.fb.ins().jump(after, &[]);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
    }

    pub(super) fn release_all(&mut self) {
        let mut names: Vec<String> = self.spans.keys().filter(|n| !self.own_lent.contains(*n)).cloned().collect();
        names.sort();
        let handles: Vec<Value> = names.iter().map(|name| self.handle(name)).collect();
        self.release_many(&handles);
    }

    pub(super) fn temp_handles(&mut self) -> Vec<Value> {
        let mut names: Vec<String> = self.spans.keys().filter(|n| is_hidden(n) && !n.starts_with("held$")).cloned().collect();
        names.sort();
        names.iter().map(|name| self.handle(name)).collect()
    }

    pub(super) fn release_many(&mut self, handles: &[Value]) {
        match handles {
            [] => {}
            [one] => self.release(*one),
            many => {
                let size = (many.len() * 8) as u32;
                let slot = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3));
                for (i, &h) in many.iter().enumerate() {
                    self.fb.ins().stack_store(self.ptr_type, h, slot, (i * 8) as i32);
                }
                let at = self.fb.ins().stack_addr(self.ptr_type, slot, 0);
                let count = self.fb.ins().iconst(types::I64, many.len() as i64);
                let _ = self.call_rt("acord_arr_release_many", &[at, count]);
            }
        }
    }

    pub(super) fn array_var(&mut self, name: &str) -> Result<Value, String> {
        if !self.assigned.contains(name) {
            return Err(format!("the array '{name}' may be read before it is assigned"));
        }
        Ok(self.handle(name))
    }

    pub(super) fn owned_array(&mut self, e: &Expr) -> Result<(Value, Kind), String> {
        if let Expr::Ident(name) = e
            && is_buffer(self.kind_of(name))
        {
            let held = self.array_var(name)?;
            if self.moving.remove(name) {
                self.clear_array(name);
                self.assigned.remove(name);
            } else {
                self.retain(held);
                self.unique.remove(name);
            }
            return Ok((held, self.kind_of(name)));
        }
        self.lower_expr(e)
    }

    pub(super) fn borrow_array(&mut self, e: &Expr) -> Result<Borrowed, String> {
        if let Expr::Ident(name) = e
            && is_buffer(self.kind_of(name))
        {
            self.array_var(name)?;
            let span = self.spans[name];
            let (data, len) = (self.fb.use_var(span.data), self.fb.use_var(span.len));
            return Ok(Borrowed { data, len, kind: self.kind_of(name), temp: None, named: Some(name.clone()) });
        }
        let (handle, kind) = self.lower_expr(e)?;
        self.borrow_lowered(e, handle, kind)
    }

    pub(super) fn borrow_lowered(&mut self, e: &Expr, handle: Value, kind: Kind) -> Result<Borrowed, String> {
        if !is_buffer(kind) {
            return Err(format!("{kind:?} is not an array"));
        }
        let temp = temp_name(e);
        if !self.spans.contains_key(&temp) {
            return Err(format!("the array at {temp} has no place to be held"));
        }
        self.hidden.insert(temp.clone(), kind);
        self.put_array(&temp, handle);
        let span = self.spans[&temp];
        let (data, len) = (self.fb.use_var(span.data), self.fb.use_var(span.len));
        Ok(Borrowed { data, len, kind, temp: Some(temp), named: None })
    }

    pub(super) fn bind_array(&mut self, name: &str, e: &Expr) -> Result<(), String> {
        let mut moved = false;
        let (handle, kind) = match is_empty_array(e) {
            true => {
                (self.empty_array(), self.kind_of(name))
            }
            false => {
                self.moving = movable(e, &[name]);
                let offered = self.moving.contains(name);
                let owned = self.owned_array(e);
                moved = offered && !self.moving.contains(name);
                self.moving.clear();
                owned?
            }
        };
        let handle = self.fit_array(handle, kind, self.kind_of(name))?;
        if !moved {
            let old = self.handle(name);
            self.release_held(old);
        }
        match self.is_fresh(e) {
            true => self.put_fresh(name, handle),
            false => self.put_array(name, handle),
        }
        Ok(())
    }

    pub(super) fn handle_of(&mut self, borrowed: &Borrowed) -> Value {
        self.fb.ins().iadd_imm_s(borrowed.data, -(DATA as i64))
    }

    pub(super) fn give_back(&mut self, borrowed: Borrowed) {
        if let Some(temp) = borrowed.temp {
            let held = self.handle(&temp);
            self.release(held);
            self.clear_array(&temp);
            self.assigned.remove(&temp);
        }
    }

    fn position(&mut self, array: &str, index: &Expr, len: Value) -> Result<Value, String> {
        let Expr::Ident(counter) = index else { return self.index_into(index, len) };
        if !self.unchecked.contains(&(array.to_string(), counter.clone())) {
            return self.index_into(index, len);
        }
        let (v, k) = self.lower_expr(index)?;
        Ok(match k {
            Kind::Int => v,
            _ => self.fb.ins().fcvt_to_sint_sat(types::I64, v),
        })
    }

    pub(super) fn index_within(&mut self, index: &Expr, len: i64) -> Result<Value, String> {
        let bounds = self.interval_of(index);
        if bounds.least.is_some_and(|k| k >= 0) && bounds.most.is_some_and(|k| k < len) {
            let (v, k) = self.lower_expr(index)?;
            return match (k, self.width) {
                (Kind::Int, Width::Wide) => Ok(self.fb.ins().ireduce(types::I64, v)),
                (Kind::Int, _) => Ok(v),
                (Kind::Num, _) => Ok(self.fb.ins().fcvt_to_sint_sat(types::I64, v)),
                (other, _) => Err(format!("an index of {other:?} is not lowered")),
            };
        }
        let count = self.fb.ins().iconst(types::I64, len);
        self.index_into(index, count)
    }

    pub(super) fn index_into(&mut self, index: &Expr, len: Value) -> Result<Value, String> {
        let (v, k) = self.lower_expr(index)?;
        if let Some(&at) = self.known.positions.get(&(v, len)) {
            return Ok(at);
        }
        let at = self.check_index(index, v, k, len)?;
        self.known.positions.insert((v, len), at);
        Ok(at)
    }

    fn check_index(&mut self, index: &Expr, v: Value, k: Kind, len: Value) -> Result<Value, String> {
        let (i, fits) = match (k, self.width) {
            (Kind::Int, Width::Wide) => {
                let narrow = self.fb.ins().ireduce(types::I64, v);
                let back = self.fb.ins().sextend(types::I128, narrow);
                (narrow, Some(self.fb.ins().icmp(IntCC::Equal, back, v)))
            }
            (Kind::Int, _) => (v, None),
            (Kind::Num, _) => (self.fb.ins().fcvt_to_sint_sat(types::I64, v), None),
            (other, _) => return Err(format!("an index of {other:?} is not lowered")),
        };
        let at = match self.nonnegative(index) {
            true => i,
            false => {
                let negative = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, i, 0);
                let from_end = self.fb.ins().iadd(len, i);
                self.fb.ins().select(negative, from_end, i)
            }
        };
        let within = self.fb.ins().icmp(IntCC::UnsignedLessThan, at, len);
        let inside = match fits {
            Some(fits) => self.fb.ins().band(within, fits),
            None => within,
        };
        let shown = self.fb.ins().fcvt_from_sint(F64, i);
        let count = self.fb.ins().fcvt_from_sint(F64, len);
        self.guard(inside, INDEX_OUT_OF_BOUNDS, shown, count);
        Ok(at)
    }

    pub(super) fn load_element(&mut self, data: Value, at: Value, elem: Kind) -> Value {
        let offset = self.fb.ins().ishl_imm_u(at, 3);
        let addr = self.fb.ins().iadd(data, offset);
        let raw = self.fb.ins().load(slot_type(elem), MemFlagsData::trusted(), addr, 0);
        match (elem, self.width) {
            (Kind::Int, Width::Wide) => self.fb.ins().sextend(types::I128, raw),
            _ => raw,
        }
    }

    pub(super) fn slot_for(&mut self, v: Value, k: Kind, elem: Kind) -> Result<Value, String> {
        match (k, elem) {
            (Kind::Int, Kind::Num) => Ok(self.float_of(v)),
            (Kind::Int, Kind::Int) if self.width == Width::Wide => {
                let narrow = self.fb.ins().ireduce(types::I64, v);
                let back = self.fb.ins().sextend(types::I128, narrow);
                let past = self.fb.ins().icmp(IntCC::NotEqual, back, v);
                self.overflow(past);
                Ok(narrow)
            }
            (k, elem) if k == elem => Ok(v),
            (k, elem) => Err(format!("a {k:?} value is not stored as a {elem:?} element")),
        }
    }

    pub(super) fn fit_array(&mut self, v: Value, from: Kind, to: Kind) -> Result<Value, String> {
        match (from, to) {
            (from, to) if from == to => Ok(v),
            (Kind::IntArray, Kind::NumArray) => Ok(self.call_rt("acord_arr_floats", &[v])),
            (from, to) => Err(format!("an array of {from:?} meets an array of {to:?}")),
        }
    }

    pub(super) fn store_element(&mut self, data: Value, at: Value, value: Value) {
        let offset = self.fb.ins().ishl_imm_u(at, 3);
        let addr = self.fb.ins().iadd(data, offset);
        self.fb.ins().store(MemFlagsData::trusted(), value, addr, 0);
    }

    pub(super) fn element_of(&mut self, borrowed: Borrowed, index: &Expr) -> Result<(Value, Kind), String> {
        if let Kind::Tuple(id) = borrowed.kind {
            return self.slot_of(borrowed, id, index);
        }
        let elem = self.element(borrowed.kind).ok_or_else(|| format!("index of {:?} declines", borrowed.kind))?;
        let at = match borrowed.named.clone() {
            Some(name) => self.position(&name, index, borrowed.len)?,
            None => self.index_into(index, borrowed.len)?,
        };
        let value = self.load_element(borrowed.data, at, elem);
        if is_buffer(elem) {
            self.retain(value);
        }
        self.give_back(borrowed);
        Ok((value, elem))
    }

    fn slot_of(&mut self, borrowed: Borrowed, id: u32, index: &Expr) -> Result<(Value, Kind), String> {
        let kinds = self.layouts.borrow().tuple_kinds(id).to_vec();
        let place = constant_index(index).ok_or("a tuple is read at a constant place")?;
        let place = if place < 0 { kinds.len() as i64 + place } else { place };
        let kind = *usize::try_from(place).ok().and_then(|at| kinds.get(at)).ok_or("a tuple's place is past its end")?;
        let value = self.fb.ins().load(slot_type(kind), MemFlagsData::trusted(), borrowed.data, 8 * place as i32);
        if is_buffer(kind) {
            self.retain(value);
        }
        self.give_back(borrowed);
        Ok((value, kind))
    }

    pub(super) fn push_onto(&mut self, items: &Expr, value: &Expr) -> Result<(Value, Kind), String> {
        let named = matches!(items, Expr::Ident(_));
        let mut early = None;
        if !named {
            early = Some(self.push_target(items, None)?);
        }
        let (v, k) = self.owned_array(value)?;
        let (handle, kind) = match early {
            Some(found) => found,
            None => self.push_target(items, Some(k))?,
        };
        let elem = self.element(kind).ok_or_else(|| format!("pushing onto {kind:?}"))?;
        let v = self.slot_for(v, k, elem)?;
        let refs = self.fb.ins().load(types::I64, MemFlagsData::trusted(), handle, REFS);
        let len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), handle, LEN);
        let cap = self.fb.ins().load(types::I64, MemFlagsData::trusted(), handle, CAP);
        let alone = self.fb.ins().icmp_imm_s(IntCC::Equal, refs, 1);
        let room = self.fb.ins().icmp(IntCC::UnsignedLessThan, len, cap);
        let fits = self.fb.ins().band(alone, room);
        let grow = self.fb.create_block();
        let put = self.fb.create_block();
        self.fb.set_cold_block(grow);
        self.fb.append_block_param(put, types::I64);
        self.fb.ins().brif(fits, put, &[handle.into()], grow, &[]);
        self.fb.switch_to_block(grow);
        self.fb.seal_block(grow);
        let grown = self.call_rt("acord_arr_grow", &[handle]);
        self.fb.ins().jump(put, &[grown.into()]);
        self.fb.switch_to_block(put);
        self.fb.seal_block(put);
        let target = self.fb.block_params(put)[0];
        let data = self.fb.ins().iadd_imm_s(target, DATA as i64);
        self.store_element(data, len, v);
        let longer = self.fb.ins().iadd_imm_s(len, 1);
        self.fb.ins().store(MemFlagsData::trusted(), longer, target, LEN);
        self.known.lengths.insert(target, longer);
        if is_buffer(elem) {
            let holds = self.fb.ins().iconst(types::I64, EVERY as i64);
            self.fb.ins().store(MemFlagsData::trusted(), holds, target, HOLDS);
        }
        Ok((target, kind))
    }

    fn push_target(&mut self, items: &Expr, elem: Option<Kind>) -> Result<(Value, Kind), String> {
        if is_empty_array(items) {
            let kind = elem.and_then(|elem| self.layouts.borrow_mut().array_of(elem)).unwrap_or(Kind::NumArray);
            return Ok((self.empty_array(), kind));
        }
        self.owned_array(items)
    }

    pub(super) fn range_of(&mut self, from: &Expr, to: &Expr) -> Result<(Value, Kind), String> {
        let lo = self.lower_index_bound(from)?;
        let hi = self.lower_index_bound(to)?;
        let (lo, hi) = (self.narrow(lo), self.narrow(hi));
        let (flo, fhi) = (self.fb.ins().fcvt_from_sint(F64, lo), self.fb.ins().fcvt_from_sint(F64, hi));
        self.check_range_size(flo, fhi);
        let span = self.fb.ins().isub(hi, lo);
        let none = self.fb.ins().iconst(types::I64, 0);
        let count = self.fb.ins().smax(span, none);
        let handle = self.new_array(count, 0);
        let data = self.fb.ins().iadd_imm_s(handle, DATA as i64);
        let index = self.fb.declare_var(types::I64);
        self.fb.def_var(index, none);
        let header = self.fb.create_block();
        let body = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);
        self.fb.switch_to_block(header);
        let i = self.fb.use_var(index);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, count);
        self.fb.ins().brif(more, body, &[], after, &[]);
        self.fb.switch_to_block(body);
        self.fb.seal_block(body);
        let n = self.fb.ins().iadd(lo, i);
        let x = match self.width {
            Width::Float => self.fb.ins().fcvt_from_sint(F64, n),
            Width::Narrow | Width::Wide => n,
        };
        self.store_element(data, i, x);
        let next = self.fb.ins().iadd_imm_s(i, 1);
        self.fb.def_var(index, next);
        self.fb.ins().jump(header, &[]);
        self.fb.seal_block(header);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        let kind = match self.width {
            Width::Float => Kind::NumArray,
            Width::Narrow | Width::Wide => Kind::IntArray,
        };
        Ok((handle, kind))
    }

    fn narrow(&mut self, v: Value) -> Value {
        match self.width {
            Width::Wide => self.fb.ins().ireduce(types::I64, v),
            Width::Float | Width::Narrow => v,
        }
    }

    pub(super) fn whole_reduction(&mut self, name: &str, items: &Borrowed) -> Value {
        let acc = self.fb.declare_var(self.ty(Kind::Int));
        let index = self.fb.declare_var(types::I64);
        let first = match name {
            "sum" => {
                let none = self.int_const(0);
                self.fb.def_var(acc, none);
                0
            }
            _ => {
                let zero = self.fb.ins().iconst(types::I64, 0);
                let head = self.load_element(items.data, zero, Kind::Int);
                self.fb.def_var(acc, head);
                1
            }
        };
        let start = self.fb.ins().iconst(types::I64, first);
        self.fb.def_var(index, start);
        let header = self.fb.create_block();
        let body = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);
        self.fb.switch_to_block(header);
        let i = self.fb.use_var(index);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, items.len);
        self.fb.ins().brif(more, body, &[], after, &[]);
        self.fb.switch_to_block(body);
        self.fb.seal_block(body);
        let x = self.load_element(items.data, i, Kind::Int);
        let held = self.fb.use_var(acc);
        let next = match name {
            "sum" => self.checked(Op::Add, held, x),
            "min" => {
                let less = self.fb.ins().icmp(IntCC::SignedLessThan, x, held);
                self.fb.ins().select(less, x, held)
            }
            _ => {
                let more = self.fb.ins().icmp(IntCC::SignedGreaterThan, x, held);
                self.fb.ins().select(more, x, held)
            }
        };
        self.fb.def_var(acc, next);
        let i = self.fb.use_var(index);
        let step = self.fb.ins().iadd_imm_s(i, 1);
        self.fb.def_var(index, step);
        self.fb.ins().jump(header, &[]);
        self.fb.seal_block(header);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.fb.use_var(acc)
    }

    fn compound_lit(&mut self, lowered: Vec<(Value, Kind)>) -> Result<(Value, Kind), String> {
        let kinds: Vec<Kind> = lowered.iter().map(|&(_, k)| as_resolved(k)).collect();
        let kind = match kinds.iter().all(|&k| k == kinds[0]) {
            true => self.layouts.borrow_mut().array_of(kinds[0]),
            false if kinds.iter().all(|k| matches!(k, Kind::Num | Kind::Str | Kind::Bool)) => {
                Some(self.layouts.borrow_mut().tuple(kinds.clone()))
            }
            false => None,
        }
        .ok_or("an array of mixed arrays is not lowered")?;
        let holds = self.holding(kind, &kinds)?;
        let mut slots = Vec::with_capacity(lowered.len());
        for (&(v, k), &want) in lowered.iter().zip(&kinds) {
            slots.push(self.slot_for(v, k, want)?);
        }
        let count = self.fb.ins().iconst(types::I64, slots.len() as i64);
        let handle = self.new_array(count, holds);
        for (i, v) in slots.into_iter().enumerate() {
            self.fb.ins().store(MemFlagsData::trusted(), v, handle, DATA + 8 * i as i32);
        }
        Ok((handle, kind))
    }

    pub(super) fn empty_array(&mut self) -> Value {
        self.call_rt("acord_arr_empty", &[])
    }

    pub(super) fn new_array(&mut self, len: Value, holds: u64) -> Value {
        let holds = self.fb.ins().iconst(types::I64, holds as i64);
        self.call_rt("acord_arr_alloc", &[len, holds])
    }

    pub(super) fn lower_array_lit(&mut self, xs: &[Expr]) -> Result<(Value, Kind), String> {
        let mut lowered: Vec<(Value, Kind)> = Vec::with_capacity(xs.len());
        for x in xs {
            lowered.push(self.owned_array(x)?);
        }
        if let Some(&(_, first)) = lowered.first()
            && (is_array(first) || lowered.iter().any(|&(_, k)| as_resolved(k) != as_resolved(first)))
        {
            return self.compound_lit(lowered);
        }
        let numbers = lowered.iter().all(|(_, k)| matches!(k, Kind::Int | Kind::Num));
        let whole = lowered.iter().all(|(_, k)| *k == Kind::Int);
        let elem = match lowered.first() {
            None => Kind::Num,
            Some(_) if whole && self.width != Width::Float => Kind::Int,
            Some(_) if numbers => Kind::Num,
            Some(&(_, k)) => k,
        };
        let kind = match elem {
            Kind::Int => Kind::IntArray,
            other => array_of(other).ok_or_else(|| format!("array of {other:?} is not lowered"))?,
        };
        let mut slots: Vec<Value> = Vec::with_capacity(xs.len());
        for (v, k) in lowered {
            slots.push(self.slot_for(v, k, elem).map_err(|_| "heterogeneous array literal declines".to_string())?);
        }
        if xs.is_empty() {
            return Ok((self.empty_array(), Kind::NumArray));
        }
        let count = self.fb.ins().iconst(types::I64, xs.len() as i64);
        let handle = self.new_array(count, self.holding(kind, &[])?);
        for (i, v) in slots.into_iter().enumerate() {
            self.fb.ins().store(MemFlagsData::trusted(), v, handle, DATA + 8 * i as i32);
        }
        Ok((handle, kind))
    }
}
