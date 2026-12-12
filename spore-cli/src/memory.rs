/// peak memory of the largest rustc measured through the fork
pub const PER_JOB: u64 = 4 << 30;

pub fn jobs() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let fit = (total() / PER_JOB).max(1) as usize;
    cores.min(fit)
}

pub fn room_for_another() -> bool {
    available() >= PER_JOB
}

#[cfg(target_os = "macos")]
fn total() -> u64 {
    sysctl::<u64>(c"hw.memsize")
}

#[cfg(target_os = "macos")]
fn available() -> u64 {
    // percent of memory the kernel counts as available
    let percent = sysctl::<u32>(c"kern.memorystatus_level") as u64;
    total() / 100 * percent
}

#[cfg(target_os = "macos")]
fn sysctl<T: Default + Copy>(name: &std::ffi::CStr) -> T {
    let mut value = T::default();
    let mut size = size_of::<T>();
    let status = unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut value).cast(), &mut size, std::ptr::null_mut(), 0) };
    assert!(status == 0 && size == size_of::<T>(), "spore reads {name:?} from sysctl");
    value
}

#[cfg(target_os = "linux")]
fn total() -> u64 {
    meminfo("MemTotal:")
}

#[cfg(target_os = "linux")]
fn available() -> u64 {
    meminfo("MemAvailable:")
}

#[cfg(target_os = "linux")]
fn meminfo(field: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/meminfo").expect("spore reads /proc/meminfo");
    let kilobytes: u64 = text
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .and_then(|rest| rest.trim().strip_suffix("kB"))
        .and_then(|number| number.trim().parse().ok())
        .unwrap_or_else(|| panic!("/proc/meminfo has no {field} in kB"));
    kilobytes * 1024
}

#[cfg(windows)]
fn status() -> windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    let read = unsafe { GlobalMemoryStatusEx(&mut status) };
    assert!(read != 0, "spore reads the machine's memory from GlobalMemoryStatusEx");
    status
}

#[cfg(windows)]
fn total() -> u64 {
    status().ullTotalPhys
}

#[cfg(windows)]
fn available() -> u64 {
    status().ullAvailPhys
}
