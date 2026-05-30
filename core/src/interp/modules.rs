use std::collections::HashMap;

use crate::interp::ast::Stmt;
use crate::interp::parse::Parser;
use crate::interp::token::tokenize;
use crate::interp::value::Value;
use crate::interp::{FnDef, Interpreter, SolvedFnDef};

#[derive(Debug, Clone, Default)]
pub struct ModuleExports {
    pub vars: HashMap<String, Value>,
    pub fns: HashMap<String, FnDef>,
    pub solved_fns: HashMap<String, SolvedFnDef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UseDecl {
    pub module: String,
    pub item: Option<String>,
}

impl Interpreter {
    pub fn exports(&self) -> ModuleExports {
        ModuleExports {
            vars: self.vars.clone(),
            fns: self.fns.clone(),
            solved_fns: self.solved_fns.clone(),
        }
    }

    /// imports every binding from exports into the current scope.
    pub fn import_all(&mut self, exports: &ModuleExports) {
        for (name, val) in &exports.vars {
            self.vars.insert(name.clone(), val.clone());
        }
        for (name, fndef) in &exports.fns {
            self.fns.insert(name.clone(), fndef.clone());
        }
        for (name, def) in &exports.solved_fns {
            self.solved_fns.insert(name.clone(), def.clone());
        }
    }

    pub fn import_item(&mut self, exports: &ModuleExports, item: &str) -> bool {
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
        let Ok(tokens) = tokenize(trimmed, false) else { continue };
        let mut parser = Parser::new(tokens);
        if let Ok(Stmt::Use(module, item)) = parser.parse_use() {
            decls.push(UseDecl { module, item });
        }
    }
    decls
}
