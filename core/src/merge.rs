use std::path::{Path, PathBuf};

use diffy::{ConflictStyle, DiffOptions, Line, MergeOptions};

pub const ACORD: &str = "Acord";
pub const DISK: &str = "Disk";
pub const ACORD_TAG: &str = "acord";
pub const DISK_TAG: &str = "fs";
const OURS_MARKER: &str = "<<<<<<< ours";
const THEIRS_MARKER: &str = ">>>>>>> theirs";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub acord: Option<String>,
    pub disk: Option<String>,
}

impl Row {
    pub fn differs(&self) -> bool {
        self.acord != self.disk
    }
}

fn bare(line: &str) -> String {
    line.strip_suffix('\n').unwrap_or(line).to_string()
}

fn pair_up(gone: &mut Vec<String>, came: &mut Vec<String>, rows: &mut Vec<Row>) {
    let longest = gone.len().max(came.len());
    let mut gone = gone.drain(..);
    let mut came = came.drain(..);
    for _ in 0..longest {
        rows.push(Row { acord: gone.next(), disk: came.next() });
    }
}

pub fn rows(acord: &str, disk: &str) -> Vec<Row> {
    let whole = acord.lines().count().max(disk.lines().count());
    let patch = DiffOptions::new().set_context_len(whole).create_patch(acord, disk);
    if patch.hunks().is_empty() {
        return acord.lines().map(|l| Row { acord: Some(l.to_string()), disk: Some(l.to_string()) }).collect();
    }
    let mut rows = Vec::new();
    let mut gone = Vec::new();
    let mut came = Vec::new();
    for hunk in patch.hunks() {
        for line in hunk.lines() {
            match line {
                Line::Delete(l) => gone.push(bare(l)),
                Line::Insert(l) => came.push(bare(l)),
                Line::Context(l) => {
                    pair_up(&mut gone, &mut came, &mut rows);
                    rows.push(Row { acord: Some(bare(l)), disk: Some(bare(l)) });
                }
            }
        }
    }
    pair_up(&mut gone, &mut came, &mut rows);
    rows
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub text: String,
    pub conflicted: bool,
}

fn relabel(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (body, ending) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        let named = match body {
            OURS_MARKER => format!("<<<<<<< {ACORD}"),
            THEIRS_MARKER => format!(">>>>>>> {DISK}"),
            other => other.to_string(),
        };
        out.push_str(&named);
        out.push_str(ending);
    }
    out
}

fn ended(text: &str) -> String {
    match text.ends_with('\n') || text.is_empty() {
        true => text.to_string(),
        false => format!("{text}\n"),
    }
}

pub fn merge3(base: &str, acord: &str, disk: &str) -> Merged {
    let (base, ours, theirs) = (ended(base), ended(acord), ended(disk));
    let (text, conflicted) = match MergeOptions::new().set_conflict_style(ConflictStyle::Merge).merge(&base, &ours, &theirs) {
        Ok(text) => (text, false),
        Err(text) => (relabel(&text), true),
    };
    let text = match acord.ends_with('\n') {
        true => text,
        false => text.strip_suffix('\n').map(str::to_string).unwrap_or(text),
    };
    Merged { text, conflicted }
}

pub fn needs_merge(baseline_modified: f64, baseline_text: &str, disk_modified: f64, disk_text: &str, open_text: &str) -> bool {
    disk_modified >= baseline_modified && disk_text != baseline_text && disk_text != open_text
}

pub fn sibling(path: &Path, tag: &str) -> PathBuf {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let named = match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => format!("{stem}_{tag}.{ext}"),
        None => format!("{stem}_{tag}"),
    };
    path.with_file_name(named)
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

    fn row(acord: Option<&str>, disk: Option<&str>) -> Row {
        Row { acord: acord.map(str::to_string), disk: disk.map(str::to_string) }
    }

    #[test]
    fn the_two_copies_line_up_row_by_row() {
        is(
            rows("a\nb\nc\n", "a\nB\nc\nd\n"),
            vec![
                row(Some("a"), Some("a")),
                row(Some("b"), Some("B")),
                row(Some("c"), Some("c")),
                row(None, Some("d")),
            ],
            "one line changed and one added on disk",
        )
        .expect("shared lines sit side by side, a changed line faces its replacement, and an added line faces nothing");

        is(
            rows("a\nb\n", "a\nb\n"),
            vec![row(Some("a"), Some("a")), row(Some("b"), Some("b"))],
            "two identical copies",
        )
        .expect("with nothing changed every row is the same line on both sides");
    }

    #[test]
    fn changes_to_different_lines_merge_and_changes_to_the_same_line_conflict() {
        is(
            merge3("one\ntwo\nthree\n", "ONE\ntwo\nthree\n", "one\ntwo\nTHREE\n"),
            Merged { text: "ONE\ntwo\nTHREE\n".to_string(), conflicted: false },
            "Acord changed the first line and the disk the last",
        )
        .expect("changes to different lines combine without asking");

        is(
            merge3("one\ntwo\nthree\n", "one\nACORD\nthree\n", "one\nDISK\nthree\n"),
            Merged {
                text: "one\n<<<<<<< Acord\nACORD\n=======\nDISK\n>>>>>>> Disk\nthree\n".to_string(),
                conflicted: true,
            },
            "both changed the middle line",
        )
        .expect("the same line changed two ways is left for the reader, between markers naming each side");
    }

    #[test]
    fn a_last_line_without_a_newline_keeps_its_markers_on_lines_of_their_own() {
        is(
            merge3("one\ntwo", "one\nACORD", "one\nDISK"),
            Merged {
                text: "one\n<<<<<<< Acord\nACORD\n=======\nDISK\n>>>>>>> Disk".to_string(),
                conflicted: true,
            },
            "a conflict on a last line that ends without a newline",
        )
        .expect("each marker keeps a line of its own, and the result ends the way Acord's copy did");

        is(
            merge3("one\ntwo\n", "one\nACORD\n", "one\nDISK\n"),
            Merged {
                text: "one\n<<<<<<< Acord\nACORD\n=======\nDISK\n>>>>>>> Disk\n".to_string(),
                conflicted: true,
            },
            "the same conflict with every copy ending in a newline",
        )
        .expect("with a newline already there the result keeps it");
    }

    #[test]
    fn a_file_changed_elsewhere_needs_merging_only_when_it_differs_from_the_open_copy() {
        is(needs_merge(10.0, "base", 12.0, "outside", "mine"), true, "the disk changed since and differs from the open copy")
            .expect("something else changed the file, so writing over it would lose that change");

        is(needs_merge(10.0, "base", 12.0, "base", "mine"), false, "the disk is newer but its text is the baseline")
            .expect("a touched file with unchanged text lost nothing, so the open copy is written");

        is(needs_merge(10.0, "base", 12.0, "mine", "mine"), false, "the disk already holds the open copy")
            .expect("when both sides agree there is nothing to reconcile");

        is(needs_merge(10.0, "base", 9.0, "outside", "mine"), false, "the disk's copy is older than the baseline")
            .expect("only a change newer than what Acord last read or wrote counts");
    }

    #[test]
    fn keeping_both_names_each_copy_after_where_it_came_from() {
        is(
            (sibling(Path::new("/notes/plan.md"), ACORD_TAG), sibling(Path::new("/notes/plan.md"), DISK_TAG)),
            (PathBuf::from("/notes/plan_acord.md"), PathBuf::from("/notes/plan_fs.md")),
            "a markdown file",
        )
        .expect("the tag goes between the name and its extension");

        is(sibling(Path::new("/src/Makefile"), ACORD_TAG), PathBuf::from("/src/Makefile_acord"), "a file with no extension")
            .expect("with no extension the tag simply ends the name");
    }
}
