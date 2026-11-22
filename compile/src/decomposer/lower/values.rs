use std::collections::HashMap;

use acord_core::interp::{Expr, Stmt};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, Value};
use cranelift_frontend::Variable;

use super::super::dynlower::{mentioned_in, signature_of};
use super::super::dynrt::op_code;
use super::super::resolve::{globals_read, kind_in, variant_name};
use super::super::valuert::{kind_code, variant_code};
use super::{as_resolved, is_buffer, Kind, Lower, F64, STATUS_OFFSET};

fn native(name: &str, kind: Kind) -> Option<&'static str> {
    match (name, kind) {
        ("sort", Kind::NumArray | Kind::BoolArray) => Some("acord_arr_sorted_floats"),
        ("sort", Kind::IntArray(_)) => Some("acord_arr_sorted_wholes"),
        ("distinct" | "unique", Kind::NumArray | Kind::BoolArray) => Some("acord_arr_distinct_floats"),
        ("distinct" | "unique", Kind::IntArray(_)) => Some("acord_arr_distinct_wholes"),
        _ => None,
    }
}

impl Lower<'_, '_> {
    pub(super) fn value_call(&mut self, name: &str, args: &[Expr]) -> Result<(Value, Kind), String> {
        let [arg] = args else {
            return Err(format!("{name}() with {} arguments is not lowered", args.len()));
        };
        let borrowed = self.borrow_array(arg)?;
        let kind = borrowed.kind;
        let Some(ret) = super::super::resolve::value_builtin(name, &[kind]) else {
            self.give_back(borrowed);
            return Err(format!("{name}() of {kind:?} is not lowered"));
        };
        let handle = self.handle_of(&borrowed);
        let contract = self.contract(ret).ok_or_else(|| format!("{name}() of {ret:?} has no array contract"))?;
        if let Some(native) = native(name, kind) {
            let out = self.call_rt_returning(native, &[handle], contract);
            self.give_back(borrowed);
            return Ok((out, ret));
        }
        let site = self.fb.ins().iconst(types::I64, super::super::valuert::site(name, &[kind], ret));
        self.publish_depth();
        let out = self.call_rt_returning("acord_value_call", &[self.state, site, handle], contract);
        self.give_back(borrowed);
        self.check_status();
        Ok((out, ret))
    }
}

impl Lower<'_, '_> {
    pub(super) fn is_value(&self, e: &Expr) -> bool {
        if !self.holds_values {
            return false;
        }
        let kinds: HashMap<String, Kind> = self
            .var_kinds
            .iter()
            .chain(&self.hidden)
            .chain(&self.bound)
            .map(|(name, &kind)| (name.clone(), as_resolved(kind)))
            .collect();
        kind_in(e, &kinds, self.fn_ret, self.layouts) == Some(Kind::Value)
    }

    pub(super) fn lower_value(&mut self, e: &Expr) -> Result<Value, String> {
        match e {
            Expr::Ident(name) if self.kind_of(name) == Kind::Value => {
                let var = self.var_for(name);
                let held = self.get(var);
                let (ptr, len) = self.text_of(name);
                let read = self.call_rt("acord_dyn_read", &[self.state, held, ptr, len]);
                self.check_status();
                Ok(read)
            }
            Expr::Ident(name) if !self.var_kinds.contains_key(name) => {
                let (ptr, len) = self.text_of(name);
                let read = self.call_rt("acord_dyn_ident", &[self.state, ptr, len]);
                self.check_status();
                Ok(read)
            }
            Expr::BinOp(op, a, b) => {
                let a = self.boxed_of(a)?;
                let b = self.boxed_of(b)?;
                let code = self.fb.ins().iconst(types::I64, op_code(*op));
                self.publish_depth();
        let out = self.call_rt("acord_dyn_binop", &[self.state, code, a, b]);
                self.drop_values(&[a, b]);
                self.check_status();
                Ok(out)
            }
            Expr::UnaryOp(op, a) => {
                let a = self.boxed_of(a)?;
                let code = self.fb.ins().iconst(types::I64, op_code(*op));
                self.publish_depth();
        let out = self.call_rt("acord_dyn_unop", &[self.state, code, a]);
                self.drop_values(&[a]);
                self.check_status();
                Ok(out)
            }
            Expr::Index(a, i) => {
                let a = self.boxed_of(a)?;
                let i = self.boxed_of(i)?;
                self.publish_depth();
        let out = self.call_rt("acord_dyn_index", &[self.state, a, i]);
                self.drop_values(&[a, i]);
                self.check_status();
                Ok(out)
            }
            Expr::Field(target, name) => {
                let target = self.boxed_of(target)?;
                let (ptr, len) = self.text_of(name);
                self.publish_depth();
        let out = self.call_rt("acord_dyn_field", &[self.state, target, ptr, len]);
                self.drop_values(&[target]);
                self.check_status();
                Ok(out)
            }
            Expr::Call(name, args) if self.returns_value(name, args) => Ok(self.lower_call(e, name, args)?.0),
            Expr::Call(name, args) if !self.typed.contains(name) => self.call_by_name(e, name, args),
            _ => self.through(e),
        }
    }

    fn call_by_name(&mut self, e: &Expr, name: &str, args: &[Expr]) -> Result<Value, String> {
        let (ptr, len) = self.text_of(name);
        let n = self.fb.ins().iconst(types::I64, args.len() as i64);
        let target = self.call_rt("acord_dyn_direct", &[self.state, ptr, len, n]);
        let direct = self.fb.create_block();
        let interpreted = self.fb.create_block();
        let merge = self.fb.create_block();
        self.fb.append_block_param(merge, types::I64);
        self.fb.ins().brif(target, direct, &[], interpreted, &[]);

        self.fb.switch_to_block(direct);
        self.fb.seal_block(direct);
        let mut passed = vec![self.state];
        for a in args {
            passed.push(self.boxed_of(a)?);
        }
        let sig = self.fb.import_signature(signature_of(self.fb.func.signature.call_conv, self.ptr_type, args.len()));
        self.publish_depth();
        let call = self.fb.ins().call_indirect(sig, target, &passed);
        let out = self.fb.inst_results(call)[0];
        let failed = self.fb.ins().icmp_imm_s(IntCC::Equal, out, 0);
        self.propagate_failure(failed);
        self.fb.ins().jump(merge, &[out.into()]);

        self.fb.switch_to_block(interpreted);
        self.fb.seal_block(interpreted);
        let out = self.through(e)?;
        self.fb.ins().jump(merge, &[out.into()]);

        self.fb.switch_to_block(merge);
        self.fb.seal_block(merge);
        Ok(self.fb.block_params(merge)[0])
    }

    fn returns_value(&self, name: &str, args: &[Expr]) -> bool {
        if !self.typed.contains(name) {
            return false;
        }
        let kinds = self.resolved_kinds();
        let given: Option<Vec<Kind>> = args.iter().map(|a| kind_in(a, &kinds, self.fn_ret, self.layouts)).collect();
        given.is_some_and(|given| !given.contains(&Kind::Value) && self.fn_ret.get(&variant_name(name, &given)) == Some(&Kind::Value))
    }

    pub(super) fn boxed_of(&mut self, e: &Expr) -> Result<Value, String> {
        if self.is_value(e) {
            return self.lower_value(e);
        }
        let (v, kind) = self.lower_expr(e)?;
        let boxed = self.box_typed(v, kind);
        if is_buffer(kind) && !matches!(e, Expr::Ident(_)) {
            self.release(v);
        }
        Ok(boxed)
    }

    pub(super) fn box_typed(&mut self, v: Value, kind: Kind) -> Value {
        match self.fb.func.dfg.value_type(v) {
            types::I128 => {
                let (low, high) = self.fb.ins().isplit(v);
                self.call_rt("acord_value_wide", &[low, high])
            }
            F64 => {
                let word = self.fb.ins().bitcast(types::I64, MemFlagsData::new(), v);
                self.box_word(kind, word)
            }
            _ => self.box_word(kind, v),
        }
    }

    fn box_word(&mut self, kind: Kind, word: Value) -> Value {
        let code = self.fb.ins().iconst(types::I64, kind_code(kind));
        self.call_rt("acord_value_box", &[self.state, code, word])
    }

    fn through(&mut self, e: &Expr) -> Result<Value, String> {
        let mut names: Vec<String> = mentioned_in(e).into_iter().filter(|n| self.vars.contains_key(n) && self.var_kinds.contains_key(n)).collect();
        names.sort();
        let mut handles = Vec::with_capacity(names.len());
        let mut made = Vec::new();
        for name in &names {
            match self.kind_of(name) {
                Kind::Value => handles.push(self.get(self.vars[name])),
                _ => {
                    let boxed = self.boxed_of(&Expr::Ident(name.clone()))?;
                    made.push(boxed);
                    handles.push(boxed);
                }
            }
        }
        let at = self.pooled(e);
        let (ptr, len) = self.text_of(&names.join("\0"));
        let (slots, count) = self.slots_of(&handles);
        self.publish_depth();
        let out = self.call_rt("acord_dyn_through", &[self.state, at, ptr, len, slots, count]);
        self.drop_values(&made);
        self.check_status();
        Ok(out)
    }

    fn slots_of(&mut self, handles: &[Value]) -> (Value, Value) {
        let count = self.fb.ins().iconst(types::I64, handles.len() as i64);
        if handles.is_empty() {
            return (self.fb.ins().iconst(self.ptr_type, 0), count);
        }
        let slot = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, (handles.len() * 8) as u32, 3));
        for (i, &h) in handles.iter().enumerate() {
            self.fb.ins().stack_store(self.ptr_type, h, slot, (i * 8) as i32);
        }
        (self.fb.ins().stack_addr(self.ptr_type, slot, 0), count)
    }

    fn pooled(&mut self, e: &Expr) -> Value {
        let kept = Box::pin(e.clone());
        let at = &*kept as *const Expr as i64;
        self.pool.borrow_mut().exprs.push(kept);
        self.fb.ins().iconst(self.ptr_type, at)
    }

    pub(super) fn text_of(&mut self, text: &str) -> (Value, Value) {
        let gv = self.imports.text(self.fb.func, text.as_bytes()).expect("a text constant is declared in the module");
        if self.fb.func.global_value_facts[gv].is_none() {
            let ty = self.fb.func.create_memory_type(cranelift_codegen::ir::MemoryTypeData::Memory { size: text.len() as u64 });
            self.fb.func.global_value_facts[gv] = Some(cranelift_codegen::ir::pcc::Fact::Mem { ty, min_offset: 0, max_offset: 0, nullable: false });
        }
        let ptr = self.fb.ins().symbol_value(self.ptr_type, gv);
        (ptr, self.fb.ins().iconst(self.ptr_type, text.len() as i64))
    }

    pub(super) fn drop_values(&mut self, handles: &[Value]) {
        for &h in handles {
            let _ = self.call_rt("acord_dyn_drop", &[h]);
        }
    }

    fn check_status(&mut self) {
        let status = self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, STATUS_OFFSET);
        let failed = self.fb.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
        self.propagate_failure(failed);
    }

    pub(super) fn value_truth(&mut self, e: &Expr) -> Result<Value, String> {
        let held = self.lower_value(e)?;
        Ok(self.truth_of_value(held))
    }

    pub(super) fn truth_of_value(&mut self, held: Value) -> Value {
        let truth = self.call_rt("acord_dyn_truthy", &[held]);
        self.drop_values(&[held]);
        self.fb.ins().icmp_imm_s(IntCC::NotEqual, truth, 0)
    }

    pub(super) fn bind_value(&mut self, name: &str, e: &Expr) -> Result<(), String> {
        let fresh = self.boxed_of(e)?;
        let var = self.var_for(name);
        let old = self.get(var);
        self.drop_values(&[old]);
        self.set(var, fresh);
        Ok(())
    }

    pub(super) fn read_globals(&mut self, params: &[String], body: &[Stmt]) {
        for name in globals_read(params, body, self.var_kinds, self.globals) {
            let kind = self.kind_of(&name);
            let (ptr, len) = self.text_of(&name);
            let code = self.fb.ins().iconst(types::I64, kind_code(kind));
            let word = self.call_rt("acord_value_global", &[self.state, code, ptr, len]);
            self.check_status();
            let read = self.fb.ins().bitcast(F64, MemFlagsData::new(), word);
            let var = self.var_for(&name);
            self.set(var, read);
        }
    }

    pub(super) fn observe(&mut self, held: Value) {
        let code = self.fb.ins().iconst(types::I64, variant_code(self.variant));
        let _ = self.call_rt("acord_value_seen", &[self.state, code, held]);
    }

    pub(super) fn expect_kind(&mut self, v: Value, from: Kind, to: Kind) -> Value {
        let code = self.fb.ins().iconst(types::I64, variant_code(self.variant));
        if from != Kind::Value {
            let _ = self.call_rt("acord_value_refuted", &[self.state, code]);
            self.check_status();
            return self.zero_of(to);
        }
        let kind = self.fb.ins().iconst(types::I64, kind_code(to));
        let word = self.call_rt("acord_value_expected", &[self.state, kind, v, code]);
        self.drop_values(&[v]);
        self.check_status();
        self.fb.ins().bitcast(F64, MemFlagsData::new(), word)
    }

    pub(super) fn declare_values(&mut self) {
        let mut names: Vec<String> =
            self.var_kinds.iter().filter(|(n, k)| **k == Kind::Value && !self.fn_params.contains(n)).map(|(n, _)| n.clone()).collect();
        names.sort();
        for name in names {
            let var = self.var_for(&name);
            let none = self.fb.ins().iconst(types::I64, 0);
            self.set(var, none);
        }
    }

    pub(super) fn release_values(&mut self) {
        let mut names: Vec<&String> = self.var_kinds.iter().filter(|(_, k)| **k == Kind::Value).map(|(n, _)| n).collect();
        names.sort();
        let mut held: Vec<Variable> = names.into_iter().filter_map(|n| self.vars.get(n).copied()).collect();
        held.extend(self.value_holds.iter().copied());
        let handles: Vec<Value> = held.into_iter().map(|v| self.get(v)).collect();
        self.drop_values(&handles);
    }

    pub(super) fn lower_value_for(&mut self, var: &str, iter: &Expr, body: &[Stmt]) -> Result<(), String> {
        let items = self.boxed_of(iter)?;
        let hold = self.held_value(items);
        let count = self.call_rt("acord_dyn_count", &[self.state, items]);
        self.check_status();
        let none = self.fb.ins().iconst(types::I64, 0);
        let shadow = self.held_value(none);
        let outer = self.vars.insert(var.to_string(), shadow);
        let at = self.fb.declare_var(types::I64);
        let first = self.fb.ins().iconst(types::I64, 0);
        self.set(at, first);
        let header = self.fb.create_block();
        let pass = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);
        self.fb.switch_to_block(header);
        let i = self.get(at);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, count);
        self.fb.ins().brif(more, pass, &[], after, &[]);
        self.fb.switch_to_block(pass);
        self.fb.seal_block(pass);
        let item = self.call_rt("acord_dyn_item", &[items, i]);
        let old = self.get(shadow);
        self.drop_values(&[old]);
        self.set(shadow, item);
        self.terminated = false;
        let ran = self.within(0, |l| l.lower_seq(body));
        if let Some(outer) = outer {
            self.vars.insert(var.to_string(), outer);
        }
        ran?;
        if !self.terminated {
            let i = self.get(at);
            let next = self.fb.ins().iadd_imm_s(i, 1);
            self.set(at, next);
            self.fb.ins().jump(header, &[]);
        }
        self.fb.seal_block(header);
        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        self.terminated = false;
        for held in [shadow, hold] {
            let last = self.get(held);
            self.drop_values(&[last]);
            let none = self.fb.ins().iconst(types::I64, 0);
            self.set(held, none);
        }
        Ok(())
    }

    fn held_value(&mut self, handle: Value) -> Variable {
        let held = self.fb.declare_var(types::I64);
        self.set(held, handle);
        self.value_holds.push(held);
        held
    }
}

pub(super) fn speculated(given: Kind, wanted: Kind) -> bool {
    match (given, wanted) {
        (_, Kind::Value) => false,
        (Kind::Value, _) => true,
        (given, wanted) => as_resolved(given) != as_resolved(wanted),
    }
}
