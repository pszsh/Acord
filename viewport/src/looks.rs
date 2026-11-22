use acord_core::markup::{Ink, Look, NoteKind, Piece, Rgba, Role};
use iced_wgpu::core::font::{Style as FontStyle, Weight};
use iced_wgpu::core::text::{Highlight, Span};
use iced_wgpu::core::{border, Background, Border, Color, Font};

use crate::palette;

pub const MARKER_SCALE: f32 = 0.78;
const HIGHLIGHT_RADIUS: f32 = 3.0;

pub fn rgba(c: Rgba) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

pub fn ink(ink: Ink) -> Color {
    match ink {
        Ink::Css(c) => rgba(c),
        Ink::Slot(n) => crate::syntax::rainbow_color(n as u32),
    }
}

pub fn font(look: &Look, base: Font) -> Font {
    let weight = match look.bold {
        Some(true) => Weight::Bold,
        Some(false) => Weight::Normal,
        None => base.weight,
    };
    let style = match look.italic {
        Some(true) => FontStyle::Italic,
        Some(false) => FontStyle::Normal,
        None => base.style,
    };
    Font { weight, style, ..base }
}

pub fn highlight(background: Rgba) -> Highlight {
    Highlight {
        background: Background::Color(rgba(background)),
        border: Border { radius: border::Radius::from(HIGHLIGHT_RADIUS), ..Border::default() },
    }
}

pub fn dress<'a, L>(mut span: Span<'a, L, Font>, look: &Look) -> Span<'a, L, Font> {
    if look.is_plain() {
        return span;
    }
    if let Some(color) = look.color {
        span = span.color(ink(color));
    }
    if let Some(base) = span.font {
        span = span.font(font(look, base));
    }
    if let Some(bg) = look.background {
        span.highlight = Some(highlight(bg));
    }
    span.underline = look.underline.unwrap_or(span.underline);
    span.strikethrough = look.strike.unwrap_or(span.strikethrough);
    span
}

pub fn note_color(kind: NoteKind) -> Color {
    let p = palette::current();
    match kind {
        NoteKind::Term => p.blue,
        NoteKind::Source | NoteKind::Note => p.sapphire,
    }
}

pub fn piece_spans<'a>(pieces: &[Piece], base: Font, size: f32, text_color: Color) -> Vec<Span<'a, usize, Font>> {
    let p = palette::current();
    pieces
        .iter()
        .map(|piece| match piece.role {
            Role::Note(kind, entry) => note_span(piece.text.clone(), kind, entry, size),
            Role::Text | Role::Code | Role::Link => {
                let (font_of, color) = match piece.role {
                    Role::Code => (crate::fonts::CODE_FONT, text_color),
                    Role::Link => (base, p.blue),
                    _ => (base, text_color),
                };
                dress(Span::new(piece.text.clone()).font(font_of).color(color), &piece.look)
            }
        })
        .collect()
}

pub fn note_span<'a>(text: String, kind: NoteKind, entry: usize, font_size: f32) -> Span<'a, usize, Font> {
    let span = Span::new(text).color(note_color(kind)).font(crate::fonts::TEXT_FONT).link(entry);
    match kind {
        NoteKind::Term => span,
        NoteKind::Source | NoteKind::Note => span.size(font_size * MARKER_SCALE),
    }
}
