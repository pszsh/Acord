use std::backtrace::Backtrace;

#[inline(never)]
fn traced(x: u64) -> String {
    std::hint::black_box(x);
    Backtrace::force_capture().to_string()
}

fn main() {
    let trace = traced(3);
    std::process::exit(trace.contains("traced") as i32);
}
