```rust
use std::path::{Path, PathBuf};
use std::process::Command;

fn assembly(functions: &[Compiled]) -> Result<String, String> {
    let mut text = String::from(".section .text\n.option norelax\n");
    for function in functions {
        let mut patches: Vec<(usize, usize, String)> = Vec::new();
        for reloc in &function.relocations {
            let at = reloc.offset as usize;
            let (target, addend) = (&reloc.target, reloc.addend);
            match reloc.kind {
                Reloc::RiscvCallPlt => patches.push((at, 8, format!("call {target}"))),
                Reloc::Abs4 => patches.push((at, 4, format!(".word {target}+{addend}"))),
                kind => return Err(format!("{}: no assembly for {kind:?}", function.name)),
            }
        }
        patches.sort();
        text.push_str(&format!(".globl {0}\n.balign 4\n{0}:\n", function.name));
        let mut at = 0;
        let end = (function.code.len(), 0, String::new());
        for (offset, size, patch) in patches.into_iter().chain([end]) {
            for chunk in function.code[at..offset].chunks(16) {
                let bytes: Vec<String> = chunk.iter().map(|b| format!("0x{b:02x}")).collect();
                text.push_str(&format!(".byte {}\n", bytes.join(",")));
            }
            text.push_str(&patch);
            text.push('\n');
            at = offset + size;
        }
    }
    Ok(text)
}

const RISCV32_GCC_VERSION: &str = "esp-15.2.0_20251204";

fn riscv32_gcc() -> PathBuf {
    let gcc = Path::new(&std::env::var("HOME").expect("HOME"))
        .join(".espressif/tools/riscv32-esp-elf")
        .join(RISCV32_GCC_VERSION)
        .join("riscv32-esp-elf/bin/riscv32-esp-elf-gcc");
    assert!(gcc.is_file(), "{} is not installed (ESP-IDF 6.0's riscv32-esp-elf)", gcc.display());
    gcc
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/rv32")
}

fn uart_after_running(clif: &str, driver: &str, label: &str) -> Result<String, String> {
    let functions = compile(clif, Board::Esp32C3)?;
    let work = std::env::temp_dir().join(format!("graft-{}-{label}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let code = work.join("code.S");
    let elf = work.join("test.elf");
    std::fs::write(&code, assembly(&functions)?).map_err(|e| format!("{}: {e}", code.display()))?;
    let linked = Command::new(riscv32_gcc())
        .args(["-march=rv32imc", "-mabi=ilp32", "-O2", "-nostdlib", "-T"])
        .arg(fixtures().join("link.ld"))
        .arg(fixtures().join("start.S"))
        .arg(&code)
        .arg(fixtures().join(driver))
        .args(["-lgcc", "-o"])
        .arg(&elf)
        .output()
        .unwrap_or_else(|e| panic!("riscv32-esp-elf-gcc: {e}"));
    if !linked.status.success() {
        return Err(format!("link: {}", String::from_utf8_lossy(&linked.stderr)));
    }
    let run = Command::new("qemu-system-riscv32")
        .args(["-M", "virt", "-bios", "none", "-nographic", "-cpu"])
        .arg("rv32,a=false,f=false,d=false,c=true,zawrs=false,zfa=false,zaamo=false,zalrsc=false")
        .arg("-kernel")
        .arg(&elf)
        .output()
        .unwrap_or_else(|e| panic!("qemu-system-riscv32: {e}"));
    std::fs::remove_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let uart = String::from_utf8_lossy(&run.stdout).into_owned();
    match run.status.code() {
        Some(0) => Ok(uart),
        code => Err(format!("exit {code:?}:\n{uart}")),
    }
}

fn suite_mismatches(clif: &str, driver: &str, none: &str) -> Result<(), String> {
    let uart = uart_after_running(clif, driver, driver.trim_end_matches(".c"))?;
    match uart.trim_end() {
        found if found == none => Ok(()),
        other => Err(format!("expected exactly \"{none}\", got:\n{other}")),
    }
}

fn i32_suite_mismatches(clif: &str) -> Result<(), String> {
    suite_mismatches(clif, "i32.c", "mismatches 00000000")
}

fn i64_suite_mismatches(clif: &str) -> Result<(), String> {
    suite_mismatches(clif, "i64.c", "mismatches 0000000000000000")
}

fn suite(name: &str) -> String {
    let path = fixtures().join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn i32_suite() -> String {
    suite("i32.clif")
}

fn suite_holds(name: &str, function: &str) -> bool {
    suite(name).contains(function)
}

fn with_a_logical_shift(name: &str, function: &str) -> String {
    suite(name).replace(function, &function.replace("sshr v0", "ushr v0"))
}
```

seed compile {
    let c_sshr = "function %c_sshr(i32, i32) -> i32 {\nblock0(v0: i32, v1: i32):\n    v2 = sshr v0, v1"
    make i32_suite_mismatches(i32_suite())
    make suite_holds("i32.clif", c_sshr)
    break i32_suite_mismatches(with_a_logical_shift("i32.clif", c_sshr))
}

seed compile {
    let d_sshr = "function %d_sshr(i64, i64) -> i64 {\nblock0(v0: i64, v1: i64):\n    v2 = sshr v0, v1"
    make i64_suite_mismatches(suite("i64.clif"))
    make suite_holds("i64.clif", d_sshr)
    break i64_suite_mismatches(with_a_logical_shift("i64.clif", d_sshr))
}
