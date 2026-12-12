#[cfg(target_arch = "aarch64")]
pub fn largest(a: f64, b: f64) -> f64 {
    use std::arch::aarch64::{vld1q_f64, vmaxnmvq_f64};
    let pair = [a, b];
    unsafe { vmaxnmvq_f64(vld1q_f64(pair.as_ptr())) }
}
