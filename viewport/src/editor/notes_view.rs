use acord_core::markup::{Look, NoteEntry, NoteKind, Piece, Role};
use iced_wgpu::core::{alignment, Background, Border, Element, Length, Padding, Rectangle, Shadow, Size, Theme};
use iced_widget::container;
use iced_widget::text::Rich;
use iced_widget::MouseArea;

use super::types::NotePreview;

use crate::heading_block::{self, HeadingLevel};
use crate::selection::BlockId;
use crate::text_widget::{AnchoredItem, Cursor, Placement, Position};

use super::{EditorState, Message};

const SECTIONS: [(NoteKind, &str); 3] = [
    (NoteKind::Note, "Notes"),
    (NoteKind::Term, "Terms"),
    (NoteKind::Source, "References"),
];

impl EditorState {
    fn notes_anchor(&self) -> Option<(BlockId, usize)> {
        let after = self.markup.notes_after?;
        let mut anchor = None;
        for &id in &self.layout {
            let (Some(tb), Some(&start)) = (self.text_block_by_id(id), self.markup_starts.get(&id)) else { continue };
            if start > after {
                break;
            }
            let last = tb.content.line_count().saturating_sub(1);
            anchor = Some((id, (after - start).min(last)));
        }
        anchor
    }

    fn text_block_by_id(&self, id: BlockId) -> Option<&crate::text_block::TextBlock> {
        self.registry.get(&id)?.as_any().downcast_ref::<crate::text_block::TextBlock>()
    }

    pub(super) fn notes_lists(&self, block_id: BlockId) -> Option<AnchoredItem<'_, Message>> {
        if !self.conceals() {
            return None;
        }
        let (anchor, after_line) = self.notes_anchor()?;
        if anchor != block_id {
            return None;
        }
        let spacing = self.spacing();
        let mut column: Vec<Element<'_, Message, Theme, iced_wgpu::Renderer>> = Vec::new();
        for (kind, title) in SECTIONS {
            let entries: Vec<&NoteEntry> = self.markup.notes.iter().filter(|e| e.kind == kind).collect();
            if entries.is_empty() {
                continue;
            }
            column.push(heading_block::build(HeadingLevel::H2, title, self.font_size));
            for entry in entries {
                column.push(self.note_entry(entry));
            }
        }
        let element = iced_widget::container(iced_widget::column(column).spacing(spacing.stack_gap()))
            .padding(Padding { top: spacing.gap(), right: 8.0, bottom: spacing.gap(), left: 8.0 })
            .width(Length::Fill)
            .into();
        Some(AnchoredItem { after_line, height: 0.0, element, placement: Placement::Below })
    }

    pub(super) fn open_note(&mut self, line: usize) {
        let found = self.layout.iter().enumerate().find_map(|(idx, &id)| {
            let tb = self.text_block_by_id(id)?;
            let start = *self.markup_starts.get(&id)?;
            (line >= start && line < start + tb.content.line_count()).then_some((idx, id, line - start))
        });
        let Some((idx, id, local)) = found else { return };
        self.set_focused_block(idx);
        self.safe_move_to(Cursor { position: Position { line: local, column: 0 }, selection: None });
        self.pending_focus = Some(super::block_editor_id(id));
    }

    fn note_entry<'a>(&'a self, entry: &'a NoteEntry) -> Element<'a, Message, Theme, iced_wgpu::Renderer> {
        let line = entry.line;
        MouseArea::new(self.entry_body(entry, 0)).on_press(Message::OpenNote { line }).into()
    }

    fn entry_body<'a>(&'a self, entry: &'a NoteEntry, depth: usize) -> Element<'a, Message, Theme, iced_wgpu::Renderer> {
        let p = crate::palette::current();
        let size = self.font_size;
        let ink = crate::oklab::lighten_for_size(p.text, size);
        let base = crate::fonts::TEXT_FONT;
        let lead = Piece {
            text: format!("{} ", entry.marker),
            look: Look { bold: Some(entry.kind == NoteKind::Term), ..Look::default() },
            role: Role::Text,
        };
        let paragraphs: Vec<Element<'a, Message, Theme, iced_wgpu::Renderer>> = entry
            .paragraphs
            .iter()
            .enumerate()
            .map(|(n, pieces)| {
                let mut spans = Vec::new();
                if n == 0 {
                    spans.extend(crate::looks::piece_spans(std::slice::from_ref(&lead), base, size, ink));
                }
                spans.extend(crate::looks::piece_spans(pieces, base, size, ink));
                Rich::with_spans(spans)
                    .size(size)
                    .font(base)
                    .width(Length::Fill)
                    .on_link_click(move |entry| Message::OpenPreview { entry, at: None, depth })
                    .into()
            })
            .collect();
        iced_widget::column(paragraphs).spacing(self.spacing().row_gap()).into()
    }

    pub(super) fn hover_preview(&mut self, over: Option<(usize, Rectangle)>) {
        self.previews.retain(|p| p.pinned);
        if let Some((entry, at)) = over
            && !self.previews.iter().any(|p| p.entry == entry)
        {
            self.previews.push(NotePreview { entry, at, pinned: false });
        }
    }

    pub(super) fn open_preview(&mut self, entry: usize, at: Option<Rectangle>, depth: usize) {
        self.previews.retain(|p| p.pinned);
        let reopened = self.previews.get(depth).is_some_and(|p| p.entry == entry);
        self.previews.truncate(depth);
        if reopened {
            return;
        }
        let at = at.unwrap_or_else(|| Rectangle::new(self.cursor_pos, Size::new(0.0, self.line_height())));
        self.previews.push(NotePreview { entry, at, pinned: true });
    }

    pub(super) fn preview_layer(&self) -> Option<Element<'_, Message, Theme, iced_wgpu::Renderer>> {
        if self.previews.is_empty() {
            return None;
        }
        let mut layers: Vec<Element<'_, Message, Theme, iced_wgpu::Renderer>> = Vec::new();
        if self.previews.iter().any(|p| p.pinned) {
            layers.push(self.dismiss_backdrop(Message::ClosePreviews));
        }
        for (depth, preview) in self.previews.iter().enumerate() {
            let Some(entry) = self.markup.notes.get(preview.entry) else { continue };
            layers.push(self.placed_preview(entry, preview.at, depth + 1));
        }
        Some(iced_widget::Stack::with_children(layers).width(Length::Fill).height(Length::Fill).into())
    }

    fn placed_preview<'a>(&'a self, entry: &'a NoteEntry, at: Rectangle, depth: usize) -> Element<'a, Message, Theme, iced_wgpu::Renderer> {
        let spacing = self.spacing();
        let p = crate::palette::current();
        let (vw, vh) = self.viewport_size;
        let width = PREVIEW_WIDTH.min((vw - 2.0 * PREVIEW_MARGIN).max(1.0));
        let card = iced_widget::container(self.entry_body(entry, depth))
            .width(Length::Fixed(width))
            .padding(spacing.panel_padding())
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.surface0)),
                border: Border { color: p.surface1, width: 1.0, radius: spacing.panel_radius().into() },
                text_color: Some(p.text),
                shadow: Shadow::default(),
                snap: false,
            });
        let x = super::clamp_overlay(at.x, width, vw);
        let across = iced_widget::row![iced_widget::Space::new().width(Length::Fixed(x)), card];
        match at.y + at.height < vh * PREVIEW_FLIP {
            true => iced_widget::column![
                iced_widget::Space::new().height(Length::Fixed(at.y + at.height + PREVIEW_MARGIN)),
                across,
            ]
            .into(),
            false => iced_widget::container(across)
                .height(Length::Fixed((at.y - PREVIEW_MARGIN).max(0.0)))
                .align_y(alignment::Vertical::Bottom)
                .into(),
        }
    }
}

const PREVIEW_WIDTH: f32 = 460.0;
const PREVIEW_MARGIN: f32 = 6.0;
const PREVIEW_FLIP: f32 = 0.6;

#[cfg(test)]
mod site_markup {
    use acord_core::markup::{Mark, Rgba};

    use crate::editor::types::RenderMode;
    use crate::editor::{EditorState, Message};
    use crate::table_block::TableBlock;
    use crate::text_block::TextBlock;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn opened(source: &str) -> EditorState {
        let mut ed = EditorState::new();
        ed.load_doc(source, None);
        ed
    }

    fn ids_of<T: 'static>(ed: &EditorState) -> Vec<crate::selection::BlockId> {
        ed.layout.iter().copied().filter(|id| ed.registry.get(id).is_some_and(|b| b.as_any().is::<T>())).collect()
    }

    fn replaced(lines: &[acord_core::markup::LineMarkup]) -> Vec<Vec<String>> {
        lines
            .iter()
            .map(|l| l.marks.iter().filter_map(|m| match m {
                Mark::Replace { text, .. } => Some(text.clone()),
                _ => None,
            }).collect())
            .collect()
    }

    #[test]
    fn each_block_reads_the_marks_of_its_own_lines() {
        let ed = opened("# Title\nx[^a]\n\n[^a]: A");
        let text = ids_of::<TextBlock>(&ed)[0];
        let lines = ed.block_markup(text, 3);
        is(replaced(lines), vec![vec!["[1]".to_string()], vec![], vec![]], "the text block under a heading")
            .expect("the block's first line is the cited line, one below the heading");
        is(lines.iter().map(|l| l.collapse).collect::<Vec<_>>(), vec![false, false, true], "its collapsed lines")
            .expect("the definition, the block's third line, collapses");
    }

    #[test]
    fn a_bound_table_s_cells_reach_its_block_and_an_unbound_one_s_do_not() {
        let ed = opened(
            "\\style {\n    style Good { background: #45e08b; }\n    rule ok { \"[√]\" => Good }\n    table T { body => ok }\n}\\\n\n\\T\\\n| a |\n|---|\n| [√] yes |\n\n| b |\n|---|\n| [√] no |\n",
        );
        let tables = ids_of::<TableBlock>(&ed);
        let background = |id| ed.table_cells(id).map(|rows| rows[1][0].look.background);
        is(
            (background(tables[0]), background(tables[1])),
            (Some(Some(Rgba::opaque(0x45, 0xe0, 0x8b))), Some(None)),
            "the table under `\\T\\` and the one after it",
        )
        .expect("only the bound table's tick colours its cell, and both tables reach their cells");
    }

    #[test]
    fn the_lists_hang_after_the_last_definition_and_editor_mode_draws_none() {
        let mut ed = opened("# T\ncited[^a]\n\n[^a]: A\n\nlast line");
        let text = ids_of::<TextBlock>(&ed)[0];
        is(ed.notes_anchor(), Some((text, 2)), "where the References hang")
            .expect("after the definition's own line, not the document's last");
        is(ed.notes_lists(text).is_some(), true, "Live mode").expect("Live draws the lists");
        ed.update(Message::SetRenderMode(RenderMode::Editor));
        let only = *ed.layout.first().expect("Editor mode holds one block");
        is(ed.notes_lists(only).is_some(), false, "Editor mode").expect("Editor mode shows the source alone");
    }

    #[test]
    fn a_note_conceals_its_markup_in_live_mode_and_a_source_file_conceals_nothing() {
        let source = "x = a * b * c;\ncited[^a]\n\n[^a]: A\n";
        let note = opened(source);
        let mut scad = EditorState::new();
        scad.set_lang_from_ext("scad");
        scad.load_doc(source, None);
        let concealing = |ed: &EditorState| (ed.conceals(), ed.notes_lists(ids_of::<TextBlock>(ed)[0]).is_some());
        is((concealing(&note), concealing(&scad)), ((true, true), (false, false)), "a note, then the same text as a .scad file, both in Live mode")
            .expect("a note hides its markers and hangs its lists, and a source file shows every character it holds");
    }

    #[test]
    fn opening_an_entry_puts_the_cursor_on_its_definition() {
        let mut ed = opened("# T\ncited[^a]\n\n[^a]: A");
        ed.update(Message::OpenNote { line: 3 });
        let text = ids_of::<TextBlock>(&ed)[0];
        is(
            (ed.layout[ed.focused_block], ed.content().cursor().position.line),
            (text, 2),
            "after opening the entry for the definition on document line 3",
        )
        .expect("the focused block holds the definition and the cursor sits on its line");
    }

    #[test]
    fn a_picture_resolves_in_the_notes_folder_and_nowhere_without_one() {
        let dir = std::env::temp_dir().join(format!("acord-pictures-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("spin")).expect("a scratch folder");
        std::fs::write(dir.join("spin").join("2pole.svg"), "<svg/>").expect("a picture in it");
        let mut ed = EditorState::new();
        let unplaced = ed.picture_location("spin/2pole.svg");
        ed.set_doc_dir(Some(dir.clone()));
        let named = ed.picture_location("spin/2pole.svg");
        let stem = ed.picture_location("spin/2pole");
        std::fs::remove_dir_all(&dir).expect("the scratch folder is removed");
        let wanted = Some(dir.join("spin").join("2pole.svg").to_string_lossy().into_owned());
        is((unplaced, named, stem), (None, wanted.clone(), wanted), "a relative name before and after the folder is known")
            .expect("a relative picture is found only in the note's folder, by its name or its stem");
    }

    fn open(ed: &EditorState) -> Vec<(usize, bool)> {
        ed.previews.iter().map(|p| (p.entry, p.pinned)).collect()
    }

    #[test]
    fn a_hover_shows_a_preview_that_leaving_hides_and_a_click_keeps() {
        let mut ed = opened("a[^x] b[^y]\n\n[^x]: X\n[^y]: Y");
        let at = iced_wgpu::core::Rectangle::new(iced_wgpu::core::Point::new(10.0, 10.0), iced_wgpu::core::Size::new(8.0, 16.0));
        ed.update(Message::HoverPreview(Some((0, at))));
        let hovered = open(&ed);
        ed.update(Message::HoverPreview(None));
        let left = open(&ed);
        ed.update(Message::OpenPreview { entry: 0, at: Some(at), depth: 0 });
        ed.update(Message::HoverPreview(None));
        let kept = open(&ed);
        is((hovered, left, kept), (vec![(0, false)], vec![], vec![(0, true)]), "hover, leave, then click and leave")
            .expect("a hovered preview lasts only while hovered and a clicked one stays");
    }

    #[test]
    fn a_marker_in_a_preview_stacks_its_own_and_clicking_an_open_marker_closes_it_and_those_above() {
        let mut ed = opened("a[^x]\n\n[^x]: cites[^y]\n[^y]: Y");
        ed.update(Message::OpenPreview { entry: 0, at: None, depth: 0 });
        ed.update(Message::OpenPreview { entry: 1, at: None, depth: 1 });
        let stacked = open(&ed);
        ed.update(Message::OpenPreview { entry: 0, at: None, depth: 0 });
        let closed = open(&ed);
        ed.update(Message::OpenPreview { entry: 1, at: None, depth: 0 });
        ed.update(Message::ClosePreviews);
        is((stacked, closed, open(&ed)), (vec![(0, true), (1, true)], vec![], vec![]), "a preview opened from a preview, then the first marker again")
            .expect("previews stack, and reopening the bottom one closes the stack; closing clears all");
    }
}
