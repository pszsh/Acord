#[unsafe(no_mangle)]
pub extern "C" fn answer() -> i32 {
    1
}

mod down {
    #[unsafe(no_mangle)]
    pub extern "C" fn below() -> i32 {
        line!() as i32
    }
}
