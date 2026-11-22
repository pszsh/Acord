use std::collections::HashMap;

use acord_core::interp::{Expr, Op, Stmt};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, Value};

use super::arrays::{is_array, is_buffer};
use super::bounds::rising_step;
use crate::decomposer::callrt::INDEX_NOT_WHOLE;
use super::{Kind, Lower, Width, EXACT_DIV, F64};
use crate::decomposer::callrt::LOOP_EXCEEDED;
use crate::decomposer::interval::{combined, literal, Interval};

enum Halving {
    Log2,
    TrailingZeros,
}

const SHORT_BYTES: i64 = 64;

struct Passes {
    counter: Value,
    kind: Kind,
    first: Value,
    count: Value,
    known: Option<i64>,
}

pub(in crate::decomposer) fn halved(e: &Expr, v: &str) -> bool {
    let by_two = |a: &Expr, b: &Expr| matches!(a, Expr::Ident(n) if n == v) && literal(b) == Some(2);
    let divided = |e: &Expr| matches!(e, Expr::BinOp(Op::Div, a, b) if by_two(a, b));
    match e {
        Expr::Call(name, args) if name == "floor" => matches!(args.as_slice(), [inner] if divided(inner)),
        Expr::Call(name, args) if name == EXACT_DIV => matches!(args.as_slice(), [a, b] if by_two(a, b)),
        other => divided(other),
    }
}

fn counted(e: &Expr, n: &str) -> bool {
    match e {
        Expr::BinOp(Op::Add, a, b) => match (&**a, &**b) {
            (Expr::Ident(x), step) | (step, Expr::Ident(x)) => x == n && literal(step) == Some(1),
            _ => false,
        },
        _ => false,
    }
}

pub(super) fn log2_passes(start: Interval, top_bit: i64) -> Interval {
    let floor_log2 = |k: i64| i64::from(63 - k.leading_zeros());
    let most = start.most.filter(|&k| k >= 1).map_or(top_bit - 1, floor_log2);
    let least = start.least.filter(|&k| k >= 1).map_or(0, floor_log2);
    Interval::between(least, most)
}

fn halving<'b>(cond: &Expr, body: &'b [Stmt]) -> Option<(Halving, &'b str, &'b str)> {
    let [Stmt::Assign(first, a), Stmt::Assign(second, b)] = body else { return None };
    let (v, n) = match (halved(a, first), halved(b, second)) {
        (true, false) if counted(b, second) => (first.as_str(), second.as_str()),
        (false, true) if counted(a, first) => (second.as_str(), first.as_str()),
        _ => return None,
    };
    let names = |x: &Expr| matches!(x, Expr::Ident(name) if name == v);
    let form = match cond {
        Expr::BinOp(Op::Gte, a, b) if names(a) && literal(b) == Some(2) => Halving::Log2,
        Expr::BinOp(Op::Eq, rem, zero) if literal(zero) == Some(0) => match &**rem {
            Expr::BinOp(Op::Mod, a, b) if names(a) && literal(b) == Some(2) => Halving::TrailingZeros,
            _ => return None,
        },
        _ => return None,
    };
    (v != n).then_some((form, v, n))
}

impl Lower<'_, '_> {
    pub(super) fn halving_loop(&mut self, cond: &Expr, body: &[Stmt]) -> bool {
        let top_bit = match self.width {
            Width::Narrow => 63,
            Width::Wide => 127,
            Width::Float => return false,
        };
        let Some((form, v, n)) = halving(cond, body) else { return false };
        if self.kind_of(v) != Kind::Int || self.kind_of(n) != Kind::Int {
            return false;
        }
        let (Some(&vv), Some(&nv)) = (self.vars.get(v), self.vars.get(n)) else { return false };
        let start = self.interval_of(&Expr::Ident(v.to_string()));
        let (x, before) = (self.get(vv), self.get(nv));
        let (count, after, passes, left) = match form {
            Halving::Log2 => {
                let two = self.int_const(2);
                let big = self.fb.ins().icmp(IntCC::SignedGreaterThanOrEqual, x, two);
                let leading = self.fb.ins().clz(x);
                let top = self.int_const(top_bit);
                let log = self.fb.ins().isub(top, leading);
                let none = self.int_const(0);
                let one = self.int_const(1);
                let count = self.fb.ins().select(big, log, none);
                let after = self.fb.ins().select(big, one, x);
                let left = Interval::new(start.least.map(|k| k.min(1)), Some(1));
                (count, after, log2_passes(start, top_bit), left)
            }
            Halving::TrailingZeros => {
                let nonzero = start.least.is_some_and(|k| k > 0) || start.most.is_some_and(|k| k < 0);
                if !nonzero {
                    return false;
                }
                let count = self.fb.ins().ctz(x);
                let after = self.fb.ins().sshr(x, count);
                (count, after, Interval::between(0, top_bit), start)
            }
        };
        if let Some(max) = self.limits.iterations
            && passes.most.is_none_or(|most| most > max as i64)
        {
            let most = self.int_const(max as i64);
            let within = self.fb.ins().icmp(IntCC::SignedLessThanOrEqual, count, most);
            let limit = self.f64c(max as f64);
            let zero = self.f64c(0.0);
            self.guard(within, LOOP_EXCEEDED, limit, zero);
        }
        let total = combined(Op::Add, self.interval_of(&Expr::Ident(n.to_string())), passes);
        let counted = self.added(before, count, total);
        self.set(vv, after);
        self.set(nv, counted);
        self.learn_interval(v, left);
        self.learn_interval(n, total);
        true
    }

    fn added(&mut self, a: Value, b: Value, total: Interval) -> Value {
        match total.fits() {
            true => self.fb.ins().iadd(a, b),
            false => self.checked(Op::Add, a, b),
        }
    }

    pub(super) fn copied(&mut self, cond: &Expr, body: &[Stmt], limited: bool) -> Result<bool, String> {
        let Some((counter, bound)) = self.stepped_loop(cond, body, limited) else { return Ok(false) };
        let [Stmt::PathAssign(Expr::Index(to, write), Expr::Index(from, read)), _] = body else { return Ok(false) };
        let (Expr::Ident(dst), Expr::Ident(src)) = (&**to, &**from) else { return Ok(false) };
        let kind = self.kind_of(dst);
        if kind != self.kind_of(src) || !self.plain_elements(kind) {
            return Ok(false);
        }
        let (Some(to_at), Some(from_at)) = (self.counted_reach(dst, write, counter), self.counted_reach(src, read, counter)) else { return Ok(false) };
        let Some(passes) = self.passes_until(counter, bound)? else { return Ok(false) };
        if dst == src && !self.moves_as_copied(write, read, passes.known) {
            return Ok(false);
        }
        self.array_var(src)?;
        self.array_var(dst)?;
        self.make_unique(dst)?;
        let to = self.reach_start(dst, to_at, &passes);
        let from = self.reach_start(src, from_at, &passes);
        let width = self.element_bytes(kind);
        let short = passes.known.map(|n| n * width).filter(|&bytes| bytes <= SHORT_BYTES);
        self.copied_across(to, from, passes.count, short, width);
        self.counted_to(counter, passes);
        Ok(true)
    }

    fn moves_as_copied(&self, write: &Expr, read: &Expr, passes: Option<i64>) -> bool {
        let exact = |name: &str| {
            let at = self.interval_of(&Expr::Ident(name.to_string()));
            at.least.zip(at.most).filter(|(least, most)| least == most).map(|(least, _)| least)
        };
        let (Some(to), Some(from)) = (polynomial(write, &exact), polynomial(read, &exact)) else { return false };
        let Some(apart) = difference(to, from) else { return false };
        apart <= 0 || passes.is_some_and(|n| apart >= n)
    }

    fn copied_across(&mut self, to: Value, from: Value, count: Value, short: Option<i64>, width: i64) {
        match short {
            Some(bytes) => self.copy_short(to, from, bytes),
            None => {
                let bytes = self.fb.ins().imul_imm_s(count, width);
                let _ = self.call_rt("acord_arr_copy", &[to, from, bytes]);
            }
        }
    }

    pub(super) fn filled(&mut self, cond: &Expr, body: &[Stmt], limited: bool) -> Result<bool, String> {
        if self.width == Width::Wide {
            return Ok(false);
        }
        let Some((counter, bound)) = self.stepped_loop(cond, body, limited) else { return Ok(false) };
        let [Stmt::PathAssign(Expr::Index(to, write), value), _] = body else { return Ok(false) };
        let Expr::Ident(dst) = &**to else { return Ok(false) };
        let steady = match value {
            Expr::Ident(name) => name != counter && name != dst,
            other => matches!(other, Expr::Num(_)),
        };
        let kind = self.kind_of(dst);
        if !steady || !self.plain_elements(kind) || self.element_bytes(kind) > 8 || self.raw_fields(dst).is_some() {
            return Ok(false);
        }
        let Some(to_at) = self.counted_reach(dst, write, counter) else { return Ok(false) };
        let Some(passes) = self.passes_until(counter, bound)? else { return Ok(false) };
        let (v, k) = self.lower_expr(value)?;
        let v = self.slot_in(v, k, kind, self.named_class(dst))?;
        self.array_var(dst)?;
        self.make_unique(dst)?;
        let from = self.reach_start(dst, to_at, &passes);
        match passes.known.filter(|&n| n * self.element_bytes(kind) <= SHORT_BYTES) {
            Some(n) => self.fill_short(from, n, v, kind),
            None => self.fill_elements(from, passes.count, v, kind),
        }
        self.counted_to(counter, passes);
        Ok(true)
    }

    fn stepped_loop<'e>(&self, cond: &'e Expr, body: &[Stmt], limited: bool) -> Option<(&'e str, &'e Expr)> {
        if limited {
            return None;
        }
        let Expr::BinOp(Op::Lt, c, bound) = cond else { return None };
        let Expr::Ident(counter) = &**c else { return None };
        let [Stmt::PathAssign(..), Stmt::Assign(..)] = body else { return None };
        (rising_step(counter, body) == Some(1)).then_some((counter.as_str(), &**bound))
    }

    fn plain_elements(&self, kind: Kind) -> bool {
        is_array(kind) && !matches!(kind, Kind::Tuple(_)) && self.element(kind).is_some_and(|e| !is_buffer(e))
    }

    fn passes_until(&mut self, counter: &str, bound: &Expr) -> Result<Option<Passes>, String> {
        let at = Expr::Ident(counter.to_string());
        let known = match (self.interval_of(&at), self.interval_of(bound)) {
            (Interval { least: Some(a), most: Some(b), .. }, Interval { least: Some(c), most: Some(d), .. }) if a == b && c == d => {
                Some(d.saturating_sub(a).max(0))
            }
            _ => None,
        };
        let (k, kind) = self.lower_expr(&at)?;
        let (n, bound_kind) = self.lower_expr(bound)?;
        Ok(match (kind, bound_kind) {
            (Kind::Int, Kind::Int) => {
                let span = self.fb.ins().isub(n, k);
                let none = self.fb.ins().iconst(types::I64, 0);
                let count = self.fb.ins().smax(span, none);
                Some(Passes { counter: k, kind, first: k, count, known })
            }
            (Kind::Num, Kind::Num) => {
                let top = self.fb.ins().ceil(n);
                let span = self.fb.ins().fsub(top, k);
                let none = self.f64c(0.0);
                let span = self.fb.ins().fmax(span, none);
                let first = self.fb.ins().fcvt_to_sint_sat(types::I64, k);
                let count = self.fb.ins().fcvt_to_sint_sat(types::I64, span);
                if !self.proved_whole(&at) {
                    let whole = self.is_whole(k);
                    let idle = self.fb.ins().icmp_imm_s(IntCC::Equal, count, 0);
                    let ok = self.fb.ins().bor(whole, idle);
                    self.guard(ok, INDEX_NOT_WHOLE, k, none);
                }
                Some(Passes { counter: k, kind, first, count, known: None })
            }
            _ => None,
        })
    }

    fn reach_start(&mut self, array: &str, at: Value, passes: &Passes) -> Value {
        let width = self.element_bytes(self.kind_of(array));
        let data = self.get(self.spans[array].data);
        let place = self.fb.ins().iadd(at, passes.first);
        let offset = self.fb.ins().imul_imm_s(place, width);
        self.fb.ins().iadd(data, offset)
    }

    fn counted_to(&mut self, counter: &str, passes: Passes) {
        let last = match passes.kind {
            Kind::Int => self.fb.ins().iadd(passes.counter, passes.count),
            _ => {
                let count = self.fb.ins().fcvt_from_sint(F64, passes.count);
                self.fb.ins().fadd(passes.counter, count)
            }
        };
        self.rebound(counter, None);
        let var = self.var_for(counter);
        self.set(var, last);
        self.learn_interval(counter, Interval::default());
    }
}

type Polynomial = HashMap<Vec<String>, i64>;

const TERMS: usize = 16;

fn polynomial(e: &Expr, exact: &dyn Fn(&str) -> Option<i64>) -> Option<Polynomial> {
    let single = |key: Vec<String>, k: i64| Some(HashMap::from([(key, k)]));
    match e {
        Expr::Num(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => single(Vec::new(), *n as i64),
        Expr::Ident(name) => match exact(name) {
            Some(k) => single(Vec::new(), k),
            None => single(vec![name.clone()], 1),
        },
        Expr::UnaryOp(Op::Neg, a) => scaled(polynomial(a, exact)?, -1),
        Expr::BinOp(Op::Add, a, b) => summed(polynomial(a, exact)?, polynomial(b, exact)?),
        Expr::BinOp(Op::Sub, a, b) => summed(polynomial(a, exact)?, scaled(polynomial(b, exact)?, -1)?),
        Expr::BinOp(Op::Mul, a, b) => multiplied(polynomial(a, exact)?, polynomial(b, exact)?),
        _ => None,
    }
}

fn scaled(p: Polynomial, by: i64) -> Option<Polynomial> {
    p.into_iter().map(|(key, k)| Some((key, k.checked_mul(by)?))).collect()
}

fn summed(mut a: Polynomial, b: Polynomial) -> Option<Polynomial> {
    for (key, k) in b {
        let held = a.entry(key).or_default();
        *held = held.checked_add(k)?;
    }
    a.retain(|_, k| *k != 0);
    (a.len() <= TERMS).then_some(a)
}

fn multiplied(a: Polynomial, b: Polynomial) -> Option<Polynomial> {
    let mut out = Polynomial::new();
    for (ka, ca) in &a {
        for (kb, cb) in &b {
            let mut key: Vec<String> = ka.iter().chain(kb).cloned().collect();
            key.sort();
            let held = out.entry(key).or_default();
            *held = held.checked_add(ca.checked_mul(*cb)?)?;
        }
    }
    out.retain(|_, k| *k != 0);
    (out.len() <= TERMS).then_some(out)
}

fn difference(to: Polynomial, from: Polynomial) -> Option<i64> {
    let apart = summed(to, scaled(from, -1)?)?;
    match apart.len() {
        0 => Some(0),
        1 => apart.get(&Vec::new()).copied(),
        _ => None,
    }
}

fn byte_reads_in_rows(shift: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rows(a, n) {{\n    let r = 0\n    while (r < n) {{\n        let i = 0\n        while (i < 8) {{\n            a[{shift}] = a[r * 8 + i]\n            i = i + 1\n        }}\n        r = r + 1\n    }}\n    return a\n}}\nfn caller(n) {{\n    return rows(map(range(0, 80), |k| k % 200), n)\n}}\ncaller(3)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let start = text.find("== rows<").ok_or("no rows in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for rows")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches("uload8").count())
}

fn copied_as_words(shift: &str, what: &str) -> Result<(), String> {
    let got = byte_reads_in_rows(shift);
    match got == Ok(1) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} byte reads, wanted Ok(1): the fast copy moves the row as one word and the checked copy reads it a byte at a time")),
    }
}

#[sapling::seed(polynomial)]
fn a_copy_within_one_array_a_whole_row_ahead_is_one_copy() -> Result<(), String> {
    copied_as_words("(r + 1) * 8 + i", "a[(r + 1) * 8 + i] = a[r * 8 + i], eight places apart over eight places")
}

#[sapling::breaks(a_copy_within_one_array_a_whole_row_ahead_is_one_copy)]
fn a_copy_within_one_array_one_place_ahead_stays_a_loop_for_each_step_reads_what_the_last_wrote() -> Result<(), String> {
    copied_as_words("r * 8 + i + 1", "a[r * 8 + i + 1] = a[r * 8 + i], one place apart")
}


fn doubled_exits(v: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn doubled(x, v) {{\n    let n = 0\n    while (v >= 2) {{\n        v = floor(v / 2)\n        n = n + 1\n    }}\n    return x * 2^n\n}}\nfn caller(k) {{\n    return doubled(k % 1099511627776, {v})\n}}\ncaller(5)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let heading = "== caller as i64 clif ==";
    let start = text.find(heading).ok_or("no integer CLIF for caller")?;
    let section = &text[start + heading.len()..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}

fn doubled_unchecked(v: &str, what: &str) -> Result<(), String> {
    let got = doubled_exits(v);
    match got == Ok(0) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} cold exits, wanted Ok(0), x * 2^n proved to fit")),
    }
}

#[sapling::seed(log2_passes)]
fn a_halving_count_is_bounded_by_the_log_of_its_start() -> Result<(), String> {
    doubled_unchecked("k % 4 + 1", "n counts halvings of v in 1 to 4, x below 2^40")
}

#[sapling::breaks(a_halving_count_is_bounded_by_the_log_of_its_start)]
fn a_halving_count_from_a_large_start_can_overflow_the_product() -> Result<(), String> {
    doubled_unchecked("k % 1099511627776 + 1", "n counts halvings of v up to 2^40, x below 2^40")
}
