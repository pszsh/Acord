use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, realloc, Layout};
use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::HashMap;

use super::strrt::RtSym;

pub const REFS: i32 = 0;
pub const LEN: i32 = 8;
pub const CAP: i32 = 16;
pub const HOLDS: i32 = 24;
pub const DATA: i32 = 32;

pub const TEXT: u64 = 1 << 63;
pub const ASCII: u64 = 1 << 62;
pub const EVERY: u64 = 1 << 61;
const WIDTH: u32 = 58;
const WIDTHS: u64 = 0b111 << WIDTH;
pub const TUPLE_SLOTS: usize = WIDTH as usize;
const MASK: u64 = (1 << TUPLE_SLOTS) - 1;

const HEADER: usize = DATA as usize;
const ALIGN: usize = 16;

const _: () = assert!(HEADER.is_multiple_of(ALIGN));

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stored {
    I64 = 0,
    U8 = 1,
    I8 = 2,
    U16 = 3,
    I16 = 4,
    U32 = 5,
    I32 = 6,
    I128 = 7,
}

impl Stored {
    const NARROWEST_FIRST: [Stored; 7] = [Stored::U8, Stored::I8, Stored::U16, Stored::I16, Stored::U32, Stored::I32, Stored::I64];

    pub fn fitting(least: i64, most: i64) -> Stored {
        Stored::NARROWEST_FIRST
            .into_iter()
            .find(|width| width.holds_value(least.into()) && width.holds_value(most.into()))
            .expect("an i64 holds every value between two i64s")
    }

    pub fn range(self) -> (i128, i128) {
        match self {
            Stored::U8 => (0, u8::MAX.into()),
            Stored::I8 => (i8::MIN.into(), i8::MAX.into()),
            Stored::U16 => (0, u16::MAX.into()),
            Stored::I16 => (i16::MIN.into(), i16::MAX.into()),
            Stored::U32 => (0, u32::MAX.into()),
            Stored::I32 => (i32::MIN.into(), i32::MAX.into()),
            Stored::I64 => (i64::MIN.into(), i64::MAX.into()),
            Stored::I128 => (i128::MIN, i128::MAX),
        }
    }

    pub fn holds_value(self, v: i128) -> bool {
        let (lo, hi) = self.range();
        lo <= v && v <= hi
    }

    #[inline]
    pub fn bytes(self) -> usize {
        match self {
            Stored::U8 | Stored::I8 => 1,
            Stored::U16 | Stored::I16 => 2,
            Stored::U32 | Stored::I32 => 4,
            Stored::I64 => 8,
            Stored::I128 => 16,
        }
    }

    pub fn holds(self) -> u64 {
        (self as u64) << WIDTH
    }

    #[inline]
    fn of(holds: u64) -> Stored {
        const BY_CODE: [Stored; 8] = [Stored::I64, Stored::U8, Stored::I8, Stored::U16, Stored::I16, Stored::U32, Stored::I32, Stored::I128];
        BY_CODE[((holds & WIDTHS) >> WIDTH) as usize]
    }

    fn read(self, at: *const u8) -> i128 {
        unsafe {
            match self {
                Stored::U8 => at.read().into(),
                Stored::I8 => (at as *const i8).read().into(),
                Stored::U16 => (at as *const u16).read_unaligned().into(),
                Stored::I16 => (at as *const i16).read_unaligned().into(),
                Stored::U32 => (at as *const u32).read_unaligned().into(),
                Stored::I32 => (at as *const i32).read_unaligned().into(),
                Stored::I64 => (at as *const i64).read_unaligned().into(),
                Stored::I128 => (at as *const i128).read_unaligned(),
            }
        }
    }

    fn write(self, at: *mut u8, v: i128) {
        assert!(self.holds_value(v), "{v} is stored in an element of {self:?}");
        unsafe {
            match self {
                Stored::U8 | Stored::I8 => at.write(v as u8),
                Stored::U16 | Stored::I16 => (at as *mut u16).write_unaligned(v as u16),
                Stored::U32 | Stored::I32 => (at as *mut u32).write_unaligned(v as u32),
                Stored::I64 => (at as *mut i64).write_unaligned(v as i64),
                Stored::I128 => (at as *mut i128).write_unaligned(v),
            }
        }
    }
}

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
    static CONSTANTS: RefCell<HashMap<(u64, Vec<i128>), &'static i64>> = RefCell::new(HashMap::new());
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

#[inline]
pub(crate) fn unit(holds: u64) -> usize {
    match holds & TEXT {
        0 => Stored::of(holds).bytes(),
        _ => 1,
    }
}

const POOLED_BYTES: usize = 1024;
const POOL_STEP: usize = 32;
const POOLED_EACH: usize = 16;

struct Pool {
    free: [Vec<usize>; POOLED_BYTES / POOL_STEP],
}

impl Drop for Pool {
    fn drop(&mut self) {
        for (class, blocks) in self.free.iter().enumerate() {
            let shape = Layout::from_size_align((class + 1) * POOL_STEP, ALIGN).expect("a pooled size fits in memory");
            for &block in blocks {
                unsafe { dealloc(block as *mut u8, shape) };
            }
        }
    }
}

thread_local! {
    static POOL: UnsafeCell<Pool> = const { UnsafeCell::new(Pool { free: [const { Vec::new() }; POOLED_BYTES / POOL_STEP] }) };
}

fn with_pool<T>(f: impl FnOnce(&mut Pool) -> T) -> Option<T> {
    POOL.try_with(|pool| f(unsafe { &mut *pool.get() })).ok()
}

pub const LONGEST: usize = 1 << 53;

#[inline]
fn layout(cap: usize, holds: u64) -> Layout {
    assert!(cap <= LONGEST, "an array holds at most 2^53 elements");
    let size = cap.checked_mul(unit(holds)).and_then(|bytes| bytes.checked_add(HEADER)).expect("a buffer's size fits in memory");
    let size = match size <= POOLED_BYTES {
        true => size.div_ceil(POOL_STEP) * POOL_STEP,
        false => size,
    };
    Layout::from_size_align(size, ALIGN).expect("a buffer's size fits in memory")
}

#[inline]
fn pool_class(shape: Layout) -> Option<usize> {
    (shape.size() <= POOLED_BYTES).then(|| shape.size() / POOL_STEP - 1)
}

fn reused(shape: Layout) -> Option<*mut u8> {
    let class = pool_class(shape)?;
    let block = with_pool(|pool| pool.free[class].pop()).flatten()?;
    unsafe { std::ptr::write_bytes(block as *mut u8, 0, shape.size()) };
    Some(block as *mut u8)
}

fn pooled(block: *mut u8, shape: Layout) -> bool {
    let Some(class) = pool_class(shape) else { return false };
    with_pool(|pool| {
        let room = pool.free[class].len() < POOLED_EACH;
        if room {
            pool.free[class].push(block as usize);
        }
        room
    })
    .unwrap_or(false)
}

pub(crate) fn header<'a>(h: i64) -> &'a mut Header {
    unsafe { &mut *(h as *mut Header) }
}

fn slots<'a>(h: i64) -> &'a mut [u64] {
    let held = header(h);
    assert!(unit(held.holds) == 8, "only an array of 8-byte elements is read by the word");
    unsafe { std::slice::from_raw_parts_mut((h as *mut u8).add(HEADER) as *mut u64, held.len as usize) }
}

pub(crate) fn payload<'a>(h: i64) -> &'a mut [u8] {
    let held = header(h);
    let size = held.len as usize * unit(held.holds);
    unsafe { std::slice::from_raw_parts_mut((h as *mut u8).add(HEADER), size) }
}

pub(crate) fn header_ref<'a>(h: i64) -> &'a Header {
    unsafe { &*(h as *const Header) }
}

pub(crate) fn payload_ref<'a>(h: i64) -> &'a [u8] {
    let held = header_ref(h);
    let size = held.len as usize * unit(held.holds);
    unsafe { std::slice::from_raw_parts((h as *const u8).add(HEADER), size) }
}

fn each_held(h: i64, mut f: impl FnMut(i64)) {
    let holds = header(h).holds;
    if holds & EVERY != 0 {
        slots(h).iter().for_each(|&slot| f(slot as i64));
    } else if holds & TEXT == 0 && holds & MASK != 0 {
        each_in_mask(h, holds & MASK, &mut f);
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
    let at = match reused(shape) {
        Some(block) => block,
        None => unsafe { alloc_zeroed(shape) },
    };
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

pub(crate) fn constant_cell(stored: Stored, values: &[i128]) -> &'static i64 {
    CONSTANTS.with(|constants| {
        *constants.borrow_mut().entry((stored.holds(), values.to_vec())).or_insert_with(|| {
            let h = never_freed(values.len(), stored.holds());
            let data = unsafe { (h as *mut u8).add(HEADER) };
            for (i, &v) in values.iter().enumerate() {
                stored.write(unsafe { data.add(i * stored.bytes()) }, v);
            }
            Box::leak(Box::new(h))
        })
    })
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

pub fn from_wholes(values: &[i128], stored: Stored) -> i64 {
    let h = allocate(values.len(), values.len(), stored.holds());
    let data = unsafe { (h as *mut u8).add(HEADER) };
    for (i, &v) in values.iter().enumerate() {
        stored.write(unsafe { data.add(i * stored.bytes()) }, v);
    }
    h
}

pub fn wholes(h: i64) -> Vec<i128> {
    let held = header(h);
    let stored = Stored::of(held.holds);
    let data = unsafe { (h as *const u8).add(HEADER) };
    (0..held.len as usize).map(|i| stored.read(unsafe { data.add(i * stored.bytes()) })).collect()
}

pub fn width_of(h: i64) -> Stored {
    Stored::of(header(h).holds)
}

pub fn fits_width(h: i64, to: Stored) -> bool {
    width_of(h) == to || header(h).len == 0 || wholes(h).into_iter().all(|v| to.holds_value(v))
}

pub fn into_width(h: i64, to: Stored) -> Option<i64> {
    if width_of(h) == to {
        return Some(h);
    }
    let values = wholes(h);
    if !values.iter().all(|&v| to.holds_value(v)) {
        return None;
    }
    let made = from_wholes(&values, to);
    let_go(h);
    Some(made)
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
    if held.refs == 0 {
        free(h);
    }
}

#[inline(never)]
fn free(h: i64) {
    let (holds, cap) = (header(h).holds, header(h).cap as usize);
    each_held(h, let_go);
    count_live(-1);
    let shape = layout(cap, holds);
    if !pooled(h as *mut u8, shape) {
        unsafe { dealloc(h as *mut u8, shape) };
    }
}

extern "C" fn release_many(handles: *const i64, count: i64) -> i64 {
    if count <= 0 {
        return 0;
    }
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

extern "C" fn alloc<const STRIDE: usize>(len: i64, holds: i64) -> i64 {
    assert_eq!(unit(holds as u64), STRIDE, "an array of {STRIDE}-byte elements is allocated");
    allocate(len as usize, len as usize, holds as u64)
}

extern "C" fn alloc_arrays(len: i64, holds: i64) -> i64 {
    assert_ne!(holds as u64 & EVERY, 0, "an array of arrays is allocated");
    let h = allocate(len as usize, len as usize, holds as u64);
    for slot in slots(h) {
        *slot = empty() as u64;
    }
    h
}

extern "C" fn unshare_arrays(h: i64) -> i64 {
    assert_ne!(header(h).holds & EVERY, 0, "an array of arrays is copied");
    unshare(h)
}

extern "C" fn grow_arrays(h: i64, holds: i64) -> i64 {
    assert_ne!(holds as u64 & EVERY, 0, "an array of arrays grows");
    grow(h, holds)
}

extern "C" fn unshare_of<const STRIDE: usize>(h: i64) -> i64 {
    assert_eq!(unit(header(h).holds), STRIDE, "an array of {STRIDE}-byte elements is copied");
    unshare(h)
}

extern "C" fn grow_of<const STRIDE: usize>(h: i64, holds: i64) -> i64 {
    assert_eq!(unit(holds as u64), STRIDE, "an array of {STRIDE}-byte elements grows");
    grow(h, holds)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    Argument(u8),
    ArrayAt(u8),
    Grown(u8),
}

pub fn array_returns() -> [(&'static str, u32, Option<Count>); 19] {
    [
        ("acord_arr_alloc1", 1, Some(Count::Argument(0))),
        ("acord_arr_alloc2", 2, Some(Count::Argument(0))),
        ("acord_arr_alloc4", 4, Some(Count::Argument(0))),
        ("acord_arr_alloc8", 8, Some(Count::Argument(0))),
        ("acord_arr_alloc16", 16, Some(Count::Argument(0))),
        ("acord_arr_unshare1", 1, Some(Count::ArrayAt(0))),
        ("acord_arr_unshare2", 2, Some(Count::ArrayAt(0))),
        ("acord_arr_unshare4", 4, Some(Count::ArrayAt(0))),
        ("acord_arr_unshare8", 8, Some(Count::ArrayAt(0))),
        ("acord_arr_unshare16", 16, Some(Count::ArrayAt(0))),
        ("acord_arr_grow1", 1, Some(Count::Grown(0))),
        ("acord_arr_grow2", 2, Some(Count::Grown(0))),
        ("acord_arr_grow4", 4, Some(Count::Grown(0))),
        ("acord_arr_grow8", 8, Some(Count::Grown(0))),
        ("acord_arr_grow16", 16, Some(Count::Grown(0))),
        ("acord_arr_empty", 8, None),
        ("acord_arr_floats", 8, Some(Count::ArrayAt(0))),
        ("acord_arr_from_seq", 8, None),
        ("acord_arr_from_floats", 8, None),
    ]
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

extern "C" fn copy(to: i64, from: i64, bytes: i64) -> i64 {
    if bytes > 0 {
        unsafe { std::ptr::copy(from as *const u8, to as *mut u8, bytes as usize) };
    }
    0
}

extern "C" fn unshare(h: i64) -> i64 {
    let made = copy_into(h, header(h).len as usize);
    header(h).refs -= 1;
    made
}

extern "C" fn into_floats(h: i64) -> i64 {
    if Stored::of(header(h).holds) != Stored::I64 {
        let floats: Vec<u64> = wholes(h).into_iter().map(|v| (v as f64).to_bits()).collect();
        let made = from_bits(&floats);
        let_go(h);
        return made;
    }
    let target = if header(h).refs == 1 { h } else { unshare(h) };
    for slot in slots(target) {
        *slot = (*slot as i64 as f64).to_bits();
    }
    target
}

extern "C" fn grow(h: i64, holds: i64) -> i64 {
    let held = header(h);
    let cap = (held.len as usize * 2).max(4);
    if held.holds != holds as u64 {
        assert_eq!(held.len, 0, "only an empty array grows into another width");
        let_go(h);
        return allocate(0, cap, holds as u64);
    }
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

extern "C" fn sorted_floats(h: i64) -> i64 {
    let mut xs: Vec<f64> = floats(h).collect();
    xs.sort_by(|x, y| x.is_nan().cmp(&y.is_nan()).then(x.total_cmp(y)));
    from_bits(&xs.iter().map(|x| x.to_bits()).collect::<Vec<u64>>())
}

extern "C" fn sorted_wholes(h: i64) -> i64 {
    let mut xs = wholes(h);
    xs.sort();
    from_wholes(&xs, width_of(h))
}

extern "C" fn distinct_floats(h: i64) -> i64 {
    let mut kept: Vec<f64> = Vec::new();
    for x in floats(h) {
        if !kept.contains(&x) {
            kept.push(x);
        }
    }
    from_bits(&kept.iter().map(|x| x.to_bits()).collect::<Vec<u64>>())
}

extern "C" fn distinct_wholes(h: i64) -> i64 {
    let mut kept: Vec<i128> = Vec::new();
    for x in wholes(h) {
        if !kept.contains(&x) {
            kept.push(x);
        }
    }
    from_wholes(&kept, width_of(h))
}

extern "C" fn to_seq(h: i64) -> i64 {
    let cells: Vec<AbiCell> = floats(h).map(AbiCell::num).collect();
    SEQS.with(|s| {
        let mut s = s.borrow_mut();
        s.push(cells);
        s.last().expect("the sequence was just pushed").as_ptr() as i64
    })
}

extern "C" fn from_floats(ptr: i64, len: i64) -> i64 {
    let n = len.max(0) as usize;
    if ptr == 0 || n == 0 {
        return allocate(0, 0, 0);
    }
    let floats = unsafe { std::slice::from_raw_parts(ptr as *const f64, n) };
    let bits: Vec<u64> = floats.iter().map(|x| x.to_bits()).collect();
    from_bits(&bits)
}

extern "C" fn from_seq(ptr: i64, len: i64) -> i64 {
    let n = len.max(0) as usize;
    if ptr == 0 || n == 0 {
        return allocate(0, 0, 0);
    }
    let cells = unsafe { std::slice::from_raw_parts(ptr as *const AbiCell, n) };
    let bits: Vec<u64> = cells.iter().map(|c| c.num.to_bits()).collect();
    from_bits(&bits)
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_arr_alloc1", ptr: alloc::<1> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_alloc2", ptr: alloc::<2> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_alloc4", ptr: alloc::<4> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_alloc8", ptr: alloc::<8> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_alloc16", ptr: alloc::<16> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_alloc_arrays", ptr: alloc_arrays as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_unshare_arrays", ptr: unshare_arrays as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_grow_arrays", ptr: grow_arrays as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_empty", ptr: empty as *const u8, int_params: 0, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_release", ptr: release as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_release_many", ptr: release_many as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_unshare1", ptr: unshare_of::<1> as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_unshare2", ptr: unshare_of::<2> as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_unshare4", ptr: unshare_of::<4> as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_unshare8", ptr: unshare_of::<8> as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_unshare16", ptr: unshare_of::<16> as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_copy", ptr: copy as *const u8, int_params: 3, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_grow1", ptr: grow_of::<1> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_grow2", ptr: grow_of::<2> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_grow4", ptr: grow_of::<4> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_grow8", ptr: grow_of::<8> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_grow16", ptr: grow_of::<16> as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_floats", ptr: into_floats as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_sum", ptr: sum as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_avg", ptr: avg as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_min", ptr: min as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_max", ptr: max as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_to_seq", ptr: to_seq as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_sorted_floats", ptr: sorted_floats as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_sorted_wholes", ptr: sorted_wholes as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_distinct_floats", ptr: distinct_floats as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_distinct_wholes", ptr: distinct_wholes as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_from_seq", ptr: from_seq as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_from_floats", ptr: from_floats as *const u8, int_params: 2, float_params: 0, returns_int: true },
    ]
}

#[cfg(test)]
mod tests {
    use super::{
        allocate, bits, constant_cell, empty, from_bits, from_handles, from_wholes, grow, header, into_floats, into_width, layout, live, payload, refs,
        release, retain, unshare, wholes, width_of, with_pool, Stored, NEVER_FREED,
    };

    #[test]
    #[cfg_attr(not(miri), ignore = "a layout given back is checked by Miri: cargo miri test -p acord-compile --lib a_pooled_block")]
    fn a_pooled_block_is_given_back_with_the_layout_it_was_taken_with() {
        std::thread::spawn(|| release(from_wholes(&[1, 2, 3], Stored::I64))).join().expect("the thread frees its pool as it ends");
    }

    #[test]
    fn a_buffer_whose_size_passes_the_address_space_is_refused_and_one_that_fits_is_laid_out_whole() {
        assert_eq!(layout(1000, Stored::I64.holds()).size(), 8032);
        let refused = std::panic::catch_unwind(|| layout(1 << 61, Stored::I64.holds())).expect_err("a size past the address space is refused");
        let message = refused.downcast_ref::<&str>().map(|text| text.to_string()).or_else(|| refused.downcast_ref::<String>().cloned());
        assert_eq!(message.as_deref(), Some("an array holds at most 2^53 elements"));
    }

    #[test]
    fn only_an_array_of_eight_byte_elements_is_read_back_by_the_word() {
        let (words, bytes) = (from_wholes(&[1, 2, 3], Stored::I64), from_wholes(&[1, 2, 3], Stored::U8));
        let read = bits(words);
        let refused = std::panic::catch_unwind(|| bits(bytes)).expect_err("an array of bytes is not read by the word");
        let message = refused.downcast_ref::<&str>().map(|text| text.to_string()).or_else(|| refused.downcast_ref::<String>().cloned());
        release(words);
        release(bytes);
        assert_eq!((read, message.as_deref()), (vec![1, 2, 3], Some("only an array of 8-byte elements is read by the word")));
    }

    #[test]
    fn one_byte_reads_as_its_width_says_unsigned_or_signed() {
        let unsigned = from_wholes(&[255, 0], Stored::U8);
        let signed = from_wholes(&[-1, 0], Stored::I8);
        assert_eq!((payload(unsigned).to_vec(), payload(signed).to_vec()), (vec![0xFF, 0], vec![0xFF, 0]));
        assert_eq!((wholes(unsigned), wholes(signed)), (vec![255, 0], vec![-1, 0]));
        release(unsigned);
        release(signed);
    }

    #[test]
    fn growing_the_shared_empty_array_takes_the_width_asked_for_and_a_filled_array_keeps_its_elements() {
        let before = live();
        let bytes = grow(empty(), Stored::U8.holds() as i64);
        assert_eq!((header(bytes).holds, header(bytes).cap, live()), (Stored::U8.holds(), 4, before + 1));
        let filled = from_wholes(&[7, 40000], Stored::U16);
        let grown = grow(filled, Stored::U16.holds() as i64);
        assert_eq!((wholes(grown), header(grown).cap), (vec![7, 40000], 4));
        release(bytes);
        release(grown);
        assert_eq!(live(), before);
    }

    #[test]
    fn a_narrow_array_becomes_floats_in_a_buffer_of_eight_byte_slots_and_a_unique_i64_array_in_place() {
        let before = live();
        let narrow = from_wholes(&[-3, 5], Stored::I8);
        let floats = into_floats(narrow);
        assert_eq!((header(floats).holds, payload(floats).len()), (0, 16));
        let wide = from_wholes(&[-3, 5], Stored::I64);
        let same = into_floats(wide);
        assert_eq!(same, wide);
        let expected = vec![(-3.0f64).to_bits(), 5.0f64.to_bits()];
        assert_eq!((super::bits(floats), super::bits(same)), (expected.clone(), expected));
        release(floats);
        release(same);
        assert_eq!(live(), before);
    }

    #[test]
    fn an_array_moves_between_widths_while_its_values_fit_and_stays_put_past_them() {
        let before = live();
        let wide = into_width(from_wholes(&[-3, 5], Stored::I64), Stored::I128).expect("i64 values fit in two slots");
        assert_eq!((width_of(wide), wholes(wide)), (Stored::I128, vec![-3, 5]));
        let back = into_width(wide, Stored::I64).expect("values that fit in i64 move back");
        assert_eq!((width_of(back), wholes(back)), (Stored::I64, vec![-3, 5]));
        let past = from_wholes(&[1 << 64, 5], Stored::I128);
        assert_eq!(into_width(past, Stored::I64), None);
        assert_eq!(wholes(past), vec![1 << 64, 5]);
        release(back);
        release(past);
        assert_eq!(live(), before);
    }

    #[test]
    fn an_empty_array_asked_for_another_width_takes_that_width_and_one_asked_for_its_own_stays_put() {
        let before = live();
        let bytes = allocate(0, 8, Stored::U8.holds());
        assert_eq!(into_width(bytes, Stored::U8), Some(bytes));
        let words = into_width(bytes, Stored::I64).expect("an empty array fits every width");
        assert_eq!((width_of(words), header(words).len, live()), (Stored::I64, 0, before + 1));
        release(words);
        assert_eq!(live(), before);
    }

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
        let grown = grow(first, 0);
        assert_eq!((grown == first, refs(first), live()), (false, NEVER_FREED + 1, before + 1));
        release(grown);
        release(second);
        release(first);
        assert_eq!((empty(), live()), (first, before));
    }

    #[test]
    fn a_released_small_array_waits_to_be_handed_out_again_zeroed_and_a_large_one_goes_back() {
        let waiting = |h: i64| with_pool(|pool| pool.free.iter().any(|blocks| blocks.contains(&(h as usize)))).expect("the pool lives as long as its thread");
        let small = allocate(4, 4, Stored::U8.holds());
        payload(small).copy_from_slice(&[1, 2, 3, 4]);
        release(small);
        let large = allocate(200, 200, Stored::I64.holds());
        release(large);
        assert_eq!([waiting(small), waiting(large)], [true, false]);
        let again = allocate(4, 4, Stored::U8.holds());
        assert_eq!((again, payload(again).to_vec()), (small, vec![0, 0, 0, 0]));
        release(again);
    }

    #[test]
    fn a_constant_array_is_made_once_for_its_width_and_values_and_is_never_freed() {
        let constant = |stored: Stored, values: &[i128]| *constant_cell(stored, values);
        let small = constant(Stored::U8, &[61, 62, 63]);
        let same = [constant(Stored::U8, &[61, 62, 63]), constant(Stored::I64, &[61, 62, 63]), constant(Stored::U8, &[61, 62, 64])].map(|h| h == small);
        assert_eq!(same, [true, false, false]);
        release(small);
        assert_eq!((wholes(small), width_of(small), refs(small)), (vec![61, 62, 63], Stored::U8, NEVER_FREED - 1));
    }
}
