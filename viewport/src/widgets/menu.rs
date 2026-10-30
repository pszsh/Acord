
//! menu strip and dropdown panel, generic over the host's message type.

use iced_wgpu::Renderer;
use iced_wgpu::core::layout::{self, Layout};
use iced_wgpu::core::widget::{Tree, Widget};
use iced_wgpu::core::{
    mouse, renderer, Background, Border, Clipboard, Element, Event, Length, Point, Rectangle, Shadow, Shell, Size,
    Theme, Vector,
};
use iced_widget::{button, container, row, text};

use crate::fonts::{self, TEXT_FONT};
use crate::palette;
use crate::spacing::Spacing;
use crate::widgets::style;

/// one row in a dropdown: clickable item or horizontal separator.
#[derive(Clone)]
pub enum Row<Message: Clone + 'static> {
    Item {
        label: String,
        shortcut: String,
        on_press: Message,
    },
    Separator,
}

impl<Message: Clone + 'static> Row<Message> {
    pub fn item(label: impl Into<String>, shortcut: impl Into<String>, on_press: Message) -> Self {
        Row::Item { label: label.into(), shortcut: shortcut.into(), on_press }
    }

    pub fn separator() -> Self {
        Row::Separator
    }

    pub fn choice(label: &str, chosen: bool, on_press: Message) -> Self {
        let mark = if chosen { "•" } else { " " };
        Row::item(format!("{mark} {label}"), "", on_press)
    }

    fn height(&self, spacing: Spacing) -> f32 {
        match self {
            Row::Item { .. } => {
                let padding = spacing.item_padding();
                Spacing::of(spacing.item()).line() + padding.top + padding.bottom
            }
            Row::Separator => spacing.rule(),
        }
    }

    fn width(&self, spacing: Spacing) -> f32 {
        match self {
            Row::Item { label, shortcut, .. } => {
                let padding = spacing.item_padding();
                fonts::width(label, TEXT_FONT, spacing.item())
                    + spacing.gap()
                    + fonts::width(shortcut, TEXT_FONT, spacing.hint())
                    + padding.left
                    + padding.right
            }
            Row::Separator => 0.0,
        }
    }
}

/// One category in the strip bar.
#[derive(Clone)]
pub struct Category<K: Clone> {
    pub key: K,
    pub label: String,
}

impl<K: Clone> Category<K> {
    pub fn new(key: K, label: impl Into<String>) -> Self {
        Self { key, label: label.into() }
    }
}

pub fn category_button_width(label: &str, spacing: Spacing) -> f32 {
    let padding = spacing.strip_padding();
    fonts::width(label, TEXT_FONT, spacing.label()) + padding.left + padding.right
}

pub fn strip_height(spacing: Spacing) -> f32 {
    let padding = spacing.strip_padding();
    Spacing::of(spacing.label()).line() + padding.top + padding.bottom
}

pub fn dropdown_size<Message: Clone + 'static>(rows: &[Row<Message>], spacing: Spacing) -> Size {
    let width = rows.iter().map(|r| r.width(spacing)).fold(0.0_f32, f32::max);
    let height = rows.iter().map(|r| r.height(spacing)).sum();
    Size::new(width, height)
}

/// renders the horizontal category bar with active-state highlighting.
pub fn strip<'a, K, Message, F>(
    categories: Vec<Category<K>>,
    trailing: Option<Category<K>>,
    is_active: impl Fn(&K) -> bool,
    spacing: Spacing,
    mut on_toggle: F,
) -> Element<'a, Message, Theme, Renderer>
where
    K: Clone + 'a,
    Message: Clone + 'static,
    F: FnMut(K) -> Message + 'a,
{
    let p = palette::current();
    let mut category_button = |cat: Category<K>| -> Element<'a, Message, Theme, Renderer> {
        let active = is_active(&cat.key);
        let on_press = on_toggle(cat.key.clone());
        let width = category_button_width(&cat.label, spacing);
        button(text(cat.label).size(spacing.label()).font(TEXT_FONT))
            .width(Length::Fixed(width))
            .padding(spacing.strip_padding())
            .style(move |_t: &Theme, _s| button::Style {
                background: if active { Some(Background::Color(p.surface1)) } else { None },
                text_color: p.text,
                border: Border::default(),
                shadow: Shadow::default(),
                snap: false,
            })
            .on_press(on_press)
            .into()
    };

    let mut row_items: Vec<Element<'a, Message, Theme, Renderer>> = categories.into_iter().map(&mut category_button).collect();
    if let Some(cat) = trailing {
        row_items.push(iced_widget::Space::new().width(Length::Fill).height(Length::Shrink).into());
        row_items.push(category_button(cat));
    }

    container(row(row_items).spacing(0.0))
        .width(Length::Fill)
        .style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(p.mantle)),
            border: Border::default(),
            text_color: Some(p.text),
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
}

/// renders a dropdown panel of label+shortcut rows.
pub fn dropdown<'a, Message>(rows: Vec<Row<Message>>, spacing: Spacing) -> Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'static,
{
    let p = palette::current();
    let width = dropdown_size(&rows, spacing).width;

    let mut items: Vec<Element<'a, Message, Theme, Renderer>> = Vec::new();
    for r in rows {
        match r {
            Row::Item { label, shortcut, on_press } => {
                let label_w = text(label).size(spacing.item()).font(TEXT_FONT).width(Length::Fill);
                let hint_w = text(shortcut).size(spacing.hint()).font(TEXT_FONT).color(p.overlay0);
                items.push(
                    button(row![label_w, hint_w].spacing(spacing.gap()))
                        .width(Length::Fill)
                        .padding(spacing.item_padding())
                        .style(style::menu_item)
                        .on_press(on_press)
                        .into(),
                );
            }
            Row::Separator => {
                items.push(
                    container(text(""))
                        .width(Length::Fill)
                        .height(Length::Fixed(spacing.rule()))
                        .style(move |_t: &Theme| container::Style {
                            background: Some(Background::Color(p.surface1)),
                            border: Border::default(),
                            text_color: None,
                            shadow: Shadow::default(),
                            snap: false,
                        })
                        .into(),
                );
            }
        }
    }

    container(iced_widget::column(items).spacing(0.0).width(Length::Fixed(width)))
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
        })
        .into()
}

pub struct Trigger<'a, Message> {
    content: Element<'a, Message, Theme, Renderer>,
    on_press: Box<dyn Fn(Vector) -> Message + 'a>,
}

pub fn trigger<'a, Message>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    on_press: impl Fn(Vector) -> Message + 'a,
) -> Trigger<'a, Message> {
    Trigger { content: content.into(), on_press: Box::new(on_press) }
}

fn below_from(bounds: Rectangle, pointer: Point) -> Vector {
    Point::new(bounds.x, bounds.y + bounds.height) - pointer
}

impl<Message> Widget<Message, Theme, Renderer> for Trigger<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let content = self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(content.size(), vec![content])
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let content = layout.children().next().expect("a trigger lays out its one content");
        self.content.as_widget().draw(&tree.children[0], renderer, theme, style, content, cursor, viewport);
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
            && let Some(pointer) = cursor.position_over(layout.bounds())
        {
            shell.publish((self.on_press)(below_from(layout.bounds(), pointer)));
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        match cursor.is_over(layout.bounds()) {
            true => mouse::Interaction::Pointer,
            false => mouse::Interaction::None,
        }
    }
}

impl<'a, Message: 'a> From<Trigger<'a, Message>> for Element<'a, Message, Theme, Renderer> {
    fn from(trigger: Trigger<'a, Message>) -> Self {
        Element::new(trigger)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropdown_is_as_wide_as_its_widest_looking_row_and_not_its_longest() {
        let spacing = Spacing::of(Spacing::DEFAULT_SIZE);
        let narrow = Row::item("iiiiiiiiii", "", ());
        let wide = Row::item("WWWW", "", ());
        let width = |rows: &[Row<()>]| dropdown_size(rows, spacing).width;
        let both = width(&[narrow.clone(), wide.clone()]);
        assert_eq!(
            [both == width(&[wide]), both == width(&[narrow])],
            [true, false],
            "four Ws are wider than ten is, so a dropdown holding both takes the Ws' width",
        );
    }
}
