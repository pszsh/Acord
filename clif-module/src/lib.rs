use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use cranelift_codegen::ir::{Function, Signature, UserExternalName, UserFuncName};
use cranelift_module::{DataDescription, DataId, FuncId, FuncOrDataId, Linkage, Module, ModuleRelocTarget};
use serde::{Deserialize, Serialize};

pub const FLAG: &str = "clif-module";
pub const EXTENSION: &str = "clif-module";

const FUNCTIONS: u32 = 0;
const DATA: u32 = 1;

#[derive(Serialize, Deserialize)]
pub struct Compiled {
    pub functions: Vec<CompiledFunction>,
    pub data: Vec<CompiledData>,
}

#[derive(Serialize, Deserialize)]
pub struct CompiledFunction {
    pub id: FuncId,
    pub name: Option<String>,
    pub linkage: Linkage,
    pub signature: Signature,
    pub body: Option<Body>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Body {
    pub func: Function,
    pub limit: usize,
}

#[derive(Serialize, Deserialize)]
pub struct CompiledData {
    pub id: DataId,
    pub name: Option<String>,
    pub linkage: Linkage,
    pub writable: bool,
    pub tls: bool,
    pub contents: Option<DataDescription>,
}

pub struct Adopted {
    pub exported: HashMap<String, FuncId>,
    pub bodies: Vec<(FuncId, Body)>,
}

impl Compiled {
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let bytes = postcard::to_stdvec(self).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn read(path: &Path) -> Result<Compiled, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        postcard::from_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn defined(&self) -> impl Iterator<Item = (FuncOrDataId, Option<&str>, Linkage)> {
        let functions = self.functions.iter().filter(|f| f.body.is_some()).map(|f| (FuncOrDataId::Func(f.id), f.name.as_deref(), f.linkage));
        let data = self.data.iter().filter(|d| d.contents.is_some()).map(|d| (FuncOrDataId::Data(d.id), d.name.as_deref(), d.linkage));
        functions.chain(data)
    }

    fn named(&self) -> HashMap<FuncOrDataId, Option<&str>> {
        let functions = self.functions.iter().map(|f| (FuncOrDataId::Func(f.id), f.name.as_deref()));
        functions.chain(self.data.iter().map(|d| (FuncOrDataId::Data(d.id), d.name.as_deref()))).collect()
    }

    fn reached(&self) -> HashSet<FuncOrDataId> {
        let from_code = self
            .functions
            .iter()
            .filter_map(|f| f.body.as_ref())
            .flat_map(|body| body.func.params.user_named_funcs().values())
            .map(|name| ModuleRelocTarget::User { namespace: name.namespace, index: name.index });
        let from_data = self
            .data
            .iter()
            .filter_map(|d| d.contents.as_ref())
            .flat_map(|contents| contents.function_decls.values().chain(contents.data_decls.values()).cloned());
        from_code.chain(from_data).filter_map(|target| item(&target)).collect()
    }
}

fn item(target: &ModuleRelocTarget) -> Option<FuncOrDataId> {
    match *target {
        ModuleRelocTarget::User { namespace: FUNCTIONS, index } => Some(FuncOrDataId::Func(FuncId::from_u32(index))),
        ModuleRelocTarget::User { namespace: DATA, index } => Some(FuncOrDataId::Data(DataId::from_u32(index))),
        ModuleRelocTarget::FunctionOffset(func, _) => Some(FuncOrDataId::Func(func)),
        _ => None,
    }
}

type Origin = (usize, FuncOrDataId);

pub fn adopt<M: Module + ?Sized>(units: Vec<Compiled>, module: &mut M) -> Result<Adopted, String> {
    refuse_thread_locals(&units)?;
    let links = linked(&units)?;
    let mut exported = HashMap::new();
    let mut placed: Vec<HashMap<FuncOrDataId, FuncOrDataId>> = Vec::with_capacity(units.len());
    for unit in &units {
        let mut ids = HashMap::new();
        for function in unit.functions.iter().filter(|f| f.body.is_some()) {
            let id = match (&function.name, function.linkage) {
                (Some(name), Linkage::Export) => {
                    let id = module.declare_function(name, Linkage::Export, &function.signature);
                    let id = id.map_err(|e| e.to_string())?;
                    exported.insert(name.clone(), id);
                    id
                }
                _ => module.declare_anonymous_function(&function.signature).map_err(|e| e.to_string())?,
            };
            ids.insert(FuncOrDataId::Func(function.id), FuncOrDataId::Func(id));
        }
        for data in unit.data.iter().filter(|d| d.contents.is_some()) {
            let id = match (&data.name, data.linkage) {
                (Some(name), Linkage::Export) => module.declare_data(name, Linkage::Export, data.writable, false),
                _ => module.declare_anonymous_data(data.writable, false),
            };
            ids.insert(FuncOrDataId::Data(data.id), FuncOrDataId::Data(id.map_err(|e| e.to_string())?));
        }
        placed.push(ids);
    }
    let renumberings: Vec<Renumbering> = links
        .iter()
        .zip(&placed)
        .map(|(link, own)| {
            let reached = link.iter().map(|(&wanted, &(at, there))| (wanted, placed[at][&there]));
            Renumbering(own.iter().map(|(&old, &new)| (old, new)).chain(reached).collect())
        })
        .collect();
    let mut bodies = Vec::new();
    for (unit, renumbering) in units.into_iter().zip(&renumberings) {
        for data in unit.data {
            if let Some(mut contents) = data.contents {
                renumbering.contents(&mut contents);
                module.define_data(renumbering.data(data.id), &contents).map_err(|e| e.to_string())?;
            }
        }
        for function in unit.functions {
            if let Some(mut body) = function.body {
                let id = renumbering.function(function.id);
                renumbering.code(&mut body.func, id);
                bodies.push((id, body));
            }
        }
    }
    Ok(Adopted { exported, bodies })
}

fn refuse_thread_locals(units: &[Compiled]) -> Result<(), String> {
    match units.iter().flat_map(|unit| &unit.data).find(|data| data.tls) {
        Some(data) => Err(format!("{} is a thread-local static, and adopting one is not supported", shown(data.name.as_deref(), FuncOrDataId::Data(data.id)))),
        None => Ok(()),
    }
}

fn linked(units: &[Compiled]) -> Result<Vec<HashMap<FuncOrDataId, Origin>>, String> {
    let shared: HashMap<&str, Origin> = units
        .iter()
        .enumerate()
        .flat_map(|(at, unit)| unit.defined().filter(|&(_, _, linkage)| linkage != Linkage::Local).filter_map(move |(id, name, _)| Some((name?, (at, id)))))
        .collect();
    let mut missing = BTreeSet::new();
    let mut links = Vec::with_capacity(units.len());
    for unit in units {
        let defined: HashSet<FuncOrDataId> = unit.defined().map(|(id, _, _)| id).collect();
        let named = unit.named();
        let mut link = HashMap::new();
        for wanted in unit.reached().into_iter().filter(|wanted| !defined.contains(wanted)) {
            let name = named.get(&wanted).copied().flatten();
            let origin = name.and_then(|name| shared.get(name)).filter(|(_, there)| std::mem::discriminant(there) == std::mem::discriminant(&wanted));
            match origin {
                Some(&origin) => {
                    link.insert(wanted, origin);
                }
                None => {
                    missing.insert(shown(name, wanted));
                }
            }
        }
        links.push(link);
    }
    match missing.is_empty() {
        true => Ok(links),
        false => Err(format!("the Rust code reaches {}, which is outside it", missing.into_iter().collect::<Vec<_>>().join(", "))),
    }
}

fn shown(name: Option<&str>, id: FuncOrDataId) -> String {
    match name {
        Some(name) => format!("{:#}", rustc_demangle::demangle(name)),
        None => format!("{id:?}"),
    }
}

struct Renumbering(HashMap<FuncOrDataId, FuncOrDataId>);

impl Renumbering {
    fn function(&self, old: FuncId) -> FuncId {
        match self.0[&FuncOrDataId::Func(old)] {
            FuncOrDataId::Func(new) => new,
            FuncOrDataId::Data(_) => unreachable!("a function is renumbered to a function"),
        }
    }

    fn data(&self, old: DataId) -> DataId {
        match self.0[&FuncOrDataId::Data(old)] {
            FuncOrDataId::Data(new) => new,
            FuncOrDataId::Func(_) => unreachable!("a data object is renumbered to a data object"),
        }
    }

    fn target(&self, target: &ModuleRelocTarget) -> ModuleRelocTarget {
        match *target {
            ModuleRelocTarget::FunctionOffset(func, offset) => ModuleRelocTarget::FunctionOffset(self.function(func), offset),
            _ => match item(target) {
                Some(FuncOrDataId::Func(func)) => self.function(func).into(),
                Some(FuncOrDataId::Data(data)) => self.data(data).into(),
                None => target.clone(),
            },
        }
    }

    fn code(&self, func: &mut Function, id: FuncId) {
        let names: Vec<_> = func.params.user_named_funcs().iter().map(|(at, name)| (at, name.clone())).collect();
        for (at, name) in names {
            let target = self.target(&ModuleRelocTarget::User { namespace: name.namespace, index: name.index });
            if let ModuleRelocTarget::User { namespace, index } = target {
                func.params.reset_user_func_name(at, UserExternalName::new(namespace, index));
            }
        }
        func.name = UserFuncName::user(FUNCTIONS, id.as_u32());
    }

    fn contents(&self, contents: &mut DataDescription) {
        for target in contents.function_decls.values_mut().chain(contents.data_decls.values_mut()) {
            *target = self.target(target);
        }
    }
}
