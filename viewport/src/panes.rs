use acord_core::interp::Act;
use iced_wgpu::core::layout::{self, Layout as Placed};
use iced_wgpu::core::renderer::{self, Renderer as _};
use iced_wgpu::core::widget::{tree, Operation, Tree, Widget};
use iced_wgpu::core::{
    mouse, overlay, Background, Border, Clipboard, Color, Element, Event, Length, Padding, Point,
    Rectangle, Shell, Size, Theme, Vector,
};
use iced_widget::container;

use crate::editor::{EditorState, Message};
use crate::palette;
use crate::text_widget::Action;

const WINDOW_STEP: f32 = 80.0;
const FOCUS_BORDER: f32 = 1.0;
const CONTROL_TEXT: f32 = 12.0;
const RULE: f32 = 1.0;
const HANDLE: f32 = 6.0;
const CHOSEN_ALPHA: f32 = 0.3;
const LEAST_SHARE: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Share {
    Ratio(f32),
    Fixed(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    Checkbox { label: String, value: bool, act: String },
    Choice { label: Option<String>, options: Vec<String>, chosen: usize, act: String },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Axis {
    Rows,
    Columns,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    Pane(usize),
    Row { children: Vec<(Layout, Share)>, window: bool },
    Column(Vec<(Layout, Share)>),
    Controls(Vec<Control>),
    Label(String),
    Split { axis: Axis, fraction: f32, act: String, parts: Box<(Layout, Layout)> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Region {
    Pane(usize),
    Window(usize),
    Split(usize),
    Handle(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PaneEvent {
    Act { pane: usize, act: Act },
    Control { act: String, value: bool },
    Choice { act: String, chosen: usize },
    Split { act: String, fraction: f32 },
    Window { row: usize, steps: i32 },
}

#[derive(Debug, Clone)]
pub enum PaneMessage {
    Editor(usize, Message),
    Control(usize, bool),
    Choose(usize, usize),
}

pub(crate) struct Clip<'a, M> {
    pub(crate) content: Element<'a, M, Theme, iced_wgpu::Renderer>,
}

fn inside(cursor: mouse::Cursor, bounds: Rectangle) -> mouse::Cursor {
    match cursor.is_over(bounds) {
        true => cursor,
        false => mouse::Cursor::Unavailable,
    }
}

impl<M> Widget<M, Theme, iced_wgpu::Renderer> for Clip<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced_wgpu::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::stateless()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced_wgpu::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Placed<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        renderer.with_layer(bounds, |r| {
            self.content.as_widget().draw(&tree.children[0], r, theme, style, layout, inside(cursor, bounds), &bounds);
        });
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Placed<'_>,
        renderer: &iced_wgpu::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Placed<'_>,
        cursor: mouse::Cursor,
        renderer: &iced_wgpu::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            inside(cursor, bounds),
            renderer,
            clipboard,
            shell,
            &bounds,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Placed<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        renderer: &iced_wgpu::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, inside(cursor, bounds), &bounds, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Placed<'b>,
        renderer: &iced_wgpu::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, iced_wgpu::Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<Clip<'a, M>> for Element<'a, M, Theme, iced_wgpu::Renderer> {
    fn from(clip: Clip<'a, M>) -> Self {
        Element::new(clip)
    }
}

pub fn split(total: f32, shares: &[Share]) -> Vec<f32> {
    let fixed: f32 = shares.iter().map(|s| match s { Share::Fixed(px) => *px, Share::Ratio(_) => 0.0 }).sum();
    let ratios: f32 = shares.iter().map(|s| match s { Share::Ratio(r) => *r, Share::Fixed(_) => 0.0 }).sum();
    let left = (total - fixed).max(0.0);
    shares
        .iter()
        .map(|s| match s {
            Share::Fixed(px) => *px,
            Share::Ratio(r) if ratios > 0.0 => left * r / ratios,
            Share::Ratio(_) => 0.0,
        })
        .collect()
}

pub fn link_step(line: usize, held: &mut f32, lines: f32, last: usize) -> usize {
    *held += lines;
    let whole = held.trunc();
    *held -= whole;
    (line as f32 + whole).clamp(0.0, last as f32) as usize
}

pub fn window(len: usize, start: usize, width: usize) -> std::ops::Range<usize> {
    let width = width.min(len);
    let start = start.min(len - width);
    start..start + width
}

pub fn centred_on(len: usize, index: usize, width: usize) -> usize {
    index.saturating_sub(width / 2).min(len.saturating_sub(width.min(len)))
}

pub fn divide(total: f32, fraction: f32) -> (f32, f32) {
    let room = (total - HANDLE).max(0.0);
    let first = room * fraction;
    (first, room - first)
}

pub fn fraction_at(start: f32, total: f32, at: f32) -> f32 {
    let room = (total - HANDLE).max(1.0);
    ((at - start - HANDLE / 2.0) / room).clamp(LEAST_SHARE, 1.0 - LEAST_SHARE)
}

pub(crate) fn along(axis: Axis, rect: Rectangle) -> (f32, f32) {
    match axis {
        Axis::Rows => (rect.y, rect.height),
        Axis::Columns => (rect.x, rect.width),
    }
}

pub(crate) fn cut(axis: Axis, at: Rectangle, first: f32) -> (Rectangle, Rectangle, Rectangle) {
    match axis {
        Axis::Rows => (
            Rectangle { height: first, ..at },
            Rectangle { y: at.y + first, height: HANDLE, ..at },
            Rectangle { y: at.y + first + HANDLE, height: (at.height - first - HANDLE).max(0.0), ..at },
        ),
        Axis::Columns => (
            Rectangle { width: first, ..at },
            Rectangle { x: at.x + first, width: HANDLE, ..at },
            Rectangle { x: at.x + first + HANDLE, width: (at.width - first - HANDLE).max(0.0), ..at },
        ),
    }
}

#[derive(Default)]
struct Counted {
    windows: usize,
    splits: usize,
}

pub fn steps(accumulated: &mut f32, dx: f32) -> i32 {
    *accumulated += dx;
    let whole = (*accumulated / WINDOW_STEP).trunc();
    *accumulated -= whole * WINDOW_STEP;
    -(whole as i32)
}

impl Layout {
    fn names_panes_below(&self, count: usize) -> bool {
        match self {
            Layout::Pane(i) => *i < count,
            Layout::Row { children, .. } | Layout::Column(children) => children.iter().all(|(child, _)| child.names_panes_below(count)),
            Layout::Split { parts, .. } => parts.0.names_panes_below(count) && parts.1.names_panes_below(count),
            Layout::Controls(_) | Layout::Label(_) => true,
        }
    }

    pub fn rects(&self, bounds: Rectangle) -> Vec<(Region, Rectangle)> {
        let mut out = Vec::new();
        self.place(bounds, &mut out, &mut Counted::default());
        out
    }

    fn place(&self, at: Rectangle, out: &mut Vec<(Region, Rectangle)>, counted: &mut Counted) {
        match self {
            Layout::Pane(i) => out.push((Region::Pane(*i), at)),
            Layout::Controls(_) | Layout::Label(_) => {}
            Layout::Split { axis, fraction, parts, .. } => {
                let k = counted.splits;
                counted.splits += 1;
                out.push((Region::Split(k), at));
                let (first, _) = divide(along(*axis, at).1, *fraction);
                let (a, handle, b) = cut(*axis, at, first);
                out.push((Region::Handle(k), handle));
                parts.0.place(a, out, counted);
                parts.1.place(b, out, counted);
            }
            Layout::Row { children, window } => {
                if *window {
                    out.push((Region::Window(counted.windows), at));
                    counted.windows += 1;
                }
                let shares: Vec<Share> = children.iter().map(|(_, s)| *s).collect();
                let mut x = at.x;
                for ((child, _), w) in children.iter().zip(split(at.width, &shares)) {
                    child.place(Rectangle { x, y: at.y, width: w, height: at.height }, out, counted);
                    x += w;
                }
            }
            Layout::Column(children) => {
                let shares: Vec<Share> = children.iter().map(|(_, s)| *s).collect();
                let mut y = at.y;
                for ((child, _), h) in children.iter().zip(split(at.height, &shares)) {
                    child.place(Rectangle { x: at.x, y, width: at.width, height: h }, out, counted);
                    y += h;
                }
            }
        }
    }

    pub fn controls(&self) -> Vec<&Control> {
        match self {
            Layout::Controls(cs) => cs.iter().collect(),
            Layout::Pane(_) | Layout::Label(_) => Vec::new(),
            Layout::Split { parts, .. } => parts.0.controls().into_iter().chain(parts.1.controls()).collect(),
            Layout::Row { children, .. } | Layout::Column(children) => {
                children.iter().flat_map(|(c, _)| c.controls()).collect()
            }
        }
    }

    fn splits_mut(&mut self) -> Vec<(Axis, &mut f32, &String)> {
        match self {
            Layout::Pane(_) | Layout::Label(_) | Layout::Controls(_) => Vec::new(),
            Layout::Split { axis, fraction, act, parts } => {
                let mut out = vec![(*axis, fraction, &*act)];
                out.extend(parts.0.splits_mut());
                out.extend(parts.1.splits_mut());
                out
            }
            Layout::Row { children, .. } | Layout::Column(children) => {
                children.iter_mut().flat_map(|(c, _)| c.splits_mut()).collect()
            }
        }
    }

    pub fn controls_mut(&mut self) -> Vec<&mut Control> {
        match self {
            Layout::Controls(cs) => cs.iter_mut().collect(),
            Layout::Pane(_) | Layout::Label(_) => Vec::new(),
            Layout::Split { parts, .. } => {
                let (first, second) = &mut **parts;
                first.controls_mut().into_iter().chain(second.controls_mut()).collect()
            }
            Layout::Row { children, .. } | Layout::Column(children) => {
                children.iter_mut().flat_map(|(c, _)| c.controls_mut()).collect()
            }
        }
    }
}

pub struct Panes {
    pub editors: Vec<EditorState>,
    pub layout: Layout,
    pub focus: usize,
    link: Vec<usize>,
    linked_at: usize,
    link_held: f32,
    size: Size,
    sideways: f32,
    dragging: Option<(usize, Axis)>,
    events: Vec<PaneEvent>,
}

impl Panes {
    pub fn new(count: usize, layout: Layout) -> Self {
        assert!(layout.names_panes_below(count), "a layout names only the panes there are");
        let editors: Vec<EditorState> =
            (0..count).map(|i| EditorState::new().with_ids(&format!("pane{i}/"))).collect();
        Self {
            editors,
            layout,
            focus: 0,
            link: Vec::new(),
            linked_at: 0,
            link_held: 0.0,
            size: Size::ZERO,
            sideways: 0.0,
            dragging: None,
            events: Vec::new(),
        }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        assert!(layout.names_panes_below(self.editors.len()), "a layout names only the panes there are");
        self.layout = layout;
    }

    pub fn resize(&mut self, size: Size) {
        self.size = size;
        for (region, rect) in self.rects() {
            if let Region::Pane(i) = region
                && let Some(ed) = self.editors.get_mut(i)
            {
                ed.viewport_size = (rect.width, rect.height);
            }
        }
    }

    pub fn rects(&self) -> Vec<(Region, Rectangle)> {
        self.layout.rects(Rectangle::new(Point::ORIGIN, self.size))
    }

    pub fn pane_at(&self, p: Point) -> Option<usize> {
        self.rects().into_iter().find_map(|(region, rect)| match region {
            Region::Pane(i) if rect.contains(p) => Some(i),
            _ => None,
        })
    }

    pub fn window_at(&self, p: Point) -> Option<usize> {
        self.rects().into_iter().find_map(|(region, rect)| match region {
            Region::Window(k) if rect.contains(p) => Some(k),
            _ => None,
        })
    }

    pub fn origin_of(&self, pane: usize) -> Point {
        self.rects()
            .into_iter()
            .find_map(|(region, rect)| (region == Region::Pane(pane)).then_some(rect.position()))
            .unwrap_or(Point::ORIGIN)
    }

    pub fn focused(&self) -> &EditorState {
        &self.editors[self.focus]
    }

    pub fn focused_mut(&mut self) -> &mut EditorState {
        &mut self.editors[self.focus]
    }

    pub fn move_window(&mut self, row: usize, dx: f32) {
        let n = steps(&mut self.sideways, dx);
        if n != 0 {
            self.events.push(PaneEvent::Window { row, steps: n });
        }
    }

    pub fn is_linked(&self, pane: usize) -> bool {
        self.link.contains(&pane)
    }

    pub fn set_link(&mut self, panes: Vec<usize>) {
        assert!(panes.iter().all(|&p| p < self.editors.len()), "a link names only the panes there are");
        if self.link.is_empty() && !panes.is_empty() {
            let from = match panes.contains(&self.focus) {
                true => self.focus,
                false => panes[0],
            };
            self.linked_at = self.editors[from].scroll_line();
            self.link_held = 0.0;
        }
        for ed in &mut self.editors {
            ed.link_line = None;
        }
        self.link = panes;
        self.follow_link();
    }

    pub fn scroll_link(&mut self, lines: f32) {
        let last = self.link.iter().map(|p| self.editors[*p].last_line()).max().unwrap_or(0);
        self.linked_at = link_step(self.linked_at, &mut self.link_held, lines, last);
        self.follow_link();
    }

    fn follow_link(&mut self) {
        for p in &self.link {
            let ed = &mut self.editors[*p];
            ed.scroll_to_line(self.linked_at);
            ed.link_line = Some(self.linked_at);
        }
    }

    pub fn set_control(&mut self, act: &str, to: bool) {
        for control in self.layout.controls_mut() {
            if let Control::Checkbox { act: named, value, .. } = control
                && named == act
            {
                *value = to;
            }
        }
    }

    pub fn handle_at(&self, p: Point) -> Option<usize> {
        self.rects().into_iter().find_map(|(region, rect)| match region {
            Region::Handle(k) if rect.contains(p) => Some(k),
            _ => None,
        })
    }

    pub fn start_drag(&mut self, split: usize) {
        self.dragging = self.layout.splits_mut().get(split).map(|(axis, _, _)| (split, *axis));
    }

    pub fn end_drag(&mut self) {
        self.dragging = None;
    }

    pub fn dragging(&self) -> Option<Axis> {
        self.dragging.map(|(_, axis)| axis)
    }

    pub fn drag_to(&mut self, p: Point) {
        let Some((k, _)) = self.dragging else { return };
        let Some(whole) = self.rects().into_iter().find_map(|(region, rect)| (region == Region::Split(k)).then_some(rect))
        else {
            return;
        };
        let mut splits = self.layout.splits_mut();
        let Some((axis, fraction, act)) = splits.get_mut(k) else { return };
        let (start, total) = along(*axis, whole);
        let at = match axis {
            Axis::Rows => p.y,
            Axis::Columns => p.x,
        };
        **fraction = fraction_at(start, total, at);
        let event = PaneEvent::Split { act: act.to_string(), fraction: **fraction };
        self.events.push(event);
        self.resize(self.size);
    }

    pub fn update(&mut self, message: PaneMessage) {
        match message {
            PaneMessage::Editor(i, Message::BlockAction(_, Action::Scroll { lines })) if self.is_linked(i) => {
                self.scroll_link(lines as f32);
            }
            PaneMessage::Editor(i, m) => {
                if let Some(ed) = self.editors.get_mut(i) {
                    ed.update(m);
                }
            }
            PaneMessage::Control(k, value) => {
                if let Some(Control::Checkbox { act, .. }) = self.layout.controls().get(k) {
                    self.events.push(PaneEvent::Control { act: act.clone(), value });
                }
            }
            PaneMessage::Choose(k, chosen) => {
                if let Some(Control::Choice { act, .. }) = self.layout.controls().get(k) {
                    self.events.push(PaneEvent::Choice { act: act.clone(), chosen });
                }
            }
        }
    }

    pub fn settle(&mut self) {
        for (i, ed) in self.editors.iter_mut().enumerate() {
            ed.tick();
            for act in ed.take_acts() {
                self.events.push(PaneEvent::Act { pane: i, act });
            }
        }
        self.follow_link();
    }

    pub fn take_events(&mut self) -> Vec<PaneEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn view(&self) -> Element<'_, PaneMessage, Theme, iced_wgpu::Renderer> {
        let mut control = 0;
        self.build(&self.layout, Rectangle::new(Point::ORIGIN, self.size), &mut control)
    }

    fn build<'a>(
        &'a self,
        layout: &'a Layout,
        at: Rectangle,
        control: &mut usize,
    ) -> Element<'a, PaneMessage, Theme, iced_wgpu::Renderer> {
        match layout {
            Layout::Pane(i) => self.pane(*i, at),
            Layout::Controls(controls) => self.strip(controls, at, control),
            Layout::Label(text) => label(text, at),
            Layout::Split { axis, fraction, parts, .. } => {
                let (first, _) = divide(along(*axis, at).1, *fraction);
                let (a, handle_at, b) = cut(*axis, at, first);
                let items = vec![
                    self.build(&parts.0, a, control),
                    handle(*axis, handle_at),
                    self.build(&parts.1, b, control),
                ];
                match axis {
                    Axis::Rows => iced_widget::column(items).width(Length::Fixed(at.width)).height(Length::Fixed(at.height)).into(),
                    Axis::Columns => iced_widget::row(items).width(Length::Fixed(at.width)).height(Length::Fixed(at.height)).into(),
                }
            }
            Layout::Row { children, .. } => {
                let shares: Vec<Share> = children.iter().map(|(_, s)| *s).collect();
                let mut x = at.x;
                let mut items = Vec::new();
                for ((child, _), w) in children.iter().zip(split(at.width, &shares)) {
                    items.push(self.build(child, Rectangle { x, y: at.y, width: w, height: at.height }, control));
                    x += w;
                }
                iced_widget::row(items).width(Length::Fixed(at.width)).height(Length::Fixed(at.height)).into()
            }
            Layout::Column(children) => {
                let shares: Vec<Share> = children.iter().map(|(_, s)| *s).collect();
                let mut y = at.y;
                let mut items = Vec::new();
                for ((child, _), h) in children.iter().zip(split(at.height, &shares)) {
                    items.push(self.build(child, Rectangle { x: at.x, y, width: at.width, height: h }, control));
                    y += h;
                }
                iced_widget::column(items).width(Length::Fixed(at.width)).height(Length::Fixed(at.height)).into()
            }
        }
    }

    fn pane(&self, i: usize, at: Rectangle) -> Element<'_, PaneMessage, Theme, iced_wgpu::Renderer> {
        let focused = i == self.focus && self.editors.len() > 1;
        let body: Element<'_, PaneMessage, Theme, iced_wgpu::Renderer> = match self.editors.get(i) {
            Some(ed) => ed.view().map(move |m| PaneMessage::Editor(i, m)),
            None => iced_widget::text("").into(),
        };
        let framed = container(body)
            .width(Length::Fixed(at.width))
            .height(Length::Fixed(at.height))
            .clip(true)
            .style(move |_theme: &Theme| {
                let p = palette::current();
                container::Style {
                    border: Border {
                        color: if focused { p.teal } else { p.surface0 },
                        width: FOCUS_BORDER,
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                }
            });
        Clip { content: framed.into() }.into()
    }

    fn strip<'a>(
        &'a self,
        controls: &'a [Control],
        at: Rectangle,
        control: &mut usize,
    ) -> Element<'a, PaneMessage, Theme, iced_wgpu::Renderer> {
        let mut items: Vec<Element<'a, PaneMessage, Theme, iced_wgpu::Renderer>> = Vec::new();
        for c in controls {
            let k = *control;
            *control += 1;
            items.push(match c {
                Control::Checkbox { label, value, .. } => iced_widget::checkbox(*value)
                    .label(label.as_str())
                    .text_size(CONTROL_TEXT)
                    .size(CONTROL_TEXT + 2.0)
                    .on_toggle(move |v| PaneMessage::Control(k, v))
                    .into(),
                Control::Choice { label, options, chosen, .. } => choice(k, label.as_deref(), options, *chosen),
            });
        }
        container(iced_widget::row(items).spacing(16.0))
            .width(Length::Fixed(at.width))
            .height(Length::Fixed(at.height))
            .padding(Padding { top: 4.0, right: 10.0, bottom: 4.0, left: 10.0 })
            .style(|_theme: &Theme| {
                let p = palette::current();
                container::Style {
                    background: Some(Background::Color(p.mantle)),
                    text_color: Some(Color { a: 0.9, ..p.text }),
                    ..container::Style::default()
                }
            })
            .into()
    }
}

fn handle<'a>(axis: Axis, at: Rectangle) -> Element<'a, PaneMessage, Theme, iced_wgpu::Renderer> {
    divider(axis, Length::Fixed(at.width), Length::Fixed(at.height))
}

pub(crate) fn divider<'a, M: 'a + Clone>(axis: Axis, width: Length, height: Length) -> Element<'a, M, Theme, iced_wgpu::Renderer> {
    let bar = container(iced_widget::Space::new())
        .width(width)
        .height(height)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(palette::current().surface1)),
            ..container::Style::default()
        });
    iced_widget::mouse_area(bar)
        .interaction(match axis {
            Axis::Rows => mouse::Interaction::ResizingVertically,
            Axis::Columns => mouse::Interaction::ResizingHorizontally,
        })
        .into()
}

fn choice<'a>(k: usize, label: Option<&'a str>, options: &'a [String], chosen: usize) -> Element<'a, PaneMessage, Theme, iced_wgpu::Renderer> {
    let buttons: Vec<Element<'a, PaneMessage, Theme, iced_wgpu::Renderer>> = options
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let on = i == chosen;
            iced_widget::button(iced_widget::text(option.as_str()).size(CONTROL_TEXT))
                .padding(Padding { top: 1.0, right: 8.0, bottom: 1.0, left: 8.0 })
                .on_press(PaneMessage::Choose(k, i))
                .style(move |_theme: &Theme, status| {
                    let p = palette::current();
                    let fill = match (on, status) {
                        (true, _) => Color { a: CHOSEN_ALPHA, ..p.teal },
                        (false, iced_widget::button::Status::Hovered) => p.surface1,
                        (false, _) => p.surface0,
                    };
                    iced_widget::button::Style {
                        background: Some(Background::Color(fill)),
                        text_color: if on { p.text } else { p.subtext0 },
                        border: Border { color: if on { p.teal } else { p.surface1 }, width: 1.0, radius: 3.0.into() },
                        ..iced_widget::button::Style::default()
                    }
                })
                .into()
        })
        .collect();
    let buttons = iced_widget::row(buttons).spacing(2.0);
    match label {
        Some(label) => iced_widget::row![iced_widget::text(label).size(CONTROL_TEXT), buttons].spacing(6.0).align_y(iced_wgpu::core::alignment::Vertical::Center).into(),
        None => buttons.into(),
    }
}

fn label(text: &str, at: Rectangle) -> Element<'_, PaneMessage, Theme, iced_wgpu::Renderer> {
    let rule = container(iced_widget::text(""))
        .width(Length::Fill)
        .height(Length::Fixed(RULE))
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(palette::current().surface1)),
            ..container::Style::default()
        });
    let title = container(
        iced_widget::text(text)
            .size(CONTROL_TEXT)
            .wrapping(iced_wgpu::core::text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .clip(true)
    .padding(Padding { top: 0.0, right: 10.0, bottom: 0.0, left: 10.0 })
    .align_y(iced_wgpu::core::alignment::Vertical::Center)
    .style(|_theme: &Theme| {
        let p = palette::current();
        container::Style {
            background: Some(Background::Color(p.mantle)),
            text_color: Some(p.text),
            ..container::Style::default()
        }
    });
    let strip = iced_widget::column![rule, title]
        .width(Length::Fixed(at.width))
        .height(Length::Fixed(at.height));
    Clip { content: strip.into() }.into()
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

    fn workbench() -> Layout {
        Layout::Column(vec![
            (Layout::Pane(0), Share::Ratio(1.0)),
            (
                Layout::Controls(vec![Control::Checkbox {
                    label: "link".into(),
                    value: false,
                    act: "link".into(),
                }]),
                Share::Fixed(24.0),
            ),
            (
                Layout::Row {
                    children: vec![
                        (Layout::Pane(1), Share::Ratio(1.0)),
                        (Layout::Pane(2), Share::Ratio(1.0)),
                        (Layout::Pane(3), Share::Ratio(1.0)),
                    ],
                    window: true,
                },
                Share::Ratio(2.0),
            ),
        ])
    }

    fn refused(made: impl FnOnce() + std::panic::UnwindSafe) -> Option<String> {
        let failed = std::panic::catch_unwind(made).err()?;
        failed.downcast_ref::<&str>().map(|text| text.to_string()).or_else(|| failed.downcast_ref::<String>().cloned())
    }

    #[test]
    fn a_layout_or_a_link_naming_a_pane_past_the_count_is_refused_when_it_is_handed_over() {
        let made = [refused(|| drop(Panes::new(2, Layout::Pane(1)))), refused(|| drop(Panes::new(2, Layout::Pane(2))))];
        let linked = [refused(|| Panes::new(2, Layout::Pane(0)).set_link(vec![1])), refused(|| Panes::new(2, Layout::Pane(0)).set_link(vec![2]))];
        let past = Some("a layout names only the panes there are".to_string());
        assert_eq!((made, linked), ([None, past.clone()], [None, Some("a link names only the panes there are".to_string())]));
    }

    fn sized(layout: Layout) -> Panes {
        let mut panes = Panes::new(4, layout);
        panes.resize(Size::new(900.0, 624.0));
        panes
    }

    #[test]
    fn a_fixed_share_is_taken_first_and_ratios_divide_the_rest() {
        is(split(300.0, &[Share::Fixed(30.0), Share::Ratio(1.0), Share::Ratio(2.0)]), vec![30.0, 90.0, 180.0], "thirty fixed and two ratios in three hundred")
            .expect("the fixed thirty comes off the top and the two hundred and seventy left divide one to two");

        is(split(20.0, &[Share::Fixed(30.0), Share::Ratio(1.0)]), vec![30.0, 0.0], "thirty fixed in twenty")
            .expect("when the fixed share takes everything, a ratio gets nothing rather than a negative size");
    }

    mod from_a_fixed_share_is_taken_first_and_ratios_divide_the_rest {
        use super::*;

        #[test]
        fn every_pane_and_window_row_gets_its_rectangle() {
            let rects = sized(workbench()).rects();
            is(
                rects,
                vec![
                    (Region::Pane(0), Rectangle { x: 0.0, y: 0.0, width: 900.0, height: 200.0 }),
                    (Region::Window(0), Rectangle { x: 0.0, y: 224.0, width: 900.0, height: 400.0 }),
                    (Region::Pane(1), Rectangle { x: 0.0, y: 224.0, width: 300.0, height: 400.0 }),
                    (Region::Pane(2), Rectangle { x: 300.0, y: 224.0, width: 300.0, height: 400.0 }),
                    (Region::Pane(3), Rectangle { x: 600.0, y: 224.0, width: 300.0, height: 400.0 }),
                ],
                "the workbench at 900 by 624",
            )
            .expect("the strip takes its 24, the tree and the row divide 600 one to two, and the row splits in thirds");

            let mut single = workbench();
            if let Layout::Column(children) = &mut single {
                children[2].0 = Layout::Row { children: vec![(Layout::Pane(2), Share::Ratio(1.0))], window: true };
            }
            is(
                sized(single).rects()[2],
                (Region::Pane(2), Rectangle { x: 0.0, y: 224.0, width: 900.0, height: 400.0 }),
                "the same row holding one pane",
            )
            .expect("a row of one gives it the whole width, which is single mode");
        }

        mod from_every_pane_and_window_row_gets_its_rectangle {
            use super::*;

            #[test]
            fn a_point_names_the_pane_under_it_and_the_window_row_it_sits_in() {
                let panes = sized(workbench());
                let in_middle = Point::new(450.0, 400.0);
                is((panes.pane_at(in_middle), panes.window_at(in_middle)), (Some(2), Some(0)), "a point in the middle document")
                    .expect("the middle pane is under it, and it sits in the window row");

                let in_tree = Point::new(450.0, 100.0);
                is((panes.pane_at(in_tree), panes.window_at(in_tree)), (Some(0), None), "a point in the tree pane")
                    .expect("the tree pane is under it, and no window row claims it, so a sideways wheel there scrolls");
            }
        }
    }

    #[test]
    fn a_pane_only_sees_the_pointer_while_the_pointer_is_over_it() {
        let pane = Rectangle { x: 0.0, y: 0.0, width: 900.0, height: 200.0 };
        let over = mouse::Cursor::Available(Point::new(450.0, 100.0));
        is(inside(over, pane), over, "the pointer over the tree pane")
            .expect("a pointer over the pane reaches what is in it");

        let below = mouse::Cursor::Available(Point::new(450.0, 400.0));
        is(inside(below, pane), mouse::Cursor::Unavailable, "the pointer over a document below it")
            .expect("rows drawn past the pane's edge never see a pointer that is over a different pane");
    }

    #[test]
    fn the_link_moves_by_whole_lines_and_stops_at_the_longest_document() {
        let mut held = 0.0;
        is((link_step(3, &mut held, 2.5, 40), held), (5, 0.5), "two and a half lines down from line three")
            .expect("the link moves two whole lines and keeps the half for the next turn of the wheel");

        let mut held = 0.0;
        is((link_step(38, &mut held, 6.0, 40), held), (40, 0.0), "six lines down from line thirty-eight of forty")
            .expect("the link stops at the last line of the longest document rather than running past it");

        let mut held = 0.0;
        is(link_step(2, &mut held, -5.0, 40), 0, "five lines up from line two")
            .expect("the link stops at the first line rather than wrapping or going negative");
    }

    #[test]
    fn a_window_stops_at_the_ends_and_fills_when_there_is_less_than_its_width() {
        is(window(10, 9, 3), 7..10, "a window of three asked to start at nine of ten")
            .expect("it stops against the end rather than running past it or wrapping round");

        is(window(10, 4, 3), 4..7, "the same window asked to start at four")
            .expect("away from the ends it starts where it was asked");

        is(window(2, 0, 3), 0..2, "a window of three over two documents")
            .expect("with fewer documents than its width it covers them all, so the width is a maximum");
    }

    mod from_a_window_stops_at_the_ends_and_fills_when_there_is_less_than_its_width {
        use super::*;

        #[test]
        fn centring_on_a_document_puts_its_neighbours_either_side() {
            is(window(10, centred_on(10, 5, 3), 3), 4..7, "centred on the sixth of ten")
                .expect("the chosen document sits in the middle with one neighbour each side");

            is(window(10, centred_on(10, 0, 3), 3), 0..3, "centred on the first of ten")
                .expect("at the start there is no neighbour before it, so the window stops and it sits at the left");
        }
    }

    #[test]
    fn a_sideways_wheel_steps_the_window_once_per_step_and_keeps_the_rest() {
        let mut held = 0.0;
        is((steps(&mut held, -170.0), held), (2, -10.0), "a swipe of 170 toward the next document")
            .expect("two whole steps move the window on by two, and the ten left over waits for the next swipe");

        let mut held = 0.0;
        is((steps(&mut held, -79.0), held), (0, -79.0), "a swipe just short of one step")
            .expect("less than a step moves nothing and is kept rather than lost");
    }

    fn split_workbench(fraction: f32) -> Layout {
        Layout::Split {
            axis: Axis::Rows,
            fraction,
            act: "stacked".into(),
            parts: Box::new((Layout::Pane(0), Layout::Pane(1))),
        }
    }

    #[test]
    fn a_divider_gives_the_first_part_its_fraction_of_what_the_divider_leaves() {
        is(divide(606.0, 0.25), (150.0, 450.0), "a quarter of 606 with a six-pixel divider")
            .expect("the divider takes its six pixels and the first part gets a quarter of the six hundred left");

        let mut panes = Panes::new(2, split_workbench(0.25));
        panes.resize(Size::new(900.0, 606.0));
        is(
            panes.rects(),
            vec![
                (Region::Split(0), Rectangle { x: 0.0, y: 0.0, width: 900.0, height: 606.0 }),
                (Region::Handle(0), Rectangle { x: 0.0, y: 150.0, width: 900.0, height: HANDLE }),
                (Region::Pane(0), Rectangle { x: 0.0, y: 0.0, width: 900.0, height: 150.0 }),
                (Region::Pane(1), Rectangle { x: 0.0, y: 156.0, width: 900.0, height: 450.0 }),
            ],
            "the same split laid out in a window",
        )
        .expect("the tree gets the quarter, the divider sits under it, and the documents get the rest");
    }

    mod from_a_divider_gives_the_first_part_its_fraction_of_what_the_divider_leaves {
        use super::*;

        #[test]
        fn dragging_the_divider_moves_it_to_the_pointer_and_stops_short_of_the_edges() {
            let mut panes = Panes::new(2, split_workbench(0.25));
            panes.resize(Size::new(900.0, 606.0));
            panes.start_drag(0);
            panes.drag_to(Point::new(450.0, 303.0));
            is(
                (panes.take_events(), panes.rects()[3].1.y),
                (vec![PaneEvent::Split { act: "stacked".into(), fraction: 0.5 }], 306.0),
                "the divider dragged to the middle of the window",
            )
            .expect("half the room goes to each part, and the host hears the fraction it should keep");

            panes.drag_to(Point::new(450.0, 2.0));
            is(panes.take_events(), vec![PaneEvent::Split { act: "stacked".into(), fraction: LEAST_SHARE }], "the divider dragged to the top edge")
                .expect("neither part can be dragged shut, so the tree keeps a tenth");

            panes.end_drag();
            panes.drag_to(Point::new(450.0, 400.0));
            is(panes.take_events(), Vec::new(), "the pointer moving after the drag ended")
                .expect("once the button is up the divider stays where it was left");
        }
    }

    #[test]
    fn a_ticked_control_reports_the_change_and_leaves_the_value_to_its_host() {
        let mut panes = sized(workbench());
        panes.update(PaneMessage::Control(0, true));
        let Control::Checkbox { value, .. } = panes.layout.controls()[0].clone() else {
            panic!("the workbench's first control is the link box")
        };
        is((panes.take_events(), value), (vec![PaneEvent::Control { act: "link".into(), value: true }], false), "a tick on the link box")
            .expect("the tick is reported with the value asked for, and the box still draws unticked");

        panes.set_control("link", true);
        let Control::Checkbox { value, .. } = panes.layout.controls()[0].clone() else {
            panic!("the workbench's first control is the link box")
        };
        is(value, true, "after the host sets it").expect("the host setting the value is what ticks the box");
    }
}
