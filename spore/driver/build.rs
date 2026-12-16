fn main() {
    let rustc = std::env::var("RUSTC").expect("cargo names the compiler");
    let printed = std::process::Command::new(rustc).args(["--print", "sysroot"]).output().expect("the compiler runs");
    let sysroot = String::from_utf8(printed.stdout).expect("the sysroot path is UTF-8");
    let lib = std::path::Path::new(sysroot.trim()).join("lib");
    println!("cargo::rustc-link-search=native={}", lib.display());
    println!("cargo::rustc-link-arg=-Wl,-rpath,{}", lib.display());
}
