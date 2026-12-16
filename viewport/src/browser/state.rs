use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use iced_wgpu::core::keyboard::Modifiers;
use iced_wgpu::core::Point;

use super::model::{self, BrowserItem, BrowserItemKind};

pub struct BrowserState {
    pub root: PathBuf,
    pub current: PathBuf,
    pub items: Vec<BrowserItem>,
    pub selected: HashSet<PathBuf>,
    pub selection_anchor: Option<PathBuf>,
    pub scale: f32,
    pub renaming: Option<PathBuf>,
    pub rename_text: String,
    pub focus_rename: bool,
    pub moved: Vec<(PathBuf, PathBuf)>,
    opens_once_named: Option<PathBuf>,
    /// next path the host shell should open, drained each frame.
    pub pending_open: Option<PathBuf>,
    pub context_menu: Option<ContextMenu>,
    pub drag: Option<DragState>,
    pub current_modifiers: Modifiers,
    pub cursor_pos: Point,
    pub pending_copy: Vec<String>,
    pub scroll_y: f32,
    cache: PathBuf,
    pending_scan: Option<Receiver<Scan>>,
}

type Scan = (PathBuf, (ScanPhase, Vec<BrowserItem>));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPhase {
    Metadata,
    Previews,
}

/// pixels the cursor has to move past the press point before a drag activates.
const DRAG_THRESHOLD_PX: f32 = 4.0;

#[derive(Debug, Clone)]
pub struct DragState {
    pub items: Vec<PathBuf>,
    pub start: Point,
    pub current: Point,
    /// set once the cursor moves past DRAG_THRESHOLD_PX from start.
    pub active: bool,
    pub hover: Option<DragHover>,
}

#[derive(Debug, Clone)]
pub struct DragHover {
    pub path: PathBuf,
    pub is_folder: bool,
}

impl DragState {
    fn dragging_path(&self, p: &PathBuf) -> bool {
        self.items.iter().any(|i| i == p)
    }
}

#[derive(Debug, Clone)]
pub struct ContextMenu {
    pub anchor: Point,
    /// absent for right-clicks between cards.
    pub target: Option<ContextTarget>,
}

#[derive(Debug, Clone)]
pub struct ContextTarget {
    pub item_path: PathBuf,
    pub is_file: bool,
}

#[derive(Debug, Clone)]
pub enum BrowserMessage {
    NavigateTo(PathBuf),
    Open(PathBuf),
    Select(PathBuf),
    StartRename(PathBuf),
    UpdateRename(String),
    CommitRename,
    CancelRename,
    Duplicate(PathBuf),
    Trash(PathBuf),
    NewDocument,
    NewFolder,
    NewFolderWithSelection,
    ScaleUp,
    ScaleDown,
    ScaleReset,
    Refresh,
    ShowContextMenu { path: PathBuf, is_file: bool },
    ShowEmptyContextMenu,
    HideContextMenu,
    ContextOpen,
    ContextRename,
    ContextDuplicate,
    ContextTrash,
    DragMove(Point),
    DragEnd,
    DragCancel,
    CardHoverEnter { path: PathBuf, is_folder: bool },
    CardHoverExit(PathBuf),
    Scrolled(f32),
}

impl BrowserState {
    pub fn new(root: PathBuf) -> Self {
        Self::with_cache(root, model::cache_file())
    }

    pub fn with_cache(root: PathBuf, cache: PathBuf) -> Self {
        let current = root.clone();
        let items = model::load_cache_entry(&cache, &current);
        let mut state = Self {
            root,
            current,
            items,
            selected: HashSet::new(),
            selection_anchor: None,
            scale: 1.0,
            renaming: None,
            rename_text: String::new(),
            focus_rename: false,
            moved: Vec::new(),
            opens_once_named: None,
            pending_open: None,
            context_menu: None,
            drag: None,
            current_modifiers: Modifiers::empty(),
            cursor_pos: Point::ORIGIN,
            pending_copy: Vec::new(),
            scroll_y: 0.0,
            cache,
            pending_scan: None,
        };
        state.begin_scan();
        state
    }

    pub fn refresh(&mut self) {
        self.pending_scan = None;
        self.items = model::list_directory(&self.current, &self.items);
        self.prune_selection();
        self.begin_scan();
    }

    pub fn reload_async(&mut self) {
        self.begin_scan();
    }

    fn begin_scan(&mut self) {
        let dir = self.current.clone();
        let known = self.items.clone();
        let cache = self.cache.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let listed = model::list_directory(&dir, &known);
            let _ = tx.send((dir.clone(), (ScanPhase::Metadata, listed.clone())));
            let previewed = model::fill_previews(&listed, &known);
            model::save_cache_entry(&cache, &dir, &previewed);
            let _ = tx.send((dir, (ScanPhase::Previews, previewed)));
        });
        self.pending_scan = Some(rx);
    }

    pub fn poll_scan(&mut self) -> bool {
        let result = match self.pending_scan.as_ref() {
            Some(rx) => rx.try_recv(),
            None => return false,
        };
        match result {
            Ok((dir, (phase, items))) => {
                match phase {
                    ScanPhase::Metadata => {
                        if dir == self.current {
                            self.items = items;
                            self.prune_selection();
                            true
                        } else {
                            false
                        }
                    }
                    ScanPhase::Previews => {
                        self.pending_scan = None;
                        if dir == self.current {
                            self.items = items;
                            self.prune_selection();
                            true
                        } else {
                            false
                        }
                    }
                }
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.pending_scan = None;
                false
            }
        }
    }

    fn navigate_to(&mut self, dir: PathBuf) {
        self.current = dir;
        self.items = model::load_cache_entry(&self.cache, &self.current);
        self.begin_scan();
    }

    pub fn update(&mut self, msg: BrowserMessage) {
        match msg {
            BrowserMessage::NavigateTo(path) => {
                self.selected.clear();
                self.selection_anchor = None;
                self.renaming = None;
                self.opens_once_named = None;
                self.context_menu = None;
                self.navigate_to(path);
            }
            BrowserMessage::Open(path) => {
                self.pending_open = Some(path);
                self.context_menu = None;
            }
            BrowserMessage::Select(path) => {
                self.context_menu = None;
                let mods = self.current_modifiers;
                let plain_press = !mods.command() && !mods.shift();
                let already_selected = self.selected.contains(&path);
                if plain_press && already_selected && self.renaming.is_none() {
                    // arm a drag rather than collapsing a multi-selection.
                    let items: Vec<PathBuf> = self.selected.iter().cloned().collect();
                    self.drag = Some(DragState {
                        items,
                        start: self.cursor_pos,
                        current: self.cursor_pos,
                        active: false,
                        hover: None,
                    });
                } else {
                    self.apply_selection(path);
                    self.drag = None;
                }
            }
            BrowserMessage::StartRename(path) => {
                self.context_menu = None;
                self.start_renaming(path);
            }
            BrowserMessage::UpdateRename(text) => {
                self.rename_text = text;
            }
            BrowserMessage::CommitRename => {
                let Some(path) = self.renaming.take() else { return };
                let name = std::mem::take(&mut self.rename_text);
                let renamed = if model::is_document(&path) {
                    model::rename_document(&path, &name)
                } else {
                    model::rename(&path, &name, path.is_file())
                };
                let opens = self.opens_once_named.take().as_ref() == Some(&path);
                if let Ok(dest) = renamed {
                    if dest != path {
                        self.moved.push((path, dest.clone()));
                    }
                    if opens {
                        self.pending_open = Some(dest);
                    }
                }
                self.refresh();
            }
            BrowserMessage::CancelRename => {
                self.renaming = None;
                self.rename_text.clear();
                self.opens_once_named = None;
            }
            BrowserMessage::Duplicate(path) => {
                let _ = model::duplicate(&path);
                self.context_menu = None;
                self.refresh();
            }
            BrowserMessage::Trash(path) => {
                let _ = model::trash(&path);
                self.selected.remove(&path);
                if self.selection_anchor.as_deref() == Some(&path) {
                    self.selection_anchor = None;
                }
                self.context_menu = None;
                self.refresh();
            }
            BrowserMessage::NewDocument => {
                self.context_menu = None;
                if let Ok(document) = model::create_document(&self.current) {
                    self.refresh();
                    self.opens_once_named = Some(document.clone());
                    self.start_renaming(document);
                }
            }
            BrowserMessage::NewFolder => {
                self.context_menu = None;
                if let Ok(folder) = model::create_folder(&self.current) {
                    self.refresh();
                    self.start_renaming(folder);
                }
            }
            BrowserMessage::NewFolderWithSelection => {
                self.context_menu = None;
                let items: Vec<PathBuf> = self.selected.iter().cloned().collect();
                if items.is_empty() {
                    return;
                }
                if let Ok(folder) = model::create_folder_with_items(&self.current, &items) {
                    self.selected.clear();
                    self.selection_anchor = None;
                    self.refresh();
                    self.start_renaming(folder);
                }
            }
            BrowserMessage::ScaleUp => {
                self.scale = (self.scale * 14.0 / 13.0).min(3.0);
            }
            BrowserMessage::ScaleDown => {
                self.scale = (self.scale * 13.0 / 14.0).max(0.4);
            }
            BrowserMessage::ScaleReset => {
                self.scale = 1.0;
            }
            BrowserMessage::Refresh => {
                self.refresh();
            }
            BrowserMessage::ShowContextMenu { path, is_file } => {
                self.context_menu = Some(ContextMenu {
                    anchor: self.cursor_pos,
                    target: Some(ContextTarget { item_path: path, is_file }),
                });
            }
            BrowserMessage::ShowEmptyContextMenu => {
                self.context_menu = Some(ContextMenu {
                    anchor: self.cursor_pos,
                    target: None,
                });
            }
            BrowserMessage::HideContextMenu => {
                self.context_menu = None;
            }
            BrowserMessage::ContextOpen => {
                self.context_menu = None;
                if let Some(path) = self.single_selected() {
                    if path.is_dir() {
                        self.selected.clear();
                        self.selection_anchor = None;
                        self.navigate_to(path);
                    } else {
                        self.pending_open = Some(path);
                    }
                }
            }
            BrowserMessage::ContextRename => {
                self.context_menu = None;
                if let Some(path) = self.single_selected() {
                    self.start_renaming(path);
                }
            }
            BrowserMessage::ContextDuplicate => {
                self.context_menu = None;
                let targets: Vec<PathBuf> = self.selected.iter().cloned().collect();
                for path in targets {
                    let _ = model::duplicate(&path);
                }
                self.refresh();
            }
            BrowserMessage::ContextTrash => {
                self.context_menu = None;
                let targets: Vec<PathBuf> = self.selected.iter().cloned().collect();
                for path in &targets {
                    let _ = model::trash(path);
                }
                for path in &targets {
                    self.selected.remove(path);
                }
                if let Some(anchor) = &self.selection_anchor && targets.contains(anchor) {
                    self.selection_anchor = None;
                }
                self.refresh();
            }
            BrowserMessage::DragMove(point) => {
                if let Some(drag) = self.drag.as_mut() {
                    drag.current = point;
                    if !drag.active {
                        let dx = point.x - drag.start.x;
                        let dy = point.y - drag.start.y;
                        if (dx * dx + dy * dy).sqrt() > DRAG_THRESHOLD_PX {
                            drag.active = true;
                        }
                    }
                }
            }
            BrowserMessage::DragEnd => {
                let Some(drag) = self.drag.take() else { return };
                if !drag.active {
                    return;
                }
                let Some(hover) = drag.hover.clone() else { return };
                if drag.dragging_path(&hover.path) {
                    return;
                }
                if hover.is_folder {
                    for path in &drag.items {
                        if let Ok(dest) = model::move_into(path, &hover.path) {
                            self.moved.push((path.clone(), dest));
                        }
                    }
                    self.selected.clear();
                    self.selection_anchor = None;
                } else {
                    let _ = model::reorder_before(&drag.items, &hover.path);
                }
                self.refresh();
            }
            BrowserMessage::DragCancel => {
                self.drag = None;
            }
            BrowserMessage::CardHoverEnter { path, is_folder } => {
                if let Some(drag) = self.drag.as_mut() {
                    drag.hover = Some(DragHover { path, is_folder });
                }
            }
            BrowserMessage::CardHoverExit(path) => {
                if let Some(drag) = self.drag.as_mut()
                    && drag.hover.as_ref().map(|h| &h.path) == Some(&path)
                {
                    drag.hover = None;
                }
            }
            BrowserMessage::Scrolled(y) => {
                self.scroll_y = y;
            }
        }
    }

    pub fn take_pending_open(&mut self) -> Option<PathBuf> {
        self.pending_open.take()
    }

    pub fn path_segments(&self) -> Vec<(String, PathBuf)> {
        model::path_segments(&self.current, &self.root)
    }

    pub fn is_renaming(&self, item: &BrowserItem) -> bool {
        self.renaming.as_deref() == Some(&item.path)
    }

    pub fn is_selected(&self, item: &BrowserItem) -> bool {
        self.selected.contains(&item.path)
    }

    /// active-drag membership check for the given item.
    pub fn is_dragging(&self, item: &BrowserItem) -> bool {
        match self.drag.as_ref() {
            Some(d) if d.active => d.items.iter().any(|p| p == &item.path),
            _ => false,
        }
    }

    /// valid drop-target check for the given item during an active drag.
    pub fn is_drop_target(&self, item: &BrowserItem) -> bool {
        match self.drag.as_ref() {
            Some(d) if d.active => match &d.hover {
                Some(h) => h.path == item.path && !d.dragging_path(&h.path),
                None => false,
            },
            _ => false,
        }
    }

    pub fn item_kind_is_file(item: &BrowserItem) -> bool {
        item.kind == BrowserItemKind::File
    }

    /// context menu target overlaps the live selection.
    pub fn context_acts_on_selection(&self) -> bool {
        match self.context_menu.as_ref().and_then(|m| m.target.as_ref()) {
            Some(t) => self.selected.contains(&t.item_path),
            None => false,
        }
    }

    /// Returns the lone selected path when selection size is exactly one.
    pub fn single_selected(&self) -> Option<PathBuf> {
        if self.selected.len() == 1 {
            self.selected.iter().next().cloned()
        } else {
            None
        }
    }

    /// reads selected files in row order, returning each note's markdown with the binary sidecar stripped.
    pub fn selected_documents_in_order(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|it| matches!(it.kind, BrowserItemKind::File) && self.selected.contains(&it.path))
            .filter_map(|it| std::fs::read(&it.path).ok())
            .map(|bytes| {
                let (text, _archive) = crate::sidecar::extract_from_md(&bytes);
                String::from_utf8_lossy(&text).into_owned()
            })
            .collect()
    }

    /// stages each selected document, then the joined whole, for the shell to write.
    pub fn queue_copy(&mut self) {
        let mut seq = self.selected_documents_in_order();
        if seq.is_empty() {
            return;
        }
        if seq.len() > 1 {
            let joined = seq.join("\n\n");
            seq.push(joined);
        }
        self.pending_copy = seq;
    }

    /// applies command/shift/plain selection rules to the clicked path.
    fn apply_selection(&mut self, path: PathBuf) {
        let mods = self.current_modifiers;
        if mods.command() {
            if !self.selected.insert(path.clone()) {
                self.selected.remove(&path);
            }
            self.selection_anchor = Some(path);
        } else if mods.shift() {
            self.select_range_from_anchor(&path);
        } else {
            self.selected.clear();
            self.selected.insert(path.clone());
            self.selection_anchor = Some(path);
        }
    }

    /// extends the selection from the current anchor to the given path, replacing existing selection.
    fn select_range_from_anchor(&mut self, path: &PathBuf) {
        let Some(anchor) = self.selection_anchor.clone() else {
            self.selected.clear();
            self.selected.insert(path.clone());
            self.selection_anchor = Some(path.clone());
            return;
        };
        let a = self.items.iter().position(|i| i.path == anchor);
        let b = self.items.iter().position(|i| i.path == *path);
        let (Some(a), Some(b)) = (a, b) else {
            self.selected.clear();
            self.selected.insert(path.clone());
            self.selection_anchor = Some(path.clone());
            return;
        };
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.selected.clear();
        for i in lo..=hi {
            self.selected.insert(self.items[i].path.clone());
        }
    }

    fn start_renaming(&mut self, path: PathBuf) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_default();
        self.rename_text = stem;
        self.renaming = Some(path);
        self.focus_rename = true;
    }

    /// drops selection entries that no longer exist after a refresh.
    fn prune_selection(&mut self) {
        let live: HashSet<PathBuf> = self.items.iter().map(|i| i.path.clone()).collect();
        self.selected.retain(|p| live.contains(p));
        if let Some(anchor) = &self.selection_anchor && !live.contains(anchor) {
            self.selection_anchor = None;
        }
    }
}
