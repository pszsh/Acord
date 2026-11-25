//! modal dialog scaffolding matching Acord's settings panel.

use iced_wgpu::Renderer;
use iced_wgpu::core::{Background, Border, Color, Element, Length, Shadow, Theme};
use iced_widget::{button, container, row, text};

use crate::palette;
use crate::spacing::Spacing;

/// centers a panel card over a translucent dim backdrop.
pub fn overlay<'a, Message>(
    rows: Vec<Element<'a, Message, Theme, Renderer>>,
    spacing: Spacing,
) -> Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'static,
{
    let p = palette::current();

    let panel = iced_widget::column(rows).spacing(spacing.row_gap()).width(Length::Fixed(spacing.panel_width()));
    let card = container(panel)
        .padding(spacing.panel_padding())
        .style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(p.surface0)),
            border: Border {
                color: p.surface1,
                width: 1.0,
                radius: spacing.panel_radius().into(),
            },
            text_color: Some(p.text),
            shadow: Shadow::default(),
            snap: false,
        });

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.4 })),
            border: Border::default(),
            text_color: None,
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
}

/// labeled row of toggle buttons with the active option highlighted.
pub fn segmented_row<'a, Message>(
    label: &str,
    options: &[(&str, &'a str)],
    current: &str,
    spacing: Spacing,
    on_select: impl Fn(&'a str) -> Message,
) -> Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'static,
{
    let p = palette::current();
    let label_w = text(label.to_string())
        .size(spacing.label())
        .font(crate::fonts::TEXT_FONT)
        .color(p.text)
        .width(Length::Fill);

    row![label_w, segments(options, |value| value == current, spacing, on_select)]
        .spacing(spacing.gap())
        .into()
}

pub fn swatch_row<'a, Message>(
    label: &str,
    tints: &[crate::palette::Tint],
    current: crate::palette::Tint,
    spacing: Spacing,
    on_select: impl Fn(crate::palette::Tint) -> Message,
) -> Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'static,
{
    let p = palette::current();
    let label_w = text(label.to_string())
        .size(spacing.label())
        .font(crate::fonts::TEXT_FONT)
        .color(p.text)
        .width(Length::Fill);
    let side = spacing.label();
    let radius = spacing.control_radius();

    let swatches: Vec<Element<'a, Message, Theme, Renderer>> = tints
        .iter()
        .map(|&tint| {
            let chosen = tint == current;
            let swatch = container(iced_widget::Space::new().width(side).height(side)).style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(tint.color())),
                border: Border { radius: radius.into(), ..Border::default() },
                ..container::Style::default()
            });
            button(swatch)
                .padding(spacing.button_padding())
                .style(move |_t: &Theme, _s| button::Style {
                    background: Some(Background::Color(if chosen { p.surface2 } else { p.surface1 })),
                    text_color: p.text,
                    border: Border { color: if chosen { p.text } else { p.surface2 }, width: 1.0, radius: radius.into() },
                    shadow: Shadow::default(),
                    snap: false,
                })
                .on_press(on_select(tint))
                .into()
        })
        .collect();

    row![label_w, row(swatches).spacing(spacing.button_gap())]
        .spacing(spacing.gap())
        .into()
}

pub fn segments<'a, Message, Value>(
    options: &[(&str, Value)],
    active: impl Fn(Value) -> bool,
    spacing: Spacing,
    on_select: impl Fn(Value) -> Message,
) -> Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'static,
    Value: Copy,
{
    let p = palette::current();
    let label_size = spacing.label();
    let radius = spacing.control_radius();

    let buttons: Vec<Element<'a, Message, Theme, Renderer>> = options
        .iter()
        .map(|(display, value)| {
            let active = active(*value);
            button(text(display.to_string()).size(label_size).font(crate::fonts::TEXT_FONT))
                .padding(spacing.button_padding())
                .style(move |_t: &Theme, _s| button::Style {
                    background: Some(Background::Color(if active { p.surface2 } else { p.surface1 })),
                    text_color: if active { p.text } else { p.subtext0 },
                    border: Border { color: p.surface2, width: 1.0, radius: radius.into() },
                    shadow: Shadow::default(),
                    snap: false,
                })
                .on_press(on_select(*value))
                .into()
        })
        .collect();

    row(buttons).spacing(spacing.button_gap()).into()
}
