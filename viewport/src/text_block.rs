//! TextBlock: trait-implementing wrapper around text_widget::Content.

use iced_wgpu::core::text::Wrapping;
use iced_wgpu::core::text::highlighter::Format;
use iced_wgpu::core::{
    Background, Border, Color, Element, Length, Padding, Point, Theme,
};
use crate::text_widget::{self, Style};

use crate::block::{Block, BlockCommand, LayeredView, ViewCtx};
use crate::palette;
use crate::selection::{BlockId, InnerPath};
use crate::syntax::{self, BlockHighlights, SyntaxHighlighter, SyntaxSettings};

pub const PADDING: f32 = 8.0;

pub struct TextBlock {
    pub id: BlockId,
    pub content: text_widget::Content,
    /// Document-relative starting line. Maintained by `recount_lines`.
    pub start_line: usize,
    /// Language hint for syntax highlighting.
    pub lang: String,
    pub highlights: Option<std::sync::Arc<BlockHighlights>>,
}

impl TextBlock {
    pub fn unwrapped_height(&self, line_height: f32) -> f32 {
        self.content.line_count() as f32 * line_height + PADDING * 2.0
    }

    pub fn new(id: BlockId, text: &str, start_line: usize, lang: String) -> Self {
        Self {
            id,
            content: text_widget::Content::with_text(text),
            start_line,
            lang,
            highlights: None,
        }
    }
}

impl<Message: Clone + 'static> Block<Message> for TextBlock {
    fn id(&self) -> BlockId {
        self.id
    }

    fn kind_tag(&self) -> &'static str {
        "text"
    }

    fn start_line(&self) -> usize {
        self.start_line
    }

    fn set_start_line(&mut self, line: usize) {
        self.start_line = line;
    }

    fn line_count(&self) -> usize {
        self.content.line_count()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn view<'a>(&'a self, ctx: &ViewCtx<'_, Message>) -> LayeredView<'a, Message> {
        let block_idx = ctx.block_index;
        let on_action = ctx.on_text_action;

        let editor = text_widget::TextEditor::new(&self.content)
            .on_action(move |action| on_action(block_idx, action))
            .font(ctx.font)
            .size(ctx.font_size)
            .height(Length::Fill)
            .padding(Padding::new(PADDING))
            .wrapping(Wrapping::WordOrGlyph)
            .style(|_theme: &Theme, _status: text_widget::Status| {
                let p = palette::current();
                Style {
                    background: Background::Color(p.base),
                    border: Border::default(),
                    placeholder: p.overlay0,
                    value: p.text,
                    selection: Color { a: 0.4, ..p.blue },
                }
            });

        let source = self.content.text();
        let settings = SyntaxSettings {
            lang: self.lang.clone(),
            user_idents: syntax::scan_user_idents_in(&source),
            rules: syntax::SyntaxRules::cordial(),
            source,
            written: Vec::new(),
            highlights: self.highlights.clone().unwrap_or_else(BlockHighlights::none),
        };
        let editor_el: Element<'a, Message, Theme, iced_wgpu::Renderer> = editor
            .highlight_with::<SyntaxHighlighter>(
                settings,
                |highlight, _theme, font| Format {
                    color: Some(syntax::highlight_color(highlight.kind)),
                    font: highlight.font(font),
                },
            )
            .into();

        LayeredView::just(editor_el)
    }

    fn to_md(&self) -> String {
        self.content.text()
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
