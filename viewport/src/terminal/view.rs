use std::cell::RefCell;

use alacritty_terminal::index::{Point as GridPoint, Side};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{self, TermMode};
use alacritty_terminal::vte::ansi::CursorShape;
use iced_graphics::text::Paragraph;
use iced_wgpu::core::alignment;
use iced_wgpu::core::font::{Style as FontStyle, Weight};
use iced_wgpu::core::layout::{self, Layout};
use iced_wgpu::core::renderer::{self, Quad, Renderer as _};
use iced_wgpu::core::text::{self, LineHeight, Paragraph as _, Renderer as _, Span, Text};
use iced_wgpu::core::widget::{tree, Tree, Widget};
use iced_wgpu::core::{
    mouse, window, Background, Border, Clipboard, Color, Element, Event, Font, Length, Pixels, Point, Rectangle,
    Shell, Size, Theme,
};

use super::colors;
use super::{Cells, Terminal};
use crate::fonts::CODE_FONT;
use crate::palette::{self, Palette};
use crate::text_widget::wheel_lines;

const INSET: f32 = 6.0;
const LINE_SPACING: f32 = 1.25;
const RULE: f32 = 1.0;
const CURSOR_BEAM: f32 = 2.0;

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalMessage {
    Resize(Cells, Size),
    Scroll(i32),
    Input(Vec<u8>),
    SelectFrom { row: usize, column: usize, side: Side },
    SelectTo { row: usize, column: usize, side: Side },
}

pub struct TerminalView<'a> {
    terminal: &'a Terminal,
    size: f32,
    focused: bool,
    top: f32,
}

impl<'a> TerminalView<'a> {
    pub fn new(terminal: &'a Terminal, size: f32, focused: bool, top: f32) -> TerminalView<'a> {
        TerminalView { terminal, size, focused, top }
    }

    fn grid_area(&self, bounds: Rectangle) -> Rectangle {
        Rectangle {
            x: bounds.x + INSET,
            y: bounds.y + self.top + INSET,
            width: (bounds.width - 2.0 * INSET).max(0.0),
            height: (bounds.height - self.top - 2.0 * INSET).max(0.0),
        }
    }
}

#[derive(Default)]
struct State {
    measured: Option<(f32, Size)>,
    selecting: bool,
    wheel_held: f32,
    paragraphs: RefCell<Vec<Paragraph>>,
}

fn cell_size(size: f32) -> Size {
    let sample = "0".repeat(32);
    let measured = Paragraph::with_text(Text {
        content: sample.as_str(),
        bounds: Size::INFINITE,
        size: Pixels(size),
        line_height: LineHeight::Relative(1.0),
        font: CODE_FONT,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    });
    Size::new(measured.min_bounds().width / 32.0, (size * LINE_SPACING).ceil())
}

fn cells_in(area: Rectangle, cell: Size) -> Cells {
    let fit = |room: f32, each: f32| (room / each).floor().clamp(1.0, f32::from(u16::MAX)) as u16;
    Cells { columns: fit(area.width, cell.width), lines: fit(area.height, cell.height) }
}

fn cell_at(area: Rectangle, cell: Size, cells: Cells, at: Point) -> (usize, usize, Side) {
    let x = ((at.x - area.x) / cell.width).max(0.0);
    let y = ((at.y - area.y) / cell.height).max(0.0);
    let column = (x.floor() as usize).min(usize::from(cells.columns).saturating_sub(1));
    let row = (y.floor() as usize).min(usize::from(cells.lines).saturating_sub(1));
    let side = match x.fract() < 0.5 {
        true => Side::Left,
        false => Side::Right,
    };
    (row, column, side)
}

#[derive(Clone, Copy, PartialEq)]
struct Ink {
    color: Color,
    bold: bool,
    italic: bool,
}

struct Screen {
    rows: Vec<Vec<Drawn>>,
    cursor: Option<(usize, usize, CursorShape)>,
}

struct Drawn {
    c: char,
    ink: Ink,
    background: Option<Color>,
    flags: Flags,
}

fn drawn_cell(p: &Palette, overrides: &Colors, cell: &term::cell::Cell, selected: bool) -> Drawn {
    let mut fg = colors::resolve(p, overrides, cell.fg);
    let mut bg = (!colors::is_background(cell.bg)).then(|| colors::resolve(p, overrides, cell.bg));
    if cell.flags.contains(Flags::INVERSE) {
        let swapped = bg.unwrap_or(p.base);
        bg = Some(fg);
        fg = swapped;
    }
    if cell.flags.contains(Flags::DIM) {
        fg = Color { a: fg.a * 0.66, ..fg };
    }
    if selected {
        bg = Some(p.surface2);
    }
    let c = match cell.flags.contains(Flags::HIDDEN) {
        true => ' ',
        false => cell.c,
    };
    let ink = Ink { color: fg, bold: cell.flags.contains(Flags::BOLD), italic: cell.flags.contains(Flags::ITALIC) };
    Drawn { c, ink, background: bg, flags: cell.flags }
}

fn font_of(ink: Ink) -> Font {
    Font {
        weight: if ink.bold { Weight::Bold } else { CODE_FONT.weight },
        style: if ink.italic { FontStyle::Italic } else { CODE_FONT.style },
        ..CODE_FONT
    }
}

fn quad(renderer: &mut iced_wgpu::Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(Quad { bounds, snap: true, ..Quad::default() }, Background::Color(color));
}

impl TerminalView<'_> {
    fn screen(&self, p: &Palette) -> Screen {
        let term = self.terminal.term.lock();
        let content = term.renderable_content();
        let cells = self.terminal.cells;
        let mut rows: Vec<Vec<Drawn>> = Vec::with_capacity(usize::from(cells.lines));
        let selection = content.selection;
        let offset = content.display_offset;
        let overrides = content.colors;
        let cursor = content.cursor;
        for indexed in content.display_iter {
            let Some(at) = term::point_to_viewport(offset, indexed.point) else { continue };
            while rows.len() <= at.line {
                rows.push(Vec::new());
            }
            let selected = selection.is_some_and(|range| range.contains(indexed.point));
            rows[at.line].push(drawn_cell(p, overrides, indexed.cell, selected));
        }
        let cursor = term::point_to_viewport(offset, cursor.point).map(|at: GridPoint<usize>| (at.line, at.column.0, cursor.shape));
        Screen { rows, cursor }
    }

    fn draw_row(
        &self,
        renderer: &mut iced_wgpu::Renderer,
        paragraphs: &mut Vec<Paragraph>,
        row: &[Drawn],
        origin: Point,
        cell: Size,
        clip: Rectangle,
    ) {
        let mut text = String::new();
        let mut runs: Vec<(std::ops::Range<usize>, Ink)> = Vec::new();
        for (column, drawn) in row.iter().enumerate() {
            let x = origin.x + column as f32 * cell.width;
            let wide = match drawn.flags.contains(Flags::WIDE_CHAR) {
                true => 2.0,
                false => 1.0,
            };
            if let Some(bg) = drawn.background {
                quad(renderer, Rectangle::new(Point::new(x, origin.y), Size::new(cell.width * wide, cell.height)), bg);
            }
            if drawn.flags.intersects(Flags::ALL_UNDERLINES) {
                quad(renderer, Rectangle::new(Point::new(x, origin.y + cell.height - RULE * 2.0), Size::new(cell.width * wide, RULE)), drawn.ink.color);
            }
            if drawn.flags.contains(Flags::STRIKEOUT) {
                quad(renderer, Rectangle::new(Point::new(x, origin.y + cell.height / 2.0), Size::new(cell.width * wide, RULE)), drawn.ink.color);
            }
            if drawn.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let start = text.len();
            text.push(drawn.c);
            match runs.last_mut() {
                Some((range, ink)) if *ink == drawn.ink => range.end = text.len(),
                _ => runs.push((start..text.len(), drawn.ink)),
            }
        }
        if text.trim().is_empty() {
            return;
        }
        let spans: Vec<Span<'_, (), Font>> =
            runs.iter().map(|(range, ink)| Span::new(&text[range.clone()]).color(ink.color).font(font_of(*ink))).collect();
        paragraphs.push(Paragraph::with_spans(Text {
            content: spans.as_slice(),
            bounds: Size::new(clip.width, cell.height),
            size: Pixels(self.size),
            line_height: LineHeight::Absolute(Pixels(cell.height)),
            font: CODE_FONT,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        }));
        let paragraph = paragraphs.last().expect("the row's paragraph was just pushed");
        renderer.fill_paragraph(paragraph, origin, palette::current().text, clip);
    }

    fn draw_cursor(&self, renderer: &mut iced_wgpu::Renderer, p: &Palette, at: Point, cell: Size, shape: CursorShape) {
        let color = p.rosewater;
        let block = Rectangle::new(at, cell);
        match (shape, self.focused) {
            (CursorShape::Hidden, _) => {}
            (CursorShape::Beam, _) => quad(renderer, Rectangle::new(at, Size::new(CURSOR_BEAM, cell.height)), color),
            (CursorShape::Underline, _) => {
                quad(renderer, Rectangle::new(Point::new(at.x, at.y + cell.height - CURSOR_BEAM), Size::new(cell.width, CURSOR_BEAM)), color)
            }
            (CursorShape::Block, true) => quad(renderer, block, color),
            (CursorShape::Block | CursorShape::HollowBlock, _) => renderer.fill_quad(
                Quad { bounds: block, border: Border { color, width: RULE, radius: 0.0.into() }, snap: true, ..Quad::default() },
                Background::Color(Color::TRANSPARENT),
            ),
        }
    }
}

impl Widget<TerminalMessage, Theme, iced_wgpu::Renderer> for TerminalView<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &iced_wgpu::Renderer, limits: &layout::Limits) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        if state.measured.is_none_or(|(size, _)| size != self.size) {
            state.measured = Some((self.size, cell_size(self.size)));
        }
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced_wgpu::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, TerminalMessage>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let Some((_, cell)) = state.measured else { return };
        let bounds = layout.bounds();
        let area = self.grid_area(bounds);
        let cells = self.terminal.cells;
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                let fits = cells_in(area, cell);
                if fits != cells {
                    shell.publish(TerminalMessage::Resize(fits, cell));
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(at) = cursor.position_over(bounds) {
                    let (row, column, side) = cell_at(area, cell, cells, at);
                    state.selecting = true;
                    shell.publish(TerminalMessage::SelectFrom { row, column, side });
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.selecting => {
                let (row, column, side) = cell_at(area, cell, cells, *position);
                shell.publish(TerminalMessage::SelectTo { row, column, side });
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => state.selecting = false,
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(bounds) => {
                state.wheel_held += wheel_lines(*delta);
                let whole = state.wheel_held.trunc();
                state.wheel_held -= whole;
                let lines = whole as i32;
                if lines == 0 {
                    return;
                }
                let mode = self.terminal.mode();
                let message = match mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                    true => {
                        let arrow: &[u8] = if lines < 0 { b"\x1bOA" } else { b"\x1bOB" };
                        TerminalMessage::Input(arrow.repeat(lines.unsigned_abs() as usize))
                    }
                    false => TerminalMessage::Scroll(-lines),
                };
                shell.publish(message);
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced_wgpu::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let Some((_, cell)) = state.measured else { return };
        let bounds = layout.bounds();
        let p = palette::current();
        quad(renderer, bounds, p.base);
        let Screen { mut rows, cursor } = self.screen(p);
        if let Some((row, column, CursorShape::Block)) = cursor
            && self.focused
            && let Some(under) = rows.get_mut(row).and_then(|r| r.get_mut(column))
        {
            under.ink.color = p.base;
        }
        let mut paragraphs = state.paragraphs.borrow_mut();
        paragraphs.clear();
        let area = self.grid_area(bounds);
        let top_left = area.position();
        let at = |row: usize, column: usize| Point::new(top_left.x + column as f32 * cell.width, top_left.y + row as f32 * cell.height);
        if let Some((row, column, shape)) = cursor
            && self.focused
            && shape == CursorShape::Block
        {
            self.draw_cursor(renderer, p, at(row, column), cell, shape);
        }
        for (i, row) in rows.iter().enumerate() {
            self.draw_row(renderer, &mut paragraphs, row, at(i, 0), cell, bounds);
        }
        if let Some((row, column, shape)) = cursor
            && !(self.focused && shape == CursorShape::Block)
        {
            self.draw_cursor(renderer, p, at(row, column), cell, shape);
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced_wgpu::Renderer,
    ) -> mouse::Interaction {
        match cursor.is_over(layout.bounds()) {
            true => mouse::Interaction::Text,
            false => mouse::Interaction::None,
        }
    }
}

impl<'a> From<TerminalView<'a>> for Element<'a, TerminalMessage, Theme, iced_wgpu::Renderer> {
    fn from(view: TerminalView<'a>) -> Self {
        Element::new(view)
    }
}
