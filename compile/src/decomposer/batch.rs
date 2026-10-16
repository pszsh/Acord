use std::cell::RefCell;
use std::collections::HashMap;

use clif_optimize::{inline_bottom_up, Body, Overlaps, Unit, CALLEE_LIMIT};
use cranelift_codegen::ir::{ExternalName, Function};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::Context;
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Module};

pub type Disasm = RefCell<Vec<(String, String)>>;

fn with_import_names(func: &Function, module: &JITModule) -> String {
    let named: HashMap<String, String> = func
        .dfg
        .ext_funcs
        .iter()
        .filter_map(|(callee, data)| match data.name {
            ExternalName::User(user) => {
                let id = FuncId::from_u32(func.params.user_named_funcs()[user].index);
                Some((format!("    {callee} = "), module.declarations().get_function_decl(id).linkage_name(id).into_owned()))
            }
            _ => None,
        })
        .collect();
    func.display()
        .to_string()
        .lines()
        .map(|line| match named.iter().find(|(start, _)| line.starts_with(start.as_str())) {
            Some((_, name)) => format!("{line}  ; {name}"),
            None => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct Optimizer {
    isa: OwnedTargetIsa,
    bodies: HashMap<u32, Body>,
}

impl Optimizer {
    pub fn new(isa: OwnedTargetIsa) -> Self {
        Optimizer { isa, bodies: HashMap::new() }
    }
}

#[derive(Default)]
pub struct Batch {
    units: Vec<Unit>,
    labels: HashMap<u32, String>,
}

impl Batch {
    pub fn push(&mut self, module: &JITModule, id: FuncId, func: Function, label: Option<String>) -> Result<(), String> {
        cranelift_codegen::verify_function(&func, module.isa()).map_err(|errors| errors.to_string())?;
        if let Some(label) = label {
            self.labels.insert(id.as_u32(), label);
        }
        self.units.push(Unit { id: id.as_u32(), func, limit: CALLEE_LIMIT, overlaps: Overlaps::default() });
        Ok(())
    }

    pub fn define(self, module: &mut JITModule, optimizer: &mut Optimizer, disasm: Option<&Disasm>) -> Result<(), String> {
        let Batch { mut units, labels } = self;
        inline_bottom_up(&mut units, &*optimizer.isa, &mut optimizer.bodies);
        for unit in units {
            let shown = disasm.zip(labels.get(&unit.id));
            let clif = shown.map(|_| with_import_names(&unit.func, module));
            let mut context = Context::for_function(unit.func);
            context.set_disasm(shown.is_some());
            module.define_function(FuncId::from_u32(unit.id), &mut context).map_err(|e| e.to_string())?;
            if let (Some((sink, label)), Some(code), Some(clif)) = (shown, context.compiled_code(), clif)
                && let Some(text) = &code.vcode
            {
                let mut sink = sink.borrow_mut();
                sink.push((format!("{label} clif"), clif));
                sink.push((label.clone(), text.clone()));
            }
        }
        Ok(())
    }
}
