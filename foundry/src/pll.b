```rust
use crate::__sapling::is;

struct Count(usize);

impl ttf_parser::OutlineBuilder for Count {
    fn move_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }
    fn line_to(&mut self, _: f32, _: f32) {}
    fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
    fn close(&mut self) {}
}

fn regular() -> Vec<u8> {
    let (_, font) = crate::drawn("").into_iter().next().expect("pll is drawn");
    awoff2::sfnt::write(&font)
}

fn one_cell_wide(sfnt: &[u8], characters: impl Iterator<Item = char>) -> Result<(), String> {
    let face = ttf_parser::Face::parse(sfnt, 0).map_err(|why| format!("pll does not parse as a font: {why}"))?;
    let advances: std::collections::BTreeSet<Option<u16>> = characters.map(|c| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g))).collect();
    is((advances, face.is_monospaced()), ([Some(600)].into(), true), "the advances of the characters asked for, then whether the font says it is monospaced")
}

fn contours(face: &ttf_parser::Face, c: char) -> Option<usize> {
    let mut count = Count(0);
    face.outline_glyph(face.glyph_index(c)?, &mut count)?;
    Some(count.0)
}

fn bounds(faces: &[(&'static str, awoff2::Sfnt)], c: char) -> Vec<Option<(i16, i16, i16, i16)>> {
    faces
        .iter()
        .map(|(_, font)| {
            let sfnt = awoff2::sfnt::write(font);
            let face = ttf_parser::Face::parse(&sfnt, 0).ok()?;
            let r = face.glyph_bounding_box(face.glyph_index(c)?)?;
            Some((r.x_min, r.y_min, r.x_max, r.y_max))
        })
        .collect()
}

fn upright_through_the_line(c: char) -> Result<(), String> {
    let faces: Vec<_> = crate::drawn("").into_iter().filter(|(file, _)| file.starts_with(FAMILY)).collect();
    let found = bounds(&faces, c);
    let heights: std::collections::BTreeSet<Option<(i16, i16)>> = found.iter().map(|b| b.map(|b| (b.1, b.3))).collect();
    is(
        (heights, found[0] == found[2] && found[1] == found[3]),
        ([Some((boxes::BOTTOM as i16, boxes::TOP as i16))].into(), true),
        &format!("the bottom and top of {c:?} in every face, then whether each oblique face draws it where its upright face does"),
    )
}

fn its_whole_range_one_cell_wide() -> Result<(), String> {
    one_cell_wide(&regular(), characters())
}

fn other_languages_one_cell_wide() -> Result<(), String> {
    one_cell_wide(&regular(), "Жש中".chars())
}

fn drawn_as_merged_shapes() -> Result<(), String> {
    let sfnt = regular();
    let face = ttf_parser::Face::parse(&sfnt, 0).map_err(|why| format!("pll does not parse as a font: {why}"))?;
    let contours: Vec<Option<usize>> = "oiB8%".chars().map(|c| contours(&face, c)).collect();
    is(contours, [2, 2, 3, 3, 5].map(Some).to_vec(), "the contours of o, i, B, 8 and %: each glyph's outer shapes and counters")
}

fn upright_through_the_line_of(c: &str) -> Result<(), String> {
    upright_through_the_line(c.chars().next().ok_or("no character given")?)
}
```

seed crate::drawn {
    make its_whole_range_one_cell_wide()
    make drawn_as_merged_shapes()
    break other_languages_one_cell_wide()
}

seed crate::drawn {
    make upright_through_the_line_of("│")
    break upright_through_the_line_of("l")
}
