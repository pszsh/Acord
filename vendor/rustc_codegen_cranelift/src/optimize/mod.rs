//! Various optimizations specific to cg_clif

use std::collections::HashMap;

use clif_optimize::Unit;
use cranelift_codegen::ir::Function;
use cranelift_module::{Linkage, Module};
use cranelift_object::ObjectModule;

use crate::base::CodegenedFunction;
use crate::unwind_module::UnwindModule;

pub(crate) mod peephole;

pub(crate) fn optimize_unit(
    functions: &mut Vec<CodegenedFunction>,
    module: &UnwindModule<ObjectModule>,
    global_asm: &str,
    inlining: bool,
) {
    let mut units: Vec<Unit> = functions
        .iter_mut()
        .map(|function| Unit {
            id: function.func_id.as_u32(),
            func: std::mem::replace(&mut function.func, Function::new()),
            limit: if inlining { function.inline_limit } else { 0 },
            overlaps: std::mem::take(&mut function.overlaps),
        })
        .collect();
    clif_optimize::inline_bottom_up(&mut units, module.isa(), &mut HashMap::new(), &mut |_, _, _| {});
    let dead = match inlining {
        true => clif_optimize::dead(&units, &roots(functions, module, global_asm)),
        false => vec![false; units.len()],
    };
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
