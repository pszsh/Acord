use std::collections::HashMap;

use cranelift_codegen::ir::{FuncRef, Function};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Linkage, Module};

pub struct Imports<'m> {
    module: &'m mut JITModule,
    refs: HashMap<FuncId, FuncRef>,
}

impl<'m> Imports<'m> {
    pub fn new(module: &'m mut JITModule) -> Self {
        Imports { module, refs: HashMap::new() }
    }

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
}
