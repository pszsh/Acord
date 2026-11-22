use std::collections::HashMap;
use std::path::{Path, PathBuf};

use iced_wgpu::core::{mouse, Element, Length, Padding, Theme};
use iced_widget::{button, column, mouse_area, row, scrollable, text, Space};

use crate::palette;
use crate::spacing::Spacing;
use crate::widgets::menu;
use crate::workspace::{GitMark, Marks};

pub(crate) const ROW_TEXT: f32 = 13.0;
const INDENT: f32 = 14.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row<'a> {
    pub entry: &'a Entry,
    pub depth: usize,
    pub open: bool,
}

#[derive(Debug, Clone)]
pub enum FileTreeMessage {
    Toggle(PathBuf),
    Open(PathBuf),
    Menu(PathBuf),
    Revert(PathBuf),
    ShowChanges(PathBuf),
}

pub struct FileTree {
    root: PathBuf,
    listings: HashMap<PathBuf, Vec<Entry>>,
    marks: Marks,
    menu: Option<PathBuf>,
}

fn listing(folder: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for found in std::fs::read_dir(folder)? {
        let found = found?;
        let name = found.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = found.path();
        entries.push(Entry { folder: path.is_dir(), path, name });
    }
    entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(entries)
}

impl FileTree {
    pub fn new(root: PathBuf) -> std::io::Result<FileTree> {
        let listings = HashMap::from([(root.clone(), listing(&root)?)]);
        Ok(FileTree { root, listings, marks: Marks::default(), menu: None })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn set_marks(&mut self, marks: Marks) -> std::io::Result<()> {
        for (folder, entries) in self.listings.iter_mut() {
            *entries = listing(folder)?;
        }
        if self.menu.as_ref().is_some_and(|path| !marks.changed(path)) {
            self.menu = None;
        }
        self.marks = marks;
        Ok(())
    }

    pub fn menu_for(&mut self, path: PathBuf) {
        self.menu = match self.menu.as_ref() == Some(&path) {
            true => None,
            false => Some(path),
        };
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    pub fn toggle(&mut self, folder: &Path) -> std::io::Result<()> {
        if self.listings.contains_key(folder) {
            self.listings.retain(|open, _| !open.starts_with(folder));
            return Ok(());
        }
        self.listings.insert(folder.to_path_buf(), listing(folder)?);
        Ok(())
    }

    pub fn rows(&self) -> Vec<Row<'_>> {
        let mut rows = Vec::new();
        self.walk(&self.root, 0, &mut rows);
        rows
    }

    fn walk<'a>(&'a self, folder: &Path, depth: usize, rows: &mut Vec<Row<'a>>) {
        let Some(entries) = self.listings.get(folder) else { return };
        for entry in entries {
            let open = entry.folder && self.listings.contains_key(&entry.path);
            rows.push(Row { entry, depth, open });
            if open {
                self.walk(&entry.path, depth + 1, rows);
            }
        }
    }

    pub fn view(&self) -> Element<'_, FileTreeMessage, Theme, iced_wgpu::Renderer> {
        let mut shown: Vec<Element<'_, FileTreeMessage, Theme, iced_wgpu::Renderer>> = Vec::new();
        for row in self.rows() {
            let path = row.entry.path.clone();
            shown.push(row_view(row, &self.marks));
            if self.menu.as_ref() == Some(&path) {
                shown.push(menu_view(path));
            }
        }
        scrollable(column(shown).width(Length::Fill).padding(Padding { top: 4.0, right: 8.0, bottom: 8.0, left: 8.0 }))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

fn git_color(mark: GitMark, p: &palette::Palette) -> iced_wgpu::core::Color {
    match mark {
        GitMark::Modified => p.yellow,
        GitMark::Added | GitMark::Untracked => p.green,
        GitMark::Deleted | GitMark::Conflicted => p.red,
        GitMark::Renamed => p.blue,
    }
}

fn marks_view<'a>(path: &Path, folder: bool, marks: &Marks) -> Element<'a, FileTreeMessage, Theme, iced_wgpu::Renderer> {
    let p = palette::current();
    let mark = |shown: &'static str, color| text(shown).font(crate::fonts::TEXT_FONT).size(ROW_TEXT).color(color);
    let mut shown = row![].spacing(4.0);
    if folder {
        if marks.holds_change(path) {
            shown = shown.push(mark("•", p.overlay1));
        }
        return shown.into();
    }
    if marks.unsaved.contains(path) {
        shown = shown.push(mark("•", p.peach));
    }
    if marks.saved.contains(path) {
        shown = shown.push(mark("✓", p.green));
    }
    if let Some(git) = marks.git.get(path) {
        shown = shown.push(mark(git.letter(), git_color(*git, p)));
    }
    shown.into()
}

fn row_view<'a>(row: Row<'a>, marks: &Marks) -> Element<'a, FileTreeMessage, Theme, iced_wgpu::Renderer> {
    let p = palette::current();
    let path = &row.entry.path;
    let changed = !row.entry.folder && marks.changed(path);
    let (mark, color, pressed) = match (row.entry.folder, row.open) {
        (true, true) => ("▾", p.blue, FileTreeMessage::Toggle(path.clone())),
        (true, false) => ("▸", p.blue, FileTreeMessage::Toggle(path.clone())),
        (false, _) if changed => (" ", p.yellow, FileTreeMessage::Open(path.clone())),
        (false, _) => (" ", p.text, FileTreeMessage::Open(path.clone())),
    };
    let label = row![
        Space::new().width(Length::Fixed(row.depth as f32 * INDENT)),
        text(mark).font(crate::fonts::TEXT_FONT).size(ROW_TEXT).color(p.overlay1).width(Length::Fixed(INDENT)),
        text(row.entry.name.as_str()).font(crate::fonts::TEXT_FONT).size(ROW_TEXT).color(color).width(Length::Fill),
        marks_view(path, row.entry.folder, marks),
    ];
    let pressable = button(label)
        .width(Length::Fill)
        .padding(Padding { top: 2.0, right: 4.0, bottom: 2.0, left: 4.0 })
        .style(crate::widgets::style::menu_item)
        .on_press(pressed);
    let area = mouse_area(pressable).interaction(mouse::Interaction::Pointer);
    match changed {
        true => area.on_right_press(FileTreeMessage::Menu(path.clone())).into(),
        false => area.into(),
    }
}

fn menu_view<'a>(path: PathBuf) -> Element<'a, FileTreeMessage, Theme, iced_wgpu::Renderer> {
    let rows = vec![
        menu::Row::item("Revert to Original", "", FileTreeMessage::Revert(path.clone())),
        menu::Row::item("Show Changes", "", FileTreeMessage::ShowChanges(path)),
    ];
    row![Space::new().width(Length::Fixed(INDENT)), menu::dropdown(rows, Spacing::of(ROW_TEXT))].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn plot(name: &str) -> Folder {
        let root = std::env::temp_dir().join(format!("acord-file-tree-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for folder in ["src/inner", "docs", ".git"] {
            std::fs::create_dir_all(root.join(folder)).expect("the test folders are made");
        }
        for file in ["b.txt", "A.md", ".hidden", "src/main.rs", "src/inner/deep.rs", "docs/guide.md"] {
            std::fs::write(root.join(file), "").expect("the test files are written");
        }
        Folder(root)
    }

    fn shown(tree: &FileTree) -> Vec<String> {
        tree.rows().iter().map(|row| format!("{}{}", "  ".repeat(row.depth), row.entry.name)).collect()
    }

    #[test]
    fn the_root_lists_folders_first_then_files_by_name_and_leaves_dot_files_out() {
        let folder = plot("root");
        let tree = FileTree::new(folder.0.clone()).expect("the root is read");
        is(shown(&tree), vec!["docs", "src", "A.md", "b.txt"].into_iter().map(String::from).collect(), "the root of a folder holding .git, .hidden, two folders and two files")
            .expect("folders come before files, each sorted by name whatever its case, and nothing starting with a dot shows");
    }

    mod from_the_root_lists_folders_first_then_files_by_name_and_leaves_dot_files_out {
        use super::*;

        #[test]
        fn opening_a_folder_shows_its_entries_under_it_and_closing_its_parent_closes_it_too() {
            let folder = plot("toggle");
            let mut tree = FileTree::new(folder.0.clone()).expect("the root is read");
            let src = folder.0.join("src");
            tree.toggle(&src).expect("src opens");
            tree.toggle(&src.join("inner")).expect("src/inner opens");
            let open = shown(&tree);
            tree.toggle(&src).expect("src closes");
            tree.toggle(&src).expect("src opens again");
            let reopened = shown(&tree);
            is(
                (open, reopened),
                (
                    vec!["docs", "src", "  inner", "    deep.rs", "  main.rs", "A.md", "b.txt"].into_iter().map(String::from).collect(),
                    vec!["docs", "src", "  inner", "  main.rs", "A.md", "b.txt"].into_iter().map(String::from).collect(),
                ),
                "src and src/inner opened, then src closed and opened again",
            )
            .expect("an open folder's entries sit one level under it, and closing a folder closes every folder inside it");
        }
    }
}
