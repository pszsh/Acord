use std::collections::HashMap;
use std::path::{Path, PathBuf};

use acord_viewport::editor::{OpenPlace, Opened};
use acord_viewport::seeds::{SeedMark, Standing};
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::App;
use crate::prompt::Ask;

const SEEDED: &[&str] = &["rs"];

fn sapling() -> Option<PathBuf> {
    let installed = dirs::home_dir().map(|home| home.join(".cargo/bin/sapling")).filter(|path| path.is_file());
    installed.or_else(|| {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|dir| dir.join("sapling")).find(|candidate| candidate.is_file())
    })
}

fn seeded(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| SEEDED.contains(&ext))
}

fn asked(sapling: &Path, at: &Path, args: &[&str]) -> Result<String, String> {
    let ran = std::process::Command::new(sapling)
        .args(args)
        .current_dir(at)
        .env("SAPLING_HEADLESS", "1")
        .output()
        .map_err(|why| format!("sapling would not start: {why}"))?;
    match ran.status.success() {
        true => Ok(String::from_utf8_lossy(&ran.stdout).into_owned()),
        false => Err(String::from_utf8_lossy(&ran.stderr).trim().to_string()),
    }
}

fn inline_tests(marks: &[SeedMark]) -> Vec<(usize, String)> {
    let mut read: HashMap<&Path, Vec<String>> = HashMap::new();
    let mut out = Vec::new();
    for mark in marks.iter().filter(|m| m.seed != Standing::Absent) {
        let lines = read.entry(mark.test.as_path()).or_insert_with(|| std::fs::read_to_string(&mark.test).unwrap_or_default().lines().map(str::to_string).collect());
        let block: Vec<&str> = lines.iter().skip(mark.test_line.saturating_sub(1)).take(mark.test_end + 1 - mark.test_line.min(mark.test_end)).map(String::as_str).collect();
        out.push((mark.line, block.join("\n")));
    }
    out
}

impl App {
    pub(super) fn refresh_seeds(&mut self, id: WindowId) {
        let Some(editor) = self.editor(id) else { return };
        let state = editor.viewport.edit();
        state.seed_marks.clear();
        state.inline_tests.clear();
        let (Some(file), Some(sapling)) = (editor.file.clone(), sapling()) else {
            editor.viewport.edit().sapling = false;
            return;
        };
        if !seeded(&file) {
            editor.viewport.edit().sapling = false;
            return;
        }
        let at = file.parent().unwrap_or(Path::new("/")).to_path_buf();
        let Ok(said) = asked(&sapling, &at, &["marks", &file.display().to_string()]) else {
            editor.viewport.edit().sapling = false;
            return;
        };
        let marks = acord_viewport::seeds::read(&said);
        let state = editor.viewport.edit();
        state.sapling = true;
        state.inline_tests = inline_tests(&marks);
        state.seed_marks = marks;
    }

    pub(super) fn open_test(&mut self, event_loop: &ActiveEventLoop, id: WindowId, path: &Path, line: usize) {
        let opened = match self.config.open_in(Opened::Tests) {
            OpenPlace::Pane => self.open_in_pane(event_loop, Some(id), path),
            OpenPlace::Here | OpenPlace::Window => {
                self.spawn(event_loop, Some(path), false);
                true
            }
        };
        let Some(editor) = self.front.filter(|_| opened).and_then(|front| self.editor(front)) else { return };
        let line = line.saturating_sub(1);
        if editor.docked_path() == Some(path) {
            if let Some(docked) = editor.viewport.docked() {
                docked.state.scroll_to_line(line);
            }
            return editor.viewport.redraw();
        }
        editor.viewport.edit().scroll_to_line(line);
    }

    pub(super) fn add_seed(&mut self, event_loop: &ActiveEventLoop, id: WindowId, line: usize) {
        let Some(sapling) = sapling() else { return };
        let Some(file) = self.editor(id).and_then(|editor| editor.file.clone()) else { return };
        let at = file.parent().unwrap_or(Path::new("/")).to_path_buf();
        if let Err(why) = asked(&sapling, &at, &["seed", "--at", &format!("{}:{line}", file.display())]) {
            return self.notice(id, Ask::notice("The seed was not added", Some(&why)));
        }
        self.refresh_seeds(id);
        let Some(editor) = self.editor(id) else { return };
        let Some(mark) = editor.viewport.state().seed_marks.iter().find(|mark| mark.line + 1 == line).cloned() else { return };
        self.open_test(event_loop, id, &mark.test, mark.test_line);
    }
}
