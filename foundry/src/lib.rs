use awoff2::Sfnt;

pub mod arrows;
pub mod boxes;
pub mod coverage;
pub mod draw;
pub mod font;
pub mod geometry;
pub mod marks;
pub mod merge;
pub mod naming;
pub mod outline;
pub mod pen;
pub mod pll;
pub mod sans;
pub mod symbols;

pub const VERSION: &str = "0.1";

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted {
        return Ok(());
    }
    Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
}

const COPYRIGHT_TEXT: &str = "Copyright 2026 pszsh (https://else-if.org).";

pub fn drawn(licence: &str) -> Vec<(&'static str, Sfnt)> {
    let pll = pll::STYLES.iter().map(|(style, weight)| (style.file, font::font(style, &pll::METRICS, &pll::glyphs(style, *weight), VERSION, COPYRIGHT_TEXT, licence)));
    let sans = [&sans::UNSIGNED, &sans::SIGNED]
        .into_iter()
        .flat_map(|design| design.styles.iter().map(move |(style, weight)| (style.file, font::font(style, &design.metrics, &sans::glyphs(design, style, *weight), VERSION, COPYRIGHT_TEXT, licence))));
    pll.chain(sans).collect()
}
