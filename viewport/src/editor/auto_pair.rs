use std::sync::atomic::{AtomicU8, Ordering};

pub const PAREN: u8 = 1 << 0;
pub const BRACKET: u8 = 1 << 1;
pub const BRACE: u8 = 1 << 2;
pub const SINGLE: u8 = 1 << 3;
pub const DOUBLE: u8 = 1 << 4;
pub const BACKTICK: u8 = 1 << 5;

pub const ALL: u8 = PAREN | BRACKET | BRACE | SINGLE | DOUBLE | BACKTICK;

static FLAGS: AtomicU8 = AtomicU8::new(ALL);

pub fn enabled(flag: u8) -> bool {
    FLAGS.load(Ordering::Relaxed) & flag != 0
}

pub fn flags() -> u8 {
    FLAGS.load(Ordering::Relaxed)
}

pub fn set_flags(flags: u8) {
    FLAGS.store(flags, Ordering::Relaxed);
}
