use acord_core::interp::{Expr, LambdaDef, Stmt, TypedHigher};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, InstBuilder, MemFlagsData, Value};
use cranelift_frontend::Variable;

use super::arrays::{is_buffer, made_kind, made_name, written_in_body, Borrowed};
use super::bounds::range_ends;
use super::{spelling_of, CutAt, Kind, Lower, Width, F64};
use crate::decomposer::integral::closure_is_whole;
use crate::decomposer::resolve::array_of;
use crate::decomposer::arrt::LEN;
use crate::decomposer::callrt::REDUCE_EMPTY;
use crate::decomposer::dynlower::own_names;
use crate::decomposer::resolve::closure_result;

enum Items {
    Borrowed(Borrowed),
    Counted { lo: Value },
}

fn returns_zero(def: &LambdaDef) -> bool {
    matches!(def.body.as_slice(), [Stmt::Return(Expr::Num(n)) | Stmt::ExprStmt(Expr::Num(n))] if *n == 0.0 && n.is_sign_positive())
}

impl Lower<'_, '_> {
    fn item(&mut self, items: &Items, i: Value) -> Value {
        match items {
            Items::Borrowed(borrowed) => self.load_element(borrowed.data, i, borrowed.kind),
            Items::Counted { lo } => self.range_item(*lo, i),
        }
    }

    pub(super) fn lower_higher(
        &mut self,
        higher: TypedHigher,
        def: &LambdaDef,
        args: &[Expr],
        want: Option<Kind>,
        class: Option<usize>,
    ) -> Result<(Value, Kind), String> {
        let (items, kind, len) = match range_ends(&args[0]) {
            Some((from, to)) => {
                let (lo, count) = self.range_span(from, to, spelling_of(&args[0]))?;
                (Items::Counted { lo }, self.range_kind(), count)
            }
            None => {
                let borrowed = self.borrow_array(&args[0])?;
                let (kind, len) = (borrowed.kind, borrowed.len);
                (Items::Borrowed(borrowed), kind, len)
            }
        };
        let elem = match kind {
            Kind::NumArray => Kind::Num,
            Kind::IntArray(_) => Kind::Int,
            other => return Err(format!("a closure over {other:?} is not lowered")),
        };
        let acc = self.fb.declare_var(F64);
        let kept = self.fb.declare_var(types::I64);
        let zero = self.f64c(0.0);
        let mut start = 0;
        let made = made_name(&args[0]);
        match higher {
            TypedHigher::Fold => {
                let (seed, k) = self.lower_expr(&args[1])?;
                let seed = self.coerce(seed, k, Kind::Num)?;
                self.fb.def_var(acc, seed);
            }
            TypedHigher::Reduce => {
                let filled = self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThan, len, 0);
                self.guard(filled, REDUCE_EMPTY, zero, zero);
                let first = self.fb.ins().iconst(types::I64, 0);
                let head = self.item(&items, first);
                let head = self.coerce(head, elem, Kind::Num)?;
                self.fb.def_var(acc, head);
                start = 1;
            }
            TypedHigher::All => {
                let unmet = self.f64c(1.0);
                self.fb.def_var(acc, unmet);
            }
            TypedHigher::Any => self.fb.def_var(acc, zero),
            TypedHigher::Map | TypedHigher::Filter => {
                let none = self.fb.ins().iconst(types::I64, 0);
                self.fb.def_var(kept, none);
            }
        }
        let result = self.closure_kind(def, elem)?;
        let built = made_kind(
            want,
            match higher {
                TypedHigher::Map => array_of(result).ok_or_else(|| format!("a map to {result:?} is not lowered"))?,
                _ => kind,
            },
        );
        if matches!(higher, TypedHigher::Map | TypedHigher::Filter) {
            let fresh = self.new_array(len, self.holding(built, &[])?, built);
            self.hidden.insert(made.clone(), built);
            self.put_array(&made, fresh);
        }
        if higher == TypedHigher::Map && returns_zero(def) {
            self.depth_once_for(len);
            if let Items::Borrowed(borrowed) = items {
                self.give_back(borrowed);
            }
            return Ok((self.take_made(&made, kept, false), built));
        }
        let out = match higher {
            TypedHigher::Map | TypedHigher::Filter => Some(self.fb.use_var(self.spans[&made].data)),
            _ => None,
        };

        let index = self.fb.declare_var(types::I64);
        let first = self.fb.ins().iconst(types::I64, start);
        self.fb.def_var(index, first);
        let header = self.fb.create_block();
        let body = self.fb.create_block();
        let next = self.fb.create_block();
        let after = self.fb.create_block();
        self.fb.ins().jump(header, &[]);

        self.fb.switch_to_block(header);
        let i = self.fb.use_var(index);
        let more = self.fb.ins().icmp(IntCC::SignedLessThan, i, len);
        self.fb.ins().brif(more, body, &[], after, &[]);

        self.fb.switch_to_block(body);
        self.fb.seal_block(body);
        let x = self.item(&items, i);
        match higher {
            TypedHigher::Map => {
                let r = self.call_closure(def, result, &[(x, elem)])?;
                let slot = self.slot_in(r, result, built, class)?;
                let out = out.expect("a map builds an array");
                self.store_element(out, i, slot, built);
                self.fb.ins().jump(next, &[]);
            }
            TypedHigher::Filter => {
                let r = self.call_closure(def, result, &[(x, elem)])?;
                let holds = self.holds(r, result);
                let keep = self.fb.create_block();
                self.fb.ins().brif(holds, keep, &[], next, &[]);
                self.fb.switch_to_block(keep);
                self.fb.seal_block(keep);
                let at = self.fb.use_var(kept);
                let out = out.expect("a filter builds an array");
                let slot = self.slot_in(x, elem, built, class)?;
                self.store_element(out, at, slot, built);
                let more = self.fb.ins().iadd_imm_s(at, 1);
                self.fb.def_var(kept, more);
                self.fb.ins().jump(next, &[]);
            }
            TypedHigher::Fold | TypedHigher::Reduce => {
                let held = self.fb.use_var(acc);
                let r = self.call_closure(def, result, &[(held, Kind::Num), (x, elem)])?;
                self.fb.def_var(acc, r);
                self.fb.ins().jump(next, &[]);
            }
            TypedHigher::All | TypedHigher::Any => {
                let r = self.call_closure(def, result, &[(x, elem)])?;
                let holds = self.holds(r, result);
                let decided = self.fb.create_block();
                match higher {
                    TypedHigher::All => self.fb.ins().brif(holds, next, &[], decided, &[]),
                    _ => self.fb.ins().brif(holds, decided, &[], next, &[]),
                };
                self.fb.switch_to_block(decided);
                self.fb.seal_block(decided);
                let answer = self.f64c((higher == TypedHigher::Any) as u8 as f64);
                self.fb.def_var(acc, answer);
                self.fb.ins().jump(after, &[]);
            }
        }

        self.fb.switch_to_block(next);
        self.fb.seal_block(next);
        let i = self.fb.use_var(index);
        let step = self.fb.ins().iadd_imm_s(i, 1);
        self.fb.def_var(index, step);
        self.fb.ins().jump(header, &[]);
        self.fb.seal_block(header);

        self.fb.switch_to_block(after);
        self.fb.seal_block(after);
        if let Items::Borrowed(borrowed) = items {
            self.give_back(borrowed);
        }
        Ok(match higher {
            TypedHigher::Map | TypedHigher::Filter => (self.take_made(&made, kept, higher == TypedHigher::Filter), built),
            TypedHigher::Fold | TypedHigher::Reduce => (self.fb.use_var(acc), Kind::Num),
            TypedHigher::All | TypedHigher::Any => (self.fb.use_var(acc), Kind::Bool),
        })
    }

    fn take_made(&mut self, made: &str, kept: Variable, shortened: bool) -> Value {
        let handle = self.handle(made);
        if shortened {
            let count = self.fb.use_var(kept);
            self.fb.ins().store(MemFlagsData::trusted(), count, handle, LEN);
        }
        self.clear_array(made);
        self.assigned.remove(made);
        handle
    }

    fn closure_kind(&mut self, def: &LambdaDef, elem: Kind) -> Result<Kind, String> {
        if self.width != Width::Float
            && closure_is_whole(def, elem == Kind::Int, self.integral, self.fn_name, self.fn_params)
        {
            return Ok(Kind::Int);
        }
        closure_result(def, &self.resolved_kinds(), self.fn_ret, self.layouts).ok_or_else(|| "the closure's result has no kind".to_string())
    }

    fn holds(&mut self, r: Value, kind: Kind) -> Value {
        match kind {
            Kind::Int => self.fb.ins().icmp_imm_s(IntCC::NotEqual, r, 0),
            _ => {
                let zero = self.f64c(0.0);
                self.fb.ins().fcmp(FloatCC::NotEqual, r, zero)
            }
        }
    }

    fn call_closure(&mut self, def: &LambdaDef, result: Kind, args: &[(Value, Kind)]) -> Result<Value, String> {
        let mut written = std::collections::HashSet::new();
        written_in_body(&def.body, &mut written);
        if !written.is_empty() {
            return Err("an element written inside a closure is not lowered".to_string());
        }
        let entered = self.cut_at.is_none();
        if entered {
            self.cut_at = Some(CutAt { path: self.path.clone(), frames: self.frames.len(), vars: self.vars.clone() });
        }
        let mut renamed: Vec<(String, Option<Variable>)> = Vec::new();
        for name in own_names(def) {
            let kind = self.kind_of(&name);
            if is_buffer(kind) {
                return Err(format!("the {} '{name}' inside a closure is not lowered", kind.word()));
            }
            let copy = match self.vars.get(&name).copied() {
                Some(outer) => self.fb.use_var(outer),
                None => self.zero_of(kind),
            };
            let own = self.fb.declare_var(self.ty(kind));
            self.fb.def_var(own, copy);
            renamed.push((name.clone(), self.vars.insert(name, own)));
        }
        let mut shadowed: Vec<(String, Option<Kind>)> = Vec::new();
        for (param, &(arg, kind)) in def.params.iter().zip(args) {
            shadowed.push((param.clone(), self.bound.insert(param.clone(), kind)));
            let own = self.fb.declare_var(self.ty(kind));
            self.fb.def_var(own, arg);
            renamed.push((param.clone(), self.vars.insert(param.clone(), own)));
        }
        let limit = self.limits.call_depth.filter(|_| self.tracks_depth());
        if let Some(limit) = limit {
            self.enter_depth(limit as i64);
        }
        let done = self.fb.create_block();
        let value = self.fb.declare_var(self.ty(result));
        let outer = self.returning.replace((done, value, result));
        let terminated = std::mem::replace(&mut self.terminated, false);
        let unchecked = std::mem::take(&mut self.unchecked);
        let offsets = std::mem::take(&mut self.offsets);
        let boxes = std::mem::take(&mut self.boxes);
        let held = (std::mem::take(&mut self.held), std::mem::take(&mut self.holdable));
        let lowered = self.lower_seq_tail(&def.body);
        self.unchecked = unchecked;
        self.offsets = offsets;
        self.boxes = boxes;
        (self.held, self.holdable) = held;
        let ended = self.terminated;
        self.returning = outer;
        self.terminated = terminated;
        for (name, previous) in renamed.into_iter().rev() {
            match previous {
                Some(v) => self.vars.insert(name, v),
                None => self.vars.remove(&name),
            };
        }
        for (name, previous) in shadowed.into_iter().rev() {
            match previous {
                Some(k) => self.bound.insert(name, k),
                None => self.bound.remove(&name),
            };
        }
        if entered {
            self.cut_at = None;
        }
        lowered?;
        if !ended {
            self.fb.ins().jump(done, &[]);
        }
        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        if limit.is_some() {
            self.leave_depth();
        }
        Ok(self.fb.use_var(value))
    }
}
