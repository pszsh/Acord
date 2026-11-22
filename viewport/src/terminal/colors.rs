use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color as Ansi, NamedColor, Rgb};
use iced_wgpu::core::Color;

use crate::palette::Palette;

const DIM: f32 = 0.66;

fn of(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb.r, rgb.g, rgb.b)
}

fn ansi16(p: &Palette, index: usize) -> Color {
    match index {
        0 => p.surface1,
        1 => p.red,
        2 => p.green,
        3 => p.yellow,
        4 => p.blue,
        5 => p.pink,
        6 => p.teal,
        7 => p.subtext1,
        8 => p.surface2,
        9 => p.red,
        10 => p.green,
        11 => p.yellow,
        12 => p.blue,
        13 => p.pink,
        14 => p.teal,
        _ => p.subtext0,
    }
}

fn cube(index: usize) -> Color {
    let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
    let i = index - 16;
    Color::from_rgb8(level(i / 36), level((i / 6) % 6), level(i % 6))
}

fn grey(index: usize) -> Color {
    let v = (8 + (index - 232) * 10) as u8;
    Color::from_rgb8(v, v, v)
}

fn indexed(p: &Palette, overrides: &Colors, index: usize) -> Color {
    if let Some(rgb) = overrides[index] {
        return of(rgb);
    }
    match index {
        0..=15 => ansi16(p, index),
        16..=231 => cube(index),
        _ => grey(index),
    }
}

fn dimmed(color: Color) -> Color {
    Color { a: color.a * DIM, ..color }
}

fn named(p: &Palette, overrides: &Colors, name: NamedColor) -> Color {
    if let Some(rgb) = overrides[name] {
        return of(rgb);
    }
    match name {
        NamedColor::Foreground | NamedColor::BrightForeground => p.text,
        NamedColor::DimForeground => dimmed(p.text),
        NamedColor::Background => p.base,
        NamedColor::Cursor => p.rosewater,
        NamedColor::DimBlack => dimmed(ansi16(p, 0)),
        NamedColor::DimRed => dimmed(p.red),
        NamedColor::DimGreen => dimmed(p.green),
        NamedColor::DimYellow => dimmed(p.yellow),
        NamedColor::DimBlue => dimmed(p.blue),
        NamedColor::DimMagenta => dimmed(p.pink),
        NamedColor::DimCyan => dimmed(p.teal),
        NamedColor::DimWhite => dimmed(p.subtext1),
        other => ansi16(p, other as usize),
    }
}

pub fn resolve(p: &Palette, overrides: &Colors, color: Ansi) -> Color {
    match color {
        Ansi::Named(name) => named(p, overrides, name),
        Ansi::Spec(rgb) => of(rgb),
        Ansi::Indexed(index) => indexed(p, overrides, index as usize),
    }
}

pub fn is_background(color: Ansi) -> bool {
    color == Ansi::Named(NamedColor::Background)
}
