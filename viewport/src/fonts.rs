use std::collections::HashMap;
use std::sync::{Arc, Mutex, Once, OnceLock};

use cosmic_text::fontdb;
use cosmic_text::{Fallback, PlatformFallback};
use iced_graphics::text::Paragraph;
use iced_wgpu::core::text::{self, LineHeight, Paragraph as _, Shaping, Wrapping};
use iced_wgpu::core::{alignment, Font, Pixels, Size};
use unicode_script::Script;

pub const TEXT: &str = "Unsigned";
pub const CODE: &str = "pll";
pub const HEADING: &str = "Signed";

pub const TEXT_FONT: Font = Font::with_name(TEXT);
pub const CODE_FONT: Font = Font::with_name(CODE);
pub const HEADING_FONT: Font = Font::with_name(HEADING);

pub const FAMILIES: [&str; 3] = [TEXT, CODE, HEADING];

pub fn of_attrs(attrs: &cosmic_text::Attrs) -> Font {
    use iced_wgpu::core::font::{Family, Stretch, Style, Weight};
    let family = match attrs.family {
        cosmic_text::Family::Name(name) => Family::Name(
            FAMILIES.into_iter().find(|&bundled| bundled == name).expect("every family laid out is one Acord ships"),
        ),
        cosmic_text::Family::Serif => Family::Serif,
        cosmic_text::Family::SansSerif => Family::SansSerif,
        cosmic_text::Family::Cursive => Family::Cursive,
        cosmic_text::Family::Fantasy => Family::Fantasy,
        cosmic_text::Family::Monospace => Family::Monospace,
    };
    let weight = match attrs.weight.0 {
        0..=149 => Weight::Thin,
        150..=249 => Weight::ExtraLight,
        250..=349 => Weight::Light,
        350..=449 => Weight::Normal,
        450..=549 => Weight::Medium,
        550..=649 => Weight::Semibold,
        650..=749 => Weight::Bold,
        750..=849 => Weight::ExtraBold,
        _ => Weight::Black,
    };
    let stretch = match attrs.stretch {
        cosmic_text::Stretch::UltraCondensed => Stretch::UltraCondensed,
        cosmic_text::Stretch::ExtraCondensed => Stretch::ExtraCondensed,
        cosmic_text::Stretch::Condensed => Stretch::Condensed,
        cosmic_text::Stretch::SemiCondensed => Stretch::SemiCondensed,
        cosmic_text::Stretch::Normal => Stretch::Normal,
        cosmic_text::Stretch::SemiExpanded => Stretch::SemiExpanded,
        cosmic_text::Stretch::Expanded => Stretch::Expanded,
        cosmic_text::Stretch::ExtraExpanded => Stretch::ExtraExpanded,
        cosmic_text::Stretch::UltraExpanded => Stretch::UltraExpanded,
    };
    let style = match attrs.style {
        cosmic_text::Style::Normal => Style::Normal,
        cosmic_text::Style::Italic => Style::Italic,
        cosmic_text::Style::Oblique => Style::Oblique,
    };
    Font { family, weight, stretch, style }
}

const CELL_SAMPLE: &str = "0000000000";

include!(concat!(env!("OUT_DIR"), "/bundled.rs"));

pub fn install() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let mut system = iced_graphics::text::font_system().write().expect("the font system lock");
        let empty = cosmic_text::FontSystem::new_with_locale_and_db(String::new(), fontdb::Database::new());
        let (locale, db) = std::mem::replace(system.raw(), empty).into_locale_and_db();
        *system.raw() = with_bundled(locale, db);
    });
}

pub fn width(content: &str, font: Font, size: f32) -> f32 {
    shaped(content, font, size, LineHeight::default(), Size::INFINITE, Wrapping::None).min_width()
}

pub fn reaches_over_capitals(text: &str) -> bool {
    let mut after_capital = false;
    text.chars().any(|c| {
        let accented_capital = foundry::marks::accented(c).is_some_and(|(base, _)| base.is_uppercase());
        let mark_on_capital = after_capital && ('\u{300}'..='\u{36F}').contains(&c);
        after_capital = c.is_uppercase();
        accented_capital || mark_on_capital
    })
}

pub fn wrapped_height(content: &str, font: Font, size: f32, line_height: f32, wrap_width: f32) -> f32 {
    let bounds = Size::new(wrap_width, f32::INFINITY);
    shaped(content, font, size, LineHeight::Absolute(Pixels(line_height)), bounds, Wrapping::Word).min_bounds().height
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CellOf {
    font: Font,
    size: u32,
}

pub fn monospace_cell(font: Font, size: f32) -> f32 {
    static CELLS: OnceLock<Mutex<HashMap<CellOf, f32>>> = OnceLock::new();
    let mut cells = CELLS.get_or_init(Mutex::default).lock().expect("the monospace cell cache lock");
    let key = CellOf { font, size: size.to_bits() };
    *cells.entry(key).or_insert_with(|| width(CELL_SAMPLE, font, size) / CELL_SAMPLE.chars().count() as f32)
}

fn shaped(content: &str, font: Font, size: f32, line_height: LineHeight, bounds: Size, wrapping: Wrapping) -> Paragraph {
    install();
    Paragraph::with_text(iced_wgpu::core::Text {
        content,
        bounds,
        size: Pixels(size),
        line_height,
        font,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping,
    })
}

pub fn files() -> Vec<(String, Vec<u8>)> {
    BUNDLED_FILES.iter().enumerate().filter_map(|(index, file)| decoded(index).map(|sfnt| (file.to_string(), sfnt))).collect()
}

pub fn decoded(index: usize) -> Option<Vec<u8>> {
    BUNDLED.get(index).map(|woff2| awoff2::decode(woff2).expect("a bundled font decodes from WOFF2"))
}

pub fn ours(family: &str) -> bool {
    FAMILIES.contains(&family)
}

pub fn with_bundled(locale: String, mut db: fontdb::Database) -> cosmic_text::FontSystem {
    let installed: Vec<fontdb::ID> = db.faces().filter(|face| face.families.iter().any(|(name, _)| ours(name))).map(|face| face.id).collect();
    for id in installed {
        db.remove_face(id);
    }
    for sfnt in (0..).map_while(decoded) {
        db.load_font_source(fontdb::Source::Binary(Arc::new(sfnt)));
    }
    db.set_sans_serif_family(TEXT);
    db.set_serif_family(TEXT);
    db.set_monospace_family(CODE);
    cosmic_text::FontSystem::new_with_locale_and_db_and_fallback(locale, db, Bundled)
}

struct Bundled;

fn source_of(installed_as: &str) -> Result<String, String> {
    let file = std::env::temp_dir().join("acord-fonts").join(installed_as);
    std::fs::create_dir_all(file.parent().ok_or("a scratch font has a folder")?).map_err(|e| e.to_string())?;
    let index = (0..).map_while(decoded).position(|sfnt| {
        let mut one = fontdb::Database::new();
        one.load_font_data(sfnt);
        one.faces().any(|face| face.families.iter().any(|(name, _)| name == CODE) && face.weight == fontdb::Weight::NORMAL && face.style == fontdb::Style::Normal)
    });
    let sfnt = decoded(index.ok_or("pll has a regular face")?).ok_or("the regular pll decodes")?;
    std::fs::write(&file, sfnt).map_err(|e| e.to_string())?;
    let mut db = fontdb::Database::new();
    db.load_font_file(&file).map_err(|e| e.to_string())?;
    let loaded: Vec<fontdb::FaceInfo> = db.faces().cloned().collect();
    for mut face in loaded {
        db.remove_face(face.id);
        face.families = vec![(installed_as.to_string(), fontdb::Language::English_UnitedStates)];
        db.push_face_info(face);
    }
    let system = with_bundled(String::new(), db);
    let query = fontdb::Query { families: &[fontdb::Family::Name(installed_as)], ..fontdb::Query::default() };
    let id = system.db().query(&query).ok_or_else(|| format!("a {installed_as} face is found"))?;
    Ok(match system.db().face(id).map(|face| &face.source) {
        Some(fontdb::Source::Binary(_)) => "bundled".to_string(),
        _ => "installed".to_string(),
    })
}

#[sapling::seed(with_bundled)]
fn an_installed_copy_of_a_bundled_family_is_never_drawn_with() -> Result<(), String> {
    let got = source_of(CODE);
    if got == Ok("bundled".to_string()) { Ok(()) } else { Err(format!("pll with an installed copy loaded before the bundled faces: got {got:?}, wanted the bundled face")) }
}

#[sapling::breaks(an_installed_copy_of_a_bundled_family_is_never_drawn_with)]
fn an_installed_face_of_a_family_acord_does_not_bundle_is_kept() -> Result<(), String> {
    let got = source_of("pll Mono");
    if got == Ok("bundled".to_string()) { Ok(()) } else { Err(format!("pll Mono, installed and not bundled: got {got:?}, wanted the bundled face")) }
}

impl Fallback for Bundled {
    fn common_fallback(&self) -> &[&'static str] {
        static COMMON: OnceLock<Vec<&'static str>> = OnceLock::new();
        COMMON.get_or_init(|| std::iter::once(CODE).chain(PlatformFallback.common_fallback().iter().copied()).collect())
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

    fn soft(coverage: &[u8]) -> usize {
        coverage.iter().filter(|c| (48..=207).contains(*c)).count()
    }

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
            .expect("Signed has a bold face, and bold text asked of it stays in Signed");
        is(families(&mut system, "──", &bold_heading), vec![CODE.to_string()], "box drawing in a bold heading")
            .expect("a glyph Signed does not draw comes from the code font, the first fallback");
    }

    fn laid_out(system: &mut FontSystem, text: &str, family: &str) -> Vec<cosmic_text::LayoutGlyph> {
        let attrs = Attrs::new().family(Family::Name(family)).weight(Weight::NORMAL);
        let mut buffer = Buffer::new(system, Metrics::new(14.0, 18.0));
        buffer.set_text(system, text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(system, false);
        buffer.layout_runs().flat_map(|run| run.glyphs.iter().cloned()).collect()
    }

    fn middle_column(image: &cosmic_text::SwashImage) -> Vec<u8> {
        let (w, h) = (image.placement.width as usize, image.placement.height as usize);
        (0..h).map(|y| image.data[y * w + w / 2]).collect()
    }

    fn mask(system: &mut FontSystem, text: &str, hinted: bool) -> cosmic_text::SwashImage {
        let mut glyph = laid_out(system, text, TEXT).into_iter().next().expect("the text lays out a glyph");
        if !hinted {
            glyph.cache_key_flags |= cosmic_text::CacheKeyFlags::DISABLE_HINTING;
        }
        cosmic_text::SwashCache::new().get_image_uncached(system, glyph.physical((0.4, 0.0), 1.0).cache_key).expect("the glyph rasterizes")
    }

    fn row_below_the_middle(image: &cosmic_text::SwashImage) -> Vec<u8> {
        let (w, h) = (image.placement.width as usize, image.placement.height as usize);
        let y = h * 3 / 4;
        image.data[y * w..(y + 1) * w].to_vec()
    }

    #[test]
    fn light_hinting_settles_horizontal_edges_on_whole_pixels_and_leaves_vertical_ones_where_the_outline_puts_them() {
        let mut system = bundled_only();
        let bars = [true, false].map(|hinted| soft(&middle_column(&mask(&mut system, "=", hinted))));
        let stems = [true, false].map(|hinted| row_below_the_middle(&mask(&mut system, "H", hinted)));
        is((bars, stems[0] == stems[1]), ([0, 2], true), "soft pixels across the bars of =, hinted and not, and whether the stems of H are drawn alike")
            .expect("hinting moves horizontal edges onto whole pixels and never moves a vertical edge");
    }

    #[test]
    fn glyphs_along_a_line_keep_their_fractional_places_instead_of_whole_pixels() {
        let mut system = bundled_only();
        let places: Vec<(i32, cosmic_text::SubpixelBin)> = laid_out(&mut system, "0000", CODE)
            .iter()
            .map(|glyph| {
                let physical = glyph.physical((0.0, 0.0), 1.0);
                (physical.x, physical.cache_key.x_bin)
            })
            .collect();
        use cosmic_text::SubpixelBin::{One, Three, Two, Zero};
        is(places, vec![(0, Zero), (8, Two), (16, Three), (25, One)], "where four code-font zeros at 14 px start, and in which quarter of a pixel")
            .expect("a glyph is drawn a quarter pixel at a time where the layout puts it, so the gaps between glyphs stay even");
    }

    #[test]
    fn a_glyph_is_hinted_at_one_pixel_per_unit_and_drawn_unhinted_at_two() {
        let mut system = bundled_only();
        let glyph = laid_out(&mut system, "n", TEXT).into_iter().next().expect("the text lays out a glyph");
        let unhinted = [1.0, 2.0].map(|scale| glyph.physical((0.0, 0.0), scale).cache_key.flags.contains(cosmic_text::CacheKeyFlags::DISABLE_HINTING));
        is(unhinted, [false, true], "whether the glyph is drawn unhinted at scale 1, then 2")
            .expect("hinting serves a display of one pixel per unit and stands down at twice that density");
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
        is(families(&mut system, "text", &Attrs::new().family(Family::Name("Menlo"))), vec![CODE.to_string()], "a family nothing provides")
            .expect("a family that is not loaded falls back to the first bundled fallback");
    }

    #[test]
    fn a_line_in_the_code_font_spans_exactly_its_cells_and_a_line_in_the_text_font_does_not() {
        let line = "fn fill_factor(d_out: f64, d_in: f64) -> f64";
        let spans_its_cells = |font: Font| {
            let cells = line.chars().count() as f32 * monospace_cell(font, 14.0);
            ((width(line, font, 14.0) * 100.0).round(), (cells * 100.0).round())
        };
        let [code, text] = [CODE_FONT, TEXT_FONT].map(spans_its_cells);
        is([code.0 == code.1, text.0 == text.1], [true, false], "the code font, then the text font, against their cells")
            .expect("a grid laid out in code-font cells lines up with the code font's own glyphs, and a proportional font's glyphs do not fill cells");
    }
}
