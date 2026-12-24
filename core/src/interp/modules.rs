use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::interp::ast::{Doc, Stmt};
use crate::interp::parse::Parser;
use crate::interp::token::{tokenize, Lexicon};
use crate::interp::{EnumVariants, FnDef, Interpreter, SolvedFnDef, StructFields};

#[derive(Debug, Clone, Default)]
pub struct ModuleExports {
    pub vars: crate::interp::Vars,
    pub fns: HashMap<String, FnDef>,
    pub solved_fns: HashMap<String, SolvedFnDef>,
    pub methods: HashMap<(String, String), FnDef>,
    pub structs: HashMap<String, StructFields>,
    pub enums: HashMap<String, EnumVariants>,
    pub traits: HashMap<String, Vec<String>>,
    pub trait_impls: HashMap<String, Vec<String>>,
    pub docs: HashMap<String, Doc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UseDecl {
    pub segments: Vec<String>,
    pub wildcard: bool,
    pub alias: Option<String>,
}

impl UseDecl {
    /// the name this declaration binds locally.
    pub fn bound_name(&self) -> Option<&str> {
        if self.wildcard { return None; }
        match &self.alias {
            Some(name) => Some(name.as_str()),
            None => self.segments.last().map(|s| s.as_str()),
        }
    }

    pub fn root(&self) -> &str {
        self.segments.first().map(|s| s.as_str()).unwrap_or("")
    }
}

impl Interpreter {
    pub fn exports(&self) -> ModuleExports {
        ModuleExports {
            vars: self.vars.clone(),
            fns: self.fns.clone(),
            solved_fns: self.solved_fns.clone(),
            methods: self.methods.clone(),
            structs: self.structs.clone(),
            enums: self.enums.clone(),
            traits: self.traits.clone(),
            trait_impls: self.trait_impls.clone(),
            docs: self.docs.clone(),
        }
    }

    /// imports every binding from exports into the current scope.
    pub fn import_all(&mut self, exports: &ModuleExports) {
        self.redefined();
        for (name, val) in &exports.vars {
            self.vars.insert(name.clone(), val.clone());
        }
        for (name, fndef) in &exports.fns {
            self.fns.insert(name.clone(), fndef.clone());
        }
        for (name, def) in &exports.solved_fns {
            self.solved_fns.insert(name.clone(), def.clone());
        }
        for (key, fndef) in &exports.methods {
            self.methods.insert(key.clone(), fndef.clone());
        }
        for (name, fields) in &exports.structs {
            self.structs.insert(name.clone(), fields.clone());
        }
        for (name, variants) in &exports.enums {
            self.enums.insert(name.clone(), variants.clone());
        }
        for (name, reqs) in &exports.traits {
            self.traits.insert(name.clone(), reqs.clone());
        }
        for (trait_name, types) in &exports.trait_impls {
            for type_name in types {
                self.record_impl(trait_name, type_name);
            }
        }
        for (name, doc) in &exports.docs {
            self.docs.insert(name.clone(), doc.clone());
        }
    }

    pub fn import_item(&mut self, exports: &ModuleExports, item: &str) -> bool {
        self.redefined();
        let mut found = false;
        if let Some(val) = exports.vars.get(item) {
            self.vars.insert(item.to_string(), val.clone());
            found = true;
        }
        if let Some(fndef) = exports.fns.get(item) {
            self.fns.insert(item.to_string(), fndef.clone());
            found = true;
        }
        if let Some(def) = exports.solved_fns.get(item) {
            self.solved_fns.insert(item.to_string(), def.clone());
            found = true;
        }
        for (key, fndef) in &exports.methods {
            if key.0 == item {
                self.methods.insert(key.clone(), fndef.clone());
                found = true;
            }
        }
        if let Some(fields) = exports.structs.get(item) {
            self.structs.insert(item.to_string(), fields.clone());
            found = true;
        }
        if let Some(variants) = exports.enums.get(item) {
            self.enums.insert(item.to_string(), variants.clone());
            found = true;
        }
        if let Some(reqs) = exports.traits.get(item) {
            self.traits.insert(item.to_string(), reqs.clone());
            found = true;
        }
        for type_name in exports.trait_impls.get(item).into_iter().flatten() {
            self.record_impl(item, type_name);
        }
        for (key, doc) in &exports.docs {
            let owner = key.split("::").next().unwrap_or(key);
            if owner == item {
                self.docs.insert(key.clone(), doc.clone());
            }
        }
        found
    }
}

pub fn extract_use_declarations(text: &str) -> Vec<UseDecl> {
    let mut decls = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("use ") {
            continue;
        }
        let Ok(tokens) = tokenize(trimmed, Lexicon::default()) else { continue };
        let mut parser = Parser::new(tokens);
        if let Ok(Stmt::Use(segments, wildcard, alias)) = parser.parse_use() {
            decls.push(UseDecl { segments, wildcard, alias });
        }
    }
    decls
}

impl Interpreter {
    /// loads a module from disk via the path registry.
    pub fn load_module(&mut self, segments: &[&str], item: Option<&str>) -> Result<(), String> {
        let path = self.resolve_module_path(segments)
            .ok_or_else(|| format!("module '{}' not in path registry", segments.join("::")))?;
        let source = read_module_source(&path)
            .map_err(|e| format!("loading '{}': {}", path.display(), e))?;
        let exports = self.exec_in_subinterp(&source)?;
        self.record_module_doc(segments, &source);
        match item {
            None | Some("*") => self.import_all(&exports),
            Some(name) => {
                if !self.import_item(&exports, name) {
                    return Err(format!("'{}' not exported by '{}'", name, segments.join("::")));
                }
            }
        }
        Ok(())
    }

    pub fn try_load_submodule(&mut self, segments: &[&str]) -> Result<bool, String> {
        let path = match self.resolve_module_path(segments) {
            Some(p) => p,
            None => return Ok(false),
        };
        let source = match read_module_source(&path) {
            Ok(s) => s,
            Err(_) => return Ok(false),
        };
        let exports = self.exec_in_subinterp(&source)?;
        self.record_module_doc(segments, &source);
        self.import_all(&exports);
        Ok(true)
    }

    fn exec_in_subinterp(&self, source: &str) -> Result<ModuleExports, String> {
        let mut sub = Interpreter::new();
        sub.module_paths = self.module_paths.clone();
        sub.extended = self.extended.clone();
        sub.shared = std::cell::RefCell::new(self.shared.borrow().clone());
        sub.limits = self.limits;
        sub.exec(source).map_err(|d| d.to_string())?;
        Ok(sub.exports())
    }
}

pub const EXTENSION: &str = "a";

const ARCHIVE_MAGIC: &[u8] = b"!<arch>\n";

pub fn is_cord(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some(EXTENSION) && path.is_file() && !is_archive(path)
}

fn is_archive(path: &Path) -> bool {
    use std::io::Read;
    let mut start = [0u8; ARCHIVE_MAGIC.len()];
    std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut start)).is_ok() && start == ARCHIVE_MAGIC
}

/// reads a resolved module path as itself, its `.a` sibling, or its directory's `mod.a`.
pub fn read_module_source(path: &Path) -> std::io::Result<String> {
    if path.is_file() {
        return std::fs::read_to_string(path);
    }
    let sibling = path.with_extension(EXTENSION);
    if is_cord(&sibling) {
        return std::fs::read_to_string(&sibling);
    }
    if path.is_dir() {
        let mod_file = path.join("mod").with_extension(EXTENSION);
        if is_cord(&mod_file) {
            return std::fs::read_to_string(&mod_file);
        }
        let mut entries: Vec<PathBuf> = std::fs::read_dir(path)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| is_cord(p))
            .collect();
        entries.sort();
        if entries.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("no .{EXTENSION} files under {}", path.display()),
            ));
        }
        let mut combined = String::new();
        for e in entries {
            combined.push_str(&std::fs::read_to_string(&e)?);
            combined.push('\n');
        }
        return Ok(combined);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("no module source at {}", path.display()),
    ))
}
