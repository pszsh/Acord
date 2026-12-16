use std::ffi::c_void;

const PAGE: usize = 0x4000;
const STEP: usize = 1 << 20;
pub const REACH: usize = 128 << 20;
const VM_FLAGS_FIXED: i32 = 0;
const VM_PROT_READ: i32 = 1;
const VM_PROT_WRITE: i32 = 2;
const VM_PROT_EXECUTE: i32 = 4;
const VM_PROT_COPY: i32 = 0x10;
const PROT_READ: i32 = 1;
const PROT_EXEC: i32 = 4;

unsafe extern "C" {
    static mach_task_self_: u32;
    fn mach_vm_allocate(task: u32, address: *mut u64, size: u64, flags: i32) -> i32;
    fn mach_vm_protect(task: u32, address: u64, size: u64, set_maximum: i32, protection: i32) -> i32;
    fn mach_vm_deallocate(task: u32, address: u64, size: u64) -> i32;
    fn task_threads(task: u32, threads: *mut *mut u32, count: *mut u32) -> i32;
    fn thread_suspend(thread: u32) -> i32;
    fn thread_resume(thread: u32) -> i32;
    fn mach_thread_self() -> u32;
    fn mach_port_deallocate(task: u32, port: u32) -> i32;
    fn sys_icache_invalidate(start: *mut c_void, length: usize);
    fn mprotect(address: *mut c_void, length: usize, protection: i32) -> i32;
}

fn task() -> u32 {
    unsafe { mach_task_self_ }
}

pub fn page_rounded(size: usize) -> usize {
    size.div_ceil(PAGE) * PAGE
}

pub struct Region {
    pub base: usize,
}

fn allocated_at(address: usize, size: usize) -> bool {
    let mut at = address as u64;
    unsafe { mach_vm_allocate(task(), &mut at, size as u64, VM_FLAGS_FIXED) == 0 }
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
                _ => Err(format!("the patch's memory could not be protected: {}", std::io::Error::last_os_error())),
            },
        };
        sealed(self.base, code, PROT_READ | PROT_EXEC)?;
        unsafe { sys_icache_invalidate(self.base as *mut c_void, code) };
        sealed(self.base + code, constant - code, PROT_READ)
    }
}

struct Suspended {
    threads: *mut u32,
    count: u32,
    me: u32,
}

impl Suspended {
    fn all_but_this() -> Result<Suspended, String> {
        let mut threads = std::ptr::null_mut();
        let mut count = 0;
        if unsafe { task_threads(task(), &mut threads, &mut count) } != 0 {
            return Err("the process's threads could not be listed".to_string());
        }
        let suspended = Suspended { threads, count, me: unsafe { mach_thread_self() } };
        for thread in suspended.list().iter().filter(|t| **t != suspended.me) {
            unsafe { thread_suspend(*thread) };
        }
        Ok(suspended)
    }

    fn list(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.threads, self.count as usize) }
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        for thread in self.list() {
            if *thread != self.me {
                unsafe { thread_resume(*thread) };
            }
            unsafe { mach_port_deallocate(task(), *thread) };
        }
        unsafe {
            mach_port_deallocate(task(), self.me);
            mach_vm_deallocate(task(), self.threads as u64, (self.count as usize * size_of::<u32>()) as u64);
        }
    }
}

#[derive(Clone, Copy)]
enum Refused {
    Writable(usize),
    Executable(usize),
}

fn instruction_written(at: usize, instruction: u32) -> Result<(), Refused> {
    let page = at & !(PAGE - 1);
    if unsafe { mach_vm_protect(task(), page as u64, PAGE as u64, 0, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY) } != 0 {
        return Err(Refused::Writable(at));
    }
    unsafe { (at as *mut u32).write_volatile(instruction) };
    let restored = unsafe { mach_vm_protect(task(), page as u64, PAGE as u64, 0, VM_PROT_READ | VM_PROT_EXECUTE) };
    unsafe { sys_icache_invalidate(at as *mut c_void, 4) };
    match restored {
        0 => Ok(()),
        _ => Err(Refused::Executable(at)),
    }
}

pub fn instructions_written(writes: &[(usize, u32)]) -> Result<(), String> {
    let suspended = Suspended::all_but_this()?;
    let written = writes.iter().try_for_each(|(at, instruction)| instruction_written(*at, *instruction));
    drop(suspended);
    written.map_err(|refused| match refused {
        Refused::Writable(at) => format!("the code at {at:#x} could not be made writable"),
        Refused::Executable(at) => format!("the code at {at:#x} could not be made executable again"),
    })
}
