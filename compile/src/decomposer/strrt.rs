use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use super::arrt::{allocate, copy_into, header, never_freed, payload, release, resize, retain, ASCII, DATA, TEXT};

thread_local! {
    static EMPTY: Cell<i64> = const { Cell::new(0) };
    static LETTERS: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
    static CONSTANTS: RefCell<HashMap<String, i64>> = RefCell::new(HashMap::new());
}

#[cfg(test)]
thread_local! {
    static APPENDS: Cell<usize> = const { Cell::new(0) };
    static LETTERS_READ: Cell<usize> = const { Cell::new(0) };
}

fn count_append() {
    #[cfg(test)]
    APPENDS.with(|appends| appends.set(appends.get() + 1));
}

fn count_letter() {
    #[cfg(test)]
    LETTERS_READ.with(|read| read.set(read.get() + 1));
}

#[cfg(test)]
pub fn appends() -> usize {
    APPENDS.with(Cell::get)
}

#[cfg(test)]
pub fn letters_read() -> usize {
    LETTERS_READ.with(Cell::get)
}

fn flags(ascii: bool) -> u64 {
    match ascii {
        true => TEXT | ASCII,
        false => TEXT,
    }
}

fn text(bytes: &[u8]) -> i64 {
    if bytes.is_empty() {
        return empty();
    }
    let h = allocate(bytes.len(), bytes.len(), flags(bytes.is_ascii()));
    payload(h).copy_from_slice(bytes);
    h
}

fn bytes<'a>(h: i64) -> &'a [u8] {
    payload(h)
}

fn is_ascii(h: i64) -> bool {
    header(h).holds & ASCII != 0
}

fn shown(h: i64) -> &'static str {
    std::str::from_utf8(bytes(h)).expect("a string buffer holds UTF-8")
}

fn shared_empty() -> i64 {
    EMPTY.with(|shared| {
        if shared.get() == 0 {
            shared.set(never_freed(0, TEXT | ASCII));
        }
        shared.get()
    })
}

fn empty() -> i64 {
    let h = shared_empty();
    retain(h);
    h
}

pub fn constant(text: &str) -> i64 {
    if text.is_empty() {
        return shared_empty();
    }
    CONSTANTS.with(|constants| {
        *constants.borrow_mut().entry(text.to_string()).or_insert_with(|| {
            let h = never_freed(text.len(), flags(text.is_ascii()));
            payload(h).copy_from_slice(text.as_bytes());
            h
        })
    })
}

fn letter(byte: u8) -> i64 {
    count_letter();
    LETTERS.with(|letters| {
        let mut letters = letters.borrow_mut();
        if letters.is_empty() {
            *letters = (0..128u8)
                .map(|b| {
                    let h = never_freed(1, TEXT | ASCII);
                    payload(h)[0] = b;
                    h
                })
                .collect();
        }
        let h = letters[byte as usize];
        retain(h);
        h
    })
}

pub fn intern(s: String) -> i64 {
    text(s.as_bytes())
}

pub fn get(h: i64) -> Option<String> {
    (h != 0).then(|| shown(h).to_string())
}

fn format_number(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{:.10}", n);
        let s = s.trim_end_matches('0');
        let s = s.trim_end_matches('.');
        s.to_string()
    }
}

extern "C" fn str_num(n: f64) -> i64 {
    text(format_number(n).as_bytes())
}

extern "C" fn str_bool(b: f64) -> i64 {
    text(if b != 0.0 { b"true" } else { b"false" })
}

pub(crate) extern "C" fn str_append(target: i64, from: *const u8, n: i64, ascii: i64) -> i64 {
    count_append();
    let n = n as usize;
    let held = header(target);
    let (len, cap, refs) = (held.len as usize, held.cap as usize, held.refs);
    let out = match (refs, len + n <= cap) {
        (1, true) => target,
        (1, false) => {
            let past = (from as usize).wrapping_sub(target as usize);
            assert!(past >= DATA as usize + cap, "a string is never appended to itself in place");
            resize(target, (len + n).max(len * 2).max(16))
        }
        _ => copy_into(target, (len + n).max(16)),
    };
    unsafe { std::ptr::copy_nonoverlapping(from, (out as *mut u8).add(DATA as usize + len), n) };
    let grown = header(out);
    grown.len = (len + n) as u64;
    if ascii == 0 {
        grown.holds &= !ASCII;
    }
    if out != target && refs > 1 {
        release(target);
    }
    out
}

extern "C" fn str_prepend(target: i64, from: *const u8, n: i64, ascii: i64) -> i64 {
    let n = n as usize;
    let held = header(target);
    let (len, cap, refs) = (held.len as usize, held.cap as usize, held.refs);
    let out = match (refs, len + n <= cap) {
        (1, true) => target,
        (1, false) => {
            let past = (from as usize).wrapping_sub(target as usize);
            assert!(past >= DATA as usize + cap, "a string is never prepended to itself in place");
            resize(target, (len + n).max(len * 2).max(16))
        }
        _ => copy_into(target, (len + n).max(16)),
    };
    let data = unsafe { (out as *mut u8).add(DATA as usize) };
    unsafe {
        std::ptr::copy(data, data.add(n), len);
        std::ptr::copy_nonoverlapping(from, data, n);
    }
    let grown = header(out);
    grown.len = (len + n) as u64;
    if ascii == 0 {
        grown.holds &= !ASCII;
    }
    if out != target && refs > 1 {
        release(target);
    }
    out
}

extern "C" fn str_eq(a: i64, b: i64) -> f64 {
    match bytes(a) == bytes(b) {
        true => 1.0,
        false => 0.0,
    }
}

extern "C" fn str_char(h: i64, i: i64) -> i64 {
    match is_ascii(h) {
        true => letter(bytes(h)[i as usize]),
        false => {
            let c = shown(h).chars().nth(i as usize).expect("the lowering checks the index first");
            text(c.to_string().as_bytes())
        }
    }
}

extern "C" fn str_chars(h: i64) -> i64 {
    match is_ascii(h) {
        true => header(h).len as i64,
        false => shown(h).chars().count() as i64,
    }
}

extern "C" fn str_from_raw(ptr: i64, len: i64) -> i64 {
    let n = len.max(0) as usize;
    if ptr == 0 || n == 0 {
        return empty();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, n) };
    text(String::from_utf8_lossy(bytes).as_bytes())
}

pub struct RtSym {
    pub name: &'static str,
    pub ptr: *const u8,
    pub int_params: usize,
    pub float_params: usize,
    pub returns_int: bool,
}

pub fn symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_str_num", ptr: str_num as *const u8, int_params: 0, float_params: 1, returns_int: true },
        RtSym { name: "acord_str_bool", ptr: str_bool as *const u8, int_params: 0, float_params: 1, returns_int: true },
        RtSym { name: "acord_str_append", ptr: str_append as *const u8, int_params: 4, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_prepend", ptr: str_prepend as *const u8, int_params: 4, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_eq", ptr: str_eq as *const u8, int_params: 2, float_params: 0, returns_int: false },
        RtSym { name: "acord_str_char", ptr: str_char as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_chars", ptr: str_chars as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_from_raw", ptr: str_from_raw as *const u8, int_params: 2, float_params: 0, returns_int: true },
    ]
}


#[cfg(test)]
mod tests {
    use super::{empty, get, intern, str_append, str_char, str_chars};
    use crate::decomposer::arrt::{from_slots, live, refs, release, retain};

    fn append(target: i64, piece: &str) -> i64 {
        str_append(target, piece.as_ptr(), piece.len() as i64, i64::from(piece.is_ascii()))
    }

    #[test]
    fn a_unique_string_with_room_grows_where_it_is_and_a_shared_one_is_copied_first() {
        let before = live();
        let grown = append(intern("ab".to_string()), "c");
        let again = append(grown, "d");
        assert_eq!((again == grown, get(again), live()), (true, Some("abcd".to_string()), before + 1));
        retain(again);
        let longer = append(again, "e");
        assert_eq!((longer == again, get(again), get(longer), refs(again)), (false, Some("abcd".to_string()), Some("abcde".to_string()), 1));
        release(again);
        release(longer);
        let mut out = empty();
        for _ in 0..100 {
            out = append(out, "x");
        }
        let blank = empty();
        assert_eq!((get(out), get(blank), live()), (Some("x".repeat(100)), Some(String::new()), before + 1));
        release(blank);
        release(out);
        assert_eq!(live(), before);
    }

    #[test]
    fn a_letter_of_plain_text_is_one_shared_string_and_a_wider_character_is_its_own() {
        let before = live();
        let word = intern("hello".to_string());
        let first = str_char(word, 1);
        let again = str_char(word, 1);
        assert_eq!((get(first), again == first, live()), (Some("e".to_string()), true, before + 1));
        release(first);
        release(again);
        let wider = append(intern("ab".to_string()), "é!");
        let accent = str_char(wider, 2);
        let bang = str_char(wider, 3);
        assert_eq!((get(accent), get(bang), str_chars(wider), live()), (Some("é".to_string()), Some("!".to_string()), 4, before + 4));
        release(accent);
        release(bang);
        release(wider);
        release(word);
        assert_eq!(live(), before);
    }

    #[test]
    fn a_tuple_frees_the_strings_its_mask_names_and_nothing_else() {
        let before = live();
        let held = intern("held".to_string());
        let pair = from_slots(&[held as u64, 7.0f64.to_bits()], 1);
        release(pair);
        assert_eq!(live(), before);
        let kept = intern("kept".to_string());
        let unmarked = from_slots(&[kept as u64, 7.0f64.to_bits()], 0);
        release(unmarked);
        assert_eq!((live(), get(kept)), (before + 1, Some("kept".to_string())));
        release(kept);
        assert_eq!(live(), before);
    }
}
