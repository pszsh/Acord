use acord_compile::decompose_library;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

const PROG_A: &str = r#"
fn work(n) {
    let s = 0
    let i = 0
    while (i < n) {
        s = s + i * 2
        i = i + 1
    }
    return s
}
work(100)
"#;

const PROG_B: &str = r#"
fn work(n) {
    let s = 0
    let i = 0
    while (i < n) {
        s = s + i * 3
        i = i + 1
    }
    return s
}
work(100)
"#;

fn write_lib(dir: &Path, program: &str) {
    let code = decompose_library(program).expect("decompose").code;
    std::fs::write(dir.join("src").join("lib.rs"), code).unwrap();
}

fn build(dir: &Path, release: bool) -> f64 {
    let mut cmd = Command::new("cargo");
    cmd.arg("build").arg("--quiet");
    if release {
        cmd.arg("--release");
    }
    let t = Instant::now();
    let status = cmd.current_dir(dir).status().unwrap();
    let dt = t.elapsed().as_secs_f64() * 1000.0;
    assert!(status.success(), "build failed");
    dt
}

fn main() {
    let dir = std::env::temp_dir().join(format!("acord-latency-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"lat\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[profile.release]\nopt-level = 3\n",
    )
    .unwrap();

    println!("compilercache single-crate cdylib, one-definition edit\n");

    for &release in &[false, true] {
        let label = if release { "release (opt-3)" } else { "debug (opt-0)" };
        write_lib(&dir, PROG_A);
        let cold = build(&dir, release);
        let warm = build(&dir, release);
        write_lib(&dir, PROG_B);
        let incr = build(&dir, release);
        println!("{label:<16}  cold {cold:>8.0} ms   no-op {warm:>7.0} ms   1-def edit {incr:>8.0} ms");
    }

    let _ = std::fs::remove_dir_all(&dir);
}
