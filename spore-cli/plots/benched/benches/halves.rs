fn main() {
    let asked = std::env::args().any(|arg| arg == "--bench");
    let restored = measure::doubled(benched::half(std::hint::black_box(8))) == 8;
    let optimized = !cfg!(debug_assertions);
    std::process::exit(!(asked && restored && optimized) as i32);
}
