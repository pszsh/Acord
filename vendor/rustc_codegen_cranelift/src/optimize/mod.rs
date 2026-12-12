//! Various optimizations specific to cg_clif

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::LazyLock;

use clif_optimize::{Cache, Hold, Name, Names, Shared, Unit};
use cranelift_codegen::ir::Function;
use cranelift_module::{DataId, FuncId, FuncOrDataId, Linkage, Module};
use cranelift_object::ObjectModule;

use crate::base::CodegenedFunction;
use crate::unwind_module::UnwindModule;

pub(crate) mod peephole;

static CACHE: LazyLock<Cache> = LazyLock::new(Cache::default);

struct ModuleNames<'m> {
    module: &'m UnwindModule<ObjectModule>,
    contents: RefCell<HashMap<u32, Option<u128>>>,
    anonymous: OnceCell<HashMap<u128, u32>>,
}

impl ModuleNames<'_> {
    fn content(&self, index: u32) -> Option<u128> {
        if let Some(&known) = self.contents.borrow().get(&index) {
            return known;
        }
        self.contents.borrow_mut().insert(index, None);
        let content = self.module.constants().get(&index).and_then(|constant| clif_optimize::constant_key(constant, self));
        self.contents.borrow_mut().insert(index, content);
        content
    }

    fn anonymous(&self) -> HashMap<u128, u32> {
        let mut found = HashMap::new();
        for (id, decl) in self.module.declarations().get_data_objects() {
            if decl.name.is_none()
                && let Some(content) = self.content(id.as_u32())
            {
                found.entry(content).or_insert(id.as_u32());
            }
        }
        found
    }
}

impl Names for ModuleNames<'_> {
    fn portable(&self, namespace: u32, index: u32) -> Option<Name> {
        let declarations = self.module.declarations();
        match namespace {
            0 => declarations.get_function_decl(FuncId::from_u32(index)).name.clone().map(Name::Function),
            1 => match &declarations.get_data_decl(DataId::from_u32(index)).name {
                Some(name) => Some(Name::Data(name.clone())),
                None => self.content(index).map(Name::Constant),
            },
            _ => None,
        }
    }

    fn local(&self, name: &Name) -> Option<u32> {
        let declarations = self.module.declarations();
        match name {
            Name::Function(symbol) => match declarations.get_name(symbol)? {
                FuncOrDataId::Func(id) => Some(id.as_u32()),
                FuncOrDataId::Data(_) => None,
            },
            Name::Data(symbol) => match declarations.get_name(symbol)? {
                FuncOrDataId::Data(id) => Some(id.as_u32()),
                FuncOrDataId::Func(_) => None,
            },
            Name::Constant(content) => self.anonymous.get_or_init(|| self.anonymous()).get(content).copied(),
        }
    }
}

pub(crate) fn optimize_unit(
    functions: &mut Vec<CodegenedFunction>,
    module: &UnwindModule<ObjectModule>,
    global_asm: &str,
    shares: bool,
) {
    let mut units: Vec<Unit> = functions
        .iter_mut()
        .map(|function| Unit {
            id: function.func_id.as_u32(),
            func: std::mem::replace(&mut function.func, Function::new()),
            limit: function.inline_limit,
            overlaps: std::mem::take(&mut function.overlaps),
            no_alias: std::mem::take(&mut function.no_alias),
            shareable: module.declarations().get_function_decl(function.func_id).linkage == Linkage::Local,
        })
        .collect();
    let names = ModuleNames { module, contents: RefCell::default(), anonymous: OnceCell::new() };
    let shared = shares.then_some(Shared { cache: &CACHE, names: &names });
    clif_optimize::inline_bottom_up(&mut units, module.isa(), &mut HashMap::new(), Hold::WhileNeeded, module.constants(), shared, &mut |_, _, _| {});
    let dead = clif_optimize::dead(&units, &roots(functions, module, global_asm));
    let mut kept = Vec::with_capacity(functions.len());
    for ((mut function, unit), dead) in functions.drain(..).zip(units).zip(dead) {
        if !dead {
            function.func = unit.func;
            kept.push(function);
        }
    }
    *functions = kept;
}

fn roots(functions: &[CodegenedFunction], module: &UnwindModule<ObjectModule>, global_asm: &str) -> Vec<bool> {
    let inline_asm: String = functions.iter().map(|function| function.inline_asm.as_str()).collect();
    functions
        .iter()
        .map(|function| {
            module.declarations().get_function_decl(function.func_id).linkage != Linkage::Local
                || module.referenced().contains(&function.func_id)
                || global_asm.contains(&function.symbol_name)
                || inline_asm.contains(&function.symbol_name)
        })
        .collect()
}
