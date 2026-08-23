use iced_wgpu::core::{Alignment, Background, Border, Color, Element, Event, Length, Padding, Point, Rectangle, Shadow, Theme};
use iced_wgpu::core::mouse;
use iced_widget::canvas::{self, Canvas};
use iced_widget::image::Handle;
use iced_widget::{column, container, image, row, stack, text, Space};

use crate::palette;
use crate::syntax;

#[derive(Debug, Clone, Copy)]
pub enum ColorMsg {
    Sv(f32, f32),
    Hue(f32),
    Alpha(f32),
}

#[derive(Debug, Clone, Copy)]
enum StripKind {
    Sv,
    Hue,
    Alpha,
}

struct Strip {
    kind: StripKind,
}

impl canvas::Program<ColorMsg, Theme, iced_wgpu::Renderer> for Strip {
    type State = bool;

    fn update(
        &self,
        dragging: &mut bool,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<ColorMsg>> {
        let value_at = |p: Point| -> ColorMsg {
            let fx = ((p.x - bounds.x) / bounds.width).clamp(0.0, 1.0);
            let fy = ((p.y - bounds.y) / bounds.height).clamp(0.0, 1.0);
            match self.kind {
                StripKind::Sv => ColorMsg::Sv(fx, 1.0 - fy),
                StripKind::Hue => ColorMsg::Hue(fx * 360.0),
                StripKind::Alpha => ColorMsg::Alpha(fx),
            }
        };
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if cursor.position_in(bounds).is_some() {
                    *dragging = true;
                    if let Some(p) = cursor.position() {
                        return Some(canvas::Action::publish(value_at(p)).and_capture());
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if *dragging => {
                if let Some(p) = cursor.position() {
                    return Some(canvas::Action::publish(value_at(p)).and_capture());
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if *dragging => {
                *dragging = false;
            }
            _ => {}
        }
        None
    }

    fn draw(
        &self,
        _dragging: &bool,
        _renderer: &iced_wgpu::Renderer,
        _theme: &Theme,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry<iced_wgpu::Renderer>> {
        Vec::new()
    }
}

pub const PANEL_PAD: f32 = 10.0;
pub const GAP: f32 = 8.0;
pub const PAD: f32 = 180.0;
pub const BAR: f32 = 16.0;

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = (h % 360.0 + 360.0) % 360.0;
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

pub fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = (h + 360.0) % 360.0;
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

pub type HexColorSpan = (usize, usize, (f32, f32, f32, f32));

pub fn find_hex_color(line: &str, col: usize) -> Option<HexColorSpan> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i;
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j] as char).is_ascii_hexdigit() {
                j += 1;
            }
            let hex_len = j - (start + 1);
            if matches!(hex_len, 3 | 4 | 6 | 8) && (start..=j).contains(&col)
                && let Some(rgba) = parse_hex(&line[start + 1..j])
            {
                return Some((start, j, rgba));
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    None
}

fn parse_hex(hex: &str) -> Option<(f32, f32, f32, f32)> {
    let bytes: Option<Vec<u8>> = match hex.len() {
        3 | 4 => hex.chars().map(|c| u8::from_str_radix(&format!("{c}{c}"), 16).ok()).collect(),
        6 | 8 => (0..hex.len() / 2).map(|k| u8::from_str_radix(&hex[k * 2..k * 2 + 2], 16).ok()).collect(),
        _ => None,
    };
    let v = bytes?;
    let f = |b: u8| b as f32 / 255.0;
    match v.len() {
        3 => Some((f(v[0]), f(v[1]), f(v[2]), 1.0)),
        4 => Some((f(v[0]), f(v[1]), f(v[2]), f(v[3]))),
        _ => None,
    }
}

pub fn format_hex(r: f32, g: f32, b: f32, a: f32) -> String {
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a >= 1.0 {
        format!("#{:02x}{:02x}{:02x}", q(r), q(g), q(b))
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", q(r), q(g), q(b), q(a))
    }
}

fn byte(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn sv_image(hue: f32) -> Handle {
    let n = PAD as u32;
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        let v = 1.0 - y as f32 / (n - 1) as f32;
        for x in 0..n {
            let s = x as f32 / (n - 1) as f32;
            let (r, g, b) = hsv_to_rgb(hue, s, v);
            px.extend_from_slice(&[byte(r), byte(g), byte(b), 255]);
        }
    }
    Handle::from_rgba(n, n, px)
}

fn hue_image() -> Handle {
    let w = PAD as u32;
    let h = BAR as u32;
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..h {
        for x in 0..w {
            let (r, g, b) = hsv_to_rgb(x as f32 / (w - 1) as f32 * 360.0, 1.0, 1.0);
            px.extend_from_slice(&[byte(r), byte(g), byte(b), 255]);
        }
    }
    Handle::from_rgba(w, h, px)
}

fn alpha_image(r: f32, g: f32, b: f32) -> Handle {
    let w = PAD as u32;
    let h = BAR as u32;
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for yy in 0..h {
        for x in 0..w {
            let a = x as f32 / (w - 1) as f32;
            let check = ((x / 8 + yy / 8) % 2) as f32 * 0.15 + 0.35;
            let mix = |c: f32| c * a + check * (1.0 - a);
            px.extend_from_slice(&[byte(mix(r)), byte(mix(g)), byte(mix(b)), 255]);
        }
    }
    Handle::from_rgba(w, h, px)
}

fn region<'a>(handle: Handle, w: f32, h: f32, kind: StripKind) -> Element<'a, ColorMsg, Theme, iced_wgpu::Renderer> {
    let img = image(handle).width(Length::Fixed(w)).height(Length::Fixed(h));
    let overlay = Canvas::new(Strip { kind })
        .width(Length::Fixed(w))
        .height(Length::Fixed(h));
    stack![img, overlay].into()
}

pub fn panel<'a>(h: f32, s: f32, v: f32, a: f32, font_size: f32) -> Element<'a, ColorMsg, Theme, iced_wgpu::Renderer> {
    let p = palette::current();
    let (r, g, b) = hsv_to_rgb(h, s, v);
    let swatch_color = Color { r, g, b, a };

    let sv = region(sv_image(h), PAD, PAD, StripKind::Sv);
    let hue = region(hue_image(), PAD, BAR, StripKind::Hue);
    let alpha = region(alpha_image(r, g, b), PAD, BAR, StripKind::Alpha);

    let swatch = container(Space::new().width(Length::Fixed(BAR)).height(Length::Fixed(BAR)))
        .style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(swatch_color)),
            border: Border { color: p.surface1, width: 1.0, radius: 3.0.into() },
            text_color: None,
            shadow: Shadow::default(),
            snap: false,
        });
    let label = text(format_hex(r, g, b, a))
        .size(font_size)
        .font(syntax::EDITOR_FONT)
        .color(p.text);
    let header = row![swatch, label].spacing(8.0).align_y(Alignment::Center);

    let body = column![sv, hue, alpha, header].spacing(GAP);

    container(body)
        .padding(Padding::from(PANEL_PAD))
        .style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(p.surface0)),
            border: Border { color: p.surface1, width: 1.0, radius: 5.0.into() },
            text_color: Some(p.text),
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
}
