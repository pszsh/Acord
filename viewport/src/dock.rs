use iced_wgpu::core::layout::{self, Layout};
use iced_wgpu::core::renderer;
use iced_wgpu::core::widget::{tree, Operation, Tree, Widget};
use iced_wgpu::core::{mouse, overlay, Background, Clipboard, Element, Event, Length, Padding, Point, Rectangle, Shell, Size, Theme, Vector};
use iced_widget::{button, container, row, text};

use crate::palette;
use crate::panes::{along, cut, divide, divider, fraction_at, Axis, Clip};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Bottom,
    Side,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    Left,
    #[default]
    Right,
}

impl Side {
    pub fn from_name(name: &str) -> Side {
        match name {
            "left" => Side::Left,
            _ => Side::Right,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Document,
    Docked(Place),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Docking {
    pub side: Side,
    pub side_share: Option<f32>,
    pub bottom_share: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Split {
    pub divider: Rectangle,
    pub panel: Rectangle,
}

pub struct Parts {
    pub document: Rectangle,
    pub side: Option<Split>,
    pub bottom: Option<Split>,
}

fn axis_of(place: Place) -> Axis {
    match place {
        Place::Bottom => Axis::Rows,
        Place::Side => Axis::Columns,
    }
}

impl Docking {
    fn panel_first(&self, place: Place) -> bool {
        place == Place::Side && self.side == Side::Left
    }

    fn split(&self, place: Place, at: Rectangle, share: f32) -> (Rectangle, Split) {
        let axis = axis_of(place);
        let first_share = match self.panel_first(place) {
            true => share,
            false => 1.0 - share,
        };
        let (first, _) = divide(along(axis, at).1, first_share);
        let (a, divider, b) = cut(axis, at, first);
        match self.panel_first(place) {
            true => (b, Split { divider, panel: a }),
            false => (a, Split { divider, panel: b }),
        }
    }

    fn beside_side(&self, at: Rectangle) -> (Rectangle, Option<Split>) {
        match self.side_share {
            None => (at, None),
            Some(share) => {
                let (rest, side) = self.split(Place::Side, at, share);
                (rest, Some(side))
            }
        }
    }

    pub fn parts(&self, at: Rectangle) -> Parts {
        let (rest, side) = self.beside_side(at);
        match self.bottom_share {
            None => Parts { document: rest, side, bottom: None },
            Some(share) => {
                let (document, bottom) = self.split(Place::Bottom, rest, share);
                Parts { document, side, bottom: Some(bottom) }
            }
        }
    }

    pub fn share_at(&self, place: Place, at: Rectangle, p: Point) -> f32 {
        let region = match place {
            Place::Side => at,
            Place::Bottom => self.beside_side(at).0,
        };
        let axis = axis_of(place);
        let (start, total) = along(axis, region);
        let pointer = match axis {
            Axis::Rows => p.y,
            Axis::Columns => p.x,
        };
        let first = fraction_at(start, total, pointer);
        match self.panel_first(place) {
            true => first,
            false => 1.0 - first,
        }
    }
}

type Piece<'a, M> = Element<'a, M, Theme, iced_wgpu::Renderer>;

pub struct Dock<'a, M> {
    docking: Docking,
    children: Vec<Piece<'a, M>>,
    on_share: Box<dyn Fn(Place, f32) -> M + 'a>,
    on_press: Box<dyn Fn(Pane) -> M + 'a>,
}

#[derive(Default)]
struct State {
    dragging: Option<Place>,
}

impl<'a, M: 'a + Clone> Dock<'a, M> {
    pub fn new(
        document: Piece<'a, M>,
        side: Side,
        side_panel: Option<(f32, Piece<'a, M>)>,
        bottom_panel: Option<(f32, Piece<'a, M>)>,
        on_share: impl Fn(Place, f32) -> M + 'a,
        on_press: impl Fn(Pane) -> M + 'a,
    ) -> Dock<'a, M> {
        let mut children = vec![Clip { content: document }.into()];
        let mut dock = |place: Place, panel: Option<(f32, Piece<'a, M>)>| {
            panel.map(|(share, panel)| {
                children.push(Clip { content: panel }.into());
                children.push(divider(axis_of(place), Length::Fill, Length::Fill));
                share
            })
        };
        let side_share = dock(Place::Side, side_panel);
        let bottom_share = dock(Place::Bottom, bottom_panel);
        Dock { docking: Docking { side, side_share, bottom_share }, children, on_share: Box::new(on_share), on_press: Box::new(on_press) }
    }

    fn rects(&self, bounds: Rectangle) -> Vec<Rectangle> {
        let parts = self.docking.parts(bounds);
        let mut rects = vec![parts.document];
        for split in [parts.side, parts.bottom].into_iter().flatten() {
            rects.push(split.panel);
            rects.push(split.divider);
        }
        rects
    }
}

impl<'a, M: 'a + Clone> Widget<M, Theme, iced_wgpu::Renderer> for Dock<'a, M> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced_wgpu::Renderer, limits: &layout::Limits) -> layout::Node {
        let size = limits.max();
        let rects = self.rects(Rectangle::new(Point::ORIGIN, size));
        let nodes = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(rects)
            .map(|((child, child_tree), rect)| {
                let fixed = layout::Limits::new(rect.size(), rect.size());
                child.as_widget_mut().layout(child_tree, renderer, &fixed).move_to(rect.position())
            })
            .collect();
        layout::Node::with_children(size, nodes)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced_wgpu::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for ((child, child_tree), child_layout) in self.children.iter().zip(&tree.children).zip(layout.children()) {
            child.as_widget().draw(child_tree, renderer, theme, style, child_layout, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced_wgpu::Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((child, child_tree), child_layout) in self.children.iter_mut().zip(&mut tree.children).zip(layout.children()) {
            child.as_widget_mut().operate(child_tree, child_layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced_wgpu::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let parts = self.docking.parts(bounds);
        let docked = [(Place::Side, parts.side), (Place::Bottom, parts.bottom)];
        let over = |rect: fn(&Split) -> Rectangle| docked.iter().find(|(_, split)| split.is_some_and(|s| cursor.is_over(rect(&s)))).map(|(place, _)| *place);
        match (event, state.dragging) {
            (Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)), None) if over(|s| s.divider).is_some() => {
                state.dragging = over(|s| s.divider);
                shell.capture_event();
                return;
            }
            (Event::Mouse(mouse::Event::CursorMoved { position }), Some(place)) => {
                shell.publish((self.on_share)(place, self.docking.share_at(place, bounds, *position)));
                shell.capture_event();
                return;
            }
            (Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)), Some(_)) => {
                state.dragging = None;
                shell.capture_event();
                return;
            }
            (Event::Mouse(mouse::Event::ButtonPressed(_)), _) => match over(|s| s.panel) {
                Some(place) => shell.publish((self.on_press)(Pane::Docked(place))),
                None if cursor.is_over(parts.document) => shell.publish((self.on_press)(Pane::Document)),
                None => {}
            },
            _ => {}
        }
        for ((child, child_tree), child_layout) in self.children.iter_mut().zip(&mut tree.children).zip(layout.children()) {
            child.as_widget_mut().update(child_tree, event, child_layout, cursor, renderer, clipboard, shell, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced_wgpu::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        if let Some(place) = state.dragging {
            return match axis_of(place) {
                Axis::Rows => mouse::Interaction::ResizingVertically,
                Axis::Columns => mouse::Interaction::ResizingHorizontally,
            };
        }
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, child_tree), child_layout)| child.as_widget().mouse_interaction(child_tree, child_layout, cursor, viewport, renderer))
            .max()
            .unwrap_or_default()
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced_wgpu::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, iced_wgpu::Renderer>> {
        overlay::from_children(&mut self.children, tree, layout, renderer, viewport, translation)
    }
}

impl<'a, M: 'a + Clone> From<Dock<'a, M>> for Element<'a, M, Theme, iced_wgpu::Renderer> {
    fn from(dock: Dock<'a, M>) -> Self {
        Element::new(dock)
    }
}

pub fn panel_header<'a, M: 'a + Clone>(title: String, top: f32, on_close: M) -> Element<'a, M, Theme, iced_wgpu::Renderer> {
    let p = palette::current();
    let close = button(text("×").font(crate::fonts::TEXT_FONT).size(crate::file_tree::ROW_TEXT + 2.0).color(p.overlay2))
        .padding(Padding { top: 0.0, right: 6.0, bottom: 0.0, left: 6.0 })
        .style(crate::widgets::style::menu_item)
        .on_press(on_close);
    let strip = row![
        text(title).font(crate::fonts::TEXT_FONT).size(crate::file_tree::ROW_TEXT - 1.0).color(p.subtext0).width(Length::Fill),
        close,
    ]
    .align_y(iced_wgpu::core::alignment::Vertical::Center);
    container(strip)
        .width(Length::Fill)
        .padding(Padding { top: top + 3.0, right: 4.0, bottom: 3.0, left: 10.0 })
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.mantle)),
            text_color: Some(p.text),
            ..container::Style::default()
        })
        .into()
}

pub const TERMINAL_GLYPH: &str = ">_";
pub const FILES_GLYPH: &str = "\u{1F4C1}";

pub fn status_toggle<'a, M: 'a + Clone>(glyph: &'static str, open: bool, on_press: M) -> Element<'a, M, Theme, iced_wgpu::Renderer> {
    let size = crate::editor::STATUS_TOGGLE;
    let white = crate::oklab::lighten_for_size(iced_wgpu::core::Color::WHITE, size);
    let shown = match open {
        true => white,
        false => iced_wgpu::core::Color { a: 0.55, ..white },
    };
    button(text(glyph).font(crate::fonts::CODE_FONT).size(size).color(shown))
        .padding(Padding { top: 0.0, right: 5.0, bottom: 0.0, left: 5.0 })
        .style(move |_theme: &Theme, status: button::Status| button::Style {
            background: match status {
                button::Status::Hovered | button::Status::Pressed => Some(Background::Color(iced_wgpu::core::Color { a: 0.18, ..white })),
                _ => None,
            },
            text_color: shown,
            border: iced_wgpu::core::Border { radius: 3.0.into(), ..Default::default() },
            ..button::Style::default()
        })
        .on_press(on_press)
        .into()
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

    const WINDOW: Rectangle = Rectangle { x: 0.0, y: 0.0, width: 1006.0, height: 606.0 };

    fn docking(side: Side, side_share: Option<f32>, bottom_share: Option<f32>) -> Docking {
        Docking { side, side_share, bottom_share }
    }

    fn panel(split: Option<Split>) -> Rectangle {
        split.expect("the pane asked for is docked").panel
    }

    #[test]
    fn the_side_pane_sits_on_the_chosen_side_and_the_bottom_pane_below_the_document() {
        let left = docking(Side::Left, Some(0.25), None).parts(WINDOW);
        let right = docking(Side::Right, Some(0.25), None).parts(WINDOW);
        let bottom = docking(Side::Left, None, Some(0.25)).parts(WINDOW);
        is(
            ((panel(left.side).x, panel(left.side).width, left.document.x), (panel(right.side).x, panel(right.side).width), (panel(bottom.bottom).y, panel(bottom.bottom).height)),
            ((0.0, 250.0, 256.0), (756.0, 250.0), (456.0, 150.0)),
            "the side panel and the document, docked left, docked right, then a bottom panel alone with the side set to left",
        )
        .expect("the panel takes its share of the room beside the divider on the side chosen, and the bottom pane ignores the side");
    }

    mod from_the_side_pane_sits_on_the_chosen_side_and_the_bottom_pane_below_the_document {
        use super::*;

        #[test]
        fn with_both_panes_the_bottom_one_spans_only_the_document_and_the_side_one_the_whole_height() {
            let left = docking(Side::Left, Some(0.25), Some(0.25)).parts(WINDOW);
            let right = docking(Side::Right, Some(0.25), Some(0.25)).parts(WINDOW);
            is(
                ((panel(left.bottom).x, panel(left.bottom).width, panel(left.side).height), (panel(right.bottom).x, panel(right.bottom).width), left.document.width),
                ((256.0, 750.0, 606.0), (0.0, 750.0), 750.0),
                "a side and a bottom panel, the side docked left, then right",
            )
            .expect("the bottom pane sits under the document alone, beside the full-height side pane");
        }

        #[test]
        fn dragging_a_divider_gives_its_panel_the_room_on_its_own_side_of_the_pointer() {
            let at = Point::new(253.0, 300.0);
            let both = docking(Side::Left, Some(0.25), Some(0.25));
            is(
                (
                    docking(Side::Left, Some(0.25), None).share_at(Place::Side, WINDOW, at),
                    docking(Side::Right, Some(0.25), None).share_at(Place::Side, WINDOW, at),
                    both.share_at(Place::Bottom, WINDOW, Point::new(600.0, 453.0)),
                ),
                (0.25, 0.75, 0.25),
                "the pointer a quarter of the way across with the side panel left, then right, then three quarters down beside a left side panel",
            )
            .expect("a pointer at a quarter of the room gives a left panel a quarter and a right panel three quarters, and the bottom divider measures the height alone");
        }
    }
}
