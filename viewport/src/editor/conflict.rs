use acord_core::merge::{self, Row};
use iced_wgpu::core::{Background, Border, Color, Element, Font, Length, Padding, Theme};
use iced_widget::container;

use super::types::Message;
use crate::palette;

const TINT_ALPHA: f32 = 0.18;
const GAP: f32 = 8.0;
const HEADLINE: &str = "This file changed on disk while it was open.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Merge,
    KeepAcord,
    KeepDisk,
    KeepBoth,
}

impl Choice {
    pub fn tag(self) -> &'static str {
        match self {
            Choice::Merge => "merge",
            Choice::KeepAcord => "keep_acord",
            Choice::KeepDisk => "keep_disk",
            Choice::KeepBoth => "keep_both",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Choice::Merge => "Merge",
            Choice::KeepAcord => "Keep Acord's",
            Choice::KeepDisk => "Keep the disk's",
            Choice::KeepBoth => "Keep both",
        }
    }
}

const CHOICES: [Choice; 4] = [Choice::Merge, Choice::KeepAcord, Choice::KeepDisk, Choice::KeepBoth];

#[derive(Debug, Clone)]
pub struct Conflict {
    base: String,
    acord: String,
    disk: String,
    rows: Vec<Row>,
    refused: Option<String>,
}

type Drawn<'a> = Element<'a, Message, Theme, iced_wgpu::Renderer>;

impl super::EditorState {
    pub fn open_conflict(&mut self, base: &str, acord: &str, disk: &str) {
        self.conflict = Some(Conflict {
            base: base.to_string(),
            acord: acord.to_string(),
            disk: disk.to_string(),
            rows: merge::rows(acord, disk),
            refused: None,
        });
    }

    pub fn has_conflict(&self) -> bool {
        self.conflict.is_some()
    }

    pub fn settle_conflict(&mut self, refused: Option<String>) {
        match refused {
            None => self.conflict = None,
            Some(why) => {
                if let Some(c) = self.conflict.as_mut() {
                    c.refused = Some(why);
                }
            }
        }
    }

    pub(super) fn apply_resolution(&mut self, choice: Choice) -> bool {
        let Some(c) = self.conflict.as_ref() else { return false };
        let (text, conflicted) = match choice {
            Choice::Merge => {
                let merged = merge::merge3(&c.base, &c.acord, &c.disk);
                (merged.text, merged.conflicted)
            }
            Choice::KeepDisk => (c.disk.clone(), false),
            Choice::KeepAcord | Choice::KeepBoth => return false,
        };
        self.set_text(&text);
        conflicted
    }

    pub(super) fn conflict_layer(&self) -> Option<Drawn<'_>> {
        let c = self.conflict.as_ref()?;
        let p = palette::current();
        let size = self.font_size;
        let buttons: Vec<Drawn<'_>> = CHOICES.iter().map(|&choice| choice_button(choice, size)).collect();
        let mut head: Vec<Drawn<'_>> = vec![
            iced_widget::text(HEADLINE).size(size).color(p.text).into(),
            iced_widget::row(buttons).spacing(GAP).into(),
        ];
        if let Some(why) = &c.refused {
            head.push(iced_widget::text(why.clone()).size(size).color(p.red).into());
        }
        let titles = iced_widget::row![
            side_title(merge::ACORD, size),
            side_title(&format!("On {}", merge::DISK.to_lowercase()), size),
        ]
        .spacing(GAP);
        let font = self.text_font();
        let lines: Vec<Drawn<'_>> = c.rows.iter().map(|r| row_view(r, size, font)).collect();
        let body = iced_widget::scrollable(iced_widget::column(lines).spacing(1.0)).height(Length::Fill);
        let screen = container(
            iced_widget::column![iced_widget::column(head).spacing(GAP), titles, body].spacing(GAP),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding { top: super::TITLE_BAR_H + GAP, right: 16.0, bottom: 16.0, left: 16.0 })
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(palette::current().base)),
            ..container::Style::default()
        });
        Some(iced_widget::opaque(screen))
    }
}

fn choice_button<'a>(choice: Choice, size: f32) -> Drawn<'a> {
    iced_widget::button(iced_widget::text(choice.label()).size(size))
        .padding(Padding { top: 3.0, right: 10.0, bottom: 3.0, left: 10.0 })
        .on_press(Message::Resolve(choice))
        .style(|_theme: &Theme, status| {
            let p = palette::current();
            let fill = match status {
                iced_widget::button::Status::Hovered | iced_widget::button::Status::Pressed => p.surface1,
                _ => p.surface0,
            };
            iced_widget::button::Style {
                background: Some(Background::Color(fill)),
                text_color: p.text,
                border: Border { color: p.overlay0, width: 1.0, radius: 3.0.into() },
                ..iced_widget::button::Style::default()
            }
        })
        .into()
}

fn side_title<'a>(title: &str, size: f32) -> Drawn<'a> {
    container(iced_widget::text(title.to_string()).size(size).color(palette::current().subtext0))
        .width(Length::FillPortion(1))
        .into()
}

fn cell<'a>(line: Option<&str>, tint: Option<Color>, size: f32, font: Font) -> Drawn<'a> {
    let p = palette::current();
    let fill = match (line, tint) {
        (None, _) => Color { a: TINT_ALPHA, ..p.surface1 },
        (Some(_), Some(t)) => Color { a: TINT_ALPHA, ..t },
        (Some(_), None) => Color::TRANSPARENT,
    };
    container(iced_widget::text(line.unwrap_or("").to_string()).size(size).font(font).color(p.text))
        .width(Length::FillPortion(1))
        .padding(Padding { top: 0.0, right: 4.0, bottom: 0.0, left: 4.0 })
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(fill)),
            ..container::Style::default()
        })
        .into()
}

fn row_view<'a>(row: &Row, size: f32, font: Font) -> Drawn<'a> {
    let p = palette::current();
    let (acord_tint, disk_tint) = match row.differs() {
        true => (Some(p.red), Some(p.green)),
        false => (None, None),
    };
    iced_widget::row![
        cell(row.acord.as_deref(), acord_tint, size, font),
        cell(row.disk.as_deref(), disk_tint, size, font),
    ]
    .spacing(GAP)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{EditorState, ShellAction};

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn merged_against(disk: &str) -> (String, Option<ShellAction>, bool) {
        let mut ed = EditorState::new();
        ed.load_doc("one\nACORD\nthree\nfour", None);
        ed.open_conflict("one\ntwo\nthree\nfour", "one\nACORD\nthree\nfour", disk);
        ed.update(Message::Resolve(Choice::Merge));
        (ed.get_clean_text(), ed.take_pending_shell_action(), ed.has_conflict())
    }

    #[test]
    fn merging_puts_the_result_in_the_editor_and_says_whether_it_is_settled() {
        is(
            merged_against("one\ntwo\nthree\nFOUR"),
            (
                "one\nACORD\nthree\nFOUR".to_string(),
                Some(ShellAction::Resolved { choice: Choice::Merge, conflicted: false }),
                true,
            ),
            "the disk changed the last line and Acord the second",
        )
        .expect("the clean merge lands in the editor and the shell hears it is settled; diff mode waits for the shell to close it");

        is(
            merged_against("one\nDISK\nthree\nfour"),
            (
                "one\n<<<<<<< Acord\nACORD\n=======\nDISK\n>>>>>>> Disk\nthree\nfour".to_string(),
                Some(ShellAction::Resolved { choice: Choice::Merge, conflicted: true }),
                true,
            ),
            "both changed the second line",
        )
        .expect("the markers land in the editor to be settled by hand, and the shell hears that it is not settled");
    }

    #[test]
    fn the_hidden_document_takes_no_edits_while_diff_mode_is_open() {
        let mut ed = EditorState::new();
        ed.load_doc("kept", None);
        ed.open_conflict("kept", "kept", "changed");
        ed.update(Message::DeleteAllBlocks);
        is(ed.get_clean_text(), "kept".to_string(), "an edit arriving while diff mode is open")
            .expect("the document under diff mode cannot be changed from under the choice");

        ed.settle_conflict(None);
        ed.update(Message::DeleteAllBlocks);
        is(ed.get_clean_text(), String::new(), "the same edit once diff mode has closed")
            .expect("with the conflict settled the document takes edits again");
    }
}
