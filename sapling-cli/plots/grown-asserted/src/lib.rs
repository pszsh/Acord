pub fn guarded(n: i64) -> i64 {
    debug_assert!(n >= 0, "a guarded value is never negative");
    n
}

pub fn summed(a: u8, b: u8) -> u8 {
    a + b
}
