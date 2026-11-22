use acord_core::interp::{Expr, Op};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, Block, InstBuilder, InstructionData, Opcode, StackSlotData, StackSlotKind, Value, ValueDef};

use super::{float_cc, Kind, Lower, Width, DIVISION_BY_ZERO, EXACT_DIV, F64, MODULO_BY_ZERO};
use crate::decomposer::integral::{exponent_literal, nonzero_literal};
use crate::decomposer::interval::{literal, power, two_to};
use crate::decomposer::widert::{CEIL, EXACT, FLOOR, REM};

const SQUARE_ROOT_OF_MAX: i64 = 3037000499;

pub(super) fn int_cc(op: Op) -> Option<IntCC> {
    Some(match op {
        Op::Lt => IntCC::SignedLessThan,
        Op::Gt => IntCC::SignedGreaterThan,
        Op::Lte => IntCC::SignedLessThanOrEqual,
        Op::Gte => IntCC::SignedGreaterThanOrEqual,
        Op::Eq => IntCC::Equal,
        Op::Neq => IntCC::NotEqual,
        _ => return None,
    })
}

fn divisibility(e: &Expr) -> Option<(bool, &Expr, &Expr)> {
    let Expr::BinOp(op @ (Op::Eq | Op::Neq), lhs, rhs) = e else { return None };
    if !matches!(**rhs, Expr::Num(z) if z == 0.0) {
        return None;
    }
    let Expr::BinOp(Op::Mod, num, den) = &**lhs else { return None };
    Some((*op == Op::Eq, num, den))
}

fn power_of_two(d: i64) -> Option<u32> {
    let m = d.unsigned_abs();
    (m > 1 && m.is_power_of_two()).then(|| m.trailing_zeros())
}

impl Lower<'_, '_> {
    pub(super) fn int_const(&mut self, n: i64) -> Value {
        let v = self.fb.ins().iconst(types::I64, n);
        self.widen(v)
    }

    pub(super) fn widen(&mut self, v: Value) -> Value {
        match self.width {
            Width::Wide => self.fb.ins().sextend(types::I128, v),
            Width::Float | Width::Narrow => v,
        }
    }

    pub(super) fn float_of(&mut self, v: Value) -> Value {
        match self.width {
            Width::Wide => {
                let (lo, hi) = self.fb.ins().isplit(v);
                self.call_rt("acord_wide_float", &[lo, hi])
            }
            Width::Float | Width::Narrow => self.fb.ins().fcvt_from_sint(F64, v),
        }
    }

    pub(super) fn str_of_int(&mut self, v: Value) -> Value {
        match self.width {
            Width::Wide => {
                let (lo, hi) = self.fb.ins().isplit(v);
                self.call_rt("acord_wide_str", &[lo, hi])
            }
            Width::Float | Width::Narrow => self.call_rt("acord_str_int", &[v]),
        }
    }

    pub(super) fn float_operand(&mut self, v: Value, k: Kind) -> (Value, Kind) {
        match k {
            Kind::Int => (self.float_of(v), Kind::Num),
            other => (v, other),
        }
    }

    fn compare_const(&mut self, cc: IntCC, v: Value, n: i64) -> Value {
        let c = self.int_const(n);
        self.fb.ins().icmp(cc, v, c)
    }

    fn scratch(&mut self) -> Value {
        let slot = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 4));
        self.fb.ins().stack_addr(self.ptr_type, slot, 0)
    }

    fn wide_call(&mut self, symbol: &str, code: Option<i64>, a: Value, b: Value) -> (Value, Value) {
        let (alo, ahi) = self.fb.ins().isplit(a);
        let (blo, bhi) = self.fb.ins().isplit(b);
        let out = self.scratch();
        let mut args = Vec::with_capacity(6);
        if let Some(code) = code {
            args.push(self.fb.ins().iconst(types::I64, code));
        }
        args.extend([alo, ahi, blo, bhi, out]);
        let flag = self.call_rt(symbol, &args);
        (out, flag)
    }

    fn wide_result(&mut self, out: Value) -> Value {
        self.fb.ins().load(types::I128, cranelift_codegen::ir::MemFlagsData::trusted(), out, 0)
    }

    fn one_slot(&mut self, v: Value) -> (Value, Value) {
        let narrow = self.fb.ins().ireduce(types::I64, v);
        let back = self.fb.ins().sextend(types::I128, narrow);
        (narrow, self.fb.ins().icmp(IntCC::Equal, back, v))
    }

    fn wide_or_helper(&mut self, small: Value, fast: impl FnOnce(&mut Self) -> Value, helper: impl FnOnce(&mut Self) -> Value) -> Value {
        let inline = self.fb.create_block();
        let slow = self.fb.create_block();
        let done = self.fb.create_block();
        let joined = self.fb.append_block_param(done, types::I128);
        self.fb.set_cold_block(slow);
        self.fb.ins().brif(small, inline, &[], slow, &[]);
        self.fb.switch_to_block(inline);
        self.fb.seal_block(inline);
        let quick = fast(self);
        self.fb.ins().jump(done, &[quick.into()]);
        self.fb.switch_to_block(slow);
        self.fb.seal_block(slow);
        let general = helper(self);
        self.fb.ins().jump(done, &[general.into()]);
        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        joined
    }

    fn wide_product(&mut self, a: Value, b: Value) -> Value {
        let (_, a_fits) = self.one_slot(a);
        let (_, b_fits) = self.one_slot(b);
        let small = self.fb.ins().band(a_fits, b_fits);
        self.wide_or_helper(
            small,
            |s| s.fb.ins().imul(a, b),
            |s| {
                let (out, flag) = s.wide_call("acord_wide_mul", None, a, b);
                s.overflow(flag);
                s.wide_result(out)
            },
        )
    }

    pub(super) fn checked(&mut self, op: Op, a: Value, b: Value) -> Value {
        let key = match op {
            Op::Sub => (op, a, b),
            _ => (op, a.min(b), a.max(b)),
        };
        if let Some(&r) = self.known.results.get(&key) {
            return r;
        }
        let r = self.emit_checked(op, a, b);
        self.known.results.insert(key, r);
        r
    }

    fn unchecked(&mut self, op: Op, a: Value, b: Value) -> Value {
        match op {
            Op::Add => self.fb.ins().iadd(a, b),
            Op::Sub => self.fb.ins().isub(a, b),
            _ => self.fb.ins().imul(a, b),
        }
    }

    fn emit_checked(&mut self, op: Op, a: Value, b: Value) -> Value {
        match self.width {
            Width::Wide if op == Op::Mul => self.wide_product(a, b),
            Width::Wide => {
                let r = match op {
                    Op::Add => self.fb.ins().iadd(a, b),
                    _ => self.fb.ins().isub(a, b),
                };
                let (p, q) = match op {
                    Op::Add => (self.fb.ins().bxor(a, r), self.fb.ins().bxor(b, r)),
                    _ => (self.fb.ins().bxor(a, b), self.fb.ins().bxor(a, r)),
                };
                let both = self.fb.ins().band(p, q);
                let flag = self.compare_const(IntCC::SignedLessThan, both, 0);
                self.overflow(flag);
                r
            }
            Width::Float | Width::Narrow => {
                if op == Op::Mul {
                    let constant = match (self.constant_of(a), self.constant_of(b)) {
                        (_, Some(k)) => Some((a, k)),
                        (Some(k), None) => Some((b, k)),
                        (None, None) => None,
                    };
                    if let Some((x, k)) = constant {
                        return self.times_constant(x, k);
                    }
                    if a == b {
                        let shifted = self.fb.ins().iadd_imm_s(a, SQUARE_ROOT_OF_MAX);
                        let outside = self.fb.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, shifted, 2 * SQUARE_ROOT_OF_MAX);
                        self.overflow(outside);
                        return self.fb.ins().imul(a, a);
                    }
                    let low = self.fb.ins().imul(a, b);
                    let high = self.fb.ins().smulhi(a, b);
                    let sign = self.fb.ins().sshr_imm_s(low, 63);
                    let flag = self.fb.ins().icmp(IntCC::NotEqual, high, sign);
                    self.overflow(flag);
                    return low;
                }
                let (a, b) = match (op, self.constant_of(a), self.constant_of(b)) {
                    (Op::Add, Some(_), None) => (b, a),
                    _ => (a, b),
                };
                if self.constant_of(b) == Some(0) {
                    return a;
                }
                let (r, flag) = match op {
                    Op::Add => self.fb.ins().sadd_overflow(a, b),
                    _ => self.fb.ins().ssub_overflow(a, b),
                };
                self.overflow(flag);
                r
            }
        }
    }

    fn times_constant(&mut self, x: Value, k: i64) -> Value {
        match k {
            0 => return self.int_const(0),
            1 => return x,
            -1 => return self.neg_int(x),
            _ => {}
        }
        let (lo, hi) = match k > 0 {
            true => (i64::MIN / k, i64::MAX / k),
            false => (i64::MAX / k, i64::MIN / k),
        };
        let shifted = self.fb.ins().iadd_imm_s(x, lo.wrapping_neg());
        let outside = self.fb.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, shifted, hi.wrapping_sub(lo));
        self.overflow(outside);
        let m = k.unsigned_abs();
        let product = match (m.count_ones(), m.trailing_zeros()) {
            (1, s) => self.fb.ins().ishl_imm_u(x, s as i64),
            (2, low) => {
                let high = 63 - m.leading_zeros();
                let upper = self.fb.ins().ishl_imm_u(x, high as i64);
                let lower = match low {
                    0 => x,
                    s => self.fb.ins().ishl_imm_u(x, s as i64),
                };
                self.fb.ins().iadd(upper, lower)
            }
            _ => {
                let c = self.fb.ins().iconst(types::I64, m as i64);
                self.fb.ins().imul(x, c)
            }
        };
        match k < 0 {
            true => self.fb.ins().ineg(product),
            false => product,
        }
    }

    pub(super) fn constant_of(&self, v: Value) -> Option<i64> {
        let ValueDef::Result(inst, _) = self.fb.func.dfg.value_def(v) else { return None };
        match self.fb.func.dfg.insts[inst] {
            InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
            _ => None,
        }
    }

    pub(super) fn summands_of(&self, v: Value) -> Option<(Value, Value)> {
        let ValueDef::Result(inst, _) = self.fb.func.dfg.value_def(v) else { return None };
        match self.fb.func.dfg.insts[inst] {
            InstructionData::Binary { opcode: Opcode::Iadd, args } => Some((args[0], args[1])),
            _ => None,
        }
    }

    pub(super) fn neg_int(&mut self, a: Value) -> Value {
        let zero = self.int_const(0);
        self.checked(Op::Sub, zero, a)
    }

    fn abs_int(&mut self, a: Value) -> Value {
        let negated = self.neg_int(a);
        let negative = self.compare_const(IntCC::SignedLessThan, a, 0);
        self.fb.ins().select(negative, negated, a)
    }

    fn above_lowest(&self, e: &Expr) -> bool {
        self.width == Width::Narrow && self.interval_of(e).least.is_some_and(|k| k > i64::MIN)
    }

    pub(super) fn negated(&mut self, e: &Expr, a: Value) -> Value {
        match self.above_lowest(e) {
            true => self.fb.ins().ineg(a),
            false => self.neg_int(a),
        }
    }

    fn magnitude_of(&mut self, e: &Expr, a: Value) -> Value {
        match self.above_lowest(e) {
            true => self.fb.ins().iabs(a),
            false => self.abs_int(a),
        }
    }

    fn wide_divide(&mut self, code: i64, a: Value, b: Value) -> Value {
        let (a64, a_fits) = self.one_slot(a);
        let (b64, b_fits) = self.one_slot(b);
        let nonzero = self.fb.ins().icmp_imm_s(IntCC::NotEqual, b64, 0);
        let above_lowest = self.fb.ins().icmp_imm_s(IntCC::NotEqual, a64, i64::MIN);
        let fits = self.fb.ins().band(a_fits, b_fits);
        let safe = self.fb.ins().band(nonzero, above_lowest);
        let small = self.fb.ins().band(fits, safe);
        self.wide_or_helper(
            small,
            |s| s.one_slot_quotient(code, a64, b64),
            |s| {
                let (out, flag) = s.wide_call("acord_wide_div", Some(code), a, b);
                s.overflow(flag);
                s.wide_result(out)
            },
        )
    }

    fn one_slot_quotient(&mut self, code: i64, a: Value, b: Value) -> Value {
        let q = self.fb.ins().sdiv(a, b);
        let back = self.fb.ins().imul(q, b);
        let r = self.fb.ins().isub(a, back);
        let result = match code {
            REM => r,
            EXACT => q,
            _ => {
                let left = self.fb.ins().icmp_imm_s(IntCC::NotEqual, r, 0);
                let signs = self.fb.ins().bxor(r, b);
                let toward = match code {
                    FLOOR => IntCC::SignedLessThan,
                    _ => IntCC::SignedGreaterThanOrEqual,
                };
                let side = self.fb.ins().icmp_imm_s(toward, signs, 0);
                let moved = self.fb.ins().band(left, side);
                let step = self.fb.ins().uextend(types::I64, moved);
                match code {
                    FLOOR => self.fb.ins().isub(q, step),
                    _ => self.fb.ins().iadd(q, step),
                }
            }
        };
        self.fb.ins().sextend(types::I128, result)
    }

    fn unsigned_division(&self, numerator: &Expr, divisor: &Expr) -> bool {
        self.width != Width::Wide
            && self.nonnegative(numerator)
            && (nonzero_literal(divisor).is_some_and(|d| d > 0.0) || self.one_nonzero_value(divisor).is_some_and(|d| d > 0))
    }

    fn rem_literal(&mut self, a: Value, d: i64, unsigned: bool) -> Value {
        if d == 1 || d == -1 {
            return self.int_const(0);
        }
        match self.width {
            Width::Wide => {
                let b = self.int_const(d);
                self.wide_divide(REM, a, b)
            }
            Width::Float | Width::Narrow => {
                let b = self.fb.ins().iconst(types::I64, d);
                match unsigned {
                    true => self.fb.ins().urem(a, b),
                    false => self.fb.ins().srem(a, b),
                }
            }
        }
    }

    fn safe_divisor(&mut self, b: Value) -> (Value, Value) {
        let zero = self.compare_const(IntCC::Equal, b, 0);
        let one = self.int_const(1);
        (zero, self.fb.ins().select(zero, one, b))
    }

    fn rem_var(&mut self, a: Value, b: Value) -> (Value, Value) {
        let (zero, safe) = self.safe_divisor(b);
        let r = match self.width {
            Width::Wide => self.wide_divide(REM, a, safe),
            Width::Float | Width::Narrow => self.fb.ins().srem(a, safe),
        };
        (zero, r)
    }

    pub(super) fn nonzero_or_fail(&mut self, divisor: &Expr, d: Value, kind: Kind) {
        if nonzero_literal(divisor).is_some() {
            return;
        }
        let nonzero = match kind {
            Kind::Num => {
                let zero = self.f64c(0.0);
                self.fb.ins().fcmp(FloatCC::NotEqual, d, zero)
            }
            _ => {
                let span = self.interval_of(divisor);
                if span.least.is_some_and(|k| k >= 1) || span.most.is_some_and(|k| k <= -1) {
                    return;
                }
                self.compare_const(IntCC::NotEqual, d, 0)
            }
        };
        let none = self.f64c(0.0);
        self.guard(nonzero, MODULO_BY_ZERO, none, none);
    }

    fn one_nonzero_value(&self, e: &Expr) -> Option<i64> {
        let known = self.interval_of(e);
        known.least.filter(|&k| known.most == Some(k) && k > 0 && k & (k - 1) == 0)
    }

    fn rem_whole(&mut self, a: Value, b: Value, divisor: &Expr) -> Value {
        self.nonzero_or_fail(divisor, b, Kind::Int);
        match self.width {
            Width::Wide => self.wide_divide(REM, a, b),
            Width::Float | Width::Narrow => self.fb.ins().srem(a, b),
        }
    }

    fn pow_whole(&mut self, base: Value, exponent: Value, base_expr: &Expr, exponent_expr: &Expr) -> Value {
        if !self.nonnegative(exponent_expr) {
            let negative = self.compare_const(IntCC::SignedLessThan, exponent, 0);
            self.overflow(negative);
        }
        if self.width == Width::Wide && literal(base_expr) == Some(2) {
            let past = self.compare_const(IntCC::UnsignedGreaterThan, exponent, 126);
            self.overflow(past);
            let one = self.int_const(1);
            let amount = self.fb.ins().ireduce(types::I64, exponent);
            return self.fb.ins().ishl(one, amount);
        }
        if self.width == Width::Wide {
            let (out, flag) = self.wide_call("acord_wide_pow", None, base, exponent);
            self.overflow(flag);
            return self.wide_result(out);
        }
        if literal(base_expr) == Some(2) {
            if !two_to(self.interval_of(exponent_expr)).fits() {
                let past = self.fb.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, exponent, 62);
                self.overflow(past);
            }
            let one = self.fb.ins().iconst(types::I64, 1);
            return self.fb.ins().ishl(one, exponent);
        }
        self.squared_and_multiplied(base, exponent)
    }

    fn squared_and_multiplied(&mut self, base: Value, exponent: Value) -> Value {
        let (acc, square, left) = (self.fb.declare_var(types::I64), self.fb.declare_var(types::I64), self.fb.declare_var(types::I64));
        let one = self.fb.ins().iconst(types::I64, 1);
        self.set(acc, one);
        self.set(square, base);
        self.set(left, exponent);
        let (head, bit, multiplied, next, done) =
            (self.fb.create_block(), self.fb.create_block(), self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
        self.fb.ins().jump(head, &[]);
        self.fb.switch_to_block(head);
        let e = self.get(left);
        self.fb.ins().brif(e, bit, &[], done, &[]);
        self.fb.switch_to_block(bit);
        self.fb.seal_block(bit);
        let low = self.fb.ins().band_imm_s(e, 1);
        self.fb.ins().brif(low, multiplied, &[], next, &[]);
        self.fb.switch_to_block(multiplied);
        self.fb.seal_block(multiplied);
        let (held, by) = (self.get(acc), self.get(square));
        let product = self.emit_checked(Op::Mul, held, by);
        self.set(acc, product);
        self.fb.ins().jump(next, &[]);
        self.fb.switch_to_block(next);
        self.fb.seal_block(next);
        let e = self.get(left);
        let rest = self.fb.ins().ushr_imm_u(e, 1);
        self.set(left, rest);
        let squaring = self.fb.create_block();
        self.fb.ins().brif(rest, squaring, &[], done, &[]);
        self.fb.switch_to_block(squaring);
        self.fb.seal_block(squaring);
        let held = self.get(square);
        let squared = self.emit_checked(Op::Mul, held, held);
        self.set(square, squared);
        self.fb.ins().jump(head, &[]);
        self.fb.seal_block(head);
        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        self.get(acc)
    }

    fn exact_div(&mut self, a: Value, b: Value, divisor: &Expr, unsigned: bool) -> Value {
        if let Some(d) = nonzero_literal(divisor).map(|d| d as i64) {
            if d == 1 {
                return a;
            }
            if d == -1 {
                return self.neg_int(a);
            }
            if let Some(k) = power_of_two(d) {
                let shifted = self.fb.ins().sshr_imm_s(a, k as i64);
                return match d < 0 {
                    true => self.fb.ins().ineg(shifted),
                    false => shifted,
                };
            }
            if self.width != Width::Wide {
                let c = self.fb.ins().iconst(types::I64, d);
                return match unsigned {
                    true => self.fb.ins().udiv(a, c),
                    false => self.fb.ins().sdiv(a, c),
                };
            }
        }
        match self.width {
            Width::Wide => self.wide_divide(EXACT, a, b),
            Width::Float | Width::Narrow => {
                let minus_one = self.compare_const(IntCC::Equal, b, -1);
                let lowest = self.compare_const(IntCC::Equal, a, i64::MIN);
                let flag = self.fb.ins().band(minus_one, lowest);
                self.overflow(flag);
                let one = self.int_const(1);
                let safe = self.fb.ins().select(minus_one, one, b);
                let q = self.fb.ins().sdiv(a, safe);
                let negated = self.fb.ins().ineg(a);
                self.fb.ins().select(minus_one, negated, q)
            }
        }
    }

    fn shifted_div(&mut self, a: Value, d: i64, k: u32, ceil: bool) -> Value {
        if self.width == Width::Wide {
            let amount = self.fb.ins().iconst(types::I64, i64::from(k));
            let q = self.fb.ins().sshr(a, amount);
            if !ceil {
                return q;
            }
            let back = self.fb.ins().ishl(q, amount);
            let left = self.fb.ins().icmp(IntCC::NotEqual, back, a);
            let up = self.fb.ins().uextend(types::I128, left);
            return self.fb.ins().iadd(q, up);
        }
        let q = self.fb.ins().sshr_imm_s(a, k as i64);
        if !ceil {
            return q;
        }
        let low = self.fb.ins().band_imm_s(a, d - 1);
        let left = self.fb.ins().icmp_imm_s(IntCC::NotEqual, low, 0);
        let up = self.fb.ins().uextend(types::I64, left);
        self.fb.ins().iadd(q, up)
    }

    fn proved_power_of_two(&self, divisor: &Expr) -> bool {
        match divisor {
            Expr::BinOp(Op::Pow, base, exponent) => {
                let shift = self.interval_of(exponent);
                literal(base) == Some(2) && shift.least.is_some_and(|k| k >= 0) && shift.most.is_some_and(|k| k <= 62)
            }
            Expr::Ident(name) => self.powers.contains(name),
            _ => false,
        }
    }

    pub(super) fn raised_by(&self, v: Value) -> Option<Value> {
        let ValueDef::Result(inst, _) = self.fb.func.dfg.value_def(v) else { return None };
        match self.fb.func.dfg.insts[inst] {
            InstructionData::Binary { opcode: Opcode::Ishl, args } if self.constant_of(args[0]) == Some(1) => Some(args[1]),
            _ => None,
        }
    }

    fn shifted_by(&mut self, a: Value, power: Value, ceil: bool) -> Value {
        let k = match self.raised_by(power) {
            Some(k) => k,
            None => self.fb.ins().ctz(power),
        };
        let q = self.fb.ins().sshr(a, k);
        if !ceil {
            return q;
        }
        let mask = self.fb.ins().iadd_imm_s(power, -1);
        let low = self.fb.ins().band(a, mask);
        let left = self.fb.ins().icmp_imm_s(IntCC::NotEqual, low, 0);
        let up = self.fb.ins().uextend(types::I64, left);
        self.fb.ins().iadd(q, up)
    }

    fn rounded_div(&mut self, a: Value, b: Value, divisor: &Expr, ceil: bool, unsigned: bool) -> Value {
        if let Some(d) = nonzero_literal(divisor).map(|d| d as i64)
            && d > 0
            && let Some(k) = power_of_two(d)
        {
            return self.shifted_div(a, d, k, ceil);
        }
        if self.width == Width::Narrow && (self.proved_power_of_two(divisor) || self.raised_by(b).is_some()) {
            return self.shifted_by(a, b, ceil);
        }
        if nonzero_literal(divisor).is_none() {
            let nonzero = self.compare_const(IntCC::NotEqual, b, 0);
            let zero = self.f64c(0.0);
            self.guard(nonzero, DIVISION_BY_ZERO, zero, zero);
        }
        if self.width == Width::Wide {
            return self.wide_divide(if ceil { CEIL } else { FLOOR }, a, b);
        }
        if unsigned {
            let q = self.fb.ins().udiv(a, b);
            if !ceil {
                return q;
            }
            let back = self.fb.ins().imul(q, b);
            let r = self.fb.ins().isub(a, back);
            let left = self.fb.ins().icmp_imm_s(IntCC::NotEqual, r, 0);
            let up = self.fb.ins().uextend(types::I64, left);
            return self.fb.ins().iadd(q, up);
        }
        let minus_one = self.compare_const(IntCC::Equal, b, -1);
        let lowest = self.compare_const(IntCC::Equal, a, i64::MIN);
        let flag = self.fb.ins().band(minus_one, lowest);
        self.overflow(flag);
        let one = self.int_const(1);
        let safe = self.fb.ins().select(minus_one, one, b);
        let q = self.fb.ins().sdiv(a, safe);
        let negated = self.fb.ins().ineg(a);
        let q = self.fb.ins().select(minus_one, negated, q);
        let back = self.fb.ins().imul(q, b);
        let r = self.fb.ins().isub(a, back);
        if let Some(d) = nonzero_literal(divisor) {
            let below = match (d > 0.0, ceil) {
                (true, false) | (false, true) => r,
                (true, true) | (false, false) => self.fb.ins().ineg(r),
            };
            let step = self.fb.ins().ushr_imm_u(below, 63);
            return match ceil {
                true => self.fb.ins().iadd(q, step),
                false => self.fb.ins().isub(q, step),
            };
        }
        let inexact = self.compare_const(IntCC::NotEqual, r, 0);
        let signs = self.fb.ins().bxor(r, b);
        let (cc, step) = match ceil {
            true => (IntCC::SignedGreaterThanOrEqual, 1),
            false => (IntCC::SignedLessThan, -1),
        };
        let toward = self.compare_const(cc, signs, 0);
        let adjust = self.fb.ins().band(inexact, toward);
        let moved = self.fb.ins().iadd_imm_s(q, step);
        self.fb.ins().select(adjust, moved, q)
    }

    fn int_pow(&mut self, base: Value, n: u32, proved: bool) -> Value {
        let mut acc = self.int_const(1);
        let mut square = base;
        let mut k = n;
        let mut first = true;
        while k > 0 {
            if k & 1 == 1 {
                acc = match first {
                    true => square,
                    false => self.multiplied(proved, acc, square),
                };
                first = false;
            }
            k >>= 1;
            if k > 0 {
                square = self.multiplied(proved, square, square);
            }
        }
        acc
    }

    fn multiplied(&mut self, proved: bool, a: Value, b: Value) -> Value {
        match proved {
            true => self.unchecked(Op::Mul, a, b),
            false => self.checked(Op::Mul, a, b),
        }
    }

    pub(super) fn whole_binop(
        &mut self,
        op: Op,
        la: Value,
        lb: Value,
        numerator: &Expr,
        divisor: &Expr,
    ) -> Option<(Value, Kind)> {
        Some(match op {
            Op::Add | Op::Sub | Op::Mul if self.fits(op, numerator, divisor) => (self.unchecked(op, la, lb), Kind::Int),
            Op::Add | Op::Sub | Op::Mul => (self.checked(op, la, lb), Kind::Int),
            Op::Mod => match (nonzero_literal(divisor).map(|d| d as i64).or_else(|| self.one_nonzero_value(divisor).filter(|_| self.nonnegative(numerator))), literal(divisor)) {
                (Some(d), _) => (self.rem_literal(la, d, self.unsigned_division(numerator, divisor)), Kind::Int),
                (None, Some(0)) => return None,
                (None, _) => (self.rem_whole(la, lb, divisor), Kind::Int),
            },
            Op::Pow => match (exponent_literal(divisor), literal(divisor)) {
                (Some(n), _) => {
                    let proved = n <= 63 && power(self.interval_of(numerator), n).fits();
                    (self.int_pow(la, n, proved), Kind::Int)
                }
                (None, Some(_)) => return None,
                (None, None) => (self.pow_whole(la, lb, numerator, divisor), Kind::Int),
            },
            _ => {
                let cc = int_cc(op)?;
                let c = self.fb.ins().icmp(cc, la, lb);
                (self.cond_to_bool(c), Kind::Bool)
            }
        })
    }

    pub(super) fn order(&mut self, op: Op, la: Value, ka: Kind, lb: Value, kb: Kind) -> Result<Value, String> {
        if ka == Kind::Int && kb == Kind::Int {
            let cc = int_cc(op).ok_or_else(|| format!("bad compare {op:?}"))?;
            return Ok(self.fb.ins().icmp(cc, la, lb));
        }
        let (fa, _) = self.float_operand(la, ka);
        let (fb, _) = self.float_operand(lb, kb);
        let cc = float_cc(&op).ok_or_else(|| format!("bad compare {op:?}"))?;
        Ok(self.fb.ins().fcmp(cc, fa, fb))
    }

    pub(super) fn whole_divides(&mut self, e: &Expr) -> Result<Option<Value>, String> {
        let Some((equal, num, den)) = divisibility(e) else { return Ok(None) };
        let x = self.lower_expr(num)?;
        let d = self.lower_expr(den)?;
        self.divides_value(equal, num, den, x, d).map(Some)
    }

    pub(super) fn branch_divides(&mut self, e: &Expr, yes: Block, no: Block) -> Result<bool, String> {
        let Some((equal, num, den)) = divisibility(e) else { return Ok(false) };
        let (vx, kx) = self.lower_expr(num)?;
        let (vd, kd) = self.lower_expr(den)?;
        if self.width == Width::Narrow && kx == Kind::Int && kd == Kind::Int && nonzero_literal(den).is_none() {
            let (multiple, otherwise) = if equal { (yes, no) } else { (no, yes) };
            let positive = self.positive(den);
            if !positive {
                self.nonzero_or_fail(den, vd, Kind::Int);
            }
            let r = match positive && self.nonnegative(num) {
                true => self.fb.ins().urem(vx, vd),
                false => self.fb.ins().srem(vx, vd),
            };
            let none_left = self.fb.ins().icmp_imm_s(IntCC::Equal, r, 0);
            self.fb.ins().brif(none_left, multiple, &[], otherwise, &[]);
            return Ok(true);
        }
        let c = self.divides_value(equal, num, den, (vx, kx), (vd, kd))?;
        self.fb.ins().brif(c, yes, &[], no, &[]);
        Ok(true)
    }

    fn divides_value(
        &mut self,
        equal: bool,
        num: &Expr,
        den: &Expr,
        (vx, kx): (Value, Kind),
        (vd, kd): (Value, Kind),
    ) -> Result<Value, String> {
        if kx == Kind::Int && kd == Kind::Int {
            let literal = nonzero_literal(den).map(|d| d as i64);
            let divides = match (literal, self.width) {
                (Some(d), Width::Float | Width::Narrow) if power_of_two(d).is_some() || d == 1 || d == -1 => {
                    let mask = d.unsigned_abs() as i64 - 1;
                    let low = self.fb.ins().band_imm_s(vx, mask);
                    self.fb.ins().icmp_imm_s(IntCC::Equal, low, 0)
                }
                (Some(d), _) => {
                    let r = self.rem_literal(vx, d, self.unsigned_division(num, den));
                    self.compare_const(IntCC::Equal, r, 0)
                }
                (None, _) => {
                    self.nonzero_or_fail(den, vd, Kind::Int);
                    let (_, r) = self.rem_var(vx, vd);
                    self.compare_const(IntCC::Equal, r, 0)
                }
            };
            return Ok(match equal {
                true => divides,
                false => self.fb.ins().icmp_imm_s(IntCC::Equal, divides, 0),
            });
        }
        let (fx, kx) = self.float_operand(vx, kx);
        let (fd, kd) = self.float_operand(vd, kd);
        if kx != Kind::Num || kd != Kind::Num {
            return Err(format!("remainder of {kx:?} by {kd:?} is not lowered"));
        }
        self.nonzero_or_fail(den, fd, Kind::Num);
        let r = self.trunc_rem(fx, fd, Some(num), Some(den));
        let zero = self.f64c(0.0);
        let cc = if equal { FloatCC::Equal } else { FloatCC::NotEqual };
        Ok(self.fb.ins().fcmp(cc, r, zero))
    }

    pub(super) fn exact_quotient(&mut self, args: &[Expr]) -> Result<(Value, Kind), String> {
        let [a, b] = args else { return Err(format!("{EXACT_DIV} takes two operands")) };
        let (va, ka) = self.lower_expr(a)?;
        let (vb, kb) = self.lower_expr(b)?;
        if ka == Kind::Int && kb == Kind::Int {
            let unsigned = self.unsigned_division(a, b);
            return Ok((self.exact_div(va, vb, b, unsigned), Kind::Int));
        }
        let (fa, _) = self.float_operand(va, ka);
        let (fb, _) = self.float_operand(vb, kb);
        Ok((self.checked_div(fa, fb, b), Kind::Num))
    }

    fn unsigned_quotient(&mut self, a: Value, by: Value, k: i64, ceil: bool) -> Value {
        let q = match power_of_two(k) {
            Some(shift) => self.fb.ins().ushr_imm_u(a, shift as i64),
            None => self.fb.ins().udiv(a, by),
        };
        let q = match ceil {
            true => {
                let r = self.fb.ins().urem(a, by);
                let some = self.fb.ins().icmp_imm_s(IntCC::NotEqual, r, 0);
                let up = self.fb.ins().uextend(types::I64, some);
                self.fb.ins().iadd(q, up)
            }
            false => q,
        };
        if k == 1 {
            self.tagged.insert(q);
        }
        q
    }

    pub(super) fn whole_builtin(&mut self, name: &str, args: &[Expr]) -> Result<Option<(Value, Kind)>, String> {
        let [arg] = args else { return Ok(None) };
        match name {
            "floor" | "ceil" => {
                let ceil = name == "ceil";
                if let Expr::BinOp(Op::Div, a, b) = arg {
                    let (va, ka) = self.lower_kept(a)?;
                    let (vb, kb) = self.lower_expr(b)?;
                    let exact = self.interval_of(b);
                    if ka == Kind::Int
                        && kb == Kind::Int
                        && self.tagged.contains(&va)
                        && let Some(by) = exact.least.filter(|&k| k > 0 && exact.most == Some(k))
                    {
                        return Ok(Some((self.unsigned_quotient(va, vb, by, ceil), Kind::Int)));
                    }
                    if self.tagged.contains(&va) {
                        self.below_two_to_63(va);
                    }
                    if ka == Kind::Int && kb == Kind::Int {
                        let unsigned = self.unsigned_division(a, b);
                        return Ok(Some((self.rounded_div(va, vb, b, ceil, unsigned), Kind::Int)));
                    }
                    let (fa, _) = self.float_operand(va, ka);
                    let (fb, _) = self.float_operand(vb, kb);
                    let q = self.checked_div(fa, fb, b);
                    let rounded = if ceil { self.fb.ins().ceil(q) } else { self.fb.ins().floor(q) };
                    return Ok(Some((rounded, Kind::Num)));
                }
                let (v, k) = self.lower_expr(arg)?;
                Ok(Some(match k {
                    Kind::Int => (v, Kind::Int),
                    _ => {
                        let (f, _) = self.float_operand(v, k);
                        let rounded = if ceil { self.fb.ins().ceil(f) } else { self.fb.ins().floor(f) };
                        (rounded, Kind::Num)
                    }
                }))
            }
            "round" | "abs" => {
                let (v, k) = self.lower_expr(arg)?;
                Ok(Some(match (name, k) {
                    ("round", Kind::Int) => (v, Kind::Int),
                    ("abs", Kind::Int) => (self.magnitude_of(arg, v), Kind::Int),
                    ("round", _) => {
                        let (f, _) = self.float_operand(v, k);
                        (self.call_libm("round", &[f])?, Kind::Num)
                    }
                    _ => {
                        let (f, _) = self.float_operand(v, k);
                        (self.fb.ins().fabs(f), Kind::Num)
                    }
                }))
            }
            _ => Ok(None),
        }
    }
}
