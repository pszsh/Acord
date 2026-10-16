use acord_core::interp::{Act, Lead, NodeAction, Role, Tree, TreeNode};
use iced_graphics::text::Paragraph;
use iced_wgpu::core::text::{self, LineHeight, Paragraph as _, Shaping, Wrapping};
use iced_wgpu::core::{
    alignment, mouse, Background, Border, Color, Element, Event, Length, Padding, Pixels,
    Point, Rectangle, Shadow, Size, Theme,
};
use iced_nodegraph::{
    default_edge_style, default_graph_style, default_node_style, node_pin, EdgeStatus, EdgeStyle,
    FocusOptions, FocusTarget, GraphStyle, Indexed, NodeGraph, NodeStatus, NodeStyle, Pattern,
    PinDirection, PinRef, PinSide,
};
use iced_wgpu::core::widget::{Id as WidgetId, Operation};
use iced_widget::canvas;
use iced_widget::container;
use iced_widget::Space;

use crate::oklab;
use crate::palette;

const BASE_FONT: f32 = 13.0;
const SPINE_X: f32 = 8.0;
const WIDTH_SLACK: f32 = 16.0;
const BRANCH_MORE: &str = "\u{251C}\u{2500} ";
const BRANCH_LAST: &str = "\u{2514}\u{2500} ";
const BRANCH_FIRST: &str = "\u{250C}\u{2500} ";
const MARKER_OPEN: &str = "\u{25BE} ";
const MARKER_FOLDED: &str = "\u{25B8} ";
const ELLIPSIS: char = '\u{2026}';
const MARK_ALPHA: f32 = 0.16;

fn node_height(font_size: f32) -> f32 { font_size * (20.0 / BASE_FONT) }
fn indent_px(font_size: f32) -> f32 { font_size * (20.0 / BASE_FONT) }
fn branch_inset(font_size: f32) -> f32 { font_size * (12.0 / BASE_FONT) }
fn glyph_width(font_size: f32) -> f32 { font_size * crate::fonts::CODE_ADVANCE }
const WIDGET_INNER_PADDING: Padding = Padding {
    top: 4.0,
    right: 8.0,
    bottom: 4.0,
    left: 8.0,
};
const WIDGET_OUTER_PADDING: Padding = Padding {
    top: 2.0,
    right: 0.0,
    bottom: 2.0,
    left: 8.0,
};

#[derive(Debug, Clone)]
pub enum TreeMessage {
    Toggle(Vec<usize>),
    Act(Act),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fold {
    Leaf,
    Open,
    Folded(usize),
}

struct Row {
    path: Vec<usize>,
    spines: Vec<bool>,
    branch: &'static str,
    fold: Fold,
    key: String,
    lines: Vec<String>,
    role: Role,
    tail: String,
    marked: bool,
    on_click: Option<Act>,
    on_double: Option<Act>,
}

fn glyphs(s: &str) -> usize {
    s.chars().count()
}

fn tail(fold: Fold, badge: Option<&str>) -> String {
    let hidden = match fold {
        Fold::Folded(n) => format!(" ({n})"),
        Fold::Leaf | Fold::Open => String::new(),
    };
    match badge {
        Some(b) => format!("{hidden}  {b}"),
        None => hidden,
    }
}

impl Row {
    fn of(node: &TreeNode, lead: Lead, spines: &[bool], path: &[usize]) -> Self {
        let continues = spines.last().copied().unwrap_or(false);
        let branch = match (spines.is_empty(), continues, lead) {
            (true, _, _) => "",
            (false, true, _) => BRANCH_MORE,
            (false, false, Lead::Root) => BRANCH_LAST,
            (false, false, Lead::Tips) => BRANCH_FIRST,
        };
        let fold = match (node.children.is_empty(), node.folded) {
            (true, _) => Fold::Leaf,
            (false, false) => Fold::Open,
            (false, true) => Fold::Folded(node.descendants()),
        };
        Self {
            path: path.to_vec(),
            spines: spines.to_vec(),
            branch,
            fold,
            key: node.key.as_ref().map(|k| format!("{k}: ")).unwrap_or_default(),
            lines: node.label.split('\n').map(str::to_string).collect(),
            role: node.role,
            tail: tail(fold, node.badge.as_deref()),
            marked: node.marked,
            on_click: node.on_click.clone(),
            on_double: node.on_double.clone(),
        }
    }

    fn acts(&self) -> bool {
        self.on_click.is_some() || self.on_double.is_some()
    }

    fn depth(&self) -> usize {
        self.spines.len()
    }

    fn row_count(&self) -> usize {
        self.lines.len()
    }

    fn marker(&self) -> &'static str {
        match self.fold {
            Fold::Leaf => "",
            Fold::Open => MARKER_OPEN,
            Fold::Folded(_) => MARKER_FOLDED,
        }
    }

    fn label_start(&self) -> usize {
        glyphs(self.branch) + glyphs(self.marker()) + glyphs(&self.key)
    }

    fn hang(&self) -> usize {
        self.label_start() + usize::from(self.lines[0].starts_with('"'))
    }

    fn glyphs_on(&self, line: usize) -> usize {
        match line {
            0 => self.label_start() + glyphs(&self.lines[0]) + glyphs(&self.tail),
            _ => self.hang() + glyphs(&self.lines[line]),
        }
    }
}

fn flatten(tree: &Tree) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut spines = Vec::new();
    let mut path = Vec::new();
    for (i, node) in tree.nodes.iter().enumerate() {
        path.push(i);
        walk(node, tree.lead, &mut spines, &mut path, &mut rows);
        path.pop();
    }
    rows
}

fn walk(
    node: &TreeNode,
    lead: Lead,
    spines: &mut Vec<bool>,
    path: &mut Vec<usize>,
    rows: &mut Vec<Row>,
) {
    if lead == Lead::Root {
        rows.push(Row::of(node, lead, spines, path));
    }
    if !node.folded {
        let last = node.children.len().saturating_sub(1);
        for (i, child) in node.children.iter().enumerate() {
            spines.push(match lead {
                Lead::Root => i != last,
                Lead::Tips => i != 0,
            });
            path.push(i);
            walk(child, lead, spines, path, rows);
            path.pop();
            spines.pop();
        }
    }
    if lead == Lead::Tips {
        rows.push(Row::of(node, lead, spines, path));
    }
}

fn elide_middle(text: &str, fit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= fit {
        return text.to_string();
    }
    let keep = fit.saturating_sub(1);
    let back = keep / 2;
    let front = keep - back;
    let mut out: String = chars[..front].iter().collect();
    out.push(ELLIPSIS);
    out.extend(&chars[chars.len() - back..]);
    out
}

fn fit(space: f32, reserved: usize, advance: f32) -> usize {
    ((space / advance).floor().max(0.0) as usize)
        .saturating_sub(reserved)
        .max(1)
}

fn advance(font_size: f32) -> f32 {
    const SAMPLE: &str = "0000000000";
    let measured = Paragraph::with_text(iced_wgpu::core::Text {
        content: SAMPLE,
        bounds: Size::INFINITE,
        size: Pixels(font_size),
        line_height: LineHeight::Relative(1.3),
        font: crate::fonts::CODE_FONT,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    });
    measured.min_width() / glyphs(SAMPLE) as f32
}

pub struct TreeProgram {
    rows: Vec<Row>,
    lead: Lead,
    total_height: f32,
    content_width: f32,
    font_size: f32,
}

impl TreeProgram {
    pub fn new(tree: &Tree, font_size: f32) -> Self {
        let rows = flatten(tree);
        let nh = node_height(font_size);
        let ind = indent_px(font_size);
        let gw = glyph_width(font_size);
        let drawn: usize = rows.iter().map(Row::row_count).sum();
        let total_height = (drawn as f32 * nh).max(nh);
        let content_width = rows
            .iter()
            .map(|row| {
                let widest = (0..row.row_count()).map(|l| row.glyphs_on(l)).max().unwrap_or(0);
                row.depth() as f32 * ind + SPINE_X + WIDTH_SLACK + widest as f32 * gw
            })
            .fold(60.0_f32, f32::max);
        Self { rows, lead: tree.lead, total_height, content_width, font_size }
    }

    pub fn height(&self) -> f32 {
        self.total_height
    }

    pub fn width(&self) -> f32 {
        self.content_width
    }

    fn disclosure_at(&self, p: Point, advance: f32) -> Option<&Row> {
        let nh = node_height(self.font_size);
        let mut top = 0.0_f32;
        for row in &self.rows {
            let bottom = top + row.row_count() as f32 * nh;
            if p.y >= top && p.y < bottom {
                if row.fold == Fold::Leaf || p.y >= top + nh {
                    return None;
                }
                let start = row.depth() as f32 * indent_px(self.font_size) + SPINE_X;
                let end = start + (glyphs(row.branch) + glyphs(row.marker())) as f32 * advance;
                return (p.x >= start && p.x < end).then_some(row);
            }
            top = bottom;
        }
        None
    }

    fn row_at(&self, p: Point) -> Option<usize> {
        let nh = node_height(self.font_size);
        let mut top = 0.0_f32;
        for (i, row) in self.rows.iter().enumerate() {
            let bottom = top + row.row_count() as f32 * nh;
            if p.y >= top && p.y < bottom {
                return Some(i);
            }
            top = bottom;
        }
        None
    }

    fn press(
        &self,
        p: Point,
        advance: f32,
        previous: Option<mouse::Click>,
    ) -> (Option<TreeMessage>, Option<mouse::Click>) {
        if let Some(row) = self.disclosure_at(p, advance) {
            return (Some(TreeMessage::Toggle(row.path.clone())), None);
        }
        let Some(row) = self.row_at(p).map(|i| &self.rows[i]).filter(|r| r.acts()) else {
            return (None, None);
        };
        let click = mouse::Click::new(p, mouse::Button::Left, previous);
        let act = match click.kind() {
            mouse::click::Kind::Double => row.on_double.clone().or_else(|| row.on_click.clone()),
            _ => row.on_click.clone(),
        };
        (act.map(TreeMessage::Act), Some(click))
    }

    fn draw_guides(&self, frame: &mut canvas::Frame<iced_wgpu::Renderer>, row: &Row, line: usize, y: f32, rule: canvas::Stroke) {
        let nh = node_height(self.font_size);
        let ind = indent_px(self.font_size);
        let bi = branch_inset(self.font_size);
        let mid = y + nh / 2.0;
        let depth = row.depth();
        let stroke = |frame: &mut canvas::Frame<iced_wgpu::Renderer>, x: f32, from: f32, to: f32| {
            frame.stroke(&canvas::Path::line(Point::new(x, from), Point::new(x, to)), rule);
        };
        for (level, open) in row.spines.iter().enumerate() {
            let x = level as f32 * ind + SPINE_X;
            let own = level + 1 == depth;
            if own && line == 0 {
                let (toward_parent, away) = match self.lead {
                    Lead::Root => ((y, mid), (mid, y + nh)),
                    Lead::Tips => ((mid, y + nh), (y, mid)),
                };
                stroke(frame, x, toward_parent.0, toward_parent.1);
                frame.stroke(&canvas::Path::line(Point::new(x, mid), Point::new(x + bi, mid)), rule);
                if *open {
                    stroke(frame, x, away.0, away.1);
                }
            } else if *open || (own && self.lead == Lead::Tips) {
                stroke(frame, x, y, y + nh);
            }
        }
    }
}

fn put(
    frame: &mut canvas::Frame<iced_wgpu::Renderer>,
    content: &str,
    x: f32,
    y: f32,
    color: Color,
    font_size: f32,
    advance: f32,
) -> f32 {
    if content.is_empty() {
        return x;
    }
    frame.fill_text(canvas::Text {
        content: content.to_string(),
        position: Point::new(x, y + 2.0),
        max_width: f32::INFINITY,
        color: oklab::lighten_for_size(color, font_size),
        size: Pixels(font_size),
        line_height: LineHeight::Relative(1.3),
        font: crate::fonts::CODE_FONT,
        align_x: alignment::Horizontal::Left.into(),
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
    });
    x + glyphs(content) as f32 * advance
}

impl canvas::Program<TreeMessage, Theme, iced_wgpu::Renderer> for TreeProgram {
    type State = Option<mouse::Click>;

    fn update(
        &self,
        state: &mut Option<mouse::Click>,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<TreeMessage>> {
        let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event else {
            return None;
        };
        let p = cursor.position_in(bounds)?;
        let (message, click) = self.press(p, advance(self.font_size), state.take());
        *state = click;
        message.map(|m| canvas::Action::publish(m).and_capture())
    }

    fn mouse_interaction(
        &self,
        _state: &Option<mouse::Click>,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let Some(p) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        let reachable = self.disclosure_at(p, advance(self.font_size)).is_some()
            || self.row_at(p).is_some_and(|i| self.rows[i].acts());
        match reachable {
            true => mouse::Interaction::Pointer,
            false => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        _state: &Option<mouse::Click>,
        renderer: &iced_wgpu::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry<iced_wgpu::Renderer>> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let p = palette::current();
        let guide = oklab::lighten_for_size(p.overlay0, 1.0);
        let rule = canvas::Stroke::default().with_width(1.0).with_color(guide);
        let muted = palette::tree_role(Role::Muted);
        let name = palette::tree_role(Role::Name);
        let mark = Color { a: MARK_ALPHA, ..p.teal };
        let fs = self.font_size;
        let nh = node_height(fs);
        let ind = indent_px(fs);
        let adv = advance(fs);

        let hovered = cursor
            .position_in(bounds)
            .and_then(|p| self.row_at(p))
            .filter(|i| self.rows[*i].acts());

        let mut top = 0.0_f32;
        for (index, row) in self.rows.iter().enumerate() {
            if row.marked {
                frame.fill_rectangle(
                    Point::new(0.0, top),
                    Size::new(bounds.width, row.row_count() as f32 * nh),
                    mark,
                );
            }
            let indent_x = row.depth() as f32 * ind + SPINE_X;
            let color = palette::tree_role(row.role);
            for (l, line) in row.lines.iter().enumerate() {
                let y = top + l as f32 * nh;
                self.draw_guides(&mut frame, row, l, y, rule);
                if l == 0 {
                    let mut x = put(&mut frame, row.branch, indent_x, y, guide, fs, adv);
                    x = put(&mut frame, row.marker(), x, y, muted, fs, adv);
                    x = put(&mut frame, &row.key, x, y, name, fs, adv);
                    let room = fit(bounds.width - x, glyphs(&row.tail), adv);
                    let label_x = x;
                    x = put(&mut frame, &elide_middle(line, room), x, y, color, fs, adv);
                    if hovered == Some(index) {
                        let under = y + nh - 3.0;
                        frame.stroke(
                            &canvas::Path::line(Point::new(label_x, under), Point::new(x, under)),
                            canvas::Stroke::default().with_width(1.0).with_color(color),
                        );
                    }
                    put(&mut frame, &row.tail, x, y, muted, fs, adv);
                } else {
                    let x = indent_x + row.hang() as f32 * adv;
                    let room = fit(bounds.width - x, 0, adv);
                    put(&mut frame, &elide_middle(line, room), x, y, color, fs, adv);
                }
            }
            top += row.row_count() as f32 * nh;
        }

        vec![frame.into_geometry()]
    }
}

const BOX_GLYPHS: usize = 28;
const BOX_LINES: usize = 3;

fn box_pad(font_size: f32) -> f32 { font_size * (6.0 / BASE_FONT) }
fn box_gap(font_size: f32) -> f32 { font_size * (14.0 / BASE_FONT) }
fn tier_gap(font_size: f32) -> f32 { node_height(font_size) * 2.0 }
const TOP_PIN: usize = 0;
const BOTTOM_PIN: usize = 1;
const PIN_WIDTH: f32 = 12.0;
const BUTTON_ROWS: f32 = 1.5;
const BUTTON_ALPHA: f32 = 0.3;
const FRAME_PAD: f32 = 24.0;
const LINK_ALPHA: f32 = 0.7;
const MARKED_EDGE: f32 = 2.0;
const MARKED_OUTLINE: f32 = 3.0;
const MARKED_OUTLINE_ALPHA: f32 = 0.28;

fn wrap_claim(label: &str, width: usize, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut here = String::new();
    for piece in label.split_inclusive(['_', ' ']) {
        if glyphs(&here) + glyphs(piece) > width && !here.is_empty() {
            lines.push(std::mem::take(&mut here));
        }
        here.push_str(piece);
        while glyphs(&here) > width {
            let head: String = here.chars().take(width).collect();
            let rest: String = here.chars().skip(width).collect();
            lines.push(head);
            here = rest;
        }
    }
    if !here.is_empty() {
        lines.push(here);
    }
    if lines.len() > most {
        lines.truncate(most);
        let last = lines.last_mut().expect("most is at least one");
        let kept: String = last.chars().take(width.saturating_sub(1)).collect();
        *last = format!("{kept}{ELLIPSIS}");
    }
    lines
}

struct Plan {
    places: Vec<Rectangle>,
    size: Size,
}

fn claim_lines(node: &TreeNode) -> Vec<String> {
    wrap_claim(node.label.split('\n').next().unwrap_or(""), BOX_GLYPHS, BOX_LINES)
}

fn plan(tree: &Tree, font_size: f32) -> Plan {
    let nh = node_height(font_size);
    let pad = box_pad(font_size);
    let gap = box_gap(font_size);
    let box_w = BOX_GLYPHS as f32 * glyph_width(font_size) + pad * 2.0;
    let box_h = |node: &TreeNode| {
        let buttons = match node.actions.is_empty() {
            true => 0.0,
            false => button_row(font_size),
        };
        (claim_lines(node).len() + 1) as f32 * nh + buttons + pad * 2.0
    };

    let tiers = tree.tiers();
    let widest = tiers.iter().map(|t| t.len()).max().unwrap_or(0) as f32;
    let width = (widest * box_w + (widest - 1.0).max(0.0) * gap).max(box_w);

    let mut places = vec![Rectangle::default(); tree.nodes.len()];
    let mut top = 0.0_f32;
    for tier in &tiers {
        let n = tier.len() as f32;
        let tier_w = n * box_w + (n - 1.0).max(0.0) * gap;
        let tall = tier.iter().map(|&i| box_h(&tree.nodes[i])).fold(0.0_f32, f32::max);
        let mut x = (width - tier_w) / 2.0;
        for &i in tier {
            places[i] = Rectangle { x, y: top, width: box_w, height: box_h(&tree.nodes[i]) };
            x += box_w + gap;
        }
        top += tall + tier_gap(font_size);
    }
    let height = (top - tier_gap(font_size)).max(nh);
    Plan { places, size: Size::new(width, height) }
}

fn button_row(font_size: f32) -> f32 {
    node_height(font_size) * BUTTON_ROWS
}

fn graph_height(plan: &Plan, room: f32) -> f32 {
    let natural = plan.size.height + FRAME_PAD * 2.0;
    match room > 0.0 {
        true => natural.min(room),
        false => natural,
    }
}

pub fn frame_operation(id: &str) -> impl Operation + 'static {
    iced_nodegraph::focus_operation(
        WidgetId::from(id.to_string()),
        FocusTarget::<Indexed>::All,
        FocusOptions { padding: Padding::new(FRAME_PAD), animation: None, ..FocusOptions::default() },
    )
}

type Drawn = Element<'static, TreeMessage, Theme, iced_wgpu::Renderer>;

fn pin(side: PinSide, id: usize, direction: PinDirection) -> Drawn {
    let pin = node_pin(side, id, Space::new().width(PIN_WIDTH).height(0.0)).direction(direction);
    container(pin).width(Length::Fill).align_x(alignment::Horizontal::Center).into()
}

fn card(node: &TreeNode, place: Rectangle, font_size: f32) -> Drawn {
    let p = palette::current();
    let role = palette::tree_role(node.role);
    let label = |line: String, color: Color| -> Drawn {
        iced_widget::text(line).size(font_size).font(crate::fonts::CODE_FONT).color(color).into()
    };
    let mut lines: Vec<Drawn> = claim_lines(node).into_iter().map(|l| label(l, p.text)).collect();
    lines.push(label(node.badge.clone().unwrap_or_default(), role));
    if !node.actions.is_empty() {
        let buttons: Vec<Drawn> = node.actions.iter().map(|a| action_button(a, font_size)).collect();
        lines.push(
            container(iced_widget::row(buttons).spacing(box_pad(font_size)))
                .height(Length::Fixed(button_row(font_size)))
                .align_y(alignment::Vertical::Bottom)
                .into(),
        );
    }
    let body = iced_widget::column(lines).width(Length::Fill).height(Length::Fill);
    let body: Drawn = match (&node.on_click, &node.on_double) {
        (None, None) => body.into(),
        (click, double) => {
            let mut area = iced_widget::mouse_area(body).interaction(mouse::Interaction::Pointer);
            if let Some(act) = click {
                area = area.on_press(TreeMessage::Act(act.clone()));
            }
            if let Some(act) = double {
                area = area.on_double_click(TreeMessage::Act(act.clone()));
            }
            area.into()
        }
    };
    iced_widget::column![
        pin(PinSide::Top, TOP_PIN, PinDirection::Input),
        container(body).padding(box_pad(font_size)).height(Length::Fill),
        pin(PinSide::Bottom, BOTTOM_PIN, PinDirection::Output),
    ]
    .width(Length::Fixed(place.width))
    .height(Length::Fixed(place.height))
    .into()
}

fn action_button(action: &NodeAction, font_size: f32) -> Drawn {
    iced_widget::button(iced_widget::text(action.label.clone()).size(font_size))
        .padding(Padding { top: 1.0, right: 8.0, bottom: 1.0, left: 8.0 })
        .on_press(TreeMessage::Act(action.act.clone()))
        .style(|_theme: &Theme, status| {
            let p = palette::current();
            let fill = match status {
                iced_widget::button::Status::Hovered | iced_widget::button::Status::Pressed => {
                    Color { a: BUTTON_ALPHA * 2.0, ..p.teal }
                }
                _ => Color { a: BUTTON_ALPHA, ..p.teal },
            };
            iced_widget::button::Style {
                background: Some(Background::Color(fill)),
                text_color: p.text,
                border: Border { color: p.teal, width: 1.0, radius: 3.0.into() },
                ..iced_widget::button::Style::default()
            }
        })
        .into()
}

fn card_style(theme: &Theme, role: Color, marked: bool) -> NodeStyle {
    let p = palette::current();
    let base = NodeStyle { fill_color: p.surface0.into(), ..default_node_style(theme, NodeStatus::Idle) };
    match marked {
        true => NodeStyle {
            border_color: p.teal.into(),
            border_pattern: Pattern::solid(MARKED_EDGE),
            border_outline_width: MARKED_OUTLINE,
            border_outline_color: Color { a: MARKED_OUTLINE_ALPHA, ..p.teal }.into(),
            ..base
        },
        false => NodeStyle { border_color: role.into(), ..base },
    }
}

fn link_style(theme: &Theme, status: EdgeStatus) -> EdgeStyle {
    let p = palette::current();
    EdgeStyle { stroke_color: Color { a: LINK_ALPHA, ..p.overlay1 }.into(), ..default_edge_style(theme, status) }
}

fn graph(tree: &Tree, font_size: f32, height: f32, id: &str) -> Drawn {
    let plan = plan(tree, font_size);
    let nodes: Vec<_> = tree
        .nodes
        .iter()
        .zip(&plan.places)
        .enumerate()
        .map(|(i, (node, place))| {
            let role = palette::tree_role(node.role);
            let marked = node.marked;
            iced_nodegraph::node(i, place.position(), card(node, *place, font_size))
                .style(move |theme: &Theme, _status| card_style(theme, role, marked))
        })
        .collect();
    let count = tree.nodes.len();
    let edges: Vec<_> = tree
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(from, node)| node.links.iter().copied().filter(move |&to| to < count).map(move |to| (from, to)))
        .map(|(from, to)| {
            iced_nodegraph::edge((), PinRef::new(from, BOTTOM_PIN), PinRef::new(to, TOP_PIN))
                .style(|theme: &Theme, status, _, _| link_style(theme, status))
        })
        .collect();
    NodeGraph::<Indexed, TreeMessage, Theme, iced_wgpu::Renderer>::new()
        .id(WidgetId::from(id.to_string()))
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .graph_style(|theme: &Theme| GraphStyle {
            background_color: palette::widget_surface().fill,
            ..default_graph_style(theme)
        })
        .nodes(nodes)
        .edges(edges)
        .into()
}

const PADDING_HEIGHT: f32 = WIDGET_INNER_PADDING.top
    + WIDGET_INNER_PADDING.bottom
    + WIDGET_OUTER_PADDING.top
    + WIDGET_OUTER_PADDING.bottom;

pub fn element_height(tree: &Tree, font_size: f32, room: f32) -> f32 {
    let drawn = match tree.is_diagram() {
        true => graph_height(&plan(tree, font_size), room - PADDING_HEIGHT),
        false => TreeProgram::new(tree, font_size).height(),
    };
    drawn + PADDING_HEIGHT
}

pub fn build(tree: &Tree, font_size: f32, room: f32, id: &str) -> Element<'static, TreeMessage, Theme, iced_wgpu::Renderer> {
    let (canvas_el, outer_width): (Element<'static, TreeMessage, Theme, iced_wgpu::Renderer>, Length) =
        match tree.is_diagram() {
            true => {
                let h = element_height(tree, font_size, room) - PADDING_HEIGHT;
                (graph(tree, font_size, h, id), Length::Fill)
            }
            false => {
                let program = TreeProgram::new(tree, font_size);
                let h = program.height();
                let w = program.width();
                (
                    canvas::Canvas::new(program).width(Length::Fixed(w)).height(Length::Fixed(h)).into(),
                    Length::Shrink,
                )
            }
        };

    let framed = container(canvas_el)
        .padding(WIDGET_INNER_PADDING)
        .style(|_theme: &Theme| {
            let ws = palette::widget_surface();
            container::Style {
                background: Some(Background::Color(ws.fill)),
                border: Border {
                    color: ws.border,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                text_color: Some(ws.body_text),
                shadow: Shadow::default(),
                snap: false,
            }
        });

    container(framed)
        .padding(WIDGET_OUTER_PADDING)
        .width(outer_width)
        .style(|_theme: &Theme| container::Style {
            background: None,
            border: Border::default(),
            text_color: None,
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::Interpreter;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn tree_of(src: &str) -> Tree {
        let mut interp = Interpreter::new();
        let v = interp.eval(src).expect("the sample source evaluates");
        interp.render_tree(&v)
    }

    fn led(mut tree: Tree, lead: Lead) -> Tree {
        tree.lead = lead;
        tree
    }

    fn folding(mut tree: Tree, path: &[usize]) -> Tree {
        tree.at_mut(path).expect("the sample has a node there").folded = true;
        tree
    }

    fn read(tree: &Tree) -> Vec<(usize, String)> {
        flatten(tree)
            .iter()
            .map(|r| {
                let text = format!("{}{}{}{}{}", r.branch, r.marker(), r.key, r.lines.join("\n"), r.tail);
                (r.depth(), text)
            })
            .collect()
    }

    fn rows(pairs: &[(usize, &str)]) -> Vec<(usize, String)> {
        pairs.iter().map(|(d, s)| (*d, s.to_string())).collect()
    }

    mod lay_out_the_rows {
        use super::*;

        #[test]
        fn a_parent_heads_what_it_holds_when_read_from_the_root() {
            is(
                read(&tree_of("[1, [2, 3], 4]")),
                rows(&[(0, "1"), (0, "▾ [array]"), (1, "├─ 2"), (1, "└─ 3"), (0, "4")]),
                "read from the root",
            )
            .expect("the list heads its items, and the last item closes the branch below it");

            is(
                read(&led(tree_of("[1, [2, 3], 4]"), Lead::Tips)),
                rows(&[(0, "1"), (1, "┌─ 2"), (1, "├─ 3"), (0, "▾ [array]"), (0, "4")]),
                "the same tree read from the tips",
            )
            .expect("from the tips the items come first, the first opens the branch, and the list closes it");
        }

        mod from_a_parent_heads_what_it_holds_when_read_from_the_root {
            use super::*;

            #[test]
            fn every_row_sits_one_depth_under_a_real_parent() {
                for src in [
                    "[743, 6, 444, [355, [66]], 65246, [44, 35513, 4, 666], 22, 22, [99, 884]]",
                    "[[1], [[2]], 3]",
                    "[[[[9]]]]",
                ] {
                    for lead in [Lead::Root, Lead::Tips] {
                        let mut read = read(&led(tree_of(src), lead));
                        if lead == Lead::Tips {
                            read.reverse();
                        }
                        let mut open: Vec<usize> = Vec::new();
                        for (depth, text) in &read {
                            while open.last().is_some_and(|d| *d >= *depth) {
                                open.pop();
                            }
                            is(open.len(), *depth, &format!("{src} {lead:?}: {text:?}"))
                                .expect("every row has a parent one level up on the side its lead puts parents");
                            if text.contains("[array]") {
                                open.push(*depth);
                            }
                        }
                    }
                }

                let tips_read_forwards = read(&led(tree_of("[[1]]"), Lead::Tips));
                is(tips_read_forwards[0].0, 1, "the first row from the tips")
                    .expect("read forwards, a tips tree opens on a child whose parent has not been drawn yet");
            }

            #[test]
            fn a_spine_runs_toward_the_parent_past_every_sibling_between() {
                let spines = |lead| flatten(&led(tree_of("[[1, 2], 3]"), lead))
                    .into_iter()
                    .map(|r| r.spines)
                    .collect::<Vec<_>>();

                is(spines(Lead::Root), vec![vec![], vec![true], vec![false], vec![]], "from the root")
                    .expect("below the parent, the line continues while a sibling is still to come");

                is(spines(Lead::Tips), vec![vec![false], vec![true], vec![], vec![]], "from the tips")
                    .expect("above the parent, the line continues once a sibling has already been drawn");
            }

            #[test]
            fn a_folded_node_hides_what_it_holds_and_counts_it() {
                let sample = tree_of("[[1, [2]], 3]");
                is(
                    read(&folding(sample.clone(), &[0])),
                    rows(&[(0, "▸ [array] (3)"), (0, "3")]),
                    "the first list folded",
                )
                .expect("a folded row keeps its place, hides every row under it, and says how many");

                is(
                    read(&sample),
                    rows(&[(0, "▾ [array]"), (1, "├─ 1"), (1, "└─ ▾ [array]"), (2, "└─ 2"), (0, "3")]),
                    "nothing folded",
                )
                .expect("an open row shows what it holds and carries no count");
            }

            mod from_a_folded_node_hides_what_it_holds_and_counts_it {
                use super::*;

                #[test]
                fn the_reserved_height_is_the_rows_the_fold_leaves() {
                    let nh = node_height(BASE_FONT);
                    let frame = WIDGET_INNER_PADDING.top
                        + WIDGET_INNER_PADDING.bottom
                        + WIDGET_OUTER_PADDING.top
                        + WIDGET_OUTER_PADDING.bottom;
                    let sample = tree_of("[[1, [2]], 3]");

                    is(element_height(&folding(sample.clone(), &[0]), BASE_FONT, 0.0), 2.0 * nh + frame, "folded")
                        .expect("the compositor reserves the two rows a folded tree draws, from the same tree it draws");

                    is(element_height(&sample, BASE_FONT, 0.0), 5.0 * nh + frame, "open")
                        .expect("opening it reserves every row it now draws");
                }
            }

            #[test]
            fn a_badge_trails_the_label_and_a_mark_is_carried_to_the_row() {
                let said = Tree {
                    nodes: vec![TreeNode::new("widen").role(Role::Name).badge("2 passed").marked()],
                    lead: Lead::Root,
                };
                let row = &flatten(&said)[0];
                is((read(&said)[0].1.clone(), row.marked, row.role), ("widen  2 passed".to_string(), true, Role::Name), "a marked seed")
                    .expect("the badge follows the label, and the mark and role reach the row that draws them");

                let plain = Tree { nodes: vec![TreeNode::new("widen")], lead: Lead::Root };
                let row = &flatten(&plain)[0];
                is((read(&plain)[0].1.clone(), row.marked, row.role), ("widen".to_string(), false, Role::Plain), "a plain row")
                    .expect("with nothing said there is no trailer, no mark and no role");
            }

            #[test]
            fn a_second_line_hangs_under_the_first_lines_text() {
                let hang = |label: &str| {
                    let tree = Tree {
                        nodes: vec![TreeNode::new("{object}").with_children(vec![TreeNode::new(label).keyed("src")])],
                        lead: Lead::Root,
                    };
                    flatten(&tree)[1].hang()
                };

                is(hang("\"a\nb\""), 3 + "src: ".len() + 1, "quoted text")
                    .expect("past the branch, the key and the opening quote, so the text lines up");

                is(hang("a\nb"), 3 + "src: ".len(), "unquoted text")
                    .expect("with no quote to step past, the second line starts under the first one's text");
            }

            #[test]
            fn the_reserved_width_covers_the_widest_line() {
                let tree = Tree {
                    nodes: vec![TreeNode::new("{object}").with_children(vec![TreeNode::new("a\nlonger than the first")])],
                    lead: Lead::Root,
                };
                let widest = 3 + "longer than the first".len();
                let needed = indent_px(BASE_FONT) + SPINE_X + WIDTH_SLACK + widest as f32 * glyph_width(BASE_FONT);
                is(TreeProgram::new(&tree, BASE_FONT).width(), needed, "a node whose second line is longest")
                    .expect("the width comes from the widest line, not the first");
            }
        }
    }

    mod draw_a_diagram {
        use super::*;

        fn tips_and_a_join() -> Tree {
            Tree {
                nodes: vec![
                    TreeNode::new("left").linked_to(vec![2]).on_click(Act::new("centre", vec!["left".into()])),
                    TreeNode::new("right").linked_to(vec![2]),
                    TreeNode::new("joined"),
                ],
                lead: Lead::Tips,
            }
        }

        #[test]
        fn a_claim_wraps_at_its_underscores() {
            is(
                wrap_claim("a_colour_survives_the_trip_from_whichever_end_it_starts", 28, 3),
                vec!["a_colour_survives_the_trip_".to_string(), "from_whichever_end_it_starts".to_string()],
                "a fifty-five character claim in boxes of twenty-eight",
            )
            .expect("the claim breaks after an underscore, so no word is cut in half");

            is(wrap_claim("widen", 28, 3), vec!["widen".to_string()], "a claim that fits")
                .expect("a short claim is one line");

            is(
                wrap_claim("aaaa_bbbb_cccc_dddd", 5, 2),
                vec!["aaaa_".to_string(), "bbbb\u{2026}".to_string()],
                "four words in two lines of five",
            )
            .expect("what does not fit in the lines allowed is cut, and the last line says so");
        }

        #[test]
        fn a_join_is_drawn_below_the_nodes_it_joins_and_between_them() {
            let laid = plan(&tips_and_a_join(), BASE_FONT);
            let [left, right, joined] = [0, 1, 2].map(|i| laid.places[i]);
            let centre = |r: Rectangle| r.x + r.width / 2.0;
            is(
                (joined.y > left.y + left.height, centre(joined), left.y == right.y),
                (true, (centre(left) + centre(right)) / 2.0, true),
                "two tips and their join",
            )
            .expect("the tips share the top tier and the join sits under them, centred between the two");

            let unlinked = Tree {
                nodes: vec![TreeNode::new("left"), TreeNode::new("right").linked_to(vec![0])],
                lead: Lead::Tips,
            };
            let reversed = plan(&unlinked, BASE_FONT);
            is(
                (reversed.places[1].y, reversed.places[0].y),
                (left.y, joined.y),
                "a node linked from the one after it",
            )
            .expect("a link puts what it leads into on the tier below, whichever order the nodes were given in");
        }

        mod from_a_join_is_drawn_below_the_nodes_it_joins_and_between_them {
            use super::*;

            #[test]
            fn the_graph_is_never_taller_than_the_room_it_is_given() {
                let laid = plan(&tips_and_a_join(), BASE_FONT);
                let natural = laid.size.height + FRAME_PAD * 2.0;
                is(graph_height(&laid, natural / 2.0), natural / 2.0, "a room half the graph's own height")
                    .expect("the graph fits the room and the camera zooms out to show all of it");

                is(graph_height(&laid, natural * 2.0), natural, "a room twice the graph's own height")
                    .expect("the graph takes only the height it needs");

                is(graph_height(&laid, 0.0), natural, "a pane that has not been sized yet")
                    .expect("with no room known the graph takes its own height rather than none");
            }
        }
    }

    mod fit_a_row_to_its_pane {
        use super::*;

        #[test]
        fn a_long_label_keeps_both_ends() {
            is(elide_middle("abcdefghij", 5), "ab…ij".to_string(), "ten characters in five")
                .expect("the middle gives way, since the ends are where a name says which one it is");

            is(elide_middle("abcde", 5), "abcde".to_string(), "five characters in five")
                .expect("a label that fits is drawn whole");
        }

        mod from_a_long_label_keeps_both_ends {
            use super::*;

            #[test]
            fn the_trailer_is_kept_whole_and_the_label_gives_way() {
                is(fit(100.0, 4, 10.0), 6, "ten glyphs of room, four held for the trailer")
                    .expect("the label gets what the trailer leaves");

                is(fit(30.0, 4, 10.0), 1, "three glyphs of room, four held")
                    .expect("never less than one, so a squeezed label still shows the ellipsis");
            }
        }
    }

    mod reach_a_fold {
        use super::*;

        #[test]
        fn a_press_on_the_marker_names_the_node_it_opens() {
            let program = TreeProgram::new(&tree_of("[1, [2, 3]]"), BASE_FONT);
            let nh = node_height(BASE_FONT);
            let adv = glyph_width(BASE_FONT);
            let second_row = nh * 1.5;

            is(
                program.disclosure_at(Point::new(SPINE_X + adv * 0.5, second_row), adv).map(|r| r.path.clone()),
                Some(vec![1]),
                "a press on the list's marker",
            )
            .expect("the marker of the second row opens and closes the list it heads");

            is(
                program.disclosure_at(Point::new(SPINE_X + adv * 3.0, second_row), adv).map(|r| r.path.clone()),
                None,
                "a press on the list's label",
            )
            .expect("the label is not the marker, so it is left free for acting on the node");
        }

        mod from_a_press_on_the_marker_names_the_node_it_opens {
            use super::*;

            fn acted() -> Tree {
                Tree {
                    nodes: vec![
                        TreeNode::new("first")
                            .on_click(Act::new("centre", vec!["0".into()]))
                            .on_double(Act::new("single", vec!["0".into()])),
                        TreeNode::new("second").on_click(Act::new("centre", vec!["1".into()])),
                        TreeNode::new("plain"),
                    ],
                    lead: Lead::Root,
                }
            }

            fn acts(message: Option<TreeMessage>) -> Option<Act> {
                match message {
                    Some(TreeMessage::Act(act)) => Some(act),
                    _ => None,
                }
            }

            #[test]
            fn a_press_on_a_label_publishes_its_click() {
                let program = TreeProgram::new(&acted(), BASE_FONT);
                let nh = node_height(BASE_FONT);
                let adv = glyph_width(BASE_FONT);
                let on = |row: f32| Point::new(SPINE_X + adv * 3.0, nh * row + nh * 0.5);

                is(acts(program.press(on(0.0), adv, None).0), Some(Act::new("centre", vec!["0".into()])), "a press on an acting label")
                    .expect("the label carries the node's click, so pressing it hands that act up");

                is(acts(program.press(on(2.0), adv, None).0), None, "a press on a label with no act")
                    .expect("a node the host gave no act to does nothing when pressed");
            }

            mod from_a_press_on_a_label_publishes_its_click {
                use super::*;

                #[test]
                fn a_second_press_in_the_same_place_is_the_double() {
                    let program = TreeProgram::new(&acted(), BASE_FONT);
                    let nh = node_height(BASE_FONT);
                    let adv = glyph_width(BASE_FONT);
                    let on = |row: f32| Point::new(SPINE_X + adv * 3.0, nh * row + nh * 0.5);

                    let (_, first) = program.press(on(0.0), adv, None);
                    is(acts(program.press(on(0.0), adv, first).0), Some(Act::new("single", vec!["0".into()])), "a second press on the same label")
                        .expect("two presses in one place make a double click, which carries the node's second act");

                    let (_, first) = program.press(on(0.0), adv, None);
                    is(acts(program.press(on(1.0), adv, first).0), Some(Act::new("centre", vec!["1".into()])), "a second press on the next label")
                        .expect("a press somewhere else is its own single click, whatever came just before");
                }
            }
        }
    }
}
