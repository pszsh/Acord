use std::collections::HashMap;
use std::time::Instant;

use iced_wgpu::core::keyboard::Modifiers;
use iced_wgpu::core::widget::Id as WidgetId;
use iced_wgpu::core::Point;
use iced_widget::markdown;

use crate::blocks::{self, BoxedBlock};
use crate::table_block::TableBlock;
use crate::text_widget;

use super::types::{
    ComputedImage, ComputedMath, ComputedTable, ComputedTree, ContextMenuState, EditKind, FindState,
    FreeNodeId, FreePlacement, ImageCacheEntry, InlinePressState, InlineResult, LayoutMode, PageEdit,
    LineDiagnostic, LineIndicator, MenuCategory, PromoteDragState, RenderMode, ResizeDragState,
    SettingsView, ShellAction, UndoSnapshot,
};

pub type InterpSetup = std::rc::Rc<dyn Fn(&mut acord_core::interp::Interpreter)>;

pub struct EditorState {
    pub registry: HashMap<crate::selection::BlockId, BoxedBlock>,
    pub layout: Vec<crate::selection::BlockId>,
    pub modules: Vec<crate::module::Module>,
    pub focused_block: usize,
    pub font_size: f32,
    pub preview: bool,
    pub render_mode: RenderMode,
    pub inserting: bool,
    pub(crate) typing_in_a_field: bool,
    pub(super) vim_search: Option<(String, bool)>,
    pub(super) vim_found: Vec<std::ops::Range<usize>>,
    pub(super) vim_searched: Option<u64>,
    pub(super) vim_shown: bool,
    pub(super) found: HashMap<crate::selection::BlockId, Vec<crate::text_widget::Found>>,
    pub(super) macro_paste: Option<String>,
    pub parsed: Vec<markdown::Item>,
    pub markup: acord_core::markup::Markup,
    pub(super) markup_starts: HashMap<crate::selection::BlockId, usize>,
    pub previews: Vec<crate::editor::types::NotePreview>,
    pub(super) doc_dir: Option<std::path::PathBuf>,
    pub lang: Option<String>,
    pub(super) lang_ext: Option<String>,
    pub source_file: bool,
    pub(super) ext: String,
    pub file_layout: acord_core::encoding::Layout,
    pub(super) inspected: Option<Result<(usize, Vec<u8>), String>>,
    pub ids: crate::editor::types::EditorIds,
    pub(super) eval_dirty: bool,
    pub(super) last_edit: Instant,

    pub(super) undo_stack: Vec<UndoSnapshot>,
    pub(super) redo_stack: Vec<UndoSnapshot>,
    pub(super) last_edit_kind: EditKind,
    pub(super) last_edit_time: Instant,

    pub find: FindState,
    pub pending_focus: Option<WidgetId>,
    pending_frames: Vec<String>,
    framed: std::collections::HashMap<String, Vec<(String, Vec<usize>)>>,

    pub(super) fallback_text: text_widget::Content,

    /// live keyboard modifier state
    pub mods: Modifiers,

    pub(crate) selection: crate::selection::Selection,
    /// current key-routing path
    pub(crate) focus: Option<crate::selection::NodePath>,
    /// path of the cell currently in text-input edit mode
    #[allow(dead_code)]
    pub(crate) editing: Option<crate::selection::NodePath>,
    /// cmd+a escalation flag for whole-document selection
    pub cmd_a_armed: bool,
    /// whole-document selection mode flag
    pub all_blocks_selected: bool,
    /// latest cursor position in viewport coordinates
    pub cursor_pos: Point,
    /// active context menu state, if any
    pub context_menu: Option<ContextMenuState>,

    pub eval_results: Vec<InlineResult>,
    pub(super) acts: Vec<acord_core::interp::Act>,
    pub(super) refused_act: Option<String>,
    pub link_line: Option<usize>,
    pub changed_lines: Vec<(usize, crate::workspace::LineChange)>,
    pub seed_marks: Vec<crate::seeds::SeedMark>,
    pub sapling: bool,
    pub inline_tests: Vec<(usize, String)>,
    pub tests_inline: bool,
    pub(super) conflict: Option<super::conflict::Conflict>,
    pub(super) review: Option<super::review::Review>,
    pub(super) ask: Option<super::ask::Ask>,
    pub(super) held: super::ask::Docket,
    pub(super) expanded_errors: std::collections::HashSet<(crate::selection::BlockId, usize)>,
    pub(super) notices: Vec<crate::editor::types::Notice>,
    pub(super) cargo_output: HashMap<String, (bool, String)>,
    pub(super) crate_warning_shown: bool,
    pub(super) crate_error: Option<String>,
    pub(super) parse_error: Option<String>,
    pub(super) crate_failed_key: Option<u64>,
    pub(super) declared_crates: Vec<String>,
    pub(super) module_exports_cache:
        std::cell::RefCell<HashMap<String, acord_core::interp::ModuleExports>>,
    pub(super) in_eval_all: bool,
    pub(super) crate_polled: Instant,
    pub(super) crate_cache_dir: Option<std::path::PathBuf>,
    pub(super) doc_layer: Option<spore::cordial::DocumentLayer>,
    pub(super) jit: Option<spore::cordial::Jit>,
    pub(super) crate_shim: Option<(acord_scion::LoadedShim, u64)>,
    pub(super) crate_job: Option<super::eval::CrateJob>,
    pub diagnostics: Vec<LineDiagnostic>,
    pub computed_tables: Vec<ComputedTable>,
    pub computed_trees: Vec<ComputedTree>,
    pub tree_folds: HashMap<(crate::selection::BlockId, usize, Vec<usize>), bool>,
    /// per-cell evaluated formula results, keyed by (block_id, col, row)
    pub computed_cells: HashMap<(crate::selection::BlockId, u32, u32), acord_core::interp::Value>,

    /// active long-press state for the result-copy gesture
    pub inline_press: Option<InlinePressState>,

    /// gutter line-indicator mode
    pub line_indicator: LineIndicator,
    /// whether the gutter line numbers cycle through the rainbow palette
    pub gutter_rainbow: bool,
    pub pending_clipboard: Option<String>,

    pub computed_images: Vec<ComputedImage>,
    pub image_cache: HashMap<String, ImageCacheEntry>,
    pub pending_pages: Vec<PageEdit>,

    pub computed_maths: Vec<ComputedMath>,
    pub math_cache: HashMap<String, crate::math::MathFragment>,

    /// previous global cursor line, used to detect line changes
    pub(super) prev_cursor_line: usize,

    pub menu_open: Option<MenuCategory>,
    pub pending_shell_action: Option<ShellAction>,
    pub settings_open: bool,
    pub settings_view: SettingsView,
    pub settings_tab: super::types::SettingsTab,

    pub color_picker: Option<super::types::ColorPickerState>,
    pub free_placements: HashMap<FreeNodeId, FreePlacement>,
    pub object_modes: HashMap<FreeNodeId, LayoutMode>,
    /// placements and modes parked by stable key during Editor mode
    pub parked_objects: Vec<(String, Option<FreePlacement>, Option<LayoutMode>)>,
    pub frozen_doc_size: Option<(f32, f32)>,
    pub viewport_size: (f32, f32),
    pub promote_drag: Option<PromoteDragState>,
    pub promote_snapshot_pushed: bool,
    pub resize_drag: Option<ResizeDragState>,
    pub active_free: Option<FreeNodeId>,
    /// the layout mode a freshly-dragged object starts as
    pub default_object_mode: LayoutMode,
    pub snapping: bool,

    /// cached document-wide identifier rainbow map, recomputed on text change only.
    pub(super) cached_user_idents: HashMap<String, u8>,
    /// custom keyword/builtin/type table layered on top of Cordial.
    pub syntax_rules: crate::syntax::SyntaxRules,
    /// optional rules for highlighting inline eval output.
    pub(super) eval_highlight: Option<crate::syntax::SyntaxRules>,
    pub(super) section_picks: super::sections::SectionPicks,
    /// deferred-rebuild arm; set on edit, cleared on debounce fire.
    pub(super) heavy_pending: bool,
    /// setup applied to every interpreter the editor builds for eval.
    pub(super) interp_setup: Option<InterpSetup>,
    pub(super) viewing: super::placement::Viewing,
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorState {
    pub fn new() -> Self {
        let sample = "# ";
        let block_vec = blocks::parse_blocks(sample, "rust");
        let (registry, layout) = Self::vec_to_registry(block_vec);
        Self {
            registry,
            layout,
            modules: Vec::new(),
            focused_block: 0,
            font_size: crate::spacing::Spacing::DEFAULT_SIZE,
            preview: false,
            render_mode: RenderMode::Live,
            inserting: true,
            typing_in_a_field: false,
            vim_search: None,
            vim_found: Vec::new(),
            vim_searched: None,
            vim_shown: false,
            found: HashMap::new(),
            macro_paste: None,
            parsed: Vec::new(),
            markup: Default::default(),
            markup_starts: HashMap::new(),
            previews: Vec::new(),
            doc_dir: None,
            lang: None,
            lang_ext: None,
            source_file: false,
            ext: String::new(),
            file_layout: Default::default(),
            inspected: None,
            ids: crate::editor::types::EditorIds::prefixed(""),
            eval_dirty: false,
            last_edit: Instant::now(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit_kind: EditKind::Other,
            last_edit_time: Instant::now(),
            find: FindState::new(),
            pending_focus: None,
            pending_frames: Vec::new(),
            framed: std::collections::HashMap::new(),
            fallback_text: text_widget::Content::with_text(""),
            mods: Modifiers::default(),
            selection: crate::selection::Selection::None,
            focus: None,
            editing: None,
            cmd_a_armed: false,
            all_blocks_selected: false,
            cursor_pos: Point::ORIGIN,
            context_menu: None,
            eval_results: Vec::new(),
            acts: Vec::new(),
            refused_act: None,
            link_line: None,
            changed_lines: Vec::new(),
            seed_marks: Vec::new(),
            sapling: false,
            inline_tests: Vec::new(),
            tests_inline: false,
            conflict: None,
            review: None,
            ask: None,
            held: super::ask::Docket::default(),
            expanded_errors: std::collections::HashSet::new(),
            notices: Vec::new(),
            cargo_output: HashMap::new(),
            crate_warning_shown: false,
            crate_error: None,
            parse_error: None,
            crate_failed_key: None,
            declared_crates: Vec::new(),
            module_exports_cache: std::cell::RefCell::new(HashMap::new()),
            in_eval_all: false,
            crate_polled: Instant::now(),
            crate_cache_dir: None,
            doc_layer: None,
            jit: None,
            crate_shim: None,
            crate_job: None,
            diagnostics: Vec::new(),
            computed_tables: Vec::new(),
            computed_trees: Vec::new(),
            tree_folds: HashMap::new(),
            computed_cells: HashMap::new(),
            inline_press: None,
            line_indicator: LineIndicator::On,
            gutter_rainbow: true,
            pending_clipboard: None,
            computed_images: Vec::new(),
            image_cache: HashMap::new(),
            pending_pages: Vec::new(),
            computed_maths: Vec::new(),
            math_cache: HashMap::new(),
            prev_cursor_line: 0,
            menu_open: None,
            pending_shell_action: None,
            settings_open: false,
            settings_view: SettingsView::default(),
            settings_tab: Default::default(),
            color_picker: None,
            free_placements: HashMap::new(),
            object_modes: HashMap::new(),
            parked_objects: Vec::new(),
            frozen_doc_size: None,
            viewport_size: (0.0, 0.0),
            promote_drag: None,
            promote_snapshot_pushed: false,
            resize_drag: None,
            active_free: None,
            default_object_mode: LayoutMode::Relative,
            snapping: true,
            cached_user_idents: HashMap::new(),
            syntax_rules: crate::syntax::SyntaxRules::cordial(),
            section_picks: Default::default(),
            heavy_pending: false,
            interp_setup: None,
            eval_highlight: None,
            viewing: super::placement::Viewing::default(),
        }
    }

    pub fn set_eval_highlight(&mut self, rules: Option<crate::syntax::SyntaxRules>) {
        self.eval_highlight = rules;
    }

    pub fn set_crate_cache_dir<P: Into<std::path::PathBuf>>(&mut self, dir: P) {
        self.crate_cache_dir = Some(dir.into());
    }

    pub fn doc_dir(&self) -> Option<&std::path::Path> {
        self.doc_dir.as_deref()
    }

    pub fn start_jit(&mut self, finished: impl Fn() + Send + 'static) {
        self.jit.get_or_insert_with(|| spore::cordial::Jit::started(finished));
    }

    pub fn compiled_arrived(&mut self) {
        if let Some(jit) = &self.jit {
            jit.release();
        }
        if self.render_mode == RenderMode::Live {
            self.run_eval();
        }
    }

    pub fn set_doc_dir(&mut self, dir: Option<std::path::PathBuf>) {
        self.doc_dir = dir;
    }

    pub(super) fn table_cells(&self, block_id: crate::selection::BlockId) -> Option<&[Vec<acord_core::markup::Cell>]> {
        let start = self.markup_starts.get(&block_id)?;
        self.markup.tables.get(start).map(Vec::as_slice)
    }

    pub(super) fn block_markup(&self, block_id: crate::selection::BlockId, line_count: usize) -> &[acord_core::markup::LineMarkup] {
        let lines = &self.markup.lines;
        match self.markup_starts.get(&block_id) {
            Some(&start) if start + line_count <= lines.len() => &lines[start..start + line_count],
            _ => &[],
        }
    }

    pub fn set_interpreter_setup<F>(&mut self, setup: F)
    where
        F: Fn(&mut acord_core::interp::Interpreter) + 'static,
    {
        self.interp_setup = Some(std::rc::Rc::new(setup));
    }

    /// the loaded crate shim, absent until a shim build completes.
    pub fn crate_layer(&self) -> Option<acord_scion::CrateLayer> {
        self.crate_shim.as_ref().map(|(shim, _)| shim.layer())
    }

    /// fresh interpreter with the registered project setup and crate layer applied.
    /// bare interpreter with the project setup applied: enough to tokenize, classify and parse.
    pub(super) fn new_setup_interpreter(&self) -> acord_core::interp::Interpreter {
        let mut i = acord_core::interp::Interpreter::new();
        i.set_limits(acord_core::interp::limits::Limits::EDITOR);
        if let Some(setup) = &self.interp_setup {
            setup(&mut i);
        }
        i
    }

    /// interpreter equipped to run the document: project setup, crate calls, compiled dispatch.
    pub fn new_eval_interpreter(&self) -> acord_core::interp::Interpreter {
        let mut i = self.new_setup_interpreter();
        if let Some(layer) = &self.doc_layer {
            let _ = layer.apply_crates(&mut i);
        }
        if let Some(jit) = &self.jit {
            jit.attached(&mut i);
        }
        i
    }

    /// replaces the active syntax rule set.
    pub fn set_syntax_rules(&mut self, rules: crate::syntax::SyntaxRules) {
        self.syntax_rules = rules;
    }

    /// recomputes cached syntax idents and minimap lines from current document text.
    pub(super) fn refresh_text_caches(&mut self) {
        let text = self.full_text();
        self.cached_user_idents = crate::syntax::scan_user_idents_in(&text);
        self.section_picks.follow(&text);
        self.refresh_highlights(super::sections::Refresh::Missing);
    }

    /// returns the queued shell action and clears it
    pub fn take_pending_shell_action(&mut self) -> Option<ShellAction> {
        self.pending_shell_action.take()
    }

    pub fn take_pending_frames(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_frames)
    }

    pub(super) fn frame_if_reshaped(&mut self, anchor: &crate::editor::Anchor, tree: &acord_core::interp::Tree) {
        if !tree.is_diagram() {
            return;
        }
        let id = self.ids.graph_for(anchor);
        let shape: Vec<(String, Vec<usize>)> = tree.nodes.iter().map(|n| (n.label.clone(), n.links.clone())).collect();
        if self.framed.get(&id) != Some(&shape) {
            self.framed.insert(id.clone(), shape);
            self.pending_frames.push(id);
        }
    }

    pub(super) fn graph_room(&self) -> f32 {
        self.viewport_size.1 - crate::editor::TITLE_BAR_H - self.line_height() - crate::editor::TEXT_BOTTOM_PAD
    }

    pub fn take_pending_focus(&mut self) -> Option<WidgetId> {
        self.pending_focus.take()
    }

    pub fn with_ids(mut self, prefix: &str) -> Self {
        self.ids = crate::editor::types::EditorIds::prefixed(prefix);
        self
    }

    pub fn scroll_line(&self) -> usize {
        self.content().scroll_line()
    }

    pub fn scroll_to_line(&mut self, line: usize) {
        self.content_mut().jump_to_line(line);
        self.viewing.mark_scrolled();
    }

    pub fn last_line(&self) -> usize {
        self.content().line_count().saturating_sub(1)
    }

    pub fn take_acts(&mut self) -> Vec<acord_core::interp::Act> {
        std::mem::take(&mut self.acts)
    }

    pub(super) fn take_up_act(&mut self, act: acord_core::interp::Act) {
        match act.undeclared {
            true => {
                self.refused_act =
                    Some(format!("`{}` is not an act its host declared, so nothing was done", act.name));
            }
            false => {
                self.refused_act = None;
                self.acts.push(act);
            }
        }
    }

    pub fn set_lang_from_ext(&mut self, ext: &str) {
        self.ext = ext.to_string();
        let shown = self.file_layout.lang().unwrap_or(ext);
        self.lang_ext = super::lang_from_extension(shown);
        self.source_file = super::is_source_extension(shown);
        let text = self.get_clean_text();
        self.resolve_lang(&text);
    }

    pub(super) fn resolve_lang(&mut self, text: &str) {
        self.lang = match &self.lang_ext {
            Some(from_ext) => Some(from_ext.clone()),
            None => super::lang_from_text(text),
        };
    }

    pub(super) fn lang_str(&self) -> String {
        self.lang.clone().unwrap_or_default()
    }

    pub(super) fn is_code(&self) -> bool {
        self.source_file || self.lang.is_some()
    }

    pub(super) fn conceals(&self) -> bool {
        self.render_mode.conceals_source() && !self.is_code()
    }

    pub fn text_font(&self) -> iced_wgpu::core::Font {
        match self.is_code() {
            true => crate::fonts::CODE_FONT,
            false => crate::fonts::TEXT_FONT,
        }
    }

    /// returns the tab width in spaces
    pub(super) fn tab_width(&self) -> usize {
        4
    }

    pub(super) fn spacing(&self) -> crate::spacing::Spacing {
        crate::spacing::Spacing::of(self.font_size)
    }

    pub(super) fn line_height(&self) -> f32 {
        self.spacing().line()
    }

    /// returns true while an eval debounce is pending
    pub fn has_pending_eval(&self) -> bool {
        self.eval_dirty
            || self.heavy_pending
            || self.crate_job.is_some()
            || self.inline_press.as_ref().is_some_and(|s| !s.fired_long_press)
            || self.layout.iter().any(|id| {
                self.registry.get(id)
                    .and_then(|b| b.as_any().downcast_ref::<TableBlock>())
                    .is_some_and(|tb| tb.has_pending_hover())
            })
    }

    /// walks the live blocks in document order.
    pub fn iter_blocks(&self) -> impl Iterator<Item = &BoxedBlock> {
        self.layout.iter().filter_map(move |id| self.registry.get(id))
    }

    pub fn get_clean_text(&self) -> String {
        self.full_text()
    }
}

#[cfg(test)]
mod limits {
    use super::*;
    use acord_core::interp::limits::Limits;

    const RUNAWAY: &str = "let i = 0\nwhile (true) {\n    i = i + 1\n}";

    fn ran(ed: &EditorState, src: &str) -> Result<(), String> {
        ed.new_setup_interpreter().exec(src).map(|_| ()).map_err(|e| e.to_string())
    }

    #[test]
    fn the_editor_stops_a_runaway_loop_instead_of_freezing() {
        assert_eq!(ran(&EditorState::new(), RUNAWAY), Err("loop exceeded 1000000 iterations".to_string()));
    }

    #[test]
    fn a_host_sets_its_own_limits_over_the_editors() {
        let mut ed = EditorState::new();
        ed.set_interpreter_setup(|i| i.set_limits(Limits { call_depth: None, iterations: Some(5), number_digits: None }));
        assert_eq!(ran(&ed, RUNAWAY), Err("loop exceeded 5 iterations".to_string()));
    }
}
