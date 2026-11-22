use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::ops::Range;

use acord_viewport::blocks::{classify_spans, split_lines, SpanKind};
use acord_viewport::editor::{is_source_extension, lang_from_extension, lang_from_text};
use acord_viewport::fonts::{BUNDLED, BUNDLED_FILES, CODE, HEADING, TEXT, TEXT_FONT};
use acord_viewport::heading_block::HeadingLevel;
use acord_viewport::palette::{self, Palette, KICAD, LATTE};
use acord_viewport::sidecar::extract_archive;
use acord_viewport::syntax::{highlight_color, highlight_font, scan_user_idents_in, shown_lines, LineDecor, ShownLine};
use base64::Engine as _;
use iced_core::font::{Family, Style, Weight};

pub const MAX_LINES: usize = 5000;
pub const MAX_BYTES: usize = 512 * 1024;

const THEMES: [(&str, &Palette); 2] = [("latte", &LATTE), ("kicad", &KICAD)];

#[derive(Debug, PartialEq, Eq)]
pub struct Capped<'a> {
    pub text: &'a str,
    pub shown: usize,
    pub total: usize,
}

impl Capped<'_> {
    pub fn note(&self) -> Option<String> {
        (self.shown < self.total).then(|| format!("Showing the first {} of {} lines.", self.shown, self.total))
    }
}

pub fn capped(text: &str) -> Capped<'_> {
    let total = text.split_inclusive('\n').count();
    let mut end = 0;
    let mut shown = 0;
    for line in text.split_inclusive('\n') {
        if shown == MAX_LINES || end + line.len() > MAX_BYTES {
            break;
        }
        end += line.len();
        shown += 1;
    }
    if shown == 0 && !text.is_empty() {
        end = (0..=MAX_BYTES.min(text.len())).rev().find(|&at| text.is_char_boundary(at)).unwrap_or(0);
        shown = 1;
    }
    Capped { text: &text[..end], shown, total }
}

#[derive(Default)]
struct Page {
    html: String,
    kinds: BTreeSet<u8>,
}

impl Page {
    fn line(&mut self, line: &ShownLine) {
        let bytes = line.text.len();
        let mut kind_at: Vec<Option<u8>> = vec![None; bytes];
        for (range, kind) in &line.spans {
            kind_at[clipped(range, bytes)].iter_mut().for_each(|k| *k = Some(*kind));
        }
        let mut hidden = vec![false; bytes];
        for range in &line.hidden {
            hidden[clipped(range, bytes)].iter_mut().for_each(|h| *h = true);
        }
        let mut at = 0;
        while at < bytes {
            if hidden[at] {
                at += 1;
                continue;
            }
            let kind = kind_at[at];
            let mut end = at + 1;
            while end < bytes && !hidden[end] && kind_at[end] == kind {
                end += 1;
            }
            while !line.text.is_char_boundary(end) {
                end += 1;
            }
            let text = escaped(&line.text[at..end]);
            match kind {
                Some(kind) => {
                    self.kinds.insert(kind);
                    write!(self.html, "<span class=\"k{kind}\">{text}</span>").expect("writing to a string");
                }
                None => self.html.push_str(&text),
            }
            at = end;
        }
    }

    fn code(&mut self, text: &str, lang: &str, idents: HashMap<String, u8>) {
        self.html.push_str("<pre class=\"code\">");
        for (i, line) in shown_lines(text, lang, idents, false).iter().enumerate() {
            if i > 0 {
                self.html.push('\n');
            }
            self.line(line);
        }
        self.html.push_str("</pre>");
    }

    fn prose(&mut self, text: &str, idents: HashMap<String, u8>) {
        for line in shown_lines(text, "", idents, true) {
            let decor = match line.decor {
                LineDecor::CodeBlock | LineDecor::FenceMarker => " code",
                LineDecor::Blockquote => " quote",
                LineDecor::HorizontalRule => " rule",
                LineDecor::None => "",
            };
            write!(self.html, "<div class=\"line{decor}\">").expect("writing to a string");
            self.line(&line);
            self.html.push_str("</div>");
        }
    }

    fn table(&mut self, rows: &[Vec<String>]) {
        self.html.push_str("<table class=\"acord-table\">");
        for (i, row) in rows.iter().enumerate() {
            let cell = if i == 0 { "th" } else { "td" };
            self.html.push_str("<tr>");
            for value in row {
                write!(self.html, "<{cell}>{}</{cell}>", escaped(value)).expect("writing to a string");
            }
            self.html.push_str("</tr>");
        }
        self.html.push_str("</table>");
    }

    fn document(&mut self, text: &str) {
        let idents = scan_user_idents_in(text);
        let lines = split_lines(text);
        for span in classify_spans(&lines) {
            match span.kind {
                SpanKind::Text => self.prose(&lines[span.start..span.end].join("\n"), idents.clone()),
                SpanKind::HorizontalRule => self.html.push_str("<hr>"),
                SpanKind::Heading => {
                    let level = HeadingLevel::from_u8(span.heading_level).as_u8();
                    write!(self.html, "<h{level}>{}</h{level}>", escaped(&span.heading_text)).expect("writing to a string");
                }
                SpanKind::Table => self.table(&span.table_rows),
            }
        }
    }
}

fn clipped(range: &Range<usize>, bytes: usize) -> Range<usize> {
    range.start.min(bytes)..range.end.min(bytes)
}

fn body(text: &str, extension: &str) -> Page {
    let mut page = Page::default();
    let lang = lang_from_extension(extension).or_else(|| lang_from_text(text));
    match is_source_extension(extension) || lang.is_some() {
        true => page.code(text, lang.as_deref().unwrap_or_default(), scan_user_idents_in(text)),
        false => page.document(text),
    }
    page
}

pub fn page(name: &str, source: &str, extension: &str) -> String {
    let document = extract_archive(source).markdown;
    let capped = capped(&document);
    let mut page = body(capped.text, extension);
    if let Some(note) = capped.note() {
        write!(page.html, "<p class=\"truncated\">{}</p>", escaped(&note)).expect("writing to a string");
    }
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>{}{}{}{}</style></head><body>{}</body></html>",
        escaped(name),
        faces(),
        colors(&page.kinds),
        fonts(&page.kinds),
        layout(),
        page.html,
    )
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn face_of(file: &str) -> (&str, u16, &'static str) {
    let (family, variant) = file.split_once('-').unwrap_or((file, ""));
    let (weight, style) = match variant {
        "" => (400, "normal"),
        "Italic" => (400, "italic"),
        "Oblique" => (400, "oblique"),
        "BoldOblique" => (700, "oblique"),
        "Medium" => (500, "normal"),
        "Semibold" => (600, "normal"),
        "Bold" => (700, "normal"),
        "BoldItalic" => (700, "italic"),
        "Black" => (900, "normal"),
        other => panic!("{file}: `{other}` is not a weight Acord's fonts are drawn in"),
    };
    (family, weight, style)
}

fn faces() -> String {
    let mut css = String::new();
    for (file, woff2) in BUNDLED_FILES.iter().zip(BUNDLED) {
        let (family, weight, style) = face_of(file);
        let data = base64::engine::general_purpose::STANDARD.encode(woff2);
        write!(
            css,
            "@font-face{{font-family:\"{family}\";font-weight:{weight};font-style:{style};src:url(data:font/woff2;base64,{data}) format(\"woff2\");}}"
        )
        .expect("writing to a string");
    }
    css
}

fn hex(color: iced_core::Color) -> String {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(color.r), channel(color.g), channel(color.b))
}

const LEVELS: [HeadingLevel; 4] = [HeadingLevel::H1, HeadingLevel::H2, HeadingLevel::H3, HeadingLevel::H4];

fn variables(theme: &str, p: &Palette, kinds: &BTreeSet<u8>) -> String {
    palette::set_theme(theme);
    let surface = palette::widget_surface();
    let mut css = format!(
        ":root{{--base:{};--text:{};--subtext:{};--surface0:{};--surface2:{};--overlay:{};--lavender:{};--cell:{};--cell-border:{};--cell-head:{};}}",
        hex(p.base),
        hex(p.text),
        hex(p.subtext0),
        hex(p.surface0),
        hex(p.surface2),
        hex(p.overlay1),
        hex(p.lavender),
        hex(surface.fill),
        hex(surface.border),
        hex(surface.header_accent),
    );
    for level in LEVELS {
        write!(css, "h{}{{color:{};}}", level.as_u8(), hex(level.color(p))).expect("writing to a string");
    }
    for kind in kinds {
        write!(css, ".k{kind}{{color:{};}}", hex(highlight_color(*kind))).expect("writing to a string");
    }
    css
}

fn colors(kinds: &BTreeSet<u8>) -> String {
    let [(light, light_palette), (dark, dark_palette)] = THEMES;
    format!(
        "{}@media (prefers-color-scheme: dark){{{}}}",
        variables(light, light_palette, kinds),
        variables(dark, dark_palette, kinds),
    )
}

fn weight_number(weight: Weight) -> u16 {
    match weight {
        Weight::Thin => 100,
        Weight::ExtraLight => 200,
        Weight::Light => 300,
        Weight::Normal => 400,
        Weight::Medium => 500,
        Weight::Semibold => 600,
        Weight::Bold => 700,
        Weight::ExtraBold => 800,
        Weight::Black => 900,
    }
}

fn fonts(kinds: &BTreeSet<u8>) -> String {
    let mut css = String::new();
    for kind in kinds {
        let Some(font) = highlight_font(*kind, TEXT_FONT) else { continue };
        let family = match font.family {
            Family::Name(name) if font.family != TEXT_FONT.family => format!("font-family:\"{name}\";"),
            _ => String::new(),
        };
        let style = match font.style {
            Style::Normal => "normal",
            Style::Italic => "italic",
            Style::Oblique => "oblique",
        };
        write!(css, ".k{kind}{{{family}font-weight:{};font-style:{style};}}", weight_number(font.weight)).expect("writing to a string");
    }
    css
}

fn layout() -> String {
    let mut css = format!(
        "html{{background:var(--base);}}\
         body{{margin:0;padding:24px 32px;background:var(--base);color:var(--text);font-family:\"{TEXT}\";font-size:15px;line-height:1.5;}}\
         .line{{white-space:pre-wrap;word-wrap:break-word;min-height:1.5em;}}\
         .line.code{{font-family:\"{CODE}\";font-size:13px;background:color-mix(in srgb,var(--surface2) 15%,transparent);padding:0 8px;}}\
         .line.quote{{border-left:3px solid var(--lavender);padding-left:9px;}}\
         .line.rule{{border-top:1px solid var(--overlay);}}\
         pre.code{{font-family:\"{CODE}\";font-size:13px;white-space:pre-wrap;word-wrap:break-word;margin:0;}}\
         hr{{border:none;border-top:1px solid var(--overlay);}}\
         table.acord-table{{border-collapse:collapse;background:var(--cell);margin:6px 0;}}\
         table.acord-table th,table.acord-table td{{border:1px solid var(--cell-border);padding:4px 8px;color:var(--text);}}\
         table.acord-table th{{color:var(--cell-head);font-weight:600;}}\
         p.truncated{{color:var(--subtext);font-style:italic;margin-top:16px;}}"
    );
    for level in LEVELS {
        let n = level.as_u8();
        write!(
            css,
            "h{n}{{font-family:\"{HEADING}\";font-weight:{};font-size:{}em;margin:0.4em 0 0.2em;}}",
            weight_number(level.weight()),
            level.scale(),
        )
        .expect("writing to a string");
    }
    css
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

fn dark_colour_of(source: &str, extension: &str, word: &str) -> Result<String, String> {
    let shown = page("sample", source, extension);
    let closing = format!(">{word}</span>");
    let at = shown.find(&closing).ok_or_else(|| format!("`{word}` has no span of its own"))?;
    let opening = shown[..at].rfind("<span class=\"").ok_or("the span has no class")?;
    let class = &shown[opening + "<span class=\"".len()..at - 1];
    let dark = &shown[shown.find("@media (prefers-color-scheme: dark)").ok_or("the page has no dark colours")?..];
    let rule = format!(".{class}{{color:");
    let start = dark.find(&rule).ok_or_else(|| format!("no dark colour for .{class}"))? + rule.len();
    Ok(dark[start..start + 7].to_string())
}

#[sapling::seed(body)]
fn a_rust_keyword_takes_the_editors_keyword_colour() -> Result<(), String> {
    is(dark_colour_of("unsafe fn f() {}\n", "rs", "unsafe"), Ok(hex(KICAD.mauve)), "`unsafe` in a .rs file, dark")
}

#[sapling::breaks(a_rust_keyword_takes_the_editors_keyword_colour)]
fn the_same_line_in_a_text_file_is_not_highlighted() -> Result<(), String> {
    is(dark_colour_of("unsafe fn f() {}\n", "txt", "unsafe"), Ok(hex(KICAD.mauve)), "`unsafe` in a .txt file, dark")
}

fn table_html(source: &str) -> String {
    body(source, "md").html
}

const TABLE: &str = "<table class=\"acord-table\"><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table>";

#[sapling::seed(body)]
fn a_markdown_table_renders_as_acords_table() -> Result<(), String> {
    is(table_html("| a | b |\n|---|---|\n| 1 | 2 |"), TABLE.to_string(), "a two-column table with a header")
}

#[sapling::breaks(a_markdown_table_renders_as_acords_table)]
fn rows_without_a_separator_are_not_a_table() -> Result<(), String> {
    is(table_html("| a | b |\n| 1 | 2 |"), TABLE.to_string(), "two rows with no separator line")
}

fn lines(count: usize) -> String {
    vec!["x"; count].join("\n")
}

#[sapling::seed(capped)]
fn a_file_past_the_cap_says_how_much_is_shown() -> Result<(), String> {
    let long = lines(MAX_LINES + 1);
    is(capped(&long).note(), Some(format!("Showing the first {MAX_LINES} of {} lines.", MAX_LINES + 1)), "a file one line past the cap")
}

#[sapling::breaks(a_file_past_the_cap_says_how_much_is_shown)]
fn a_file_at_the_cap_shows_everything() -> Result<(), String> {
    let full = lines(MAX_LINES);
    is(capped(&full).note(), Some(format!("Showing the first {MAX_LINES} of {} lines.", MAX_LINES + 1)), "a file exactly at the cap")
}
