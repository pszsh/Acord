use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use iced_widget::markdown;

use crate::blocks;
use crate::table_block::TableBlock;
use crate::text_block::TextBlock;
use crate::text_widget::{self, Action, Cursor, Position};

use super::types::{
    Anchor, ComputedTable, ComputedTree, InlineResult, LineDiagnostic, ResultKind, TableIndex,
    EVAL_DEBOUNCE_MS, LONG_PRESS_MS,
};
use super::types::{resolve_ref_key, ERROR_PREFIX, RESULT_PREFIX};
use super::{block_editor_id, RenderMode};

const BINDING_LEAD: &str = "\n\n";
const BINDING_PREFIX: &str = "let ";

fn parse_cargo_eval(line: &str) -> Option<String> {
    let body = line.trim_start().strip_prefix("/=")?.trim_start();
    if body == "cargo" || body.starts_with("cargo ") {
        Some(body.to_string())
    } else {
        None
    }
}

const CARGO_BIN: &str = if cfg!(windows) { "cargo.exe" } else { "cargo" };

fn cargo_home() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("CARGO_HOME") {
        return Some(PathBuf::from(explicit));
    }
    let user = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(user).join(".cargo"))
}

fn cargo_path() -> PathBuf {
    if let Some(shim) = cargo_home().map(|h| h.join("bin").join(CARGO_BIN)) && shim.exists() {
        return shim;
    }
    if let Some(explicit) = std::env::var_os("CARGO") {
        return PathBuf::from(explicit);
    }
    if let Some(built_with) = option_env!("CARGO").map(PathBuf::from) && built_with.exists() {
        return built_with;
    }
    PathBuf::from(CARGO_BIN)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Spore {
    #[cfg(all(not(target_os = "ios"), feature = "spore"))]
    #[default]
    Library,
    #[cfg_attr(any(target_os = "ios", not(feature = "spore")), default)]
    Packaged,
    Global,
    At(PathBuf),
}

const SPORE_BIN: &str = if cfg!(windows) { "spore.exe" } else { "spore" };

const UNSET_FOR_SPORE: [&str; 1] = ["CARGO_TARGET_DIR"];

impl Spore {
    fn asked(&self, dir: &std::path::Path, args: &[&str]) -> Result<(bool, String), String> {
        let program = match self {
            #[cfg(all(not(target_os = "ios"), feature = "spore"))]
            Spore::Library => {
                let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
                let called = spore_cli::called(dir, &args, &UNSET_FOR_SPORE);
                return Ok((called.succeeded, called.said));
            }
            Spore::Packaged => {
                let exe = std::env::current_exe().map_err(|e| format!("the program cannot find its own executable: {e}"))?;
                let dir = exe.parent().ok_or_else(|| format!("{} sits in no directory", exe.display()))?;
                dir.join(SPORE_BIN)
            }
            Spore::Global => PathBuf::from(SPORE_BIN),
            Spore::At(path) => path.clone(),
        };
        let mut command = std::process::Command::new(&program);
        command.current_dir(dir).args(args);
        for name in UNSET_FOR_SPORE {
            command.env_remove(name);
        }
        let out = command.output().map_err(|e| format!("spore could not start from {}: {e}", program.display()))?;
        let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.push_str(&String::from_utf8_lossy(&out.stderr));
        Ok((out.status.success(), said))
    }
}

fn run_spore(spore: &Spore, dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let shown = format!("spore {}", args.join(" "));
    match spore.asked(dir, args) {
        Ok((succeeded, said)) => {
            let said = said.trim_end().to_string();
            let text = if said.is_empty() { format!("$ {shown} — ok") } else { said };
            (succeeded, text)
        }
        Err(e) => (false, format!("$ {shown} — {e}")),
    }
}

fn run_cargo(dir: &std::path::Path, cmd: &str) -> (bool, String) {
    let args: Vec<&str> = cmd.split_whitespace().skip(1).collect();
    match acord_compile::crate_shim::shim_cargo(cargo_path(), dir).args(&args).output() {
        Ok(o) => {
            let mut s = String::new();
            s.push_str(&String::from_utf8_lossy(&o.stdout));
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            let s = s.trim_end().to_string();
            let text = if s.is_empty() { format!("$ {} — ok", cmd) } else { s };
            (o.status.success(), text)
        }
        Err(e) => (false, format!("$ {} — cargo unavailable: {}", cmd, e)),
    }
}

const CRATE_WARNING: &str =
    "⚠ external crate added — this note now depends on it and is no longer self-contained. cargo output:";

const CRATE_OUTPUT_LINES: usize = 12;
const CRATE_POLL_MS: u128 = 100;
const CRATE_READY: &str = "✓";
const CRATE_WORKING: &str = "…";


const SHIM_LIB: &str = if cfg!(target_os = "windows") {
    "acord_compilercache.dll"
} else if cfg!(target_os = "macos") {
    "libacord_compilercache.dylib"
} else {
    "libacord_compilercache.so"
};

const SHIM_STAGE_PREFIX: &str = "acord_shim_";

const SHIM_EXT: &str = if cfg!(target_os = "windows") {
    "dll"
} else if cfg!(target_os = "macos") {
    "dylib"
} else {
    "so"
};

fn stage_shim(debug: &std::path::Path, built: &std::path::Path) -> Result<PathBuf, String> {
    use std::hash::Hasher;
    let bytes = std::fs::read(built).map_err(|e| format!("{}: {e}", built.display()))?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write(&bytes);
    let staged = debug.join(format!("{}{:016x}.{}", SHIM_STAGE_PREFIX, h.finish(), SHIM_EXT));
    if !staged.is_file() {
        let partial = staged.with_extension("partial");
        std::fs::write(&partial, &bytes).map_err(|e| format!("{}: {e}", partial.display()))?;
        std::fs::rename(&partial, &staged).map_err(|e| format!("{}: {e}", staged.display()))?;
    }
    prune_staged_shims(debug, &staged);
    Ok(staged)
}

fn prune_staged_shims(debug: &std::path::Path, keep: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(debug) else { return };
    for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
        if path == keep {
            continue;
        }
        let is_stage = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(SHIM_STAGE_PREFIX));
        if is_stage {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

fn parse_crate_use(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("use ")?.trim_start().strip_prefix("crate::")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if name.is_empty() { None } else { Some(name) }
}

fn ensure_compilercache(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir.join("src"));
    let _ = std::fs::remove_file(dir.join("rust-toolchain.toml"));
    let _ = std::fs::remove_file(dir.join(".cargo").join("config.toml"));
    let manifest = dir.join("Cargo.toml");
    if !manifest.exists() {
        let _ = std::fs::write(
            &manifest,
            "[package]\nname = \"acord_compilercache\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n",
        );
    }
    let lib_rs = dir.join("src").join("lib.rs");
    if !lib_rs.exists() {
        let _ = std::fs::write(&lib_rs, "\n");
    }
}

fn crate_in_manifest(dir: &std::path::Path, name: &str) -> bool {
    manifest_deps(dir).iter().any(|d| d == name)
}

fn manifest_deps(dir: &std::path::Path) -> Vec<String> {
    let Ok(toml) = std::fs::read_to_string(dir.join("Cargo.toml")) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    let mut in_deps = false;
    for line in toml.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            continue;
        }
        if !in_deps || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, _)) = line.split_once('=') {
            let name = name.trim();
            if !name.is_empty() {
                out.push(name.to_string());
            }
        }
    }
    out
}

pub(super) enum ShimPhase {
    Probe,
    Real,
}

pub(super) struct CrateJob {
    handle: std::thread::JoinHandle<Result<PathBuf, String>>,
    calls: Vec<acord_compile::crate_shim::CrateCall>,
    stmts: Vec<acord_core::interp::Stmt>,
    calls_key: u64,
    failure_key: u64,
    phase: ShimPhase,
}

fn crate_calls_key(calls: &[acord_compile::crate_shim::CrateCall]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for c in calls {
        c.mangled.hash(&mut h);
        c.arity.hash(&mut h);
    }
    h.finish()
}

fn shim_failure_key(calls_key: u64, deps: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    calls_key.hash(&mut h);
    for d in deps {
        d.hash(&mut h);
    }
    h.finish()
}

fn resolve_span_in_text(text: &str, span: Option<acord_core::interp::Span>) -> Option<(usize, usize, usize)> {
    let s = span?;
    let start = s.start.min(text.len());
    let end = s.end.min(text.len()).max(start);
    let before = &text.as_bytes()[..start];
    let line = before.iter().filter(|&&b| b == b'\n').count();
    let line_start = before.iter().rposition(|&b| b == b'\n').map(|p| p + 1).unwrap_or(0);
    let line_end = text[line_start..].find('\n').map(|p| line_start + p).unwrap_or(text.len());
    Some((line, start - line_start, end.min(line_end) - line_start))
}

impl super::EditorState {
    /// maps a line number in concatenated module source back to a per-block anchor
    pub(super) fn map_line_to_anchor(
        boundaries: &[(usize, crate::selection::BlockId)],
        global_line: usize,
    ) -> Anchor {
        let mut best_id = boundaries.first().map(|b| b.1).unwrap_or(0);
        let mut best_start = 0;
        for &(start, id) in boundaries {
            if start <= global_line {
                best_id = id;
                best_start = start;
            } else {
                break;
            }
        }
        Anchor {
            block_id: best_id,
            after_line: global_line - best_start,
        }
    }

    pub(super) fn block_diagnostics(&self, block_id: crate::selection::BlockId) -> Vec<crate::text_widget::DiagUnderline> {
        self.diagnostics.iter()
            .filter(|d| d.block_id == block_id)
            .map(|d| crate::text_widget::DiagUnderline {
                line: d.line,
                col_start: d.col_start,
                col_end: d.col_end,
            })
            .collect()
    }

    pub fn clear_diagnostics(&mut self) {
        self.diagnostics.clear();
    }

    pub fn set_diagnostics(&mut self, diags: Vec<acord_core::interp::Diagnostic>) {
        self.diagnostics.clear();
        let mut blocks: Vec<(crate::selection::BlockId, usize, String)> = Vec::new();
        let mut offset = 0usize;
        for &bid in &self.layout {
            if let Some(tb) = self.registry.get(&bid)
                .and_then(|b| b.as_any().downcast_ref::<TextBlock>())
            {
                let text = tb.content.text();
                let len = text.len();
                blocks.push((bid, offset, text));
                offset += len + 1;
            }
        }
        for d in diags {
            let Some(span) = d.span else { continue; };
            let Some((bid, start, text)) = blocks.iter().rev().find(|(_, s, _)| span.start >= *s) else { continue; };
            let local = acord_core::interp::Span::new(span.start - *start, span.end.saturating_sub(*start));
            if let Some((line, col_start, col_end)) = resolve_span_in_text(text, Some(local)) {
                self.diagnostics.push(LineDiagnostic {
                    block_id: *bid,
                    line,
                    col_start,
                    col_end,
                    message: d.message,
                    label: d.label,
                });
            }
        }
    }

    pub fn tick(&mut self) {
        self.refresh_highlights(super::sections::Refresh::Missing);
        if self.heavy_pending && self.last_edit.elapsed().as_millis() >= 300 {
            self.refresh_highlights(super::sections::Refresh::Changed);
            self.heavy_pending = false;
            self.maybe_trigger_compile();
        }
        self.poll_crate_compile();
        if self.crate_job.is_some() && self.crate_polled.elapsed().as_millis() >= CRATE_POLL_MS {
            self.crate_polled = Instant::now();
            self.eval_dirty = true;
        }
        if self.render_mode != RenderMode::Live { return; }
        if self.eval_dirty && self.last_edit.elapsed().as_millis() >= EVAL_DEBOUNCE_MS {
            self.eval_dirty = false;
            self.run_eval();
        }
        {
            let block_start = self.layout.get(self.focused_block)
                .and_then(|id| self.registry.get(id))
                .map(|b| b.start_line())
                .unwrap_or(0);
            let intra = self.content().cursor().position.line;
            let global_line = block_start + intra;
            if global_line != self.prev_cursor_line {
                self.prev_cursor_line = global_line;
                if !self.eval_dirty {
                    self.run_eval();
                }
            }
        }
        let due = self.inline_press.as_ref().is_some_and(|s| {
            !s.fired_long_press && s.started_at.elapsed().as_millis() >= LONG_PRESS_MS
        });
        if due && let Some(s) = self.inline_press.as_mut() {
            s.fired_long_press = true;
            let bid = s.block_id;
            let line = s.after_line;
            self.copy_inline_result(bid, line);
        }
        let block_ids: Vec<crate::selection::BlockId> = self.layout.clone();
        for id in block_ids {
            if let Some(block) = self.registry.get_mut(&id)
                && let Some(tb) = block.as_any_mut().downcast_mut::<TableBlock>()
            {
                tb.check_hover_spillover();
            }
        }
    }

    pub(super) fn reparse(&mut self) {
        let text = self.get_clean_text();
        self.parsed = markdown::parse(&text).collect();
        self.markup = acord_core::markup::compute(&text);
        self.markup_starts = self.block_line_starts();
        self.rebuild_modules();
        self.refresh_text_caches();
        self.heavy_pending = true;
    }

    pub(super) fn build_block_infos(&self) -> Vec<crate::module::BlockInfo> {
        use crate::heading_block::HeadingBlock;
        use crate::module::BlockInfo;
        self.layout.iter().filter_map(|&id| {
            let block = self.registry.get(&id)?;
            let tag = block.kind_tag();
            let (heading_level, heading_text) = if let Some(hb) = block.as_any().downcast_ref::<HeadingBlock>() {
                (hb.level.as_u8(), hb.text.clone())
            } else {
                (0, String::new())
            };
            let text_content = if tag == "text" { block.to_md() } else { String::new() };
            Some(BlockInfo { id, kind_tag: tag, heading_level, heading_text, text_content })
        }).collect()
    }

    /// rebuilds the module list and applies heading-based table names
    pub(super) fn rebuild_modules(&mut self) {
        use crate::module::{compute_modules, detect_table_names};

        let infos = self.build_block_infos();
        self.modules = compute_modules(&infos);

        let names = detect_table_names(&infos);
        for assignment in names {
            if let Some(block) = self.registry.get_mut(&assignment.table_id)
                && let Some(tb) = block.as_any_mut().downcast_mut::<TableBlock>()
            {
                tb.table_name = Some(assignment.name);
            }
        }
    }

    /// registers every non-eval-result table on the interpreter and returns the alias index
    pub(super) fn register_visible_tables(
        &self,
        interp: &mut acord_core::interp::Interpreter,
        focused_block_idx: usize,
    ) -> TableIndex {
        use crate::module::{
            compute_positional_ids, detect_table_names, normalize_name, TableNameScope,
        };

        let infos = self.build_block_infos();
        let table_names = detect_table_names(&infos);
        let pos_ids = compute_positional_ids(&infos);

        let mut block_to_module: HashMap<crate::selection::BlockId, String> = HashMap::new();
        for m in &self.modules {
            for &bid in &m.block_ids {
                block_to_module.insert(bid, m.name.clone());
            }
        }

        let focused_id = self.layout.get(focused_block_idx).copied();
        let focused_module_name = focused_id.and_then(|id| block_to_module.get(&id).cloned());
        interp.set_current_block(focused_module_name.as_deref());

        let mut keys_map: HashMap<String, crate::selection::BlockId> = HashMap::new();
        let mut canonical: HashMap<crate::selection::BlockId, String> = HashMap::new();

        for (table_id, pos_name, _pos_block_pos) in &pos_ids.tables {
            let Some(block) = self.registry.get(table_id) else { continue };
            let Some(tb) = block.as_any().downcast_ref::<TableBlock>() else { continue };
            if tb.is_eval_result { continue; }
            let rows = tb.rows.clone();

            let heading = table_names.iter().find(|a| a.table_id == *table_id);
            let module_name = block_to_module.get(table_id).cloned();

            let canonical_key = match heading {
                Some(h) => {
                    let hname = normalize_name(&h.name);
                    match h.scope {
                        TableNameScope::Global => hname,
                        TableNameScope::BlockScoped => {
                            if let Some(ref m) = module_name {
                                format!("{}::{}", m, hname)
                            } else {
                                hname
                            }
                        }
                    }
                }
                None => pos_name.to_lowercase(),
            };
            canonical.insert(*table_id, canonical_key.clone());

            let mut keys: Vec<String> = vec![pos_name.to_lowercase(), canonical_key.clone()];
            if let Some(h) = heading {
                let hname = normalize_name(&h.name);
                if h.scope == TableNameScope::BlockScoped
                    && module_name.as_deref() == focused_module_name.as_deref()
                {
                    keys.push(hname);
                }
            }
            if let Some(ref m) = module_name {
                keys.push(format!("{}::{}", m, pos_name.to_lowercase()));
            }

            keys.sort();
            keys.dedup();
            for k in &keys {
                interp.register_table(k, rows.clone());
                keys_map.insert(k.clone(), *table_id);
            }
        }

        TableIndex { keys: keys_map, canonical }
    }

    /// returns true if any visible table contains a `/=` formula cell
    pub(super) fn any_visible_cell_formulas(&self) -> bool {
        for block in self.registry.values() {
            if let Some(tb) = block.as_any().downcast_ref::<TableBlock>() {
                if tb.is_eval_result { continue; }
                if tb.rows.iter().any(|row| row.iter().any(|c| c.trim_start().starts_with("/="))) {
                    return true;
                }
            }
        }
        false
    }

    /// parses, topo-sorts, and evaluates every visible cell formula
    pub(super) fn evaluate_cell_formulas(
        &mut self,
        interp: &mut acord_core::interp::Interpreter,
        table_index: &TableIndex,
    ) {
        use acord_core::interp::{parse_formula_with, ParsedFormula, Value};

        struct Cell {
            table_key: String,
            col: u32,
            row: u32,
            block_id: crate::selection::BlockId,
            ast: ParsedFormula,
        }

        let mut formulas: Vec<Cell> = Vec::new();
        let mut parse_errors: Vec<(crate::selection::BlockId, u32, u32, String)> = Vec::new();

        let mut seen_blocks: std::collections::HashSet<crate::selection::BlockId> =
            std::collections::HashSet::new();
        for &block_id in table_index.keys.values() {
            if !seen_blocks.insert(block_id) { continue; }
            let Some(block) = self.registry.get(&block_id) else { continue };
            let Some(tb) = block.as_any().downcast_ref::<TableBlock>() else { continue };
            let canonical = match table_index.canonical.get(&block_id) {
                Some(k) => k.clone(),
                None => continue,
            };
            for (r, row) in tb.rows.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    let trimmed = cell.trim_start();
                    let Some(body) = trimmed.strip_prefix("/=") else { continue };
                    match parse_formula_with(body, interp.lexicon()) {
                        Ok(ast) => formulas.push(Cell {
                            table_key: canonical.clone(),
                            col: c as u32,
                            row: r as u32,
                            block_id,
                            ast,
                        }),
                        Err(e) => parse_errors.push((block_id, c as u32, r as u32, e)),
                    }
                }
            }
        }

        self.computed_cells.retain(|k, _| !seen_blocks.contains(&k.0));

        for (bid, c, r, e) in parse_errors {
            self.computed_cells.insert((bid, c, r), Value::Error(format!("parse: {}", e)));
        }

        if formulas.is_empty() {
            return;
        }

        let node_key: HashMap<(String, u32, u32), usize> = formulas.iter().enumerate()
            .map(|(i, f)| ((f.table_key.clone(), f.col, f.row), i))
            .collect();
        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); formulas.len()];
        let mut in_degree: Vec<usize> = vec![0; formulas.len()];

        for (i, f) in formulas.iter().enumerate() {
            for r in f.ast.refs(&f.table_key) {
                let Some(key) = resolve_ref_key(&r, table_index) else { continue };
                let deps: Vec<usize> = match r.from == r.to {
                    true => node_key.get(&(key, r.from.0, r.from.1)).copied().into_iter().collect(),
                    false => formulas.iter().enumerate().filter(|(_, g)| g.table_key == key && r.covers((g.col, g.row))).map(|(dep, _)| dep).collect(),
                };
                for dep in deps.into_iter().filter(|&dep| dep != i) {
                    edges[dep].push(i);
                    in_degree[i] += 1;
                }
            }
        }

        let mut queue: std::collections::VecDeque<usize> = in_degree.iter().enumerate()
            .filter_map(|(i, &d)| if d == 0 { Some(i) } else { None })
            .collect();
        let mut order: Vec<usize> = Vec::new();
        while let Some(i) = queue.pop_front() {
            order.push(i);
            let next = std::mem::take(&mut edges[i]);
            for j in next {
                in_degree[j] -= 1;
                if in_degree[j] == 0 {
                    queue.push_back(j);
                }
            }
        }

        let ordered: std::collections::HashSet<usize> = order.iter().copied().collect();

        for i in &order {
            let f = &formulas[*i];
            interp.set_current_table(Some(&f.table_key));
            let result = match interp.eval_formula(&f.ast) {
                Ok(v) => v,
                Err(e) => Value::Error(e),
            };
            interp.set_current_table(None);

            if !result.is_error() {
                let display = result.display();
                for (alias_key, &bid) in &table_index.keys {
                    if bid == f.block_id {
                        interp.write_cell_raw(alias_key, f.col, f.row, &display);
                    }
                }
            }
            self.computed_cells.insert((f.block_id, f.col, f.row), result);
        }

        for (i, f) in formulas.iter().enumerate() {
            if ordered.contains(&i) { continue; }
            self.computed_cells.insert((f.block_id, f.col, f.row), Value::Error("cycle".into()));
        }
    }

    /// applies cell writes logged by the interpreter to live tables
    pub(super) fn apply_table_writes(
        &mut self,
        writes: Vec<acord_core::interp::TableWrite>,
        table_index: &TableIndex,
    ) {
        for w in writes {
            let Some(&block_id) = table_index.keys.get(&w.table_key) else { continue };
            let Some(block) = self.registry.get_mut(&block_id) else { continue };
            let Some(tb) = block.as_any_mut().downcast_mut::<TableBlock>() else { continue };
            let (c, r) = (w.cell.0 as usize, w.cell.1 as usize);
            while tb.rows.len() <= r { tb.rows.push(Vec::new()); }
            let target_cols = (c + 1).max(tb.col_widths.len());
            while tb.col_widths.len() < target_cols { tb.col_widths.push(120.0); }
            while tb.row_heights.len() < tb.rows.len() { tb.row_heights.push(None); }
            while tb.rows[r].len() <= c { tb.rows[r].push(String::new()); }
            tb.rows[r][c] = w.value;
        }
    }

    /// reparses the full text and reconciles block structure changes.
    pub(super) fn check_block_structure(&mut self) {
        let cursor = self.content().cursor();
        let full = self.full_text();
        let lang = self.lang_str();
        let old_count = self.block_count();
        {
            let mut block_vec = self.registry_to_vec();
            blocks::reparse_incremental(&mut block_vec, &full, &lang);
            self.replace_blocks(block_vec);
        }
        if self.focused_block >= self.block_count() {
            self.set_focused_block(self.block_count().saturating_sub(1));
        }
        if self.block_count() != old_count
            && let Some(bi) = self.block_index_at_line(cursor.position.line)
        {
            self.set_focused_block(bi);
        }
        self.rebuild_modules();
        self.refresh_text_caches();
        // re-targets focus to the focused block after the id-minting rebuild
        if let Some(&id) = self.layout.get(self.focused_block)
            && self.registry.get(&id).map(|b| b.kind_tag() == "text").unwrap_or(false)
        {
            self.pending_focus = Some(block_editor_id(id));
        }
    }

    /// returns the concatenated text of all text blocks in a module
    pub(super) fn module_source_text(&self, module: &crate::module::Module) -> String {
        let mut parts = Vec::new();
        for &bid in &module.block_ids {
            if let Some(block) = self.registry.get(&bid) && block.kind_tag() == "text" {
                parts.push(block.to_md());
            }
        }
        parts.join("\n")
    }

    /// builds an interpreter pre-populated with root and use-declared module exports.
    pub(super) fn build_eval_interpreter(&self, block_idx: usize) -> acord_core::interp::Interpreter {
        use acord_core::interp;

        let mut eval_interp = self.new_eval_interpreter();
        let block_id = match self.layout.get(block_idx) {
            Some(&id) => id,
            None => return eval_interp,
        };

        let my_module = self.modules.iter().find(|m| m.block_ids.contains(&block_id));

        let is_root = my_module.map(|m| m.is_root).unwrap_or(false);
        if !is_root && let Some(root) = self.modules.iter().find(|m| m.is_root) {
            let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
            let root_exports = self.resolve_module_exports(root, &mut visited);
            eval_interp.import_all(&root_exports);
        }

        let use_block_ids: Vec<crate::selection::BlockId> = my_module
            .map(|m| m.block_ids.clone())
            .unwrap_or_default();
        let my_module_name = my_module.map(|m| m.name.clone()).unwrap_or_default();
        for &bid in &use_block_ids {
            if let Some(block) = self.registry.get(&bid)
                && let Some(tb) = block.as_any().downcast_ref::<TextBlock>()
            {
                let text = tb.content.text();
                let use_decls = interp::extract_use_declarations(&text);
                for decl in &use_decls {
                    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
                    if !my_module_name.is_empty() {
                        visited.insert(my_module_name.clone());
                    }
                    self.apply_use_decl(decl, &mut visited, &mut eval_interp);
                }
            }
        }

        eval_interp
    }

    pub(super) fn resolve_module_exports(
        &self,
        module: &crate::module::Module,
        visited: &mut std::collections::HashSet<String>,
    ) -> acord_core::interp::ModuleExports {
        use acord_core::interp;

        if !module.name.is_empty() && !visited.insert(module.name.clone()) {
            return interp::ModuleExports::default();
        }
        // evaluating a module runs its declarations. Every module that imports this one would
        // otherwise run them again, so a pass evaluates each module exactly once.
        if let Some(hit) = self.module_exports_cache.borrow().get(&module.name) {
            return hit.clone();
        }

        let mut interp = self.new_eval_interpreter();

        if !module.is_root
            && let Some(root) = self.modules.iter().find(|m| m.is_root)
            && root.name != module.name
        {
            let root_exports = self.resolve_module_exports(root, visited);
            interp.import_all(&root_exports);
        }

        let module_text = self.module_source_text(module);
        let use_decls = interp::extract_use_declarations(&module_text);
        for decl in &use_decls {
            self.apply_use_decl(decl, visited, &mut interp);
        }

        crate::eval::evaluate_document_with_interp(&mut interp, &module_text);
        let exports = interp.exports();
        self.module_exports_cache
            .borrow_mut()
            .insert(module.name.clone(), exports.clone());
        exports
    }

    pub(super) fn is_builtin_use(module: &str) -> bool {
        module == "spice" || module.starts_with("spice::")
            || module == "ring" || module.starts_with("ring::")
            || matches!(module, "SI" | "si" | "metric" | "Metric" | "METRIC")
    }

    /// merges a single use decl's exports into the given interpreter.
    pub(super) fn apply_use_decl(
        &self,
        decl: &acord_core::interp::UseDecl,
        visited: &mut std::collections::HashSet<String>,
        target: &mut acord_core::interp::Interpreter,
    ) {
        let root = decl.root();
        if root == "crate" {
            if decl.segments.len() >= 2
                && let Some(bound) = decl.bound_name()
                && target.name_already_taken(bound).is_none()
            {
                target.add_crate_alias(bound, decl.segments.clone());
            }
            return;
        }
        if Self::is_builtin_use(root) { return; }

        if let Some(local) = self.modules.iter().find(|m| m.name == root) {
            let exports = self.resolve_module_exports(local, visited);
            if decl.wildcard || decl.segments.len() < 2 {
                target.import_all(&exports);
            } else if let Some(item) = decl.segments.last() {
                target.import_item(&exports, item);
            }
            return;
        }

        self.apply_external_use_decl(decl, visited, target);
    }

    /// resolves a sibling-note use decl against either the whole file or a named H2 submodule.
    fn apply_external_use_decl(
        &self,
        decl: &acord_core::interp::UseDecl,
        visited: &mut std::collections::HashSet<String>,
        target: &mut acord_core::interp::Interpreter,
    ) {
        use acord_core::interp;

        let root = decl.root();
        let cycle_key = format!("__ext__{}", root);
        if !visited.insert(cycle_key) { return; }

        let dir = self.notes_dir();
        let path = dir.join(format!("{}.md", root));
        let Ok(bytes) = std::fs::read(&path) else { return };
        let (text_bytes, _archive) = crate::sidecar::extract_from_md(&bytes);
        let Ok(raw) = String::from_utf8(text_bytes) else { return };

        let loaded = crate::sidecar::extract_archive(&raw);
        let clean = super::strip_result_lines(&loaded.markdown);

        let lang = self.lang_str();
        let ext_blocks = blocks::parse_blocks(&clean, &lang);
        let ext_infos = build_block_infos_from(&ext_blocks);
        let ext_modules = crate::module::compute_modules(&ext_infos);

        let item_name: Option<&str> = if decl.wildcard {
            None
        } else if decl.segments.len() >= 2 {
            Some(decl.segments[1].as_str())
        } else {
            None
        };

        let submodule_match = item_name.and_then(|item| {
            ext_modules.iter().find(|m| m.name == item)
        });

        if let Some(submod) = submodule_match {
            let mut nested = self.new_eval_interpreter();
            for d in interp::extract_use_declarations(&clean) {
                self.apply_use_decl(&d, visited, &mut nested);
            }
            if !submod.is_root && let Some(root) = ext_modules.iter().find(|m| m.is_root) {
                let root_text = module_text_from_blocks(root, &ext_blocks);
                crate::eval::evaluate_document_with_interp(&mut nested, &root_text);
            }
            let submod_text = module_text_from_blocks(submod, &ext_blocks);
            crate::eval::evaluate_document_with_interp(&mut nested, &submod_text);
            target.import_all(&nested.exports());
            return;
        }

        let mut nested = self.new_eval_interpreter();
        for d in interp::extract_use_declarations(&clean) {
            self.apply_use_decl(&d, visited, &mut nested);
        }
        crate::eval::evaluate_document_with_interp(&mut nested, &clean);
        let exports = nested.exports();
        if decl.wildcard || item_name.is_none() {
            target.import_all(&exports);
        } else if let Some(item) = item_name {
            target.import_item(&exports, item);
        }
    }

    /// resolves the directory sibling notes live in.
    pub(super) fn notes_dir(&self) -> PathBuf {
        let from_settings = self.settings_view.auto_save_dir.trim();
        if !from_settings.is_empty() {
            return PathBuf::from(from_settings);
        }
        acord_core::persist::acord_dir().join("notes")
    }

    pub(super) fn compilercache_dir(&self) -> PathBuf {
        match &self.crate_cache_dir {
            Some(dir) => dir.clone(),
            None => self.notes_dir().join("compilercache"),
        }
    }

    /// everything the editor gives its own interpreters, for one an embedder builds itself:
    /// crate calls, compiled dispatch, and the transition between them.
    pub fn document_layer(&self) -> Option<acord_compile::DocumentLayer> {
        self.doc_layer.clone()
    }

    fn compilable_source(&self) -> Option<String> {
        let focused_id = *self.layout.get(self.focused_block)?;
        let module = self.modules.iter().find(|m| m.block_ids.contains(&focused_id))?;
        let interp = self.new_setup_interpreter();
        let mut out: Vec<String> = Vec::new();
        for &bid in &module.block_ids {
            if let Some(block) = self.registry.get(&bid) && block.kind_tag() == "text" {
                out.push(acord_core::doc::cordial_source_with(&block.to_md(), |line| {
                    interp.hook_classify_line(line)
                }));
            }
        }
        Some(out.join("\n"))
    }

    fn display_line_stmts(&self) -> Vec<acord_core::interp::Stmt> {
        let Some(&focused_id) = self.layout.get(self.focused_block) else { return Vec::new() };
        let Some(module) = self.modules.iter().find(|m| m.block_ids.contains(&focused_id)) else {
            return Vec::new();
        };
        let interp = self.new_setup_interpreter();
        let mut out: Vec<acord_core::interp::Stmt> = Vec::new();
        for &bid in &module.block_ids {
            let Some(block) = self.registry.get(&bid) else { continue };
            if block.kind_tag() != "text" {
                continue;
            }
            for line in block.to_md().lines() {
                let trimmed = line.trim_start();
                let Some(body) = trimmed.strip_prefix("/=") else { continue };
                let body = body.trim();
                if body.is_empty() || parse_cargo_eval(trimmed).is_some() {
                    continue;
                }
                if let Ok(stmts) = interp.parse_program_for_compile(body) {
                    out.extend(stmts);
                }
            }
        }
        out
    }

    fn crate_call_stmts(&self, body: &[acord_core::interp::Stmt]) -> Vec<acord_core::interp::Stmt> {
        let mut stmts = body.to_vec();
        stmts.extend(self.display_line_stmts());
        acord_compile::crate_shim::resolve_crate_aliases(&mut stmts);
        stmts
    }

    fn set_parse_error(&mut self, message: Option<String>) {
        if self.parse_error != message {
            self.parse_error = message;
            self.eval_dirty = true;
        }
    }

    fn set_crate_error(&mut self, message: Option<String>) {
        if self.crate_error != message {
            self.crate_error = message;
            self.eval_dirty = true;
        }
    }

    pub(super) fn maybe_trigger_compile(&mut self) {
        let Some(src) = self.compilable_source() else { return };
        let interp = self.new_setup_interpreter();
        let stmts = match interp.parse_program_for_compile(&src) {
            Ok(stmts) => {
                self.set_parse_error(None);
                stmts
            }
            Err(e) => {
                self.set_parse_error(Some(format!("compile parse: {}", e.message)));
                return;
            }
        };

        let call_stmts = self.crate_call_stmts(&stmts);
        let calls = acord_compile::crate_shim::collect_crate_calls(&call_stmts);
        if calls.is_empty() {
            self.set_crate_error(None);
            self.crate_failed_key = None;
        }
        let calls_key = crate_calls_key(&calls);
        let shim_ready = match &self.crate_shim {
            Some((_, sk)) => *sk == calls_key,
            None => calls.is_empty(),
        };
        if !shim_ready {
            self.trigger_shim_build(&call_stmts, &calls, calls_key);
        }
        // every interpreter the editor builds reads this one layer, so it is rebuilt here and
        // nowhere else. Building the JIT itself waits for the first interpreter that wants it.
        let shim = self.crate_shim.as_ref().filter(|(_, sk)| *sk == calls_key).map(|(s, _)| s);
        self.doc_layer = Some(acord_compile::DocumentLayer::new(&src, shim));
    }

    fn spawn_shim_build(spore: Spore, build_dir: PathBuf) -> std::thread::JoinHandle<Result<PathBuf, String>> {
        std::thread::spawn(move || -> Result<PathBuf, String> {
            let (succeeded, said) = spore.asked(&build_dir, &["build"])?;
            if !succeeded {
                return Err(said);
            }
            let debug = build_dir.join("target").join("spore");
            let built = debug.join(SHIM_LIB);
            if !built.exists() {
                return Err("no dynamic library produced".to_string());
            }
            // dyld keys a loaded image by path and dlclose rarely unloads, so a second build at the
            // same path hands back the first build's image. One path per distinct shim source.
            stage_shim(&debug, &built)
        })
    }

    fn trigger_shim_build(
        &mut self,
        stmts: &[acord_core::interp::Stmt],
        calls: &[acord_compile::crate_shim::CrateCall],
        calls_key: u64,
    ) {
        if self.crate_job.is_some() {
            return;
        }
        let deps = acord_compile::crate_shim::crate_deps(stmts);
        if deps.is_empty() {
            return;
        }
        let failure_key = shim_failure_key(calls_key, &deps);
        if self.crate_failed_key == Some(failure_key) {
            return;
        }
        let dir = self.compilercache_dir();
        ensure_compilercache(&dir);
        // the manifest is synced during evaluation, which runs after this on the same tick. Building
        // before the crate is declared fails with a resolution error that has nothing to do with the
        // note, so wait for the dependency to actually be there.
        let present = manifest_deps(&dir);
        if !deps.iter().all(|d| present.contains(d)) {
            return;
        }
        let probe_src = acord_compile::crate_shim::emit_probe_shim(calls);
        if let Err(e) = std::fs::write(dir.join("src").join("lib.rs"), &probe_src) {
            self.set_crate_error(Some(e.to_string()));
            self.crate_failed_key = Some(failure_key);
            return;
        }
        self.set_crate_error(None);
        let handle = Self::spawn_shim_build(self.spore.clone(), dir);
        self.crate_job = Some(CrateJob {
            handle,
            calls: calls.to_vec(),
            stmts: stmts.to_vec(),
            calls_key,
            failure_key,
            phase: ShimPhase::Probe,
        });
    }

    pub(super) fn poll_crate_compile(&mut self) {
        let done = self.crate_job.as_ref().is_some_and(|j| j.handle.is_finished());
        if !done {
            return;
        }
        let job = self.crate_job.take().unwrap();
        let built = match job.handle.join() {
            Ok(built) => built,
            Err(payload) => {
                // a panic carries its own message; every panic this thread can raise is a &str or
                // a String, and the debug form covers a payload no panic! macro produces.
                let message = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| format!("{payload:?}"));
                self.set_crate_error(Some(message));
                self.crate_failed_key = Some(job.failure_key);
                return;
            }
        };
        let lib_path = match built {
            Ok(path) => path,
            Err(message) => {
                self.set_crate_error(Some(message));
                self.crate_failed_key = Some(job.failure_key);
                return;
            }
        };
        match job.phase {
            ShimPhase::Probe => {
                let mut calls = job.calls;
                acord_compile::crate_shim::classify_arg_kinds_from_path(&lib_path, &mut calls);
                let rettypes = acord_compile::crate_shim::query_rettypenames_from_path(&lib_path, &calls);
                let methods =
                    acord_compile::crate_shim::collect_method_wrappers(&job.stmts, &rettypes);
                calls.extend(methods);
                let real_src = acord_compile::crate_shim::emit_shim(&calls);
                let dir = self.compilercache_dir();
                if let Err(e) = std::fs::write(dir.join("src").join("lib.rs"), &real_src) {
                    self.set_crate_error(Some(e.to_string()));
                    self.crate_failed_key = Some(job.failure_key);
                    return;
                }
                let handle = Self::spawn_shim_build(self.spore.clone(), dir);
                self.crate_job = Some(CrateJob {
                    handle,
                    calls,
                    stmts: job.stmts,
                    calls_key: job.calls_key,
                    failure_key: job.failure_key,
                    phase: ShimPhase::Real,
                });
            }
            ShimPhase::Real => {
                let mangled: Vec<String> = job.calls.iter().map(|c| c.mangled.clone()).collect();
                match acord_compile::LoadedShim::load(&lib_path, &mangled) {
                    Ok(shim) => {
                        self.crate_shim = Some((shim, job.calls_key));
                            self.crate_error = None;
                        self.crate_failed_key = None;
                        self.heavy_pending = true;
                        self.eval_dirty = true;
                    }
                    Err(message) => {
                        self.set_crate_error(Some(message));
                        self.crate_failed_key = Some(job.failure_key);
                    }
                }
            }
        }
    }

    pub(super) fn run_eval(&mut self) {
        if !self.in_eval_all {
            self.module_exports_cache.borrow_mut().clear();
        }
        self.rebuild_modules();

        let focused_id = match self.layout.get(self.focused_block) {
            Some(&id) => id,
            None => return,
        };
        let module = match self.modules.iter().find(|m| m.block_ids.contains(&focused_id)) {
            Some(m) => m.clone(),
            None => return,
        };

        let mut source_parts: Vec<String> = Vec::new();
        let mut boundaries: Vec<(usize, crate::selection::BlockId)> = Vec::new();
        let mut cumulative = 0usize;
        let mut block_ids: Vec<crate::selection::BlockId> = Vec::new();
        let mut cargo_lines: Vec<(usize, String)> = Vec::new();
        let mut crate_uses: Vec<(usize, String)> = Vec::new();
        for &bid in &module.block_ids {
            if let Some(block) = self.registry.get(&bid) && block.kind_tag() == "text" {
                boundaries.push((cumulative, bid));
                block_ids.push(bid);
                let text = block.to_md();
                let mut kept: Vec<String> = Vec::new();
                for (li, line) in text.lines().enumerate() {
                    if let Some(cmd) = parse_cargo_eval(line) {
                        cargo_lines.push((cumulative + li, cmd));
                        kept.push(String::new());
                    } else if let Some(name) = parse_crate_use(line) {
                        crate_uses.push((cumulative + li, name));
                        kept.push(line.to_string());
                    } else {
                        kept.push(line.to_string());
                    }
                }
                let lc = kept.len().max(1);
                source_parts.push(kept.join("\n"));
                cumulative += lc;
            }
        }
        let source = source_parts.join("\n");

        self.scan_images(&boundaries, &block_ids);
        if self.settle_pages() {
            return;
        }
        self.scan_math(&boundaries, &block_ids);

        let has_text_eval = source.lines().any(|l| l.trim_start().starts_with("/="));
        let has_cell_formulas = self.any_visible_cell_formulas();
        if !has_text_eval && !has_cell_formulas && cargo_lines.is_empty() && crate_uses.is_empty() {
            self.clear_layers_for_blocks(&block_ids);
            self.computed_cells.clear();
            return;
        }

        let mut interp = self.build_eval_interpreter(self.focused_block);
        let table_keys = self.register_visible_tables(&mut interp, self.focused_block);

        self.evaluate_cell_formulas(&mut interp, &table_keys);

        let doc = crate::eval::evaluate_document_with_interp(&mut interp, &source);

        let writes = interp.drain_table_writes();
        self.apply_table_writes(writes, &table_keys);

        self.clear_layers_for_blocks(&block_ids);

        for r in &doc.results {
            let anchor = Self::map_line_to_anchor(&boundaries, r.line);
            if r.format == "table" {
                match serde_json::from_str::<Vec<Vec<String>>>(&r.result) {
                    Ok(rows) if !rows.is_empty() => {
                        let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
                        let mut col_widths = vec![120.0f32; col_count];
                        for row in &rows {
                            for (ci, cell) in row.iter().enumerate() {
                                let w = cell.len() as f32 * 8.0 + 16.0;
                                if ci < col_widths.len() && w > col_widths[ci] {
                                    col_widths[ci] = w;
                                }
                            }
                        }
                        self.computed_tables.push(ComputedTable {
                            anchor,
                            rows,
                            col_widths,
                        });
                        continue;
                    }
                    _ => {}
                }
                self.eval_results.push(InlineResult {
                    anchor,
                    text: format!("{}{}", RESULT_PREFIX, r.result),
                    source: r.source.clone(),
                    kind: ResultKind::Value,
                    page: None,
                });
            } else if r.format == "tree" {
                match serde_json::from_str::<acord_core::interp::Tree>(&r.result) {
                    Ok(mut tree) => {
                        self.apply_tree_folds(&anchor, &mut tree);
                        self.frame_if_reshaped(&anchor, &tree);
                        self.computed_trees.push(ComputedTree { anchor, tree });
                    }
                    Err(_) => {
                        self.eval_results.push(InlineResult {
                            anchor,
                            text: format!("{}{}", RESULT_PREFIX, r.result),
                            source: r.source.clone(),
                            kind: ResultKind::Value,
                            page: None,
                        });
                    }
                }
            } else {
                let kind = match r.format.as_str() {
                    "doc" => ResultKind::Doc,
                    _ => ResultKind::Value,
                };
                self.eval_results.push(InlineResult {
                    anchor,
                    text: format!("{}{}", RESULT_PREFIX, r.result),
                    source: r.source.clone(),
                    kind,
                    page: r.page.clone(),
                });
            }
        }
        for e in &doc.errors {
            let anchor = Self::map_line_to_anchor(&boundaries, e.line);
            if let Some(span) = e.span {
                self.diagnostics.push(LineDiagnostic {
                    block_id: anchor.block_id,
                    line: anchor.after_line,
                    col_start: span.start,
                    col_end: span.end,
                    message: e.error.clone(),
                    label: None,
                });
            }
            let detail = self.detail_at(e.line);
            let text = match self.expanded_errors.contains(&(anchor.block_id, anchor.after_line)) {
                true => self.error_in_full(&anchor, &e.error, e.span, detail.as_deref()),
                false => format!("{}{}", ERROR_PREFIX, e.error),
            };
            self.eval_results.push(InlineResult {
                anchor,
                text,
                source: detail,
                kind: ResultKind::Error,
                page: None,
            });
        }

        let cache_dir = self.compilercache_dir();
        if !cargo_lines.is_empty() || !crate_uses.is_empty() {
            ensure_compilercache(&cache_dir);
        }

        for (line, cmd) in cargo_lines {
            if !self.cargo_output.contains_key(&cmd) {
                let (ok, out) = run_cargo(&cache_dir, &cmd);
                self.cargo_output.insert(cmd.clone(), (ok, tail_lines(&out, CRATE_OUTPUT_LINES)));
            }
            let (ok, output) = self.cargo_output.get(&cmd).cloned().unwrap_or((true, String::new()));
            let anchor = Self::map_line_to_anchor(&boundaries, line);
            self.eval_results.push(InlineResult {
                anchor,
                text: output,
                source: None,
                kind: match ok {
                    true => ResultKind::Warning,
                    false => ResultKind::Error,
                },
                page: None,
            });
        }

        if !crate_uses.is_empty() {
            self.prune_undeclared_crates(&cache_dir, &crate_uses);
        }

        let declared: Vec<String> = crate_uses.iter().map(|(_, n)| n.clone()).collect();
        if declared != self.declared_crates {
            self.declared_crates = declared;
            self.crate_failed_key = None;
            self.crate_error = None;
        }

        let building = self.crate_job.is_some();
        let layer_error = self.parse_error.clone().or_else(|| self.crate_error.clone());
        for (idx, (line, name)) in crate_uses.iter().enumerate() {
            let key = format!("crate:{}", name);
            if !self.cargo_output.contains_key(&key) {
                let entry = if crate_in_manifest(&cache_dir, name) {
                    (true, CRATE_READY.to_string())
                } else {
                    let (ok, out) = run_spore(&self.spore, &cache_dir, &["add", name]);
                    // the manifest just gained a crate, so the shim build that declined to start
                    // without it gets another go.
                    if ok {
                        self.heavy_pending = true;
                    }
                    if !ok {
                        (false, tail_lines(&out, CRATE_OUTPUT_LINES))
                    } else if self.crate_warning_shown {
                        (true, CRATE_READY.to_string())
                    } else {
                        self.crate_warning_shown = true;
                        (true, format!("{}\n{}", CRATE_WARNING, CRATE_READY))
                    }
                };
                self.cargo_output.insert(key.clone(), entry);
            }
            let (ok, output) = self.cargo_output.get(&key).cloned().unwrap_or((true, String::new()));
            let (text, is_error) = match &layer_error {
                _ if !ok => (output, true),
                _ if building => (CRATE_WORKING.to_string(), false),
                Some(message) if idx == 0 => (tail_lines(message, CRATE_OUTPUT_LINES), true),
                _ => (output, false),
            };
            let anchor = Self::map_line_to_anchor(&boundaries, *line);
            self.eval_results.push(InlineResult {
                anchor,
                text,
                source: None,
                kind: match is_error {
                    true => ResultKind::Error,
                    false => ResultKind::Value,
                },
                page: None,
            });
        }
    }

    fn prune_undeclared_crates(&mut self, cache_dir: &std::path::Path, crate_uses: &[(usize, String)]) {
        for stale in manifest_deps(cache_dir) {
            if crate_uses.iter().any(|(_, name)| *name == stale) {
                continue;
            }
            let _ = run_spore(&self.spore, cache_dir, &["clean", &stale]);
            let (ok, _) = run_spore(&self.spore, cache_dir, &["remove", &stale]);
            if ok {
                self.cargo_output.remove(&format!("crate:{}", stale));
                self.crate_failed_key = None;
                self.crate_error = None;
            }
        }
    }

    pub(super) fn run_eval_all(&mut self) {
        self.module_exports_cache.borrow_mut().clear();
        self.in_eval_all = true;
        self.rebuild_modules();
        self.eval_results.clear();
        self.computed_tables.clear();
        self.computed_trees.clear();
        self.computed_cells.clear();

        let saved = self.focused_block;
        let modules: Vec<crate::module::Module> = self.modules.clone();
        for module in &modules {
            let anchor_idx = module.block_ids.iter()
                .find_map(|bid| self.layout.iter().position(|id| id == bid));
            if let Some(idx) = anchor_idx {
                self.focused_block = idx;
                self.run_eval();
            }
        }
        self.focused_block = saved;
        self.in_eval_all = false;
    }

    /// returns the inline result text for a given anchor
    pub(super) fn inline_result_value(&self, block_id: crate::selection::BlockId, after_line: usize) -> Option<String> {
        let r = self.eval_results.iter().find(|r| {
            r.anchor.block_id == block_id && r.anchor.after_line == after_line && r.kind == ResultKind::Value
        })?;
        Some(r.text.trim_start_matches(RESULT_PREFIX).trim().to_string())
    }

    pub(super) fn inline_result_source(&self, block_id: crate::selection::BlockId, after_line: usize) -> Option<String> {
        self.eval_results.iter().find(|r| {
            r.anchor.block_id == block_id && r.anchor.after_line == after_line && r.kind == ResultKind::Value
        })?.source.clone()
    }

    pub(super) fn apply_tree_folds(&self, anchor: &Anchor, tree: &mut acord_core::interp::Tree) {
        for ((block_id, after_line, path), folded) in &self.tree_folds {
            if *block_id == anchor.block_id
                && *after_line == anchor.after_line
                && let Some(node) = tree.at_mut(path)
            {
                node.folded = *folded;
            }
        }
    }

    pub(super) fn toggle_tree_fold(
        &mut self,
        block_id: crate::selection::BlockId,
        after_line: usize,
        path: Vec<usize>,
    ) {
        let Some(ct) = self.computed_trees.iter_mut().find(|ct| {
            ct.anchor.block_id == block_id && ct.anchor.after_line == after_line
        }) else {
            return;
        };
        let Some(node) = ct.tree.at_mut(&path) else {
            return;
        };
        node.folded = !node.folded;
        self.tree_folds.insert((block_id, after_line, path), node.folded);
    }

    pub fn set_notices(&mut self, notices: Vec<crate::editor::types::Notice>) {
        self.notices = notices;
        self.eval_dirty = true;
    }

    fn detail_at(&self, line: usize) -> Option<String> {
        self.notices.iter().find(|n| n.line == line).map(|n| n.detail.clone())
    }

    pub(super) fn error_in_full(
        &self,
        anchor: &Anchor,
        message: &str,
        span: Option<acord_core::interp::Span>,
        detail: Option<&str>,
    ) -> String {
        let mut out = format!("{}{}", ERROR_PREFIX, message);
        if let Some(detail) = detail {
            out.push('\n');
            out.push_str(detail.trim_end());
            return out;
        }
        let Some(line) = self.read_line_at(anchor.block_id, anchor.after_line) else {
            return out;
        };
        out.push('\n');
        out.push_str(&line);
        let Some(span) = span else { return out };
        let start = span.start.min(line.len());
        let end = span.end.clamp(start, line.len());
        let lead: usize = line[..start].chars().count();
        let under: usize = line[start..end].chars().count().max(1);
        out.push('\n');
        out.push_str(&" ".repeat(lead));
        out.push_str(&"^".repeat(under));
        out
    }

    pub(super) fn toggle_error_in_full(&mut self, block_id: crate::selection::BlockId, after_line: usize) {
        let at = (block_id, after_line);
        if !self.expanded_errors.remove(&at) {
            self.expanded_errors.insert(at);
        }
        self.eval_dirty = true;
    }

    pub(super) fn holds_error_at(&self, block_id: crate::selection::BlockId, after_line: usize) -> bool {
        self.eval_results.iter().any(|r| {
            r.is_error() && r.anchor.block_id == block_id && r.anchor.after_line == after_line
        })
    }

    pub(super) fn read_line_at(&self, block_id: crate::selection::BlockId, line_idx: usize) -> Option<String> {
        let block = self.registry.get(&block_id)?;
        let tb = block.as_any().downcast_ref::<TextBlock>()?;
        tb.content.line(line_idx).map(|l| l.text.to_string())
    }

    /// copies the source line and result value pair to the clipboard.
    pub(super) fn copy_inline_result(&mut self, block_id: crate::selection::BlockId, after_line: usize) {
        let value = match self.inline_result_value(block_id, after_line) {
            Some(v) => v,
            None => return,
        };
        let line = self.read_line_at(block_id, after_line).unwrap_or_default();
        let trimmed = line.trim_end();
        self.pending_clipboard = Some(format!("{trimmed}  {RESULT_PREFIX}{value}"));
    }

    /// copies the result and inserts a let binding below the source line.
    pub(super) fn handle_result_extract(&mut self, block_id: crate::selection::BlockId, after_line: usize) {
        if self.holds_error_at(block_id, after_line) {
            self.toggle_error_in_full(block_id, after_line);
            return;
        }
        let value = match self.inline_result_source(block_id, after_line) {
            Some(v) => v,
            None => return,
        };
        self.copy_inline_result(block_id, after_line);

        let block_idx = match self.layout.iter().position(|id| *id == block_id) {
            Some(i) => i,
            None => return,
        };
        if self.text_block_at(block_idx).is_none() { return; }

        self.push_undo_snapshot();
        self.redo_stack.clear();
        self.set_focused_block(block_idx);

        let source_end = self.read_line_at(block_id, after_line).map(|l| l.len()).unwrap_or(0);
        self.safe_move_to(Cursor {
            position: Position { line: after_line, column: source_end },
            selection: None,
        });

        let paste = format!("{BINDING_LEAD}{BINDING_PREFIX} = {value}");
        self.content_mut()
            .perform(Action::Edit(text_widget::Edit::Paste(Arc::new(paste))));

        self.safe_move_to(Cursor {
            position: Position {
                line: after_line + BINDING_LEAD.matches('\n').count(),
                column: BINDING_PREFIX.len(),
            },
            selection: None,
        });

        self.last_edit = Instant::now();
        self.eval_dirty = true;
        self.reparse();
    }
}

/// builds BlockInfos from a free-standing block list.
fn build_block_infos_from(blocks: &[crate::blocks::BoxedBlock]) -> Vec<crate::module::BlockInfo> {
    use crate::heading_block::HeadingBlock;
    use crate::module::BlockInfo;
    blocks.iter().map(|block| {
        let tag = block.kind_tag();
        let (heading_level, heading_text) = if let Some(hb) = block.as_any().downcast_ref::<HeadingBlock>() {
            (hb.level.as_u8(), hb.text.clone())
        } else {
            (0, String::new())
        };
        let text_content = if tag == "text" { block.to_md() } else { String::new() };
        BlockInfo { id: block.id(), kind_tag: tag, heading_level, heading_text, text_content }
    }).collect()
}

/// concatenates the text-block sources within a module against an arbitrary block list.
fn module_text_from_blocks(module: &crate::module::Module, blocks: &[crate::blocks::BoxedBlock]) -> String {
    let mut parts = Vec::new();
    for &bid in &module.block_ids {
        if let Some(block) = blocks.iter().find(|b| b.id() == bid) && block.kind_tag() == "text" {
            parts.push(block.to_md());
        }
    }
    parts.join("\n")
}

pub(super) fn parse_let_binding(line: &str) -> Option<String> {
    let rest = line.strip_prefix("let ").or_else(|| line.strip_prefix("const "))?;
    let eq_pos = rest.find('=')?;
    if rest.as_bytes().get(eq_pos + 1) == Some(&b'=') {
        return None;
    }
    let name_part = rest[..eq_pos].trim();
    let name = if let Some(colon) = name_part.find(':') {
        name_part[..colon].trim()
    } else {
        name_part
    };
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some(name.to_string())
}

#[cfg(all(test, unix))]
mod spore_tests {
    use super::*;

    #[test]
    fn a_spore_that_is_not_where_the_program_said_is_reported_by_its_path() {
        let missing = std::env::temp_dir().join("no-spore-here").join("spore");
        let ran = run_spore(&Spore::At(missing.clone()), &std::env::temp_dir(), &["add", "libm"]);
        assert_eq!(
            ran,
            (false, format!("$ spore add libm — spore could not start from {}: No such file or directory (os error 2)", missing.display())),
            "the note shows what it asked spore for and the path nothing answered at"
        );
    }
}

#[cfg(test)]
mod staged_shims {
    use super::*;

    #[test]
    fn a_shim_rebuilt_into_other_bytes_is_staged_at_a_path_of_its_own_and_the_same_bytes_at_the_same_path() {
        let debug = std::env::temp_dir().join(format!("acord-staged-shims-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&debug);
        std::fs::create_dir_all(&debug).expect("a scratch build folder");
        let built = debug.join(SHIM_LIB);
        let stage = |bytes: &[u8]| {
            std::fs::write(&built, bytes).expect("a library is built");
            stage_shim(&debug, &built).expect("the library is staged")
        };
        let (first, again, rebuilt) = (stage(b"first build"), stage(b"first build"), stage(b"rebuilt against new dependencies"));
        let held = std::fs::read(&rebuilt).expect("the staged library is there");
        let kept = std::fs::read_dir(&debug).expect("the build folder lists").filter(|e| e.as_ref().is_ok_and(|e| e.path() != built)).count();
        std::fs::remove_dir_all(&debug).ok();
        assert_eq!((first == again, first == rebuilt, held, kept), (true, false, b"rebuilt against new dependencies".to_vec(), 1));
    }
}
