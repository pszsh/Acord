use std::collections::HashMap;
use std::time::Instant;

use iced_wgpu::core::text::Highlight;
use iced_wgpu::core::{border, padding, Font, Point};
use iced_widget::markdown;

use crate::palette;
use crate::table_block::TableMessage;
use crate::text_widget;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    /// blocks rendered, eval runs, tables interactive
    Live,
    /// raw markdown in one text_editor, no eval, no block splitting
    Editor,
    /// read-only rendered view
    View,
}

impl RenderMode {
    pub fn conceals_source(self) -> bool {
        self != RenderMode::Editor
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    /// objects float on layers above zero with absolute coordinates
    Free,
    /// objects stay on layer 0 and reorder by drag
    Relative,
    /// objects sit at fixed positions and layer 0 wraps around the cutouts
    Anchored,
}

/// gutter line-number and cursorline display mode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineIndicator {
    /// absolute line numbers with full-row cursorline band
    On,
    /// no line numbers and no cursorline band
    Off,
    /// vim-style relative line numbers with cursorline band
    Vim,
}

impl LineIndicator {
    pub fn from_name(s: &str) -> Self {
        match s {
            "off" => LineIndicator::Off,
            "vim" => LineIndicator::Vim,
            _ => LineIndicator::On,
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum Message {
    Resolve(super::Choice),
    BlockAction(usize, text_widget::Action),
    FocusBlock(usize),
    EditorAction(text_widget::Action),
    TogglePreview,
    MarkdownLink(markdown::Uri),
    InsertTable,
    ToggleBold,
    ToggleItalic,
    ToggleStrike,
    ToggleUnderline,
    ToggleBlockquote,
    ClearStyle,
    Wheel(iced_wgpu::core::mouse::ScrollDelta),
    ShowTextContextMenu(usize),
    OpenTest(std::path::PathBuf, usize),
    AddSeed(usize),
    /// wraps the selection in matching delimiters, or unwraps an existing pair
    WrapWith(&'static str, &'static str),
    /// inserts paired brackets and places the cursor between them
    AutoPair(&'static str, &'static str),
    /// incremental scope exit with newline-sandwich placement
    FixUp,
    Evaluate,
    /// evaluates every module in document order
    EvalAll,
    SmartEval,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Undo,
    Redo,
    ToggleFind,
    HideFind,
    FindQueryChanged(String),
    FindNext,
    FindPrev,
    ReplaceQueryChanged(String),
    ReplaceOne,
    ReplaceAll,
    ToggleRegex,
    ToggleFlag(char),
    SetSourceView,
    TableMsg(usize, TableMessage),
    DeleteCurrentTable,
    FocusedTableOp(TableMessage),
    TableTab,
    TableShiftTab,
    TableEnter,
    /// up arrow on a table's top row escapes upward
    EscapeTableUp(usize),
    /// down arrow on a table's last row escapes downward
    EscapeTableDown(usize),
    /// moves the focused cell up by one row, staying inside the same table
    TableMoveUp,
    /// moves the focused cell down by one row, staying inside the same table
    TableMoveDown,
    /// moves the focused cell left by one column
    TableMoveLeft,
    /// moves the focused cell right by one column
    TableMoveRight,
    /// backspace or delete on a selected (not editing) cell
    ClearSelectedCell,
    /// second cmd+a press escalates to whole-document selection
    SelectAllBlocks,
    /// backspace or delete while all blocks are selected
    ClearAllBlocks,
    /// cmd+backspace while all blocks are selected
    DeleteAllBlocks,
    /// right-click on a table cell
    ShowContextMenu { block_idx: usize },
    /// right-click on a block or image
    ShowObjectContextMenu { node_id: FreeNodeId },
    /// detaches an object to an absolute spot at the cursor
    PinObject(FreeNodeId),
    /// returns an object to inline flow
    UnpinObject(FreeNodeId),
    /// explicitly closes the context menu
    HideContextMenu,
    /// pushes a literal string into the clipboard out-channel
    CopyLiteral(String),
    /// copies the current table selection as TSV
    CopyFocusedTableSelection,
    CutFocusedTableSelection,
    PasteIntoFocusedTable,
    /// escape from cell edit mode
    ExitCellEdit,
    /// replaces the selected cell with one character and enters edit mode
    EnterCellEditWithChar(char),
    /// tab key indents the current line
    IndentTab,
    OutdentTab,
    SetRenderMode(RenderMode),
    /// mouse pressed on an inline result, arms the long-press timer
    InlineResultPress { block_id: crate::selection::BlockId, after_line: usize },
    /// mouse released anywhere, cancels a pending long-press
    InlineResultRelease,
    /// double-click on an inline result
    InlineResultDoubleClick { block_id: crate::selection::BlockId, after_line: usize },
    TreeToggle { block_id: crate::selection::BlockId, after_line: usize, path: Vec<usize> },
    TreeAct(acord_core::interp::Act),
    /// mouse pressed on a heading or hr block, arms a free-layer drag.
    BlockPromotePress(crate::selection::BlockId),
    OpenHeading(crate::selection::BlockId),
    OpenNote { line: usize },
    HoverPreview(Option<(usize, iced_wgpu::core::Rectangle)>),
    OpenPreview { entry: usize, at: Option<iced_wgpu::core::Rectangle>, depth: usize },
    ClosePreviews,
    /// mouse pressed on an inline image, arms a free-layer drag.
    ImagePromotePress { block_id: crate::selection::BlockId, after_line: usize, src: String },
    /// mouse released after a block or image promote press.
    PromoteRelease,
    /// mouse pressed on a resize band of a free-layer object.
    ResizePress { node_id: FreeNodeId, horiz: bool, vert: bool },
    /// mouse released after a resize press.
    ResizeRelease,
    /// drops the active free-layer selection.
    DeselectFree,
    /// sets the default mode new dragged-out objects start as.
    SetLayoutMode(LayoutMode),
    /// sets the layout mode of one existing object.
    SetObjectMode { node_id: FreeNodeId, mode: LayoutMode },
    /// toggles 0.25-line snap on drags and resizes.
    ToggleSnapping,
    ToggleMenu(MenuCategory),
    CloseMenu,
    Shell(ShellAction),
    ShowSettingsTab(SettingsTab),
    ColorPickerChanged(crate::color_picker::ColorMsg),
    CloseColorPicker,
    OverlayClickCatch,
    OpenSectionMenu { block_id: crate::selection::BlockId, start: usize, below: iced_wgpu::core::Vector },
    PickSectionLanguage { at: usize, choice: acord_core::highlight::Choice },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCategory {
    File,
    Edit,
    Render,
    Mode,
    View,
    Held,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellAction {
    NewWindow,
    NewNote,
    Open,
    OpenPath(std::path::PathBuf),
    Save,
    SaveAs,
    Quit,
    Settings,
    Print,
    ToggleBrowser,
    SetThemeMode(String),
    SetLineIndicator(String),
    SetGutterRainbow(bool),
    SetUnsavedOnQuit(String),
    SetSidePane(String),
    SetViewShows(String),
    SetFindHighlight(crate::palette::Tint),
    SetSearchHighlight(crate::palette::Tint),
    SetEscapeReachesLive(bool),
    SetMacrosWaitForEnter(bool),
    PickAutoSaveDir,
    EditAssociations,
    #[cfg(target_os = "macos")]
    ApplyAssociations,
    Resolved { choice: super::Choice, conflicted: bool },
    Review(super::ReviewStep),
    Answered(usize),
    Reopen(usize),
    OpenSaved(usize),
    Revert(std::path::PathBuf),
    ShowChanges(std::path::PathBuf),
    OpenTest { path: std::path::PathBuf, line: usize },
    SetOpenIn(super::Opened, super::OpenPlace),
    OpenLib,
    SaveDocked,
    CloseDocked,
    SetTestsInline(bool),
    AddSeed { line: usize },
}

#[cfg(not(target_os = "macos"))]
pub(super) const MENU_CATS: [(MenuCategory, &str); 5] = [
    (MenuCategory::File,   "File"),
    (MenuCategory::Edit,   "Edit"),
    (MenuCategory::Render, "Render"),
    (MenuCategory::Mode,   "Mode"),
    (MenuCategory::View,   "View"),
];

pub const RESULT_PREFIX: &str = "→ ";

/// long-press and double-click state for inline eval results
#[derive(Debug, Clone)]
pub struct InlinePressState {
    pub block_id: crate::selection::BlockId,
    pub after_line: usize,
    pub started_at: Instant,
    pub fired_long_press: bool,
}

pub(super) const LONG_PRESS_MS: u128 = 300;

pub const ERROR_PREFIX: &str = "⚠ ";

pub(super) const EVAL_DEBOUNCE_MS: u128 = 300;

/// anchor linking a computed item to a text block
#[derive(Debug, Clone)]
pub struct Anchor {
    pub block_id: crate::selection::BlockId,
    pub after_line: usize,
}

#[derive(Debug, Clone)]
pub struct InlineResult {
    pub anchor: Anchor,
    pub text: String,
    pub source: Option<String>,
    pub kind: ResultKind,
    pub page: Option<Vec<acord_core::docgen::PageSpan>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultKind {
    Value,
    Doc,
    Error,
    Warning,
}

impl InlineResult {
    pub fn element_height(&self, line_h: f32) -> f32 {
        line_h * self.text.lines().count().max(1) as f32
    }

    pub fn is_error(&self) -> bool {
        self.kind == ResultKind::Error
    }
}

#[derive(Debug, Clone)]
pub struct Notice {
    pub line: usize,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct LineDiagnostic {
    pub block_id: crate::selection::BlockId,
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub message: String,
    pub label: Option<String>,
}

/// computed table produced by `/=|` evaluation
#[derive(Debug, Clone)]
pub struct ComputedTable {
    pub anchor: Anchor,
    pub rows: Vec<Vec<String>>,
    pub col_widths: Vec<f32>,
}

impl ComputedTable {
    pub fn element_height(&self, line_h: f32) -> f32 {
        let row_h = line_h + 4.0;
        let outer_pad = 4.0 + 4.0;
        self.rows.len().max(1) as f32 * row_h + outer_pad
    }
}

/// computed tree produced by `/=\` evaluation
#[derive(Debug, Clone)]
pub struct ComputedTree {
    pub anchor: Anchor,
    pub tree: acord_core::interp::Tree,
}

impl ComputedTree {
    pub fn element_height(&self, font_size: f32, room: f32) -> f32 {
        crate::tree_block::element_height(&self.tree, font_size, room)
    }
}

/// embedded image referenced by `![alt](src)`
#[derive(Debug, Clone)]
pub struct ComputedImage {
    pub anchor: Anchor,
    pub src: String,
    pub location: Option<String>,
    pub alt: String,
    pub display_height: f32,
    pub slices: Vec<SliceLayout>,
}

#[derive(Debug, Clone)]
pub enum SliceLayout {
    Prose { text: String, width: f32, height: f32 },
    Art { index: usize, width: f32, height: f32 },
}

/// rendered LaTeX math, display or inline
#[derive(Debug, Clone)]
pub struct ComputedMath {
    pub anchor: Anchor,
    pub latex: String,
    pub display: bool,
    /// math_cache lookup key
    pub key: String,
    /// logical fragment height for layout
    pub height: f32,
    /// byte range of the `$...$` span within its line, for inline math
    pub range: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotePreview {
    pub entry: usize,
    pub at: iced_wgpu::core::Rectangle,
    pub pinned: bool,
}

/// cached image data keyed by source path or URL
pub enum ImageCacheEntry {
    Picture(Picture),
    Page(Vec<Slice>),
    Missing,
}

pub enum Slice {
    Prose(String),
    Art { picture: Picture, span: f32, file: String },
}

#[derive(Debug, Clone)]
pub struct PageEdit {
    pub block_id: crate::selection::BlockId,
    pub line: usize,
    pub markdown: String,
}

pub struct Picture {
    pub handle: iced_widget::image::Handle,
    pub width: u32,
    pub height: u32,
    pub is_document: bool,
}

pub(super) const IMAGE_PLACEHOLDER_H: f32 = 24.0;
pub(super) const IMAGE_MAX_H: f32 = 600.0;
pub(super) const IMAGE_PADDING: f32 = 48.0;
pub(super) const IMAGE_VPAD: f32 = 4.0;

/// reference to a computed layer item in the interleaved stream
pub(super) enum LayerItem<'a> {
    Inline(&'a InlineResult),
    Table(&'a ComputedTable),
    Tree(&'a ComputedTree),
    Image(&'a ComputedImage),
    Math(&'a ComputedMath),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FreeNodeId {
    Block(crate::selection::BlockId),
    Table(crate::selection::BlockId, usize),
    Tree(crate::selection::BlockId, usize),
    Image(crate::selection::BlockId, usize, String),
}

#[derive(Debug, Clone, Copy)]
pub struct ColorPickerState {
    pub block_id: crate::selection::BlockId,
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub h: f32,
    pub s: f32,
    pub v: f32,
    pub a: f32,
    pub anchor: Point,
}

#[derive(Debug, Clone, Copy)]
pub struct FreePlacement {
    pub layer: u8,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// pending drag state during block-to-free-layer promotion.
#[derive(Debug, Clone)]
pub struct PromoteDragState {
    pub node_id: FreeNodeId,
    pub start_cursor: Point,
    pub origin: (f32, f32),
    pub size: (f32, f32),
    pub layer: u8,
    pub escalated: bool,
    pub fallback_table_idx: Option<usize>,
    pub reorder_target: Option<usize>,
}

/// pending drag state during edge-band resize of a free-layer object.
#[derive(Debug, Clone)]
pub struct ResizeDragState {
    pub node_id: FreeNodeId,
    pub start_cursor: Point,
    pub start_size: (f32, f32),
    pub axes: (bool, bool),
    pub snapshot_pushed: bool,
}

impl LayerItem<'_> {
    pub(super) fn element_height(&self, line_h: f32, font_size: f32, room: f32) -> f32 {
        match self {
            Self::Inline(r) => r.element_height(line_h),
            Self::Table(t) => t.element_height(line_h),
            Self::Tree(t) => t.element_height(font_size, room),
            Self::Image(img) => img.display_height + IMAGE_VPAD * 2.0,
            Self::Math(m) => m.height + IMAGE_VPAD * 2.0,
        }
    }
}

const FIND_INPUT_ID: &str = "find_input";
const REPLACE_INPUT_ID: &str = "replace_input";
const GRAPH_ID: &str = "graph";
/// stable widget id for the document scrollable
const DOC_SCROLLABLE_ID: &str = "doc_scrollable";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorIds {
    pub scroll: String,
    pub find: String,
    pub replace: String,
    pub graph: String,
}

impl EditorIds {
    pub fn prefixed(prefix: &str) -> Self {
        Self {
            scroll: format!("{prefix}{DOC_SCROLLABLE_ID}"),
            find: format!("{prefix}{FIND_INPUT_ID}"),
            replace: format!("{prefix}{REPLACE_INPUT_ID}"),
            graph: format!("{prefix}{GRAPH_ID}"),
        }
    }

    pub fn graph_for(&self, anchor: &Anchor) -> String {
        format!("{}/{:?}/{}", self.graph, anchor.block_id, anchor.after_line)
    }
}
pub(super) const UNDO_MAX: usize = 200;
pub(super) const COALESCE_MS: u128 = 500;

pub(super) struct UndoSnapshot {
    pub(super) text: String,
    pub(super) cursor_line: usize,
    pub(super) cursor_col: usize,
    pub(super) free_placements: HashMap<FreeNodeId, FreePlacement>,
    pub(super) frozen_doc_size: Option<(f32, f32)>,
    pub(super) file_layout: acord_core::encoding::Layout,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum EditKind {
    Insert,
    Backspace,
    Delete,
    Enter,
    Paste,
    Other,
}

pub struct FindState {
    pub visible: bool,
    pub query: String,
    pub replacement: String,
    pub matches: Vec<FindMatch>,
    pub current: usize,
    pub regex_mode: bool,
    pub flags: super::pattern::Flags,
    pub regex_error: Option<String>,
    pub searched: Option<u64>,
}

/// byte-range match with the line/col of the start position.
#[derive(Clone, Debug)]
pub struct FindMatch {
    pub line: usize,
    pub col: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

impl FindState {
    pub(super) fn new() -> Self {
        Self {
            visible: false,
            query: String::new(),
            replacement: String::new(),
            matches: Vec::new(),
            current: 0,
            regex_mode: false,
            flags: super::pattern::Flags::default(),
            regex_error: None,
            searched: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsView {
    pub theme_mode: String,
    pub line_indicator: String,
    pub gutter_rainbow: bool,
    pub auto_save_dir: String,
    pub unsaved_on_quit: Option<String>,
    pub side_pane: String,
    pub associations_note: String,
    pub view_shows: String,
    pub escape_reaches_live: bool,
    pub macros_wait_for_enter: bool,
    pub find_highlight: crate::palette::Tint,
    pub search_highlight: crate::palette::Tint,
    pub open_in: [super::OpenPlace; super::Opened::ALL.len()],
    pub tests_inline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    OpenIn,
    Keys,
    Macros,
    Associations,
}

impl Default for SettingsView {
    fn default() -> Self {
        Self {
            theme_mode: "auto".to_string(),
            line_indicator: "on".to_string(),
            gutter_rainbow: true,
            auto_save_dir: String::new(),
            unsaved_on_quit: None,
            side_pane: "right".to_string(),
            associations_note: String::new(),
            view_shows: "live".to_string(),
            escape_reaches_live: true,
            macros_wait_for_enter: false,
            find_highlight: crate::palette::Tint::Peach,
            search_highlight: crate::palette::Tint::Yellow,
            open_in: super::Opened::ALL.map(super::Opened::usual),
            tests_inline: false,
        }
    }
}

/// per-eval table name to id bookkeeping
pub struct TableIndex {
    pub keys: HashMap<String, crate::selection::BlockId>,
    pub canonical: HashMap<crate::selection::BlockId, String>,
}

pub(super) fn resolve_ref_key(
    r: &acord_core::interp::FormulaRef,
    table_index: &TableIndex,
) -> Option<String> {
    match &r.block {
        Some(b) => {
            let k = format!("{}::{}", b.to_lowercase(), r.table.to_lowercase());
            if table_index.keys.contains_key(&k) { Some(k) } else { None }
        }
        None => {
            let bare = r.table.to_lowercase();
            if table_index.keys.contains_key(&bare) { Some(bare) } else { None }
        }
    }
}

/// the target a context menu acts on
#[derive(Debug, Clone)]
pub enum CtxTarget {
    /// right-clicked table cell with row and column ops
    TableCell { block_idx: usize },
    /// right-clicked block or image with pin and mode ops
    Object(FreeNodeId),
    Section { at: usize },
    Text,
}

/// on-screen context menu state anchored at viewport coordinates
#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub target: CtxTarget,
    pub x: f32,
    pub y: f32,
}

pub(super) fn md_style() -> markdown::Style {
    let p = palette::current();
    markdown::Style {
        font: Font::default(),
        inline_code_highlight: Highlight {
            background: p.surface0.into(),
            border: border::rounded(4),
        },
        inline_code_padding: padding::left(2).right(2),
        inline_code_color: p.green,
        inline_code_font: crate::fonts::CODE_FONT,
        code_block_font: crate::fonts::CODE_FONT,
        link_color: p.blue,
    }
}
