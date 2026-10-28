//! iced style functions matching Acord's palette.

use iced_wgpu::core::{Background, Border, Color, Shadow, Theme};
use iced_widget::{button, text_input};

use crate::palette;
use crate::spacing::Spacing;

/// hover/pressed background for a flat menu-row button.
pub fn menu_item(_theme: &Theme, status: button::Status) -> button::Style {
    let p = palette::current();
    let bg = match status {
        button::Status::Hovered => Some(Background::Color(p.surface1)),
        button::Status::Pressed => Some(Background::Color(p.surface2)),
        _ => None,
    };
    button::Style {
        background: bg,
        text_color: p.text,
        border: Border::default(),
        shadow: Shadow::default(),
        snap: false,
    }
}

/// solid surface-1 button with a 1px outline.
pub fn outlined_button(spacing: Spacing) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, _status| {
        let p = palette::current();
        button::Style {
            background: Some(Background::Color(p.surface1)),
            text_color: p.text,
            border: Border {
                color: p.surface2,
                width: 1.0,
                radius: spacing.control_radius().into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// outlined text input matching Acord's find bar.
pub fn outlined_input(spacing: Spacing) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_theme, _status| {
        let p = palette::current();
        text_input::Style {
            background: Background::Color(p.surface0),
            border: Border {
                color: p.surface2,
                width: 1.0,
                radius: spacing.control_radius().into(),
            },
            icon: p.overlay2,
            placeholder: p.overlay0,
            value: p.text,
            selection: Color { a: 0.4, ..p.blue },
        }
    }
}
