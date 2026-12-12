use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use acord_viewport::workspace::{GitMark, Marks, Workspace};
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::App;
use crate::prompt::Ask;
use crate::Wake;

pub struct Opened {
    pub window: WindowId,
    pub workspace: Workspace,
    git: BTreeMap<PathBuf, GitMark>,
    saved: BTreeSet<PathBuf>,
    shown: Option<Marks>,
}

fn stores() -> PathBuf {
    acord_core::persist::acord_dir().join("workspaces")
}

impl App {
    pub(super) fn open_workspace(&mut self, event_loop: &ActiveEventLoop, folder: &Path, main: bool) {
        self.spawn(event_loop, None, main);
        let Some(id) = self.front else { return };
        self.open_workspace_in(id, folder);
    }

    pub(super) fn holds_workspace(&self, id: WindowId) -> bool {
        self.workspaces.iter().any(|opened| opened.window == id)
    }

    pub(super) fn open_workspace_in(&mut self, id: WindowId, folder: &Path) {
        let workspace = match Workspace::open(folder, &stores()) {
            Ok(workspace) => workspace,
            Err(why) => return self.notice(id, Ask::notice("The workspace did not open", Some(&why.to_string()))),
        };
        let root = workspace.root().to_path_buf();
        self.note_recent(&root);
        let Some(editor) = self.editor(id) else { return };
        editor.viewport.edit().set_doc_dir(Some(root.clone()));
        if let Err(why) = editor.viewport.open_files_at(root) {
            return self.notice(id, Ask::notice("The file tree could not read its folder", Some(&why.to_string())));
        }
        let open: Vec<PathBuf> = self.editors.iter().filter_map(|e| e.file.clone()).filter(|file| workspace.holds(file)).collect();
        self.workspaces.push(Opened { window: id, workspace, git: BTreeMap::new(), saved: BTreeSet::new(), shown: None });
        for file in open {
            self.remember(&file);
        }
        self.workspaces_changed();
    }

    pub(super) fn remember(&mut self, path: &Path) {
        let mut failed = None;
        for opened in self.workspaces.iter().filter(|opened| opened.workspace.holds(path)) {
            if let Err(why) = opened.workspace.remember(path) {
                failed = Some((opened.window, why));
            }
        }
        if let Some((window, why)) = failed {
            let name = crate::files::display_name(path);
            self.notice(window, Ask::notice(&format!("Acord could not keep the original of {name}"), Some(&why.to_string())));
        }
    }

    pub(super) fn workspaces_changed(&mut self) {
        for index in 0..self.workspaces.len() {
            self.probe_git(index);
            let opened = &mut self.workspaces[index];
            match opened.workspace.saved_since_opened() {
                Ok(saved) => opened.saved = saved,
                Err(why) => {
                    let window = opened.window;
                    self.notice(window, Ask::notice("Acord could not compare the workspace's files", Some(&why.to_string())));
                }
            }
        }
        self.show_marks();
        self.refresh_held();
    }

    fn probe_git(&self, index: usize) {
        let opened = &self.workspaces[index];
        if !opened.workspace.in_git() {
            return;
        }
        let probe = opened.workspace.clone();
        let (window, proxy) = (opened.window, self.proxy.clone());
        std::thread::spawn(move || {
            let marks = probe.git_marks().map_err(|why| why.to_string());
            let _ = proxy.send_event(Wake::Git(window, marks));
        });
    }

    pub(super) fn git_answered(&mut self, window: WindowId, marks: Result<BTreeMap<PathBuf, GitMark>, String>) {
        match marks {
            Ok(marks) => {
                if let Some(opened) = self.workspaces.iter_mut().find(|opened| opened.window == window) {
                    opened.git = marks;
                }
                self.show_marks();
            }
            Err(why) => self.notice(window, Ask::notice("git status failed", Some(&why))),
        }
    }

    pub(super) fn show_marks(&mut self) {
        if self.workspaces.is_empty() {
            return;
        }
        let notes = self.notes_dir();
        let roots: Vec<PathBuf> = self.workspaces.iter().map(|opened| opened.workspace.root().to_path_buf()).collect();
        let unsaved: Vec<PathBuf> = self
            .editors
            .iter_mut()
            .filter(|e| e.file.as_ref().is_some_and(|file| roots.iter().any(|root| file.starts_with(root))))
            .filter_map(|e| if e.has_unsaved(&notes) { e.file.clone() } else { None })
            .collect();
        for index in 0..self.workspaces.len() {
            let opened = &self.workspaces[index];
            let marks = Marks {
                git: opened.git.clone(),
                saved: opened.saved.clone(),
                unsaved: unsaved.iter().filter(|file| opened.workspace.holds(file)).cloned().collect(),
            };
            if opened.shown.as_ref() == Some(&marks) {
                continue;
            }
            let window = opened.window;
            self.workspaces[index].shown = Some(marks.clone());
            let Some(editor) = self.editor(window) else { continue };
            if let Err(why) = editor.viewport.set_file_marks(marks) {
                self.notice(window, Ask::notice("The file tree could not read its folder", Some(&why.to_string())));
            }
        }
    }

    pub(super) fn saved_in_workspaces(&self) -> Vec<PathBuf> {
        let mut saved: Vec<PathBuf> = Vec::new();
        for path in self.workspaces.iter().flat_map(|opened| opened.saved.iter()) {
            if !saved.contains(path) {
                saved.push(path.clone());
            }
        }
        saved
    }

    pub(super) fn revert(&mut self, id: WindowId, path: &Path) {
        let notes = self.notes_dir();
        let Some(opened) = self.workspaces.iter().find(|opened| opened.workspace.holds(path)) else { return };
        if let Err(why) = opened.workspace.revert(path) {
            return self.notice(id, Ask::notice("The file could not be reverted", Some(&why.to_string())));
        }
        if path.exists() {
            for editor in self.editors.iter_mut().filter(|e| e.file.as_deref() == Some(path)) {
                let _ = editor.load(path, &notes);
            }
        }
        self.workspaces_changed();
    }

    pub(super) fn close_workspace(&mut self, window: WindowId) {
        let Some(index) = self.workspaces.iter().position(|opened| opened.window == window) else { return };
        let opened = self.workspaces.remove(index);
        if let Err(why) = opened.workspace.close() {
            eprintln!("acord: the workspace's originals could not be removed: {why}");
        }
    }

    pub(super) fn close_workspaces(&mut self) {
        for window in self.workspaces.iter().map(|opened| opened.window).collect::<Vec<_>>() {
            self.close_workspace(window);
        }
    }

    pub(super) fn original_of(&self, path: &Path) -> Option<acord_viewport::workspace::Original> {
        let opened = self.workspaces.iter().find(|opened| opened.workspace.holds(path))?;
        opened.workspace.original(path).ok().flatten()
    }
}
