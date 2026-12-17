use std::collections::{HashMap, HashSet};
use std::path::Path;

use cranelift_codegen::Context;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::ir::Signature;
use cranelift_codegen::isa::{TargetFrontendConfig, TargetIsa};
use cranelift_module::{
    DataDescription, DataId, FuncId, FuncOrDataId, Init, Linkage, Module, ModuleDeclarations,
    ModuleReloc, ModuleRelocTarget, ModuleResult,
};
use cranelift_object::{ObjectModule, ObjectProduct};

use crate::UnwindContext;

/// A wrapper around a [Module] which adds any defined function to the [UnwindContext].
pub(crate) struct UnwindModule<T> {
    pub(crate) module: T,
    unwind_context: UnwindContext,
    referenced: HashSet<FuncId>,
    constants: clif_optimize::Constants,
    kept: Option<Kept>,
}

#[derive(Default)]
struct Kept {
    bodies: clif_module::Keeping,
    data: HashMap<DataId, DataDescription>,
    limits: HashMap<FuncId, usize>,
}

impl<T: Module> UnwindModule<T> {
    pub(crate) fn new(mut module: T, eh_personality: &str, pic_eh_frame: bool) -> Self {
        let unwind_context = UnwindContext::new(&mut module, eh_personality, pic_eh_frame);
        UnwindModule { module, unwind_context, referenced: HashSet::new(), constants: clif_optimize::Constants::default(), kept: None }
    }

    pub(crate) fn referenced(&self) -> &HashSet<FuncId> {
        &self.referenced
    }

    pub(crate) fn constants(&self) -> &clif_optimize::Constants {
        &self.constants
    }

    fn symbol(&self, target: &ModuleRelocTarget) -> Option<clif_optimize::Symbol> {
        let ModuleRelocTarget::User { namespace, index } = *target else { return None };
        let declarations = self.module.declarations();
        let linkage = match namespace {
            0 => declarations.get_function_decl(FuncId::from_u32(index)).linkage,
            1 => {
                let decl = declarations.get_data_decl(DataId::from_u32(index));
                if decl.tls {
                    return None;
                }
                decl.linkage
            }
            _ => return None,
        };
        Some(clif_optimize::Symbol { namespace, index, colocated: linkage.is_final() })
    }

    fn read_only(&self, data_id: DataId, data: &DataDescription) -> Option<clif_optimize::Constant> {
        let decl = self.module.declarations().get_data_decl(data_id);
        if decl.writable || decl.tls || !decl.linkage.is_final() {
            return None;
        }
        let bytes = match &data.init {
            Init::Bytes { contents } => contents.to_vec(),
            Init::Zeros { size } => vec![0; *size],
            Init::Uninitialized => return None,
        };
        let data_pointers = data.data_relocs.iter().map(|&(offset, gv, addend)| clif_optimize::Pointer {
            offset,
            target: self.symbol(&data.data_decls[gv]).map(|symbol| (symbol, addend)),
        });
        let function_pointers = data.function_relocs.iter().map(|&(offset, func)| clif_optimize::Pointer {
            offset,
            target: self.symbol(&data.function_decls[func]).map(|symbol| (symbol, 0)),
        });
        Some(clif_optimize::Constant { bytes, pointers: data_pointers.chain(function_pointers).collect() })
    }

    pub(crate) fn keep_definitions(&mut self) {
        self.kept = Some(Kept::default());
    }

    pub(crate) fn keeps(&self) -> bool {
        self.kept.is_some()
    }

    pub(crate) fn inline_limit(&mut self, func: FuncId, limit: usize) {
        if let Some(kept) = &mut self.kept {
            kept.limits.insert(func, limit);
        }
    }

    pub(crate) fn write_kept(&mut self, path: &Path) -> Result<(), String> {
        let Some(mut kept) = self.kept.take() else { return Ok(()) };
        let declarations = self.module.declarations();
        let functions = declarations
            .get_functions()
            .map(|(id, declared)| clif_module::CompiledFunction {
                id,
                name: declared.name.clone(),
                linkage: declared.linkage,
                signature: declared.signature.clone(),
                body: kept.bodies.stored(id),
            })
            .collect();
        let data = declarations
            .get_data_objects()
            .map(|(id, declared)| clif_module::CompiledData {
                id,
                name: declared.name.clone(),
                linkage: declared.linkage,
                writable: declared.writable,
                tls: declared.tls,
                contents: kept.data.remove(&id),
            })
            .collect();
        kept.bodies.write(&clif_module::Compiled { functions, data }, path)
    }
}

impl UnwindModule<ObjectModule> {
    pub(crate) fn finish(self) -> ObjectProduct {
        let mut product = self.module.finish();
        self.unwind_context.emit(&mut product);
        product
    }
}

#[cfg(feature = "jit")]
impl UnwindModule<cranelift_jit::JITModule> {
    pub(crate) fn finalize_definitions(mut self) -> cranelift_jit::JITModule {
        self.module.finalize_definitions().unwrap();
        unsafe { self.unwind_context.register_jit(&self.module) };
        self.module
    }
}

impl<T: Module> Module for UnwindModule<T> {
    fn isa(&self) -> &dyn TargetIsa {
        self.module.isa()
    }

    fn declarations(&self) -> &ModuleDeclarations {
        self.module.declarations()
    }

    fn get_name(&self, name: &str) -> Option<FuncOrDataId> {
        self.module.get_name(name)
    }

    fn target_config(&self) -> TargetFrontendConfig {
        self.module.target_config()
    }

    fn declare_function(
        &mut self,
        name: &str,
        linkage: Linkage,
        signature: &Signature,
    ) -> ModuleResult<FuncId> {
        self.module.declare_function(name, linkage, signature)
    }

    fn declare_anonymous_function(&mut self, signature: &Signature) -> ModuleResult<FuncId> {
        self.module.declare_anonymous_function(signature)
    }

    fn declare_data(
        &mut self,
        name: &str,
        linkage: Linkage,
        writable: bool,
        tls: bool,
    ) -> ModuleResult<DataId> {
        self.module.declare_data(name, linkage, writable, tls)
    }

    fn declare_anonymous_data(&mut self, writable: bool, tls: bool) -> ModuleResult<DataId> {
        self.module.declare_anonymous_data(writable, tls)
    }

    fn define_function_with_control_plane(
        &mut self,
        func: FuncId,
        ctx: &mut Context,
        ctrl_plane: &mut ControlPlane,
    ) -> ModuleResult<()> {
        if let Some(kept) = &mut self.kept {
            let limit = kept.limits.get(&func).copied().unwrap_or(clif_optimize::CALLEE_LIMIT);
            kept.bodies.keep(func, &ctx.func, limit);
        }
        self.module.define_function_with_control_plane(func, ctx, ctrl_plane)?;
        self.unwind_context.add_function(&mut self.module, func, ctx);
        self.referenced.extend(clif_optimize::referenced_ids(&ctx.func).into_iter().map(FuncId::from_u32));
        Ok(())
    }

    fn define_function_bytes(
        &mut self,
        _func_id: FuncId,
        _alignment: u64,
        _bytes: &[u8],
        _relocs: &[ModuleReloc],
    ) -> ModuleResult<()> {
        unimplemented!()
    }

    fn define_data(&mut self, data_id: DataId, data: &DataDescription) -> ModuleResult<()> {
        self.referenced.extend(data.function_decls.values().filter_map(|target| match *target {
            ModuleRelocTarget::User { namespace: 0, index } => Some(FuncId::from_u32(index)),
            ModuleRelocTarget::FunctionOffset(func, _) => Some(func),
            _ => None,
        }));
        if let Some(kept) = &mut self.kept {
            kept.data.insert(data_id, data.clone());
        }
        if let Some(constant) = self.read_only(data_id, data) {
            self.constants.insert(data_id.as_u32(), constant);
        }
        self.module.define_data(data_id, data)
    }
}
