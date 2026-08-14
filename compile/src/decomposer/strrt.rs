use std::cell::RefCell;

thread_local! {
    static ARENA: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn reset() {
    ARENA.with(|a| a.borrow_mut().clear());
}

pub fn get(id: i64) -> Option<String> {
    ARENA.with(|a| a.borrow().get(id as usize).cloned())
}

fn push(s: String) -> i64 {
    ARENA.with(|a| {
        let mut a = a.borrow_mut();
        a.push(s);
        (a.len() - 1) as i64
    })
}

pub fn intern(s: String) -> i64 {
    push(s)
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

extern "C" fn str_lit(ptr: *const u8, len: usize) -> i64 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    push(String::from_utf8_lossy(bytes).into_owned())
}

extern "C" fn str_num(n: f64) -> i64 {
    push(format_number(n))
}

extern "C" fn str_bool(b: f64) -> i64 {
    push(if b != 0.0 { "true" } else { "false" }.to_string())
}

extern "C" fn str_concat(a: i64, b: i64) -> i64 {
    let sa = get(a).unwrap_or_default();
    let sb = get(b).unwrap_or_default();
    push(format!("{}{}", sa, sb))
}

extern "C" fn str_eq(a: i64, b: i64) -> f64 {
    if get(a) == get(b) {
        1.0
    } else {
        0.0
    }
}

extern "C" fn str_ptr(id: i64) -> i64 {
    ARENA.with(|a| a.borrow().get(id as usize).map(|s| s.as_ptr() as i64).unwrap_or(0))
}

extern "C" fn str_char(id: i64, i: i64) -> i64 {
    let s = get(id).unwrap_or_default();
    if i < 0 {
        return push(String::new());
    }
    push(s.chars().nth(i as usize).map(String::from).unwrap_or_default())
}

fn str_len(id: i64) -> i64 {
    ARENA.with(|a| a.borrow().get(id as usize).map(|s| s.len() as i64).unwrap_or(0))
}

extern "C" fn str_from_raw(ptr: i64, len: i64) -> i64 {
    let n = len.max(0) as usize;
    if ptr == 0 || n == 0 {
        return push(String::new());
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, n) };
    push(String::from_utf8_lossy(bytes).into_owned())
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
        RtSym { name: "acord_str_lit", ptr: str_lit as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_num", ptr: str_num as *const u8, int_params: 0, float_params: 1, returns_int: true },
        RtSym { name: "acord_str_bool", ptr: str_bool as *const u8, int_params: 0, float_params: 1, returns_int: true },
        RtSym { name: "acord_str_concat", ptr: str_concat as *const u8, int_params: 2, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_eq", ptr: str_eq as *const u8, int_params: 2, float_params: 0, returns_int: false },
        RtSym { name: "acord_str_ptr", ptr: str_ptr as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_char", ptr: str_char as *const u8, int_params: 2, float_params: 0, returns_int: true },
    RtSym { name: "acord_str_len", ptr: str_len as *const u8, int_params: 1, float_params: 0, returns_int: true },
        RtSym { name: "acord_str_from_raw", ptr: str_from_raw as *const u8, int_params: 2, float_params: 0, returns_int: true },
    ]
}
