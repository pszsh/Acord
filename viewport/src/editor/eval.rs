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
    Anchor, LineDiagnostic, ResultKind, TableIndex,
    EVAL_DEBOUNCE_MS, LONG_PRESS_MS,
};
use super::types::{resolve_ref_key, RESULT_PREFIX};
use super::{block_editor_id, RenderMode};

const BINDING_LEAD: &str = "\n\n";
const BINDING_PREFIX: &str = "let ";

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
        self.markup_starts = self.block_line_starts();
        self.rebuild_modules();
        self.recognize_written(&text);
        self.markup = acord_core::markup::compute(&super::written::blanked(&text, &self.written));
        for &line in &self.written {
            self.markup.lines[line].collapse = true;
        }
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
        self.reparse();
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

        let mut eval_interp = self.new_setup_interpreter();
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

        let mut interp = self.new_setup_interpreter();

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
        let Ok(raw) = String::from_utf8(bytes) else { return };

        let clean = super::strip_result_lines(&raw);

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
            let mut nested = self.new_setup_interpreter();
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

        let mut nested = self.new_setup_interpreter();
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

    pub(super) fn run_eval(&mut self) {
        if !self.in_eval_all {
            self.module_exports_cache.borrow_mut().clear();
        }
        self.rebuild_modules();
        if !self.in_eval_all {
            self.maintain_mains();
        }

        let focused_id = match self.layout.get(self.focused_block) {
            Some(&id) => id,
            None => return,
        };
        let module = match self.modules.iter().find(|m| m.block_ids.contains(&focused_id)) {
            Some(m) => m.clone(),
            None => return,
        };

        let (code, boundaries) = self.module_code(&module);
        let block_ids: Vec<crate::selection::BlockId> = boundaries.iter().map(|&(_, id)| id).collect();

        self.scan_images(&boundaries, &block_ids);
        if self.settle_pages() {
            return;
        }
        self.scan_math(&boundaries, &block_ids);

        let has_text_eval = code.lines().any(|l| l.trim_start().starts_with("/="));
        let has_cell_formulas = self.any_visible_cell_formulas();
        if !has_text_eval && !has_cell_formulas {
            self.clear_layers_for_blocks(&block_ids);
            self.computed_cells.clear();
            return;
        }

        let mut interp = self.build_eval_interpreter(self.focused_block);
        let table_keys = self.register_visible_tables(&mut interp, self.focused_block);

        self.evaluate_cell_formulas(&mut interp, &table_keys);

        let writes = interp.drain_table_writes();
        self.apply_table_writes(writes, &table_keys);

        self.clear_layers_for_blocks(&block_ids);

        self.place_compiled(&module.name, &code, &boundaries);
    }
    pub(super) fn run_eval_all(&mut self) {
        self.module_exports_cache.borrow_mut().clear();
        self.in_eval_all = true;
        self.rebuild_modules();
        self.maintain_mains();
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
