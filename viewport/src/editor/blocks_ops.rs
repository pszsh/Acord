use std::collections::HashMap;

use crate::blocks::BoxedBlock;
use crate::heading_block::HeadingBlock;
use crate::table_block::TableBlock;
use crate::text_block::TextBlock;
use crate::text_widget::{self, Cursor, Position};

impl super::EditorState {
    pub(super) fn vec_to_registry(blocks: Vec<BoxedBlock>) -> (HashMap<crate::selection::BlockId, BoxedBlock>, Vec<crate::selection::BlockId>) {
        let mut registry = HashMap::with_capacity(blocks.len());
        let mut layout = Vec::with_capacity(blocks.len());
        for block in blocks {
            let id = block.id();
            layout.push(id);
            registry.insert(id, block);
        }
        (registry, layout)
    }

    pub(super) fn registry_to_vec(&mut self) -> Vec<BoxedBlock> {
        self.layout.iter().filter_map(|id| self.registry.remove(id)).collect()
    }

    pub(super) fn replace_blocks(&mut self, blocks: Vec<BoxedBlock>) {
        // re-keys placements by stable position across the id-minting rebuild
        let snap = self.snapshot_object_layout();
        self.registry.clear();
        self.layout.clear();
        for block in blocks {
            let id = block.id();
            self.layout.push(id);
            self.registry.insert(id, block);
        }
        self.restore_object_layout(snap);
    }

    pub(super) fn block_at(&self, idx: usize) -> Option<&BoxedBlock> {
        self.layout.get(idx).and_then(|id| self.registry.get(id))
    }

    pub(super) fn block_at_mut(&mut self, idx: usize) -> Option<&mut BoxedBlock> {
        self.layout.get(idx).copied().and_then(move |id| self.registry.get_mut(&id))
    }

    pub(super) fn insert_block(&mut self, idx: usize, block: BoxedBlock) {
        let id = block.id();
        self.layout.insert(idx, id);
        self.registry.insert(id, block);
    }

    pub(super) fn remove_block(&mut self, idx: usize) -> Option<BoxedBlock> {
        if idx < self.layout.len() {
            let id = self.layout.remove(idx);
            self.registry.remove(&id)
        } else {
            None
        }
    }

    pub(super) fn push_block(&mut self, block: BoxedBlock) {
        let id = block.id();
        self.layout.push(id);
        self.registry.insert(id, block);
    }

    pub(super) fn clear_blocks(&mut self) {
        self.layout.clear();
        self.registry.clear();
    }

    pub(super) fn block_count(&self) -> usize {
        self.layout.len()
    }

    pub(super) fn recount_block_lines(&mut self) {
        let mut line = 0;
        for &id in &self.layout {
            if let Some(block) = self.registry.get_mut(&id) {
                block.set_start_line(line);
                line += block.line_count();
            }
        }
    }

    pub(super) fn module_runs(&self) -> Vec<Vec<crate::selection::BlockId>> {
        let mut runs: Vec<Vec<crate::selection::BlockId>> = Vec::new();
        let mut i = 0;
        while i < self.layout.len() {
            let len = self.module_block_ids(self.layout[i]).len().max(1);
            let end = (i + len).min(self.layout.len());
            runs.push(self.layout[i..end].to_vec());
            i = end;
        }
        runs
    }

    pub(super) fn module_height(&self, anchor: crate::selection::BlockId) -> f32 {
        let (_w, h) = self.natural_size_for_node(&super::types::FreeNodeId::Block(anchor));
        let items: f32 = self
            .module_block_ids(anchor)
            .iter()
            .flat_map(|id| self.item_offsets(*id))
            .map(|(_line, ih)| ih)
            .sum();
        h + items
    }

    pub(super) fn move_module(&mut self, from: usize, to: usize) {
        let mut runs = self.module_runs();
        if from >= runs.len() || from == to {
            return;
        }
        let run = runs.remove(from);
        let dest = to.min(runs.len());
        runs.insert(dest, run);
        self.layout = runs.into_iter().flatten().collect();
        self.recount_block_lines();
    }

    pub(super) fn clear_layers_for_blocks(&mut self, ids: &[crate::selection::BlockId]) {
        self.eval_results.retain(|r| !ids.contains(&r.anchor.block_id));
        self.computed_tables.retain(|t| !ids.contains(&t.anchor.block_id));
        self.computed_trees.retain(|t| !ids.contains(&t.anchor.block_id));
        self.diagnostics.retain(|d| !ids.contains(&d.block_id));
    }

    pub(super) fn block_index_at_line(&self, global_line: usize) -> Option<usize> {
        for (i, &id) in self.layout.iter().enumerate() {
            if let Some(block) = self.registry.get(&id) {
                let start = block.start_line();
                let end = start + block.line_count();
                if global_line >= start && global_line < end {
                    return Some(i);
                }
            }
        }
        None
    }

    pub(super) fn text_block_at(&self, idx: usize) -> Option<&TextBlock> {
        self.block_at(idx).and_then(|b| b.as_any().downcast_ref::<TextBlock>())
    }

    pub(super) fn text_block_at_mut(&mut self, idx: usize) -> Option<&mut TextBlock> {
        self.block_at_mut(idx)
            .and_then(|b| b.as_any_mut().downcast_mut::<TextBlock>())
    }

    pub(super) fn table_block_at(&self, idx: usize) -> Option<&TableBlock> {
        self.block_at(idx).and_then(|b| b.as_any().downcast_ref::<TableBlock>())
    }

    pub(super) fn table_block_at_mut(&mut self, idx: usize) -> Option<&mut TableBlock> {
        self.block_at_mut(idx)
            .and_then(|b| b.as_any_mut().downcast_mut::<TableBlock>())
    }

    /// returns the layout index of a block id, if any.
    pub(super) fn index_of_block_id(&self, bid: crate::selection::BlockId) -> Option<usize> {
        self.layout.iter().position(|&id| id == bid)
    }

    pub(super) fn first_text_block_index(&self) -> Option<usize> {
        self.layout.iter().enumerate().find_map(|(i, id)| {
            self.registry.get(id).and_then(|b| {
                if b.as_any().is::<TextBlock>() { Some(i) } else { None }
            })
        })
    }

    fn merge_text_pair(first: &str, second: &str) -> String {
        if first.is_empty() {
            second.to_string()
        } else if second.is_empty() {
            first.to_string()
        } else {
            format!("{}\n{}", first, second)
        }
    }

    pub(super) fn merge_with_previous(&mut self, idx: usize) -> bool {
        if idx == 0 {
            return false;
        }
        let prev_idx = idx - 1;
        if self.text_block_at(prev_idx).is_none() {
            self.remove_block(prev_idx);
            let new_focus = prev_idx.min(self.block_count().saturating_sub(1));
            self.set_focused_block(new_focus);
            self.recount_block_lines();
            return true;
        }
        let prev_text = self
            .text_block_at(prev_idx)
            .map(|tb| tb.content.text())
            .unwrap_or_default();
        let cur_text = self
            .text_block_at(idx)
            .map(|tb| tb.content.text())
            .unwrap_or_default();
        let merged = Self::merge_text_pair(&prev_text, &cur_text);
        let prev_line_count = self
            .text_block_at(prev_idx)
            .map(|tb| tb.content.line_count())
            .unwrap_or(1);
        if let Some(tb) = self.text_block_at_mut(prev_idx) {
            tb.content = text_widget::Content::with_text(&merged);
        }
        self.remove_block(idx);
        self.set_focused_block(prev_idx);
        self.safe_move_to(Cursor {
            position: Position { line: prev_line_count.saturating_sub(1), column: 0 },
            selection: None,
        });
        self.recount_block_lines();
        true
    }

    pub(super) fn open_heading(&mut self, block_id: crate::selection::BlockId) {
        let Some(idx) = self.index_of_block_id(block_id) else { return };
        let Some(source) = self
            .block_at(idx)
            .filter(|b| b.as_any().is::<HeadingBlock>())
            .map(|b| b.to_md())
        else {
            return;
        };
        self.remove_block(idx);
        let lang = self.lang_str();
        let opened = TextBlock::new(crate::blocks::next_id(), &source, 0, lang);
        let opened_id = opened.id;
        self.insert_block(idx, Box::new(opened));
        self.recount_block_lines();
        self.set_focused_block(idx);
        self.safe_move_to(Cursor { position: Position { line: 0, column: source.len() }, selection: None });
        self.pending_focus = Some(super::block_editor_id(opened_id));
        self.reparse();
    }

    pub(super) fn merge_with_next(&mut self, idx: usize) -> bool {
        let next_idx = idx + 1;
        if next_idx >= self.block_count() {
            return false;
        }
        if self.text_block_at(next_idx).is_none() {
            self.remove_block(next_idx);
            self.recount_block_lines();
            return true;
        }
        let cur_text = self
            .text_block_at(idx)
            .map(|tb| tb.content.text())
            .unwrap_or_default();
        let next_text = self
            .text_block_at(next_idx)
            .map(|tb| tb.content.text())
            .unwrap_or_default();
        let merged = Self::merge_text_pair(&cur_text, &next_text);
        if let Some(tb) = self.text_block_at_mut(idx) {
            tb.content = text_widget::Content::with_text(&merged);
        }
        self.remove_block(next_idx);
        self.recount_block_lines();
        true
    }
}

#[cfg(test)]
mod reorder_undo_tests {
    use crate::editor::EditorState;

    #[test]
    fn move_module_undo_redo_restores_order() {
        let mut ed = EditorState::new();
        ed.set_text("# A\n\n# B\n\n# C");
        let before = ed.get_clean_text();
        assert!(ed.module_runs().len() >= 3, "expected 3 modules, got: {before:?}");

        ed.push_undo_snapshot();
        ed.move_module(0, 2);
        let after = ed.get_clean_text();
        assert_ne!(before, after, "reorder should change document order");

        ed.perform_undo();
        assert_eq!(ed.get_clean_text(), before, "undo should restore original order");

        ed.perform_redo();
        assert_eq!(ed.get_clean_text(), after, "redo should reapply the reorder");
    }

    #[test]
    fn relative_drag_reorder_is_undoable() {
        use iced_wgpu::core::Point;
        let mut ed = EditorState::new();
        ed.set_text("# A\n\n# B\n\n# C");
        let before = ed.get_clean_text();

        let first_id = ed.layout[0];
        ed.cursor_pos = Point::new(0.0, 0.0);
        ed.begin_promote_block(first_id);
        ed.cursor_pos = Point::new(0.0, 500.0);
        ed.tick_promote_drag();

        let after = ed.get_clean_text();
        assert_ne!(before, after, "relative drag should reorder the modules");

        ed.perform_undo();
        assert_eq!(ed.get_clean_text(), before, "undo should restore original order");
    }
}

#[cfg(test)]
mod open_heading_tests {
    use crate::editor::{EditorState, Message};
    use crate::text_widget::{Action, Edit};

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
    }

    fn kinds(ed: &EditorState) -> Vec<&'static str> {
        ed.layout.iter().map(|id| ed.registry[id].kind_tag()).collect()
    }

    #[test]
    fn a_double_clicked_heading_opens_as_the_line_it_was_written_as() {
        let mut ed = EditorState::new();
        ed.set_text("# Title\n\nbody\n\n---");
        let written = ed.get_clean_text();
        ed.update(Message::OpenHeading(ed.layout[0]));
        is((kinds(&ed), ed.get_clean_text()), (vec!["text", "text", "hr"], written.clone()), "the title after a double-click")
            .expect("the heading opens as text holding the line it was written as");

        let mut ed = EditorState::new();
        ed.set_text("# Title\n\nbody\n\n---");
        ed.update(Message::OpenHeading(ed.layout[2]));
        is((kinds(&ed), ed.get_clean_text()), (vec!["text", "text", "hr"], written), "a rule after a double-click")
            .expect_err("only a heading opens, so a rule stays a rule");
    }

    #[test]
    fn an_opened_heading_stays_open_while_typing_and_enter_closes_it() {
        let mut ed = EditorState::new();
        ed.set_text("# Title\n\nbody");
        ed.update(Message::OpenHeading(ed.layout[0]));
        ed.update(Message::BlockAction(0, Action::Edit(Edit::Insert('s'))));
        is(kinds(&ed), vec!["text", "text"], "an opened title with a letter typed")
            .expect("typing keeps the heading open as text");
        ed.update(Message::BlockAction(0, Action::Edit(Edit::Enter)));
        is((kinds(&ed), ed.get_clean_text()), (vec!["heading", "text"], "# Titles\n\n\nbody".to_string()), "the opened title after Enter")
            .expect("Enter closes the heading again with the typed letter in it");
    }
}
