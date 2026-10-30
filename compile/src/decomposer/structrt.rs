use std::cell::RefCell;

use super::strrt::RtSym;

thread_local! {
    static ARENA: RefCell<Vec<Vec<i64>>> = const { RefCell::new(Vec::new()) };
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

pub fn intern(fields: Vec<i64>) -> i64 {
    ARENA.with(|a| {
        let mut a = a.borrow_mut();
        a.push(fields);
        (a.len() - 1) as i64
    })
}

pub fn get(id: i64) -> Option<Vec<i64>> {
    ARENA.with(|a| a.borrow().get(id as usize).cloned())
}

extern "C" fn struct_new() -> i64 {
    intern(Vec::new())
}

extern "C" fn struct_push(id: i64, word: i64) -> i64 {
    ARENA.with(|a| a.borrow_mut()[id as usize].push(word));
    0
}

extern "C" fn struct_get(id: i64, at: i64) -> i64 {
    ARENA.with(|a| a.borrow()[id as usize][at as usize])
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_struct_new", ptr: struct_new as *const u8, int_params: 0, float_params: 0, returns_int: true },
        RtSym { name: "acord_struct_keep", ptr: struct_keep as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_struct_push", ptr: struct_push as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_struct_get", ptr: struct_get as *const u8, int_params: 2, float_params: 0, returns_int: true },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_keeps_every_bit_of_a_word_past_two_to_the_53_that_a_float_would_round() {
        let word = (1i64 << 53) + 1;
        let id = intern(Vec::new());
        struct_push(id, word);
        assert_eq!(struct_get(id, 0), word);
        assert_eq!(word as f64 as i64, word - 1);
        reset();
    }
}
