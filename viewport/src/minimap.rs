use iced_wgpu::core::{
    alignment, mouse, Color, Element, Font, Length, Theme,
};
use iced_widget::{column, container, mouse_area, text};

use crate::palette;
use crate::syntax;

#[derive(Clone, Debug)]
pub struct MapEntry {
    pub kind: DeclKind,
    pub name: String,
    pub trait_group: Option<String>,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeclKind {
    Fn,
    Impl,
    Trait,
    Struct,
    Let,
    Heading,
    Mod,
    Enum,
}

impl DeclKind {
    pub fn label(&self) -> &'static str {
        match self {
            DeclKind::Fn => "fn",
            DeclKind::Impl => "impl",
            DeclKind::Trait => "trait",
            DeclKind::Struct => "struct",
            DeclKind::Let => "let",
            DeclKind::Heading => "#",
            DeclKind::Mod => "mod",
            DeclKind::Enum => "enum",
        }
    }
}

/// extracts named declarations from cordial/markdown source.
pub fn extract_declarations(source: &str) -> Vec<MapEntry> {
    let mut entries = Vec::new();
    for (line_idx, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(entry) = classify_decl(trimmed, line_idx) {
            entries.push(entry);
        }
    }
    entries
}

fn classify_decl(trimmed: &str, line: usize) -> Option<MapEntry> {
    let stripped = strip_visibility(trimmed);

    if let Some(rest) = stripped.strip_prefix("fn ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Fn, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("async fn ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Fn, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("unsafe fn ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Fn, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("impl ") {
        return Some(parse_impl_entry(rest, line));
    }
    if let Some(rest) = stripped.strip_prefix("trait ") {
        let name = ident_at_start(rest)?;
        let group = name.clone();
        return Some(MapEntry { kind: DeclKind::Trait, name, trait_group: Some(group), line });
    }
    if let Some(rest) = stripped.strip_prefix("struct ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Struct, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("enum ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Enum, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("mod ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Mod, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("type ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Struct, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("const ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Let, name, trait_group: None, line });
    }
    if let Some(rest) = stripped.strip_prefix("static ") {
        let name = ident_at_start(rest)?;
        return Some(MapEntry { kind: DeclKind::Let, name, trait_group: None, line });
    }
    if let Some(rest) = trimmed.strip_prefix("let ") {
        let name = ident_at_start(rest)?;
        if rest.contains('=') {
            return Some(MapEntry { kind: DeclKind::Let, name, trait_group: None, line });
        }
    }
    if trimmed.starts_with('#') && !trimmed.starts_with("#!") {
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        let text = trimmed[level..].trim();
        if !text.is_empty() {
            return Some(MapEntry {
                kind: DeclKind::Heading,
                name: text.to_string(),
                trait_group: None,
                line,
            });
        }
    }
    None
}

fn parse_impl_entry(rest: &str, line: usize) -> MapEntry {
    let words: Vec<&str> = rest.split_whitespace().collect();
    if words.len() >= 3 && words[1] == "for" {
        let trait_name = words[0].to_string();
        let type_name = words[2].trim_matches('{').to_string();
        MapEntry {
            kind: DeclKind::Impl,
            name: format!("{} for {}", trait_name, type_name),
            trait_group: Some(trait_name),
            line,
        }
    } else {
        let type_name = words.first().map(|w| w.trim_matches('{')).unwrap_or("").to_string();
        MapEntry {
            kind: DeclKind::Impl,
            name: type_name,
            trait_group: None,
            line,
        }
    }
}

/// strips `pub`, `pub(crate)`, `pub(super)`, `pub(in path)` from the front.
fn strip_visibility(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("pub(") {
        if let Some(end) = rest.find(')') {
            let after = &rest[end + 1..];
            return after.trim_start();
        }
    }
    if let Some(rest) = s.strip_prefix("pub ") {
        return rest.trim_start();
    }
    s
}

fn ident_at_start(s: &str) -> Option<String> {
    let s = s.trim_start();
    let end = s.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(s.len());
    if end == 0 { return None; }
    Some(s[..end].to_string())
}

/// assigns rainbow slots to trait groups.
fn trait_color_map(entries: &[MapEntry]) -> std::collections::HashMap<String, u8> {
    let mut map = std::collections::HashMap::new();
    let mut next: u32 = 0;
    for e in entries {
        if let Some(ref group) = e.trait_group {
            if !map.contains_key(group) {
                let slot = ((next * syntax::USER_IDENT_HOP as u32)
                    % syntax::USER_IDENT_PALETTE_SIZE as u32) as u8;
                map.insert(group.clone(), slot);
                next += 1;
            }
        }
    }
    map
}

fn entry_color(entry: &MapEntry, color_map: &std::collections::HashMap<String, u8>) -> Color {
    let p = palette::current();
    if let Some(ref group) = entry.trait_group {
        if let Some(&slot) = color_map.get(group) {
            return syntax::rainbow_color(slot as u32);
        }
    }
    match entry.kind {
        DeclKind::Fn => p.blue,
        DeclKind::Impl => p.mauve,
        DeclKind::Trait => p.green,
        DeclKind::Struct => p.peach,
        DeclKind::Enum => p.yellow,
        DeclKind::Let => p.overlay1,
        DeclKind::Heading => p.text,
        DeclKind::Mod => p.teal,
    }
}

#[derive(Clone)]
pub struct MinimapData {
    pub entries: Vec<MapEntry>,
    pub hovered: bool,
    pub suppressed: bool,
}

/// builds the minimap as a clickable declaration list.
pub fn minimap<'a, M>(
    data: MinimapData,
    width: f32,
    font_size: f32,
    on_jump: impl Fn(usize) -> M + 'a,
) -> Element<'a, M, Theme, iced_wgpu::Renderer>
where
    M: Clone + 'static,
{
    let p = palette::current();
    let color_map = trait_color_map(&data.entries);
    let alpha = if data.suppressed { 0.0 } else if data.hovered { 1.0 } else { 0.35 };

    if alpha == 0.0 || data.entries.is_empty() {
        return container(text(""))
            .width(Length::Fixed(width))
            .height(Length::Fill)
            .into();
    }

    let sz = (font_size * 0.7).max(8.0);
    let mut rows: Vec<Element<'a, M, Theme, iced_wgpu::Renderer>> = Vec::new();

    let _ = p;
    for entry in &data.entries {
        let color = entry_color(entry, &color_map);
        let dimmed = Color { a: alpha, ..color };

        let kind_label = entry.kind.label();
        let display = format!("{} {}", kind_label, entry.name);
        let display = if display.len() > 24 {
            format!("{}...", &display[..21])
        } else {
            display
        };

        let line = entry.line;
        let row_el: Element<'a, M, Theme, iced_wgpu::Renderer> = mouse_area(
            text(display)
                .font(Font::MONOSPACE)
                .size(sz)
                .color(dimmed)
        )
        .on_press(on_jump(line))
        .into();

        rows.push(row_el);
    }

    let col = column(rows)
        .spacing(1.0)
        .width(Length::Fixed(width));

    container(
        iced_widget::scrollable(col).height(Length::Fill)
    )
    .width(Length::Fixed(width))
    .height(Length::Fill)
    .into()
}

// keep for backward compat with the caching system in EditorState
pub type MinimapLine = MapEntry;

pub fn classify_text(text: &str) -> Vec<MinimapLine> {
    extract_declarations(text)
}
