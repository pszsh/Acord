use iced_wgpu::core::{alignment, Background, Border, Element, Length, Padding, Theme};
use iced_widget::container;

use super::types::{Message, ShellAction};
use crate::palette;

type Drawn<'a> = Element<'a, Message, Theme, iced_wgpu::Renderer>;

const GAP: f32 = 6.0;
const MARGIN: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStep {
    Previous,
    Next,
    Save,
    Discard,
    Close,
}

impl ReviewStep {
    pub fn tag(self) -> &'static str {
        match self {
            ReviewStep::Previous => "previous",
            ReviewStep::Next => "next",
            ReviewStep::Save => "save",
            ReviewStep::Discard => "discard",
            ReviewStep::Close => "close",
        }
    }

    fn label(self) -> &'static str {
        match self {
            ReviewStep::Previous => "‹",
            ReviewStep::Next => "›",
            ReviewStep::Save => "Save",
            ReviewStep::Discard => "Discard",
            ReviewStep::Close => "Close ✓ ✕",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Review {
    pub position: usize,
    pub count: usize,
    pub saved: bool,
}

impl Review {
    fn steps(self) -> Vec<(ReviewStep, bool)> {
        let mut steps = vec![
            (ReviewStep::Previous, self.position > 0),
            (ReviewStep::Next, self.position + 1 < self.count),
        ];
        match self.saved {
            false => steps.extend([(ReviewStep::Save, true), (ReviewStep::Discard, true)]),
            true => steps.push((ReviewStep::Close, true)),
        }
        steps
    }
}

impl super::EditorState {
    pub fn set_review(&mut self, review: Option<Review>) {
        self.review = review;
    }

    pub(super) fn review_layer(&self) -> Option<Drawn<'_>> {
        let review = self.review?;
        let size = self.spacing().label();
        let buttons: Vec<Drawn<'_>> =
            review.steps().into_iter().map(|(step, enabled)| step_button(step, enabled, size)).collect();
        Some(
            container(iced_widget::row(buttons).spacing(GAP))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(alignment::Horizontal::Right)
                .align_y(alignment::Vertical::Bottom)
                .padding(MARGIN)
                .into(),
        )
    }
}

fn step_button<'a>(step: ReviewStep, enabled: bool, size: f32) -> Drawn<'a> {
    iced_widget::button(iced_widget::text(step.label()).size(size).font(crate::fonts::TEXT_FONT))
        .padding(Padding { top: 3.0, right: 10.0, bottom: 3.0, left: 10.0 })
        .on_press_maybe(enabled.then_some(Message::Shell(ShellAction::Review(step))))
        .style(|_theme: &Theme, status| {
            let p = palette::current();
            let fill = match status {
                iced_widget::button::Status::Hovered | iced_widget::button::Status::Pressed => p.surface1,
                _ => p.surface0,
            };
            let text_color = match status {
                iced_widget::button::Status::Disabled => p.overlay0,
                _ => p.text,
            };
            iced_widget::button::Style {
                background: Some(Background::Color(fill)),
                text_color,
                border: Border { color: p.overlay0, width: 1.0, radius: 3.0.into() },
                ..iced_widget::button::Style::default()
            }
        })
        .into()
}

