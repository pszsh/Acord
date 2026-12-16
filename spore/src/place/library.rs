use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::archive;
use super::object::Object;

pub struct Library {
    archives: Vec<Vec<u8>>,
    members: Vec<(usize, std::ops::Range<usize>)>,
    symbols: HashMap<String, (usize, usize)>,
}

const MACHO_64: [u8; 4] = [0xcf, 0xfa, 0xed, 0xfe];

impl Library {
    pub fn of(archives: &[PathBuf]) -> Result<Library, String> {
        let mut library = Library { archives: Vec::new(), members: Vec::new(), symbols: HashMap::new() };
        for path in archives {
            library.read(path)?;
        }
        Ok(library)
    }

    fn read(&mut self, path: &Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let members = archive::members(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let archive = self.archives.len();
        for member in members.into_iter().filter(|m| bytes[m.bytes.clone()].starts_with(&MACHO_64)) {
            let index = self.members.len();
            let object = Object::read(&bytes[member.bytes.clone()]).map_err(|e| format!("{}({}): {e}", path.display(), member.name))?;
            for (symbol, entry) in object.symbols.iter().enumerate() {
                if entry.external && entry.section.is_some() {
                    self.symbols.entry(entry.name.clone()).or_insert((index, symbol));
                }
            }
            self.members.push((archive, member.bytes));
        }
        self.archives.push(bytes);
        Ok(())
    }

    pub fn defining(&self, name: &str) -> Option<(usize, usize)> {
        self.symbols.get(name).copied()
    }

    pub fn member(&self, index: usize) -> &[u8] {
        let (archive, range) = &self.members[index];
        &self.archives[*archive][range.clone()]
    }
}
