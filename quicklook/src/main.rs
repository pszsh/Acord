#[cfg(target_os = "macos")]
mod extension;

#[cfg(target_os = "macos")]
fn main() {
    extension::run()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("Acord's Quick Look preview is a macOS app extension");
}
