use std::collections::BTreeMap;
use std::sync::Arc;

use acord_core::highlight::{self, Choice};
use iced_wgpu::core::{alignment, Length, Vector};

use crate::oklab;
use crate::palette;
use crate::selection::BlockId;
use crate::syntax::BlockHighlights;
use crate::text_block::TextBlock;
use crate::text_widget::{AnchoredItem, Placement};
use crate::widgets::menu;

use super::types::{ContextMenuState, CtxTarget, Message};

#[derive(Debug, Default)]
pub(crate) struct SectionPicks {
    text: String,
    at: BTreeMap<usize, Choice>,
    generation: u64,
}

impl SectionPicks {
    pub(super) fn get(&self, at: usize) -> Choice {
        self.at.get(&at).copied().unwrap_or(Choice::Auto)
    }

    fn set(&mut self, at: usize, choice: Choice, text: &str) {
        match choice {
            Choice::Auto => self.at.remove(&at),
            picked => self.at.insert(at, picked),
        };
        self.text = text.to_string();
        self.generation += 1;
    }

    pub(super) fn follow(&mut self, text: &str) {
        if self.at.is_empty() || self.text == text {
            return;
        }
        let before = std::mem::take(&mut self.at);
        let count = before.len();
        self.at = before
            .into_iter()
            .filter_map(|(at, choice)| moved(&self.text, text, at).map(|to| (to, choice)))
            .collect();
        self.text = text.to_string();
        if self.at.len() < count {
            self.generation += 1;
        }
    }
}

pub(super) fn moved(old: &str, new: &str, at: usize) -> Option<usize> {
    let (old, new) = (old.as_bytes(), new.as_bytes());
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()) - prefix;
    let suffix = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
    if at <= prefix {
        return Some(at);
    }
    (at >= old.len() - suffix).then(|| at + new.len() - old.len())
}

fn choice_label(choice: Choice) -> &'static str {
    match choice {
        Choice::None => "None",
        Choice::Auto => "Auto (Default)",
        Choice::Lang(lang) => lang,
    }
}

pub(super) fn language_order(usage: &[(&'static str, usize)]) -> (Vec<&'static str>, Vec<&'static str>) {
    let mut used: Vec<(&'static str, usize)> = Vec::new();
    for &(lang, bytes) in usage.iter().filter(|(_, bytes)| *bytes > 0) {
        match used.iter_mut().find(|(have, _)| *have == lang) {
            Some((_, total)) => *total += bytes,
            None => used.push((lang, bytes)),
        }
    }
    used.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let used: Vec<&'static str> = used.into_iter().map(|(lang, _)| lang).collect();
    let mut rest: Vec<&'static str> = highlight::names().filter(|name| !used.contains(name)).collect();
    rest.sort_unstable();
    (used, rest)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refresh {
    Missing,
    Changed,
    All,
}

impl super::EditorState {
    fn text_block(&self, id: BlockId) -> Option<&TextBlock> {
        self.registry.get(&id)?.as_any().downcast_ref::<TextBlock>()
    }

    pub(super) fn refresh_highlights(&mut self, refresh: Refresh) {
        let lang = self.lang_str();
        let generation = self.section_picks.generation;
        let stale: Vec<(BlockId, String)> = self
            .layout
            .iter()
            .filter_map(|&id| {
                let tb = self.text_block(id)?;
                match (&tb.highlights, refresh) {
                    (Some(have), Refresh::Missing) if have.lang == lang => None,
                    (Some(have), Refresh::Changed) if have.lang == lang && have.pick_generation == generation => {
                        let text = self.note_text(tb);
                        (have.source != text).then_some((id, text))
                    }
                    _ => Some((id, self.note_text(tb))),
                }
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        let offsets = self.block_offsets();
        for (id, text) in stale {
            let base = offsets.get(&id).copied().unwrap_or(0);
            let picks = &self.section_picks;
            let highlights = BlockHighlights::of(&text, &lang, generation, &|start| picks.get(base + start));
            if let Some(tb) = self.registry.get_mut(&id).and_then(|b| b.as_any_mut().downcast_mut::<TextBlock>()) {
                tb.highlights = Some(Arc::new(highlights));
            }
        }
    }

    pub(super) fn section_labels<'a>(&'a self, block_id: BlockId) -> Vec<AnchoredItem<'a, Message>> {
        let Some(highlights) = self.text_block(block_id).and_then(|tb| tb.highlights.as_ref()) else {
            return Vec::new();
        };
        let spacing = self.spacing();
        let line_h = self.line_height();
        let size = spacing.hint();
        let grey = oklab::lighten_for_size(palette::current().overlay1, size);
        highlights
            .sections
            .iter()
            .map(|section| {
                let start = section.start;
                let label = iced_widget::container(
                    iced_widget::text(choice_label(section.shown.map_or(Choice::None, Choice::Lang))).font(crate::fonts::TEXT_FONT).size(size).color(grey),
                )
                .height(Length::Fixed(line_h))
                .align_y(alignment::Vertical::Center);
                AnchoredItem {
                    after_line: section.line,
                    height: line_h,
                    element: menu::trigger(label, move |below| Message::OpenSectionMenu { block_id, start, below }).into(),
                    placement: Placement::LineEnd,
                }
            })
            .collect()
    }

    pub(super) fn open_section_menu(&mut self, block_id: BlockId, start: usize, below: Vector) {
        let Some(at) = self.section_at(block_id, start) else { return };
        self.context_menu = Some(ContextMenuState {
            target: CtxTarget::Section { at },
            x: self.cursor_pos.x + below.x,
            y: self.cursor_pos.y + below.y,
        });
    }

    fn section_at(&self, block_id: BlockId, start: usize) -> Option<usize> {
        let tb = self.text_block(block_id)?;
        let local = moved(&tb.highlights.as_ref()?.source, &tb.content.text(), start)?;
        Some(self.block_offsets().get(&block_id)? + local)
    }

    pub(super) fn pick_section_language(&mut self, at: usize, choice: Choice) {
        let text = self.get_clean_text();
        self.section_picks.set(at, choice, &text);
        self.refresh_highlights(Refresh::All);
    }

    pub(super) fn section_menu_rows(&self, at: usize) -> Vec<menu::Row<Message>> {
        let picked = self.section_picks.get(at);
        let row = |choice: Choice| {
            menu::Row::choice(choice_label(choice), picked == choice, Message::PickSectionLanguage { at, choice })
        };
        let usage: Vec<(&'static str, usize)> = self
            .layout
            .iter()
            .filter_map(|&id| self.text_block(id)?.highlights.clone())
            .flat_map(|highlights| highlights.usage.clone())
            .collect();
        let (used, rest) = language_order(&usage);
        let mut rows = vec![row(Choice::None), row(Choice::Auto)];
        for group in [used, rest] {
            if !group.is_empty() {
                rows.push(menu::Row::separator());
                rows.extend(group.into_iter().map(|lang| row(Choice::Lang(lang))));
            }
        }
        rows
    }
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

    #[test]
    fn a_pick_stays_before_an_edit_moves_after_one_and_goes_with_the_text_it_was_on() {
        let old = "<style>a</style><script>b</script>";
        let style = 7;
        let script = old.find('b').expect("the script's text");
        let typed_between = old.replace("</style><script>", "</style>\n<script>");
        let style_deleted = old.replace("<style>a</style>", "");
        is(
            [
                (moved(old, &typed_between, style), moved(old, &typed_between, script)),
                (moved(old, &style_deleted, style), moved(old, &style_deleted, script)),
            ],
            [(Some(style), Some(script + 1)), (None, Some(script - 16))],
            "where each section's start lands after a newline is typed between them, then after the style is deleted",
        )
        .expect("a start before the edit stays, a start after it moves by the edit, and a start inside it is gone");
    }

    #[test]
    fn typing_at_the_start_of_a_section_keeps_the_pick_on_that_section() {
        let old = "<style>a</style>";
        let typed = "<style>xa</style>";
        let typed_in_the_tag = "<styl>a</style>";
        is(
            (moved(old, typed, 7), moved(old, typed_in_the_tag, 7)),
            (Some(7), Some(6)),
            "a section starting at byte 7, after typing where it starts, then after a letter of its tag is deleted",
        )
        .expect("text typed where a section starts goes into the section, so its start stays, and text before it moves it");
    }

    fn shown(ed: &mut super::super::EditorState) -> Vec<(usize, Option<&'static str>)> {
        ed.refresh_highlights(Refresh::Changed);
        ed.iter_blocks()
            .filter_map(|b| b.as_any().downcast_ref::<TextBlock>()?.highlights.clone())
            .flat_map(|h| h.sections.iter().map(|s| (s.line, s.shown)).collect::<Vec<_>>())
            .collect()
    }

    fn html_editor(text: &str) -> super::super::EditorState {
        let mut ed = super::super::EditorState::new();
        ed.set_lang_from_ext("html");
        ed.set_text(text);
        ed
    }

    #[test]
    fn a_picked_language_follows_its_section_through_an_edit_and_leaves_with_its_text() {
        let page = "<p>a</p>\n<style>p{}</style>\n";
        let mut ed = html_editor(page);
        let auto = shown(&mut ed);
        ed.pick_section_language(page.find("p{}").expect("the style's text"), Choice::Lang("javascript"));
        let picked = shown(&mut ed);
        ed.set_text(&format!("<h1>t</h1>\n{page}"));
        let line_above = shown(&mut ed);
        ed.set_text("<h1>t</h1>\n<p>a</p>\n");
        ed.set_text(&format!("<h1>t</h1>\n{page}"));
        let typed_again = shown(&mut ed);
        is(
            [auto, picked, line_above, typed_again],
            [vec![(1, Some("css"))], vec![(1, Some("javascript"))], vec![(2, Some("javascript"))], vec![(2, Some("css"))]],
            "the style's line and language: found, picked as JavaScript, after a line is added above, then after it is deleted and typed again",
        )
        .expect("a pick moves with its section's text and is gone once that text is");
    }

    fn row_labels(rows: &[menu::Row<Message>]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                menu::Row::Item { label, .. } => label.clone(),
                menu::Row::Separator => "—".to_string(),
            })
            .collect()
    }

    #[test]
    fn the_section_menu_leads_with_none_then_auto_and_bullets_auto_until_something_else_is_picked() {
        let page = "<p>a</p>\n<style>p{}</style>\n";
        let mut ed = html_editor(page);
        let at = page.find("p{}").expect("the style's text");
        let rows = |ed: &super::super::EditorState| row_labels(&ed.section_menu_rows(at))[..5].to_vec();
        let untouched = rows(&ed);
        ed.pick_section_language(at, Choice::Lang("css"));
        let css = rows(&ed);
        ed.pick_section_language(at, Choice::None);
        let none = rows(&ed);
        ed.pick_section_language(at, Choice::Auto);
        let auto_again = rows(&ed);
        is(
            [untouched, css, none, auto_again],
            [
                ["  None", "• Auto (Default)", "—", "  html", "  css"],
                ["  None", "  Auto (Default)", "—", "  html", "• css"],
                ["• None", "  Auto (Default)", "—", "  html", "—"],
                ["  None", "• Auto (Default)", "—", "  html", "  css"],
            ]
            .map(|labels| labels.map(String::from).to_vec()),
            "the first rows of the style's menu: untouched, with css picked, set to none, then back on auto",
        )
        .expect("none leads and auto follows, bulleted while nothing is picked; a pick moves the bullet, and a style set to none draws no css, so css leaves the languages in use");
    }

    #[test]
    fn the_menu_lists_what_the_document_uses_by_how_much_then_the_rest_by_name() {
        let (used, rest) = language_order(&[("html", 900), ("css", 40), ("javascript", 300), ("css", 400)]);
        let (swapped, _) = language_order(&[("html", 900), ("css", 40), ("javascript", 500), ("css", 400)]);
        let every = highlight::names().count();
        is(
            (used.clone(), swapped, rest.first().copied(), used.len() + rest.len()),
            (vec!["html", "css", "javascript"], vec!["html", "javascript", "css"], Some("bash"), every),
            "the document's languages, the same with more javascript than css, the first of the rest, and how many in all",
        )
        .expect("languages in use come most bytes first, the bytes of one language add up, and the rest follow by name, each once");
    }
}
