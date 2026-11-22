use std::cell::RefCell;

use acord_core::interp::{errors, Interpreter, Value};

use super::engine::Decomposer;
use super::strrt::RtSym;

#[repr(C)]
pub struct CallState {
    pub status: i64,
    pub depth: i64,
    pub interp: *mut Interpreter,
    pub jit: *const Decomposer,
    pub spill: *mut u8,
    pub pending: i64,
    pub past_exact: i64,
    pub signed_zero: i64,
    pub called_crate: i64,
}

impl CallState {
    pub fn new(interp: *mut Interpreter, jit: *const Decomposer, depth: u32, spill: *mut u8) -> CallState {
        let signed_zero = i64::from(unsafe { &*interp }.enabled("f64"));
        CallState { status: 0, depth: depth as i64, interp, jit, spill, pending: 0, past_exact: 0, signed_zero, called_crate: 0 }
    }
}

thread_local! {
    static ENTRIES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub fn enter() -> bool {
    ENTRIES.with(|e| {
        let outermost = e.get() == 0;
        e.set(e.get() + 1);
        outermost
    })
}

pub fn leave() -> bool {
    ENTRIES.with(|e| {
        e.set(e.get() - 1);
        e.get() == 0
    })
}

pub const STATUS_OFFSET: i32 = 0;
pub const DEPTH_OFFSET: i32 = 8;
pub const SPILL_OFFSET: i32 = 32;
pub const PENDING_OFFSET: i32 = 40;
pub const PAST_EXACT_OFFSET: i32 = 48;
pub const SIGNED_ZERO_OFFSET: i32 = 56;
pub const CALLED_CRATE_OFFSET: i32 = 64;

const _: () = {
    use std::mem::offset_of;
    assert!(offset_of!(CallState, status) == STATUS_OFFSET as usize);
    assert!(offset_of!(CallState, depth) == DEPTH_OFFSET as usize);
    assert!(offset_of!(CallState, spill) == SPILL_OFFSET as usize);
    assert!(offset_of!(CallState, pending) == PENDING_OFFSET as usize);
    assert!(offset_of!(CallState, past_exact) == PAST_EXACT_OFFSET as usize);
    assert!(offset_of!(CallState, signed_zero) == SIGNED_ZERO_OFFSET as usize);
    assert!(offset_of!(CallState, called_crate) == CALLED_CRATE_OFFSET as usize);
};

pub const DIVISION_BY_ZERO: i64 = 1;
pub const INDEX_OUT_OF_BOUNDS: i64 = 2;
pub const EMPTY_AVG: i64 = 3;
pub const EMPTY_MIN: i64 = 4;
pub const EMPTY_MAX: i64 = 5;
pub const CRATE_ERROR: i64 = 6;
pub const CALL_DEPTH: i64 = 7;
pub const LOOP_EXCEEDED: i64 = 8;
pub const RANGE_TOO_LARGE: i64 = 9;
pub const INTERPRETER_ERROR: i64 = 10;
pub const CARRIED: i64 = 11;
pub const PENDING: i64 = 12;
pub const REDUCE_EMPTY: i64 = 13;
pub const ARRAY_INDEX_TOO_WIDE: i64 = 14;
pub const TEXT_INDEX_TOO_WIDE: i64 = 15;
pub const RANGE_EXPECTS_NUMBERS: i64 = 16;
pub const RANGE_REQUIRES_TWO_NUMBERS: i64 = 17;
pub const CRATE_BEFORE_PAST_EXACT: i64 = 18;
pub const NOT_COMPILED: i64 = 19;
pub const INDEX_NOT_WHOLE: i64 = 20;
pub const RANGE_BOUND_NOT_WHOLE: i64 = 21;
pub const MODULO_BY_ZERO: i64 = 22;
pub const LENGTH_NOT_PROVED: i64 = 23;

pub enum Carried {
    Wide(i128),
    Array(CarriedArray),
    Value(Value),
}

pub struct CarriedArray(i64, std::marker::PhantomData<*const ()>);

impl CarriedArray {
    pub fn new(handle: i64) -> CarriedArray {
        CarriedArray(handle, std::marker::PhantomData)
    }

    pub fn handle(&self) -> i64 {
        self.0
    }

    pub fn into_handle(self) -> i64 {
        let handle = self.0;
        std::mem::forget(self);
        handle
    }
}

impl Drop for CarriedArray {
    fn drop(&mut self) {
        super::arrt::release(self.0);
    }
}

#[cfg(test)]
mod stays_on_its_thread {
    trait Sent<Which> {
        fn which() {}
    }

    impl<T: ?Sized> Sent<()> for T {}

    impl<T: ?Sized + Send> Sent<u8> for T {}

    const _: fn() = || {
        let _ = <super::CarriedArray as Sent<_>>::which;
    };
}

thread_local! {
    static CARRY: RefCell<Option<Carried>> = const { RefCell::new(None) };
}

pub fn carry(ctx: *mut CallState, value: Carried) {
    let state = unsafe { &mut *ctx };
    if state.status == 0 {
        state.status = CARRIED;
        CARRY.with(|c| *c.borrow_mut() = Some(value));
    }
}

pub fn drop_carried() {
    CARRY.with(|c| c.borrow_mut().take());
}

pub fn take_carried(ctx: *mut CallState) -> Carried {
    let state = unsafe { &mut *ctx };
    state.status = 0;
    CARRY
        .with(|c| c.borrow_mut().take())
        .expect("a carried status always holds its value")
}

thread_local! {
    static FAILURE: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn take_failure() -> String {
    FAILURE
        .with(|f| f.borrow_mut().take())
        .expect("a nonzero status always records its message")
}

fn message(code: i64, a: f64, b: f64) -> String {
    match code {
        DIVISION_BY_ZERO => errors::division_by_zero(),
        MODULO_BY_ZERO => errors::modulo_by_zero(),
        INDEX_OUT_OF_BOUNDS => errors::index_out_of_bounds(a as i64, b as usize),
        EMPTY_AVG => errors::empty_range("avg"),
        EMPTY_MIN => errors::empty_range("min"),
        EMPTY_MAX => errors::empty_range("max"),
        CALL_DEPTH => errors::call_depth_exceeded(),
        LOOP_EXCEEDED => errors::loop_exceeded(a as usize),
        RANGE_TOO_LARGE => errors::range_too_large(a as u64),
        REDUCE_EMPTY => errors::reduce_of_empty(),
        ARRAY_INDEX_TOO_WIDE => errors::cannot_index("array", "bigint"),
        TEXT_INDEX_TOO_WIDE => errors::cannot_index("str", "bigint"),
        RANGE_EXPECTS_NUMBERS => errors::range_expects_numbers(),
        RANGE_REQUIRES_TWO_NUMBERS => errors::range_requires_two_numbers(),
        CRATE_BEFORE_PAST_EXACT => crate_before_past_exact(),
        NOT_COMPILED => "this function did not compile".to_string(),
        INDEX_NOT_WHOLE => errors::index_not_whole(&Value::Number(a).display()),
        RANGE_BOUND_NOT_WHOLE => errors::range_bound_not_whole(&Value::Number(a).display()),
        LENGTH_NOT_PROVED => format!("an array of length {} reached code compiled for arrays of length {}", a as i64, b as i64),
        other => unreachable!("the lowering emits no failure code {other}"),
    }
}

pub fn crate_before_past_exact() -> String {
    "a crate was called before a whole number passed 2^53, so this call can't be redone exactly".to_string()
}

fn record(ctx: *mut CallState, code: i64, text: impl FnOnce() -> String) {
    let state = unsafe { &mut *ctx };
    if state.status == 0 {
        state.status = code;
        FAILURE.with(|f| *f.borrow_mut() = Some(text()));
    }
}

pub fn fail_with(ctx: *mut CallState, message: String) {
    record(ctx, INTERPRETER_ERROR, || message);
}

pub fn hand_back(ctx: *mut CallState, message: String) {
    fail_with(ctx, message);
    unsafe { (*ctx).past_exact = 1 };
}

extern "C" fn fail(ctx: *mut CallState, code: i64, a: f64, b: f64) -> i64 {
    record(ctx, code, || message(code, a, b));
    0
}

extern "C" fn fail_text(ctx: *mut CallState, ptr: *const u8, len: usize) -> i64 {
    record(ctx, CRATE_ERROR, || {
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        String::from_utf8_lossy(bytes).into_owned()
    });
    0
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_fail", ptr: fail as *const u8, int_params: 2, float_params: 2, returns_int: true },
        RtSym { name: "acord_fail_text", ptr: fail_text as *const u8, int_params: 3, float_params: 0, returns_int: true },
    ]
}
