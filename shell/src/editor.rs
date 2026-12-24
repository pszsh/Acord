use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use acord_core::encoding::Layout;
use acord_core::persist;
use acord_viewport::companion;
use acord_viewport::disk::{Conflict, DiskWatch};
use acord_viewport::editor::{Choice, EditorState, SettingsView};
use acord_viewport::{Message, RenderMode, ViewportHandle};
use winit::window::Window;

use crate::config::Config;
use crate::disk::{Check, Checked};
use crate::files;

pub enum Saved {
    Written,
    Held,
    Refused(String),
}

pub struct Editor {
    pub window: Arc<Window>,
    pub viewport: ViewportHandle,
    pub file: Option<PathBuf>,
    pub held: bool,
    pub close_after_resolving: bool,
    pub scale: f32,
    pub modifiers: winit::keyboard::ModifiersState,
    disk: DiskWatch,
    doc_id: String,
    clean: Option<String>,
    clean_layout: Layout,
    autosaved: Option<u64>,
    checking: bool,
    pub(crate) docked: Option<crate::docked::Docked>,
    #[cfg(target_os = "macos")]
    pub title: crate::macos::title::TitleBar,
}

impl Editor {
    pub fn new(window: Arc<Window>, config: &Config) -> Option<Editor> {
        let scale = window.scale_factor() as f32;
        let size = window.inner_size().to_logical::<f32>(scale as f64);
        let viewport = ViewportHandle::new(window.clone(), size.width, size.height, scale)?;
        #[cfg(target_os = "macos")]
        let title = crate::macos::title::TitleBar::attach(&window);
        let mut editor = Editor {
            window,
            viewport,
            file: None,
            held: false,
            close_after_resolving: false,
            scale,
            modifiers: Default::default(),
            disk: DiskWatch::default(),
            doc_id: persist::new_document_id(),
            clean: None,
            clean_layout: Layout::default(),
            autosaved: None,
            checking: false,
            docked: None,
            #[cfg(target_os = "macos")]
            title,
        };
        editor.apply(config);
        editor.blank();
        Some(editor)
    }

    pub fn apply(&mut self, config: &Config) {
        set(self.viewport.edit(), config);
        if let Some(docked) = self.viewport.docked() {
            set(&mut docked.state, config);
        }
        self.viewport.set_side(acord_viewport::dock::Side::from_name(config.side_pane()));
    }

    fn blank(&mut self) {
        self.viewport.update(Message::SetRenderMode(RenderMode::Editor));
        let state = self.viewport.edit();
        state.file_layout = Layout::default();
        state.set_lang_from_ext("");
        state.set_doc_dir(None);
        state.load_doc("# ", None);
        state.forget_history();
        self.file = None;
        self.disk.forget();
        self.doc_id = persist::new_document_id();
        self.clean = None;
        self.clean_layout = Layout::default();
        self.autosaved = None;
        self.show_title();
    }

    pub fn new_note(&mut self, notes_dir: &Path) -> Saved {
        if self.file.is_some() {
            let saved = self.save(notes_dir);
            if !matches!(saved, Saved::Written) {
                return saved;
            }
        }
        self.blank();
        Saved::Written
    }

    pub fn text(&mut self) -> String {
        self.viewport.text()
    }

    pub fn load(&mut self, path: &Path, notes_dir: &Path) -> std::io::Result<()> {
        let loaded = files::read(path, notes_dir)?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let state = self.viewport.edit();
        state.file_layout = loaded.layout;
        state.set_lang_from_ext(ext);
        state.set_doc_dir(path.parent().map(Path::to_path_buf));
        state.load_doc(&loaded.text, loaded.archive.as_deref());
        state.forget_history();
        self.file = Some(path.to_path_buf());
        self.disk.record(path, loaded.layout);
        self.doc_id = persist::new_document_id();
        let text = self.text();
        self.autosaved = Some(hash(&text));
        self.clean = Some(text);
        self.clean_layout = loaded.layout;
        self.show_title();
        self.window.focus_window();
        Ok(())
    }

    pub fn save(&mut self, notes_dir: &Path) -> Saved {
        let text = self.text();
        let path = match &self.file {
            Some(path) => path.clone(),
            None => {
                let _ = std::fs::create_dir_all(notes_dir);
                persist::new_document_path(notes_dir, &text)
            }
        };
        if let Some(conflict) = self.disk.conflict(&path, &text) {
            self.open_conflict(&conflict, &text);
            return Saved::Held;
        }
        match titled(&path, &text, notes_dir) {
            Ok(path) => self.write_to(&path, text, notes_dir),
            Err(refused) => Saved::Refused(refused),
        }
    }

    #[cfg(not(target_os = "ios"))]
    pub fn save_as(&mut self, path: &Path, notes_dir: &Path) -> Saved {
        let text = self.text();
        self.write_to(path, text, notes_dir)
    }

    fn write_to(&mut self, path: &Path, text: String, notes_dir: &Path) -> Saved {
        let archive = self.viewport.archive();
        let layout = self.layout();
        if let Err(refused) = files::write(path, &text, layout, archive.as_deref(), notes_dir) {
            return Saved::Refused(refused);
        }
        self.viewport.edit().set_doc_dir(path.parent().map(Path::to_path_buf));
        self.file = Some(path.to_path_buf());
        self.disk.record(path, layout);
        let _ = persist::record_save(&self.doc_id, &text);
        self.autosaved = Some(hash(&text));
        self.clean = Some(text);
        self.clean_layout = layout;
        self.show_title();
        Saved::Written
    }

    pub fn has_unsaved(&mut self, notes_dir: &Path) -> bool {
        self.document_unsaved(notes_dir) || self.docked_unsaved(notes_dir)
    }

    pub fn unsaved_name(&mut self, notes_dir: &Path) -> String {
        match (self.document_unsaved(notes_dir), self.docked_path()) {
            (false, Some(path)) => files::display_name(path),
            _ => self.name(),
        }
    }

    pub fn document_unsaved(&mut self, notes_dir: &Path) -> bool {
        let text = self.text();
        let relaid = self.file.is_some() && self.layout() != self.clean_layout;
        relaid || counts_as_unsaved(self.file.as_deref(), &text, self.clean.as_deref(), notes_dir)
    }

    pub fn loses_nothing_when_replaced(&mut self) -> bool {
        let text = self.text();
        match self.clean.as_deref() {
            Some(clean) => unchanged_since_load(&text, clean, self.layout() != self.clean_layout),
            None => is_effectively_blank(&text),
        }
    }

    fn layout(&self) -> Layout {
        self.viewport.state().file_layout
    }

    pub fn save_on_close(&mut self, notes_dir: &Path) -> Saved {
        match self.file.clone() {
            None => Saved::Written,
            Some(path) if !files::is_note(&path, notes_dir) && !self.document_unsaved(notes_dir) => Saved::Written,
            Some(_) => self.save(notes_dir),
        }
    }

    pub fn has_conflict(&self) -> bool {
        self.viewport.state().has_conflict()
    }

    fn open_conflict(&mut self, conflict: &Conflict, open: &str) {
        self.viewport.edit().open_conflict(&conflict.base, open, &conflict.disk);
        self.window.focus_window();
    }

    pub fn resolve(&mut self, choice: Choice, conflicted: bool, notes_dir: &Path) -> bool {
        let Some(path) = self.file.clone() else { return false };
        let refused = match choice {
            Choice::Merge | Choice::KeepDisk => {
                self.disk.record(&path, self.layout());
                match (choice, conflicted) {
                    (Choice::Merge, true) => {
                        self.close_after_resolving = false;
                        None
                    }
                    (Choice::Merge, false) => self.write_current(&path, notes_dir),
                    _ => {
                        self.clean = Some(self.text());
                        None
                    }
                }
            }
            Choice::KeepAcord => self.write_current(&path, notes_dir),
            Choice::KeepBoth => match acord_viewport::disk::keep_both(&path) {
                Ok(kept) => match companion::moved(&path, &kept.disk, notes_dir) {
                    Ok(()) => self.write_current(&kept.acord, notes_dir),
                    Err(refused) => Some(refused.to_string()),
                },
                Err(why) => Some(why),
            },
        };
        let settled = refused.is_none();
        self.viewport.edit().settle_conflict(refused);
        settled && std::mem::take(&mut self.close_after_resolving)
    }

    fn write_current(&mut self, path: &Path, notes_dir: &Path) -> Option<String> {
        let text = self.text();
        match self.write_to(path, text, notes_dir) {
            Saved::Refused(why) => Some(why),
            Saved::Written | Saved::Held => None,
        }
    }

    pub fn tick(&mut self) -> Option<Check> {
        let text = self.text();
        if is_effectively_blank(&text) {
            return None;
        }
        let hashed = hash(&text);
        if Some(hashed) == self.autosaved {
            return None;
        }
        let _ = persist::record_autosave(&self.doc_id, &text);
        self.autosaved = Some(hashed);
        self.show_title_of(&text);
        let path = self.file.clone()?;
        if self.has_conflict() || self.checking {
            return None;
        }
        self.checking = true;
        Some(Check {
            window: self.window.id(),
            path,
            watch: self.disk.clone(),
            open: text,
        })
    }

    pub fn checked(&mut self, checked: Checked) {
        self.checking = false;
        let current = self.file.as_deref() == Some(checked.path.as_path()) && self.disk == checked.watch;
        if let (true, false, Some(conflict)) = (current, self.has_conflict(), checked.conflict) {
            self.open_conflict(&conflict, &checked.open);
        }
    }

    pub fn follow_move(&mut self, from: &Path, to: &Path, notes_dir: &Path) {
        let Some(current) = self.file.clone() else { return };
        let Some(followed) = acord_viewport::browser::model::followed(&current, from, to) else { return };
        let open = self.text();
        self.viewport.edit().set_doc_dir(followed.parent().map(Path::to_path_buf));
        if let Ok(loaded) = files::read(&followed, notes_dir)
            && let Some(adopted) = persist::adopt_title(&open, &loaded.text)
        {
            self.viewport.edit().load_doc(&adopted, loaded.archive.as_deref());
        }
        self.disk.record(&followed, self.layout());
        self.file = Some(followed);
        self.show_title();
    }

    pub fn pdf(&mut self) -> (String, Vec<u8>) {
        let title = self
            .file
            .as_deref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Acord Document".to_string());
        let bytes = self.viewport.pdf(&title);
        (title, bytes)
    }

    pub fn suggested_name(&mut self) -> String {
        match &self.file {
            Some(path) => files::display_name(path),
            None => {
                let text = self.text();
                let stem = persist::file_stem_for(persist::title_of(&text)).unwrap_or_else(|| "Untitled".to_string());
                format!("{stem}.md")
            }
        }
    }

    pub fn name(&self) -> String {
        self.file.as_deref().map(files::display_name).unwrap_or_else(|| "Untitled".to_string())
    }

    pub fn show_title(&mut self) {
        let text = self.text();
        self.show_title_of(&text);
    }

    #[cfg(target_os = "macos")]
    fn show_title_of(&mut self, text: &str) {
        let first = text.lines().next().unwrap_or("").trim();
        let heading = first.trim_start_matches('#').trim_start();
        let window_title = match heading.is_empty() {
            true => "Acord".to_string(),
            false => heading.chars().take(60).collect(),
        };
        self.window.set_title(&window_title);
        self.title.show(first);
    }

    #[cfg(not(target_os = "macos"))]
    fn show_title_of(&mut self, _text: &str) {
        let title = match &self.file {
            Some(path) => format!("{} - Acord", files::display_name(path)),
            None => "Acord".to_string(),
        };
        self.window.set_title(&title);
    }
}

fn set(state: &mut EditorState, config: &Config) {
    state.line_indicator = acord_viewport::editor::LineIndicator::from_name(config.line_indicator());
    state.gutter_rainbow = config.gutter_rainbow();
    state.settings_view = SettingsView {
        theme_mode: config.theme_mode().to_string(),
        line_indicator: config.line_indicator().to_string(),
        gutter_rainbow: config.gutter_rainbow(),
        auto_save_dir: config.notes_dir().to_string_lossy().into_owned(),
        unsaved_on_quit: Some(config.unsaved_on_quit().to_string()),
        side_pane: config.side_pane().to_string(),
        associations_note: acord_setup::associations::path().display().to_string(),
        view_shows: config.view_shows().to_string(),
        escape_reaches_live: config.escape_reaches_live(),
        macros_wait_for_enter: config.macros_wait_for_enter(),
        find_highlight: config.find_highlight(),
        search_highlight: config.search_highlight(),
        open_in: acord_viewport::editor::Opened::ALL.map(|opened| config.open_in(opened)),
        tests_inline: config.tests_inline(),
    };
    state.tests_inline = config.tests_inline();
    state.follow_the_searches();
}

/// moves a note to its title's file name, returning where the document is
pub fn titled(path: &Path, text: &str, notes_dir: &Path) -> Result<PathBuf, String> {
    if !files::is_note(path, notes_dir) {
        return Ok(path.to_path_buf());
    }
    let followed = persist::follow_title(path, persist::title_of(text)).map_err(|refused| refused.to_string())?;
    companion::moved(path, &followed, notes_dir).map_err(|refused| refused.to_string())?;
    Ok(followed)
}

fn hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn is_effectively_blank(text: &str) -> bool {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).all(|line| {
        if !line.starts_with('|') {
            return line.trim_start_matches('#').trim().is_empty();
        }
        let inner = line.trim_matches('|');
        let cells: Vec<&str> = inner.split('|').map(str::trim).collect();
        let separator = cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':')));
        let default_header = cells.iter().enumerate().all(|(i, c)| *c == format!("Header {}", i + 1));
        separator || default_header || cells.iter().all(|c| c.is_empty())
    })
}

fn unchanged_since_load(text: &str, clean: &str, relaid: bool) -> bool {
    !relaid && text == clean
}

fn counts_as_unsaved(file: Option<&Path>, text: &str, clean: Option<&str>, notes_dir: &Path) -> bool {
    match file {
        None => !is_effectively_blank(text),
        Some(path) if !files::is_note(path, notes_dir) => Some(text) != clean,
        Some(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_effectively_blank;

    #[test]
    fn a_note_of_only_an_empty_heading_or_an_untouched_table_is_blank_and_one_word_is_not() {
        let blank = ["", "# ", "| Header 1 | Header 2 |\n| --- | --- |\n|  |  |"].map(is_effectively_blank);
        let written = ["# Rent", "| Header 1 | Header 2 |\n| --- | --- |\n| rent |  |"].map(is_effectively_blank);
        assert_eq!(
            (blank, written),
            ([true, true, true], [false, false]),
            "an empty heading and an untouched table are never autosaved, and one word in either is",
        );
    }
}
