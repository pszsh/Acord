use std::collections::HashMap;
use std::path::Path;

use cranelift_codegen::FinalizedMachReloc;
use cranelift_codegen::ir::Function;
use cranelift_codegen::isa::TargetIsa;
use cranelift_module::{FuncId, Module, ModuleReloc};
use serde::{Deserialize, Serialize};

use clif_module::{Frame, Frames};

pub const KEPT_FOR_RUNS: u64 = 16;

type Key = [u8; 32];

#[derive(Serialize, Deserialize)]
struct Machine {
    code: Vec<u8>,
    alignment: u64,
    relocs: Vec<FinalizedMachReloc>,
    frame: Option<Frame>,
    last_run: u64,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    identity: Key,
    run: u64,
    machines: Vec<(Key, Machine)>,
}

pub struct MachineCode {
    identity: Key,
    run: u64,
    machines: HashMap<Key, Machine>,
    compiled: usize,
    reused: usize,
}

pub fn identity(program: &[u8], isa: &dyn TargetIsa) -> Key {
    let mut hasher = blake3::Hasher::new();
    hasher.update(program);
    hasher.update(isa.triple().to_string().as_bytes());
    hasher.update(isa.flags().to_string().as_bytes());
    for flag in isa.isa_flags() {
        hasher.update(flag.to_string().as_bytes());
    }
    hasher.finalize().into()
}

fn key_of(func: &Function) -> Key {
    let namespaces: Vec<u32> = func.params.user_named_funcs().values().map(|name| name.namespace).collect();
    let mut hasher = blake3::Hasher::new();
    hasher.update(&postcard::to_stdvec(&func.stencil).expect("a Cranelift function serializes"));
    hasher.update(&postcard::to_stdvec(&namespaces).expect("a list of namespaces serializes"));
    hasher.finalize().into()
}

impl MachineCode {
    pub fn empty(identity: Key) -> MachineCode {
        MachineCode { identity, run: 0, machines: HashMap::new(), compiled: 0, reused: 0 }
    }

    pub fn read(path: &Path, identity: Key) -> Result<MachineCode, String> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(MachineCode::empty(identity)),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let (made_by, _) = postcard::take_from_bytes::<Key>(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        if made_by != identity {
            return Ok(MachineCode::empty(identity));
        }
        let stored: Stored = postcard::from_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(MachineCode { identity, run: stored.run + 1, machines: stored.machines.into_iter().collect(), compiled: 0, reused: 0 })
    }

    pub fn write(self, path: &Path) -> Result<(), String> {
        let run = self.run;
        let machines = self.machines.into_iter().filter(|(_, machine)| run - machine.last_run < KEPT_FOR_RUNS).collect();
        let bytes = postcard::to_stdvec(&Stored { identity: self.identity, run, machines }).map_err(|e| format!("{}: {e}", path.display()))?;
        let next = path.with_extension("next");
        std::fs::write(&next, bytes).map_err(|e| format!("{}: {e}", next.display()))?;
        std::fs::rename(&next, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn compiled(&self) -> usize {
        self.compiled
    }

    pub fn reused(&self) -> usize {
        self.reused
    }

    pub fn define<M: Module + ?Sized>(&mut self, module: &mut M, id: FuncId, func: Function, frames: &mut Frames) -> Result<(), String> {
        let key = key_of(&func);
        if let Some(machine) = self.machines.get_mut(&key) {
            machine.last_run = self.run;
            let relocs: Vec<ModuleReloc> = machine.relocs.iter().map(|reloc| ModuleReloc::from_mach_reloc(reloc, &func, id)).collect();
            module.define_function_bytes(id, machine.alignment, &machine.code, &relocs).map_err(|e| e.to_string())?;
            if let Some(frame) = &machine.frame {
                frames.add(id, frame.clone());
            }
            self.reused += 1;
            return Ok(());
        }
        let mut context = module.make_context();
        context.func = func;
        module.define_function(id, &mut context).map_err(|e| e.to_string())?;
        let code = context.compiled_code().ok_or("a defined function holds its compiled code")?;
        let frame = Frame::of(code, module.isa())?;
        if let Some(frame) = &frame {
            frames.add(id, frame.clone());
        }
        let machine = Machine { code: code.code_buffer().to_vec(), alignment: code.buffer.alignment as u64, relocs: code.buffer.relocs().to_vec(), frame, last_run: self.run };
        self.machines.insert(key, machine);
        self.compiled += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use cranelift_codegen::ir::{AbiParam, types};
    use cranelift_jit::{JITBuilder, JITModule};
    use cranelift_module::{Linkage, Module, default_libcall_names};

    use super::{Frames, MachineCode, identity};

    fn ran(path: &Path, returned: i64, spare_first: bool) -> (usize, usize, i64) {
        let isa = crate::adoption::isa().expect("the host ISA builds");
        let mut machine = MachineCode::read(path, identity(b"one program", &*isa)).expect("the cache reads");
        let mut module = JITModule::new(JITBuilder::with_isa(isa, default_libcall_names()));
        let mut signature = module.make_signature();
        signature.returns.push(AbiParam::new(types::I64));
        if spare_first {
            module.declare_anonymous_function(&signature).expect("the spare function declares");
        }
        let callee = module.declare_anonymous_function(&signature).expect("the callee declares");
        let caller = module.declare_function("caller", Linkage::Export, &signature).expect("the caller declares");
        let text = format!(
            "function u0:{caller}() -> i64 {{\n    fn0 = colocated u0:{callee}() -> i64\n\nblock0:\n    v0 = call fn0()\n    return v0\n}}\n\nfunction u0:{callee}() -> i64 {{\nblock0:\n    v0 = iconst.i64 {returned}\n    return v0\n}}\n",
            caller = caller.as_u32(),
            callee = callee.as_u32(),
        );
        let funcs = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses");
        let mut frames = Frames::default();
        for (id, func) in [caller, callee].into_iter().zip(funcs) {
            machine.define(&mut module, id, func, &mut frames).expect("the function defines");
        }
        module.finalize_definitions().expect("the module finalizes");
        let called: extern "C" fn() -> i64 = unsafe { std::mem::transmute(module.get_finalized_function(caller)) };
        let result = (machine.compiled(), machine.reused(), called());
        machine.write(path).expect("the cache writes");
        result
    }

    #[test]
    fn a_body_compiled_once_is_reused_under_new_numbers_and_compiled_again_once_it_changes() {
        let dir = std::env::temp_dir().join("sapling-machine-code");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch directory is made");
        let path = dir.join("plot.machine");
        let is = |got: (usize, usize, i64), wanted: (usize, usize, i64), what: &str| match got == wanted {
            true => Ok(()),
            false => Err(format!("{what}: got {got:?}, wanted {wanted:?} as (compiled, reused, returned)")),
        };
        is(ran(&path, 7, false), (2, 0, 7), "the first run").expect("a first run compiles both functions");
        is(ran(&path, 7, true), (0, 2, 7), "a run with every function renumbered").expect("both bodies are reused and the call reaches the callee under its new number");
        is(ran(&path, 8, true), (1, 1, 8), "a run with the callee changed").expect("only the changed callee compiles again, and the caller calls the new one");
        std::fs::remove_dir_all(&dir).ok();
    }
}
