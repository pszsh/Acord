pub const EXTRA: &str = "ıŒœŠšŽžŸƒˆ˜€™‐‑‒–—―‖‗‘’‚‛“”„‟†‡•‣․‥…‧‰‱′″‴‵‶‷‸‹›※‼‽‾⁄⁇⁈⁉−√∫∂∞≤≥≠≈∆αβγδεθλμπστφωΔΣΦ\u{3A9}\u{2126}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200A}\u{202F}\u{205F}";

pub fn text() -> impl Iterator<Item = char> {
    (' '..='~').chain('\u{A0}'..='\u{FF}').chain(EXTRA.chars())
}

pub fn symbols() -> impl Iterator<Item = char> {
    ('\u{2190}'..='\u{21FF}').chain('\u{2500}'..='\u{259F}').chain(crate::symbols::SYMBOLS.chars())
}
