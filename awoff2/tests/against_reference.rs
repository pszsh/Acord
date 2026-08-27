
const TRUETYPE: &[u8] = include_bytes!("fixtures/truetype.woff2");
const REFERENCE: &[u8] = include_bytes!("fixtures/truetype-reference.ttf");
const CFF: &[u8] = include_bytes!("fixtures/cff.woff2");

#[derive(Default, PartialEq, Debug)]
struct Trace(Vec<String>);

impl ttf_parser::OutlineBuilder for Trace {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("M{x},{y}"));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("L{x},{y}"));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.push(format!("Q{a},{b},{x},{y}"));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.push(format!("C{a},{b},{c},{d},{x},{y}"));
    }
    fn close(&mut self) {
        self.0.push("Z".into());
    }
}

fn outline(face: &ttf_parser::Face, id: u16) -> Trace {
    let mut trace = Trace::default();
    face.outline_glyph(ttf_parser::GlyphId(id), &mut trace);
    trace
}

#[test]
fn every_truetype_outline_matches_the_reference_decoder() {
    let ours = awoff2::decode(TRUETYPE).expect("decoded");
    let mine = ttf_parser::Face::parse(&ours, 0).expect("ours parses");
    let theirs = ttf_parser::Face::parse(REFERENCE, 0).expect("reference parses");

    assert_eq!(mine.number_of_glyphs(), theirs.number_of_glyphs());

    let mut differing = Vec::new();
    for id in 0..mine.number_of_glyphs() {
        if outline(&mine, id) != outline(&theirs, id) {
            differing.push(id);
        }
    }
    assert!(
        differing.is_empty(),
        "{} of {} outlines differ, first at glyph {:?}",
        differing.len(),
        mine.number_of_glyphs(),
        differing.first()
    );
}

#[test]
fn stored_bounding_boxes_match_the_reference() {
    let ours = awoff2::decode(TRUETYPE).expect("decoded");
    let mine = ttf_parser::Face::parse(&ours, 0).expect("ours parses");
    let theirs = ttf_parser::Face::parse(REFERENCE, 0).expect("reference parses");
    for id in 0..mine.number_of_glyphs() {
        let g = ttf_parser::GlyphId(id);
        assert_eq!(mine.glyph_bounding_box(g), theirs.glyph_bounding_box(g), "glyph {id}");
    }
}

#[test]
fn a_cff_font_decodes_without_any_transform() {
    let decoded = awoff2::decode(CFF).expect("decoded");
    assert_eq!(&decoded[..4], b"OTTO");
    let face = ttf_parser::Face::parse(&decoded, 0).expect("parses");
    assert!(face.number_of_glyphs() > 0);
}

#[test]
fn a_truncated_font_errors_rather_than_panicking() {
    for cut in [4, 20, 40, 100, TRUETYPE.len() / 2] {
        let _ = awoff2::decode(&TRUETYPE[..cut]);
    }
}
