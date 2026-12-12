use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::{
    AbiParam, ExtFuncData, ExternalName, Function, instructions::CallInfo, GlobalValue, GlobalValueData, Inst, InstBuilder, InstructionData, Opcode, Signature,
    UserExternalName, UserFuncName, types,
};
use cranelift_module::{DataDescription, DataId, FuncId, FuncOrDataId, Linkage, Module, ModuleRelocTarget};
use serde::{Deserialize, Serialize};

pub mod assembled;
pub mod except_table;
mod frames;

pub use frames::{Frame, Frames, Registered};

pub const FLAG: &str = "clif-module";
pub const EXTENSION: &str = "clif-module";
pub const ALLOCATOR_EXTENSION: &str = "clif-allocator";
pub const ASM_EXTENSION: &str = "clif-asm";
pub const NATIVE_EXTENSION: &str = "clif-native";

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
    pub body: Option<Stored>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Stored {
    at: u64,
    length: u64,
    uses: Vec<(u32, u32)>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Body {
    pub func: Function,
    pub limit: usize,
}

#[derive(Serialize)]
struct BodyOf<'f> {
    func: &'f Function,
    limit: usize,
}

#[derive(Default)]
pub struct Keeping {
    bytes: Vec<u8>,
    stored: HashMap<FuncId, Stored>,
}

impl Keeping {
    pub fn keep(&mut self, id: FuncId, func: &Function, limit: usize) {
        let at = self.bytes.len() as u64;
        let uses = used_names(func).into_iter().map(|name| (name.namespace, name.index)).collect();
        self.bytes = postcard::to_extend(&BodyOf { func, limit }, std::mem::take(&mut self.bytes)).expect("a Cranelift function serializes");
        self.stored.insert(id, Stored { at, length: self.bytes.len() as u64 - at, uses });
    }

    pub fn stored(&mut self, id: FuncId) -> Option<Stored> {
        self.stored.remove(&id)
    }

    /// writes the header length, the header, and every kept body
    pub fn write(self, header: &Compiled, path: &Path) -> Result<(), String> {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let head = postcard::to_stdvec(header).map_err(|e| failed(&e))?;
        let mut file = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| failed(&e))?);
        file.write_all(&(head.len() as u64).to_le_bytes()).map_err(|e| failed(&e))?;
        file.write_all(&head).map_err(|e| failed(&e))?;
        file.write_all(&self.bytes).map_err(|e| failed(&e))?;
        file.flush().map_err(|e| failed(&e))
    }
}

pub struct Kept {
    pub compiled: Compiled,
    path: PathBuf,
    file: std::fs::File,
    bodies_at: u64,
}

impl Kept {
    pub fn read(path: &Path) -> Result<Kept, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let mut file = std::fs::File::open(path).map_err(|e| failed(&e))?;
        let mut length = [0u8; 8];
        file.read_exact(&mut length).map_err(|e| failed(&e))?;
        let length = u64::from_le_bytes(length);
        let mut head = vec![0u8; length as usize];
        file.read_exact(&mut head).map_err(|e| failed(&e))?;
        let compiled = postcard::from_bytes(&head).map_err(|e| failed(&e))?;
        Ok(Kept { compiled, path: path.to_path_buf(), file, bodies_at: 8 + length })
    }

    pub fn body(&mut self, stored: &Stored) -> Result<Body, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", self.path.display());
        self.file.seek(SeekFrom::Start(self.bodies_at + stored.at)).map_err(|e| failed(&e))?;
        let mut bytes = vec![0u8; stored.length as usize];
        self.file.read_exact(&mut bytes).map_err(|e| failed(&e))?;
        postcard::from_bytes(&bytes).map_err(|e| failed(&e))
    }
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
    pub names: HashMap<FuncId, String>,
    pub imported: Vec<String>,
}

pub fn read_kept(paths: &[PathBuf]) -> Result<(Vec<Kept>, Vec<assembled::Assembled>), String> {
    let mut units = Vec::new();
    let mut objects = Vec::new();
    for path in paths.iter().filter(|path| !path.extension().is_some_and(|e| e == NATIVE_EXTENSION)) {
        match path.extension().is_some_and(|e| e == ASM_EXTENSION) {
            true => objects.push(assembled::Assembled::read(path)?),
            false => units.push(Kept::read(path)?),
        }
    }
    Ok((units, objects))
}

fn item(target: &ModuleRelocTarget) -> Option<FuncOrDataId> {
    match *target {
        ModuleRelocTarget::User { namespace: FUNCTIONS, index } => Some(FuncOrDataId::Func(FuncId::from_u32(index))),
        ModuleRelocTarget::User { namespace: DATA, index } => Some(FuncOrDataId::Data(DataId::from_u32(index))),
        ModuleRelocTarget::FunctionOffset(func, _) => Some(FuncOrDataId::Func(func)),
        _ => None,
    }
}

fn used_names(func: &Function) -> Vec<UserExternalName> {
    let mut named = Vec::new();
    let mut globals = Vec::new();
    for inst in func.layout.blocks().flat_map(|block| func.layout.block_insts(block)) {
        let data = &func.dfg.insts[inst];
        match data.analyze_call(&func.dfg.value_lists, &func.dfg.exception_tables) {
            CallInfo::Direct(callee, _) | CallInfo::DirectWithSig(callee, _, _) => named.push(func.dfg.ext_funcs[callee].name.clone()),
            _ => {}
        }
        match *data {
            InstructionData::FuncAddr { func_ref, .. } => named.push(func.dfg.ext_funcs[func_ref].name.clone()),
            InstructionData::UnaryGlobalValue { global_value, .. } => globals.push(global_value),
            _ => {}
        }
    }
    while let Some(global) = globals.pop() {
        match &func.global_values[global] {
            GlobalValueData::Symbol { name, .. } => named.push(name.clone()),
            GlobalValueData::IAddImm { base, .. } | GlobalValueData::Load { base, .. } => globals.push(*base),
            _ => {}
        }
    }
    named
        .into_iter()
        .filter_map(|name| match name {
            ExternalName::User(user) => Some(func.params.user_named_funcs()[user].clone()),
            _ => None,
        })
        .collect()
}

type Place = (usize, FuncOrDataId);

#[derive(Clone, Copy)]
enum Origin<'u> {
    Unit(Place),
    Outside(&'u str),
}

fn rust_mangled(name: &str) -> bool {
    name.starts_with("_R") || legacy_rust(name) || name.contains(INLINE_ASSEMBLY)
}

const LEGACY_HASH_DIGITS: usize = 16;

fn legacy_rust(name: &str) -> bool {
    let Some(path) = name.strip_prefix("_ZN").and_then(|rest| rest.strip_suffix('E')) else { return false };
    let Some(at) = path.len().checked_sub(LEGACY_HASH_DIGITS + 3) else { return false };
    let (_, hash) = path.split_at_checked(at).unwrap_or(("", ""));
    hash.strip_prefix("17h").is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()))
}

const INLINE_ASSEMBLY: &str = "__inline_asm_";

fn import_key(name: &str, wanted: FuncOrDataId) -> (&str, bool) {
    (name, matches!(wanted, FuncOrDataId::Func(_)))
}

struct Index<'u> {
    functions: Vec<HashMap<FuncId, &'u CompiledFunction>>,
    data: Vec<HashMap<DataId, &'u CompiledData>>,
    assembled: Vec<&'u assembled::AssembledFunction>,
    shared: HashMap<&'u str, Place>,
    twice: BTreeSet<&'u str>,
}

enum Unresolved {
    Outside(String),
    Twice(String),
}

impl<'u> Index<'u> {
    fn of(kept: &'u [Kept], objects: &'u [assembled::Assembled]) -> Index<'u> {
        let units: Vec<&Compiled> = kept.iter().map(|unit| &unit.compiled).collect();
        let functions: Vec<HashMap<FuncId, &CompiledFunction>> = units.iter().map(|unit| unit.functions.iter().map(|f| (f.id, f)).collect()).collect();
        let data: Vec<HashMap<DataId, &CompiledData>> = units.iter().map(|unit| unit.data.iter().map(|d| (d.id, d)).collect()).collect();
        let assembled: Vec<&assembled::AssembledFunction> = objects.iter().flat_map(|object| &object.functions).collect();
        let mut shared = HashMap::new();
        let mut strong: HashMap<&str, Place> = HashMap::new();
        let mut twice = BTreeSet::new();
        for (at, function) in assembled.iter().enumerate() {
            let place = (units.len() + at, FuncOrDataId::Func(FuncId::from_u32(0)));
            if strong.insert(function.name.as_str(), place).is_some() {
                twice.insert(function.name.as_str());
            }
            shared.insert(function.name.as_str(), place);
        }
        for (at, unit) in units.iter().enumerate() {
            let defined_functions = unit.functions.iter().filter(|f| f.body.is_some()).map(|f| (FuncOrDataId::Func(f.id), f.name.as_deref(), f.linkage));
            let defined_data = unit.data.iter().filter(|d| d.contents.is_some()).map(|d| (FuncOrDataId::Data(d.id), d.name.as_deref(), d.linkage));
            for (id, name, linkage) in defined_functions.chain(defined_data) {
                let Some(name) = name else { continue };
                match linkage {
                    Linkage::Local | Linkage::Import => {}
                    Linkage::Preemptible => {
                        shared.entry(name).or_insert((at, id));
                    }
                    Linkage::Export | Linkage::Hidden => {
                        if strong.insert(name, (at, id)).is_some() {
                            twice.insert(name);
                        }
                        shared.insert(name, (at, id));
                    }
                }
            }
        }
        Index { functions, data, assembled, shared, twice }
    }

    fn assembled_at(&self, (at, _): Place) -> Option<&'u assembled::AssembledFunction> {
        at.checked_sub(self.functions.len()).map(|at| self.assembled[at])
    }

    fn defined(&self, (at, id): Place) -> bool {
        match id {
            FuncOrDataId::Func(f) => self.functions[at].get(&f).is_some_and(|f| f.body.is_some()),
            FuncOrDataId::Data(d) => self.data[at].get(&d).is_some_and(|d| d.contents.is_some()),
        }
    }

    fn name(&self, (at, id): Place) -> Option<&'u str> {
        match id {
            FuncOrDataId::Func(f) => self.functions[at].get(&f)?.name.as_deref(),
            FuncOrDataId::Data(d) => self.data[at].get(&d)?.name.as_deref(),
        }
    }

    fn references(&self, (at, id): Place) -> Vec<FuncOrDataId> {
        if self.assembled_at((at, id)).is_some() {
            return Vec::new();
        }
        match id {
            FuncOrDataId::Func(f) => self.functions[at][&f]
                .body
                .iter()
                .flat_map(|stored| &stored.uses)
                .filter_map(|&(namespace, index)| item(&ModuleRelocTarget::User { namespace, index }))
                .collect(),
            FuncOrDataId::Data(d) => self.data[at][&d]
                .contents
                .iter()
                .flat_map(|contents| contents.function_decls.values().chain(contents.data_decls.values()))
                .filter_map(item)
                .collect(),
        }
    }

    fn origin(&self, at: usize, wanted: FuncOrDataId) -> Result<Origin<'u>, Unresolved> {
        if self.defined((at, wanted)) {
            return Ok(Origin::Unit((at, wanted)));
        }
        let name = self.name((at, wanted));
        if let Some(name) = name.filter(|name| self.twice.contains(name)) {
            return Err(Unresolved::Twice(shown(Some(name), wanted)));
        }
        let same_kind = |place: &&Place| std::mem::discriminant(&place.1) == std::mem::discriminant(&wanted);
        match (name.and_then(|name| self.shared.get(name)).filter(same_kind), name) {
            (Some(&place), _) => Ok(Origin::Unit(place)),
            (None, Some(name)) if !rust_mangled(name) => Ok(Origin::Outside(name)),
            (None, _) => Err(Unresolved::Outside(shown(name, wanted))),
        }
    }
}

struct Reached<'u> {
    kept: BTreeSet<Place>,
    links: Vec<HashMap<FuncOrDataId, Origin<'u>>>,
}

fn reached<'u>(index: &Index<'u>, roots: &[&str]) -> Result<Reached<'u>, String> {
    let mut kept = BTreeSet::new();
    let mut links: Vec<HashMap<FuncOrDataId, Origin<'u>>> = vec![HashMap::new(); index.functions.len()];
    let mut missing = BTreeSet::new();
    let mut twice = BTreeSet::new();
    let mut pending = Vec::new();
    for root in roots {
        if index.twice.contains(root) {
            twice.insert(shown(Some(root), FuncOrDataId::Func(FuncId::from_u32(0))));
        }
        let place = *index.shared.get(root).ok_or_else(|| format!("no adopted code defines {root}"))?;
        if kept.insert(place) {
            pending.push(place);
        }
    }
    while let Some(place) = pending.pop() {
        let at = place.0;
        for wanted in index.references(place) {
            let origin = match links[at].get(&wanted) {
                Some(&origin) => origin,
                None => match index.origin(at, wanted) {
                    Ok(origin) => {
                        links[at].insert(wanted, origin);
                        origin
                    }
                    Err(Unresolved::Outside(named)) => {
                        missing.insert(named);
                        continue;
                    }
                    Err(Unresolved::Twice(named)) => {
                        twice.insert(named);
                        continue;
                    }
                },
            };
            if let Origin::Unit(there) = origin
                && kept.insert(there)
            {
                pending.push(there);
            }
        }
    }
    if !twice.is_empty() {
        return Err(format!("{} is defined in more than one adopted unit, so which one runs would be a guess", twice.into_iter().collect::<Vec<_>>().join(", ")));
    }
    match missing.is_empty() {
        true => Ok(Reached { kept, links }),
        false => Err(format!("the Rust code reaches {}, which is outside it", missing.into_iter().collect::<Vec<_>>().join(", "))),
    }
}

const GLOBAL_ALLOCATOR: &str = "___rg_alloc";

pub fn adopt<M: Module + ?Sized>(units: Vec<Kept>, objects: &[assembled::Assembled], roots: &[&str], module: &mut M) -> Result<Adopted, String> {
    let index = Index::of(&units, objects);
    if let Some(&name) = index.shared.keys().find(|name| name.ends_with(GLOBAL_ALLOCATOR)) {
        return Err(format!(
            "{} is a #[global_allocator], and adopted code allocates through the standard library's allocator shim, which would pass it by",
            shown(Some(name), FuncOrDataId::Func(FuncId::from_u32(0)))
        ));
    }
    let reach = reached(&index, roots)?;
    let elsewhere: Vec<&str> = reach.kept.iter().filter_map(|&place| index.assembled_at(place)).filter(|f| f.refers_elsewhere).map(|f| f.name.as_str()).collect();
    if !elsewhere.is_empty() {
        return Err(format!("the assembly in {} refers to other code, and adopting that is not built yet", elsewhere.join(", ")));
    }
    let mut outside: HashMap<(&str, bool), FuncOrDataId> = HashMap::new();
    for (at, link) in reach.links.iter().enumerate() {
        for (&wanted, origin) in link {
            let Origin::Outside(name) = *origin else { continue };
            if outside.contains_key(&import_key(name, wanted)) {
                continue;
            }
            let id = match wanted {
                FuncOrDataId::Func(old) => FuncOrDataId::Func(module.declare_function(name, Linkage::Import, &index.functions[at][&old].signature).map_err(|e| e.to_string())?),
                FuncOrDataId::Data(old) => {
                    let declared = index.data[at][&old];
                    if declared.tls {
                        return Err(format!("{} is a thread-local outside the adopted code, so there is no image to give each thread a copy of", shown(Some(name), wanted)));
                    }
                    FuncOrDataId::Data(module.declare_data(name, Linkage::Import, declared.writable, false).map_err(|e| e.to_string())?)
                }
            };
            outside.insert(import_key(name, wanted), id);
        }
    }
    let mut exported = HashMap::new();
    let mut names = HashMap::new();
    let mut placed: HashMap<Place, FuncOrDataId> = HashMap::new();
    let mut assembly: Vec<(FuncId, &assembled::AssembledFunction)> = Vec::new();
    for &(at, id) in &reach.kept {
        if let Some(function) = index.assembled_at((at, id)) {
            let new = module.declare_anonymous_function(&module.make_signature()).map_err(|e| e.to_string())?;
            names.insert(new, function.name.clone());
            assembly.push((new, function));
            placed.insert((at, id), FuncOrDataId::Func(new));
            continue;
        }
        let new = match id {
            FuncOrDataId::Func(old) => {
                let function = index.functions[at][&old];
                match function.name.as_deref().filter(|name| roots.contains(name)) {
                    Some(name) => {
                        let new = module.declare_function(name, Linkage::Export, &function.signature).map_err(|e| e.to_string())?;
                        exported.insert(name.to_string(), new);
                        FuncOrDataId::Func(new)
                    }
                    None => FuncOrDataId::Func(module.declare_anonymous_function(&function.signature).map_err(|e| e.to_string())?),
                }
            }
            FuncOrDataId::Data(old) => FuncOrDataId::Data(module.declare_anonymous_data(index.data[at][&old].writable, false).map_err(|e| e.to_string())?),
        };
        if let (FuncOrDataId::Func(old), FuncOrDataId::Func(placed_as)) = (id, new) {
            names.insert(placed_as, shown(index.functions[at][&old].name.as_deref(), id));
        }
        placed.insert((at, id), new);
    }
    let renumberings: Vec<Renumbering> = reach
        .links
        .iter()
        .enumerate()
        .map(|(at, link)| {
            let own = placed.iter().filter(|((unit, _), _)| *unit == at).map(|(&(_, old), &new)| (old, new));
            let reached = link.iter().map(|(&wanted, &origin)| match origin {
                Origin::Unit(there) => (wanted, placed[&there]),
                Origin::Outside(name) => (wanted, outside[&import_key(name, wanted)]),
            });
            Renumbering(own.chain(reached).collect())
        })
        .collect();
    let layouts: HashMap<DataId, (i64, i64)> = reach
        .kept
        .iter()
        .filter_map(|&(at, id)| {
            let FuncOrDataId::Data(old) = id else { return None };
            let data = index.data[at][&old];
            let contents = data.contents.as_ref().filter(|_| data.tls)?;
            Some((renumberings[at].data(old), (contents.init.size() as i64, contents.align.unwrap_or(1) as i64)))
        })
        .collect();
    let thread_locals = thread_locals(layouts, module)?;
    for (id, function) in assembly {
        module.define_function_bytes(id, function.align, &function.code, &[]).map_err(|e| format!("{}: {e}", function.name))?;
    }
    let mut imported: Vec<String> = outside.keys().map(|(name, _)| name.to_string()).collect();
    imported.sort();
    imported.dedup();
    let imports: std::collections::HashSet<FuncOrDataId> = outside.values().copied().collect();
    let kept = reach.kept;
    drop(index);
    let mut bodies = Vec::new();
    for (at, (mut unit, renumbering)) in units.into_iter().zip(&renumberings).enumerate() {
        for data in std::mem::take(&mut unit.compiled.data).into_iter().filter(|data| kept.contains(&(at, FuncOrDataId::Data(data.id)))) {
            if let Some(mut contents) = data.contents {
                renumbering.contents(&mut contents);
                module.define_data(renumbering.data(data.id), &contents).map_err(|e| e.to_string())?;
            }
        }
        for function in std::mem::take(&mut unit.compiled.functions).into_iter().filter(|function| kept.contains(&(at, FuncOrDataId::Func(function.id)))) {
            if let Some(stored) = function.body {
                let mut body = unit.body(&stored)?;
                let id = renumbering.function(function.id);
                renumbering.code(&mut body.func, id, &imports);
                if let Some(thread_locals) = &thread_locals {
                    thread_locals.emulate(&mut body.func);
                }
                bodies.push((id, body));
            }
        }
    }
    Ok(Adopted { exported, bodies, names, imported })
}

pub const THREAD_LOCAL: &str = "clif_module_thread_local";

struct ThreadCopy {
    at: *mut u8,
    layout: std::alloc::Layout,
}

impl Drop for ThreadCopy {
    fn drop(&mut self) {
        unsafe { std::alloc::dealloc(self.at, self.layout) }
    }
}

thread_local! {
    static THREAD_COPIES: std::cell::RefCell<HashMap<(u64, usize), ThreadCopy>> = std::cell::RefCell::new(HashMap::new());
}

static ADOPTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn thread_local_copy(image: *const u8, size: usize, align: usize, adoption: u64) -> *mut u8 {
    THREAD_COPIES.with(|copies| {
        copies
            .borrow_mut()
            .entry((adoption, image as usize))
            .or_insert_with(|| {
                let layout = std::alloc::Layout::from_size_align(size.max(1), align.max(1)).expect("a thread-local's alignment is a power of two");
                let at = unsafe { std::alloc::alloc(layout) };
                if at.is_null() {
                    std::alloc::handle_alloc_error(layout);
                }
                unsafe { std::ptr::copy_nonoverlapping(image, at, size) };
                ThreadCopy { at, layout }
            })
            .at
    })
}

struct ThreadLocals {
    helper: FuncId,
    signature: Signature,
    layouts: HashMap<DataId, (i64, i64)>,
    adoption: u64,
}

impl ThreadLocals {
    fn emulate(&self, func: &mut Function) {
        let accesses: Vec<(Inst, GlobalValue)> = func
            .layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter_map(|inst| match func.dfg.insts[inst] {
                InstructionData::UnaryGlobalValue { opcode: Opcode::TlsValue, global_value } => Some((inst, global_value)),
                _ => None,
            })
            .collect();
        if accesses.is_empty() {
            return;
        }
        let name = func.declare_imported_user_function(UserExternalName::new(FUNCTIONS, self.helper.as_u32()));
        let signature = func.import_signature(self.signature.clone());
        let helper = func.import_function(ExtFuncData { name: ExternalName::user(name), signature, colocated: false, patchable: false });
        for (inst, global) in accesses {
            let GlobalValueData::Symbol { name: ExternalName::User(user), ref mut tls, .. } = func.global_values[global] else {
                unreachable!("a tls_value reads a symbol")
            };
            *tls = false;
            let named = &func.params.user_named_funcs()[user];
            let (size, align) = self.layouts[&DataId::from_u32(named.index)];
            let result = func.dfg.first_result(inst);
            let pointer = func.dfg.value_type(result);
            let mut cursor = FuncCursor::new(func).at_inst(inst);
            let image = cursor.ins().symbol_value(pointer, global);
            let size = cursor.ins().iconst(pointer, size);
            let align = cursor.ins().iconst(pointer, align);
            let adoption = cursor.ins().iconst(types::I64, self.adoption as i64);
            let call = cursor.ins().call(helper, &[image, size, align, adoption]);
            let copy = cursor.func.dfg.first_result(call);
            func.dfg.detach_inst_results(inst);
            func.dfg.change_to_alias(result, copy);
            func.layout.remove_inst(inst);
        }
    }
}

fn thread_locals<M: Module + ?Sized>(layouts: HashMap<DataId, (i64, i64)>, module: &mut M) -> Result<Option<ThreadLocals>, String> {
    if layouts.is_empty() {
        return Ok(None);
    }
    let pointer = module.isa().pointer_type();
    let mut signature = Signature::new(module.isa().default_call_conv());
    signature.params.extend([AbiParam::new(pointer), AbiParam::new(pointer), AbiParam::new(pointer), AbiParam::new(types::I64)]);
    signature.returns.push(AbiParam::new(pointer));
    let helper = module.declare_function(THREAD_LOCAL, Linkage::Import, &signature).map_err(|e| e.to_string())?;
    let adoption = ADOPTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(Some(ThreadLocals { helper, signature, layouts, adoption }))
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

    fn code(&self, func: &mut Function, id: FuncId, imports: &std::collections::HashSet<FuncOrDataId>) {
        let names: Vec<_> = func.params.user_named_funcs().iter().map(|(at, name)| (at, name.clone())).collect();
        let mut far = std::collections::HashSet::new();
        for (at, name) in names {
            let Some(wanted) = item(&ModuleRelocTarget::User { namespace: name.namespace, index: name.index }) else { continue };
            let Some(&placed) = self.0.get(&wanted) else { continue };
            if imports.contains(&placed) {
                far.insert(at);
            }
            let target = self.target(&ModuleRelocTarget::User { namespace: name.namespace, index: name.index });
            if let ModuleRelocTarget::User { namespace, index } = target {
                func.params.reset_user_func_name(at, UserExternalName::new(namespace, index));
            }
        }
        for global in func.global_values.values_mut() {
            if let GlobalValueData::Symbol { name: ExternalName::User(user), colocated, .. } = global
                && far.contains(user)
            {
                *colocated = false;
            }
        }
        for called in func.dfg.ext_funcs.values_mut() {
            if let ExternalName::User(user) = called.name
                && far.contains(&user)
            {
                called.colocated = false;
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

#[cfg(test)]
mod tests {
    use cranelift_module::{FuncId, Linkage};

    use super::{Compiled, CompiledFunction, Keeping, Kept, adopt};

    const THREE: &str = "
function u0:0() -> i64 {
    fn0 = colocated u0:1() -> i64

block0:
    v0 = call fn0()
    return v0
}

function u0:1() -> i64 {
block0:
    v0 = iconst.i64 7
    return v0
}

function u0:2() -> i64 {
block0:
    v0 = iconst.i64 9
    return v0
}
";

    fn adopted_with_spoiled(spoiled: &str) -> Result<usize, String> {
        let dir = std::env::temp_dir().join("clif-module-tests").join(spoiled);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch directory is made");
        let path = dir.join("three.clif-module");
        let mut keeping = Keeping::default();
        let funcs = cranelift_reader::parse_functions(THREE).expect("the test's CLIF parses");
        let names = ["reached", "called", "spare"];
        for (at, func) in funcs.iter().enumerate() {
            keeping.keep(FuncId::from_u32(at as u32), func, 0);
        }
        let functions: Vec<CompiledFunction> = funcs
            .iter()
            .enumerate()
            .map(|(at, func)| CompiledFunction {
                id: FuncId::from_u32(at as u32),
                name: Some(names[at].to_string()),
                linkage: Linkage::Export,
                signature: func.signature.clone(),
                body: keeping.stored(FuncId::from_u32(at as u32)),
            })
            .collect();
        let at = names.iter().position(|&name| name == spoiled).expect("the spoiled function is one of the three");
        let stored = functions[at].body.clone().expect("every function has a body");
        let header = Compiled { functions, data: Vec::new() };
        keeping.write(&header, &path).expect("the kept file is written");
        let mut bytes = std::fs::read(&path).expect("the kept file reads");
        let head = u64::from_le_bytes(bytes[..8].try_into().expect("eight bytes of length")) as usize;
        let body = 8 + head + stored.at as usize;
        bytes[body..body + stored.length as usize].fill(0xff);
        std::fs::write(&path, bytes).expect("the spoiled file is written");
        let kept = Kept::read(&path).expect("the header reads");
        let isa = cranelift_native::builder().expect("a host ISA").finish(cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder())).expect("the host ISA builds");
        let mut module = cranelift_jit::JITModule::new(cranelift_jit::JITBuilder::with_isa(isa, cranelift_module::default_libcall_names()));
        adopt(vec![kept], &[], &["reached"], &mut module).map(|adopted| adopted.bodies.len()).map_err(|why| why.replace(&path.display().to_string(), "FILE"))
    }

    #[test]
    fn adoption_reads_only_the_bodies_its_roots_reach() {
        let is = |got: Result<usize, String>, wanted: Result<usize, String>, what: &str| match got == wanted {
            true => Ok(()),
            false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
        };
        is(adopted_with_spoiled("spare"), Ok(2), "adopting with the unreached body spoiled").expect("a body nothing reaches is never read");
        is(adopted_with_spoiled("called"), Err("FILE: Found a varint that didn't terminate. Is the usize too big for this platform?".to_string()), "adopting with a reached body spoiled")
            .expect("a reached body is read, so spoiling it fails the adoption");
    }
}
