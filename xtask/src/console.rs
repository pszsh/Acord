//! a Windows console that keeps printing when someone clicks in it

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;

    const STANDARD_INPUT: u32 = -10i32 as u32;
    const QUICK_EDIT: u32 = 0x40;
    const EXTENDED_FLAGS: u32 = 0x80;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
    }

    pub struct Unpaused {
        console: *mut c_void,
        before: u32,
    }

    impl Unpaused {
        pub fn new() -> Option<Unpaused> {
            let mut before = 0;
            // SAFETY: a handle Windows gave this process, and a mode it writes to.
            unsafe {
                let console = GetStdHandle(STANDARD_INPUT);
                let is_console = GetConsoleMode(console, &mut before) != 0;
                (is_console && SetConsoleMode(console, before & !QUICK_EDIT | EXTENDED_FLAGS) != 0).then_some(Unpaused { console, before })
            }
        }
    }

    impl Drop for Unpaused {
        fn drop(&mut self) {
            // SAFETY: the same handle, given back the mode it had.
            unsafe { SetConsoleMode(self.console, self.before | EXTENDED_FLAGS) };
        }
    }
}

#[cfg(windows)]
pub use windows::Unpaused;

#[cfg(not(windows))]
pub struct Unpaused;

#[cfg(not(windows))]
impl Unpaused {
    pub fn new() -> Option<Unpaused> {
        None
    }
}
