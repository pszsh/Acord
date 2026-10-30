use iced_wgpu::core::{alignment, Background, Border, Color, Element, Length, Padding, Theme};
use iced_widget::container;

use super::types::{Message, ShellAction};
use crate::palette;

type Drawn<'a> = Element<'a, Message, Theme, iced_wgpu::Renderer>;

const GAP: f32 = 8.0;
const SCRIM_ALPHA: f32 = 0.45;
const CARD_WIDTH: f32 = 420.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub message: String,
    pub detail: Option<String>,
    pub buttons: Vec<String>,
}

impl super::EditorState {
    pub fn set_ask(&mut self, ask: Option<Ask>) {
        self.ask = ask;
    }

    pub fn set_held(&mut self, held: Vec<String>) {
        self.held = held;
    }

    pub(crate) fn asked_buttons(&self) -> Option<usize> {
        self.ask.as_ref().map(|ask| ask.buttons.len())
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn held_label(&self) -> Option<String> {
        match self.held.len() {
            0 => None,
            1 => Some(self.held[0].clone()),
            n => Some(format!("{n} unsaved")),
        }
    }

    pub(super) fn ask_layer(&self) -> Option<Drawn<'_>> {
        let ask = self.ask.as_ref()?;
        let p = palette::current();
        let spacing = self.spacing();
        let mut lines: Vec<Drawn<'_>> =
            vec![iced_widget::text(ask.message.clone()).size(spacing.label()).font(crate::fonts::TEXT_FONT).color(p.text).into()];
        if let Some(detail) = &ask.detail {
            lines.push(iced_widget::text(detail.clone()).size(spacing.label()).font(crate::fonts::TEXT_FONT).color(p.subtext0).into());
        }
        let buttons: Vec<Drawn<'_>> = ask
            .buttons
            .iter()
            .enumerate()
            .map(|(index, label)| answer_button(label.clone(), index, spacing.label()))
            .collect();
        lines.push(iced_widget::row(buttons).spacing(GAP).wrap().into());
        let card = container(iced_widget::column(lines).spacing(GAP))
            .width(Length::Fixed(CARD_WIDTH))
            .padding(16.0)
            .style(|_theme: &Theme| {
                let p = palette::current();
                container::Style {
                    background: Some(Background::Color(p.surface0)),
                    border: Border { color: p.overlay0, width: 1.0, radius: 6.0.into() },
                    ..container::Style::default()
                }
            });
        let scrim = container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Center)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color { a: SCRIM_ALPHA, ..Color::BLACK })),
                ..container::Style::default()
            });
        Some(iced_widget::opaque(scrim))
    }
}

fn answer_button<'a>(label: String, index: usize, size: f32) -> Drawn<'a> {
    let default = index == 0;
    iced_widget::button(iced_widget::text(label).size(size).font(crate::fonts::TEXT_FONT))
        .padding(Padding { top: 3.0, right: 10.0, bottom: 3.0, left: 10.0 })
        .on_press(Message::Shell(ShellAction::Answered(index)))
        .style(move |_theme: &Theme, status| {
            let p = palette::current();
            let fill = match (default, status) {
                (true, _) => p.blue,
                (false, iced_widget::button::Status::Hovered | iced_widget::button::Status::Pressed) => p.surface1,
                (false, _) => p.surface0,
            };
            iced_widget::button::Style {
                background: Some(Background::Color(fill)),
                text_color: if default { p.base } else { p.text },
                border: Border { color: p.overlay0, width: 1.0, radius: 3.0.into() },
                ..iced_widget::button::Style::default()
            }
        })
        .into()
}
