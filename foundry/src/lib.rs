use std::ops::RangeInclusive;

use awoff2::Sfnt;

use draw::Weight;
use font::{Glyph, Metrics, Style};

pub mod arrows;
pub mod boxes;
pub mod coverage;
pub mod draw;
pub mod font;
pub mod geometry;
pub mod kern;
pub mod marks;
pub mod merge;
pub mod naming;
pub mod outline;
pub mod pen;
pub mod pll;
pub mod sans;
pub mod symbols;

pub const VERSION: &str = "0.1";

const COPYRIGHT_TEXT: &str = "Copyright 2026 pszsh (https://else-if.org).";

pub fn drawn(licence: &str) -> Vec<(&'static str, Sfnt)> {
    let pll = pll::STYLES.iter().map(|(style, weight)| (style.file, font::font(style, &pll::METRICS, &pll::glyphs(style, *weight), VERSION, COPYRIGHT_TEXT, licence)));
    let sans = [&sans::UNSIGNED, &sans::SIGNED]
        .into_iter()
        .flat_map(|design| design.styles.iter().map(move |(style, weight)| (style.file, font::font(style, &design.metrics, &sans::glyphs(design, style, *weight), VERSION, COPYRIGHT_TEXT, licence))));
    pll.chain(sans).collect()
}

fn design(family: &str) -> Option<&'static sans::Design> {
    [&sans::UNSIGNED, &sans::SIGNED].into_iter().find(|design| design.family == family)
}

fn stops(family: &str, italic: bool) -> Vec<(Style, Weight)> {
    let all: &[(Style, Weight)] = match family {
        pll::FAMILY => &pll::STYLES,
        _ => design(family).map_or(&[], |design| design.styles),
    };
    let mut stops: Vec<(Style, Weight)> = all.iter().filter(|(style, _)| (style.slant != 0.0) == italic).copied().collect();
    stops.sort_by_key(|(style, _)| style.weight);
    stops
}

fn span(stops: &[(Style, Weight)]) -> Option<RangeInclusive<u16>> {
    Some(stops.first()?.0.weight..=stops.last()?.0.weight)
}

pub fn weights(family: &str, italic: bool) -> Option<RangeInclusive<u16>> {
    span(&stops(family, italic))
}

fn between(stops: &[(Style, Weight)], weight: u16) -> (Style, Weight) {
    let (low, low_weight) = *stops.iter().rev().find(|(style, _)| style.weight <= weight).expect("a weight asked for is within its family's range");
    let (high, high_weight) = *stops.iter().find(|(style, _)| style.weight >= weight).expect("a weight asked for is within its family's range");
    let along = match high.weight - low.weight {
        0 => 0.0,
        span => f64::from(weight - low.weight) / f64::from(span),
    };
    let mixed = Weight { stem: low_weight.stem + (high_weight.stem - low_weight.stem) * along, bar: low_weight.bar + (high_weight.bar - low_weight.bar) * along };
    (Style { weight, bold: weight >= 700, ..low }, mixed)
}

fn drawn_at(family: &str, weight: u16, italic: bool) -> Option<(Style, Metrics, Vec<Glyph>)> {
    let stops = stops(family, italic);
    if !span(&stops)?.contains(&weight) {
        return None;
    }
    let (style, mixed) = between(&stops, weight);
    match family {
        pll::FAMILY => Some((style, pll::METRICS, pll::glyphs(&style, mixed))),
        _ => design(family).map(|design| (style, design.metrics, sans::glyphs(design, &style, mixed))),
    }
}

pub fn instance(family: &str, weight: u16, italic: bool, licence: &str) -> Option<Vec<u8>> {
    let (style, metrics, glyphs) = drawn_at(family, weight, italic)?;
    Some(awoff2::sfnt::write(&font::font(&style, &metrics, &glyphs, VERSION, COPYRIGHT_TEXT, licence)))
}

pub fn line_reach(family: &str, weight: u16, text: &str) -> f64 {
    let (_, _, glyphs) = drawn_at(family, weight, false).unwrap_or_else(|| panic!("Foundry draws {family} at weight {weight}"));
    let heights = glyphs
        .iter()
        .filter(|glyph| glyph.chars.iter().any(|&c| text.contains(c)))
        .flat_map(|glyph| glyph.contours.iter().flat_map(|contour| contour.polygon()))
        .map(|p| p.y);
    let (low, high) = heights.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), y| (low.min(y), high.max(y)));
    high - low
}

pub fn kern(family: &str, weight: u16, before: char, after: char) -> i16 {
    let (_, _, glyphs) = drawn_at(family, weight, false).unwrap_or_else(|| panic!("Foundry draws {family} at weight {weight}"));
    kern::between(&glyphs, before, after)
}

pub fn ink(family: &str, weight: u16, italic: bool, text: &str) -> f64 {
    let (_, _, glyphs) = drawn_at(family, weight, italic).unwrap_or_else(|| panic!("Foundry draws {family} at weight {weight}"));
    text.chars()
        .map(|of| {
            let glyph = glyphs.iter().find(|glyph| glyph.chars.contains(&of)).unwrap_or_else(|| panic!("{family} draws {of:?}"));
            glyph.contours.iter().map(|contour| contour.area()).sum::<f64>().abs()
        })
        .sum()
}
