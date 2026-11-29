```rust
fn advances(chars: impl Iterator<Item = char>) -> Result<std::collections::BTreeMap<&'static str, Vec<Option<u16>>>, String> {
    let chars: Vec<char> = chars.collect();
    let mut found = std::collections::BTreeMap::new();
    for (file, font) in crate::drawn("").into_iter().filter(|(file, _)| !file.starts_with("pll")) {
        let sfnt = awoff2::sfnt::write(&font);
        let face = ttf_parser::Face::parse(&sfnt, 0).map_err(|why| format!("{file} does not parse as a font: {why}"))?;
        found.insert(file, chars.iter().map(|&c| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g))).collect());
    }
    Ok(found)
}

fn draws_all(chars: impl Iterator<Item = char>) -> Result<(), String> {
    let missing: Vec<&str> = advances(chars)?.into_iter().filter(|(_, widths)| widths.contains(&None)).map(|(file, _)| file).collect();
    crate::__sapling::is(missing, Vec::new(), "the Unsigned and Signed faces missing a character asked for")
}

struct Contours {
    ranges: Vec<(f32, f32)>,
}

impl ttf_parser::OutlineBuilder for Contours {
    fn move_to(&mut self, _x: f32, y: f32) {
        self.ranges.push((y, y));
    }
    fn line_to(&mut self, _x: f32, y: f32) {
        self.widen(y);
    }
    fn quad_to(&mut self, _x1: f32, y1: f32, _x: f32, y: f32) {
        self.widen(y1);
        self.widen(y);
    }
    fn curve_to(&mut self, _x1: f32, y1: f32, _x2: f32, y2: f32, _x: f32, y: f32) {
        self.widen(y1);
        self.widen(y2);
        self.widen(y);
    }
    fn close(&mut self) {}
}

impl Contours {
    fn widen(&mut self, y: f32) {
        let last = self.ranges.last_mut().expect("a contour starts with a move");
        *last = (last.0.min(y), last.1.max(y));
    }
}

fn dot_clearances() -> Result<Vec<(&'static str, char, f32)>, String> {
    let mut found = Vec::new();
    for (file, font) in crate::drawn("").into_iter().filter(|(file, _)| !file.starts_with("pll")) {
        let sfnt = awoff2::sfnt::write(&font);
        let face = ttf_parser::Face::parse(&sfnt, 0).map_err(|why| format!("{file} does not parse as a font: {why}"))?;
        let x_height = f32::from(face.x_height().ok_or(format!("{file} has no x-height"))?);
        for c in ['i', 'j'] {
            let glyph = face.glyph_index(c).ok_or(format!("{file} has no {c}"))?;
            let mut contours = Contours { ranges: Vec::new() };
            face.outline_glyph(glyph, &mut contours).ok_or(format!("{file}'s {c} has no outline"))?;
            let dot = contours.ranges.iter().filter(|r| r.0 > x_height * 0.9).map(|r| r.0).fold(f32::MAX, f32::min);
            let stem = contours.ranges.iter().filter(|r| r.0 <= x_height * 0.9).map(|r| r.1).fold(f32::MIN, f32::max);
            found.push((file, c, dot - stem));
        }
    }
    Ok(found)
}

fn dots_clear_their_stems_at(pixels_per_em: f32) -> Result<(), String> {
    let pixel = 1000.0 / pixels_per_em;
    let touching: Vec<(&str, char, f32)> = dot_clearances()?.into_iter().filter(|&(_, _, gap)| gap < pixel).collect();
    crate::__sapling::is(touching, Vec::new(), &format!("the i and j dots nearer their stems than a pixel at {pixels_per_em} px"))
}

fn reach(face: &ttf_parser::Face, file: &str, c: char) -> Result<(i32, i32), String> {
    let glyph = face.glyph_index(c).ok_or(format!("{file} has no {c}"))?;
    let mut contours = Contours { ranges: Vec::new() };
    face.outline_glyph(glyph, &mut contours).ok_or(format!("{file}'s {c} has no outline"))?;
    let low = contours.ranges.iter().map(|r| r.0).fold(f32::MAX, f32::min);
    let high = contours.ranges.iter().map(|r| r.1).fold(f32::MIN, f32::max);
    Ok((low.round() as i32, high.round() as i32))
}

fn fences_span_p_to_l(fences: &str) -> Result<(), String> {
    let mut off = Vec::new();
    for (file, font) in crate::drawn("") {
        let sfnt = awoff2::sfnt::write(&font);
        let face = ttf_parser::Face::parse(&sfnt, 0).map_err(|why| format!("{file} does not parse as a font: {why}"))?;
        let span = (reach(&face, file, 'p')?.0, reach(&face, file, 'l')?.1);
        for c in fences.chars() {
            let got = reach(&face, file, c)?;
            if got != span {
                off.push((file, c, got, span));
            }
        }
    }
    crate::__sapling::is(off, Vec::new(), "each face's fences whose reach is not from the bottom of its p to the top of its l, with that reach")
}

struct InkAboveBaseline {
    xs: Vec<f32>,
}

impl ttf_parser::OutlineBuilder for InkAboveBaseline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.at(x1, y1);
        self.at(x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.at(x1, y1);
        self.at(x2, y2);
        self.at(x, y);
    }
    fn close(&mut self) {}
}

impl InkAboveBaseline {
    fn at(&mut self, x: f32, y: f32) {
        if y >= 0.0 {
            self.xs.push(x);
        }
    }
}

fn letters_crowding_their_edges(least: f32) -> Result<(), String> {
    let mut crowding = Vec::new();
    for (file, font) in crate::drawn("").into_iter().filter(|(file, _)| !file.starts_with("pll")) {
        let sfnt = awoff2::sfnt::write(&font);
        let face = ttf_parser::Face::parse(&sfnt, 0).map_err(|why| format!("{file} does not parse as a font: {why}"))?;
        for c in coverage::text().filter(|c| c.is_alphabetic()) {
            let glyph = face.glyph_index(c).ok_or(format!("{file} has no {c}"))?;
            let advance = f32::from(face.glyph_hor_advance(glyph).ok_or(format!("{file}'s {c} has no advance"))?);
            let mut ink = InkAboveBaseline { xs: Vec::new() };
            face.outline_glyph(glyph, &mut ink);
            let Some(left) = ink.xs.iter().copied().reduce(f32::min) else { continue };
            let right = ink.xs.iter().copied().fold(f32::MIN, f32::max);
            if left < least || advance - right < least {
                crowding.push((file, c, left, advance - right));
            }
        }
    }
    crate::__sapling::is(crowding, Vec::new(), &format!("letters whose ink above the baseline comes nearer than {least} units to an edge of their advance, with their left and right gaps"))
}

fn every_character_of_its_text() -> Result<(), String> {
    draws_all(coverage::text())
}

fn draws_all_of(text: &str) -> Result<(), String> {
    draws_all(text.chars())
}

fn tabular_figures_and_proportional_letters() -> Result<(), String> {
    let shapes: Vec<(&str, usize, bool)> = advances("0123456789im".chars())?
        .into_iter()
        .map(|(file, widths)| {
            let digits: std::collections::BTreeSet<Option<u16>> = widths[..10].iter().copied().collect();
            (file, digits.len(), widths[10] < widths[11])
        })
        .collect();
    let wanted: Vec<(&str, usize, bool)> = shapes.iter().map(|&(file, _, _)| (file, 1, true)).collect();
    crate::__sapling::is(shapes, wanted, "each face, how many widths its figures take, and whether its i is narrower than its m")
}

fn letters_crowding_edges_nearer_than_least_side(extra: f32) -> Result<(), String> {
    letters_crowding_their_edges(LEAST_SIDE as f32 + extra)
}
```

seed crate::drawn {
    make every_character_of_its_text()
    make tabular_figures_and_proportional_letters()
    break draws_all_of("→")
}

seed crate::drawn {
    make dots_clear_their_stems_at(9)
    break dots_clear_their_stems_at(8)
}

seed crate::drawn {
    make fences_span_p_to_l("[]")
    break fences_span_p_to_l("/")
}

seed crate::drawn {
    make letters_crowding_edges_nearer_than_least_side(0)
    break letters_crowding_edges_nearer_than_least_side(1)
}
