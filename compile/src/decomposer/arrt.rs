use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, realloc, Layout};
use std::cell::{Cell, RefCell};

use super::strrt::RtSym;

pub const REFS: i32 = 0;
pub const LEN: i32 = 8;
pub const CAP: i32 = 16;
pub const HOLDS: i32 = 24;
pub const DATA: i32 = 32;

pub const TEXT: u64 = 1 << 63;
pub const ASCII: u64 = 1 << 62;
pub const EVERY: u64 = 1 << 61;
pub const TUPLE_SLOTS: usize = 61;

const HEADER: usize = DATA as usize;

#[repr(C)]
pub(crate) struct Header {
    pub refs: u64,
    pub len: u64,
    pub cap: u64,
    pub holds: u64,
}

pub(crate) const NEVER_FREED: u64 = 1 << 62;

thread_local! {
    static SEQS: RefCell<Vec<Vec<AbiCell>>> = const { RefCell::new(Vec::new()) };
    static SHARED_EMPTY: Cell<i64> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    static LIVE: Cell<i64> = const { Cell::new(0) };
    static MADE: Cell<i64> = const { Cell::new(0) };
}

fn count_live(change: i64) {
    #[cfg(test)]
    LIVE.with(|live| live.set(live.get() + change));
    #[cfg(test)]
    if change > 0 {
        MADE.with(|made| made.set(made.get() + change));
    }
    #[cfg(not(test))]
    let _ = change;
}

fn unit(holds: u64) -> usize {
    match holds & TEXT {
        0 => 8,
        _ => 1,
    }
}

fn layout(cap: usize, holds: u64) -> Layout {
    Layout::from_size_align(HEADER + cap * unit(holds), 8).expect("a buffer's size fits in memory")
}

pub(crate) fn header<'a>(h: i64) -> &'a mut Header {
    unsafe { &mut *(h as *mut Header) }
}

fn slots<'a>(h: i64) -> &'a mut [u64] {
    let len = header(h).len as usize;
    unsafe { std::slice::from_raw_parts_mut((h as *mut u8).add(HEADER) as *mut u64, len) }
}

pub(crate) fn payload<'a>(h: i64) -> &'a mut [u8] {
    let held = header(h);
    let size = held.len as usize * unit(held.holds);
    unsafe { std::slice::from_raw_parts_mut((h as *mut u8).add(HEADER), size) }
}

fn each_held(h: i64, mut f: impl FnMut(i64)) {
    let holds = header(h).holds;
    if holds & EVERY != 0 {
        slots(h).iter().for_each(|&slot| f(slot as i64));
    } else if holds != 0 && holds & TEXT == 0 {
        each_in_mask(h, holds, &mut f);
    }
}

#[inline(never)]
fn each_in_mask(h: i64, mask: u64, f: &mut dyn FnMut(i64)) {
    for (k, &slot) in slots(h).iter().take(TUPLE_SLOTS).enumerate() {
        if mask & (1 << k) != 0 {
            f(slot as i64);
        }
    }
}

pub(crate) fn allocate(len: usize, cap: usize, holds: u64) -> i64 {
    let shape = layout(cap, holds);
    let at = unsafe { alloc_zeroed(shape) };
    if at.is_null() {
        handle_alloc_error(shape);
    }
    let h = at as i64;
    *header(h) = Header { refs: 1, len: len as u64, cap: cap as u64, holds };
    count_live(1);
    h
}

pub(crate) fn never_freed(len: usize, holds: u64) -> i64 {
    let shape = layout(len, holds);
    let at = unsafe { alloc_zeroed(shape) };
    if at.is_null() {
        handle_alloc_error(shape);
    }
    *header(at as i64) = Header { refs: NEVER_FREED, len: len as u64, cap: len as u64, holds };
    at as i64
}

pub(crate) fn copy_into(h: i64, cap: usize) -> i64 {
    let holds = header(h).holds;
    let made = allocate(header(h).len as usize, cap, holds);
    payload(made).copy_from_slice(payload(h));
    each_held(made, retain);
    made
}

pub fn from_slots(slots_given: &[u64], holds: u64) -> i64 {
    let h = allocate(slots_given.len(), slots_given.len(), holds);
    slots(h).copy_from_slice(slots_given);
    h
}

pub fn from_bits(bits: &[u64]) -> i64 {
    from_slots(bits, 0)
}

pub fn from_handles(handles: &[u64]) -> i64 {
    from_slots(handles, EVERY)
}

pub fn retain(h: i64) {
    if h != 0 {
        header(h).refs += 1;
    }
}

#[cfg(test)]
pub fn refs(h: i64) -> u64 {
    header(h).refs
}

pub fn bits(h: i64) -> Vec<u64> {
    slots(h).to_vec()
}

pub extern "C" fn release(h: i64) -> i64 {
    let_go(h);
    0
}

fn let_go(h: i64) {
    if h == 0 {
        return;
    }
    let held = header(h);
    held.refs -= 1;
    if held.refs != 0 {
        return;
    }
    let (holds, cap) = (held.holds, held.cap as usize);
    each_held(h, let_go);
    count_live(-1);
    unsafe { dealloc(h as *mut u8, Layout::from_size_align_unchecked(HEADER + cap * unit(holds), 8)) };
}

extern "C" fn release_many(handles: *const i64, count: i64) -> i64 {
    let handles = unsafe { std::slice::from_raw_parts(handles, count as usize) };
    for &h in handles {
        release(h);
    }
    0
}

static EMPTY: [u64; 4] = [0; 4];

pub fn empty_header() -> i64 {
    EMPTY.as_ptr() as i64
}

#[cfg(test)]
pub fn live() -> i64 {
    LIVE.with(Cell::get)
}

#[cfg(test)]
pub fn made() -> i64 {
    MADE.with(Cell::get)
}

pub fn reset() {
    SEQS.with(|s| s.borrow_mut().clear());
}

extern "C" fn alloc(len: i64, holds: i64) -> i64 {
    allocate(len as usize, len as usize, holds as u64)
}

pub(crate) fn resize(h: i64, cap: usize) -> i64 {
    let held = header(h);
    let shape = layout(held.cap as usize, held.holds);
    let wanted = layout(cap, held.holds);
    let at = unsafe { realloc(h as *mut u8, shape, wanted.size()) };
    if at.is_null() {
        handle_alloc_error(wanted);
    }
    header(at as i64).cap = cap as u64;
    at as i64
}

extern "C" fn empty() -> i64 {
    SHARED_EMPTY.with(|shared| {
        if shared.get() == 0 {
            shared.set(never_freed(0, 0));
        }
        let h = shared.get();
        retain(h);
        h
    })
}

extern "C" fn unshare(h: i64) -> i64 {
    let made = copy_into(h, header(h).len as usize);
    header(h).refs -= 1;
    made
}

extern "C" fn into_floats(h: i64) -> i64 {
    let target = if header(h).refs == 1 { h } else { unshare(h) };
    for slot in slots(target) {
        *slot = (*slot as i64 as f64).to_bits();
    }
    target
}

extern "C" fn grow(h: i64) -> i64 {
    let held = header(h);
    let cap = (held.len as usize * 2).max(4);
    if held.refs > 1 {
        held.refs -= 1;
        return copy_into(h, cap);
    }
    resize(h, cap)
}

fn floats(h: i64) -> impl Iterator<Item = f64> {
    slots(h).iter().map(|&b| f64::from_bits(b))
}

extern "C" fn sum(h: i64) -> f64 {
    floats(h).sum()
}

extern "C" fn avg(h: i64) -> f64 {
    sum(h) / header(h).len as f64
}

extern "C" fn min(h: i64) -> f64 {
    floats(h).fold(f64::NAN, |acc, n| if acc.is_nan() { n } else { acc.min(n) })
}

extern "C" fn max(h: i64) -> f64 {
    floats(h).fold(f64::NAN, |acc, n| if acc.is_nan() { n } else { acc.max(n) })
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AbiCell {
    tag: u8,
    num: f64,
    ptr: *const u8,
    len: usize,
    handle: u64,
}

impl AbiCell {
    fn num(n: f64) -> AbiCell {
        AbiCell { tag: 1, num: n, ptr: std::ptr::null(), len: 0, handle: 0 }
    }
}

extern "C" fn to_seq(h: i64) -> i64 {
    let cells: Vec<AbiCell> = floats(h).map(AbiCell::num).collect();
    SEQS.with(|s| {
        let mut s = s.borrow_mut();
        s.push(cells);
        s.last().expect("the sequence was just pushed").as_ptr() as i64
    })
}

extern "C" fn from_seq(ptr: i64, len: i64) -> i64 {
    let n = len.max(0) as usize;
    if ptr == 0 || n == 0 {
        return alloc(0, 0);
    }
    let cells = unsafe { std::slice::from_raw_parts(ptr as *const AbiCell, n) };
    let bits: Vec<u64> = cells.iter().map(|c| c.num.to_bits()).collect();
    from_bits(&bits)
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_arr_alloc", ptr: alloc as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_empty", ptr: empty as *const u8, int_params: 0, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_release", ptr: release as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_release_many", ptr: release_many as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_unshare", ptr: unshare as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_grow", ptr: grow as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_floats", ptr: into_floats as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_sum", ptr: sum as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_avg", ptr: avg as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_min", ptr: min as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_max", ptr: max as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_to_seq", ptr: to_seq as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_from_seq", ptr: from_seq as *const u8, int_params: 2, float_params: 0, returns_int: true },
    ]
}

#[cfg(test)]
mod tests {
    use super::{empty, from_bits, from_handles, grow, live, refs, release, retain, unshare, NEVER_FREED};


    #[test]
    fn freeing_an_array_of_arrays_frees_each_array_it_held_unless_another_holder_keeps_it() {
        let before = live();
        let inner = [from_bits(&[1.0f64.to_bits()]), from_bits(&[2.0f64.to_bits()])];
        let outer = from_handles(&inner.map(|h| h as u64));
        release(outer);
        assert_eq!(live(), before);
        let kept = from_bits(&[3.0f64.to_bits()]);
        retain(kept);
        let outer = from_handles(&[kept as u64]);
        release(outer);
        assert_eq!((live(), refs(kept)), (before + 1, 1));
        release(kept);
        assert_eq!(live(), before);
    }

    #[test]
    fn copying_a_shared_array_of_arrays_holds_each_array_once_more_and_a_copy_of_numbers_holds_nothing() {
        let before = live();
        let inner = from_bits(&[1.0f64.to_bits()]);
        let outer = from_handles(&[inner as u64]);
        retain(outer);
        let copy = unshare(outer);
        assert_eq!((refs(outer), refs(inner)), (1, 2));
        release(outer);
        release(copy);
        assert_eq!(live(), before);
        let numbers = from_bits(&[7.0f64.to_bits()]);
        retain(numbers);
        let copied = unshare(numbers);
        assert_eq!((refs(numbers), refs(copied)), (1, 1));
        release(numbers);
        release(copied);
        assert_eq!(live(), before);
    }

    #[test]
    fn every_empty_array_is_one_shared_array_and_a_push_onto_it_takes_its_own() {
        let before = live();
        let first = empty();
        let second = empty();
        assert_eq!((second, refs(first), live()), (first, NEVER_FREED + 2, before));
        let grown = grow(first);
        assert_eq!((grown == first, refs(first), live()), (false, NEVER_FREED + 1, before + 1));
        release(grown);
        release(second);
        release(first);
        assert_eq!((empty(), live()), (first, before));
    }
}
