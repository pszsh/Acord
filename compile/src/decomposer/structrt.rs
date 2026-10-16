use std::cell::RefCell;

use super::strrt::RtSym;

thread_local! {
    static ARENA: RefCell<Vec<Vec<f64>>> = const { RefCell::new(Vec::new()) };
    static KEPT: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
}

pub fn reset() {
    ARENA.with(|a| a.borrow_mut().clear());
    let kept = KEPT.with(|k| std::mem::take(&mut *k.borrow_mut()));
    for text in kept {
        super::arrt::release(text);
    }
}

pub fn keep(text: i64) {
    KEPT.with(|k| k.borrow_mut().push(text));
}

extern "C" fn struct_keep(text: i64) -> i64 {
    keep(text);
    0
}

pub fn intern(fields: Vec<f64>) -> i64 {
    ARENA.with(|a| {
        let mut a = a.borrow_mut();
        a.push(fields);
        (a.len() - 1) as i64
    })
}

pub fn get(id: i64) -> Option<Vec<f64>> {
    ARENA.with(|a| a.borrow().get(id as usize).cloned())
}

extern "C" fn struct_new() -> i64 {
    intern(Vec::new())
}

extern "C" fn struct_push(id: i64, x: f64) -> f64 {
    ARENA.with(|a| {
        if let Some(fields) = a.borrow_mut().get_mut(id as usize) {
            fields.push(x);
        }
    });
    0.0
}

extern "C" fn struct_get(id: i64, at: f64) -> f64 {
    ARENA.with(|a| a.borrow().get(id as usize).and_then(|fields| fields.get(at as usize).copied())).unwrap_or(f64::NAN)
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_struct_new", ptr: struct_new as *const u8, int_params: 0, float_params: 0, returns_int: true },
        RtSym { name: "acord_struct_keep", ptr: struct_keep as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_struct_push", ptr: struct_push as *const u8, int_params: 1, float_params: 1, returns_int: false },
        RtSym { name: "acord_struct_get", ptr: struct_get as *const u8, int_params: 1, float_params: 1, returns_int: false },
    ]
}
