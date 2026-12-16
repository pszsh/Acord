mod apply {
    #[inline(never)]
    pub fn twice<F: Fn(i32) -> i32>(f: F) -> i32 {
        f(f(1))
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn answer() -> i32 {
    apply::twice(|x| x + 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn unrelated() -> i32 {
    0
}
