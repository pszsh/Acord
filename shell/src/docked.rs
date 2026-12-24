use std::path::{Path, PathBuf};

use acord_core::encoding::Layout;
use acord_core::persist;
use acord_viewport::disk::DiskWatch;

use crate::editor::{self, Editor};
use crate::files;

pub struct Docked {
    path: PathBuf,
    disk: DiskWatch,
    clean: String,
    layout: Layout,
    doc_id: String,
    autosaved: String,
}

pub enum Put {
    Written,
    Changed,
    Refused(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Over {
    OnlyWhatWasRead,
    Anything,
}

impl Editor {
    pub fn docked_path(&self) -> Option<&Path> {
        self.docked.as_ref().map(|docked| docked.path.as_path())
    }

    /// returns false when no pane has room
    pub fn dock(&mut self, path: &Path, notes_dir: &Path) -> std::io::Result<bool> {
        let loaded = files::read(path, notes_dir)?;
        if !self.viewport.open_docked(path, &loaded.text, loaded.layout, loaded.archive.as_deref()) {
            return Ok(false);
        }
        let clean = self.docked_text();
        let mut disk = DiskWatch::default();
        disk.record(path, loaded.layout);
        self.docked = Some(Docked {
            path: path.to_path_buf(),
            disk,
            autosaved: clean.clone(),
            clean,
            layout: loaded.layout,
            doc_id: persist::new_document_id(),
        });
        Ok(true)
    }

    fn docked_text(&mut self) -> String {
        self.viewport.docked().map(|docked| docked.state.save_doc()).unwrap_or_default()
    }

    fn docked_layout(&mut self) -> Layout {
        self.viewport.docked().map(|docked| docked.state.file_layout).unwrap_or_default()
    }

    fn docked_edited(&mut self) -> bool {
        let (text, layout) = (self.docked_text(), self.docked_layout());
        self.docked.as_ref().is_some_and(|docked| docked.clean != text || docked.layout != layout)
    }

    pub fn docked_unsaved(&mut self, notes_dir: &Path) -> bool {
        self.docked_edited() && self.docked_path().is_some_and(|path| !files::is_note(path, notes_dir))
    }

    pub fn save_docked(&mut self, over: Over, notes_dir: &Path) -> Put {
        let text = self.docked_text();
        let Some(docked) = &self.docked else { return Put::Written };
        let path = docked.path.clone();
        if over == Over::OnlyWhatWasRead && docked.disk.conflict(&path, &text).is_some() {
            return Put::Changed;
        }
        let path = match editor::titled(&path, &text, notes_dir) {
            Ok(path) => path,
            Err(why) => return Put::Refused(why),
        };
        let layout = self.docked_layout();
        let archive = self.viewport.docked().and_then(|docked| docked.state.save_sidecar_bytes());
        if let Err(why) = files::write(&path, &text, layout, archive.as_deref(), notes_dir) {
            return Put::Refused(why);
        }
        if let Some(shown) = self.viewport.docked() {
            shown.path = path.clone();
        }
        if let Some(docked) = &mut self.docked {
            docked.disk.record(&path, layout);
            let _ = persist::record_save(&docked.doc_id, &text);
            docked.path = path;
            docked.layout = layout;
            docked.autosaved = text.clone();
            docked.clean = text;
        }
        self.viewport.redraw();
        Put::Written
    }

    pub fn settle_docked(&mut self, notes_dir: &Path) -> Put {
        let note = self.docked_path().is_some_and(|path| files::is_note(path, notes_dir));
        match note || self.docked_edited() {
            true => self.save_docked(Over::OnlyWhatWasRead, notes_dir),
            false => Put::Written,
        }
    }

    pub fn undock(&mut self) {
        self.docked = None;
        self.viewport.close_docked();
    }

    pub fn autosave_docked(&mut self) {
        let text = self.docked_text();
        let Some(docked) = self.docked.as_mut().filter(|docked| docked.autosaved != text) else { return };
        let _ = persist::record_autosave(&docked.doc_id, &text);
        docked.autosaved = text;
    }

    pub fn docked_follows(&mut self, from: &Path, to: &Path, notes_dir: &Path) {
        let (open, layout) = (self.docked_text(), self.docked_layout());
        let Some(docked) = &mut self.docked else { return };
        let Some(followed) = acord_viewport::browser::model::followed(&docked.path, from, to) else { return };
        docked.disk.record(&followed, layout);
        docked.path = followed.clone();
        let Some(shown) = self.viewport.docked() else { return };
        if let Ok(loaded) = files::read(&followed, notes_dir)
            && let Some(adopted) = persist::adopt_title(&open, &loaded.text)
        {
            shown.state.load_doc(&adopted, loaded.archive.as_deref());
        }
        shown.path = followed;
        self.viewport.redraw();
    }
}
