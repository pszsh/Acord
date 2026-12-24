use std::collections::BTreeMap;
use std::sync::Mutex;

#[repr(C)]
pub struct Descriptor {
    pub thunk: usize,
    pub key: usize,
    pub offset: usize,
}

static TEMPLATES: Mutex<BTreeMap<usize, &'static [u8]>> = Mutex::new(BTreeMap::new());

unsafe extern "C" {
    fn pthread_key_create(key: *mut usize, destructor: Option<unsafe extern "C" fn(*mut u8)>) -> i32;
    fn pthread_setspecific(key: usize, value: *const u8) -> i32;
}

pub fn keyed(template: Vec<u8>) -> Result<usize, String> {
    let mut key = 0;
    if unsafe { pthread_key_create(&mut key, None) } != 0 {
        return Err("no thread-local key is left for the placed code's thread-locals".to_string());
    }
    let template: &'static [u8] = Box::leak(template.into_boxed_slice());
    TEMPLATES.lock().expect("the thread-local templates are never poisoned").insert(key, template);
    Ok(key)
}

unsafe extern "C" fn allocated(descriptor: *const Descriptor) -> *mut u8 {
    let descriptor = unsafe { &*descriptor };
    let template = TEMPLATES.lock().expect("the thread-local templates are never poisoned")[&descriptor.key];
    let block: &'static mut [u8] = Box::leak(template.to_vec().into_boxed_slice());
    unsafe { pthread_setspecific(descriptor.key, block.as_ptr()) };
    unsafe { block.as_mut_ptr().add(descriptor.offset) }
}

#[unsafe(naked)]
pub unsafe extern "C" fn thunk() {
    core::arch::naked_asm!(
        "ldr x16, [x0, #8]",
        "mrs x17, TPIDRRO_EL0",
        "and x17, x17, #-8",
        "ldr x17, [x17, x16, lsl #3]",
        "cbz x17, 2f",
        "ldr x16, [x0, #16]",
        "add x0, x17, x16",
        "ret",
        "2:",
        "stp x29, x30, [sp, #-16]!",
        "mov x29, sp",
        "stp x1, x2, [sp, #-16]!",
        "stp x3, x4, [sp, #-16]!",
        "stp x5, x6, [sp, #-16]!",
        "stp x7, x8, [sp, #-16]!",
        "stp x9, x10, [sp, #-16]!",
        "stp x11, x12, [sp, #-16]!",
        "stp x13, x14, [sp, #-16]!",
        "stp x15, x16, [sp, #-16]!",
        "stp x17, x0, [sp, #-16]!",
        "stp q0, q1, [sp, #-32]!",
        "stp q2, q3, [sp, #-32]!",
        "stp q4, q5, [sp, #-32]!",
        "stp q6, q7, [sp, #-32]!",
        "bl {allocated}",
        "ldp q6, q7, [sp], #32",
        "ldp q4, q5, [sp], #32",
        "ldp q2, q3, [sp], #32",
        "ldp q0, q1, [sp], #32",
        "ldr x17, [sp], #16",
        "ldp x15, x16, [sp], #16",
        "ldp x13, x14, [sp], #16",
        "ldp x11, x12, [sp], #16",
        "ldp x9, x10, [sp], #16",
        "ldp x7, x8, [sp], #16",
        "ldp x5, x6, [sp], #16",
        "ldp x3, x4, [sp], #16",
        "ldp x1, x2, [sp], #16",
        "ldp x29, x30, [sp], #16",
        "ret",
        allocated = sym allocated,
    )
}
