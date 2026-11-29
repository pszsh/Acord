use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub(crate) mod ast;
pub(crate) mod builtins;
pub(crate) mod cas;
pub(crate) mod diagnostic;
pub(crate) mod docs;
pub mod enables;
pub mod errors;
pub(crate) mod eval;
pub(crate) mod formulas;
pub(crate) mod hooks;
pub(crate) mod jit;
pub mod limits;
pub(crate) mod methods;
pub(crate) mod module_paths;
pub(crate) mod modules;
pub(crate) mod parse;
pub mod powi;
pub(crate) mod ring;
pub(crate) mod spice;
pub mod stack;
pub(crate) mod tables;
pub(crate) mod token;
pub(crate) mod tree;
pub(crate) mod types;
pub(crate) mod unparse;
pub(crate) mod value;
pub(crate) mod value_tower;

pub use ast::{assigned_root, path_links, path_root, CellRefTarget, Doc, Expr, LambdaDef, Op, PathLink, Stmt};
pub use builtins::{builtin_claims, builtin_on_values, seed_rng, sorted_by_keys};
pub use diagnostic::{Diagnostic, Span};
pub use eval::{index_slot, is_complex_annotation, iteration_items, write_path, write_through, Frame, Step};
pub use docs::inner_doc;
pub use types::{held_annotation, is_known_type, value_is_kind};
pub use value_tower::{big_integer, integer_of, make_complex, whole_number};
pub use formulas::{parse_formula, parse_formula_with, FormulaRef, ParsedFormula};
pub use hooks::{DisplayFormat, InterpreterHook};
pub use jit::{
    definition_fingerprints, definition_hash, definition_name, dirty_definitions, fn_identity,
    is_pure_numeric_body, typed_higher, CompiledDispatch, CompiledTypes, TypedHigher, DISPATCH_BUILTINS, PURE_BUILTINS, VALUE_BUILTINS,
};
pub use module_paths::ModuleRegistry;
pub use modules::{extract_use_declarations, read_module_source, ModuleExports, UseDecl};
pub use parse::{parse_program, Parser};
pub use powi::pow_f64;
pub use ring::RingBuf;
pub use tables::{display_addr, parse_cell_address};
pub use token::{lex_source, tokenize, InlineDoc, Lexed, Lexicon, Token, TokenKind};
pub use tree::{Act, Lead, NodeAction, Role, Tree, TreeNode};
pub use value::{builtin_constant, display_value_with_type, format_number, ExternHandle, Notation, Value, Vars, TYPE_TAG};

pub fn value_source(v: &Value) -> Option<String> {
    unparse::value_source(v).ok()
}

use hooks::HookList;
use tables::{coerce_cell_value, rows_to_value};

#[derive(Clone, Debug)]
pub struct FnDef {
    pub(crate) params: Vec<(String, Option<String>)>,
    pub(crate) return_type: Option<String>,
    pub(crate) body: Vec<Stmt>,
    pub(crate) identity: u64,
}

impl FnDef {
    pub(crate) fn new(params: Vec<(String, Option<String>)>, return_type: Option<String>, body: Vec<Stmt>) -> FnDef {
        let identity = jit::fn_identity(&params, return_type.as_deref(), &body);
        FnDef { params, return_type, body, identity }
    }
}

#[derive(Clone, Debug)]
pub struct SolvedFnDef {
    pub(crate) source_fn: String,
    pub(crate) solve_param_idx: usize,
    pub(crate) new_params: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TableWrite {
    pub table_key: String,
    pub cell: (u32, u32),
    pub value: String,
}

pub(crate) type VarTypes = value::Shared<String>;

pub(crate) type CustomBuiltin = Rc<dyn Fn(&mut Interpreter, &[Value]) -> Result<Value, String>>;

pub type StructFields = Vec<(String, Option<String>)>;

pub type EnumVariants = Vec<String>;

pub struct Interpreter {
    pub(crate) vars: Vars,
    pub(crate) var_types: VarTypes,
    pub(crate) fns: HashMap<String, FnDef>,
    pub(crate) solved_fns: HashMap<String, SolvedFnDef>,
    pub(crate) return_slot: Option<Value>,
    pub(crate) globals: Option<Frame>,
    pub(crate) nested_fns: Vec<(String, Option<FnDef>)>,
    pub(crate) custom_builtins: HashMap<String, CustomBuiltin>,
    pub(crate) tables: HashMap<String, Vec<Vec<String>>>,
    pub(crate) current_table: Option<String>,
    pub(crate) current_block: Option<String>,
    pub(crate) table_writes: Vec<TableWrite>,
    pub(crate) methods: HashMap<(String, String), FnDef>,
    pub(crate) structs: HashMap<String, StructFields>,
    pub(crate) enums: HashMap<String, EnumVariants>,
    pub(crate) traits: HashMap<String, Vec<String>>,
    pub(crate) trait_impls: HashMap<String, Vec<String>>,
    pub(crate) hooks: HookList,
    pub(crate) shared: RefCell<HashMap<TypeId, Rc<dyn Any>>>,
    pub(crate) module_paths: Rc<RefCell<ModuleRegistry>>,
    pub(crate) compiled: Option<Rc<dyn jit::CompiledDispatch>>,
    pub(crate) crate_aliases: HashMap<String, Vec<String>>,
    pub(crate) docs: HashMap<String, ast::Doc>,
    pub(crate) public: std::collections::HashSet<String>,
    pub(crate) module_docs: HashMap<String, crate::docgen::ModuleDoc>,
    pub(crate) limits: limits::Limits,
    pub(crate) stops_at_error: bool,
    pub(crate) document_dir: Option<std::path::PathBuf>,
    pub(crate) enables: Vec<bool>,
    pub(crate) consts: std::collections::HashSet<String>,
    pub(crate) floats: parse::Floats,
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

impl Interpreter {
    pub fn new() -> Self {
        Interpreter {
            vars: Vars::new(),
            var_types: VarTypes::new(),
            fns: HashMap::new(),
            solved_fns: HashMap::new(),
            return_slot: None,
            globals: None,
            nested_fns: Vec::new(),
            custom_builtins: HashMap::new(),
            tables: HashMap::new(),
            current_table: None,
            current_block: None,
            table_writes: Vec::new(),
            methods: HashMap::new(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            traits: HashMap::new(),
            trait_impls: HashMap::new(),
            hooks: HookList::new(),
            shared: RefCell::new(HashMap::new()),
            module_paths: Rc::new(RefCell::new(ModuleRegistry::new())),
            compiled: None,
            crate_aliases: HashMap::new(),
            docs: HashMap::new(),
            public: std::collections::HashSet::new(),
            module_docs: HashMap::new(),
            limits: limits::Limits::default(),
            stops_at_error: false,
            document_dir: None,
            enables: enables::defaults(),
            consts: std::collections::HashSet::new(),
            floats: parse::Floats::default(),
        }
    }

    pub fn set_limits(&mut self, limits: limits::Limits) {
        self.limits = limits;
    }

    pub fn enabled(&self, name: &str) -> bool {
        enables::index_of(name).is_some_and(|at| self.enables[at])
    }

    pub fn set_enabled(&mut self, name: &str, on: bool) -> Result<(), String> {
        let at = enables::index_of(name).ok_or_else(|| errors::unknown_enable(name))?;
        self.switch(at, on);
        Ok(())
    }

    pub fn switch(&mut self, at: usize, on: bool) {
        enables::set(&mut self.enables, at, on);
    }

    pub(crate) fn on(&self, at: usize) -> bool {
        self.enables[at]
    }

    pub fn enable_page(&self, term: &str) -> Option<String> {
        let (_, name) = enables::directive(term)?;
        let at = enables::index_of(name)?;
        Some(enables::page(at, self.enables[at]))
    }

    pub fn has_custom_builtin(&self, name: &str) -> bool {
        self.custom_builtins.contains_key(name)
    }

    pub fn reaches_builtin(&self, name: &str) -> bool {
        !self.custom_builtins.contains_key(name)
            && !self.fns.contains_key(name)
            && !self.solved_fns.contains_key(name)
            && !self.crate_aliases.contains_key(name)
            && !self.hooks.hooks.iter().any(|hook| hook.takes_call(name))
    }

    pub fn definition_identity(&self, name: &str) -> Option<u64> {
        match name.split_once("::") {
            Some((type_name, method)) => {
                self.methods.get(&(type_name.to_string(), method.to_string())).map(|f| f.identity)
            }
            None => self.fns.get(name).map(|f| f.identity),
        }
    }

    pub fn limits(&self) -> limits::Limits {
        self.limits
    }

    pub(crate) fn check_ring(&self, slots: u64) -> Result<(), String> {
        match self.limits.iterations {
            Some(max) if slots > max as u64 => Err(errors::ring_too_large(slots)),
            _ => Ok(()),
        }
    }

    pub(crate) fn check_range(&self, start: i64, end: i64) -> Result<(), String> {
        let elements = end.saturating_sub(start).max(0) as u64;
        match self.limits.iterations {
            Some(max) if elements > max as u64 => Err(errors::range_too_large(elements)),
            _ => Ok(()),
        }
    }

    /// parses with this interpreter's lexicon and hooks, the way `exec` does. A host that adds
    /// syntax through `try_parse_stmt` or `rewrite_tokens` needs this rather than the free
    /// `parse_program`, which knows only the base language.
    pub fn parse_program_with_hooks(&self, source: &str) -> Result<Vec<Stmt>, Diagnostic> {
        let lexed = lex_source(source, self.program_lexicon(source))?;
        let inline_docs = lexed.inline_docs;
        let mut tokens = lexed.tokens;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens(&mut tokens);
        }
        Parser::with_hooks(tokens, hooks_snapshot).with_inline_docs(inline_docs).parse_program()
    }

    /// parses for compilation: same lexicon and hooks, but each hook's compile-context rewrite.
    pub fn parse_program_for_compile(&self, source: &str) -> Result<Vec<Stmt>, Diagnostic> {
        let lexed = lex_source(source, self.program_lexicon(source))?;
        let inline_docs = lexed.inline_docs;
        let mut tokens = lexed.tokens;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens_compiled(&mut tokens);
        }
        Parser::with_hooks(tokens, hooks_snapshot).with_inline_docs(inline_docs).parse_program()
    }

    fn program_lexicon(&self, source: &str) -> token::Lexicon {
        let declared = token::Lexicon::for_source(source);
        let enabled = self.lexicon();
        token::Lexicon {
            spice: declared.spice || enabled.spice,
            exact: declared.exact || enabled.exact,
        }
    }

    /// the registered hooks, in resolved order.
    pub fn hooks_snapshot(&self) -> Vec<Rc<dyn InterpreterHook>> {
        self.hooks.hooks.clone()
    }

    pub fn add_crate_alias(&mut self, name: &str, path: Vec<String>) {
        self.crate_aliases.insert(name.to_string(), path);
    }

    pub fn name_already_taken(&self, name: &str) -> Option<String> {
        if builtins::is_builtin(name) {
            return Some(format!("cord::{}", name));
        }
        for hook in &self.hooks.hooks {
            if hook.provides().contains(&name) {
                return Some(hook.name().to_string());
            }
        }
        None
    }

    pub fn crate_alias(&self, name: &str) -> Option<&[String]> {
        self.crate_aliases.get(name).map(|v| v.as_slice())
    }

    pub fn set_compiled_dispatch(&mut self, dispatch: Rc<dyn jit::CompiledDispatch>) {
        self.compiled = Some(dispatch);
    }

    pub fn clear_compiled_dispatch(&mut self) {
        self.compiled = None;
    }

    /// shared module registry handle.
    pub fn module_registry(&self) -> Rc<RefCell<ModuleRegistry>> {
        self.module_paths.clone()
    }

    /// registers a top-level module name.
    pub fn add_module_path<P: Into<std::path::PathBuf>>(&self, name: &str, path: P) {
        self.module_paths.borrow_mut().add(name, path);
    }

    /// registers a sub-namespace path override under a top-level name.
    pub fn add_module_subpath<P: Into<std::path::PathBuf>>(&self, parent: &str, name: &str, path: P) {
        self.module_paths.borrow_mut().add_sub(parent, name, path);
    }

    /// resolves a use path through the registry.
    pub fn resolve_module_path(&self, segments: &[&str]) -> Option<std::path::PathBuf> {
        self.module_paths.borrow().resolve(segments)
    }

    pub fn list_module_paths(&self) -> Vec<(String, std::path::PathBuf)> {
        self.module_paths.borrow().list_top()
    }

    pub fn list_module_subpaths(&self) -> Vec<(String, String, std::path::PathBuf)> {
        self.module_paths.borrow().list_sub()
    }

    /// registers immediate sub-directories under `dir` as top-level module names.
    pub fn scan_module_dir(&self, dir: &std::path::Path) -> std::io::Result<usize> {
        self.module_paths.borrow_mut().scan_dir(dir)
    }

    /// registers a plugin-defined hook.
    pub fn register_hook(&mut self, hook: Rc<dyn InterpreterHook>) -> Result<(), String> {
        self.hooks.register(hook)
    }

    /// publishes a typed value into the cross-hook shared-state map.
    pub fn provide<T: Any + 'static>(&self, val: Rc<T>) {
        self.shared.borrow_mut().insert(TypeId::of::<T>(), val);
    }

    /// retrieves a previously-provided typed shared value.
    pub fn shared<T: Any + 'static>(&self) -> Option<Rc<T>> {
        let any = self.shared.borrow().get(&TypeId::of::<T>()).cloned()?;
        any.downcast::<T>().ok()
    }

    /// hook (name, priority) pairs in resolved order.
    pub fn list_hooks(&self) -> Vec<(String, i32)> {
        self.hooks.hooks.iter()
            .map(|h| (h.name().to_string(), h.priority()))
            .collect()
    }

    /// first hook with a line-classification verdict.
    pub fn hook_classify_line(&self, trimmed: &str) -> Option<bool> {
        for h in &self.hooks.hooks {
            if let Some(v) = h.classify_line(trimmed) { return Some(v); }
        }
        None
    }

    /// first hook to name a custom binding line.
    pub fn hook_eval_binding_name(&self, trimmed: &str) -> Option<String> {
        for h in &self.hooks.hooks {
            if let Some(v) = h.eval_binding_name(trimmed) { return Some(v); }
        }
        None
    }

    /// hook-aware Value rendering for inline/table/tree formats.
    pub fn page_parts_of(&self, v: &Value) -> Option<Vec<crate::docgen::PageSpan>> {
        match v {
            Value::Fn(f) => match f.as_ref() {
                value::FnRef::Named(name) => self.page_parts(name),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn page_of(&self, v: &Value) -> Option<String> {
        match v {
            Value::Fn(f) => match f.as_ref() {
                value::FnRef::Named(name) => self.doc(name),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn render_value(&self, v: &Value, fmt: DisplayFormat) -> Value {
        if let Some(page) = self.page_of(v) {
            return Value::Str(page);
        }
        if let Value::Extern(h) = v {
            for hook in &self.hooks.hooks {
                if let Some(rendered) = hook.display_extern(h, fmt) {
                    return rendered;
                }
            }
        }
        v.clone()
    }

    pub fn notation(&self) -> Notation {
        match (self.on(enables::SCINOTE), self.on(enables::SPICE)) {
            (true, _) => Notation::Scientific,
            (false, true) => Notation::Metric,
            (false, false) => Notation::Plain,
        }
    }

    pub fn render_tree(&self, v: &Value) -> Tree {
        if let Value::Extern(h) = v {
            for hook in &self.hooks.hooks {
                if let Some(mut built) = hook.build_tree(h) {
                    built.refuse_undeclared(hook.acts());
                    return built;
                }
                if let Some(rendered) = hook.display_extern(h, DisplayFormat::Tree) {
                    return tree::shape(&rendered);
                }
            }
        }
        tree::shape(v)
    }

    pub fn display_value(&self, v: &Value, fmt: DisplayFormat) -> String {
        self.render_value(v, fmt).shown(self.notation())
    }

    /// hook-aware Value materialization for variable binding.
    pub fn clone_value(&self, v: &Value) -> Value {
        if let Value::Extern(h) = v {
            for hook in &self.hooks.hooks {
                if let Some(cloned) = hook.clone_extern(h) {
                    return cloned;
                }
            }
        }
        v.clone()
    }

    /// registers a table's contents under name (lowercased).
    pub fn register_table(&mut self, name: &str, rows: Vec<Vec<String>>) {
        self.tables.insert(name.to_lowercase(), rows);
    }

    /// sets the default table anchor for bare cell refs.
    pub fn set_current_table(&mut self, name: Option<&str>) {
        self.current_table = name.map(|s| s.to_lowercase());
    }

    /// sets the default block anchor for unqualified table names.
    pub fn set_current_block(&mut self, name: Option<&str>) {
        self.current_block = name.map(|s| s.to_lowercase());
    }

    /// drains cell writes accumulated during the last evaluation pass.
    pub fn drain_table_writes(&mut self) -> Vec<TableWrite> {
        std::mem::take(&mut self.table_writes)
    }

    /// unlogged raw cell overwrite.
    pub fn write_cell_raw(&mut self, name: &str, col: u32, row: u32, value: &str) {
        let key = name.to_lowercase();
        if let Some(rows) = self.tables.get_mut(&key) {
            let r = row as usize;
            let c = col as usize;
            while rows.len() <= r { rows.push(Vec::new()); }
            while rows[r].len() <= c { rows[r].push(String::new()); }
            rows[r][c] = value.to_string();
        }
    }

    /// resolves a (block, table) pair to a registered table key.
    pub(crate) fn resolve_table_key(&self, block: Option<&str>, table: Option<&str>) -> Option<String> {
        match (block, table) {
            (Some(b), Some(t)) => {
                let key = format!("{}::{}", b.to_lowercase(), t.to_lowercase());
                if self.tables.contains_key(&key) { Some(key) } else { None }
            }
            (None, Some(t)) => {
                let bare = t.to_lowercase();
                if self.tables.contains_key(&bare) { return Some(bare); }
                if let Some(ref b) = self.current_block {
                    let qualified = format!("{}::{}", b, bare);
                    if self.tables.contains_key(&qualified) { return Some(qualified); }
                }
                None
            }
            (None, None) => {
                self.current_table.clone().filter(|k| self.tables.contains_key(k))
            }
            (Some(_), None) => None,
        }
    }

    /// lenient (block, table) key resolution.
    pub(crate) fn resolve_table_key_lenient(&self, block: Option<&str>, table: Option<&str>) -> Option<String> {
        match (block, table) {
            (Some(b), Some(t)) => Some(format!("{}::{}", b.to_lowercase(), t.to_lowercase())),
            (None, Some(t)) => {
                self.resolve_table_key(block, Some(t))
                    .or_else(|| Some(t.to_lowercase()))
            }
            (None, None) => self.current_table.clone(),
            (Some(_), None) => None,
        }
    }

    pub(crate) fn read_cell(&self, block: Option<&str>, table: Option<&str>, col: u32, row: u32) -> Result<Value, String> {
        let key = self.resolve_table_key(block, table)
            .ok_or_else(|| "cell ref with no table".to_string())?;
        let rows = self.tables.get(&key)
            .ok_or_else(|| format!("unknown table '{}'", key))?;
        let cell = rows.get(row as usize)
            .and_then(|r| r.get(col as usize))
            .ok_or_else(|| format!("cell {} out of bounds in '{}'", display_addr(col, row), key))?;
        Ok(coerce_cell_value(cell))
    }

    pub(crate) fn read_whole(&self, block: Option<&str>, table: Option<&str>) -> Result<Value, String> {
        let key = self.resolve_table_key(block, table)
            .ok_or_else(|| "table ref with no name".to_string())?;
        let rows = self.tables.get(&key)
            .ok_or_else(|| format!("unknown table '{}'", key))?;
        Ok(rows_to_value(rows))
    }

    pub(crate) fn read_range(&self, block: Option<&str>, table: Option<&str>,
                  c0: u32, r0: u32, c1: u32, r1: u32) -> Result<Value, String> {
        let key = self.resolve_table_key(block, table)
            .ok_or_else(|| "range ref with no table".to_string())?;
        let rows = self.tables.get(&key)
            .ok_or_else(|| format!("unknown table '{}'", key))?;
        let (cmin, cmax) = if c0 <= c1 { (c0, c1) } else { (c1, c0) };
        let (rmin, rmax) = if r0 <= r1 { (r0, r1) } else { (r1, r0) };
        let cells = (i64::from(rmax - rmin) + 1) * (i64::from(cmax - cmin) + 1);
        self.check_range(0, cells)?;
        let mut out_rows = Vec::with_capacity((rmax - rmin + 1) as usize);
        for r in rmin..=rmax {
            let src_row = rows.get(r as usize);
            let mut out_row = Vec::with_capacity((cmax - cmin + 1) as usize);
            for c in cmin..=cmax {
                let cell = src_row.and_then(|row| row.get(c as usize))
                    .map(|s| s.as_str())
                    .unwrap_or("");
                out_row.push(coerce_cell_value(cell));
            }
            out_rows.push(Value::Array(out_row));
        }
        Ok(Value::Array(out_rows))
    }

    pub fn exec(&mut self, line: &str) -> Result<Option<Value>, Diagnostic> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        for line in trimmed.lines() {
            if let Some((on, name)) = enables::directive(line) {
                let _ = self.set_enabled(name, on);
            }
        }
        let lexed = lex_source(trimmed, self.lexicon())?;
        let inline_docs = lexed.inline_docs;
        let mut tokens = lexed.tokens;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens(&mut tokens);
        }
        let mut parser = Parser::with_hooks(tokens, hooks_snapshot)
            .with_inline_docs(inline_docs)
            .with_consts(self.consts.clone())
            .with_floats(self.floats.clone());
        let stmts = parser.parse_program_spanned()?;
        self.floats = parser.floats();
        let mut last = Value::Void;
        for (stmt, span) in stmts {
            last = self.exec_stmt(&stmt, 0).map_err(|e| Diagnostic::spanned(e, span))?;
        }
        match last {
            Value::Void => Ok(None),
            v => Ok(Some(v)),
        }
    }

    /// evaluates a pre-parsed cell formula against the current scope.
    pub fn eval_formula(&mut self, f: &ParsedFormula) -> Result<Value, String> {
        self.eval_expr(&f.ast, 0)
    }

    pub fn eval(&mut self, expr: &str) -> Result<Value, Diagnostic> {
        let trimmed = expr.trim();
        if trimmed.is_empty() {
            return Err("empty expression".into());
        }
        let lexed = lex_source(trimmed, self.lexicon())?;
        let inline_docs = lexed.inline_docs;
        let mut tokens = lexed.tokens;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens(&mut tokens);
        }
        let mut parser = Parser::with_hooks(tokens, hooks_snapshot).with_inline_docs(inline_docs).with_floats(self.floats.clone());
        let e = parser.parse_line_expr()?;
        self.eval_expr(&e, 0).map_err(|msg| Diagnostic::spanned(msg, Span::new(0, trimmed.len())))
    }

    pub fn lexicon(&self) -> token::Lexicon {
        token::Lexicon { spice: self.on(enables::SPICE), exact: self.on(enables::BIGNUM) }
    }

    pub fn units_enabled(&self) -> bool {
        self.on(enables::SPICE) || self.on(enables::SI)
    }

    pub fn struct_fields(&self, name: &str) -> Option<&StructFields> {
        self.structs.get(name)
    }

    pub fn declared_structs(&self) -> impl Iterator<Item = (&String, &StructFields)> {
        self.structs.iter()
    }

    pub fn enum_variants(&self, name: &str) -> Option<&EnumVariants> {
        self.enums.get(name)
    }

    /// installs an embedder-side builtin.
    pub fn register_builtin<F>(&mut self, name: &str, handler: F)
    where
        F: Fn(&mut Interpreter, &[Value]) -> Result<Value, String> + 'static,
    {
        self.custom_builtins.insert(name.to_string(), Rc::new(handler));
    }

    /// removes a registered builtin.
    pub fn unregister_builtin(&mut self, name: &str) {
        self.custom_builtins.remove(name);
    }

    /// binds a value to a name.
    pub fn set_var(&mut self, name: &str, value: Value) {
        self.vars.insert(name.to_string(), value);
    }

    /// value bound to a name.
    pub fn set_document_dir(&mut self, dir: &std::path::Path) {
        self.document_dir = Some(dir.to_path_buf());
    }

    pub fn stop_at_first_error(&mut self) {
        self.stops_at_error = true;
    }

    pub fn has_var(&self, name: &str) -> bool {
        self.vars.contains_key(name)
    }

    pub fn get_var(&self, name: &str) -> Option<Value> {
        self.vars.get(name).cloned()
    }

    /// function call with pre-evaluated Values.
    pub fn call(&mut self, fn_name: &str, args: &[Value]) -> Result<Value, String> {
        let tmps: Vec<String> = (0..args.len()).map(|i| format!("call arg {}", i)).collect();
        let saved: Vec<Option<Value>> = tmps.iter().zip(args.iter())
            .map(|(t, v)| self.vars.insert(t.clone(), v.clone()))
            .collect();
        let arg_exprs: Vec<Expr> = tmps.iter().map(|t| Expr::Ident(t.clone())).collect();
        let result = self.eval_call(fn_name, &arg_exprs, 0);
        for (tmp, prev) in tmps.into_iter().zip(saved).rev() {
            match prev {
                Some(v) => { self.vars.insert(tmp, v); }
                None => { self.vars.remove(&tmp); }
            }
        }
        result
    }
}

// --- Public document-level evaluation API ---

pub struct InterpResult {
    pub line: usize,
    pub value: Option<Value>,
    pub format: EvalFormat,
    pub span: Option<Span>,
    pub page: Option<Vec<crate::docgen::PageSpan>>,
}

impl InterpResult {
    fn failed(&self) -> bool {
        matches!(self.value, Some(Value::Error(_)))
    }
}

fn resolve_error(base_line: usize, fragment: &str, frag_col_offset: usize, diag: &Diagnostic) -> (usize, Option<Span>) {
    let Some(s) = diag.span else { return (base_line, None); };
    let start = s.start.min(fragment.len());
    let end = s.end.min(fragment.len()).max(start);
    let before = &fragment.as_bytes()[..start];
    if before.contains(&b'\n') {
        let line = base_line + before.iter().filter(|&&b| b == b'\n').count();
        return (line, None);
    }
    let line_end = fragment[start..].find('\n').map(|p| start + p).unwrap_or(fragment.len());
    let end = end.min(line_end);
    (base_line, Some(Span::new(start + frag_col_offset, end + frag_col_offset)))
}

#[derive(Debug, Clone, PartialEq)]
pub enum EvalFormat {
    Inline,
    Table,
    Tree,
    Doc,
}

pub fn interpret_document(lines: &[(usize, &str, bool)]) -> Vec<InterpResult> {
    let mut interp = Interpreter::new();
    interpret_document_with(&mut interp, lines)
}

pub fn interpret_document_with(interp: &mut Interpreter, lines: &[(usize, &str, bool)]) -> Vec<InterpResult> {
    let mut results = Vec::new();

    let mut brace_depth: i32 = 0;
    let mut in_doc_block = false;
    let mut in_inline_doc = false;
    let mut paren_depth: i32 = 0;
    let mut block_acc: Vec<String> = Vec::new();
    let mut block_start: usize = 0;
    let mut block_lead: usize = 0;
    let mut last_idx: usize = 0;

    for &(idx, content, is_eval) in lines {
        if interp.stops_at_error && results.last().is_some_and(InterpResult::failed) {
            break;
        }
        if is_eval {
            if !block_acc.is_empty() {
                let block_text = block_acc.join("\n");
                block_acc.clear();
                brace_depth = 0;
                if let Err(e) = interp.exec(&block_text) {
                    let (line, span) = resolve_error(block_start, &block_text, block_lead, &e);
                    results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format: EvalFormat::Inline, span, page: None });
                    continue;
                }
            }

            let trimmed = content.trim();
            let marker_len = if trimmed.starts_with("/=|") || trimmed.starts_with("/=\\") {
                3
            } else if trimmed.starts_with("/=") {
                2
            } else {
                0
            };
            let (format, expr) = match marker_len {
                3 if trimmed.starts_with("/=|") => (EvalFormat::Table, trimmed[3..].trim()),
                3 => (EvalFormat::Tree, trimmed[3..].trim()),
                2 => (EvalFormat::Inline, trimmed[2..].trim()),
                _ => (EvalFormat::Inline, trimmed),
            };
            if expr.is_empty() {
                results.push(InterpResult { line: idx, value: Some(Value::Error("empty expression".into())), format, span: None, page: None });
                continue;
            }
            let lead = content.len() - content.trim_start().len();
            let inner_lead = trimmed[marker_len..].len() - trimmed[marker_len..].trim_start().len();
            let frag_col_offset = lead + marker_len + inner_lead;
            match interp.eval(expr) {
                Ok(val) => match (&format, interp.page_of(&val)) {
                    (EvalFormat::Inline, Some(page)) => results.push(InterpResult {
                        line: idx,
                        page: interp.page_parts_of(&val),
                        value: Some(Value::Str(page)),
                        format: EvalFormat::Doc,
                        span: None,
                    }),
                    _ => results.push(InterpResult { line: idx, value: Some(val), format, span: None, page: None }),
                },
                Err(e) => match interp.doc_value(expr, &format) {
                    Some(doc) => {
                        let format = match format {
                            EvalFormat::Inline => EvalFormat::Doc,
                            other => other,
                        };
                        results.push(InterpResult { line: idx, value: Some(doc), format, span: None, page: interp.page_parts(expr) })
                    }
                    None => {
                        let (line, span) = resolve_error(idx, expr, frag_col_offset, &e);
                        results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format, span, page: None });
                    }
                },
            }
        } else {
            let trimmed = content.trim();
            let lead = content.len() - content.trim_start().len();
            let opens_doc_block = trimmed.starts_with("//*");
            let is_doc_line = trimmed.starts_with("///") || in_doc_block || opens_doc_block;
            if opens_doc_block { in_doc_block = true; }
            if in_doc_block && trimmed.contains("*//") { in_doc_block = false; }
            let was_in_inline_doc = in_inline_doc;
            if trimmed.matches("\\\\\\").count() % 2 == 1 { in_inline_doc = !in_inline_doc; }
            let (braces, parens) = crate::doc::delimiter_delta(trimmed, was_in_inline_doc);
            let spans_inline_doc = was_in_inline_doc || in_inline_doc;
            let closed_inline_doc = was_in_inline_doc && !in_inline_doc;
            let docs_waiting = brace_depth == 0 && !block_acc.is_empty();

            if docs_waiting && idx != last_idx + 1 {
                block_acc.clear();
            }
            last_idx = idx;

            if brace_depth == 0 && is_doc_line {
                if block_acc.is_empty() {
                    block_start = idx;
                    block_lead = lead;
                }
                block_acc.push(trimmed.to_string());
            } else if brace_depth > 0 || paren_depth > 0 || !block_acc.is_empty() || spans_inline_doc {
                if block_acc.is_empty() {
                    block_start = idx;
                    block_lead = lead;
                }
                block_acc.push(trimmed.to_string());
                brace_depth = (brace_depth + braces).max(0);
                paren_depth = (paren_depth + parens).max(0);
                if brace_depth == 0 && paren_depth == 0 && !in_inline_doc && !closed_inline_doc {
                    let block_text = block_acc.join("\n");
                    block_acc.clear();
                    if let Err(e) = interp.exec(&block_text) {
                        let (line, span) = resolve_error(block_start, &block_text, block_lead, &e);
                        results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format: EvalFormat::Inline, span, page: None });
                    }
                }
            } else if braces > 0 || parens > 0 {
                block_start = idx;
                block_lead = lead;
                block_acc.push(trimmed.to_string());
                brace_depth = braces;
                paren_depth = parens;
            } else {
                if let Err(e) = interp.exec(trimmed) {
                    let (line, span) = resolve_error(idx, trimmed, lead, &e);
                    results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format: EvalFormat::Inline, span, page: None });
                }
            }
        }
    }

    results
}

#[cfg(test)]
mod tests;
