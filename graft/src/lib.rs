use cranelift_codegen::binemit::Reloc;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::isa::{self, OwnedTargetIsa};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::{Context, FinalizedRelocTarget};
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
