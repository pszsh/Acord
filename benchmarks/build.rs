use std::path::{Path, PathBuf};
use std::process::Command;

fn llvm_major() -> String {
    let rustc = std::env::var("RUSTC").expect("cargo names the rustc it builds with");
    let out = Command::new(rustc).arg("-vV").output().expect("rustc reports its version");
    let report = String::from_utf8_lossy(&out.stdout).into_owned();
    let version = report
        .lines()
        .find_map(|line| line.strip_prefix("LLVM version: "))
        .unwrap_or_else(|| panic!("rustc names its LLVM version: {report}"));
    version.split('.').next().expect("a version has a major number").to_string()
}

fn clang_on(major: &str) -> PathBuf {
    let candidates = [
        PathBuf::from(format!("/opt/homebrew/opt/llvm@{major}/bin/clang")),
        PathBuf::from(format!("/usr/local/opt/llvm@{major}/bin/clang")),
        PathBuf::from(format!("/opt/local/bin/clang-mp-{major}")),
    ];
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("the dav1d programs need a clang on LLVM {major}, the LLVM rustc uses, and none is installed"))
}

fn main() {
    let programs = Path::new("dav1d");
    println!("cargo::rerun-if-changed={}", programs.display());
    let mut build = cc::Build::new();
    build.compiler(clang_on(&llvm_major())).define("ACORD_LIBRARY", None).warnings(false);
    let mut entries: Vec<_> = std::fs::read_dir(programs)
        .expect("the dav1d programs are listed")
        .map(|entry| entry.expect("a directory entry reads").path())
        .collect();
    entries.sort();
    for entry in entries {
        let source = if entry.is_dir() {
            let name = entry.file_name().expect("a program directory has a name").to_string_lossy().into_owned();
            entry.join(format!("{name}.c"))
        } else if entry.extension().is_some_and(|extension| extension == "c") {
            entry
        } else {
            continue;
        };
        println!("cargo::rerun-if-changed={}", source.display());
        build.file(source);
    }
    build.compile("dav1d_programs");
}
