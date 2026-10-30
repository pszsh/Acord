use acord_core::interp::{Expr, Op};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, InstBuilder, MemFlagsData, Value};

use super::arrays::{Borrowed, Indexed};
use super::{Kind, Lower};
use crate::decomposer::arrt::{ASCII, CAP, DATA, HOLDS, LEN, REFS};

pub(super) struct Bytes {
    data: Value,
    len: Value,
    ascii: Value,
    byte: Option<Value>,
    owned: Option<Value>,
}

impl Lower<'_, '_> {
    pub(super) fn extend_text(&mut self, a: &Expr, la: Value, b: &Expr) -> Result<(Value, Kind), String> {
        if let Expr::Index(base, at) = b
            && matches!(&**base, Expr::Ident(n) if self.kind_of(n) == Kind::Str)
        {
            return self.extend_by_char(a, la, base, at);
        }
        let bytes = self.bytes_of(b)?;
        let target = self.take_text(a, la);
        let out = self.append(target, &bytes);
        self.done_with(bytes);
        Ok((out, Kind::Str))
    }

    pub(super) fn prepends(&self, a: &Expr, b: &Expr) -> bool {
        let moves = |e: &Expr| matches!(e, Expr::Ident(n) if self.moving.contains(n) && self.kind_of(n) == Kind::Str);
        moves(b) && !moves(a)
    }

    pub(super) fn prefix_into(&mut self, a: &Expr, b: &Expr) -> Result<(Value, Kind), String> {
        if let Expr::Index(base, at) = a
            && matches!(&**base, Expr::Ident(n) if self.kind_of(n) == Kind::Str)
        {
            return self.prefix_char(base, at, b);
        }
        let bytes = self.bytes_of(a)?;
        let (lb, _) = self.lower_expr(b)?;
        let target = self.take_text(b, lb);
        let out = self.call_rt("acord_str_prepend", &[target, bytes.data, bytes.len, bytes.ascii]);
        self.done_with(bytes);
        Ok((out, Kind::Str))
    }

    pub(super) fn prefix_text(&mut self, la: Value, ka: Kind, b: &Expr, lb: Value) -> Result<(Value, Kind), String> {
        let target = self.coerce_str(la, ka)?;
        let bytes = self.bytes_of_lowered(b, lb, Kind::Str)?;
        let out = self.append(target, &bytes);
        self.done_with(bytes);
        Ok((out, Kind::Str))
    }

    fn take_text(&mut self, a: &Expr, la: Value) -> Value {
        if let Expr::Ident(name) = a {
            let len = self.fb.use_var(self.spans[name].len);
            self.known.lengths.insert(la, len);
            match self.moving.remove(name) {
                true => {
                    self.clear_array(name);
                    self.assigned.remove(name);
                }
                false => {
                    self.retain(la);
                    self.unique.remove(name);
                }
            }
        }
        la
    }

    fn ascii_of(&mut self, handle: Value, steady: bool) -> Value {
        let flags = match steady {
            true => MemFlagsData::trusted().with_readonly().with_can_move(),
            false => MemFlagsData::trusted(),
        };
        let holds = self.fb.ins().load(types::I64, flags, handle, HOLDS);
        self.fb.ins().band_imm_s(holds, ASCII as i64)
    }

    pub(super) fn is_steady(&self, e: &Expr) -> bool {
        matches!(e, Expr::Ident(name) if self.steady.contains(name))
    }

    fn bytes_of(&mut self, b: &Expr) -> Result<Bytes, String> {
        if let Expr::Str(s) = b {
            return Ok(self.literal_bytes(s));
        }
        let (v, k) = self.lower_expr(b)?;
        self.bytes_of_lowered(b, v, k)
    }

    fn literal_bytes(&mut self, s: &str) -> Bytes {
        let data = self.fb.ins().iconst(self.ptr_type, crate::decomposer::strrt::constant(s) + DATA as i64);
        let len = self.fb.ins().iconst(types::I64, s.len() as i64);
        let ascii = self.fb.ins().iconst(types::I64, i64::from(s.is_ascii()));
        let byte = match s.as_bytes() {
            [one] => Some(self.fb.ins().iconst(types::I32, i64::from(*one))),
            _ => None,
        };
        Bytes { data, len, ascii, byte, owned: None }
    }

    fn bytes_of_lowered(&mut self, b: &Expr, v: Value, k: Kind) -> Result<Bytes, String> {
        let named = matches!(b, Expr::Ident(_)) && k == Kind::Str;
        let handle = self.coerce_str(v, k)?;
        let bytes = self.bytes_in(handle, self.is_steady(b));
        Ok(Bytes { owned: (!named).then_some(handle), ..bytes })
    }

    fn bytes_in(&mut self, handle: Value, steady: bool) -> Bytes {
        let data = self.fb.ins().iadd_imm_s(handle, DATA as i64);
        let len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), handle, LEN);
        let ascii = self.ascii_of(handle, steady);
        Bytes { data, len, ascii, byte: None, owned: Some(handle) }
    }

    fn done_with(&mut self, bytes: Bytes) {
        if let Some(handle) = bytes.owned {
            self.release(handle);
        }
    }

    fn append(&mut self, target: Value, bytes: &Bytes) -> Value {
        match bytes.byte {
            Some(byte) => self.append_byte(target, byte, bytes.data, bytes.ascii),
            None => self.call_rt("acord_str_append", &[target, bytes.data, bytes.len, bytes.ascii]),
        }
    }

    fn append_byte(&mut self, target: Value, byte: Value, from: Value, ascii: Value) -> Value {
        let refs = self.fb.ins().load(types::I64, MemFlagsData::trusted(), target, REFS);
        let len = match self.known.lengths.get(&target) {
            Some(&len) => len,
            None => self.fb.ins().load(types::I64, MemFlagsData::trusted(), target, LEN),
        };
        let cap = self.fb.ins().load(types::I64, MemFlagsData::trusted(), target, CAP);
        let alone = self.fb.ins().icmp_imm_s(IntCC::Equal, refs, 1);
        let room = self.fb.ins().icmp(IntCC::UnsignedLessThan, len, cap);
        let fits = self.fb.ins().band(alone, room);
        let put = self.fb.create_block();
        let grow = self.fb.create_block();
        let done = self.fb.create_block();
        self.fb.set_cold_block(grow);
        self.fb.append_block_param(done, types::I64);
        self.fb.append_block_param(done, types::I64);
        self.fb.ins().brif(fits, put, &[], grow, &[]);
        self.fb.switch_to_block(put);
        self.fb.seal_block(put);
        let end = self.fb.ins().iadd(target, len);
        self.fb.ins().istore8(MemFlagsData::trusted(), byte, end, DATA);
        let longer = self.fb.ins().iadd_imm_s(len, 1);
        self.fb.ins().store(MemFlagsData::trusted(), longer, target, LEN);
        self.fb.ins().jump(done, &[target.into(), longer.into()]);
        self.fb.switch_to_block(grow);
        self.fb.seal_block(grow);
        let one = self.fb.ins().iconst(types::I64, 1);
        let grown = self.call_rt("acord_str_append", &[target, from, one, ascii]);
        let grown_len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), grown, LEN);
        self.fb.ins().jump(done, &[grown.into(), grown_len.into()]);
        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        let (out, out_len) = (self.fb.block_params(done)[0], self.fb.block_params(done)[1]);
        self.known.lengths.insert(out, out_len);
        out
    }

    fn char_place(&mut self, base: &Expr, at: &Expr) -> Result<(Borrowed, Value, Value, Value), String> {
        let s = self.borrow_array(base)?;
        let handle = self.handle_of(&s);
        if let Expr::Ident(name) = base
            && let Some(text) = self.texts.get(name).filter(|text| text.is_ascii()).cloned()
        {
            let place = self.index_within(at, text.len() as i64, Indexed::Text)?;
            let ascii = self.fb.ins().iconst(types::I64, 1);
            return Ok((s, handle, ascii, place));
        }
        let (ascii, count) = self.char_count(&s, handle, self.is_steady(base));
        let place = self.index_into(at, count, Indexed::Text)?;
        Ok((s, handle, ascii, place))
    }

    pub(super) fn char_count(&mut self, s: &Borrowed, handle: Value, steady: bool) -> (Value, Value) {
        let ascii = self.ascii_of(handle, steady);
        let plain = self.fb.create_block();
        let wide = self.fb.create_block();
        let counted = self.fb.create_block();
        self.fb.set_cold_block(wide);
        self.fb.append_block_param(counted, types::I64);
        self.fb.ins().brif(ascii, plain, &[], wide, &[]);
        self.fb.switch_to_block(plain);
        self.fb.seal_block(plain);
        self.fb.ins().jump(counted, &[s.len.into()]);
        self.fb.switch_to_block(wide);
        self.fb.seal_block(wide);
        let chars = self.call_rt("acord_str_chars", &[handle]);
        self.fb.ins().jump(counted, &[chars.into()]);
        self.fb.switch_to_block(counted);
        self.fb.seal_block(counted);
        (ascii, self.fb.block_params(counted)[0])
    }

    fn prefix_char(&mut self, base: &Expr, at: &Expr, b: &Expr) -> Result<(Value, Kind), String> {
        let (s, handle, ascii, place) = self.char_place(base, at)?;
        let (lb, _) = self.lower_expr(b)?;
        let target = self.take_text(b, lb);
        let by_byte = self.fb.create_block();
        let by_char = self.fb.create_block();
        let done = self.fb.create_block();
        self.fb.set_cold_block(by_char);
        self.fb.append_block_param(done, types::I64);
        self.fb.ins().brif(ascii, by_byte, &[], by_char, &[]);
        self.fb.switch_to_block(by_byte);
        self.fb.seal_block(by_byte);
        let from = self.fb.ins().iadd(s.data, place);
        let one = self.fb.ins().iconst(types::I64, 1);
        let out = self.call_rt("acord_str_prepend", &[target, from, one, one]);
        self.fb.ins().jump(done, &[out.into()]);
        self.fb.switch_to_block(by_char);
        self.fb.seal_block(by_char);
        let letter = self.call_rt("acord_str_char", &[handle, place]);
        let bytes = self.bytes_in(letter, false);
        let out = self.call_rt("acord_str_prepend", &[target, bytes.data, bytes.len, bytes.ascii]);
        self.done_with(bytes);
        self.fb.ins().jump(done, &[out.into()]);
        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        self.give_back(s);
        Ok((self.fb.block_params(done)[0], Kind::Str))
    }

    fn extend_by_char(&mut self, a: &Expr, la: Value, base: &Expr, at: &Expr) -> Result<(Value, Kind), String> {
        let (s, handle, ascii, place) = self.char_place(base, at)?;
        let target = self.take_text(a, la);
        let by_byte = self.fb.create_block();
        let by_char = self.fb.create_block();
        let done = self.fb.create_block();
        self.fb.set_cold_block(by_char);
        self.fb.append_block_param(done, types::I64);
        self.fb.append_block_param(done, types::I64);
        self.fb.ins().brif(ascii, by_byte, &[], by_char, &[]);
        self.fb.switch_to_block(by_byte);
        self.fb.seal_block(by_byte);
        let from = self.fb.ins().iadd(s.data, place);
        let byte = self.fb.ins().uload8(types::I32, MemFlagsData::trusted(), from, 0);
        let plain_text = self.fb.ins().iconst(types::I64, 1);
        let out = self.append_byte(target, byte, from, plain_text);
        let out_len = self.known.lengths[&out];
        self.fb.ins().jump(done, &[out.into(), out_len.into()]);
        self.fb.switch_to_block(by_char);
        self.fb.seal_block(by_char);
        let letter = self.call_rt("acord_str_char", &[handle, place]);
        let bytes = self.bytes_in(letter, false);
        let out = self.append(target, &bytes);
        self.done_with(bytes);
        let out_len = self.fb.ins().load(types::I64, MemFlagsData::trusted(), out, LEN);
        self.fb.ins().jump(done, &[out.into(), out_len.into()]);
        self.fb.switch_to_block(done);
        self.fb.seal_block(done);
        self.give_back(s);
        let (out, out_len) = (self.fb.block_params(done)[0], self.fb.block_params(done)[1]);
        self.known.lengths.insert(out, out_len);
        Ok((out, Kind::Str))
    }

    pub(super) fn char_of(&mut self, a: &Expr, av: Value, i: &Expr) -> Result<(Value, Kind), String> {
        let s = match a {
            Expr::Ident(_) => self.borrow_array(a)?,
            _ => self.borrow_lowered(a, av, Kind::Str)?,
        };
        let handle = self.handle_of(&s);
        let count = self.call_rt("acord_str_chars", &[handle]);
        let place = self.index_into(i, count, Indexed::Text)?;
        let letter = self.call_rt("acord_str_char", &[handle, place]);
        self.give_back(s);
        Ok((letter, Kind::Str))
    }

    pub(super) fn compare_text(&mut self, op: Op, a: &Expr, la: Value, b: &Expr, lb: Value) -> Result<(Value, Kind), String> {
        let same = self.call_rt("acord_str_eq", &[la, lb]);
        for (e, v) in [(a, la), (b, lb)] {
            if !matches!(e, Expr::Ident(_)) {
                self.release(v);
            }
        }
        if op == Op::Eq {
            return Ok((same, Kind::Bool));
        }
        let zero = self.f64c(0.0);
        let differs = self.fb.ins().fcmp(FloatCC::Equal, same, zero);
        Ok((self.cond_to_bool(differs), Kind::Bool))
    }
}
