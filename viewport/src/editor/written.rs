use acord_core::doc::{classify_document, ClassifiedLine, LineKind};

use crate::module::Module;
use crate::text_block::TextBlock;
use crate::text_widget::Position;

use super::{kinded, RenderMode};

const OPENING: &str = "fn main() {";
const CLOSING: &str = "}";

const ITEMS: [&str; 24] = [
    "fn ", "pub ", "pub(", "struct ", "Struct ", "enum ", "trait ", "impl ", "impl<", "impl(", "use ", "mod ",
    "type ", "kind ", "const ", "static ", "extern ", "unsafe fn ", "async fn ", "#[", "#!", "enable ",
    "disable ", "macro_rules!",
];

pub(crate) fn blanked(text: &str, written: &[usize]) -> String {
    text.split('\n')
        .enumerate()
        .map(|(i, line)| match written.contains(&i) {
            true => " ".repeat(line.len()),
            false => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn classified(lines: &[&str], written: &[usize]) -> Vec<ClassifiedLine> {
    classify_document(&blanked(&lines.join("\n"), written))
}

fn top_level_code(kinds: &[ClassifiedLine], i: usize) -> bool {
    kinds.get(i).is_some_and(|line| line.kind == LineKind::Cordial && !line.nested)
}

/// opening and closing line of each main Acord wrote, in order.
fn mains(lines: &[&str], kind_lines: &[usize]) -> Vec<usize> {
    let mut written = Vec::new();
    let mut from = 0;
    let blanked_with = |written: &[usize]| [kind_lines, written].concat();
    loop {
        let kinds = classified(lines, &blanked_with(&written));
        let Some(opening) = (from..lines.len()).find(|&i| lines[i] == OPENING && top_level_code(&kinds, i)) else {
            return written;
        };
        written.push(opening);
        let kinds = classified(lines, &blanked_with(&written));
        let Some(closing) = (opening + 1..lines.len()).find(|&i| lines[i] == CLOSING && top_level_code(&kinds, i)) else {
            written.pop();
            return written;
        };
        written.push(closing);
        from = closing + 1;
    }
}

fn starts_statement(kinds: &[ClassifiedLine], lines: &[&str], i: usize) -> bool {
    let Some(line) = kinds.get(i) else { return false };
    let trimmed = lines[i].trim();
    !line.nested
        && matches!(line.kind, LineKind::Cordial | LineKind::Eval)
        && !trimmed.starts_with('}')
        && !ITEMS.iter().any(|item| trimmed.starts_with(item))
}

fn statements(lines: &[&str], written: &[usize]) -> Option<(usize, usize)> {
    let kinds = classified(lines, written);
    let first = (0..lines.len()).find(|&i| starts_statement(&kinds, lines, i))?;
    let last = (0..lines.len()).rev().find(|&i| starts_statement(&kinds, lines, i))?;
    let end = (last + 1..lines.len())
        .take_while(|&i| kinds.get(i).is_some_and(|line| line.nested))
        .last()
        .unwrap_or(last);
    Some((first, end))
}

#[derive(Default)]
struct Rewrap {
    removed: Vec<usize>,
    // first and last line of the statements the main wraps
    around: Option<(usize, usize)>,
}

impl Rewrap {
    fn of(lines: &[&str], mains: &[usize], written: &[usize]) -> Rewrap {
        let Some((first, end)) = statements(lines, written) else {
            return Rewrap { removed: mains.to_vec(), around: None };
        };
        match first.checked_sub(1).is_some_and(|opening| mains == [opening, end + 1]) {
            true => Rewrap::default(),
            false => Rewrap { removed: mains.to_vec(), around: Some((first, end)) },
        }
    }

    fn insertions(&self, global: impl Fn(usize) -> usize) -> Vec<Inserted> {
        match self.around {
            Some((first, end)) => vec![
                Inserted { before: global(first), rank: Rank::Opening, line: OPENING.to_string() },
                Inserted { before: global(end) + 1, rank: Rank::Closing, line: CLOSING.to_string() },
            ],
            None => Vec::new(),
        }
    }
}

/// the order of lines inserted before the same line.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    KindsBelow,
    Closing,
    KindsAbove,
    Opening,
}

struct Inserted {
    before: usize,
    rank: Rank,
    line: String,
}

fn kind_insertions(rekind: kinded::Rekind, global: impl Fn(usize) -> usize, total: usize) -> Vec<Inserted> {
    let at = |local: usize| global(local.min(total.saturating_sub(1))) + usize::from(local >= total);
    let below = rekind.below.into_iter().map(|(before, line)| Inserted { before: at(before), rank: Rank::KindsBelow, line });
    let above = rekind.above.into_iter().map(|(before, line)| Inserted { before: at(before), rank: Rank::KindsAbove, line });
    below.chain(above).collect()
}

/// rewritten lines and the new index of each old line.
fn applied(lines: &[&str], removed: &[usize], mut inserted: Vec<Inserted>) -> (Vec<String>, Vec<usize>) {
    inserted.sort_by_key(|insertion| (insertion.before, insertion.rank));
    let mut out = Vec::with_capacity(lines.len() + inserted.len());
    let mut moved = Vec::with_capacity(lines.len());
    for i in 0..=lines.len() {
        out.extend(inserted.iter().filter(|insertion| insertion.before == i).map(|insertion| insertion.line.clone()));
        if let Some(line) = lines.get(i) {
            moved.push(out.len());
            if !removed.contains(&i) {
                out.push(line.to_string());
            }
        }
    }
    (out, moved)
}

fn compiled(lines: &[&str], written: &[usize]) -> String {
    let kinds = classified(lines, written);
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let code = written.contains(&i)
                || kinds.get(i).is_some_and(|kind| matches!(kind.kind, LineKind::Cordial | LineKind::Eval));
            match code {
                true => *line,
                false => "",
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// the lines Acord wrote in a module: its kind lines, and its mains' opening and closing lines.
struct Owned {
    mains: Vec<usize>,
    all: Vec<usize>,
}

fn owned(lines: &[&str], wrote_main: bool) -> Owned {
    if !wrote_main {
        return Owned { mains: Vec::new(), all: Vec::new() };
    }
    let kind_lines = kinded::kind_lines(lines);
    let mains = mains(lines, &kind_lines);
    let mut all = [kind_lines, mains.clone()].concat();
    all.sort_unstable();
    Owned { mains, all }
}

pub fn written_lines(module: &str) -> Vec<usize> {
    owned(&module.split('\n').collect::<Vec<_>>(), true).all
}

pub fn rewrapped(module: &str, wrote_main: bool) -> String {
    let lines: Vec<&str> = module.split('\n').collect();
    let owned = owned(&lines, wrote_main);
    let rewrap = Rewrap::of(&lines, &owned.mains, &owned.all);
    applied(&lines, &rewrap.removed, rewrap.insertions(|i| i)).0.join("\n")
}

pub fn compiled_code(module: &str, wrote_main: bool) -> String {
    let lines: Vec<&str> = module.split('\n').collect();
    compiled(&lines, &owned(&lines, wrote_main).all)
}

pub(super) struct ModuleLines {
    pub(super) global: Vec<usize>,
    pub(super) boundaries: Vec<(usize, crate::selection::BlockId)>,
}

impl super::EditorState {
    pub(super) fn module_lines(&self, module: &Module) -> ModuleLines {
        let mut lines = ModuleLines { global: Vec::new(), boundaries: Vec::new() };
        for id in &module.block_ids {
            let Some(tb) = self.registry.get(id).and_then(|block| block.as_any().downcast_ref::<TextBlock>()) else {
                continue;
            };
            let start = self.markup_starts[id];
            lines.boundaries.push((lines.global.len(), *id));
            lines.global.extend(start..start + tb.content.text().split('\n').count());
        }
        lines
    }

    fn written_among(&self, global: &[usize]) -> Vec<usize> {
        (0..global.len()).filter(|&i| self.written.binary_search(&global[i]).is_ok()).collect()
    }

    pub(super) fn recognize_written(&mut self, text: &str) {
        if !self.wrote_main || self.lang.is_some() {
            self.written = Vec::new();
            return;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let mut written = Vec::new();
        for module in &self.modules {
            let global = self.module_lines(module).global;
            let local: Vec<&str> = global.iter().map(|&g| lines[g]).collect();
            written.extend(owned(&local, true).all.into_iter().map(|i| global[i]));
        }
        written.sort_unstable();
        self.written = written;
    }

    pub(super) fn written_in(&self, block_id: crate::selection::BlockId) -> Vec<usize> {
        let Some(&start) = self.markup_starts.get(&block_id) else { return Vec::new() };
        let Some(tb) = self.registry.get(&block_id).and_then(|block| block.as_any().downcast_ref::<TextBlock>()) else {
            return Vec::new();
        };
        let end = start + tb.content.text().split('\n').count();
        self.written.iter().filter(|&&line| (start..end).contains(&line)).map(|&line| line - start).collect()
    }

    pub(super) fn note_text(&self, tb: &TextBlock) -> String {
        blanked(&tb.content.text(), &self.written_in(tb.id))
    }

    pub(super) fn module_code(&self, module: &Module) -> (String, Vec<(usize, crate::selection::BlockId)>) {
        let text = self.get_clean_text();
        let lines: Vec<&str> = text.split('\n').collect();
        let module_lines = self.module_lines(module);
        let local: Vec<&str> = module_lines.global.iter().map(|&g| lines[g]).collect();
        (compiled(&local, &self.written_among(&module_lines.global)), module_lines.boundaries)
    }

    pub(super) fn maintain_mains(&mut self) {
        if self.render_mode != RenderMode::Live || self.lang.is_some() {
            return;
        }
        let text = self.get_clean_text();
        let lines: Vec<&str> = text.split('\n').collect();
        let asked = std::mem::take(&mut self.kinds_asked);
        let mut removed = Vec::new();
        let mut inserted = Vec::new();
        for module in &self.modules {
            let global = self.module_lines(module).global;
            let local: Vec<&str> = global.iter().map(|&g| lines[g]).collect();
            let written = self.written_among(&global);
            let kind_lines = kinded::kind_lines(&local);
            let mains: Vec<usize> = written.iter().copied().filter(|i| !kind_lines.contains(i)).collect();
            let rewrap = Rewrap::of(&local, &mains, &written);
            removed.extend(rewrap.removed.iter().map(|&i| global[i]));
            inserted.extend(rewrap.insertions(|i| global[i]));
            let rekind = kinded::rekinded(&local, &written, &asked);
            removed.extend(rekind.removed.iter().map(|&i| global[i]));
            inserted.extend(kind_insertions(rekind, |i| global[i], global.len()));
        }
        if removed.is_empty() && inserted.is_empty() {
            return;
        }
        let (rewritten, moved) = applied(&lines, &removed, inserted);
        let place = self.cursor_place();
        self.wrote_main = true;
        self.replace_text_no_undo(&rewritten.join("\n"));
        if let Some(place) = place {
            self.restore_place(place.moved(|at| Position { line: moved[at.line], column: at.column }));
            self.focus_cursor_block();
        }
    }
}
