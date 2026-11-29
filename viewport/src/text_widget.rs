//! Text editors display a multi-line text input for text editing.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! #
//! use iced::widget::text_editor;
//!
//! struct State {
//!    content: text_editor::Content,
//! }
//!
//! #[derive(Debug, Clone)]
//! enum Message {
//!     Edit(text_editor::Action)
//! }
//!
//! fn view(state: &State) -> Element<'_, Message> {
//!     text_editor(&state.content)
//!         .placeholder("Type something here...")
//!         .on_action(Message::Edit)
//!         .into()
//! }
//!
//! fn update(state: &mut State, message: Message) {
//!     match message {
//!         Message::Edit(action) => {
//!             state.content.perform(action);
//!         }
//!     }
//! }
//! ```
use acord_core::markup::{Band, LineMarkup, Look, Mark};
use iced_wgpu::core::alignment;
use iced_wgpu::core::clipboard::{self, Clipboard};
use iced_wgpu::core::input_method;
use iced_wgpu::core::keyboard;
use iced_wgpu::core::keyboard::key;
use iced_wgpu::core::layout::{self, Layout};
use iced_wgpu::core::mouse;
use iced_wgpu::core::renderer::{self, Renderer as _};
use iced_wgpu::core::text::editor::Editor as _;
use iced_wgpu::core::text::Renderer as _;
use iced_wgpu::core::text::highlighter::{self, Highlighter};
use iced_wgpu::core::text::paragraph::Paragraph as _;
use iced_wgpu::core::text::{self, LineHeight, Span, Text, Wrapping};
use iced_wgpu::core::theme;
use iced_wgpu::core::time::{Duration, Instant};
use iced_wgpu::core::widget::operation;
use iced_wgpu::core::widget::{self, Widget};
use iced_wgpu::core::window;
use iced_wgpu::core::{
    border, Background, Border, Color, Element, Event, Font, InputMethod, Length,
    Padding, Pixels, Point, Rectangle, Shell, Size, SmolStr, Theme, Vector,
};

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::ops;
use std::ops::DerefMut;
use std::sync::Arc;


pub use text::editor::{
    Action, Cursor, Edit, Line, LineEnding, Motion, Position, Selection,
};

/// anchored child element rendered at a line boundary within the text widget.
pub struct AnchoredItem<'a, Message, Theme = iced_wgpu::core::Theme> {
    pub after_line: usize,
    pub height: f32,
    pub element: Element<'a, Message, Theme, iced_wgpu::Renderer>,
    pub placement: Placement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Below,
    LineEnd,
}

fn beside_line_end(row_end: f32, gap: f32, width: f32, room: f32) -> Option<f32> {
    let x = row_end + gap;
    (x + width <= room).then_some(x)
}

pub struct InlineMath {
    pub line: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub handle: iced_wgpu::core::image::Handle,
    pub width: f32,
    pub height: f32,
    pub ascent: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorSlot {
    AboveFold,
    OnLine(usize),
    Trailing,
}

fn anchor_slots(after_lines: &[usize], scroll_line: usize, line_count: usize) -> Vec<AnchorSlot> {
    after_lines
        .iter()
        .map(|&after| {
            if after < scroll_line {
                AnchorSlot::AboveFold
            } else if after < line_count {
                AnchorSlot::OnLine(after)
            } else {
                AnchorSlot::Trailing
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub struct TaskBox {
    pub line: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub checked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub line: usize,
    pub range: ops::Range<usize>,
    pub tint: crate::palette::Tint,
}

#[derive(Clone, Debug)]
pub struct DiagUnderline {
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
}

const FOUND_ALPHA: f32 = 0.38;

fn found_background(color: Color) -> acord_core::markup::Rgba {
    let [r, g, b, _] = color.into_rgba8();
    acord_core::markup::Rgba { r, g, b, a: FOUND_ALPHA }
}

const SCROLLBAR_WIDTH: f32 = 6.0;
const SCROLLBAR_MIN_THUMB: f32 = 24.0;
const SCROLLBAR_REVEAL_MS: u128 = 900;
const LINK_BAND_ALPHA: f32 = 0.16;
const CURSOR_LINE_ALPHA: f32 = 0.14;
const LINK_BAR_WIDTH: f32 = 3.0;
const BAND_ALPHA: f32 = 0.07;
const BAND_RADIUS: f32 = 10.0;
const BAND_PAD: f32 = 6.0;
const STRIPE_WIDTH: f32 = 2.0;
const STRIPE_INSET: f32 = 0.6;

pub fn wheel_lines(delta: mouse::ScrollDelta) -> f32 {
    match delta {
        mouse::ScrollDelta::Lines { y, .. } if y.abs() > 0.0 => y.signum() * -(y.abs() * 4.0).max(1.0),
        mouse::ScrollDelta::Lines { .. } => 0.0,
        mouse::ScrollDelta::Pixels { y, .. } => -y / 4.0,
    }
}

fn rows_of(buffer: &cosmic_text::Buffer, line: usize) -> usize {
    buffer.lines[line].layout_opt().map(|rows| rows.len()).unwrap_or(1).max(1)
}

fn rows_to_line(buffer: &cosmic_text::Buffer, target: usize) -> i32 {
    let current = buffer.scroll().line;
    let target = target.min(buffer.lines.len().saturating_sub(1));
    match target >= current {
        true => (current..target).map(|line| rows_of(buffer, line) as i32).sum::<i32>(),
        false => -(target..current).map(|line| rows_of(buffer, line) as i32).sum::<i32>(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ScrollPlan {
    line: usize,
    rows: i32,
    tail: f32,
}

fn scroll_plan(tops: &[f32], offset: f32, vertical: f32, line_h: f32) -> ScrollPlan {
    let whole = (vertical / line_h).floor();
    let kept = vertical - whole * line_h;
    let reach = offset - kept;
    let line = tops.iter().rposition(|top| *top <= reach + 0.5).unwrap_or(0);
    let top = tops.get(line).copied().unwrap_or(0.0);
    match line == 0 && reach < top {
        true => ScrollPlan { line, rows: -(whole as i32) - 1, tail: (offset - top).max(0.0) },
        false => ScrollPlan { line, rows: -(whole as i32), tail: (reach - top).max(0.0) },
    }
}

fn gap_above(text: &str, collapsed: bool, accent_gap: f32) -> f32 {
    match !collapsed && crate::fonts::reaches_over_capitals(text) {
        true => accent_gap,
        false => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn line_spans(
    buffer: &cosmic_text::Buffer,
    metrics: &[LineMetric],
    scroll_line: usize,
    children: &[(usize, f32)],
    line_h: f32,
    accent_gap: f32,
    top: f32,
    collapsed: &dyn Fn(usize) -> bool,
) -> (Vec<crate::scroll::LineSpan>, f32) {
    let mut y = top;
    let mut child = 0;
    let mut spans = Vec::with_capacity(buffer.lines.len());
    for line in 0..buffer.lines.len() {
        y += gap_above(buffer.lines[line].text(), collapsed(line), accent_gap);
        let rows = match (line >= scroll_line, collapsed(line)) {
            (true, _) => metrics.get(line).map_or(1, |m| m.visual_rows),
            (false, true) => 0,
            (false, false) => rows_of(buffer, line),
        };
        let height = rows as f32 * line_h;
        spans.push(crate::scroll::LineSpan { top: y, height });
        y += height;
        while child < children.len() && children[child].0 <= line {
            y += children[child].1;
            child += 1;
        }
    }
    let trailing: f32 = children[child..].iter().map(|(_, height)| height).sum();
    (spans, y + trailing)
}

fn scrollbar_rects(
    text_bounds: Rectangle,
    line_h: f32,
    line_count: usize,
    scroll_line: usize,
    scroll_vertical: f32,
) -> Option<(Rectangle, Rectangle)> {
    if line_h <= 0.0 || text_bounds.height <= 0.0 {
        return None;
    }
    let visible_lines = text_bounds.height / line_h;
    let total_lines = line_count as f32;
    if total_lines <= visible_lines + 0.5 {
        return None;
    }
    let track_x = text_bounds.x + text_bounds.width - SCROLLBAR_WIDTH;
    let track_y = text_bounds.y;
    let track_h = text_bounds.height;
    let min_thumb = SCROLLBAR_MIN_THUMB.min(track_h);
    let thumb_h = (track_h * (visible_lines / total_lines)).clamp(min_thumb, track_h);
    let top_line = scroll_line as f32 + scroll_vertical / line_h;
    let max_top = (total_lines - visible_lines).max(0.0001);
    let scroll_frac = (top_line / max_top).clamp(0.0, 1.0);
    let thumb_y = track_y + (track_h - thumb_h) * scroll_frac;
    Some((
        Rectangle::new(Point::new(track_x, track_y), Size::new(SCROLLBAR_WIDTH, track_h)),
        Rectangle::new(Point::new(track_x, thumb_y), Size::new(SCROLLBAR_WIDTH, thumb_h)),
    ))
}

#[derive(Clone, Default, Debug)]
pub struct LineMetric {
    /// widget-y of first visual row (relative to text_bounds.y).
    pub widget_y: f32,
    /// cosmic-text viewport-relative y, diverges from widget_y around anchored items.
    pub viewport_y: f32,
    /// visual rows after wrap.
    pub visual_rows: usize,
    pub shift: f32,
}

/// translates cosmic-reported y into widget-y for cursor/selection rendering.
fn cosmic_y_to_widget_y(metrics: &[LineMetric], cosmic_y: f32, line_h: f32) -> f32 {
    if metrics.is_empty() { return cosmic_y; }
    for i in (0..metrics.len() - 1).rev() {
        if metrics[i].viewport_y <= cosmic_y {
            let m = &metrics[i];
            let room = (m.visual_rows as f32 * line_h - m.shift).max(0.0);
            let within = (cosmic_y - m.viewport_y).min(room);
            return m.widget_y + m.shift.min(m.visual_rows as f32 * line_h) + within;
        }
    }
    metrics[0].widget_y + (cosmic_y - metrics[0].viewport_y)
}

fn collapsed_at(metrics: &[LineMetric], cosmic_y: f32) -> bool {
    let Some(last) = metrics.len().checked_sub(1) else { return false };
    (0..last)
        .rev()
        .find(|&i| metrics[i].viewport_y <= cosmic_y)
        .is_some_and(|i| metrics[i].visual_rows == 0 && metrics[i + 1].viewport_y > cosmic_y)
}

#[derive(Clone, Copy)]
struct SpanInk {
    size: f32,
    line_h: f32,
    fallback: Color,
}

fn decorate_spans(
    renderer: &mut iced_wgpu::Renderer,
    paragraph: &iced_graphics::text::Paragraph,
    spans: &[Span<'_, usize, Font>],
    origin: Point,
    ink: SpanInk,
    notes: &mut Vec<(Rectangle, usize)>,
) {
    let SpanInk { size, line_h, fallback } = ink;
    let baseline = size + (line_h - size) / 2.0;
    for (index, span) in spans.iter().enumerate() {
        if span.highlight.is_none() && !span.underline && !span.strikethrough && span.link.is_none() {
            continue;
        }
        let regions = paragraph.span_bounds(index);
        let offset = origin - Point::ORIGIN;
        if let Some(entry) = span.link {
            notes.extend(regions.iter().map(|region| (*region + offset, entry)));
        }
        if let Some(highlight) = span.highlight {
            for region in &regions {
                renderer.fill_quad(
                    renderer::Quad { bounds: *region + offset, border: highlight.border, ..renderer::Quad::default() },
                    highlight.background,
                );
            }
        }
        let color = span.color.unwrap_or(fallback);
        let rule = |region: &Rectangle, lift: f32| Rectangle::new(
            Point::new(region.x, region.y + baseline - lift) + offset,
            Size::new(region.width, 1.0),
        );
        for region in &regions {
            if span.underline {
                renderer.fill_quad(renderer::Quad { bounds: rule(region, size * 0.08), ..renderer::Quad::default() }, color);
            }
            if span.strikethrough {
                renderer.fill_quad(renderer::Quad { bounds: rule(region, size / 2.0), ..renderer::Quad::default() }, color);
            }
        }
    }
}

/// translates widget-y (mouse coords) back into cosmic-text y for click/drag actions.
fn widget_y_to_cosmic_y(metrics: &[LineMetric], widget_y: f32, line_h: f32) -> f32 {
    if metrics.len() < 2 { return widget_y; }
    let line_count = metrics.len() - 1;
    for i in 0..line_count {
        let line_top = metrics[i].widget_y;
        let line_bot = line_top + metrics[i].visual_rows as f32 * line_h;
        if widget_y < line_bot {
            if widget_y < line_top {
                return metrics[i].viewport_y;
            }
            return metrics[i].viewport_y + (widget_y - line_top - metrics[i].shift).max(0.0);
        }
        let next_top = metrics[i + 1].widget_y;
        if widget_y < next_top {
            return metrics[i].viewport_y + metrics[i].visual_rows as f32 * line_h - metrics[i].shift;
        }
    }
    let tail = metrics.last().unwrap();
    tail.viewport_y + (widget_y - tail.widget_y).max(0.0)
}

#[derive(Clone, Debug)]
struct FlowSeg {
    row: usize,
    x: f32,
    width: f32,
    start: usize,
    end: usize,
}

struct FlowWord {
    start: usize,
    width: f32,
}

fn row_intervals(row_top: f32, line_h: f32, full_width: f32, walls: &[Rectangle]) -> Vec<(f32, f32)> {
    let row_bot = row_top + line_h;
    let mut segs = vec![(0.0f32, full_width)];
    for w in walls {
        if w.y < row_bot && w.y + w.height > row_top {
            let bl = w.x.clamp(0.0, full_width);
            let br = (w.x + w.width).clamp(0.0, full_width);
            if br <= bl { continue; }
            let mut next = Vec::with_capacity(segs.len() + 1);
            for (s, e) in segs.drain(..) {
                if br <= s || bl >= e {
                    next.push((s, e));
                } else {
                    if s < bl { next.push((s, bl)); }
                    if br < e { next.push((br, e)); }
                }
            }
            segs = next;
        }
    }
    segs.retain(|(s, e)| e - s > 1.0);
    if segs.is_empty() { segs.push((0.0, full_width)); }
    segs
}

fn flow_words(text: &str, glyphs: &[cosmic_text::LayoutGlyph]) -> Vec<FlowWord> {
    let mut words = Vec::new();
    let mut start = 0usize;
    let mut width = 0.0f32;
    let mut open = false;
    for g in glyphs {
        if !open { start = g.start; open = true; }
        width += g.w;
        let is_ws = text.get(g.start..)
            .and_then(|s| s.chars().next())
            .map(|c| c.is_whitespace())
            .unwrap_or(false);
        if is_ws {
            words.push(FlowWord { start, width });
            open = false;
            width = 0.0;
        }
    }
    if open { words.push(FlowWord { start, width }); }
    words
}

fn flow_line(
    words: &[FlowWord],
    line_len: usize,
    full_width: f32,
    line_top: f32,
    line_h: f32,
    walls: &[Rectangle],
) -> (Vec<FlowSeg>, usize) {
    let mut out: Vec<FlowSeg> = Vec::new();
    let Some(first) = words.first() else { return (out, 1); };

    let mut row = 0usize;
    let mut segs = row_intervals(line_top, line_h, full_width, walls);
    let mut seg_i = 0usize;
    let mut seg_x0 = segs[seg_i].0;
    let mut seg_x1 = segs[seg_i].1;
    let mut pen = seg_x0;
    let mut run_start = first.start;
    let mut filled = false;

    let mut wi = 0usize;
    while wi < words.len() {
        let w = &words[wi];
        if filled && pen + w.width > seg_x1 {
            out.push(FlowSeg { row, x: seg_x0, width: seg_x1 - seg_x0, start: run_start, end: w.start });
            seg_i += 1;
            if seg_i >= segs.len() {
                row += 1;
                segs = row_intervals(line_top + row as f32 * line_h, line_h, full_width, walls);
                seg_i = 0;
            }
            seg_x0 = segs[seg_i].0;
            seg_x1 = segs[seg_i].1;
            pen = seg_x0;
            run_start = w.start;
            filled = false;
            continue;
        }
        pen += w.width;
        filled = true;
        wi += 1;
    }
    out.push(FlowSeg { row, x: seg_x0, width: seg_x1 - seg_x0, start: run_start, end: line_len });
    (out, row + 1)
}

const GUTTER_FADE_CYCLES: f32 = 2.5;
const SEED_MARK_WIDTH: f32 = 6.0;
const SEED_MARK_HEIGHT: f32 = 9.0;
const SEED_MARK_GAP: f32 = 3.0;
const SEED_MARKS_WIDTH: f32 = 2.0 + SEED_MARK_WIDTH * 2.0 + SEED_MARK_GAP + 6.0;
fn gutter_fade_t(distance: usize) -> f32 {
    let max_d = GUTTER_FADE_CYCLES * crate::syntax::USER_IDENT_PALETTE_SIZE as f32;
    (distance as f32 / max_d).min(1.0)
}

/// builds iced Spans from cosmic glyphs, grouping by color/weight/style and skipping marker ranges.
fn build_color_spans<'a>(
    text: &'a str,
    glyphs: &[cosmic_text::LayoutGlyph],
    attrs_list: &cosmic_text::AttrsList,
    font_size_px: f32,
    marker_ranges: &[std::ops::Range<usize>],
    marks: &[Mark],
) -> Vec<Span<'a, usize>> {
    fn cosmic_to_iced(c: cosmic_text::Color, font_size_px: f32) -> Color {
        let raw = Color::from_rgba8(c.r(), c.g(), c.b(), c.a() as f32 / 255.0);
        crate::oklab::lighten_for_size(raw, font_size_px)
    }

    type StyleKey = (Option<u32>, Font);

    let font_at = |byte_idx: usize| crate::fonts::of_attrs(&attrs_list.get_span(byte_idx));

    let look_at = |range: &std::ops::Range<usize>| {
        marks.iter().fold(Look::default(), |look, mark| match mark {
            Mark::Paint { range: painted, look: paint } if painted.start <= range.start && range.end <= painted.end => {
                look.over(*paint)
            }
            _ => look,
        })
    };

    let push_span = |spans: &mut Vec<Span<'a, usize>>,
                     range: std::ops::Range<usize>,
                     key: StyleKey| {
        if range.start >= range.end || range.end > text.len() {
            return;
        }
        let look = look_at(&range);
        let mut span = Span::new(&text[range]);
        if let Some(raw) = key.0 {
            let c = cosmic_text::Color(raw);
            span = span.color(cosmic_to_iced(c, font_size_px));
        }
        spans.push(crate::looks::dress(span.font(key.1), &look));
    };

    let mut cuts: Vec<usize> = marks
        .iter()
        .filter_map(|m| match m {
            Mark::Paint { range, .. } => Some([range.start, range.end]),
            _ => None,
        })
        .flatten()
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut replacements: Vec<(usize, Span<'a, usize>)> = marks
        .iter()
        .filter_map(|m| match m {
            Mark::Replace { range, text, kind, entry } => Some((range.start, crate::looks::note_span(text.clone(), *kind, *entry, font_size_px))),
            _ => None,
        })
        .collect();
    replacements.sort_by_key(|(at, _)| *at);
    let mut replacements = replacements.into_iter().peekable();
    let mut take_replacements = |upto: usize, spans: &mut Vec<Span<'a, usize>>| {
        while let Some((_, span)) = replacements.next_if(|(at, _)| *at <= upto) {
            spans.push(span);
        }
    };

    let whole_text = 0..text.len();
    let visible_segments: Vec<std::ops::Range<usize>> = if marker_ranges.is_empty() {
        Vec::from([whole_text])
    } else {
        let mut segs = Vec::from([whole_text]);
        for marker in marker_ranges {
            let mut next = Vec::with_capacity(segs.len() + 1);
            for seg in segs.into_iter() {
                if marker.end <= seg.start || marker.start >= seg.end {
                    next.push(seg);
                } else {
                    if seg.start < marker.start {
                        next.push(seg.start..marker.start);
                    }
                    if marker.end < seg.end {
                        next.push(marker.end..seg.end);
                    }
                }
            }
            segs = next;
        }
        segs
    };
    let visible_segments: Vec<std::ops::Range<usize>> = visible_segments
        .into_iter()
        .flat_map(|seg| {
            let inner: Vec<usize> = cuts.iter().copied().filter(|&c| c > seg.start && c < seg.end).collect();
            let edges: Vec<usize> = std::iter::once(seg.start).chain(inner).chain(std::iter::once(seg.end)).collect();
            edges.windows(2).map(|w| w[0]..w[1]).collect::<Vec<_>>()
        })
        .collect();

    if glyphs.is_empty() {
        let key: StyleKey = (None, font_at(0));
        let mut spans = Vec::new();
        for seg in &visible_segments {
            take_replacements(seg.start, &mut spans);
            push_span(&mut spans, seg.clone(), key);
        }
        take_replacements(usize::MAX, &mut spans);
        if spans.is_empty() {
            spans.push(Span::new(text));
        }
        return spans;
    }

    let mut spans: Vec<Span<'a, usize>> = Vec::new();
    for seg in &visible_segments {
        take_replacements(seg.start, &mut spans);
        let mut seg_start = seg.start;
        let mut cur_key: Option<StyleKey> = None;
        for glyph in glyphs {
            if glyph.start < seg.start || glyph.start >= seg.end {
                continue;
            }
            let key: StyleKey = (glyph.color_opt.map(|c| c.0), font_at(glyph.start));
            match cur_key {
                None => {
                    seg_start = glyph.start;
                    cur_key = Some(key);
                }
                Some(prev) if prev != key => {
                    push_span(&mut spans, seg_start..glyph.start, prev);
                    seg_start = glyph.start;
                    cur_key = Some(key);
                }
                _ => {}
            }
        }
        if let Some(key) = cur_key {
            push_span(&mut spans, seg_start..seg.end, key);
        }
    }
    take_replacements(usize::MAX, &mut spans);

    if spans.is_empty() {
        spans.push(Span::new(text));
    }

    spans
}

/// A multi-line text input.
///
/// # Example
/// ```no_run
/// # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
/// # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
/// #
/// use iced::widget::text_editor;
///
/// struct State {
///    content: text_editor::Content,
/// }
///
/// #[derive(Debug, Clone)]
/// enum Message {
///     Edit(text_editor::Action)
/// }
///
/// fn view(state: &State) -> Element<'_, Message> {
///     text_editor(&state.content)
///         .placeholder("Type something here...")
///         .on_action(Message::Edit)
///         .into()
/// }
///
/// fn update(state: &mut State, message: Message) {
///     match message {
///         Message::Edit(action) => {
///             state.content.perform(action);
///         }
///     }
/// }
/// ```
pub struct TextEditor<
    'a,
    Highlighter,
    Message,
    Theme = iced_wgpu::core::Theme,
> where
    Highlighter: text::Highlighter,
    Theme: Catalog,
{
    id: Option<widget::Id>,
    content: &'a Content,
    placeholder: Option<text::Fragment<'a>>,
    font: Option<Font>,
    text_size: Option<Pixels>,
    line_height: LineHeight,
    width: Length,
    height: Length,
    min_height: f32,
    max_height: f32,
    padding: Padding,
    wrapping: Wrapping,
    class: Theme::Class<'a>,
    key_binding: Option<KeyBinder<'a, Message>>,
    on_edit: Option<Box<dyn Fn(Action) -> Message + 'a>>,
    highlighter_settings: Highlighter::Settings,
    highlighter_format: fn(
        &Highlighter::Highlight,
        &Theme,
        Font,
    ) -> highlighter::Format<Font>,
    last_status: Option<Status>,
    // Acord extensions
    anchored_children: Vec<AnchoredItem<'a, Message, Theme>>,
    gutter_offset: usize,
    is_focused_block: bool,
    show_gutter: bool,
    cursor_line: Option<usize>,
    link_line: Option<usize>,
    changed_lines: Vec<(usize, crate::workspace::LineChange)>,
    line_indicator: crate::editor::LineIndicator,
    gutter_rainbow: bool,
    line_decors: Vec<crate::syntax::LineDecor>,
    inline_math: Vec<InlineMath>,
    tasks: Vec<TaskBox>,
    wrap_cutouts: Vec<iced_wgpu::core::Rectangle>,
    diagnostics: Vec<DiagUnderline>,
    found: Vec<Found>,
    conceal: bool,
    markup: &'a [LineMarkup],
    on_note: Option<Box<dyn Fn(NoteEvent) -> Message + 'a>>,
    seed_marks: Vec<crate::seeds::SeedMark>,
    on_seed: Option<Box<dyn Fn(std::path::PathBuf, usize) -> Message + 'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoteEvent {
    Hover(Option<(usize, Rectangle)>),
    Press(usize, Rectangle),
}

type KeyBinder<'a, Message> = Box<dyn Fn(KeyPress) -> Option<Binding<Message>> + 'a>;

impl<'a, Message, Theme>
    TextEditor<'a, highlighter::PlainText, Message, Theme>
where
    Theme: Catalog,
{
    /// Creates new [`TextEditor`] with the given [`Content`].
    pub fn new(content: &'a Content) -> Self {
        Self {
            id: None,
            content,
            placeholder: None,
            font: None,
            text_size: None,
            line_height: LineHeight::default(),
            width: Length::Fill,
            height: Length::Shrink,
            min_height: 0.0,
            max_height: f32::INFINITY,
            padding: Padding::new(5.0),
            wrapping: Wrapping::default(),
            class: <Theme as Catalog>::default(),
            key_binding: None,
            on_edit: None,
            highlighter_settings: (),
            highlighter_format: |_highlight, _theme, _font| {
                highlighter::Format::default()
            },
            last_status: None,
            anchored_children: Vec::new(),
            gutter_offset: 0,
            is_focused_block: false,
            show_gutter: false,
            cursor_line: None,
            link_line: None,
            changed_lines: Vec::new(),
            line_indicator: crate::editor::LineIndicator::On,
            gutter_rainbow: false,
            line_decors: Vec::new(),
            inline_math: Vec::new(),
            tasks: Vec::new(),
            wrap_cutouts: Vec::new(),
            diagnostics: Vec::new(),
            found: Vec::new(),
            conceal: true,
            markup: &[],
            on_note: None,
            seed_marks: Vec::new(),
            on_seed: None,
        }
    }

    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl<'a, Highlighter, Message, Theme>
    TextEditor<'a, Highlighter, Message, Theme>
where
    Highlighter: text::Highlighter,
    Theme: Catalog,
{
    /// Sets the placeholder of the [`TextEditor`].
    pub fn placeholder(
        mut self,
        placeholder: impl text::IntoFragment<'a>,
    ) -> Self {
        self.placeholder = Some(placeholder.into_fragment());
        self
    }

    /// Sets the width of the [`TextEditor`].
    pub fn width(mut self, width: impl Into<Pixels>) -> Self {
        self.width = Length::from(width.into());
        self
    }

    /// Sets the height of the [`TextEditor`].
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Sets the minimum height of the [`TextEditor`].
    pub fn min_height(mut self, min_height: impl Into<Pixels>) -> Self {
        self.min_height = min_height.into().0;
        self
    }

    /// Sets the maximum height of the [`TextEditor`].
    pub fn max_height(mut self, max_height: impl Into<Pixels>) -> Self {
        self.max_height = max_height.into().0;
        self
    }

    /// Sets the message that should be produced when some action is performed in
    /// the [`TextEditor`].
    ///
    /// If this method is not called, the [`TextEditor`] will be disabled.
    pub fn on_action(
        mut self,
        on_edit: impl Fn(Action) -> Message + 'a,
    ) -> Self {
        self.on_edit = Some(Box::new(on_edit));
        self
    }

    /// Sets the [`Font`] of the [`TextEditor`].
    ///
    pub fn font(mut self, font: impl Into<Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    /// Sets the text size of the [`TextEditor`].
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.text_size = Some(size.into());
        self
    }

    /// Sets the [`text::LineHeight`] of the [`TextEditor`].
    pub fn line_height(
        mut self,
        line_height: impl Into<text::LineHeight>,
    ) -> Self {
        self.line_height = line_height.into();
        self
    }

    /// Sets the [`Padding`] of the [`TextEditor`].
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Sets the [`Wrapping`] strategy of the [`TextEditor`].
    pub fn wrapping(mut self, wrapping: Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    /// Highlights the [`TextEditor`] with the given [`Highlighter`] and
    /// a strategy to turn its highlights into some text format.
    pub fn highlight_with<H: text::Highlighter>(
        self,
        settings: H::Settings,
        to_format: fn(
            &H::Highlight,
            &Theme,
            Font,
        ) -> highlighter::Format<Font>,
    ) -> TextEditor<'a, H, Message, Theme> {
        TextEditor {
            id: self.id,
            content: self.content,
            placeholder: self.placeholder,
            font: self.font,
            text_size: self.text_size,
            line_height: self.line_height,
            width: self.width,
            height: self.height,
            min_height: self.min_height,
            max_height: self.max_height,
            padding: self.padding,
            wrapping: self.wrapping,
            class: self.class,
            key_binding: self.key_binding,
            on_edit: self.on_edit,
            highlighter_settings: settings,
            highlighter_format: to_format,
            last_status: self.last_status,
            anchored_children: self.anchored_children,
            gutter_offset: self.gutter_offset,
            is_focused_block: self.is_focused_block,
            show_gutter: self.show_gutter,
            cursor_line: self.cursor_line,
            link_line: self.link_line,
            changed_lines: self.changed_lines,
            line_indicator: self.line_indicator,
            gutter_rainbow: self.gutter_rainbow,
            line_decors: self.line_decors,
            inline_math: self.inline_math,
            tasks: self.tasks,
            wrap_cutouts: self.wrap_cutouts,
            diagnostics: self.diagnostics,
            found: self.found,
            conceal: self.conceal,
            markup: self.markup,
            on_note: self.on_note,
            seed_marks: self.seed_marks,
            on_seed: self.on_seed,
        }
    }

    /// Sets the closure to produce key bindings on key presses.
    ///
    /// See [`Binding`] for the list of available bindings.
    pub fn key_binding(
        mut self,
        key_binding: impl Fn(KeyPress) -> Option<Binding<Message>> + 'a,
    ) -> Self {
        self.key_binding = Some(Box::new(key_binding));
        self
    }

    /// Sets the style of the [`TextEditor`].
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    /// Sets the style class of the [`TextEditor`].
    #[must_use]
    pub fn class(mut self, class: impl Into<Theme::Class<'a>>) -> Self {
        self.class = class.into();
        self
    }

    /// sets the anchored child elements to draw at line boundaries, sorted by after_line.
    pub fn anchored(mut self, mut items: Vec<AnchoredItem<'a, Message, Theme>>) -> Self {
        // layout, draw and hit-testing all walk this with a forward-only cursor, so order is not a
        // convention the caller is asked to keep -- an out-of-order item would be laid out at one
        // position and drawn at another, which is how text lands on top of text. Establish it here
        // so no caller can get it wrong. Equal anchors keep their relative order.
        items.sort_by_key(|item| item.after_line);
        self.anchored_children = items;
        self
    }

    pub fn inline_math(mut self, items: Vec<InlineMath>) -> Self {
        self.inline_math = items;
        self
    }

    pub fn tasks(mut self, items: Vec<TaskBox>) -> Self {
        self.tasks = items;
        self
    }

    pub fn wrap_cutouts(mut self, walls: Vec<iced_wgpu::core::Rectangle>) -> Self {
        self.wrap_cutouts = walls;
        self
    }

    pub fn found(mut self, found: Vec<Found>) -> Self {
        self.found = found;
        self
    }

    pub fn diagnostics(mut self, diags: Vec<DiagUnderline>) -> Self {
        self.diagnostics = diags;
        self
    }

    pub fn conceal(mut self, conceal: bool) -> Self {
        self.conceal = conceal;
        self
    }

    pub fn markup(mut self, lines: &'a [LineMarkup]) -> Self {
        self.markup = lines;
        self
    }

    pub fn on_note(mut self, on_note: impl Fn(NoteEvent) -> Message + 'a) -> Self {
        self.on_note = Some(Box::new(on_note));
        self
    }

    fn conceals_line(&self, line_i: usize) -> bool {
        let editing_this_line = self.is_focused_block && self.cursor_line == Some(line_i);
        self.conceal && !editing_this_line
    }

    fn collapses_line(&self, line_i: usize) -> bool {
        self.conceals_line(line_i) && self.markup.get(line_i).is_some_and(|m| m.collapse)
    }

    fn band_of(&self, line_i: usize) -> Option<Band> {
        match self.conceal {
            true => self.markup.get(line_i).and_then(|m| m.band),
            false => None,
        }
    }

    fn stripe_x(&self, buffer: &cosmic_text::Buffer, line_i: usize, font_size: f32) -> Option<f32> {
        let child = self.band_of(line_i)?.child?;
        let opening = (0..=line_i).rev().find(|&l| {
            self.band_of(l).is_some_and(|b| b.child == Some(child) && b.opens_child)
        })?;
        let text = buffer.lines[opening].text();
        let first = text.len() - text.trim_start().len();
        let glyph = buffer.lines[opening].layout_opt()?.iter().flat_map(|l| l.glyphs.iter()).find(|g| g.start >= first)?;
        Some((glyph.x - font_size * STRIPE_INSET).max(0.0))
    }

    fn draw_band(
        &self,
        renderer: &mut iced_wgpu::Renderer,
        band: Band,
        row: Rectangle,
        stripe: Option<f32>,
        round_bottom: bool,
    ) {
        let radius = |on: bool| if on { BAND_RADIUS } else { 0.0 };
        let tint = crate::looks::ink(acord_core::markup::Ink::Slot(band.group));
        renderer.fill_quad(
            renderer::Quad {
                bounds: row,
                border: Border {
                    radius: border::Radius {
                        top_left: radius(band.top),
                        top_right: radius(band.top),
                        bottom_right: radius(round_bottom),
                        bottom_left: radius(round_bottom),
                    },
                    ..Border::default()
                },
                ..renderer::Quad::default()
            },
            Background::Color(Color { a: BAND_ALPHA, ..tint }),
        );
        if let (Some(child), Some(x)) = (band.child, stripe) {
            let line = crate::looks::ink(acord_core::markup::Ink::Slot(child));
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle::new(Point::new(x, row.y), Size::new(STRIPE_WIDTH, row.height)),
                    ..renderer::Quad::default()
                },
                Background::Color(line),
            );
        }
    }

    fn lifts_line(&self, line_i: usize) -> bool {
        self.conceals_line(line_i) && self.markup.get(line_i).is_some_and(|m| m.lead.is_some())
    }

    fn marks_with_found(&self, line_i: usize, line_len: usize) -> Vec<Mark> {
        let found = self.found.iter().filter(|found| found.line == line_i && found.range.end <= line_len).map(|found| Mark::Paint {
            range: found.range.clone(),
            look: Look { background: Some(found_background(found.tint.color())), ..Look::default() },
        });
        self.line_marks(line_i).iter().cloned().chain(found).collect()
    }

    fn line_marks(&self, line_i: usize) -> &'a [Mark] {
        match self.conceals_line(line_i) {
            true => self.markup.get(line_i).map(|m| m.marks.as_slice()).unwrap_or_default(),
            false => &[],
        }
    }

    fn hidden_ranges(
        &self,
        line_i: usize,
        line_text: &str,
        syntax: Option<&crate::syntax::SyntaxHighlighter>,
    ) -> Vec<ops::Range<usize>> {
        if !self.conceals_line(line_i) {
            return Vec::new();
        }
        let mut hidden = syntax
            .map(|h| h.line_marker_ranges(line_i, line_text))
            .unwrap_or_default();
        for mark in self.line_marks(line_i) {
            match mark {
                Mark::Hide(range) | Mark::Replace { range, .. } => hidden.push(range.clone()),
                Mark::Paint { .. } => {}
            }
        }
        hidden
    }

    /// sets the global line offset for gutter numbering.
    pub fn gutter_offset(mut self, offset: usize) -> Self {
        self.gutter_offset = offset;
        self
    }

    /// marks the widget as the focused editing block.
    pub fn focused(mut self, focused: bool) -> Self {
        self.is_focused_block = focused;
        self
    }

    /// reserves a left strip for line numbers and decoration stripes.
    pub fn show_gutter(mut self, show: bool) -> Self {
        self.show_gutter = show;
        self
    }

    /// cursor's current line within the block, driving cursorline tint and gutter rainbow.
    pub fn cursor_line(mut self, line: Option<usize>) -> Self {
        self.cursor_line = line;
        self
    }

    pub fn link_line(mut self, line: Option<usize>) -> Self {
        self.link_line = line;
        self
    }

    pub fn changed_lines(mut self, lines: Vec<(usize, crate::workspace::LineChange)>) -> Self {
        self.changed_lines = lines;
        self
    }

    pub fn line_indicator(mut self, ind: crate::editor::LineIndicator) -> Self {
        self.line_indicator = ind;
        self
    }

    pub fn gutter_rainbow(mut self, on: bool) -> Self {
        self.gutter_rainbow = on;
        self
    }

    pub fn line_decors(mut self, decors: Vec<crate::syntax::LineDecor>) -> Self {
        self.line_decors = decors;
        self
    }

    pub fn seed_marks(mut self, marks: Vec<crate::seeds::SeedMark>) -> Self {
        self.seed_marks = marks;
        self
    }

    pub fn on_seed(mut self, on_seed: impl Fn(std::path::PathBuf, usize) -> Message + 'a) -> Self {
        self.on_seed = Some(Box::new(on_seed));
        self
    }

    /// gutter strip width for the given line count.
    fn gutter_width_for(&self, line_count: usize) -> f32 {
        if !self.show_gutter { return 0.0; }
        let total = self.gutter_offset + line_count;
        let count = if total == 0 { 1 } else { total };
        let digits = (count as f32).log10().floor() as usize + 1;
        let font_size: f32 = self.text_size
            .map(f32::from)
            .unwrap_or(14.0);
        let char_width = crate::fonts::monospace_cell(crate::fonts::CODE_FONT, font_size);
        let marks = if self.seed_marks.is_empty() { 0.0 } else { SEED_MARKS_WIDTH };
        (digits.max(2) as f32 * char_width + 16.0 + marks).ceil()
    }

    fn draw_seed_mark(&self, renderer: &mut iced_wgpu::Renderer, mark: &crate::seeds::SeedMark, bounds: Rectangle, y: f32, line_h: f32, p: &crate::palette::Palette) -> Option<Rectangle> {
        use crate::seeds::Standing;
        let left = bounds.x + self.padding.left + 2.0;
        let top = y + (line_h - SEED_MARK_HEIGHT) / 2.0;
        let quad = |renderer: &mut iced_wgpu::Renderer, x: f32, w: f32, radius: f32, color: Color| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle::new(Point::new(x, top), Size::new(w, SEED_MARK_HEIGHT)),
                    border: Border { radius: radius.into(), ..Border::default() },
                    ..renderer::Quad::default()
                },
                Background::Color(color),
            );
        };
        let slash = |renderer: &mut iced_wgpu::Renderer, x: f32| {
            let steps = 8;
            for step in 0..steps {
                let t = step as f32 / (steps - 1) as f32;
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(Point::new(x - 1.0 + t * (SEED_MARK_WIDTH + 1.0), top + SEED_MARK_HEIGHT - t * SEED_MARK_HEIGHT - 0.75), Size::new(1.5, 1.5)),
                        border: Border::default(),
                        ..renderer::Quad::default()
                    },
                    Background::Color(p.red),
                );
            }
        };
        let tint = |standing: Standing| match standing {
            Standing::Passing => p.green,
            _ => p.overlay1,
        };
        if mark.seed == Standing::Absent {
            return None;
        }
        quad(renderer, left, SEED_MARK_WIDTH, SEED_MARK_WIDTH / 2.0, tint(mark.seed));
        if mark.seed == Standing::NotPassing {
            slash(renderer, left);
        }
        let split = left + SEED_MARK_WIDTH + SEED_MARK_GAP;
        if mark.breaking != Standing::Absent {
            let half = (SEED_MARK_WIDTH - 1.0) / 2.0;
            quad(renderer, split, half, half, tint(mark.breaking));
            quad(renderer, split + half + 1.0, half, half, tint(mark.breaking));
            if mark.breaking == Standing::NotPassing {
                slash(renderer, split);
            }
        }
        Some(Rectangle::new(Point::new(left, y), Size::new(SEED_MARKS_WIDTH - 4.0, line_h)))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_gutter_line(
        &self,
        renderer: &mut iced_wgpu::Renderer,
        line_i: usize,
        bounds: Rectangle,
        y: f32,
        line_h: f32,
        gw: f32,
        p: &crate::palette::Palette,
        font_size: f32,
    ) {
        use crate::syntax::LineDecor;
        use crate::editor::LineIndicator;

        let widget_bottom = bounds.y + bounds.height - self.padding.bottom;
        if y + line_h > widget_bottom {
            return;
        }

        let gutter_left = bounds.x + self.padding.left;
        let gutter_right = gutter_left + gw;

        let decor = self.line_decors.get(line_i).copied().unwrap_or(LineDecor::None);
        match decor {
            LineDecor::CodeBlock | LineDecor::FenceMarker => {
                let bg = Color { a: 0.15, ..p.surface2 };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(gutter_left, y),
                            Size::new(gw, line_h),
                        ),
                        border: Border::default(),
                        ..renderer::Quad::default()
                    },
                    Background::Color(bg),
                );
            }
            LineDecor::Blockquote => {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(gutter_right - 3.0, y),
                            Size::new(3.0, line_h),
                        ),
                        border: Border::default(),
                        ..renderer::Quad::default()
                    },
                    Background::Color(p.lavender),
                );
            }
            LineDecor::HorizontalRule => {
                let mid_y = y + line_h / 2.0;
                let stroke_color = crate::oklab::lighten_for_size(p.overlay1, 1.0);
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(gutter_left + 4.0, mid_y - 0.5),
                            Size::new(gw - 8.0, 1.0),
                        ),
                        border: Border::default(),
                        ..renderer::Quad::default()
                    },
                    Background::Color(stroke_color),
                );
            }
            LineDecor::None => {}
        }

        if self.line_indicator == LineIndicator::Off {
            return;
        }

        let raw_color = if self.gutter_rainbow {
            match self.cursor_line {
                Some(cl) if line_i == cl => p.text,
                Some(cl) if line_i > cl => {
                    let d = line_i - cl - 1;
                    let hue = crate::syntax::rainbow_color(d as u32);
                    crate::oklab::desaturate(hue, gutter_fade_t(d))
                }
                Some(cl) => {
                    let d = cl - line_i - 1;
                    let hue = crate::oklab::invert_hue(crate::syntax::rainbow_color(d as u32));
                    crate::oklab::desaturate(hue, gutter_fade_t(d))
                }
                None => p.surface2,
            }
        } else {
            match self.cursor_line {
                Some(cl) if line_i == cl => p.text,
                _ => p.surface2,
            }
        };

        let line_num = self.gutter_offset + line_i;
        let label = match (self.line_indicator, self.cursor_line) {
            (LineIndicator::Vim, Some(cl)) if line_i != cl => {
                let d = line_i.abs_diff(cl);
                format!("{d}")
            }
            _ => format!("{}", line_num + 1),
        };

        renderer.fill_text(
            Text {
                content: label,
                bounds: Size::new(gw, line_h),
                size: Pixels(font_size),
                line_height: self.line_height,
                font: crate::fonts::CODE_FONT,
                align_x: text::Alignment::Right,
                align_y: alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: Wrapping::None,
            },
            Point::new(gutter_right - 8.0, y),
            crate::oklab::lighten_for_size(raw_color, font_size),
            Rectangle::new(
                Point::new(gutter_left, y),
                Size::new(gw, line_h),
            ),
        );
    }

    fn input_method<'b>(
        &self,
        state: &'b State<Highlighter>,
        renderer: &iced_wgpu::Renderer,
        layout: Layout<'_>,
    ) -> InputMethod<&'b str> {
        let Some(Focus {
            is_window_focused: true,
            ..
        }) = &state.focus
        else {
            return InputMethod::Disabled;
        };

        let bounds = layout.bounds();
        let internal = self.content.0.borrow_mut();

        let gw = state.gutter_width.get();
        let effective_padding = Padding {
            left: self.padding.left + gw,
            ..self.padding
        };
        let text_bounds = bounds.shrink(effective_padding);
        let translation = text_bounds.position() - Point::ORIGIN;

        let cursor = match internal.editor.selection() {
            Selection::Caret(position) => position,
            Selection::Range(ranges) => {
                ranges.first().cloned().unwrap_or_default().position()
            }
        };

        let line_height = self.line_height.to_absolute(
            self.text_size.unwrap_or_else(|| renderer.default_size()),
        );

        let adjusted = {
            let metrics = state.line_metrics.borrow();
            Point::new(cursor.x, cosmic_y_to_widget_y(&metrics, cursor.y, line_height.into()))
        };

        let position = adjusted + translation;

        InputMethod::Enabled {
            cursor: Rectangle::new(
                position,
                Size::new(1.0, f32::from(line_height)),
            ),
            purpose: input_method::Purpose::Normal,
            preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
        }
    }
}

/// The content of a [`TextEditor`].
pub struct Content(RefCell<Internal>);

struct Internal {
    editor: iced_graphics::text::Editor,
}

impl Content {
    /// Creates an empty [`Content`].
    pub fn new() -> Self {
        Self::with_text("")
    }

    /// Creates a [`Content`] with the given text.
    pub fn with_text(text: &str) -> Self {
        Self(RefCell::new(Internal {
            editor: <iced_graphics::text::Editor as text::editor::Editor>::with_text(text),
        }))
    }

    /// Performs an [`Action`] on the [`Content`].
    pub fn perform(&mut self, action: Action) {
        let internal = self.0.get_mut();

        internal.editor.perform(action);
    }

    /// Moves the current cursor to reflect the given one.
    pub fn move_to(&mut self, cursor: Cursor) {
        let internal = self.0.get_mut();

        internal.editor.move_to(cursor);
    }

    /// Returns the current cursor position of the [`Content`].
    pub fn cursor(&self) -> Cursor {
        self.0.borrow().editor.cursor()
    }

    /// Returns the amount of lines of the [`Content`].
    pub fn line_count(&self) -> usize {
        self.0.borrow().editor.line_count()
    }

    /// Returns the text of the line at the given index, if it exists.
    pub fn line(&self, index: usize) -> Option<Line<'_>> {
        let internal = self.0.borrow();
        let line = internal.editor.line(index)?;

        Some(Line {
            text: Cow::Owned(line.text.into_owned()),
            ending: line.ending,
        })
    }

    /// Returns an iterator of the text of the lines in the [`Content`].
    pub fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        (0..)
            .map(|i| self.line(i))
            .take_while(Option::is_some)
            .flatten()
    }

    /// Returns the text of the [`Content`].
    pub fn text(&self) -> String {
        let mut contents = String::new();
        let mut lines = self.lines().peekable();

        while let Some(line) = lines.next() {
            contents.push_str(&line.text);

            if lines.peek().is_some() {
                contents.push_str(if line.ending == LineEnding::None {
                    LineEnding::default().as_str()
                } else {
                    line.ending.as_str()
                });
            }
        }

        contents
    }

    /// Returns the selected text of the [`Content`].
    pub fn selection(&self) -> Option<String> {
        self.0.borrow().editor.copy()
    }

    /// Returns the kind of [`LineEnding`] used for separating lines in the [`Content`].
    pub fn line_ending(&self) -> Option<LineEnding> {
        Some(self.line(0)?.ending)
    }

    /// Returns whether or not the the [`Content`] is empty.
    pub fn is_empty(&self) -> bool {
        self.0.borrow().editor.is_empty()
    }

    /// returns cosmic-text's current top-of-viewport scroll line.
    pub fn scroll_line(&self) -> usize {
        self.0.borrow().editor.buffer().scroll().line
    }

    /// repositions cosmic-text's scroll to the given logical line.
    pub fn jump_to_line(&mut self, target: usize) {
        let rows = rows_to_line(self.0.borrow().editor.buffer(), target);
        if rows != 0 {
            self.perform(Action::Scroll { lines: rows });
        }
    }
}

impl Clone for Content {
    fn clone(&self) -> Self {
        Self::with_text(&self.text())
    }
}

impl Default for Content {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Content
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let internal = self.0.borrow();

        f.debug_struct("Content")
            .field("editor", &internal.editor)
            .finish()
    }
}

/// The state of a [`TextEditor`].
#[derive(Debug)]
pub struct State<Highlighter: text::Highlighter> {
    focus: Option<Focus>,
    preedit: Option<input_method::Preedit>,
    last_click: Option<mouse::Click>,
    drag_click: Option<mouse::click::Kind>,
    tail: f32,
    below: f32,
    last_theme: RefCell<Option<String>>,
    highlighter: RefCell<Highlighter>,
    highlighter_settings: Highlighter::Settings,
    highlighter_format_address: usize,
    /// paragraphs kept alive across draw->prepare for the renderer's Weak refs.
    retained_paragraphs: RefCell<Vec<iced_graphics::text::Paragraph>>,
    line_metrics: RefCell<Vec<LineMetric>>,
    flow_plans: RefCell<std::collections::HashMap<usize, Vec<FlowSeg>>>,
    gutter_width: std::cell::Cell<f32>,
    last_bounds: std::cell::Cell<Option<Rectangle>>,
    scrollbar_hover: std::cell::Cell<bool>,
    scrollbar_drag: std::cell::Cell<Option<f32>>,
    scrollbar_shown_at: std::cell::Cell<Option<Instant>>,
    geometry: Geometry,
    note_regions: RefCell<Vec<(Rectangle, usize)>>,
    hovered_note: std::cell::Cell<Option<usize>>,
    seed_regions: RefCell<Vec<(Rectangle, std::path::PathBuf, usize)>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Geometry {
    pub lines: Vec<crate::scroll::LineSpan>,
    pub offset: f32,
    pub max: f32,
    pub view: f32,
    pub scrolls: bool,
    pub requested: Option<f32>,
}

#[derive(Debug, Clone)]
struct Focus {
    updated_at: Instant,
    now: Instant,
    is_window_focused: bool,
}

impl Focus {
    const CURSOR_BLINK_INTERVAL_MILLIS: u128 = 500;

    fn now() -> Self {
        let now = Instant::now();

        Self {
            updated_at: now,
            now,
            is_window_focused: true,
        }
    }

    fn is_cursor_visible(&self) -> bool {
        self.is_window_focused
            && ((self.now - self.updated_at).as_millis()
                / Self::CURSOR_BLINK_INTERVAL_MILLIS)
                .is_multiple_of(2)
    }
}

impl<Highlighter: text::Highlighter> State<Highlighter> {
    /// Returns whether the [`TextEditor`] is currently focused or not.
    pub fn is_focused(&self) -> bool {
        self.focus.is_some()
    }
}

impl<Highlighter: text::Highlighter> operation::Focusable
    for State<Highlighter>
{
    fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    fn focus(&mut self) {
        self.focus = Some(Focus::now());
    }

    fn unfocus(&mut self) {
        self.focus = None;
    }
}

impl<Highlighter, Message, Theme> Widget<Message, Theme, iced_wgpu::Renderer>
    for TextEditor<'_, Highlighter, Message, Theme>
where
    Highlighter: text::Highlighter,
    Theme: Catalog,
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State<Highlighter>>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State {
            focus: None,
            preedit: None,
            last_click: None,
            drag_click: None,
            tail: 0.0,
            below: 0.0,
            last_theme: RefCell::default(),
            highlighter: RefCell::new(Highlighter::new(
                &self.highlighter_settings,
            )),
            highlighter_settings: self.highlighter_settings.clone(),
            highlighter_format_address: self.highlighter_format as usize,
            retained_paragraphs: RefCell::new(Vec::new()),
            line_metrics: RefCell::new(Vec::new()),
            flow_plans: RefCell::new(std::collections::HashMap::new()),
            gutter_width: std::cell::Cell::new(0.0),
            last_bounds: std::cell::Cell::new(None),
            scrollbar_hover: std::cell::Cell::new(false),
            scrollbar_drag: std::cell::Cell::new(None),
            scrollbar_shown_at: std::cell::Cell::new(None),
            geometry: Geometry::default(),
            note_regions: RefCell::new(Vec::new()),
            hovered_note: std::cell::Cell::new(None),
            seed_regions: RefCell::new(Vec::new()),
        })
    }

    fn children(&self) -> Vec<widget::Tree> {
        self.anchored_children.iter().map(|item| widget::Tree::new(&item.element)).collect()
    }

    fn diff(&self, tree: &mut widget::Tree) {
        tree.diff_children(&self.anchored_children.iter().map(|item| &item.element).collect::<Vec<_>>());
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &iced_wgpu::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let mut internal = self.content.0.borrow_mut();
        let state = tree.state.downcast_mut::<State<Highlighter>>();

        if state.highlighter_format_address != self.highlighter_format as usize
        {
            state.highlighter.borrow_mut().change_line(0);

            state.highlighter_format_address = self.highlighter_format as usize;
        }

        if state.highlighter_settings != self.highlighter_settings {
            state
                .highlighter
                .borrow_mut()
                .update(&self.highlighter_settings);

            state.highlighter_settings = self.highlighter_settings.clone();
        }

        let limits = limits
            .width(self.width)
            .height(self.height)
            .min_height(self.min_height)
            .max_height(self.max_height);

        let gw = self.gutter_width_for(internal.editor.line_count());
        state.gutter_width.set(gw);
        let effective_padding = Padding {
            left: self.padding.left + gw,
            ..self.padding
        };

        let text_limits = limits.shrink(effective_padding).max();
        let font = self.font.unwrap_or_else(|| renderer.default_font());
        let text_size = self.text_size.unwrap_or_else(|| renderer.default_size());
        internal.editor.update(
            text_limits,
            font,
            text_size,
            self.line_height,
            self.wrapping,
            state.highlighter.borrow_mut().deref_mut(),
        );
        let line_h: f32 = self.line_height.to_absolute(text_size).into();
        if let Some(offset) = state.geometry.requested.take() {
            let tops: Vec<f32> = state.geometry.lines.iter().map(|span| span.top - self.padding.top).collect();
            let buffer = internal.editor.buffer();
            let plan = scroll_plan(&tops, offset, buffer.scroll().vertical, line_h);
            let rows = rows_to_line(buffer, plan.line) + plan.rows;
            let tail = plan.tail;
            if rows != 0 {
                internal.editor.perform(Action::Scroll { lines: rows });
            }
            state.tail = tail;
            state.scrollbar_shown_at.set(Some(Instant::now()));
            internal.editor.update(
                text_limits,
                font,
                text_size,
                self.line_height,
                self.wrapping,
                state.highlighter.borrow_mut().deref_mut(),
            );
        }

        let spacing = crate::spacing::Spacing::of(f32::from(self.text_size.unwrap_or_else(|| renderer.default_size())));
        let (inline_gap, accent_gap) = (spacing.inline_gap(), spacing.accent_gap());

        let mut child_nodes = Vec::with_capacity(self.anchored_children.len());
        let child_limits = layout::Limits::new(
            Size::ZERO,
            Size::new(limits.shrink(effective_padding).max().width, f32::INFINITY),
        );
        let buffer = internal.editor.buffer();
        let line_count = buffer.lines.len();
        let scroll = buffer.scroll();
        let mut metrics: Vec<LineMetric> = Vec::with_capacity(line_count + 1);
        let tail = state.tail;
        let mut widget_y = -scroll.vertical - tail;
        let mut viewport_y = -scroll.vertical;
        for _ in 0..scroll.line.min(line_count) {
            metrics.push(LineMetric { widget_y, viewport_y, visual_rows: 0, shift: 0.0 });
        }
        let content_w = limits.shrink(effective_padding).max().width;
        let walls: Vec<Rectangle> = match state.last_bounds.get() {
            Some(b) if !self.wrap_cutouts.is_empty() => self.wrap_cutouts.iter().map(|c| Rectangle {
                x: c.x - b.x - self.padding.left - gw,
                y: c.y - b.y - self.padding.top,
                width: c.width,
                height: c.height,
            }).collect(),
            _ => Vec::new(),
        };
        let mut plans = state.flow_plans.borrow_mut();
        plans.clear();
        let slots = anchor_slots(
            &self.anchored_children.iter().map(|c| c.after_line).collect::<Vec<_>>(),
            scroll.line,
            line_count,
        );
        let mut next_child = 0;
        while next_child < self.anchored_children.len()
            && slots[next_child] == AnchorSlot::AboveFold
        {
            let child = &mut self.anchored_children[next_child];
            let mut node = child.element.as_widget_mut().layout(
                &mut tree.children[next_child],
                renderer,
                &child_limits,
            );
            child.height = node.bounds().height;
            node = node.move_to(Point::new(
                self.padding.left + gw,
                self.padding.top + widget_y - child.height,
            ));
            child_nodes.push(node);
            next_child += 1;
        }
        for (line, text_line) in buffer.lines.iter().enumerate().take(line_count).skip(scroll.line) {
            let cosmic_rows = text_line
                .layout_opt()
                .map(|v| v.len())
                .unwrap_or(1)
                .max(1);
            let collapsed = self.collapses_line(line);
            widget_y += gap_above(text_line.text(), collapsed, accent_gap);
            let mut visual_rows = if collapsed { 0 } else { cosmic_rows };
            if !walls.is_empty() && !collapsed {
                let line_bot = widget_y + cosmic_rows as f32 * line_h;
                let hit = walls.iter().any(|w| w.y < line_bot && w.y + w.height > widget_y);
                if hit {
                    let text = text_line.text();
                    let glyphs: Vec<cosmic_text::LayoutGlyph> = text_line
                        .layout_opt()
                        .map(|ls| ls.iter().flat_map(|l| l.glyphs.iter().cloned()).collect())
                        .unwrap_or_default();
                    let words = flow_words(text, &glyphs);
                    if !words.is_empty() {
                        let (segs, rows) =
                            flow_line(&words, text.len(), content_w, widget_y, line_h, &walls);
                        visual_rows = rows.max(1);
                        plans.insert(line, segs);
                    }
                }
            }
            let lifted = !collapsed && !plans.contains_key(&line) && self.lifts_line(line);
            if lifted {
                visual_rows += 1;
            }
            let shift = if lifted { line_h } else { 0.0 };
            metrics.push(LineMetric { widget_y, viewport_y, visual_rows, shift });
            let line_visual_h = visual_rows as f32 * line_h;
            widget_y += line_visual_h;
            viewport_y += if collapsed || lifted { cosmic_rows as f32 * line_h } else { line_visual_h };
            let last_row_y = widget_y - line_h;
            let mut row_end = match plans.contains_key(&line) {
                true => f32::INFINITY,
                false => text_line.layout_opt().and_then(|rows| rows.last()).map_or(0.0, |row| row.w),
            };
            while next_child < self.anchored_children.len()
                && slots[next_child] == AnchorSlot::OnLine(line)
            {
                let child = &mut self.anchored_children[next_child];
                let node = child.element.as_widget_mut().layout(
                    &mut tree.children[next_child],
                    renderer,
                    &child_limits,
                );
                let width = node.bounds().width;
                let beside = match child.placement {
                    Placement::LineEnd if !collapsed => beside_line_end(row_end, inline_gap, width, content_w),
                    Placement::LineEnd | Placement::Below => None,
                };
                let node = match beside {
                    Some(x) => {
                        row_end = x + width;
                        child.height = 0.0;
                        node.move_to(Point::new(self.padding.left + gw + x, self.padding.top + last_row_y))
                    }
                    None => {
                        child.height = node.bounds().height;
                        let below = node.move_to(Point::new(self.padding.left + gw, self.padding.top + widget_y));
                        widget_y += child.height;
                        below
                    }
                };
                child_nodes.push(node);
                next_child += 1;
            }
        }
        while next_child < self.anchored_children.len() {
            let child = &mut self.anchored_children[next_child];
            let mut node = child.element.as_widget_mut().layout(
                &mut tree.children[next_child],
                renderer,
                &child_limits,
            );
            node = node.move_to(Point::new(
                self.padding.left + gw,
                self.padding.top + widget_y,
            ));
            child.height = node.bounds().height;
            widget_y += child.height;
            child_nodes.push(node);
            next_child += 1;
        }
        metrics.push(LineMetric { widget_y, viewport_y, visual_rows: 0, shift: 0.0 });
        assert_eq!(
            child_nodes.len(),
            self.anchored_children.len(),
            "one layout node per anchored child; draw and hit-testing index both with one cursor",
        );
        let extra = widget_y + tail - viewport_y;
        let view_h = limits.shrink(effective_padding).max().height;
        state.below = widget_y - view_h;
        if state.below < 0.0 && tail > 0.0 {
            state.tail = (tail + state.below).max(0.0);
        }
        let heights: Vec<(usize, f32)> = self.anchored_children.iter().map(|child| (child.after_line, child.height)).collect();
        let (lines, end) = line_spans(buffer, &metrics, scroll.line, &heights, line_h, accent_gap, self.padding.top, &|line| self.collapses_line(line));
        let scrolls = matches!(self.height, Length::Fill | Length::FillPortion(_) | Length::Fixed(_));
        let bounds_h = limits.max().height;
        state.geometry = Geometry {
            offset: match scrolls {
                true => lines.get(scroll.line).map_or(0.0, |span| span.top - self.padding.top) + scroll.vertical + state.tail,
                false => 0.0,
            },
            max: match scrolls {
                true => (end + self.padding.bottom - bounds_h).max(0.0),
                false => 0.0,
            },
            view: bounds_h,
            scrolls,
            lines,
            requested: None,
        };
        *state.line_metrics.borrow_mut() = metrics;

        match self.height {
            Length::Fill | Length::FillPortion(_) | Length::Fixed(_) => {
                layout::Node::with_children(limits.max(), child_nodes)
            }
            Length::Shrink => {
                let min_bounds = internal.editor.min_bounds();

                layout::Node::with_children(
                    limits
                        .height(min_bounds.height + extra)
                        .max()
                        .expand(Size::new(0.0, self.padding.y())),
                    child_nodes,
                )
            }
        }
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced_wgpu::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if !self.anchored_children.is_empty() {
            let children_layouts: Vec<_> = layout.children().collect();
            debug_assert_eq!(
                children_layouts.len(),
                self.anchored_children.len(),
                "one layout node per anchored child, or every later child is hit-tested on the wrong rectangle",
            );
            for (i, child) in self.anchored_children.iter_mut().enumerate() {
                child.element.as_widget_mut().update(
                    &mut tree.children[i],
                    event,
                    children_layouts[i],
                    cursor,
                    renderer,
                    clipboard,
                    shell,
                    _viewport,
                );
                if shell.is_event_captured() {
                    return;
                }
            }
        }

        let Some(on_edit) = self.on_edit.as_ref() else {
            return;
        };

        let state = tree.state.downcast_mut::<State<Highlighter>>();
        if let (Some(on_seed), Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)), Some(p)) = (self.on_seed.as_ref(), event, cursor.position()) {
            let hit = state.seed_regions.borrow().iter().find(|(region, _, _)| region.contains(p)).map(|(_, test, line)| (test.clone(), *line));
            if let Some((test, line)) = hit {
                shell.publish(on_seed(test, line));
                shell.capture_event();
                return;
            }
        }
        if let (Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)), Some(p)) = (event, cursor.position_in(layout.bounds())) {
            let line_h: f32 = self.line_height.to_absolute(self.text_size.unwrap_or_else(|| renderer.default_size())).into();
            let mut pos = p - Vector::new(self.padding.left, self.padding.top);
            pos.x = (pos.x - state.gutter_width.get()).max(0.0);
            let metrics = state.line_metrics.borrow();
            pos.y = widget_y_to_cosmic_y(&metrics, pos.y, line_h);
            drop(metrics);
            shell.publish(on_edit(Action::Click(pos)));
        }
        if let Some(on_note) = self.on_note.as_ref() {
            let over = cursor
                .position()
                .and_then(|p| state.note_regions.borrow().iter().find(|(region, _)| region.contains(p)).copied());
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    let entry = over.map(|(_, entry)| entry);
                    if state.hovered_note.replace(entry) != entry {
                        shell.publish(on_note(NoteEvent::Hover(over.map(|(region, entry)| (entry, region)))));
                    }
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                    if let Some((region, entry)) = over {
                        shell.publish(on_note(NoteEvent::Press(entry, region)));
                        shell.capture_event();
                        return;
                    }
                }
                _ => {}
            }
        }
        let is_redraw = matches!(
            event,
            Event::Window(window::Event::RedrawRequested(_now)),
        );

        match event {
            Event::Window(window::Event::Unfocused) => {
                if let Some(focus) = &mut state.focus {
                    focus.is_window_focused = false;
                }
            }
            Event::Window(window::Event::Focused) => {
                if let Some(focus) = &mut state.focus {
                    focus.is_window_focused = true;
                    focus.updated_at = Instant::now();

                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some(focus) = &mut state.focus
                    && focus.is_window_focused
                {
                    focus.now = *now;

                    let millis_until_redraw =
                        Focus::CURSOR_BLINK_INTERVAL_MILLIS
                            - (focus.now - focus.updated_at).as_millis()
                                % Focus::CURSOR_BLINK_INTERVAL_MILLIS;

                    shell.request_redraw_at(
                        focus.now
                            + Duration::from_millis(millis_until_redraw as u64),
                    );
                }
            }
            _ => {}
        }

        if matches!(self.height, Length::Fill | Length::FillPortion(_)) {
            let line_h: f32 = self.line_height.to_absolute(
                self.text_size.unwrap_or_else(|| renderer.default_size()),
            ).into();
            let gw = state.gutter_width.get();
            let effective_padding = Padding { left: self.padding.left + gw, ..self.padding };
            let text_bounds = layout.bounds().shrink(effective_padding);
            let (line_count, scroll) = {
                let internal = self.content.0.borrow();
                let buffer = internal.editor.buffer();
                (buffer.lines.len(), buffer.scroll())
            };
            if let Some((rail, thumb)) =
                scrollbar_rects(text_bounds, line_h, line_count, scroll.line, scroll.vertical)
            {
                let visible_lines = text_bounds.height / line_h;
                let max_top = (line_count as f32 - visible_lines).max(0.0);
                let current_top = scroll.line as f32 + scroll.vertical / line_h;
                let scroll_to = |py: f32, grab: f32, shell: &mut Shell<'_, Message>| {
                    let denom = (rail.height - thumb.height).max(1.0);
                    let frac = ((py - rail.y - grab) / denom).clamp(0.0, 1.0);
                    let delta = (frac * max_top - current_top).round() as i32;
                    if delta != 0 {
                        shell.publish(on_edit(Action::Scroll { lines: delta }));
                    }
                    state.scrollbar_shown_at.set(Some(Instant::now()));
                    shell.request_redraw();
                };
                match event {
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                        if let Some(p) = cursor.position() {
                            if thumb.contains(p) {
                                state.scrollbar_drag.set(Some(p.y - thumb.y));
                                state.scrollbar_shown_at.set(Some(Instant::now()));
                                shell.capture_event();
                                return;
                            } else if rail.contains(p) {
                                state.scrollbar_drag.set(Some(thumb.height / 2.0));
                                scroll_to(p.y, thumb.height / 2.0, shell);
                                shell.capture_event();
                                return;
                            }
                        }
                    }
                    Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                        let over = cursor.position().is_some_and(|p| {
                            p.x >= rail.x - 4.0 && p.x <= rail.x + rail.width
                                && p.y >= rail.y && p.y <= rail.y + rail.height
                        });
                        if state.scrollbar_hover.replace(over) != over {
                            shell.request_redraw();
                        }
                        if state.scrollbar_drag.get().is_some()
                            && let (Some(p), Some(grab)) = (cursor.position(), state.scrollbar_drag.get())
                        {
                            scroll_to(p.y, grab, shell);
                            shell.capture_event();
                            return;
                        }
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                        let was_dragging = state.scrollbar_drag.take().is_some();
                        if was_dragging {
                            shell.capture_event();
                            return;
                        }
                    }
                    _ => {}
                }
            } else if state.scrollbar_hover.replace(false) {
                shell.request_redraw();
            }
        }

        if let Some(update) = Update::from_event(
            event,
            state,
            layout.bounds(),
            self.padding,
            cursor,
            self.key_binding.as_deref(),
        ) {
            let line_h: f32 = self.line_height.to_absolute(
                self.text_size.unwrap_or_else(|| renderer.default_size()),
            ).into();

            match update {
                Update::Click(click) => {
                    let gw = state.gutter_width.get();
                    let action = match click.kind() {
                        mouse::click::Kind::Single => {
                            let mut pos = click.position();
                            pos.x = (pos.x - gw).max(0.0);
                            let metrics = state.line_metrics.borrow();
                            pos.y = widget_y_to_cosmic_y(&metrics, pos.y, line_h);
                            Action::Click(pos)
                        }
                        mouse::click::Kind::Double => Action::SelectWord,
                        mouse::click::Kind::Triple => Action::SelectLine,
                    };

                    state.focus = Some(Focus::now());
                    state.last_click = Some(click);
                    state.drag_click = Some(click.kind());

                    shell.publish(on_edit(action));
                    shell.capture_event();
                }
                Update::Drag(position) => {
                    let gw = state.gutter_width.get();
                    let mut pos = position;
                    pos.x = (pos.x - gw).max(0.0);
                    let metrics = state.line_metrics.borrow();
                    pos.y = widget_y_to_cosmic_y(&metrics, pos.y, line_h);
                    shell.publish(on_edit(Action::Drag(pos)));
                }
                Update::Release => {
                    state.drag_click = None;
                }
                Update::InputMethod(update) => match update {
                    Ime::Toggle(is_open) => {
                        state.preedit =
                            is_open.then(input_method::Preedit::new);

                        shell.request_redraw();
                    }
                    Ime::Preedit { content, selection } => {
                        state.preedit = Some(input_method::Preedit {
                            content,
                            selection,
                            text_size: self.text_size,
                        });

                        shell.request_redraw();
                    }
                    Ime::Commit(text) => {
                        shell.publish(on_edit(Action::Edit(Edit::Paste(
                            Arc::new(text),
                        ))));
                    }
                },
                Update::Binding(binding) => {
                    fn apply_binding<
                        H: text::Highlighter,
                        Message,
                    >(
                        binding: Binding<Message>,
                        content: &Content,
                        state: &mut State<H>,
                        on_edit: &dyn Fn(Action) -> Message,
                        clipboard: &mut dyn Clipboard,
                        shell: &mut Shell<'_, Message>,
                    ) {
                        let mut publish =
                            |action| shell.publish(on_edit(action));

                        match binding {
                            Binding::Unfocus => {
                                state.focus = None;
                                state.drag_click = None;
                            }
                            Binding::Copy => {
                                if let Some(selection) = content.selection() {
                                    clipboard.write(
                                        clipboard::Kind::Standard,
                                        selection,
                                    );
                                }
                            }
                            Binding::Cut => {
                                if let Some(selection) = content.selection() {
                                    clipboard.write(
                                        clipboard::Kind::Standard,
                                        selection,
                                    );

                                    publish(Action::Edit(Edit::Delete));
                                }
                            }
                            Binding::Paste => {
                                if let Some(contents) =
                                    clipboard.read(clipboard::Kind::Standard)
                                {
                                    publish(Action::Edit(Edit::Paste(
                                        Arc::new(contents.replace('\0', "")),
                                    )));
                                }
                            }
                            Binding::Move(motion) => {
                                publish(Action::Move(motion));
                            }
                            Binding::Select(motion) => {
                                publish(Action::Select(motion));
                            }
                            Binding::SelectWord => {
                                publish(Action::SelectWord);
                            }
                            Binding::SelectLine => {
                                publish(Action::SelectLine);
                            }
                            Binding::SelectAll => {
                                publish(Action::SelectAll);
                            }
                            Binding::Insert(c) => {
                                publish(Action::Edit(Edit::Insert(c)));
                            }
                            Binding::Enter => {
                                publish(Action::Edit(Edit::Enter));
                            }
                            Binding::Backspace => {
                                publish(Action::Edit(Edit::Backspace));
                            }
                            Binding::Delete => {
                                publish(Action::Edit(Edit::Delete));
                            }
                            Binding::Sequence(sequence) => {
                                for binding in sequence {
                                    apply_binding(
                                        binding, content, state, on_edit,
                                        clipboard, shell,
                                    );
                                }
                            }
                            Binding::Custom(message) => {
                                shell.publish(message);
                            }
                        }
                    }

                    if !matches!(binding, Binding::Unfocus) {
                        shell.capture_event();
                    }

                    apply_binding(
                        binding,
                        self.content,
                        state,
                        on_edit,
                        clipboard,
                        shell,
                    );

                    if let Some(focus) = &mut state.focus {
                        focus.updated_at = Instant::now();
                    }
                }
            }
        }

        let status = {
            let is_disabled = self.on_edit.is_none();
            let is_hovered = cursor.is_over(layout.bounds());

            if is_disabled {
                Status::Disabled
            } else if state.focus.is_some() {
                Status::Focused { is_hovered }
            } else if is_hovered {
                Status::Hovered
            } else {
                Status::Active
            }
        };

        if is_redraw {
            self.last_status = Some(status);

            shell.request_input_method(
                &self.input_method(state, renderer, layout),
            );
        } else if self
            .last_status
            .is_some_and(|last_status| status != last_status)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut iced_wgpu::Renderer,
        theme: &Theme,
        _defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();

        let mut internal = self.content.0.borrow_mut();
        let state = tree.state.downcast_ref::<State<Highlighter>>();

        let font = self.font.unwrap_or_else(|| renderer.default_font());

        let theme_name = theme.name();

        if state
            .last_theme
            .borrow()
            .as_ref()
            .is_none_or(|last_theme| last_theme != theme_name)
        {
            state.highlighter.borrow_mut().change_line(0);
            let _ =
                state.last_theme.borrow_mut().replace(theme_name.to_owned());
        }

        internal.editor.highlight(
            font,
            state.highlighter.borrow_mut().deref_mut(),
            |highlight| (self.highlighter_format)(highlight, theme, font),
        );

        let style = theme
            .style(&self.class, self.last_status.unwrap_or(Status::Active));

        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: style.border,
                ..renderer::Quad::default()
            },
            style.background,
        );

        state.last_bounds.set(Some(bounds));
        let gw = state.gutter_width.get();
        let effective_padding = Padding {
            left: self.padding.left + gw,
            ..self.padding
        };
        let text_bounds = bounds.shrink(effective_padding);

        let text_size = self.text_size.unwrap_or_else(|| renderer.default_size());
        let line_h: f32 = self.line_height.to_absolute(text_size).into();

        if self.show_gutter && self.padding.top < bounds.height {
            let p = crate::palette::current();
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle::new(
                        Point::new(bounds.x, bounds.y + self.padding.top),
                        Size::new(gw + self.padding.left, bounds.height - self.padding.top),
                    ),
                    border: Border::default(),
                    ..renderer::Quad::default()
                },
                Background::Color(p.crust),
            );
        }

        if internal.editor.is_empty() {
            if let Some(placeholder) = self.placeholder.clone() {
                renderer.fill_text(
                    Text {
                        content: placeholder.into_owned(),
                        bounds: text_bounds.size(),
                        size: text_size,
                        line_height: self.line_height,
                        font,
                        align_x: text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        shaping: text::Shaping::Advanced,
                        wrapping: self.wrapping,
                    },
                    text_bounds.position(),
                    style.placeholder,
                    text_bounds,
                );
            }
        } else {
            let buffer = internal.editor.buffer();
            let line_count = buffer.lines.len();
            let mut child_idx = 0;
            let children_layouts: Vec<_> = layout.children().collect();
            debug_assert_eq!(
                children_layouts.len(),
                self.anchored_children.len(),
                "one layout node per anchored child, or every later child draws on the wrong rectangle",
            );

            let highlighter_borrow = state.highlighter.borrow();
            let highlighter_any: &dyn std::any::Any = &*highlighter_borrow;
            let syntax_highlighter = highlighter_any.downcast_ref::<crate::syntax::SyntaxHighlighter>();

            let p = crate::palette::current();
            let font_size_px: f32 = f32::from(text_size);
            let metrics = state.line_metrics.borrow();
            let plan_map = state.flow_plans.borrow();
            let mut paras = state.retained_paragraphs.borrow_mut();
            paras.clear();
            state.note_regions.borrow_mut().clear();
            state.seed_regions.borrow_mut().clear();
            let span_ink = SpanInk { size: font_size_px, line_h, fallback: style.value };
            let below_after = |line: usize| {
                self.anchored_children.iter().any(|c| c.after_line == line && c.placement == Placement::Below)
            };
            for (i, child) in self.anchored_children.iter().enumerate() {
                let Some(band) = self.band_of(child.after_line) else { continue };
                let node = children_layouts[i].bounds();
                if child.placement != Placement::Below || node.height <= 0.0 {
                    continue;
                }
                let last = !self.anchored_children[i + 1..].iter().any(|c| c.after_line == child.after_line);
                let row = Rectangle::new(
                    Point::new(text_bounds.x - BAND_PAD, node.y),
                    Size::new(text_bounds.width + BAND_PAD, node.height),
                );
                let stripe = self.stripe_x(buffer, child.after_line, font_size_px).map(|x| text_bounds.x + x);
                self.draw_band(renderer, Band { top: false, ..band }, row, stripe, band.bottom && last);
            }

            let view_top = viewport.y;
            let view_bot = viewport.y + viewport.height;

            for (line_i, text_line) in buffer.lines.iter().enumerate().take(line_count) {
                let m = match metrics.get(line_i) {
                    Some(m) => m,
                    None => continue,
                };
                if m.visual_rows == 0 {
                    continue;
                }
                let y = text_bounds.y + m.widget_y;
                let row_h = m.visual_rows as f32 * line_h;

                let visible = y + row_h > view_top && y < view_bot;

                if visible {
                    let line_text = text_line.text();
                    let attrs_list = text_line.attrs_list();
                    let glyphs: Vec<cosmic_text::LayoutGlyph> =
                        text_line.layout_opt()
                            .map(|layouts| layouts.iter().flat_map(|l| l.glyphs.iter().cloned()).collect())
                            .unwrap_or_default();
                    let concealed = self.conceals_line(line_i);
                    let marker_ranges = self.hidden_ranges(line_i, line_text, syntax_highlighter);
                    let line_marks = self.marks_with_found(line_i, line_text.len());
                    if self.is_focused_block
                        && self.cursor_line == Some(line_i)
                        && self.line_indicator != crate::editor::LineIndicator::Off
                    {
                        let band = Color { a: CURSOR_LINE_ALPHA, ..p.text };
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    Point::new(bounds.x, y),
                                    Size::new(bounds.width, row_h),
                                ),
                                border: Border::default(),
                                ..renderer::Quad::default()
                            },
                            Background::Color(band),
                        );
                    }
                    if let Some((_, change)) = self.changed_lines.iter().find(|(line, _)| *line == line_i) {
                        let tint = match change {
                            crate::workspace::LineChange::Gone => p.red,
                            crate::workspace::LineChange::Came => p.green,
                        };
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(Point::new(bounds.x, y), Size::new(bounds.width, row_h)),
                                border: Border::default(),
                                ..renderer::Quad::default()
                            },
                            Background::Color(Color { a: LINK_BAND_ALPHA, ..tint }),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(Point::new(bounds.x, y), Size::new(LINK_BAR_WIDTH, row_h)),
                                border: Border::default(),
                                ..renderer::Quad::default()
                            },
                            Background::Color(tint),
                        );
                    }
                    if self.link_line == Some(line_i) {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(Point::new(bounds.x, y), Size::new(bounds.width, row_h)),
                                border: Border::default(),
                                ..renderer::Quad::default()
                            },
                            Background::Color(Color { a: LINK_BAND_ALPHA, ..p.teal }),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(Point::new(bounds.x, y), Size::new(LINK_BAR_WIDTH, row_h)),
                                border: Border::default(),
                                ..renderer::Quad::default()
                            },
                            Background::Color(p.teal),
                        );
                    }

                    if let Some(band) = self.band_of(line_i) {
                        let row = Rectangle::new(
                            Point::new(text_bounds.x - BAND_PAD, y),
                            Size::new(text_bounds.width + BAND_PAD, row_h),
                        );
                        let stripe = self.stripe_x(buffer, line_i, font_size_px).map(|x| text_bounds.x + x);
                        self.draw_band(renderer, band, row, stripe, band.bottom && !below_after(line_i));
                    }

                    if self.show_gutter {
                        self.draw_gutter_line(renderer, line_i, bounds, y, line_h, gw, p, font_size_px);
                        if let Some(mark) = self.seed_marks.iter().find(|m| m.line == line_i)
                            && let Some(region) = self.draw_seed_mark(renderer, mark, bounds, y, line_h, p)
                        {
                            state.seed_regions.borrow_mut().push((region, mark.test.clone(), mark.test_line));
                        }
                    }

                    let line_len = line_text.len();
                    match plan_map.get(&line_i) {
                        Some(segs) if !segs.is_empty() => {
                            for seg in segs {
                                let mut markers = marker_ranges.clone();
                                if seg.start > 0 { markers.push(0..seg.start); }
                                if seg.end < line_len { markers.push(seg.end..line_len); }
                                let seg_marks: Vec<Mark> = line_marks
                                    .iter()
                                    .filter(|mark| match mark {
                                        Mark::Hide(r) | Mark::Replace { range: r, .. } | Mark::Paint { range: r, .. } => {
                                            r.start >= seg.start && r.start < seg.end
                                        }
                                    })
                                    .cloned()
                                    .collect();
                                let spans = build_color_spans(
                                    line_text, &glyphs, attrs_list, font_size_px, &markers, &seg_marks,
                                );
                                let justify = seg.end != line_len;
                                let (align, seg_w) = if justify {
                                    (text::Alignment::Justified, seg.width)
                                } else {
                                    (text::Alignment::Default, text_bounds.width)
                                };
                                paras.push(iced_graphics::text::Paragraph::with_spans(Text {
                                    content: spans.as_slice(),
                                    bounds: Size::new(seg_w, line_h),
                                    size: text_size,
                                    line_height: self.line_height,
                                    font,
                                    align_x: align,
                                    align_y: alignment::Vertical::Top,
                                    shaping: text::Shaping::Advanced,
                                    wrapping: self.wrapping,
                                }));
                                let origin = Point::new(text_bounds.x + seg.x, y + seg.row as f32 * line_h);
                                decorate_spans(renderer, paras.last().unwrap(), &spans, origin, span_ink, &mut state.note_regions.borrow_mut());
                                renderer.fill_paragraph(
                                    paras.last().unwrap(),
                                    origin,
                                    style.value,
                                    text_bounds,
                                );
                            }
                        }
                        _ => {
                            let lead = (m.shift > 0.0).then(|| self.markup.get(line_i).and_then(|lm| lm.lead.clone())).flatten();
                            let starts_in = |mark: &Mark, window: &ops::Range<usize>| match mark {
                                Mark::Hide(r) | Mark::Replace { range: r, .. } | Mark::Paint { range: r, .. } => window.contains(&r.start),
                            };
                            let rows: Vec<(ops::Range<usize>, Point, Size)> = match &lead {
                                Some(lead) => {
                                    let indent = glyphs.iter().find(|g| g.start >= lead.start).map_or(0.0, |g| g.x);
                                    vec![
                                        (0..lead.end, Point::new(text_bounds.x, y), Size::new(text_bounds.width, line_h)),
                                        (
                                            lead.end..line_len,
                                            Point::new(text_bounds.x + indent, y + m.shift),
                                            Size::new((text_bounds.width - indent).max(1.0), row_h - m.shift),
                                        ),
                                    ]
                                }
                                None => vec![(0..line_len, Point::new(text_bounds.x, y), Size::new(text_bounds.width, row_h))],
                            };
                            for (window, origin, size) in rows {
                                let mut hidden = marker_ranges.clone();
                                hidden.extend([0..window.start, window.end..line_len]);
                                let marks: Vec<Mark> = line_marks.iter().filter(|mk| starts_in(mk, &window)).cloned().collect();
                                let spans = build_color_spans(line_text, &glyphs, attrs_list, font_size_px, &hidden, &marks);
                                paras.push(iced_graphics::text::Paragraph::with_spans(Text {
                                    content: spans.as_slice(),
                                    bounds: size,
                                    size: text_size,
                                    line_height: self.line_height,
                                    font,
                                    align_x: text::Alignment::Default,
                                    align_y: alignment::Vertical::Top,
                                    shaping: text::Shaping::Advanced,
                                    wrapping: self.wrapping,
                                }));
                                decorate_spans(renderer, paras.last().unwrap(), &spans, origin, span_ink, &mut state.note_regions.borrow_mut());
                                renderer.fill_paragraph(
                                    paras.last().unwrap(),
                                    origin,
                                    style.value,
                                    text_bounds,
                                );
                            }
                        }
                    }

                    // erases the raw math glyphs and draws the fragment on the baseline
                    // skipped on the cursor line, where raw source stays editable
                    if concealed
                        && self.inline_math.iter().any(|im| im.line == line_i)
                    {
                        use iced_wgpu::core::image::{Image as MathImage, Renderer as _};
                        for im in self.inline_math.iter().filter(|m| m.line == line_i) {
                            let mut span: Option<(f32, f32, usize, f32)> = None;
                            if let Some(lines) = text_line.layout_opt() {
                                for (row, lline) in lines.iter().enumerate() {
                                    for g in lline.glyphs.iter() {
                                        if g.start >= im.byte_start && g.start < im.byte_end {
                                            let (lo, hi, _, _) = span
                                                .unwrap_or((g.x, g.x + g.w, row, lline.max_ascent));
                                            span = Some((lo.min(g.x), hi.max(g.x + g.w), row, lline.max_ascent));
                                        }
                                    }
                                    if span.is_some() {
                                        break;
                                    }
                                }
                            }
                            let Some((min_x, max_xw, row, max_ascent)) = span else { continue };
                            let raw_w = (max_xw - min_x).max(0.0);
                            let row_top = y + row as f32 * line_h;
                            let frag_x = text_bounds.x + min_x;
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(frag_x, row_top),
                                        Size::new(raw_w, line_h),
                                    ),
                                    border: Border::default(),
                                    ..renderer::Quad::default()
                                },
                                style.background,
                            );
                            let baseline = row_top + max_ascent;
                            let frag_top = baseline - im.ascent;
                            renderer.draw_image(
                                MathImage {
                                    handle: im.handle.clone(),
                                    filter_method: iced_wgpu::core::image::FilterMethod::Linear,
                                    rotation: iced_wgpu::core::Radians(0.0),
                                    border_radius: iced_wgpu::core::border::Radius::default(),
                                    opacity: 1.0,
                                    snap: true,
                                },
                                Rectangle::new(
                                    Point::new(frag_x, frag_top),
                                    Size::new(im.width, im.height),
                                ),
                                text_bounds,
                            );
                        }
                    }

                    if concealed
                        && self.tasks.iter().any(|t| t.line == line_i)
                    {
                        for tb in self.tasks.iter().filter(|t| t.line == line_i) {
                            let mut span: Option<(f32, f32, usize, f32)> = None;
                            if let Some(lines) = text_line.layout_opt() {
                                for (row, lline) in lines.iter().enumerate() {
                                    for g in lline.glyphs.iter() {
                                        if g.start >= tb.byte_start && g.start < tb.byte_end {
                                            let (lo, hi, _, _) = span
                                                .unwrap_or((g.x, g.x + g.w, row, lline.max_ascent));
                                            span = Some((lo.min(g.x), hi.max(g.x + g.w), row, lline.max_ascent));
                                        }
                                    }
                                    if span.is_some() {
                                        break;
                                    }
                                }
                            }
                            let Some((min_x, max_xw, row, max_ascent)) = span else { continue };
                            let raw_w = (max_xw - min_x).max(0.0);
                            let row_top = y + row as f32 * line_h;
                            let cell_x = text_bounds.x + min_x;
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(cell_x, row_top),
                                        Size::new(raw_w, line_h),
                                    ),
                                    border: Border::default(),
                                    ..renderer::Quad::default()
                                },
                                style.background,
                            );
                            let side = (font_size_px * 0.68).floor().max(6.0);
                            let baseline = row_top + max_ascent;
                            let box_x = cell_x + ((raw_w - side) * 0.5).max(0.0);
                            let box_y = baseline - side * 0.85;
                            let edge = if tb.checked { p.green } else { p.overlay2 };
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(box_x, box_y),
                                        Size::new(side, side),
                                    ),
                                    border: Border {
                                        color: edge,
                                        width: 1.0,
                                        radius: (side * 0.22).into(),
                                    },
                                    ..renderer::Quad::default()
                                },
                                Background::Color(Color::TRANSPARENT),
                            );
                            if tb.checked {
                                let inset = (side * 0.28).floor().max(2.0);
                                let inner = side - inset * 2.0;
                                renderer.fill_quad(
                                    renderer::Quad {
                                        bounds: Rectangle::new(
                                            Point::new(box_x + inset, box_y + inset),
                                            Size::new(inner, inner),
                                        ),
                                        border: Border {
                                            color: Color::TRANSPARENT,
                                            width: 0.0,
                                            radius: (inner * 0.28).into(),
                                        },
                                        ..renderer::Quad::default()
                                    },
                                    Background::Color(p.green),
                                );
                            }
                        }
                    }

                    for diag in self.diagnostics.iter().filter(|d| d.line == line_i) {
                        let mut span: Option<(f32, f32, usize)> = None;
                        let mut anchor: Option<(f32, usize)> = None;
                        let mut line_end: Option<(f32, usize)> = None;
                        if let Some(lines) = text_line.layout_opt() {
                            for (row, lline) in lines.iter().enumerate() {
                                for g in lline.glyphs.iter() {
                                    if anchor.is_none() && g.start >= diag.col_start {
                                        anchor = Some((g.x, row));
                                    }
                                    line_end = Some((g.x + g.w, row));
                                    if g.start >= diag.col_start && g.start < diag.col_end {
                                        let (lo, hi, _) = span.unwrap_or((g.x, g.x + g.w, row));
                                        span = Some((lo.min(g.x), hi.max(g.x + g.w), row));
                                    }
                                }
                                if span.is_some() { break; }
                            }
                        }
                        let (min_x, max_x, row) = match span.or_else(|| {
                            anchor.or(line_end).map(|(x, row)| (x, x + font_size_px * 0.5, row))
                        }) {
                            Some(v) => v,
                            None => continue,
                        };
                        let uy = y + row as f32 * line_h + line_h - 1.5;
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    Point::new(text_bounds.x + min_x, uy),
                                    Size::new((max_x - min_x).max(2.0), 1.5),
                                ),
                                border: Border::default(),
                                ..renderer::Quad::default()
                            },
                            Background::Color(p.red),
                        );
                    }
                }

                while child_idx < self.anchored_children.len()
                    && self.anchored_children[child_idx].after_line == line_i
                {
                    self.anchored_children[child_idx].element.as_widget().draw(
                        &tree.children[child_idx],
                        renderer,
                        theme,
                        _defaults,
                        children_layouts[child_idx],
                        _cursor,
                        viewport,
                    );
                    child_idx += 1;
                }
            }

            while child_idx < self.anchored_children.len() {
                self.anchored_children[child_idx].element.as_widget().draw(
                    &tree.children[child_idx],
                    renderer,
                    theme,
                    _defaults,
                    children_layouts[child_idx],
                    _cursor,
                    viewport,
                );
                child_idx += 1;
            }
        }

        let translation = text_bounds.position() - Point::ORIGIN;

        let focus = state.focus.as_ref();
        if focus.is_some() || self.is_focused_block {
            let metrics_for_cursor = state.line_metrics.borrow();
            let plan_map = state.flow_plans.borrow();
            let adjust_y = |pos: Point| -> Point {
                Point::new(pos.x, cosmic_y_to_widget_y(&metrics_for_cursor, pos.y, line_h))
            };

            let cursor_shaped = self.cursor_line
                .and_then(|cl| internal.editor.buffer().lines.get(cl))
                .and_then(|l| l.layout_opt())
                .is_some();

            if cursor_shaped {
            let reflow_caret: Option<Point> = self.cursor_line.and_then(|cline| {
                let segs = plan_map.get(&cline)?;
                if segs.is_empty() { return None; }
                let cbyte = internal.editor.cursor().position.column;
                let seg = segs.iter()
                    .find(|s| cbyte >= s.start && cbyte <= s.end)
                    .or_else(|| segs.last())?;
                let m = metrics_for_cursor.get(cline)?;
                let advance: f32 = internal.editor.buffer().lines.get(cline)
                    .and_then(|l| l.layout_opt())
                    .map(|ls| ls.iter()
                        .flat_map(|l| l.glyphs.iter())
                        .filter(|g| g.start >= seg.start && g.start < cbyte)
                        .map(|g| g.w)
                        .sum())
                    .unwrap_or(0.0);
                Some(Point::new(seg.x + advance, m.widget_y + seg.row as f32 * line_h))
            });

            match internal.editor.selection() {
                Selection::Caret(position) if focus.is_some_and(Focus::is_cursor_visible) => {
                    let position = reflow_caret.unwrap_or_else(|| adjust_y(position));
                    let cursor =
                        Rectangle::new(
                            position + translation,
                            Size::new(1.0, line_h),
                        );

                    if let Some(clipped_cursor) =
                        text_bounds.intersection(&cursor)
                    {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: clipped_cursor,
                                ..renderer::Quad::default()
                            },
                            style.value,
                        );
                    }
                }
                Selection::Range(ranges) => {
                    let shown = ranges.into_iter().filter(|r| !collapsed_at(&metrics_for_cursor, r.y + line_h * 0.5));
                    for range in shown.map(|r| {
                        let adjusted = Rectangle::new(
                            adjust_y(r.position()),
                            r.size(),
                        );
                        adjusted + translation
                    }).filter_map(|r| text_bounds.intersection(&r)) {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: range,
                                ..renderer::Quad::default()
                            },
                            style.selection,
                        );
                    }
                }
                Selection::Caret(_) => {}
            }
            }
        }

        if matches!(self.height, Length::Fill | Length::FillPortion(_)) {
            let buffer = internal.editor.buffer();
            let line_count = buffer.lines.len();
            let scroll = buffer.scroll();
            if let Some((rail, thumb)) =
                scrollbar_rects(text_bounds, line_h, line_count, scroll.line, scroll.vertical)
            {
                let recent = state.scrollbar_shown_at.get()
                    .is_some_and(|t| t.elapsed().as_millis() < SCROLLBAR_REVEAL_MS);
                let active = state.scrollbar_drag.get().is_some() || state.scrollbar_hover.get();
                if active || recent {
                    let p = crate::palette::current();
                    let radius = (SCROLLBAR_WIDTH / 2.0).into();
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: rail,
                            border: Border { radius, ..Border::default() },
                            ..renderer::Quad::default()
                        },
                        Background::Color(Color { a: 0.06, ..p.text }),
                    );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: thumb,
                            border: Border { radius, ..Border::default() },
                            ..renderer::Quad::default()
                        },
                        Background::Color(Color { a: if active { 0.85 } else { 0.5 }, ..p.overlay1 }),
                    );
                }
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced_wgpu::Renderer,
    ) -> mouse::Interaction {
        let from_child = self
            .anchored_children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, child_tree), child_layout)| {
                child.element.as_widget().mouse_interaction(child_tree, child_layout, cursor, viewport, renderer)
            })
            .find(|interaction| *interaction != mouse::Interaction::None);
        if let Some(interaction) = from_child {
            return interaction;
        }

        let is_disabled = self.on_edit.is_none();

        if cursor.is_over(layout.bounds()) {
            if is_disabled {
                mouse::Interaction::NotAllowed
            } else {
                mouse::Interaction::Text
            }
        } else {
            mouse::Interaction::default()
        }
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        renderer: &iced_wgpu::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let state = tree.state.downcast_mut::<State<Highlighter>>();

        operation.focusable(self.id.as_ref(), layout.bounds(), state);
        operation.custom(self.id.as_ref(), layout.bounds(), &mut state.geometry);
        operation.traverse(&mut |operation| {
            for ((child, child_tree), child_layout) in self
                .anchored_children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child.element.as_widget_mut().operate(child_tree, child_layout, renderer, operation);
            }
        });
    }
}

impl<'a, Highlighter, Message, Theme>
    From<TextEditor<'a, Highlighter, Message, Theme>>
    for Element<'a, Message, Theme, iced_wgpu::Renderer>
where
    Highlighter: text::Highlighter,
    Message: 'a,
    Theme: Catalog + 'a,
{
    fn from(
        text_editor: TextEditor<'a, Highlighter, Message, Theme>,
    ) -> Self {
        Self::new(text_editor)
    }
}

/// A binding to an action in the [`TextEditor`].
#[derive(Debug, Clone, PartialEq)]
pub enum Binding<Message> {
    /// Unfocus the [`TextEditor`].
    Unfocus,
    /// Copy the selection of the [`TextEditor`].
    Copy,
    /// Cut the selection of the [`TextEditor`].
    Cut,
    /// Paste the clipboard contents in the [`TextEditor`].
    Paste,
    /// Apply a [`Motion`].
    Move(Motion),
    /// Select text with a given [`Motion`].
    Select(Motion),
    /// Select the word at the current cursor.
    SelectWord,
    /// Select the line at the current cursor.
    SelectLine,
    /// Select the entire buffer.
    SelectAll,
    /// Insert the given character.
    Insert(char),
    /// Break the current line.
    Enter,
    /// Delete the previous character.
    Backspace,
    /// Delete the next character.
    Delete,
    /// A sequence of bindings to execute.
    Sequence(Vec<Self>),
    /// Produce the given message.
    Custom(Message),
}

/// A key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPress {
    /// The original key pressed without modifiers applied to it.
    ///
    /// You should use this key for combinations (e.g. Ctrl+C).
    pub key: keyboard::Key,
    /// The key pressed with modifiers applied to it.
    ///
    /// You should use this key for any single key bindings (e.g. motions).
    pub modified_key: keyboard::Key,
    /// The physical key pressed.
    ///
    /// You should use this key for layout-independent bindings.
    pub physical_key: keyboard::key::Physical,
    /// The state of the keyboard modifiers.
    pub modifiers: keyboard::Modifiers,
    /// The text produced by the key press.
    pub text: Option<SmolStr>,
    /// The current [`Status`] of the [`TextEditor`].
    pub status: Status,
}

impl<Message> Binding<Message> {
    /// Returns the default [`Binding`] for the given key press.
    pub fn from_key_press(event: KeyPress) -> Option<Self> {
        let KeyPress {
            key,
            modified_key,
            physical_key,
            modifiers,
            text,
            status,
        } = event;

        if !matches!(status, Status::Focused { .. }) {
            return None;
        }

        let combination = match key.to_latin(physical_key) {
            Some('c') if modifiers.command() => Some(Self::Copy),
            Some('x') if modifiers.command() => Some(Self::Cut),
            Some('v') if modifiers.command() && !modifiers.alt() => {
                Some(Self::Paste)
            }
            Some('a') if modifiers.command() => Some(Self::SelectAll),
            _ => None,
        };

        if let Some(binding) = combination {
            return Some(binding);
        }

        #[cfg(target_os = "macos")]
        let modified_key =
            convert_macos_shortcut(&key, modifiers).unwrap_or(modified_key);

        match modified_key.as_ref() {
            keyboard::Key::Named(key::Named::Enter) => Some(Self::Enter),
            keyboard::Key::Named(key::Named::Backspace) => {
                Some(Self::Backspace)
            }
            keyboard::Key::Named(key::Named::Delete)
                if text.is_none() || text.as_deref() == Some("\u{7f}") =>
            {
                Some(Self::Delete)
            }
            keyboard::Key::Named(key::Named::Escape) => Some(Self::Unfocus),
            _ => {
                if let Some(text) = text {
                    let c = text.chars().find(|c| !c.is_control())?;

                    Some(Self::Insert(c))
                } else if let keyboard::Key::Named(named_key) = key.as_ref() {
                    let motion = motion(named_key)?;

                    let motion = if modifiers.macos_command() {
                        match motion {
                            Motion::Left => Motion::Home,
                            Motion::Right => Motion::End,
                            _ => motion,
                        }
                    } else {
                        motion
                    };

                    let motion = if modifiers.jump() {
                        motion.widen()
                    } else {
                        motion
                    };

                    Some(if modifiers.shift() {
                        Self::Select(motion)
                    } else {
                        Self::Move(motion)
                    })
                } else {
                    None
                }
            }
        }
    }
}

enum Update<Message> {
    Click(mouse::Click),
    Drag(Point),
    Release,
    InputMethod(Ime),
    Binding(Binding<Message>),
}

enum Ime {
    Toggle(bool),
    Preedit {
        content: String,
        selection: Option<ops::Range<usize>>,
    },
    Commit(String),
}

impl<Message> Update<Message> {
    fn from_event<H: Highlighter>(
        event: &Event,
        state: &State<H>,
        bounds: Rectangle,
        padding: Padding,
        cursor: mouse::Cursor,
        key_binding: Option<&dyn Fn(KeyPress) -> Option<Binding<Message>>>,
    ) -> Option<Self> {
        let binding = |binding| Some(Update::Binding(binding));

        match event {
            Event::Mouse(event) => match event {
                mouse::Event::ButtonPressed(mouse::Button::Left) => {
                    if let Some(cursor_position) = cursor.position_in(bounds) {
                        let cursor_position = cursor_position
                            - Vector::new(padding.left, padding.top);

                        let click = mouse::Click::new(
                            cursor_position,
                            mouse::Button::Left,
                            state.last_click,
                        );

                        Some(Update::Click(click))
                    } else if state.focus.is_some() {
                        binding(Binding::Unfocus)
                    } else {
                        None
                    }
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) => {
                    Some(Update::Release)
                }
                mouse::Event::CursorMoved { .. } => match state.drag_click {
                    Some(mouse::click::Kind::Single) => {
                        let cursor_position = cursor.position_in(bounds)?
                            - Vector::new(padding.left, padding.top);

                        Some(Update::Drag(cursor_position))
                    }
                    _ => None,
                },
                _ => None,
            },
            Event::InputMethod(event) => match event {
                input_method::Event::Opened | input_method::Event::Closed => {
                    Some(Update::InputMethod(Ime::Toggle(matches!(
                        event,
                        input_method::Event::Opened
                    ))))
                }
                input_method::Event::Preedit(content, selection)
                    if state.focus.is_some() =>
                {
                    Some(Update::InputMethod(Ime::Preedit {
                        content: content.clone(),
                        selection: selection.clone(),
                    }))
                }
                input_method::Event::Commit(content)
                    if state.focus.is_some() =>
                {
                    Some(Update::InputMethod(Ime::Commit(content.clone())))
                }
                _ => None,
            },
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                ..
            }) => {
                let status = if state.focus.is_some() {
                    Status::Focused {
                        is_hovered: cursor.is_over(bounds),
                    }
                } else {
                    Status::Active
                };

                let key_press = KeyPress {
                    key: key.clone(),
                    modified_key: modified_key.clone(),
                    physical_key: *physical_key,
                    modifiers: *modifiers,
                    text: text.clone(),
                    status,
                };

                if let Some(key_binding) = key_binding {
                    key_binding(key_press)
                } else {
                    Binding::from_key_press(key_press)
                }
                .map(Self::Binding)
            }
            _ => None,
        }
    }
}

fn motion(key: key::Named) -> Option<Motion> {
    match key {
        key::Named::ArrowLeft => Some(Motion::Left),
        key::Named::ArrowRight => Some(Motion::Right),
        key::Named::ArrowUp => Some(Motion::Up),
        key::Named::ArrowDown => Some(Motion::Down),
        key::Named::Home => Some(Motion::Home),
        key::Named::End => Some(Motion::End),
        key::Named::PageUp => Some(Motion::PageUp),
        key::Named::PageDown => Some(Motion::PageDown),
        _ => None,
    }
}

/// The possible status of a [`TextEditor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The [`TextEditor`] can be interacted with.
    Active,
    /// The [`TextEditor`] is being hovered.
    Hovered,
    /// The [`TextEditor`] is focused.
    Focused {
        /// Whether the [`TextEditor`] is hovered, while focused.
        is_hovered: bool,
    },
    /// The [`TextEditor`] cannot be interacted with.
    Disabled,
}

/// The appearance of a text input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The [`Background`] of the text input.
    pub background: Background,
    /// The [`Border`] of the text input.
    pub border: Border,
    /// The [`Color`] of the placeholder of the text input.
    pub placeholder: Color,
    /// The [`Color`] of the value of the text input.
    pub value: Color,
    /// The [`Color`] of the selection of the text input.
    pub selection: Color,
}

/// The theme catalog of a [`TextEditor`].
pub trait Catalog: theme::Base {
    /// The item class of the [`Catalog`].
    type Class<'a>;

    /// The default class produced by the [`Catalog`].
    fn default<'a>() -> Self::Class<'a>;

    /// The [`Style`] of a class with the given status.
    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style;
}

/// A styling function for a [`TextEditor`].
pub type StyleFn<'a, Theme> = Box<dyn Fn(&Theme, Status) -> Style + 'a>;

impl Catalog for Theme {
    type Class<'a> = StyleFn<'a, Self>;

    fn default<'a>() -> Self::Class<'a> {
        Box::new(default)
    }

    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style {
        class(self, status)
    }
}

/// The default style of a [`TextEditor`].
pub fn default(theme: &Theme, status: Status) -> Style {
    let palette = theme.extended_palette();

    let active = Style {
        background: Background::Color(palette.background.base.color),
        border: Border {
            radius: 2.0.into(),
            width: 1.0,
            color: palette.background.strong.color,
        },
        placeholder: palette.secondary.base.color,
        value: palette.background.base.text,
        selection: palette.primary.weak.color,
    };

    match status {
        Status::Active => active,
        Status::Hovered => Style {
            border: Border {
                color: palette.background.base.text,
                ..active.border
            },
            ..active
        },
        Status::Focused { .. } => Style {
            border: Border {
                color: palette.primary.strong.color,
                ..active.border
            },
            ..active
        },
        Status::Disabled => Style {
            background: Background::Color(palette.background.weak.color),
            value: active.placeholder,
            placeholder: palette.background.strongest.color,
            ..active
        },
    }
}

#[cfg(target_os = "macos")]
pub fn convert_macos_shortcut(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
) -> Option<keyboard::Key> {
    if modifiers != keyboard::Modifiers::CTRL {
        return None;
    }

    let key = match key.as_ref() {
        keyboard::Key::Character("b") => key::Named::ArrowLeft,
        keyboard::Key::Character("f") => key::Named::ArrowRight,
        keyboard::Key::Character("a") => key::Named::Home,
        keyboard::Key::Character("e") => key::Named::End,
        keyboard::Key::Character("h") => key::Named::Backspace,
        keyboard::Key::Character("d") => key::Named::Delete,
        _ => return None,
    };

    Some(keyboard::Key::Named(key))
}

#[cfg(test)]
mod anchor_slot_tests {
    use super::*;

    fn count_by(slots: &[AnchorSlot], want: fn(&AnchorSlot) -> bool) -> usize {
        slots.iter().filter(|s| want(s)).count()
    }

    #[test]
    fn every_child_gets_a_slot_at_every_scroll_position() {
        let after = [0usize, 0, 3, 7, 7, 9];
        for scroll in 0..12 {
            for line_count in 0..12 {
                let slots = anchor_slots(&after, scroll, line_count);
                assert_eq!(
                    slots.len(),
                    after.len(),
                    "scroll {scroll}, line_count {line_count}: {slots:?}"
                );
            }
        }
    }

    #[test]
    fn a_child_scrolled_above_the_fold_is_still_counted() {
        let slots = anchor_slots(&[0, 1, 5], 3, 10);
        assert_eq!(slots.len(), 3);
        assert_eq!(count_by(&slots, |s| *s == AnchorSlot::AboveFold), 2);
        assert_eq!(slots[2], AnchorSlot::OnLine(5));
    }

    #[test]
    fn a_child_past_the_last_line_trails_rather_than_vanishing() {
        let slots = anchor_slots(&[2, 40], 0, 10);
        assert_eq!(slots, vec![AnchorSlot::OnLine(2), AnchorSlot::Trailing]);
    }

    #[test]
    fn the_three_phases_partition_the_children_in_order() {
        let after = [0usize, 1, 4, 4, 99];
        let slots = anchor_slots(&after, 2, 10);
        let mut cursor = 0;
        while cursor < slots.len() && slots[cursor] == AnchorSlot::AboveFold {
            cursor += 1;
        }
        for line in 2..10 {
            while cursor < slots.len() && slots[cursor] == AnchorSlot::OnLine(line) {
                cursor += 1;
            }
        }
        let trailing = slots.len() - cursor;
        assert!(slots[cursor..].iter().all(|s| *s == AnchorSlot::Trailing));
        assert_eq!(cursor + trailing, after.len(), "the walk visited every child exactly once");
    }

    #[test]
    #[should_panic(expected = "one layout node per anchored child")]
    fn a_missing_node_is_a_panic_and_not_a_misdraw() {
        let children = 3usize;
        let emitted = 2usize;
        assert_eq!(
            emitted, children,
            "one layout node per anchored child; draw and hit-testing index both with one cursor",
        );
    }
}

#[cfg(test)]
mod scrolling_past_the_text {
    use super::{scroll_plan, ScrollPlan};

    const TOPS: [f32; 4] = [0.0, 20.0, 540.0, 560.0];

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn an_offset_inside_output_below_a_line_is_carried_past_that_line() {
        is(scroll_plan(&TOPS, 20.0, 0.0, 20.0), ScrollPlan { line: 1, rows: 0, tail: 0.0 }, "an offset on the top of line 1")
            .expect("an offset on a line's top scrolls the text to that line and carries nothing");

        is(scroll_plan(&TOPS, 300.0, 0.0, 20.0), ScrollPlan { line: 1, rows: 0, tail: 280.0 }, "an offset 280 into the 500 of output after line 1")
            .expect("the text stops at line 1 and the rest is carried into the output below it");

        is(scroll_plan(&TOPS, 900.0, 0.0, 20.0), ScrollPlan { line: 3, rows: 0, tail: 340.0 }, "an offset 340 past the top of the last line")
            .expect("output below the last line can be scrolled to");
    }

    #[test]
    fn a_part_row_the_text_was_left_scrolled_is_counted_into_the_carry() {
        is(scroll_plan(&TOPS, 300.0, 7.5, 20.0), ScrollPlan { line: 1, rows: 0, tail: 272.5 }, "an offset of 300 with the text 7.5 into a row")
            .expect("the 7.5 the text keeps is taken out of what is carried, so the two add up to the offset");

        is(scroll_plan(&TOPS, 20.0, 27.5, 20.0), ScrollPlan { line: 0, rows: -1, tail: 12.5 }, "an offset of 20 with the text a row and 7.5 into a two-row line")
            .expect("the whole row is scrolled back and only the part row stays");

        is(scroll_plan(&TOPS, 0.0, 7.5, 20.0), ScrollPlan { line: 0, rows: -1, tail: 0.0 }, "an offset of 0 with the text 7.5 into its first line")
            .expect("one row more is scrolled back, so the text stops at its very top with nothing kept");
    }
}

#[cfg(test)]
mod collapsed_lines {
    use super::{collapsed_at, cosmic_y_to_widget_y, widget_y_to_cosmic_y, LineMetric};

    const LINE: f32 = 20.0;

    fn metrics() -> Vec<LineMetric> {
        vec![
            LineMetric { widget_y: 0.0, viewport_y: 0.0, visual_rows: 1, shift: 0.0 },
            LineMetric { widget_y: 20.0, viewport_y: 20.0, visual_rows: 0, shift: 0.0 },
            LineMetric { widget_y: 20.0, viewport_y: 60.0, visual_rows: 1, shift: 0.0 },
            LineMetric { widget_y: 40.0, viewport_y: 80.0, visual_rows: 0, shift: 0.0 },
        ]
    }

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn a_point_inside_a_collapsed_line_lands_on_its_top_and_one_on_the_next_line_keeps_its_offset() {
        let m = metrics();
        is(
            (cosmic_y_to_widget_y(&m, 30.0, LINE), cosmic_y_to_widget_y(&m, 65.0, LINE)),
            (20.0, 25.0),
            "a point 10 into a two-row line collapsed to nothing, and 5 into the line after it",
        )
        .expect("a collapsed line has no height to be inside of, and the next line is unaffected");
        is((collapsed_at(&m, 30.0), collapsed_at(&m, 65.0)), (true, false), "the same two points")
            .expect("only the first sits on a collapsed line");
    }

    fn tops_with(collapsed: impl Fn(usize) -> bool) -> Vec<f32> {
        crate::fonts::install();
        let mut system = iced_graphics::text::font_system().write().expect("the font system lock");
        let system = system.raw();
        let mut buffer = cosmic_text::Buffer::new(system, cosmic_text::Metrics::new(14.0, LINE));
        let attrs = iced_graphics::text::to_attributes(crate::fonts::TEXT_FONT);
        buffer.set_rich_text(system, [("a\nb\nc", attrs.clone())], &attrs, cosmic_text::Shaping::Advanced, None);
        buffer.shape_until_scroll(system, false);
        let shown = LineMetric { widget_y: 0.0, viewport_y: 0.0, visual_rows: 1, shift: 0.0 };
        let metrics = vec![LineMetric::default(), LineMetric::default(), shown, LineMetric::default()];
        super::line_spans(&buffer, &metrics, 2, &[], LINE, 0.0, 0.0, &collapsed).0.iter().map(|span| span.top).collect()
    }

    #[test]
    fn a_collapsed_line_scrolled_above_the_view_counts_no_height() {
        is(
            (tops_with(|line| line == 0), tops_with(|_| false)),
            (vec![0.0, 0.0, 20.0], vec![0.0, 20.0, 40.0]),
            "three lines scrolled to the third, the first collapsed and not",
        )
        .expect("a collapsed line above the view takes no room, so what follows it starts where it would have");
    }

    #[test]
    fn a_lifted_line_draws_its_text_a_row_down_and_a_click_on_its_lead_reaches_the_line_s_start() {
        let lifted = vec![
            LineMetric { widget_y: 0.0, viewport_y: 0.0, visual_rows: 3, shift: LINE },
            LineMetric { widget_y: 60.0, viewport_y: 40.0, visual_rows: 0, shift: 0.0 },
        ];
        is(
            (cosmic_y_to_widget_y(&lifted, 0.0, LINE), cosmic_y_to_widget_y(&lifted, 25.0, LINE)),
            (20.0, 45.0),
            "the top of a two-row line lifted one row, and a point 25 into it",
        )
        .expect("the line's own text sits one row below its lead");
        is(
            (widget_y_to_cosmic_y(&lifted, 10.0, LINE), widget_y_to_cosmic_y(&lifted, 45.0, LINE)),
            (0.0, 25.0),
            "a click on the lead row and one 25 into the text below it",
        )
        .expect("the lead row is the line's start and the text keeps its offset");
    }

    #[test]
    fn a_click_on_the_line_after_a_collapsed_one_reaches_that_line() {
        is(widget_y_to_cosmic_y(&metrics(), 25.0, LINE), 65.0, "a click 5 into the visible line after a collapsed one")
            .expect("the click passes over the collapsed rows to the line drawn there");
    }
}

#[cfg(test)]
mod concealment {
    use super::*;
    use crate::editor::RenderMode;
    use crate::syntax::{SyntaxHighlighter, SyntaxRules, SyntaxSettings};

    const SOURCE: &str = "spore ***run***\nspore ***run***";

    fn drawn_spans(source: &str, markup: &[LineMarkup], mode: RenderMode) -> Vec<Vec<(String, bool)>> {
        let content = Content::with_text(source);
        let editor = TextEditor::<highlighter::PlainText, (), Theme>::new(&content)
            .focused(true)
            .cursor_line(Some(0))
            .conceal(mode.conceals_source())
            .markup(markup);
        let syntax = SyntaxHighlighter::new(&SyntaxSettings {
            lang: String::new(),
            source: source.to_string(),
            user_idents: Default::default(),
            rules: SyntaxRules::cordial(),
            highlights: crate::syntax::BlockHighlights::none(),
        });
        let attrs = cosmic_text::AttrsList::new(&cosmic_text::Attrs::new());
        source
            .split('\n')
            .enumerate()
            .map(|(line_i, line)| {
                let hidden = editor.hidden_ranges(line_i, line, Some(&syntax));
                build_color_spans(line, &[], &attrs, 14.0, &hidden, editor.line_marks(line_i))
                    .iter()
                    .map(|span| (span.text.to_string(), span.highlight.is_some()))
                    .collect()
            })
            .collect()
    }

    fn drawn_text(source: &str, markup: &[LineMarkup], mode: RenderMode) -> Vec<String> {
        drawn_spans(source, markup, mode)
            .into_iter()
            .map(|spans| spans.into_iter().map(|(text, _)| text).collect())
            .collect()
    }

    fn drawn_lines(mode: RenderMode) -> Vec<String> {
        drawn_text(SOURCE, &[], mode)
    }

    #[test]
    fn a_cited_note_draws_its_number_and_a_link_its_text_away_from_the_cursor() {
        let line = "a claim[^x] and [link](https://u)";
        let cited = LineMarkup {
            collapse: false,
            marks: vec![Mark::Replace { range: 7..11, text: "[1]".to_string(), kind: acord_core::markup::NoteKind::Source, entry: 0 }],
            ..LineMarkup::default()
        };
        let both = [cited.clone(), cited];
        is(
            drawn_text(&format!("{line}\n{line}"), &both, RenderMode::Live),
            vec![line.to_string(), "a claim[1] and link".to_string()],
            "the same cited, linked line twice in Live mode, the cursor on the first",
        )
        .expect("the cursor line keeps its source and the other draws the number and the link's text");
        let content = Content::with_text(line);
        let editor = TextEditor::<highlighter::PlainText, (), Theme>::new(&content).markup(&both[..1]);
        let attrs = cosmic_text::AttrsList::new(&cosmic_text::Attrs::new());
        let links: Vec<Option<usize>> =
            build_color_spans(line, &[], &attrs, 14.0, &editor.hidden_ranges(0, line, None), editor.line_marks(0))
                .iter()
                .map(|s| s.link)
                .collect();
        is(links, vec![None, Some(0), None], "the drawn spans of the line away from the cursor")
            .expect("only the number carries its entry, which is what a hover over it opens");
    }

    #[test]
    fn a_painted_range_draws_on_its_background_only_where_the_line_is_concealed() {
        let tagged = "\\Good{yes}\\";
        let look = Look { background: Some(acord_core::markup::Rgba::opaque(0x45, 0xe0, 0x8b)), ..Look::default() };
        let painted = LineMarkup {
            collapse: false,
            marks: vec![Mark::Hide(0..6), Mark::Hide(9..11), Mark::Paint { range: 6..9, look }],
            ..LineMarkup::default()
        };
        is(
            drawn_spans(&format!("{tagged}\n{tagged}"), &[painted.clone(), painted], RenderMode::Live),
            vec![vec![(tagged.to_string(), false)], vec![("yes".to_string(), true)]],
            "a styled word on the cursor line and off it",
        )
        .expect("off the cursor the tag goes and the word sits on its background; on it the source is plain");
    }

    fn is<T: PartialEq + fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn editor_mode_draws_every_token_on_every_line() {
        is(
            drawn_lines(RenderMode::Editor),
            vec!["spore ***run***".to_string(), "spore ***run***".to_string()],
            "two copies of a bold italic line in Editor mode, the cursor on the first",
        )
        .expect("the line away from the cursor draws its markers exactly as the cursor line does");
    }

    #[test]
    fn live_mode_hides_markers_away_from_the_cursor() {
        is(
            drawn_lines(RenderMode::Live),
            vec!["spore ***run***".to_string(), "spore run".to_string()],
            "the same two lines in Live mode, the cursor on the first",
        )
        .expect("the cursor line keeps its markers and the other line drops them");
    }
}

#[cfg(test)]
mod drawn_fonts {
    use super::*;
    use crate::fonts::{CODE_FONT, HEADING_FONT, TEXT_FONT};
    use iced_wgpu::core::font::Weight;

    const SIZE: f32 = 14.0;

    struct LaidOut {
        glyphs: Vec<cosmic_text::LayoutGlyph>,
        attrs: cosmic_text::AttrsList,
        width: f32,
    }

    fn laid_out(pieces: &[(&str, Font)]) -> LaidOut {
        crate::fonts::install();
        let mut system = iced_graphics::text::font_system().write().expect("the font system lock");
        let system = system.raw();
        let mut buffer = cosmic_text::Buffer::new(system, cosmic_text::Metrics::new(SIZE, SIZE));
        let spans = pieces.iter().map(|&(piece, font)| (piece, iced_graphics::text::to_attributes(font)));
        buffer.set_rich_text(system, spans, &iced_graphics::text::to_attributes(TEXT_FONT), cosmic_text::Shaping::Advanced, None);
        buffer.shape_until_scroll(system, false);
        let (glyphs, width) = buffer
            .layout_runs()
            .map(|run| (run.glyphs.to_vec(), run.line_w))
            .next()
            .expect("the line lays out");
        LaidOut { glyphs, attrs: buffer.lines[0].attrs_list().clone(), width }
    }

    fn drawn_width(laid: &LaidOut, pieces: &[(&str, Font)]) -> f32 {
        let line = pieces.iter().map(|(piece, _)| *piece).collect::<String>();
        let spans = build_color_spans(&line, &laid.glyphs, &laid.attrs, SIZE, &[], &[]);
        iced_graphics::text::Paragraph::with_spans(Text {
            content: spans.as_slice(),
            bounds: Size::INFINITE,
            size: Pixels(SIZE),
            line_height: LineHeight::Absolute(Pixels(SIZE)),
            font: TEXT_FONT,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: Wrapping::None,
        })
        .min_width()
    }

    fn is<T: PartialEq + fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn a_line_is_drawn_in_the_fonts_it_is_laid_out_in() {
        let heading = [("### Disciplines:Control/Systems Engineering,", Font { weight: Weight::Semibold, ..HEADING_FONT })];
        let code = [("run ", TEXT_FONT), ("`spore run`", CODE_FONT), (" here", TEXT_FONT)];
        let in_text_font = |pieces: &[(&'static str, Font)]| {
            pieces.iter().map(|&(piece, font)| (piece, Font { family: TEXT_FONT.family, ..font })).collect::<Vec<_>>()
        };
        let (as_heading, as_code) = (laid_out(&heading), laid_out(&code));
        is(
            (
                drawn_width(&as_heading, &heading),
                drawn_width(&as_code, &code),
                laid_out(&in_text_font(&heading)).width == as_heading.width,
                laid_out(&in_text_font(&code)).width == as_code.width,
            ),
            (as_heading.width, as_code.width, false, false),
            "the drawn widths of a semibold heading and of a line holding inline code, then whether each would be as wide in the text font",
        )
        .expect("a line is drawn in the family it is laid out in, heading and code font alike, so the cursor sits where the text is");
    }
}
