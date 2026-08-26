use iced_wgpu::core::text::LineHeight;
use iced_wgpu::core::{
    alignment, Background, Border, Element, Font, Length, Padding, Pixels,
    Point, Rectangle, Shadow, Theme,
};
use iced_widget::canvas;
use iced_widget::container;

use crate::block::{Block, BlockCommand, LayeredView, ViewCtx};
use crate::oklab;
use crate::palette;
use crate::selection::{BlockId, InnerPath};

const BASE_FONT: f32 = 13.0;
const SPINE_X: f32 = 8.0;
const WIDTH_SLACK: f32 = 16.0;
const BRANCH_LAST: &str = "\u{2514}\u{2500} ";
const BRANCH_MORE: &str = "\u{251C}\u{2500} ";

fn node_height(font_size: f32) -> f32 { font_size * (20.0 / BASE_FONT) }
fn indent_px(font_size: f32) -> f32 { font_size * (20.0 / BASE_FONT) }
fn branch_inset(font_size: f32) -> f32 { font_size * (12.0 / BASE_FONT) }
fn glyph_width(font_size: f32) -> f32 { font_size * 0.6 }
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
pub enum TreeMessage {}

struct TreeNode {
    lines: Vec<String>,
    continuation_glyphs: usize,
    container: bool,
    spines: Vec<bool>,
}

impl TreeNode {
    fn scalar(spines: &[bool], label: String) -> Self {
        Self {
            lines: vec![label],
            continuation_glyphs: 0,
            container: false,
            spines: spines.to_vec(),
        }
    }

    fn group(spines: &[bool], label: String) -> Self {
        Self {
            lines: vec![label],
            continuation_glyphs: 0,
            container: true,
            spines: spines.to_vec(),
        }
    }

    fn string(spines: &[bool], prefix: &str, body: &str) -> Self {
        let mut lines: Vec<String> = body
            .split('\n')
            .enumerate()
            .map(|(row, raw)| {
                if row == 0 {
                    format!("{prefix}\"{raw}")
                } else {
                    raw.to_string()
                }
            })
            .collect();
        if let Some(closing) = lines.last_mut() {
            closing.push('"');
        }
        Self {
            lines,
            continuation_glyphs: prefix.chars().count() + 1,
            container: false,
            spines: spines.to_vec(),
        }
    }

    fn depth(&self) -> usize {
        self.spines.len()
    }

    fn is_last(&self) -> bool {
        self.spines.last().is_none_or(|open| !open)
    }

    fn row_count(&self) -> usize {
        self.lines.len()
    }

    fn branch(&self) -> &'static str {
        if self.depth() == 0 {
            ""
        } else if self.is_last() {
            BRANCH_LAST
        } else {
            BRANCH_MORE
        }
    }

    fn lead_glyphs(&self, row: usize) -> usize {
        let branch = self.branch().chars().count();
        if row == 0 {
            branch
        } else {
            branch + self.continuation_glyphs
        }
    }
}

fn flatten_tree(
    val: &serde_json::Value,
    prefix: &str,
    spines: &mut Vec<bool>,
    out: &mut Vec<TreeNode>,
) {
    match val {
        serde_json::Value::Array(items) => {
            out.push(TreeNode::group(spines, format!("{prefix}[array]")));
            let last = items.len().saturating_sub(1);
            for (i, item) in items.iter().enumerate() {
                spines.push(i != last);
                flatten_tree(item, "", spines, out);
                spines.pop();
            }
        }
        serde_json::Value::Object(fields) => {
            let label = match fields.get(acord_core::interp::TYPE_TAG) {
                Some(serde_json::Value::String(name)) => name.clone(),
                _ => "{object}".to_string(),
            };
            out.push(TreeNode::group(spines, format!("{prefix}{label}")));
            let data: Vec<(&String, &serde_json::Value)> = fields
                .iter()
                .filter(|(key, _)| key.as_str() != acord_core::interp::TYPE_TAG)
                .collect();
            let last = data.len().saturating_sub(1);
            for (i, (key, field)) in data.iter().enumerate() {
                spines.push(i != last);
                flatten_tree(field, &format!("{key}: "), spines, out);
                spines.pop();
            }
        }
        serde_json::Value::String(s) => out.push(TreeNode::string(spines, prefix, s)),
        serde_json::Value::Number(n) => out.push(TreeNode::scalar(spines, format!("{prefix}{n}"))),
        serde_json::Value::Bool(b) => out.push(TreeNode::scalar(spines, format!("{prefix}{b}"))),
        serde_json::Value::Null => out.push(TreeNode::scalar(spines, format!("{prefix}null"))),
    }
}

pub struct TreeProgram {
    nodes: Vec<TreeNode>,
    total_height: f32,
    content_width: f32,
    font_size: f32,
}

impl TreeProgram {
    pub fn from_json_scaled(val: &serde_json::Value, font_size: f32) -> Self {
        let mut nodes = Vec::new();
        let mut spines = Vec::new();
        match val {
            serde_json::Value::Array(items) => {
                for item in items {
                    flatten_tree(item, "", &mut spines, &mut nodes);
                }
            }
            _ => flatten_tree(val, "", &mut spines, &mut nodes),
        }
        let nh = node_height(font_size);
        let ind = indent_px(font_size);
        let gw = glyph_width(font_size);
        let rows: usize = nodes.iter().map(TreeNode::row_count).sum();
        let total_height = (rows as f32 * nh).max(nh);
        let content_width = nodes.iter()
            .map(|node| {
                let widest = node.lines.iter()
                    .enumerate()
                    .map(|(row, line)| {
                        (node.lead_glyphs(row) + line.chars().count()) as f32 * gw
                    })
                    .fold(0.0_f32, f32::max);
                node.depth() as f32 * ind + WIDTH_SLACK + widest
            })
            .fold(60.0_f32, f32::max);
        Self { nodes, total_height, content_width, font_size }
    }

    pub fn height(&self) -> f32 {
        self.total_height
    }

    pub fn width(&self) -> f32 {
        self.content_width
    }
}

impl<Message: Clone> canvas::Program<Message, Theme, iced_wgpu::Renderer> for TreeProgram {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced_wgpu::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced_wgpu::core::mouse::Cursor,
    ) -> Vec<canvas::Geometry<iced_wgpu::Renderer>> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let p = palette::current();
        let ws = palette::widget_surface();
        let label_color = ws.body_text;
        let array_color = p.overlay1;
        let rule = canvas::Stroke::default()
            .with_width(1.0)
            .with_color(oklab::lighten_for_size(p.overlay0, 1.0));

        let nh = node_height(self.font_size);
        let ind = indent_px(self.font_size);
        let bi = branch_inset(self.font_size);
        let gw = glyph_width(self.font_size);

        let mut node_top = 0.0_f32;
        for node in self.nodes.iter() {
            let depth = node.depth();
            let indent_x = depth as f32 * ind + SPINE_X;
            let branch = node.branch();
            let text_color = if node.container { array_color } else { label_color };

            for (row, line) in node.lines.iter().enumerate() {
                let y = node_top + row as f32 * nh;

                for (level, open) in node.spines.iter().enumerate() {
                    let x = level as f32 * ind + SPINE_X;
                    let own_level = level + 1 == depth;

                    if own_level && row == 0 {
                        let elbow = canvas::Path::new(|b| {
                            b.move_to(Point::new(x, y));
                            b.line_to(Point::new(x, y + nh / 2.0));
                            b.line_to(Point::new(x + bi, y + nh / 2.0));
                        });
                        frame.stroke(&elbow, rule);
                        if *open {
                            let below = canvas::Path::line(
                                Point::new(x, y + nh / 2.0),
                                Point::new(x, y + nh),
                            );
                            frame.stroke(&below, rule);
                        }
                    } else if *open {
                        let through = canvas::Path::line(
                            Point::new(x, y),
                            Point::new(x, y + nh),
                        );
                        frame.stroke(&through, rule);
                    }
                }

                let (text_x, content) = if row == 0 {
                    (indent_x, format!("{branch}{line}"))
                } else {
                    (indent_x + node.lead_glyphs(row) as f32 * gw, line.clone())
                };

                frame.fill_text(canvas::Text {
                    content,
                    position: Point::new(text_x, y + 2.0),
                    max_width: f32::INFINITY,
                    color: oklab::lighten_for_size(text_color, self.font_size),
                    size: Pixels(self.font_size),
                    line_height: LineHeight::Relative(1.3),
                    font: Font::MONOSPACE,
                    align_x: alignment::Horizontal::Left.into(),
                    align_y: alignment::Vertical::Top,
                    shaping: iced_wgpu::core::text::Shaping::Basic,
                });
            }

            node_top += node.row_count() as f32 * nh;
        }

        vec![frame.into_geometry()]
    }
}

/// total rendered height of a tree element including padding and border.
pub fn element_height(data: &serde_json::Value, font_size: f32) -> f32 {
    let program = TreeProgram::from_json_scaled(data, font_size);
    program.height()
        + WIDGET_INNER_PADDING.top + WIDGET_INNER_PADDING.bottom
        + WIDGET_OUTER_PADDING.top + WIDGET_OUTER_PADDING.bottom
}

pub fn build<Message: Clone + 'static>(
    data: &serde_json::Value,
    font_size: f32,
) -> Element<'static, Message, Theme, iced_wgpu::Renderer> {
    let program = TreeProgram::from_json_scaled(data, font_size);
    let h = program.height();
    let w = program.width();
    let canvas_el: Element<'static, Message, Theme, iced_wgpu::Renderer> =
        canvas::Canvas::new(program)
            .width(Length::Fixed(w))
            .height(Length::Fixed(h))
            .into();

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
        .width(Length::Shrink)
        .style(|_theme: &Theme| container::Style {
            background: None,
            border: Border::default(),
            text_color: None,
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
}

/// tree block backed by an owned JSON value.
pub struct TreeBlock {
    pub id: BlockId,
    pub data: serde_json::Value,
    pub start_line: usize,
}

impl TreeBlock {
    pub fn new(id: BlockId, data: serde_json::Value, start_line: usize) -> Self {
        Self { id, data, start_line }
    }
}

impl<Message: Clone + 'static> Block<Message> for TreeBlock {
    fn id(&self) -> BlockId {
        self.id
    }

    fn kind_tag(&self) -> &'static str {
        "tree"
    }

    fn start_line(&self) -> usize {
        self.start_line
    }

    fn set_start_line(&mut self, line: usize) {
        self.start_line = line;
    }

    fn line_count(&self) -> usize {
        1
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn view<'a>(&'a self, ctx: &ViewCtx<'_, Message>) -> LayeredView<'a, Message> {
        LayeredView::just(build(&self.data, ctx.font_size))
    }

    fn to_md(&self) -> String {
        String::new()
    }

    fn hit_test(&self, _point: Point) -> Option<InnerPath> {
        Some(InnerPath::Whole)
    }

    fn apply(&mut self, _cmd: BlockCommand) {
    }

    fn selectable_paths(&self) -> Box<dyn Iterator<Item = InnerPath> + '_> {
        Box::new(std::iter::once(InnerPath::Whole))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn nodes(json: &str) -> Vec<TreeNode> {
        let v: serde_json::Value = serde_json::from_str(json).expect("parse");
        TreeProgram::from_json_scaled(&v, BASE_FONT).nodes
    }

    fn rows(json: &str) -> Vec<(usize, String)> {
        nodes(json)
            .iter()
            .map(|n| (n.depth(), n.lines.join("\n")))
            .collect()
    }

    #[test]
    fn every_child_sits_one_depth_under_a_real_parent() {
        for json in [
            "[743, 6, 444, [355, [66]], 65246, [44, 35513, 4, 666], 22, 22, [99, 884]]",
            "[[1], [[2]], 3]",
            "[1, 2, 3]",
            "[[[[9]]]]",
        ] {
            let rows = rows(json);
            let mut open: Vec<usize> = Vec::new();
            for (depth, label) in &rows {
                while open.last().is_some_and(|d| *d >= *depth) {
                    open.pop();
                }
                assert_eq!(
                    open.len(),
                    *depth,
                    "{json}: {label:?} at depth {depth} has no parent — rows {rows:?}"
                );
                if label == "[array]" {
                    open.push(*depth);
                }
            }
        }
    }

    #[test]
    fn a_nested_array_at_the_top_level_is_labelled_like_any_other() {
        let rows = rows("[1, [2, 3], 4]");
        assert_eq!(
            rows,
            vec![
                (0, "1".into()),
                (0, "[array]".into()),
                (1, "2".into()),
                (1, "3".into()),
                (0, "4".into()),
            ]
        );
    }

    #[test]
    fn the_root_array_is_the_tree_and_takes_no_row_of_its_own() {
        assert_eq!(rows("[1, 2]"), vec![(0, "1".into()), (0, "2".into())]);
    }

    #[test]
    fn a_bare_scalar_is_one_row() {
        assert_eq!(rows("7"), vec![(0, "7".into())]);
    }

    #[test]
    fn the_reserved_height_counts_every_row_that_is_drawn() {
        let json = "[1, [2, 3], 4]";
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        let p = TreeProgram::from_json_scaled(&v, BASE_FONT);
        let drawn: usize = p.nodes.iter().map(TreeNode::row_count).sum();
        assert_eq!(p.height(), drawn as f32 * node_height(BASE_FONT));
        assert!(element_height(&v, BASE_FONT) > p.height());
    }

    #[test]
    fn a_multi_line_string_keeps_its_quotes_at_the_two_ends() {
        let nodes = nodes("[\"fn b(a) {\\n    return a\\n}\"]");
        assert_eq!(nodes.len(), 1);
        assert_eq!(
            nodes[0].lines,
            vec!["\"fn b(a) {".to_string(), "    return a".into(), "}\"".into()]
        );
    }

    #[test]
    fn a_multi_line_string_reserves_a_row_for_every_line() {
        let v: serde_json::Value = serde_json::from_str("[[\"a\\nb\\nc\", 0.0]]").unwrap();
        let p = TreeProgram::from_json_scaled(&v, BASE_FONT);
        let drawn: usize = p.nodes.iter().map(TreeNode::row_count).sum();
        assert_eq!(drawn, 5);
        assert_eq!(p.height(), drawn as f32 * node_height(BASE_FONT));
    }

    #[test]
    fn continuation_rows_hang_past_the_branch_and_the_opening_quote() {
        let nodes = nodes("[[\"a\\nb\"]]");
        let string = &nodes[1];
        assert_eq!(string.depth(), 1);
        assert_eq!(string.lead_glyphs(0), 3);
        assert_eq!(string.lead_glyphs(1), 4);
    }

    #[test]
    fn the_reserved_width_covers_the_widest_line_of_every_node() {
        let v: serde_json::Value =
            serde_json::from_str("[[\"a\\nlonger than the first line\"]]").unwrap();
        let p = TreeProgram::from_json_scaled(&v, BASE_FONT);
        let widest = "longer than the first line".chars().count() + 4;
        let needed =
            indent_px(BASE_FONT) + WIDTH_SLACK + widest as f32 * glyph_width(BASE_FONT);
        assert!(p.width() >= needed, "{} < {needed}", p.width());
    }

    #[test]
    fn a_spine_stays_open_exactly_while_a_sibling_is_still_to_come() {
        for json in [
            "[[1, [2, 3], 4], [5]]",
            "[[[1, 2], [3]], 4]",
            "[[\"a\\nb\", [1, 2]], 3]",
            "[[[[9]]]]",
        ] {
            let nodes = nodes(json);
            for (i, node) in nodes.iter().enumerate() {
                for (level, open) in node.spines.iter().enumerate() {
                    let sibling_follows = nodes[i + 1..]
                        .iter()
                        .find(|other| other.depth() <= level + 1)
                        .is_some_and(|other| other.depth() == level + 1);
                    assert_eq!(
                        *open, sibling_follows,
                        "{json}: node {i} {:?} level {level}",
                        node.lines
                    );
                }
            }
        }
    }

    #[test]
    fn a_typed_object_is_labelled_by_its_type() {
        assert_eq!(
            rows("[{\"__type\": \"Point\", \"x\": 1}]"),
            vec![(0, "Point".into()), (1, "x: 1".into())]
        );
    }

    #[test]
    fn object_fields_are_named_children() {
        assert_eq!(
            rows("[{\"a\": 1, \"b\": [2]}]"),
            vec![
                (0, "{object}".into()),
                (1, "a: 1".into()),
                (1, "b: [array]".into()),
                (2, "2".into()),
            ]
        );
    }

    #[test]
    fn a_named_multi_line_field_hangs_past_its_key() {
        let nodes = nodes("[{\"src\": \"a\\nb\"}]");
        let field = &nodes[1];
        assert_eq!(field.lines[0], "src: \"a");
        assert_eq!(field.lead_glyphs(1), 3 + "src: ".len() + 1);
    }
}
