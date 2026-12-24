use std::ffi::c_void;

const PAGE: usize = 0x4000;
const STEP: usize = 1 << 20;
const REACH: usize = 128 << 20;
const VM_FLAGS_FIXED: i32 = 0;
const PROT_READ: i32 = 1;
const PROT_EXEC: i32 = 4;

unsafe extern "C" {
    static mach_task_self_: u32;
    fn mach_vm_allocate(task: u32, address: *mut u64, size: u64, flags: i32) -> i32;
    fn sys_icache_invalidate(start: *mut c_void, length: usize);
    fn mprotect(address: *mut c_void, length: usize, protection: i32) -> i32;
}

pub fn page_rounded(size: usize) -> usize {
    size.div_ceil(PAGE) * PAGE
}

pub struct Region {
    pub base: usize,
}

fn allocated_at(address: usize, size: usize) -> bool {
    let mut at = address as u64;
    unsafe { mach_vm_allocate(mach_task_self_, &mut at, size as u64, VM_FLAGS_FIXED) == 0 }
}

pub fn near(start: usize, end: usize, size: usize) -> Result<Region, String> {
    let size = page_rounded(size);
    let above = (page_rounded(end)..).step_by(STEP).take_while(|at| at + size - start <= REACH);
    let below = (1..).map(|steps| (start & !(PAGE - 1)).wrapping_sub(size + steps * STEP)).take_while(|at| end - at <= REACH);
    above
        .chain(below)
        .find(|at| allocated_at(*at, size))
        .map(|base| Region { base })
        .ok_or_else(|| format!("no free memory within 128 MiB of the image at {start:#x}"))
}

impl Region {
    pub fn sealed(&self, code: usize, constant: usize) -> Result<(), String> {
        let sealed = |at: usize, size: usize, protection: i32| match size {
            0 => Ok(()),
            _ => match unsafe { mprotect(at as *mut c_void, size, protection) } {
                0 => Ok(()),
                _ => Err(format!("the placed code's memory could not be protected: {}", std::io::Error::last_os_error())),
            },
        };
        sealed(self.base, code, PROT_READ | PROT_EXEC)?;
        unsafe { sys_icache_invalidate(self.base as *mut c_void, code) };
        sealed(self.base + code, constant - code, PROT_READ)
    }
}
