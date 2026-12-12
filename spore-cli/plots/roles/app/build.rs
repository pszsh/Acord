fn main() {
    println!("cargo:rustc-env=FROM_BUILD={}", shared::takes(middle::make()));
}
