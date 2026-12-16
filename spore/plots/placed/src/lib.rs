fn tens(x: i32) -> i32 {
    x * 10
}

fn inner(x: i32) -> i32 {
    x + 1
}

#[unsafe(no_mangle)]
pub extern "C" fn answer() -> i32 {
    tens(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn guarded() -> i32 {
    std::panic::catch_unwind(|| inner(1)).unwrap_or(-1)
}
