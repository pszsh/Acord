use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cranelift_codegen::settings::{self, Configurable};
use cranelift_module::Module;

const PERSONALITY: &str = "rust_eh_personality";
const ABORTING_RUNTIME: &str = "panic_abort-";

pub struct Adoption {
    addresses: HashMap<String, usize>,
    _frames: clif_module::Registered,
    _module: cranelift_jit::JITModule,
    _native: Option<crate::native::NativeLibrary>,
}

unsafe impl Send for Adoption {}
unsafe impl Sync for Adoption {}

impl acord_compile::Symbols for Adoption {
    fn address(&self, name: &str) -> Option<*const u8> {
        self.addresses.get(name).map(|&at| at as *const u8)
    }
}

fn prelude_of(crate_name: &str) -> Vec<(String, &'static str)> {
    crate::reach::PRELUDE_EXPORTS.iter().map(|&export| (crate::reach::exported_for(crate_name, export), export)).collect()
}

#[cfg(unix)]
fn this_program() -> Result<libloading::Library, String> {
    Ok(libloading::os::unix::Library::this().into())
}

#[cfg(windows)]
fn this_program() -> Result<libloading::Library, String> {
    libloading::os::windows::Library::this().map(Into::into).map_err(|e| e.to_string())
}

pub fn isa() -> Result<cranelift_codegen::isa::OwnedTargetIsa, String> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").map_err(|e| e.to_string())?;
    flags.set("enable_llvm_abi_extensions", "true").map_err(|e| e.to_string())?;
    flags.set("preserve_frame_pointers", "true").map_err(|e| e.to_string())?;
    cranelift_native::builder().map_err(|e| e.to_string())?.finish(settings::Flags::new(flags)).map_err(|e| e.to_string())
}

pub fn machine_code(isa: &dyn cranelift_codegen::isa::TargetIsa, path: &Path) -> Result<crate::machine::MachineCode, String> {
    let program = std::env::current_exe().map_err(|e| format!("sapling could not find its own program: {e}"))?;
    let bytes = std::fs::read(&program).map_err(|e| format!("{}: {e}", program.display()))?;
    crate::machine::MachineCode::read(path, crate::machine::identity(&bytes, isa))
}

#[allow(clippy::too_many_arguments)]
pub fn adopted(
    units: &[PathBuf],
    native: &crate::building::Native,
    built_into: &Path,
    standard_library: &Path,
    wrappers: &[String],
    crate_name: &str,
    isa: cranelift_codegen::isa::OwnedTargetIsa,
    machine: &mut crate::machine::MachineCode,
) -> Result<Adoption, String> {
    let prelude = prelude_of(crate_name);
    let mut paths: Vec<PathBuf> = units.to_vec();
    let standard = std::fs::read_dir(standard_library).map_err(|e| format!("{}: {e}", standard_library.display()))?;
    paths.extend(
        standard
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(ABORTING_RUNTIME))),
    );
    let (compiled, assembled) = clif_module::read_kept(&paths)?;
    let roots: Vec<&str> = wrappers.iter().map(String::as_str).chain(prelude.iter().map(|(exported, _)| exported.as_str())).chain([PERSONALITY]).collect();

    let mut builder = cranelift_jit::JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    let arena = cranelift_jit::ArenaMemoryProvider::new_with_size(acord_compile::WITHIN_PAGE_REACH).map_err(|e| format!("could not reserve {} bytes for the adoption: {e}", acord_compile::WITHIN_PAGE_REACH))?;
    builder.memory_provider(Box::new(arena));
    builder.symbol(clif_module::THREAD_LOCAL, clif_module::thread_local_copy as *const u8);
    let natively: std::sync::Arc<std::sync::Mutex<HashMap<String, usize>>> = Default::default();
    let looked_up = natively.clone();
    builder.symbol_lookup_fn(Box::new(move |name| looked_up.lock().ok()?.get(name).map(|&at| at as *const u8)));
    let mut module = cranelift_jit::JITModule::new(builder);

    let adopted = clif_module::adopt(compiled, &assembled, &roots, &mut module)?;
    let needed: Vec<String> = adopted.imported.iter().filter(|name| name.as_str() != clif_module::THREAD_LOCAL).cloned().collect();
    let native = crate::native::loaded(native, built_into, &needed)?;
    if let Some(native) = &native {
        natively.lock().map_err(|_| "the native table was poisoned".to_string())?.extend(native.addresses.clone());
    }
    let found = natively.lock().map_err(|_| "the native table was poisoned".to_string())?.clone();
    let process = this_program()?;
    let missing: Vec<&str> = adopted
        .imported
        .iter()
        .map(String::as_str)
        .filter(|&name| name != clif_module::THREAD_LOCAL && !found.contains_key(name) && unsafe { process.get::<*const u8>(name.as_bytes()) }.is_err())
        .collect();
    if !missing.is_empty() {
        return Err(format!("the tested code calls {}, which this program does not have", missing.join(", ")));
    }
    let mut frames = clif_module::Frames::default();
    for (id, body) in adopted.bodies {
        machine.define(&mut module, id, body.func, &mut frames).map_err(|e| format!("{}: {e}", adopted.names.get(&id).map(String::as_str).unwrap_or("an adopted function")))?;
    }
    module.finalize_definitions().map_err(|e| e.to_string())?;
    let personality = module.get_finalized_function(adopted.exported[PERSONALITY]);
    let registered = unsafe { frames.register(module.isa(), personality, |id| module.get_finalized_function(id)) }?;
    let mut addresses: HashMap<String, usize> = adopted.exported.iter().map(|(name, &id)| (name.clone(), module.get_finalized_function(id) as usize)).collect();
    for (exported, asked_as) in &prelude {
        if let Some(&at) = addresses.get(exported) {
            addresses.insert(asked_as.to_string(), at);
        }
    }    Ok(Adoption { addresses, _frames: registered, _module: module, _native: native })
}
