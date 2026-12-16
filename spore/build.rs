fn main() {
    println!("cargo::rustc-env=SPORE_HOST={}", std::env::var("TARGET").expect("cargo names the target"));
}
