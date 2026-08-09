use std::cell::RefCell;
use std::collections::HashMap;

use super::strrt::RtSym;

const MAX_ENTRIES: usize = 1 << 16;

thread_local! {
    static TABLE: RefCell<HashMap<(u32, u64), f64>> = RefCell::new(HashMap::new());
}

pub fn reset() {
    TABLE.with(|t| t.borrow_mut().clear());
}

extern "C" fn lookup(slot: i64, out: *mut f64, key: f64) -> i64 {
    TABLE.with(|t| match t.borrow().get(&(slot as u32, key.to_bits())) {
        Some(&v) => {
            unsafe { *out = v };
            1
        }
        None => 0,
    })
}

extern "C" fn store(slot: i64, key: f64, value: f64) -> i64 {
    TABLE.with(|t| {
        let mut map = t.borrow_mut();
        if map.len() < MAX_ENTRIES {
            map.insert((slot as u32, key.to_bits()), value);
        }
    });
    0
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym {
            name: "acord_memo_lookup",
            ptr: lookup as *const u8,
            int_params: 2,
            float_params: 1,
            returns_int: true,
        },
        RtSym {
            name: "acord_memo_store",
            ptr: store as *const u8,
            int_params: 1,
            float_params: 2,
            returns_int: true,
        },
    ]
}
