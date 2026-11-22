use std::collections::HashSet;
use std::rc::Rc;

use acord_core::interp::Expr;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, Value};

use super::facts::slot_flags;
use super::{as_resolved, is_buffer, is_hidden, FrameShape, FrameSpec, Kind, LiveShape, Lower, Site, Width, SLOT, STATUS_OFFSET};
use cranelift_codegen::ir::pcc::Fact;
use crate::decomposer::callrt::{CARRIED, PENDING, PENDING_OFFSET, SPILL_OFFSET};
use crate::decomposer::cut::{cut, entry_site, live_in, Called, Learn, Owner, Target};
use crate::decomposer::integral::address;
use crate::decomposer::interval::Interval;
use crate::decomposer::resolve::variant_name;

enum Held {
    Done(Value, Kind),
    Named,
    Element { data: Value, at: Value, array: Kind, kind: Kind },
}

impl Lower<'_, '_> {
    fn outer_kind_of(&self, name: &str) -> Kind {
        self.var_kinds.get(name).or_else(|| self.hidden.get(name)).copied().unwrap_or(Kind::Num)
    }

    pub(super) fn overflow(&mut self, flag: Value) {
        self.leave_when(flag, None);
    }

    pub(super) fn overflow_into_two_slots(&mut self, flag: Value, class: usize) {
        self.leave_when(flag, Some(Learn::TwoSlots(class)));
    }

    pub(super) fn outside_offset_run(&mut self, flag: Value, guard: usize) {
        self.leave_when(flag, Some(Learn::Unguarded(guard)));
    }

    pub(super) fn outside_field_range(&mut self, flag: Value, class: usize, residue: i64) {
        self.leave_when(flag, Some(Learn::Field(class, residue)));
    }

    fn leave_when(&mut self, flag: Value, learns: Option<Learn>) {
        let cold = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.set_cold_block(cold);
        self.fb.ins().brif(flag, cold, &[], cont, &[]);
        self.fb.switch_to_block(cold);
        self.fb.seal_block(cold);
        self.hand_over(None, learns);
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    pub(super) fn propagate_or_carry(&mut self, call: Called) {
        let status = self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, STATUS_OFFSET);
        let failed = self.fb.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
        let check = self.fb.create_block();
        let carry = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.set_cold_block(check);
        self.fb.set_cold_block(carry);
        self.fb.ins().brif(failed, check, &[], cont, &[]);
        self.fb.switch_to_block(check);
        self.fb.seal_block(check);
        let carried = self.fb.ins().icmp_imm_s(IntCC::Equal, status, CARRIED);
        let recorded = self.recorded();
        self.fb.ins().brif(carried, carry, &[], self.fail_exit, &recorded);
        self.fails = true;
        self.fb.switch_to_block(carry);
        self.fb.seal_block(carry);
        self.hand_over(Some(call), None);
        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
    }

    fn hand_over(&mut self, call: Option<Called>, learns: Option<Learn>) {
        let owner = self.owner.clone().expect("an integer lowering always has its owner");
        let mut released = self.temp_handles();
        let (path, kept, vars) = match &self.cut_at {
            Some(at) => (at.path.clone(), at.frames, at.vars.clone()),
            None => (self.path.clone(), self.frames.len(), self.vars.clone()),
        };
        for frame in self.frames.clone().iter().skip(kept) {
            if let LiveShape::Array { items, .. } = frame.shape {
                released.push(items);
            }
        }
        let mut names: Vec<String> = vars.keys().filter(|n| !is_hidden(n)).cloned().collect();
        names.sort();
        let mut locals: Vec<(String, Kind)> = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        let mut frames = Vec::new();
        for (depth, frame) in self.frames.clone().iter().take(kept).enumerate() {
            let before = frame.before.map(|held| {
                let name = format!("before${depth}");
                locals.push((name.clone(), frame.var_kind));
                values.push(held);
                name
            });
            let shape = match frame.shape {
                LiveShape::Range { counter, kind, hi } => {
                    let (at, top) = (format!("at${depth}"), format!("hi${depth}"));
                    locals.push((at.clone(), kind));
                    values.push(self.fb.use_var(counter));
                    locals.push((top.clone(), kind));
                    values.push(hi);
                    FrameShape::Range { at, hi: top }
                }
                LiveShape::Array { items, kind, idx } => {
                    let (list, index) = (format!("items${depth}"), format!("idx${depth}"));
                    locals.push((list.clone(), kind));
                    values.push(items);
                    locals.push((index.clone(), Kind::Int));
                    let at = self.fb.use_var(idx);
                    values.push(self.widen(at));
                    FrameShape::Array { items: list, idx: index }
                }
            };
            frames.push(FrameSpec { shape, before });
        }
        let call = if self.cut_at.is_some() { None } else { call };
        let target = match (self.width, &call, learns) {
            (Width::Wide, None, None) => Target::Big,
            _ => Target::Wide,
        };
        let mut every = locals.clone();
        every.extend(names.iter().map(|n| (n.clone(), self.outer_kind_of(n))));
        let probe = Site {
            owner: owner.clone(),
            path: path.clone(),
            locals: every,
            frames: frames.clone(),
            call: call.clone(),
            width: self.width,
            target,
            expects: self.ret_kind,
            learns,
            enters: false,
            given: Vec::new(),
        };
        let live = live_in(&cut(&probe, target).body);
        let framed: HashSet<String> = locals.iter().map(|(name, _)| name.clone()).collect();
        for name in names {
            let kind = self.outer_kind_of(&name);
            let array = self.spans.contains_key(&name);
            let lent = self.own_lent.contains(&name);
            match (live.contains(&name) && !framed.contains(&name), array, lent) {
                (false, true, false) => {
                    let held = self.handle(&name);
                    let held = self.released_unless_frame(&name, held);
                    released.push(held);
                }
                (false, _, _) => {}
                (true, true, _) => {
                    let held = self.handle(&name);
                    if lent {
                        self.retain(held);
                    }
                    let held = self.frame_held(&name, held);
                    values.push(held);
                    locals.push((name, kind));
                }
                (true, false, _) => {
                    values.push(self.fb.use_var(vars[&name]));
                    locals.push((name, kind));
                }
            }
        }
        let carries = call.is_some();
        let given = locals
            .iter()
            .map(|(name, kind)| match (kind, self.vars.contains_key(name)) {
                (Kind::Int, true) => self.interval_of(&Expr::Ident(name.clone())),
                _ => Interval::default(),
            })
            .collect();
        let site = Site { owner, path, locals, frames, call, width: self.width, target, expects: self.ret_kind, learns, enters: false, given };
        let fits = self.spill_room.is_none_or(|room| values.len() <= room);
        if self.width == Width::Narrow && self.result.is_none() && !carries && self.top.is_none() && fits {
            let id = self.register(site);
            return self.leave_pending(id, &values, &released);
        }
        let buffer = self.spill(&values, carries);
        self.release_many(&released);
        let id = self.register(site);
        self.resume_into(id, buffer);
    }

    fn leave_pending(&mut self, id: usize, values: &[Value], released: &[Value]) {
        let spill = self.fb.ins().load(self.ptr_type, MemFlagsData::trusted(), self.state, SPILL_OFFSET);
        super::facts::spilled(self.fb.func, (values.len() as u64) * SLOT as u64);
        for (i, &v) in values.iter().enumerate() {
            self.fb.ins().store(MemFlagsData::trusted(), v, spill, i as i32 * SLOT);
        }
        self.release_many(released);
        let site = self.fb.ins().iconst(types::I64, id as i64);
        self.fb.ins().store(MemFlagsData::trusted(), site, self.state, PENDING_OFFSET);
        let pending = self.fb.ins().iconst(types::I64, PENDING);
        self.fb.ins().store(MemFlagsData::trusted(), pending, self.state, STATUS_OFFSET);
        let nothing = self.nothing_of(self.ret_kind).expect("the shared empty array has a cell");
        let failed = self.fb.ins().iconst(types::I64, 1);
        self.finish(nothing, failed);
    }

    fn after_call(&mut self, call: Called, v: Value, failed: Value) -> Value {
        let ty = self.fb.func.dfg.value_type(v);
        let check = self.fb.create_block();
        let settle = self.fb.create_block();
        let other = self.fb.create_block();
        let carry = self.fb.create_block();
        let cont = self.fb.create_block();
        for cold in [check, settle, other, carry] {
            self.fb.set_cold_block(cold);
        }
        self.fb.append_block_param(cont, ty);
        self.fb.ins().brif(failed, check, &[], cont, &[v.into()]);

        self.fb.switch_to_block(check);
        self.fb.seal_block(check);
        let status = self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, STATUS_OFFSET);
        let pending = self.fb.ins().icmp_imm_s(IntCC::Equal, status, PENDING);
        self.fb.ins().brif(pending, settle, &[], other, &[]);

        self.fb.switch_to_block(settle);
        self.fb.seal_block(settle);
        let out = self.out_slot(call.kind);
        self.publish_depth();
        let _ = self.call_rt("acord_settle", &[self.state, out]);
        let settled = self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, STATUS_OFFSET);
        let got = self.fb.ins().load(ty, slot_flags(call.kind, false), out, 0);
        let still = self.fb.ins().icmp_imm_s(IntCC::NotEqual, settled, 0);
        self.fb.ins().brif(still, other, &[], cont, &[got.into()]);

        self.fb.switch_to_block(other);
        self.fb.seal_block(other);
        let status = self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, STATUS_OFFSET);
        let carried = self.fb.ins().icmp_imm_s(IntCC::Equal, status, CARRIED);
        let recorded = self.recorded();
        self.fb.ins().brif(carried, carry, &[], self.fail_exit, &recorded);
        self.fails = true;

        self.fb.switch_to_block(carry);
        self.fb.seal_block(carry);
        self.hand_over(Some(call), None);

        self.fb.switch_to_block(cont);
        self.fb.seal_block(cont);
        self.fb.block_params(cont)[0]
    }

    fn out_slot(&mut self, kind: Kind) -> Value {
        let mut slot = StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 4);
        if let Some(contract) = self.contract(kind) {
            let out = self.out_type(&contract);
            slot = slot.with_fact(Fact::Mem { ty: out, min_offset: 0, max_offset: 0, nullable: false });
        }
        let slot = self.fb.create_sized_stack_slot(slot);
        self.fb.ins().stack_addr(self.ptr_type, slot, 0)
    }

    fn spill(&mut self, values: &[Value], carried: bool) -> Value {
        let slots = values.len() + usize::from(carried);
        let size = (slots.max(1) as u32) * SLOT as u32;
        let buffer = match self.spill_area {
            Some(area) => {
                let held = &mut self.fb.func.sized_stack_slots[area];
                held.size = held.size.max(size);
                area
            }
            None => {
                let area = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 4));
                self.spill_area = Some(area);
                area
            }
        };
        for (i, &v) in values.iter().enumerate() {
            self.fb.ins().stack_store(self.ptr_type, v, buffer, i as i32 * SLOT);
        }
        self.fb.ins().stack_addr(self.ptr_type, buffer, 0)
    }

    fn register(&mut self, site: Site) -> usize {
        let sites = self.sites.expect("an integer lowering always records its sites");
        let mut sites = sites.borrow_mut();
        sites.push(Rc::new(site));
        sites.len() - 1
    }

    fn resume_into(&mut self, id: usize, buffer: Value) {
        let site = self.fb.ins().iconst(types::I64, id as i64);
        let out = match self.result {
            Some(result) => self.fb.ins().iadd_imm_s(result, i64::from(self.result_at)),
            None => self.out_slot(self.ret_kind),
        };
        self.publish_depth();
        let _ = self.call_rt("acord_resume", &[self.state, site, buffer, out]);
        match self.result {
            Some(_) => {
                let done = self.fb.ins().iconst(types::I64, 0);
                self.fb.ins().return_(&[done]);
            }
            None => {
                let ty = self.ty(self.ret_kind);
                let value = self.fb.ins().load(ty, slot_flags(self.ret_kind, false), out, 0);
                let status = self.fb.ins().load(types::I64, MemFlagsData::trusted(), self.state, STATUS_OFFSET);
                self.fb.ins().return_(&[value, status]);
            }
        }
    }

    fn held_element(&mut self, a: &Expr) -> Result<Option<Held>, String> {
        let Expr::Index(base, index) = a else { return Ok(None) };
        let Expr::Ident(name) = &**base else { return Ok(None) };
        let kind = self.kind_of(name);
        let Some(elem) = self.element(kind).filter(|&elem| is_buffer(elem) && !matches!(kind, Kind::Tuple(_))) else {
            return Ok(None);
        };
        let borrowed = self.borrow_array(base)?;
        let at = self.position(name, index, borrowed.len)?;
        self.checked_at.insert(at);
        Ok(Some(Held::Element { data: borrowed.data, at, array: kind, kind: elem }))
    }

    pub(super) fn call_user(&mut self, call: &Expr, name: &str, args: &[Expr]) -> Result<(Value, Kind), String> {
        let mut lowered: Vec<Held> = Vec::with_capacity(args.len());
        let mut kinds: Vec<Kind> = Vec::with_capacity(args.len());
        for (at, a) in args.iter().enumerate() {
            match a {
                Expr::Ident(n) if is_buffer(self.kind_of(n)) => {
                    lowered.push(Held::Named);
                    kinds.push(as_resolved(self.kind_of(n)));
                }
                _ => match self.held_element(a)? {
                    Some(element @ Held::Element { kind, .. }) => {
                        lowered.push(element);
                        kinds.push(kind);
                    }
                    _ => {
                        let class = self.ranges.parameter_class(name, at);
                        let (v, k) = self.owned_array_as(a, Kind::IntArray(self.ranges.parameter(name, at)), class)?;
                        lowered.push(Held::Done(v, k));
                        kinds.push(as_resolved(k));
                    }
                },
            }
        }
        let variant = variant_name(name, &kinds);
        let id = *self.user_ids.get(&variant).ok_or_else(|| format!("{variant} is not compiled"))?;
        let fref = self.import(id);
        let ret = self.fn_ret.get(&variant).copied().unwrap_or(Kind::Num);
        let continued = self.width == Width::Wide
            && self.owners.is_some_and(|o| o.contains_key(&variant))
            && !self.wide_ids.is_some_and(|w| w.contains_key(&variant));
        let lends = match continued {
            true => Vec::new(),
            false => self.fn_lent.get(&variant).cloned().unwrap_or_default(),
        };
        let mut given = Vec::with_capacity(args.len());
        let mut lent = Vec::new();
        for (i, (a, held)) in args.iter().zip(lowered).enumerate() {
            let lend = lends.get(i).copied().unwrap_or(false);
            given.push(match (held, lend) {
                (Held::Named, true) => {
                    let Expr::Ident(n) = a else { unreachable!("only a named array is held back") };
                    (self.array_var(n)?, self.kind_of(n))
                }
                (Held::Named, false) => self.owned_array(a)?,
                (Held::Element { data, at, array, kind }, lend) => {
                    let element = self.load_element(data, at, array);
                    if !lend {
                        self.retain(element);
                    }
                    (element, kind)
                }
                (Held::Done(v, k), true) => {
                    lent.push(self.borrow_lowered(a, v, k)?);
                    (v, k)
                }
                (Held::Done(v, k), false) => (v, k),
            });
        }
        let called = Called { at: address(call), kind: ret, callee: name.to_string() };
        let (v, ret) = self.emit_user_call(called, &variant, fref, given)?;
        for borrowed in lent {
            self.give_back(borrowed);
        }
        Ok((v, ret))
    }

    fn emit_user_call(
        &mut self,
        mut called: Called,
        variant: &str,
        fref: cranelift_codegen::ir::FuncRef,
        given: Vec<(Value, Kind)>,
    ) -> Result<(Value, Kind), String> {
        if self.width == Width::Float {
            let mut arg_vals = vec![self.state];
            arg_vals.extend(self.current_depth());
            for (v, k) in given {
                arg_vals.push(self.float_operand(v, k).0);
            }
            let call_inst = self.fb.ins().call(fref, &arg_vals);
            let &[v, failed] = self.fb.inst_results(call_inst) else { unreachable!("a typed call returns its value and whether it failed") };
            self.propagate_failure(failed);
            return Ok((v, called.kind));
        }
        let wide = match (self.width, self.wide_ids) {
            (Width::Wide, _) => self.owners.and_then(|o| o.get(variant)).cloned(),
            (Width::Narrow, Some(set)) if set.contains_key(variant) => self.owners.and_then(|o| o.get(variant)).cloned(),
            _ => None,
        };
        let mut params = self.callee_params(variant, given.len());
        if let Some(owner) = &wide {
            params = owner.params.iter().zip(params).map(|(p, k)| self.ranges.learned_kind(&owner.of, p, k)).collect();
            called.kind = self.ranges.learned_result(&owner.of, called.kind);
        }
        let mut lowered = Vec::with_capacity(given.len());
        for ((v, k), &want) in given.into_iter().zip(&params) {
            lowered.push(self.argument(v, k, want)?);
        }
        if wide.is_some()
            && let Some(&id) = self.wide_ids.and_then(|w| w.get(variant))
        {
            let fref = self.import(id);
            let mut arg_vals = vec![self.state];
            arg_vals.extend(self.current_depth());
            arg_vals.extend(lowered);
            let call_inst = self.fb.ins().call(fref, &arg_vals);
            let &[v, failed] = self.fb.inst_results(call_inst) else { unreachable!("a typed call returns its value and whether it failed") };
            let ret = called.kind;
            return Ok((self.after_call(called, v, failed), ret));
        }
        if let Some(owner) = wide.filter(|_| self.width == Width::Wide) {
            return self.call_wide(called, owner, &lowered);
        }
        let mut arg_vals = vec![self.state];
        arg_vals.extend(self.current_depth());
        arg_vals.extend(lowered);
        let call_inst = self.fb.ins().call(fref, &arg_vals);
        let &[v, failed] = self.fb.inst_results(call_inst) else { unreachable!("a typed call returns its value and whether it failed") };
        let ret = called.kind;
        match self.width {
            Width::Narrow => Ok((self.after_call(called, v, failed), ret)),
            _ => {
                self.propagate_failure(failed);
                Ok((v, ret))
            }
        }
    }

    fn callee_params(&self, name: &str, n: usize) -> Vec<Kind> {
        self.fn_param_kinds
            .and_then(|m| m.get(name))
            .cloned()
            .unwrap_or_else(|| vec![Kind::Num; n])
    }

    pub(super) fn argument(&mut self, v: Value, from: Kind, want: Kind) -> Result<Value, String> {
        match (from, want) {
            (Kind::Int, Kind::Int) | (Kind::Num, Kind::Num) => Ok(v),
            (Kind::Int, Kind::Num) => Ok(self.float_of(v)),
            (from, want) if from == want && is_buffer(from) => Ok(v),
            _ => Err(format!("a {from:?} argument for a {want:?} parameter is not lowered")),
        }
    }

    fn call_wide(&mut self, called: Called, owner: Rc<Owner>, args: &[Value]) -> Result<(Value, Kind), String> {
        let ret = called.kind;
        let id = entry_site(self.sites.expect("an integer lowering always records its sites"), &owner, ret);
        let buffer = self.spill(args, false);
        let site = self.fb.ins().iconst(types::I64, id as i64);
        let out = self.out_slot(ret);
        self.publish_depth();
        let _ = self.call_rt("acord_resume", &[self.state, site, buffer, out]);
        self.propagate_or_carry(called);
        let ty = self.ty(ret);
        Ok((self.fb.ins().load(ty, slot_flags(ret, false), out, 0), ret))
    }
}
