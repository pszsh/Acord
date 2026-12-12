use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use clif_optimize::{inline_bottom_up, Body, Constants, Hold, Overlaps, Unit, CALLEE_LIMIT};
use count_ir::{check_function, Callee, Callees};
use cranelift_codegen::ir::{ExternalName, FuncRef, Function};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::Context;
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Linkage, Module};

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
    checks: bool,
    passes: Option<Passes>,
}

impl Optimizer {
    pub fn new(isa: OwnedTargetIsa, checks: bool) -> Self {
        Optimizer { isa, bodies: HashMap::new(), checks, passes: None }
    }

    pub fn record_passes(&mut self, dir: PathBuf) {
        self.passes = Some(Passes { dir, last: HashMap::new(), written: HashMap::new() });
    }
}

struct Passes {
    dir: PathBuf,
    last: HashMap<u32, String>,
    written: HashMap<String, usize>,
}

impl Passes {
    fn changed(&mut self, name: &str, id: u32, pass: &str, func: &Function) {
        let text = func.display().to_string();
        if self.last.get(&id) == Some(&text) {
            return;
        }
        let dir = self.dir.join(name);
        std::fs::create_dir_all(&dir).expect("the directory for a function's passes is writable");
        let written = self.written.entry(name.to_string()).or_default();
        std::fs::write(dir.join(format!("{written:03} {pass}.clif")), &text).expect("a pass's function is written to its file");
        *written += 1;
        self.last.insert(id, text);
    }
}

struct Declared<'m> {
    module: &'m JITModule,
}

impl Callees for Declared<'_> {
    fn callee(&self, func: &Function, callee: FuncRef) -> Callee {
        let ExternalName::User(user) = func.dfg.ext_funcs[callee].name else {
            return Callee::Compiled;
        };
        let id = FuncId::from_u32(func.params.user_named_funcs()[user].index);
        let declaration = self.module.declarations().get_function_decl(id);
        match declaration.linkage {
            Linkage::Import => Callee::Runtime(super::table::entry(&declaration.linkage_name(id))),
            _ => Callee::Compiled,
        }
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
        self.units.push(Unit { id: id.as_u32(), func, limit: CALLEE_LIMIT, overlaps: Overlaps::default(), no_alias: Vec::new(), shareable: false });
        Ok(())
    }

    pub fn define(self, module: &mut JITModule, optimizer: &mut Optimizer, disasm: Option<&Disasm>) -> Result<(), String> {
        let Batch { mut units, labels } = self;
        if optimizer.checks {
            let callees = Declared { module };
            for unit in &units {
                check_function(&unit.func, &callees).map_err(|refusal| {
                    let name = labels.get(&unit.id).cloned().unwrap_or_else(|| module.declarations().get_function_decl(FuncId::from_u32(unit.id)).linkage_name(FuncId::from_u32(unit.id)).into_owned());
                    match std::env::var_os("TEMP_CHECK_DUMP") {
                        Some(_) => format!("{name}: {refusal}\n{}", unit.func.display()),
                        None => format!("{name}: {refusal}"),
                    }
                })?;
            }
        }
        let Optimizer { isa, bodies, passes, .. } = optimizer;
        match passes {
            Some(passes) => {
                let declarations = module.declarations();
                let mut watch = |id: u32, pass: &str, func: &Function| {
                    let name = declarations.get_function_decl(FuncId::from_u32(id)).linkage_name(FuncId::from_u32(id));
                    passes.changed(&name, id, pass, func);
                };
                inline_bottom_up(&mut units, &**isa, bodies, Hold::Always, &Constants::default(), None, &mut watch);
            }
            None => inline_bottom_up(&mut units, &**isa, bodies, Hold::Always, &Constants::default(), None, &mut |_, _, _| {}),
        }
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
