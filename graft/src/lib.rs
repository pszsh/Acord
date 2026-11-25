use cranelift_codegen::binemit::Reloc;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::isa::{self, OwnedTargetIsa};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::{Context, FinalizedRelocTarget};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use target_lexicon::Triple;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Board {
    Esp32C3,
}

impl Board {
    fn triple(self) -> &'static str {
        match self {
            Board::Esp32C3 => "riscv32imc-unknown-none-elf",
        }
    }

    fn isa_settings(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Board::Esp32C3 => &[
                ("has_m", "true"),
                ("has_a", "false"),
                ("has_f", "false"),
                ("has_d", "false"),
                ("has_zca", "true"),
            ],
        }
    }

    fn isa(self) -> Result<OwnedTargetIsa, String> {
        let mut shared = settings::builder();
        shared
            .set("opt_level", "speed")
            .map_err(|e| format!("opt_level: {e}"))?;
        let triple = Triple::from_str(self.triple()).map_err(|e| format!("{}: {e}", self.triple()))?;
        let mut builder = isa::lookup(triple).map_err(|e| format!("{}: {e}", self.triple()))?;
        for (name, value) in self.isa_settings() {
            builder.set(name, value).map_err(|e| format!("{name}={value}: {e}"))?;
        }
        builder
            .finish(settings::Flags::new(shared))
            .map_err(|e| format!("{:?}: {e:?}", self))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relocation {
    pub offset: u32,
    pub kind: Reloc,
    pub target: String,
    pub addend: i64,
}

#[derive(Clone, Debug)]
pub struct Compiled {
    pub name: String,
    pub code: Vec<u8>,
    pub relocations: Vec<Relocation>,
}

pub fn compile(clif: &str, board: Board) -> Result<Vec<Compiled>, String> {
    let isa = board.isa()?;
    let functions = cranelift_reader::parse_functions(clif).map_err(|e| format!("parse: {e}"))?;
    let mut compiled = Vec::with_capacity(functions.len());
    for function in functions {
        let name = function.name.to_string().trim_start_matches('%').to_string();
        let params = function.params.clone();
        let mut context = Context::for_function(function);
        let code = context
            .compile(&*isa, &mut ControlPlane::default())
            .map_err(|e| format!("{name}: {:?}", e.inner))?;
        let mut relocations = Vec::new();
        for reloc in code.buffer.relocs() {
            let target = match &reloc.target {
                FinalizedRelocTarget::ExternalName(target) => target
                    .display(Some(&params))
                    .to_string()
                    .trim_start_matches('%')
                    .to_string(),
                FinalizedRelocTarget::Func(offset) => {
                    return Err(format!("{name}: relocation to its own offset {offset}"));
                }
            };
            relocations.push(Relocation {
                offset: reloc.offset,
                kind: reloc.kind,
                target,
                addend: reloc.addend,
            });
        }
        compiled.push(Compiled {
            name,
            code: code.code_buffer().to_vec(),
            relocations,
        });
    }
    Ok(compiled)
}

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

fn riscv32_gcc() -> PathBuf {
    let tools = Path::new(&std::env::var("HOME").expect("HOME")).join(".espressif/tools/riscv32-esp-elf");
    let version = std::fs::read_dir(&tools)
        .unwrap_or_else(|e| panic!("{}: {e}", tools.display()))
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .max()
        .unwrap_or_else(|| panic!("no riscv32-esp-elf toolchain in {}", tools.display()));
    version.join("riscv32-esp-elf/bin/riscv32-esp-elf-gcc")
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

#[sapling::seed(compile)]
fn thirty_two_bit_integer_code_for_the_c3_computes_what_gcc_computes() -> Result<(), String> {
    i32_suite_mismatches(&i32_suite())
}

#[sapling::breaks(thirty_two_bit_integer_code_for_the_c3_computes_what_gcc_computes)]
fn an_arithmetic_shift_compiled_as_a_logical_one_is_caught() -> Result<(), String> {
    let suite = i32_suite();
    let signed = "function %c_sshr(i32, i32) -> i32 {\nblock0(v0: i32, v1: i32):\n    v2 = sshr v0, v1";
    assert!(suite.contains(signed), "the suite's c_sshr changed shape");
    i32_suite_mismatches(&suite.replace(signed, &signed.replace("sshr v0", "ushr v0")))
}

#[sapling::seed(compile)]
fn sixty_four_bit_integer_code_for_the_c3_computes_what_gcc_computes_in_register_pairs() -> Result<(), String> {
    i64_suite_mismatches(&suite("i64.clif"))
}

#[sapling::breaks(sixty_four_bit_integer_code_for_the_c3_computes_what_gcc_computes_in_register_pairs)]
fn a_pair_arithmetic_shift_compiled_as_a_logical_one_is_caught() -> Result<(), String> {
    let suite = suite("i64.clif");
    let signed = "function %d_sshr(i64, i64) -> i64 {\nblock0(v0: i64, v1: i64):\n    v2 = sshr v0, v1";
    assert!(suite.contains(signed), "the suite's d_sshr changed shape");
    i64_suite_mismatches(&suite.replace(signed, &signed.replace("sshr v0", "ushr v0")))
}
