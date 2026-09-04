use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub(crate) mod ast;
pub(crate) mod builtins;
pub(crate) mod cas;
pub(crate) mod diagnostic;
pub(crate) mod eval;
pub(crate) mod formulas;
pub(crate) mod hooks;
pub(crate) mod jit;
pub(crate) mod methods;
pub(crate) mod module_paths;
pub(crate) mod modules;
pub(crate) mod parse;
pub mod powi;
pub(crate) mod ring;
pub(crate) mod spice;
pub(crate) mod tables;
pub(crate) mod token;
pub(crate) mod types;
pub(crate) mod unparse;
pub(crate) mod value;
pub(crate) mod value_tower;

pub use ast::{CellRefTarget, Expr, LambdaDef, Op, Stmt};
pub use builtins::seed_rng;
pub use diagnostic::{Diagnostic, Span};
pub use formulas::{parse_formula, parse_formula_with, FormulaRef, ParsedFormula};
pub use hooks::{DisplayFormat, InterpreterHook};
pub use jit::{
    definition_fingerprints, definition_hash, definition_name, dirty_definitions,
    is_pure_numeric_body, CompiledDispatch,
};
pub use module_paths::ModuleRegistry;
pub use modules::{extract_use_declarations, read_module_source, ModuleExports, UseDecl};
pub use parse::{parse_program, Parser};
pub use powi::pow_f64;
pub use ring::RingBuf;
pub use tables::{display_addr, parse_cell_address};
pub use token::{tokenize, Lexicon, Token, TokenKind};
pub use value::{display_value_with_type, ExternHandle, Value, TYPE_TAG};

pub fn value_source(v: &Value) -> Option<String> {
    unparse::value_source(v).ok()
}

use hooks::HookList;
use spice::{source_enables_si, source_enables_spice};
use value_tower::source_enables_dashu;
use tables::{coerce_cell_value, rows_to_value};

pub(crate) const MAX_ITERATIONS: usize = 1_000_000;
pub(crate) const MAX_CALL_DEPTH: u32 = 1_000;

#[derive(Clone, Debug)]
pub struct FnDef {
    pub(crate) params: Vec<(String, Option<String>)>,
    pub(crate) return_type: Option<String>,
    pub(crate) body: Vec<Stmt>,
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

pub(crate) type CustomBuiltin = Rc<dyn Fn(&mut Interpreter, &[Value]) -> Result<Value, String>>;

pub type StructFields = Vec<(String, Option<String>)>;

pub struct Interpreter {
    pub(crate) vars: HashMap<String, Value>,
    pub(crate) var_types: HashMap<String, String>,
    pub(crate) fns: HashMap<String, FnDef>,
    pub(crate) solved_fns: HashMap<String, SolvedFnDef>,
    pub(crate) spice_enabled: bool,
    pub(crate) ring_enabled: bool,
    pub(crate) dashu_enabled: bool,
    pub(crate) si_enabled: bool,
    pub(crate) return_slot: Option<Value>,
    pub(crate) custom_builtins: HashMap<String, CustomBuiltin>,
    pub(crate) tables: HashMap<String, Vec<Vec<String>>>,
    pub(crate) current_table: Option<String>,
    pub(crate) current_block: Option<String>,
    pub(crate) table_writes: Vec<TableWrite>,
    pub(crate) methods: HashMap<(String, String), FnDef>,
    pub(crate) structs: HashMap<String, StructFields>,
    pub(crate) traits: HashMap<String, Vec<String>>,
    pub(crate) hooks: HookList,
    pub(crate) shared: RefCell<HashMap<TypeId, Rc<dyn Any>>>,
    pub(crate) module_paths: Rc<RefCell<ModuleRegistry>>,
    pub(crate) compiled: Option<Rc<dyn jit::CompiledDispatch>>,
    pub(crate) dispatch_safe: HashMap<String, bool>,
    pub(crate) crate_aliases: HashMap<String, Vec<String>>,
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

impl Interpreter {
    pub fn new() -> Self {
        Interpreter {
            vars: HashMap::new(),
            var_types: HashMap::new(),
            fns: HashMap::new(),
            solved_fns: HashMap::new(),
            spice_enabled: false,
            ring_enabled: false,
            dashu_enabled: false,
            si_enabled: false,
            return_slot: None,
            custom_builtins: HashMap::new(),
            tables: HashMap::new(),
            current_table: None,
            current_block: None,
            table_writes: Vec::new(),
            methods: HashMap::new(),
            structs: HashMap::new(),
            traits: HashMap::new(),
            hooks: HookList::new(),
            shared: RefCell::new(HashMap::new()),
            module_paths: Rc::new(RefCell::new(ModuleRegistry::new())),
            compiled: None,
            dispatch_safe: HashMap::new(),
            crate_aliases: HashMap::new(),
        }
    }

    /// parses with this interpreter's lexicon and hooks, the way `exec` does. A host that adds
    /// syntax through `try_parse_stmt` or `rewrite_tokens` needs this rather than the free
    /// `parse_program`, which knows only the base language.
    pub fn parse_program_with_hooks(&self, source: &str) -> Result<Vec<Stmt>, Diagnostic> {
        let mut tokens = tokenize(source, self.program_lexicon(source))?;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens(&mut tokens);
        }
        parse::Parser::with_hooks(tokens, hooks_snapshot).parse_program()
    }

    /// parses for compilation: same lexicon and hooks, but each hook's compile-context rewrite.
    pub fn parse_program_for_compile(&self, source: &str) -> Result<Vec<Stmt>, Diagnostic> {
        let mut tokens = tokenize(source, self.program_lexicon(source))?;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens_compiled(&mut tokens);
        }
        parse::Parser::with_hooks(tokens, hooks_snapshot).parse_program()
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
    pub fn render_value(&self, v: &Value, fmt: DisplayFormat) -> Value {
        if let Value::Extern(h) = v {
            for hook in &self.hooks.hooks {
                if let Some(rendered) = hook.display_extern(h, fmt) {
                    return rendered;
                }
            }
        }
        v.clone()
    }

    pub fn display_value(&self, v: &Value, fmt: DisplayFormat) -> String {
        self.render_value(v, fmt).display()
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
        if !self.spice_enabled && source_enables_spice(trimmed) {
            self.spice_enabled = true;
        }
        if !self.ring_enabled && ring::source_enables_ring(trimmed) {
            self.ring_enabled = true;
        }
        if !self.dashu_enabled && source_enables_dashu(trimmed) {
            self.dashu_enabled = true;
        }
        if !self.si_enabled && source_enables_si(trimmed) {
            self.si_enabled = true;
        }
        let mut tokens = tokenize(trimmed, self.lexicon())?;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens(&mut tokens);
        }
        let mut parser = parse::Parser::with_hooks(tokens, hooks_snapshot);
        let stmts = parser.parse_program_spanned()?;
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
        let mut tokens = tokenize(trimmed, self.lexicon())?;
        let hooks_snapshot = self.hooks.hooks.clone();
        for hook in &hooks_snapshot {
            hook.rewrite_tokens(&mut tokens);
        }
        let mut parser = parse::Parser::with_hooks(tokens, hooks_snapshot);
        let e = parser.parse_expr()?;
        self.eval_expr(&e, 0).map_err(|msg| Diagnostic::spanned(msg, Span::new(0, trimmed.len())))
    }

    pub fn lexicon(&self) -> token::Lexicon {
        token::Lexicon { spice: self.spice_enabled, exact: self.dashu_enabled }
    }

    pub fn set_spice_enabled(&mut self, on: bool) {
        self.spice_enabled = on;
    }

    pub fn spice_enabled(&self) -> bool {
        self.spice_enabled
    }

    pub fn set_ring_enabled(&mut self, on: bool) {
        self.ring_enabled = on;
    }

    pub fn ring_enabled(&self) -> bool {
        self.ring_enabled
    }

    pub fn set_dashu_enabled(&mut self, on: bool) {
        self.dashu_enabled = on;
    }

    pub fn dashu_enabled(&self) -> bool {
        self.dashu_enabled
    }

    pub fn set_si_enabled(&mut self, on: bool) {
        self.si_enabled = on;
    }

    pub fn si_enabled(&self) -> bool {
        self.si_enabled
    }

    pub fn units_enabled(&self) -> bool {
        self.spice_enabled || self.si_enabled
    }

    pub fn struct_fields(&self, name: &str) -> Option<&StructFields> {
        self.structs.get(name)
    }

    pub fn declared_structs(&self) -> impl Iterator<Item = (&String, &StructFields)> {
        self.structs.iter()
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
    pub fn get_var(&self, name: &str) -> Option<Value> {
        self.vars.get(name).cloned()
    }

    /// function call with pre-evaluated Values.
    pub fn call(&mut self, fn_name: &str, args: &[Value]) -> Result<Value, String> {
        let tmps: Vec<String> = (0..args.len()).map(|i| format!("__call_arg_{}", i)).collect();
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
}

pub fn interpret_document(lines: &[(usize, &str, bool)]) -> Vec<InterpResult> {
    let mut interp = Interpreter::new();
    interpret_document_with(&mut interp, lines)
}

pub fn interpret_document_with(interp: &mut Interpreter, lines: &[(usize, &str, bool)]) -> Vec<InterpResult> {
    let mut results = Vec::new();

    let mut brace_depth: i32 = 0;
    let mut block_acc: Vec<String> = Vec::new();
    let mut block_start: usize = 0;
    let mut block_lead: usize = 0;

    for &(idx, content, is_eval) in lines {
        if is_eval {
            if !block_acc.is_empty() {
                let block_text = block_acc.join("\n");
                block_acc.clear();
                brace_depth = 0;
                if let Err(e) = interp.exec(&block_text) {
                    let (line, span) = resolve_error(block_start, &block_text, block_lead, &e);
                    results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format: EvalFormat::Inline, span });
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
                results.push(InterpResult { line: idx, value: Some(Value::Error("empty expression".into())), format, span: None });
                continue;
            }
            let lead = content.len() - content.trim_start().len();
            let inner_lead = trimmed[marker_len..].len() - trimmed[marker_len..].trim_start().len();
            let frag_col_offset = lead + marker_len + inner_lead;
            match interp.eval(expr) {
                Ok(val) => results.push(InterpResult { line: idx, value: Some(val), format, span: None }),
                Err(e) => {
                    let (line, span) = resolve_error(idx, expr, frag_col_offset, &e);
                    results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format, span });
                }
            }
        } else {
            let trimmed = content.trim();
            let lead = content.len() - content.trim_start().len();
            let opens = trimmed.matches('{').count() as i32;
            let closes = trimmed.matches('}').count() as i32;

            if brace_depth > 0 || !block_acc.is_empty() {
                block_acc.push(trimmed.to_string());
                brace_depth += opens - closes;
                if brace_depth <= 0 {
                    let block_text = block_acc.join("\n");
                    block_acc.clear();
                    brace_depth = 0;
                    if let Err(e) = interp.exec(&block_text) {
                        let (line, span) = resolve_error(block_start, &block_text, block_lead, &e);
                        results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format: EvalFormat::Inline, span });
                    }
                }
            } else if opens > closes {
                block_start = idx;
                block_lead = lead;
                block_acc.push(trimmed.to_string());
                brace_depth = opens - closes;
            } else {
                if let Err(e) = interp.exec(trimmed) {
                    let (line, span) = resolve_error(idx, trimmed, lead, &e);
                    results.push(InterpResult { line, value: Some(Value::Error(e.to_string())), format: EvalFormat::Inline, span });
                }
            }
        }
    }

    results
}

#[cfg(test)]
mod tests;
