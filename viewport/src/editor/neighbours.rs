use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::module::{normalize_name, Module};

const LIB: &str = "lib.a";

/// code read from other notes, by file, with the date modified it was read at
pub(super) type NotesRead = std::cell::RefCell<std::collections::HashMap<PathBuf, (SystemTime, String)>>;

/// the sections and notes a section uses, as modules of its program
#[derive(Debug, Clone, Default)]
pub(super) struct Neighbours {
    modules: BTreeMap<String, String>,
}

pub(super) struct Placed {
    pub(super) code: String,
    starts: Vec<(usize, String)>,
}

impl Placed {
    /// the module a line of the program falls in, when it is not the section's own
    pub(super) fn neighbour_at(&self, line: usize) -> Option<&str> {
        self.starts.iter().rev().find(|(start, _)| *start <= line).map(|(_, name)| name.as_str())
    }
}

/// whether code reaches into `name`, as in `name::`
fn reaches(code: &str, name: &str) -> bool {
    code.match_indices(name).any(|(at, _)| {
        let before = code[..at].chars().next_back();
        code[at + name.len()..].starts_with("::") && !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':')
    })
}

impl Neighbours {
    fn reached_from<'a>(&'a self, code: &'a str, except: &'a str) -> Vec<&'a str> {
        self.modules.keys().map(String::as_str).filter(|name| *name != except && reaches(code, name)).collect()
    }

    fn imports(&self, code: &str, except: &str) -> String {
        self.reached_from(code, except).into_iter().map(|name| format!("use super::{name}\n")).collect()
    }

    fn written(&self) -> Vec<(String, String)> {
        self.modules
            .iter()
            .map(|(name, code)| (name.clone(), format!("pub mod {name} {{\n{code}\n{}}}\n", self.imports(code, name))))
            .collect()
    }

    /// the section's code on its own lines, then each neighbour
    pub(super) fn beside(&self, code: &str) -> Placed {
        let mut placed = Placed { code: code.to_string(), starts: Vec::new() };
        for (name, written) in self.written() {
            placed.code.push('\n');
            placed.starts.push((placed.code.lines().count() + 1, name));
            placed.code.push_str(&written);
        }
        placed
    }

    /// the section's code as a module of a program its neighbours are beside
    pub(super) fn within(&self, code: &str) -> String {
        format!("{code}\n{}", self.imports(code, ""))
    }

    pub(super) fn beside_module(&self) -> String {
        self.written().into_iter().map(|(_, written)| written).collect()
    }
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name != "_"
}

/// notes named in `lib.a`, one `mod` line each
fn listed(lib: &str) -> Vec<&str> {
    lib.lines()
        .filter_map(|line| {
            let line = line.trim();
            let named = line.strip_prefix("pub ").unwrap_or(line).strip_prefix("mod ")?;
            Some(named.trim_end_matches(';').trim())
        })
        .filter(|name| is_name(name))
        .collect()
}

fn names_note(stem: &str, name: &str) -> bool {
    let spelled: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    normalize_name(stem) == name || spelled == name
}

fn note_named(notes_dir: &Path, name: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(notes_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .filter(|path| path.file_stem().and_then(|stem| stem.to_str()).is_some_and(|stem| names_note(stem, name)))
        .collect();
    found.sort();
    found.into_iter().next()
}

impl super::EditorState {
    fn notes_folder(&self) -> PathBuf {
        match self.settings_view.auto_save_dir.trim() {
            "" => acord_core::persist::acord_dir().join("notes"),
            chosen => PathBuf::from(chosen),
        }
    }

    /// a whole note as a module: its first section's code, with the others as modules inside it
    fn as_module(&self) -> String {
        let mut sections = self.modules.iter().map(|module| (module.name.as_str(), self.module_code(module).0));
        let mut code = sections.next().map(|(_, code)| code).unwrap_or_default();
        for (name, inside) in sections.filter(|(name, code)| is_name(name) && !code.trim().is_empty()) {
            code.push_str(&format!("\npub mod {name} {{\n{inside}\n}}\n"));
        }
        code
    }

    fn code_of_note(&self, note: &Path, notes_dir: &Path) -> Option<String> {
        let modified = std::fs::metadata(note).and_then(|about| about.modified()).ok()?;
        if let Some((read, code)) = self.notes_read.borrow().get(note)
            && *read == modified
        {
            return Some(code.clone());
        }
        let text = std::fs::read_to_string(note).ok()?;
        let mut opened = super::EditorState::new();
        opened.load_doc(&text, crate::companion::read(note, notes_dir).as_deref());
        let code = opened.as_module();
        self.notes_read.borrow_mut().insert(note.to_path_buf(), (modified, code.clone()));
        Some(code)
    }

    /// what the section reaches, directly or through what it reaches: this note's sections, then notes in `lib.a`
    pub(super) fn neighbours(&self, section: &Module, code: &str) -> Neighbours {
        let notes_dir = self.notes_folder();
        let lib = std::fs::read_to_string(notes_dir.join(LIB)).unwrap_or_default();
        let listed = listed(&lib);
        let mut found = Neighbours::default();
        let mut unread = vec![code.to_string()];
        while let Some(code) = unread.pop() {
            let sections = self.modules.iter().filter(|m| m.name != section.name && is_name(&m.name)).map(|m| m.name.as_str());
            let reached: Vec<&str> = sections.chain(listed.iter().copied()).filter(|name| reaches(&code, name)).collect();
            for name in reached {
                if found.modules.contains_key(name) {
                    continue;
                }
                let inside = match self.modules.iter().find(|m| m.name == name && m.name != section.name) {
                    Some(module) => Some(self.module_code(module).0),
                    None => note_named(&notes_dir, name).and_then(|note| self.code_of_note(&note, &notes_dir)),
                };
                if let Some(inside) = inside {
                    unread.push(inside.clone());
                    found.modules.insert(name.to_string(), inside);
                }
            }
        }
        found
    }
}

/// what an editor shows for `document` in a notes folder holding `lib` and `notes`
pub fn placed_among(document: &str, lib: &str, notes: &[(&str, &str)]) -> Result<Vec<String>, String> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    (document, lib, notes).hash(&mut hasher);
    let folder = std::env::temp_dir().join(format!("acord-neighbours-{:016x}", hasher.finish()));
    let named = |why: std::io::Error| format!("{}: {why}", folder.display());
    std::fs::create_dir_all(&folder).map_err(named)?;
    std::fs::write(folder.join(LIB), lib).map_err(named)?;
    for (stem, text) in notes {
        std::fs::write(folder.join(format!("{stem}.md")), text).map_err(named)?;
    }
    let editor = super::compiled::settled_in(document, &folder)?;
    std::fs::remove_dir_all(&folder).map_err(named)?;
    Ok(editor.eval_results.iter().map(|result| result.text.clone()).collect())
}
