use std::sync::{Arc, Once, OnceLock};

use cosmic_text::fontdb;
use cosmic_text::{Fallback, PlatformFallback};
use iced_wgpu::core::Font;
use unicode_script::Script;

pub const TEXT: &str = "Atkinson Hyperlegible Next";
pub const CODE: &str = "Atkinson Hyperlegible Mono";
pub const HEADING: &str = "Readex Pro";
pub const SYMBOLS: &str = "DejaVu Sans Mono";

pub const TEXT_FONT: Font = Font::with_name(TEXT);
pub const CODE_FONT: Font = Font::with_name(CODE);
pub const HEADING_FONT: Font = Font::with_name(HEADING);

pub const CODE_ADVANCE: f32 = 0.632;

const BUNDLED: [&[u8]; 7] = [
    include_bytes!("../fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext.woff2"),
    include_bytes!("../fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Italic.woff2"),
    include_bytes!("../fonts/atkinson-hyperlegible-mono/AtkinsonHyperlegibleMono.woff2"),
    include_bytes!("../fonts/atkinson-hyperlegible-mono/AtkinsonHyperlegibleMono-Italic.woff2"),
    include_bytes!("../fonts/readex-pro/ReadexPro.woff2"),
    include_bytes!("../fonts/dejavu-sans-mono/DejaVuSansMono.woff2"),
    include_bytes!("../fonts/dejavu-sans-mono/DejaVuSansMono-Bold.woff2"),
];

pub fn install() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let mut system = iced_graphics::text::font_system().write().expect("the font system lock");
        let empty = cosmic_text::FontSystem::new_with_locale_and_db(String::new(), fontdb::Database::new());
        let (locale, db) = std::mem::replace(system.raw(), empty).into_locale_and_db();
        *system.raw() = with_bundled(locale, db);
    });
}

pub fn decoded(index: usize) -> Option<Vec<u8>> {
    BUNDLED.get(index).map(|woff2| awoff2::decode(woff2).expect("a bundled font decodes from WOFF2"))
}

pub fn with_bundled(locale: String, mut db: fontdb::Database) -> cosmic_text::FontSystem {
    for sfnt in (0..).map_while(decoded) {
        db.load_font_source(fontdb::Source::Binary(Arc::new(sfnt)));
    }
    db.set_sans_serif_family(TEXT);
    db.set_serif_family(TEXT);
    db.set_monospace_family(CODE);
    cosmic_text::FontSystem::new_with_locale_and_db_and_fallback(locale, db, Bundled)
}

struct Bundled;

impl Fallback for Bundled {
    fn common_fallback(&self) -> &[&'static str] {
        static COMMON: OnceLock<Vec<&'static str>> = OnceLock::new();
        COMMON.get_or_init(|| std::iter::once(SYMBOLS).chain(PlatformFallback.common_fallback().iter().copied()).collect())
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        PlatformFallback.script_fallback(script, locale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight};

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn families(system: &mut FontSystem, text: &str, attrs: &Attrs) -> Vec<String> {
        let mut buffer = Buffer::new(system, Metrics::new(14.0, 18.0));
        buffer.set_text(system, text, attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(system, false);
        let mut found: Vec<String> = Vec::new();
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let family = system.db().face(glyph.font_id).map(|face| face.families[0].0.clone()).unwrap_or_default();
                if found.last() != Some(&family) {
                    found.push(family);
                }
            }
        }
        found
    }

    fn bundled_only() -> FontSystem {
        with_bundled(String::from("en-US"), fontdb::Database::new())
    }

    #[test]
    fn a_weight_the_family_has_no_face_for_stays_in_the_family() {
        let mut system = bundled_only();
        let bold_heading = Attrs::new().family(Family::Name(HEADING)).weight(Weight::BOLD);
        is(families(&mut system, "Heading", &bold_heading), vec![HEADING.to_string()], "a bold heading")
            .expect("Readex Pro has one variable face, and bold text asked of it stays in Readex Pro");
        is(families(&mut system, "──", &bold_heading), vec![SYMBOLS.to_string()], "box drawing in a bold heading")
            .expect("a glyph Readex Pro lacks comes from the bundled symbol font");
    }

    fn soft_pixels(system: &mut FontSystem, text: &str, attrs: &Attrs, hinted: bool) -> usize {
        let mut buffer = Buffer::new(system, Metrics::new(14.0, 18.0));
        buffer.set_text(system, text, attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(system, false);
        let mut cache = cosmic_text::SwashCache::new();
        let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter().cloned()).collect();
        glyphs
            .into_iter()
            .map(|mut glyph| {
                if !hinted {
                    glyph.cache_key_flags |= cosmic_text::CacheKeyFlags::DISABLE_HINTING;
                }
                let mask = cache.get_image_uncached(system, glyph.physical((0.4, 0.0), 1.0).cache_key).expect("the glyph rasterizes");
                mask.data.iter().filter(|&&coverage| (48..=207).contains(&coverage)).count()
            })
            .sum()
    }

    #[test]
    fn a_bold_stem_of_an_unhinted_bundled_font_lands_on_whole_pixels() {
        let mut system = bundled_only();
        let bold = Attrs::new().family(Family::Name(TEXT)).weight(Weight::BOLD);
        is((soft_pixels(&mut system, "H", &bold, true), soft_pixels(&mut system, "H", &bold, false)), (4, 39), "a bold H between pixels, hinted and not")
            .expect("hinting puts a bold H's stems on whole pixels");
    }

    #[test]
    fn the_generic_families_are_the_bundled_ones() {
        let mut system = bundled_only();
        is(
            [Family::SansSerif, Family::Serif, Family::Monospace]
                .map(|family| families(&mut system, "text", &Attrs::new().family(family))),
            [vec![TEXT.to_string()], vec![TEXT.to_string()], vec![CODE.to_string()]],
            "sans-serif, serif and monospace",
        )
        .expect("each generic family names a bundled family");
        is(families(&mut system, "text", &Attrs::new().family(Family::Name("Menlo"))), vec![SYMBOLS.to_string()], "a family nothing provides")
            .expect("a family that is not loaded falls back to the first bundled fallback");
    }
}
