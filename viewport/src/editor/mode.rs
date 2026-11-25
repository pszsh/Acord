use crate::blocks;
use crate::heading_block::HeadingBlock;
use crate::hr_block::HrBlock;
use crate::text_block::TextBlock;

use super::{block_editor_id, RenderMode};

impl super::EditorState {
    /// returns the layout block ids belonging to the module anchored by the given block.
    pub fn module_block_ids(&self, anchor: crate::selection::BlockId) -> Vec<crate::selection::BlockId> {
        let Some(start) = self.layout.iter().position(|id| *id == anchor) else { return Vec::new() };
        let anchor_block = match self.registry.get(&anchor) {
            Some(b) => b,
            None => return Vec::new(),
        };
        let any = anchor_block.as_any();
        let is_module_anchor = any.is::<HeadingBlock>() || any.is::<HrBlock>();
        if !is_module_anchor {
            return vec![anchor];
        }
        let mut ids = vec![anchor];
        for &next_id in &self.layout[start + 1..] {
            let Some(block) = self.registry.get(&next_id) else { break };
            let any = block.as_any();
            if any.is::<HeadingBlock>() || any.is::<HrBlock>() {
                break;
            }
            ids.push(next_id);
        }
        ids
    }

    pub fn enter_editor_mode(&mut self) {
        if self.render_mode == RenderMode::Editor { return; }
        self.push_undo_snapshot();
        // parks placements by stable key before editor collapses the block layout
        self.parked_objects = self.snapshot_object_layout();
        self.free_placements.clear();
        self.object_modes.clear();
        let full = self.full_text();
        self.clear_blocks();
        let lang = self.lang_str();
        self.push_block(Box::new(TextBlock::new(blocks::next_id(), &full, 0, lang)));
        self.recount_block_lines();
        self.set_focused_block(0);
        self.render_mode = RenderMode::Editor;
        self.all_blocks_selected = false;
        self.editing = None;
        self.eval_results.clear();
        self.computed_tables.clear();
        self.computed_trees.clear();
        self.tree_folds.clear();
        self.computed_cells.clear();
        if let Some(tb) = self.text_block_at(0) {
            self.pending_focus = Some(block_editor_id(tb.id));
        }
    }

    /// switches back to live mode and reparses the buffer into blocks
    pub fn exit_editor_mode(&mut self) {
        if self.render_mode != RenderMode::Editor { return; }
        let text = self.content().text();
        let lang = self.lang_str();
        self.replace_blocks(blocks::parse_blocks(&text, &lang));
        self.recount_block_lines();
        if self.focused_block >= self.block_count() {
            self.set_focused_block(0);
        }
        self.render_mode = RenderMode::Live;
        self.reparse();
        // re-keys the parked placements onto the rebuilt blocks
        let parked = std::mem::take(&mut self.parked_objects);
        self.restore_object_layout(parked);
    }

    pub fn reads_only(&self) -> bool {
        match self.render_mode {
            RenderMode::View => true,
            RenderMode::Editor => !self.inserting,
            RenderMode::Live => false,
        }
    }

    pub fn view_mode(&self) -> super::Message {
        match self.settings_view.view_shows.as_str() {
            "editor" => super::Message::SetSourceView,
            _ => super::Message::SetRenderMode(RenderMode::View),
        }
    }

    pub fn after_escape(&self) -> super::Message {
        escaped_to(self.render_mode, self.inserting, self.view_mode(), self.settings_view.escape_reaches_live)
    }

    pub fn enter_view_mode(&mut self) {
        if self.render_mode == RenderMode::View { return; }
        if self.render_mode == RenderMode::Editor {
            let text = self.content().text();
            let lang = self.lang_str();
            self.replace_blocks(blocks::parse_blocks(&text, &lang));
            self.recount_block_lines();
            if self.focused_block >= self.block_count() {
                self.set_focused_block(0);
            }
            self.reparse();
            let parked = std::mem::take(&mut self.parked_objects);
            self.restore_object_layout(parked);
        }
        self.render_mode = RenderMode::View;
    }
}

fn escaped_to(mode: RenderMode, inserting: bool, view: super::Message, escape_reaches_live: bool) -> super::Message {
    let around = match escape_reaches_live {
        true => RenderMode::Live,
        false => RenderMode::Editor,
    };
    match mode {
        RenderMode::Live => super::Message::SetRenderMode(RenderMode::Editor),
        RenderMode::Editor if inserting => view,
        RenderMode::Editor | RenderMode::View => super::Message::SetRenderMode(around),
    }
}

fn escapes(view_shows: &str, escape_reaches_live: bool, from: (RenderMode, bool), wanted: &str) -> Result<(), String> {
    let view = match view_shows {
        "editor" => super::Message::SetSourceView,
        _ => super::Message::SetRenderMode(RenderMode::View),
    };
    let got = format!("{:?}", escaped_to(from.0, from.1, view, escape_reaches_live));
    match got == wanted {
        true => Ok(()),
        false => Err(format!("Escape from {from:?}, View showing {view_shows} and Live in the cycle {escape_reaches_live}, gave {got}, wanted {wanted}")),
    }
}

#[sapling::seed(editor::mode::escaped_to)]
fn escape_cycles_through_the_view_the_setting_names_and_leaves_live_out_when_asked() -> Result<(), String> {
    escapes("editor", true, (RenderMode::Editor, true), "SetSourceView")?;
    escapes("live", true, (RenderMode::Editor, true), "SetRenderMode(View)")?;
    escapes("editor", false, (RenderMode::Editor, false), "SetRenderMode(Editor)")?;
    escapes("live", false, (RenderMode::View, true), "SetRenderMode(Editor)")
}

#[sapling::breaks(escape_cycles_through_the_view_the_setting_names_and_leaves_live_out_when_asked)]
fn with_live_in_the_cycle_view_goes_on_to_live() -> Result<(), String> {
    escapes("live", true, (RenderMode::View, true), "SetRenderMode(Editor)")
}
