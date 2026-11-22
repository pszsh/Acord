#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

impl Rgba {
    pub const fn opaque(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    Css(Rgba),
    Slot(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub background: Option<Rgba>,
    pub color: Option<Ink>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
}

impl Look {
    pub fn from_css(body: &str) -> Look {
        let mut look = Look::default();
        for (prop, value) in declarations(body) {
            look.apply(&prop, &value);
        }
        look
    }

    fn apply(&mut self, prop: &str, value: &str) {
        match prop {
            "background" | "background-color" => self.background = background_color(value),
            "color" => self.color = parse_color(value).map(Ink::Css),
            "font-weight" => self.bold = weight_is_bold(value),
            "font-style" => self.italic = style_is_italic(value),
            "text-decoration" | "text-decoration-line" => {
                let words: Vec<&str> = value.split_whitespace().collect();
                self.underline = Some(words.contains(&"underline"));
                self.strike = Some(words.contains(&"line-through"));
            }
            _ => {}
        }
    }

    pub fn over(self, later: Look) -> Look {
        Look {
            background: later.background.or(self.background),
            color: later.color.or(self.color),
            bold: later.bold.or(self.bold),
            italic: later.italic.or(self.italic),
            underline: later.underline.or(self.underline),
            strike: later.strike.or(self.strike),
        }
    }

    pub fn with_contrast(self) -> Look {
        match (self.color, self.background) {
            (None, Some(bg)) if bg.a > 0.5 => Look { color: Some(Ink::Css(contrast_text(bg))), ..self },
            _ => self,
        }
    }

    pub fn is_plain(&self) -> bool {
        *self == Look::default()
    }
}

fn weight_is_bold(value: &str) -> Option<bool> {
    match value.trim() {
        "bold" | "bolder" => Some(true),
        "normal" | "lighter" => Some(false),
        number => number.parse::<u32>().ok().map(|w| w >= 600),
    }
}

fn style_is_italic(value: &str) -> Option<bool> {
    match value.trim() {
        "italic" | "oblique" => Some(true),
        "normal" => Some(false),
        _ => None,
    }
}

pub fn declarations(body: &str) -> Vec<(String, String)> {
    fn push(piece: &str, out: &mut Vec<(String, String)>) {
        let Some(colon) = piece.find(':') else { return };
        let prop = piece[..colon].trim().to_ascii_lowercase();
        let value = piece[colon + 1..].trim();
        if !prop.is_empty() && !value.is_empty() {
            out.push((prop, value.to_string()));
        }
    }
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut depth = 0i32;
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            quote @ (b'"' | b'\'') => {
                if let Some(close) = body[i + 1..].find(quote as char) {
                    i += close + 1;
                }
            }
            b';' if depth == 0 => {
                push(&body[start..i], &mut out);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    push(&body[start..], &mut out);
    out
}

const NAMED: &[(&str, Rgba)] = &[
    ("white", Rgba::opaque(255, 255, 255)),
    ("black", Rgba::opaque(0, 0, 0)),
    ("red", Rgba::opaque(255, 0, 0)),
    ("green", Rgba::opaque(0, 128, 0)),
    ("blue", Rgba::opaque(0, 0, 255)),
    ("yellow", Rgba::opaque(255, 255, 0)),
    ("orange", Rgba::opaque(255, 165, 0)),
    ("purple", Rgba::opaque(128, 0, 128)),
    ("pink", Rgba::opaque(255, 192, 203)),
    ("gray", Rgba::opaque(128, 128, 128)),
    ("grey", Rgba::opaque(128, 128, 128)),
    ("teal", Rgba::opaque(0, 128, 128)),
    ("navy", Rgba::opaque(0, 0, 128)),
    ("maroon", Rgba::opaque(128, 0, 0)),
    ("olive", Rgba::opaque(128, 128, 0)),
    ("lime", Rgba::opaque(0, 255, 0)),
    ("aqua", Rgba::opaque(0, 255, 255)),
    ("cyan", Rgba::opaque(0, 255, 255)),
    ("fuchsia", Rgba::opaque(255, 0, 255)),
    ("magenta", Rgba::opaque(255, 0, 255)),
    ("silver", Rgba::opaque(192, 192, 192)),
    ("gold", Rgba::opaque(255, 215, 0)),
    ("brown", Rgba::opaque(165, 42, 42)),
    ("crimson", Rgba::opaque(220, 20, 60)),
    ("coral", Rgba::opaque(255, 127, 80)),
    ("salmon", Rgba::opaque(250, 128, 114)),
    ("tomato", Rgba::opaque(255, 99, 71)),
    ("indigo", Rgba::opaque(75, 0, 130)),
    ("violet", Rgba::opaque(238, 130, 238)),
    ("khaki", Rgba::opaque(240, 230, 140)),
    ("darkred", Rgba::opaque(139, 0, 0)),
    ("darkgreen", Rgba::opaque(0, 100, 0)),
    ("darkblue", Rgba::opaque(0, 0, 139)),
    ("lightgreen", Rgba::opaque(144, 238, 144)),
    ("lightblue", Rgba::opaque(173, 216, 230)),
    ("lightgray", Rgba::opaque(211, 211, 211)),
    ("lightgrey", Rgba::opaque(211, 211, 211)),
    ("darkgray", Rgba::opaque(169, 169, 169)),
    ("darkgrey", Rgba::opaque(169, 169, 169)),
    ("forestgreen", Rgba::opaque(34, 139, 34)),
    ("firebrick", Rgba::opaque(178, 34, 34)),
    ("goldenrod", Rgba::opaque(218, 165, 32)),
    ("transparent", Rgba { r: 0, g: 0, b: 0, a: 0.0 }),
];

pub fn parse_color(value: &str) -> Option<Rgba> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        return parse_hex(hex);
    }
    if let Some(args) = v.strip_prefix("rgba(").or_else(|| v.strip_prefix("rgb(")) {
        return parse_rgb_args(args.strip_suffix(')')?);
    }
    NAMED.iter().find(|(name, _)| *name == v).map(|(_, c)| *c)
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|n| n * 17);
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let alpha = |b: u8| b as f32 / 255.0;
    match hex.len() {
        3 => Some(Rgba::opaque(nibble(0)?, nibble(1)?, nibble(2)?)),
        4 => Some(Rgba { r: nibble(0)?, g: nibble(1)?, b: nibble(2)?, a: alpha(nibble(3)?) }),
        6 => Some(Rgba::opaque(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Rgba { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: alpha(byte(6)?) }),
        _ => None,
    }
}

fn parse_rgb_args(args: &str) -> Option<Rgba> {
    let parts: Vec<&str> = args
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    let channel = |p: &str| -> Option<u8> {
        match p.strip_suffix('%') {
            Some(pct) => pct.parse::<f32>().ok().map(|v| (v.clamp(0.0, 100.0) * 2.55).round() as u8),
            None => p.parse::<f32>().ok().map(|v| v.clamp(0.0, 255.0).round() as u8),
        }
    };
    let alpha = |p: &str| -> Option<f32> {
        match p.strip_suffix('%') {
            Some(pct) => pct.parse::<f32>().ok().map(|v| (v / 100.0).clamp(0.0, 1.0)),
            None => p.parse::<f32>().ok().map(|v| v.clamp(0.0, 1.0)),
        }
    };
    match parts.as_slice() {
        [r, g, b] => Some(Rgba::opaque(channel(r)?, channel(g)?, channel(b)?)),
        [r, g, b, a] => Some(Rgba { r: channel(r)?, g: channel(g)?, b: channel(b)?, a: alpha(a)? }),
        _ => None,
    }
}

pub fn background_color(value: &str) -> Option<Rgba> {
    if let Some(c) = parse_color(value) {
        return Some(c);
    }
    let mut rest = value.trim();
    while !rest.is_empty() {
        let space = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word_end = match rest.find('(') {
            Some(open) if open < space => rest.find(')').map(|close| close + 1).unwrap_or(rest.len()),
            _ => space,
        };
        if let Some(c) = parse_color(&rest[..word_end]) {
            return Some(c);
        }
        rest = rest[word_end..].trim_start();
    }
    None
}

fn relative_luminance(c: Rgba) -> f64 {
    let channel = |v: u8| {
        let v = v as f64 / 255.0;
        match v <= 0.03928 {
            true => v / 12.92,
            false => ((v + 0.055) / 1.055).powf(2.4),
        }
    };
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

pub const LIGHT_TEXT: Rgba = Rgba::opaque(255, 255, 255);
pub const DARK_TEXT: Rgba = Rgba::opaque(17, 17, 17);

pub fn contrast_text(bg: Rgba) -> Rgba {
    let l = relative_luminance(bg);
    let dark = relative_luminance(DARK_TEXT);
    match (1.0 + 0.05) / (l + 0.05) >= (l + 0.05) / (dark + 0.05) {
        true => LIGHT_TEXT,
        false => DARK_TEXT,
    }
}
