use std::cell::RefCell;

thread_local! {
    static ARENA: RefCell<Vec<Vec<f64>>> = const { RefCell::new(Vec::new()) };
}

pub fn reset() {
    ARENA.with(|a| a.borrow_mut().clear());
}

fn with_arr<R>(id: i64, f: impl FnOnce(&Vec<f64>) -> R) -> Option<R> {
    ARENA.with(|a| a.borrow().get(id as usize).map(f))
}

extern "C" fn arr_new() -> i64 {
    ARENA.with(|a| {
        let mut a = a.borrow_mut();
        a.push(Vec::new());
        (a.len() - 1) as i64
    })
}

extern "C" fn arr_push(id: i64, x: f64) -> f64 {
    ARENA.with(|a| {
        if let Some(v) = a.borrow_mut().get_mut(id as usize) {
            v.push(x);
        }
    });
    0.0
}

extern "C" fn arr_len(id: i64) -> f64 {
    with_arr(id, |v| v.len() as f64).unwrap_or(f64::NAN)
}

extern "C" fn arr_get(id: i64, idx: f64) -> f64 {
    with_arr(id, |v| {
        let i = idx as i64;
        let at = if i < 0 { v.len() as i64 + i } else { i };
        if at < 0 {
            return f64::NAN;
        }
        v.get(at as usize).copied().unwrap_or(f64::NAN)
    })
    .unwrap_or(f64::NAN)
}

extern "C" fn arr_sum(id: i64) -> f64 {
    with_arr(id, |v| v.iter().sum()).unwrap_or(f64::NAN)
}

extern "C" fn arr_avg(id: i64) -> f64 {
    with_arr(id, |v| {
        if v.is_empty() {
            f64::NAN
        } else {
            v.iter().sum::<f64>() / v.len() as f64
        }
    })
    .unwrap_or(f64::NAN)
}

extern "C" fn arr_min(id: i64) -> f64 {
    with_arr(id, |v| v.iter().copied().fold(f64::NAN, |acc, n| if acc.is_nan() { n } else { acc.min(n) }))
        .unwrap_or(f64::NAN)
}

extern "C" fn arr_max(id: i64) -> f64 {
    with_arr(id, |v| v.iter().copied().fold(f64::NAN, |acc, n| if acc.is_nan() { n } else { acc.max(n) }))
        .unwrap_or(f64::NAN)
}

extern "C" fn arr_ptr(id: i64) -> i64 {
    ARENA.with(|a| a.borrow().get(id as usize).map(|v| v.as_ptr() as i64).unwrap_or(0))
}

extern "C" fn arr_from_raw(ptr: i64, len: i64) -> i64 {
    let n = len.max(0) as usize;
    if ptr == 0 || n == 0 {
        return intern(Vec::new());
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const f64, n) };
    intern(slice.to_vec())
}

pub fn get(id: i64) -> Option<Vec<f64>> {
    with_arr(id, |v| v.clone())
}

pub fn intern(v: Vec<f64>) -> i64 {
    ARENA.with(|a| {
        let mut a = a.borrow_mut();
        a.push(v);
        (a.len() - 1) as i64
    })
}

use super::strrt::RtSym;

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_arr_new", ptr: arr_new as *const u8, int_params: 0, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_push", ptr: arr_push as *const u8, int_params: 1, float_params: 1, returns_int: false },
        RtSym { name: "acord_arr_len", ptr: arr_len as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_get", ptr: arr_get as *const u8, int_params: 1, float_params: 1, returns_int: false },
        RtSym { name: "acord_arr_sum", ptr: arr_sum as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_avg", ptr: arr_avg as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_min", ptr: arr_min as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_max", ptr: arr_max as *const u8, int_params: 1, float_params: 0, returns_int: false },
        RtSym { name: "acord_arr_from_raw", ptr: arr_from_raw as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_arr_ptr", ptr: arr_ptr as *const u8, int_params: 1, float_params: 0, returns_int: true },
    ]
}
