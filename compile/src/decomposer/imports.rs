use std::collections::HashMap;

use cranelift_codegen::ir::pcc::Fact;
use cranelift_codegen::ir::{ExtFuncData, ExternalName, FuncRef, Function, GlobalValue, UserExternalName};
use cranelift_jit::JITModule;
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module, ModuleError};

pub struct Imports<'m> {
    module: &'m mut JITModule,
    refs: HashMap<FuncId, FuncRef>,
    returning: HashMap<(FuncId, Fact), FuncRef>,
    cells: HashMap<DataId, GlobalValue>,
}

impl<'m> Imports<'m> {
    pub fn new(module: &'m mut JITModule) -> Self {
        Imports { module, refs: HashMap::new(), returning: HashMap::new(), cells: HashMap::new() }
    }

    pub fn constant(&mut self, func: &mut Function, handle: i64) -> Result<GlobalValue, String> {
        let id = declare_cell(self.module, handle)?;
        if let Some(&gv) = self.cells.get(&id) {
            return Ok(gv);
        }
        let gv = self.module.declare_data_in_func(id, func);
        self.cells.insert(id, gv);
        Ok(gv)
    }
}

fn declare_cell(module: &mut JITModule, handle: i64) -> Result<DataId, String> {
    let name = format!("acord_const_{:x}", handle as u64);
    let id = module.declare_data(&name, Linkage::Local, false, false).map_err(|e| e.to_string())?;
    let mut cell = DataDescription::new();
    cell.define(Box::new(handle.to_le_bytes()));
    match module.define_data(id, &cell) {
        Ok(()) | Err(ModuleError::DuplicateDefinition(_)) => Ok(id),
        Err(e) => Err(e.to_string()),
    }
}

fn declare_text(module: &mut JITModule, bytes: &[u8]) -> Result<DataId, String> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let name = format!("acord_text_{:x}_{}", hasher.finish(), bytes.len());
    let id = module.declare_data(&name, Linkage::Local, false, false).map_err(|e| e.to_string())?;
    let mut text = DataDescription::new();
    text.define(bytes.to_vec().into_boxed_slice());
    match module.define_data(id, &text) {
        Ok(()) | Err(ModuleError::DuplicateDefinition(_)) => Ok(id),
        Err(e) => Err(e.to_string()),
    }
}

impl Imports<'_> {
    pub fn text(&mut self, func: &mut Function, bytes: &[u8]) -> Result<GlobalValue, String> {
        let id = declare_text(self.module, bytes)?;
        if let Some(&gv) = self.cells.get(&id) {
            return Ok(gv);
        }
        let gv = self.module.declare_data_in_func(id, func);
        self.cells.insert(id, gv);
        Ok(gv)
    }
}

pub fn constant_cell(module: &mut JITModule, func: &mut Function, handle: i64) -> Result<GlobalValue, String> {
    let id = declare_cell(module, handle)?;
    Ok(module.declare_data_in_func(id, func))
}

impl Imports<'_> {

    pub fn declare_dynamic(&mut self, name: &str, nparams: usize) -> Result<FuncId, String> {
        let sig = super::dynlower::dyn_signature(self.module, nparams);
        self.module.declare_function(name, Linkage::Export, &sig).map_err(|e| e.to_string())
    }

    pub fn get(&mut self, func: &mut Function, id: FuncId) -> FuncRef {
        if let Some(&imported) = self.refs.get(&id) {
            return imported;
        }
        let imported = self.module.declare_func_in_func(id, func);
        self.refs.insert(id, imported);
        imported
    }

    pub fn get_returning(&mut self, func: &mut Function, id: FuncId, fact: Fact) -> FuncRef {
        if let Some(&imported) = self.returning.get(&(id, fact.clone())) {
            return imported;
        }
        let declared = self.module.declarations().get_function_decl(id);
        let mut signature = declared.signature.clone();
        signature.returns[0].fact = Some(fact.clone());
        let colocated = declared.linkage.is_final();
        let signature = func.import_signature(signature);
        let name = func.declare_imported_user_function(UserExternalName { namespace: 0, index: id.as_u32() });
        let imported = func.import_function(ExtFuncData { name: ExternalName::user(name), signature, colocated, patchable: false });
        self.returning.insert((id, fact), imported);
        imported
    }
}
