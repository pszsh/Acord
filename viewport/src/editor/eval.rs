use std::sync::Arc;
use std::time::Instant;

use iced_widget::markdown;

use crate::blocks;
use crate::table_block::TableBlock;
use crate::text_block::TextBlock;
use crate::text_widget::{self, Action, Cursor, Position};

use super::types::{
    Anchor, LineDiagnostic, ResultKind,
    EVAL_DEBOUNCE_MS, LONG_PRESS_MS,
};
use super::types::RESULT_PREFIX;
use super::{block_editor_id, RenderMode};

const BINDING_LEAD: &str = "\n\n";
const BINDING_PREFIX: &str = "let ";

fn resolve_span_in_text(text: &str, span: Option<acord_core::diagnostic::Span>) -> Option<(usize, usize, usize)> {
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

    pub fn set_diagnostics(&mut self, diags: Vec<acord_core::diagnostic::Diagnostic>) {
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
            let local = acord_core::diagnostic::Span::new(span.start - *start, span.end.saturating_sub(*start));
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

    pub(super) fn run_eval(&mut self) {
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

        self.clear_layers_for_blocks(&block_ids);
        if !self.answers.is_empty() {
            return self.place_answers(&code, &boundaries);
        }
        let neighbours = self.neighbours(&module, &code);
        match self.has_formulas(&module) {
            true => self.place_formulas(&module, &code, &neighbours),
            false => self.computed_cells.retain(|(id, _, _), _| !module.block_ids.contains(id)),
        }
        if code.lines().any(|line| line.trim_start().starts_with("/=")) {
            self.place_compiled(&module.name, &code, &boundaries, &neighbours);
        }
    }

    pub(super) fn run_eval_all(&mut self) {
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
