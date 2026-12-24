use crate::font::Glyph;
use crate::geometry::Point;
use crate::marks;

const ROW: f64 = 20.0;
const LOWEST: f64 = -240.0;
const ROWS: usize = 60;
const BEYOND: usize = 2;
const DEPTH: f64 = 1.9;
const STRENGTH: f64 = 0.75;
const CURVED_STRENGTH: f64 = 1.0;
pub const CURVES_ASIDE: [char; 6] = ['f', 'i', 'j', 'l', 'r', 't'];
const UNEVEN: f64 = 40.0;
const CLOSEST: f64 = 0.6;
const DIAGONAL: usize = 3;
const LEAST_KERN: f64 = 6.0;
const STANDARD: char = 'n';
const PUNCTUATION: &str = ".,:;'\"!?-‘’“”";

const SEATED: i16 = 16;

fn seat(before: char, after: char) -> i16 {
    match (before, after) {
        ('a', 'h' | 'm' | 'n') | ('w', 'h') => -SEATED,
        ('a', 't' | 'l') | ('j', 'a') => SEATED,
        _ => 0,
    }
}

#[derive(Clone)]
struct Profile {
    left: [Option<f64>; ROWS],
    right: [Option<f64>; ROWS],
}

impl Profile {
    fn of(glyph: &Glyph) -> Option<Profile> {
        let mut profile = Profile { left: [None; ROWS], right: [None; ROWS] };
        let advance = f64::from(glyph.advance);
        for contour in &glyph.contours {
            let points = contour.polygon();
            for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
                profile.crossed(*a, *b, advance);
            }
        }
        profile.left.iter().any(Option::is_some).then_some(profile)
    }

    fn crossed(&mut self, a: Point, b: Point, advance: f64) {
        for row in 0..ROWS {
            let y = LOWEST + (row as f64 + 0.5) * ROW;
            if (a.y <= y) == (b.y <= y) {
                continue;
            }
            let x = a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y);
            let nearer = |held: Option<f64>, found: f64| Some(held.map_or(found, |held| held.min(found)));
            self.left[row] = nearer(self.left[row], x);
            self.right[row] = nearer(self.right[row], advance - x);
        }
    }

    fn is_uneven(&self) -> bool {
        let spread = |side: &[Option<f64>; ROWS]| {
            let inked: Vec<f64> = side.iter().flatten().copied().collect();
            let mean = inked.iter().sum::<f64>() / inked.len() as f64;
            mean - inked.iter().copied().fold(f64::INFINITY, f64::min)
        };
        (spread(&self.left) - spread(&self.right)).abs() > UNEVEN
    }

    fn rows(&self) -> (usize, usize) {
        let first = self.left.iter().position(Option::is_some).expect("a profile holds ink");
        let last = self.left.iter().rposition(Option::is_some).expect("a profile holds ink");
        (first, last)
    }
}

pub fn aside(glyph: &Glyph, x_height: f64) -> f64 {
    let Some(profile) = Profile::of(glyph) else { return 0.0 };
    let rows = (0..ROWS).filter(|&row| (0.0..x_height).contains(&(LOWEST + (row as f64 + 0.5) * ROW)));
    let sides: Vec<(f64, f64)> = rows.filter_map(|row| Some((profile.left[row]?, profile.right[row]?))).collect();
    sides.iter().map(|(left, right)| (right - left) / 2.0).sum::<f64>() / sides.len().max(1) as f64
}

fn shared_rows(before: &Profile, after: &Profile) -> std::ops::RangeInclusive<usize> {
    let ((a_low, a_high), (b_low, b_high)) = (before.rows(), after.rows());
    let (low, high) = (a_low.max(b_low), a_high.min(b_high));
    low.min(high).saturating_sub(BEYOND)..=(low.max(high) + BEYOND).min(ROWS - 1)
}

fn whitespace(before: &Profile, after: &Profile, deepest: f64) -> f64 {
    let rows = shared_rows(before, after);
    let count = rows.clone().count() as f64;
    let side = |ink: Option<f64>| ink.unwrap_or(deepest).min(deepest);
    rows.map(|row| (side(before.right[row]) + side(after.left[row])).min(deepest)).sum::<f64>() / count
}

fn nearest(before: &Profile, after: &Profile) -> f64 {
    let mut nearest = f64::INFINITY;
    for (row, right) in before.right.iter().enumerate() {
        let Some(right) = right else { continue };
        for left in &after.left[row.saturating_sub(DIAGONAL)..(row + DIAGONAL + 1).min(ROWS)] {
            nearest = left.map_or(nearest, |left| nearest.min(right + left));
        }
    }
    nearest
}

fn even_gap(standard: &Profile) -> f64 {
    let low = standard.rows().0 + 1;
    standard.right[low].expect("a stem stands on its lowest rows") + standard.left[low].expect("a stem stands on its lowest rows")
}

struct Set<'a> {
    chars: Vec<char>,
    profiles: Vec<Profile>,
    glyphs: &'a [Glyph],
    even: f64,
}

pub fn base_of(c: char) -> char {
    marks::accented(c).map_or(c, |(base, _)| if base == ' ' { c } else { base })
}

impl<'a> Set<'a> {
    fn of(glyphs: &'a [Glyph]) -> Set<'a> {
        let kerned = |c: char| c.is_ascii_alphabetic() || PUNCTUATION.contains(c) || c == 'ı';
        let (chars, profiles): (Vec<char>, Vec<Profile>) = glyphs
            .iter()
            .filter_map(|glyph| {
                let c = *glyph.chars.first()?;
                kerned(c).then(|| Profile::of(glyph).map(|profile| (c, profile)))?
            })
            .unzip();
        let standard = chars.iter().position(|&c| c == STANDARD).expect("a kerned face draws n");
        let even = even_gap(&profiles[standard]);
        Set { chars, profiles, glyphs, even }
    }

    fn joined_bars(&self, before: usize, after: usize) -> Option<f64> {
        if (self.chars[before], self.chars[after]) != ('f', 'f') {
            return None;
        }
        let closest = (0..ROWS).filter_map(|row| Some(self.profiles[before].right[row]? + self.profiles[after].left[row]?));
        closest.min_by(f64::total_cmp).map(|gap| -gap - 2.0)
    }

    fn kern(&self, before: usize, after: usize) -> i16 {
        if let Some(joined) = self.joined_bars(before, after) {
            return joined.round() as i16;
        }
        let (a, b) = (&self.profiles[before], &self.profiles[after]);
        let deepest = self.even * DEPTH;
        let curved = |at: usize, profile: &Profile| CURVES_ASIDE.contains(&self.chars[at]) && profile.is_uneven();
        let strength = if curved(before, a) || curved(after, b) { CURVED_STRENGTH } else { STRENGTH };
        let wanted = (self.even - whitespace(a, b, deepest)) * strength;
        let kern = wanted.max(self.even * CLOSEST - nearest(a, b));
        if kern.abs() < LEAST_KERN { 0 } else { kern.round() as i16 }
    }

    fn seat(&self, before: usize, after: usize) -> i16 {
        seat(self.chars[before], self.chars[after])
    }

    fn class_of(&self, glyph: &Glyph) -> Option<u16> {
        let base = base_of(*glyph.chars.first()?);
        self.chars.iter().position(|&c| c == base).map(|class| class as u16 + 1)
    }

    fn classes(&self) -> Vec<(u16, u16)> {
        self.glyphs.iter().enumerate().filter_map(|(id, glyph)| Some((id as u16, self.class_of(glyph)?))).collect()
    }
}

fn words(values: impl IntoIterator<Item = u16>) -> Vec<u8> {
    values.into_iter().flat_map(u16::to_be_bytes).collect()
}

fn coverage(classes: &[(u16, u16)]) -> Vec<u8> {
    words([1, classes.len() as u16].into_iter().chain(classes.iter().map(|&(id, _)| id)))
}

fn class_definition(classes: &[(u16, u16)]) -> Vec<u8> {
    words([2, classes.len() as u16].into_iter().chain(classes.iter().flat_map(|&(id, class)| [id, id, class])))
}

const PAIR_HEADER: usize = 16;
const X_PLACEMENT: u16 = 1;
const X_ADVANCE: u16 = 4;

fn pair_table(set: &Set, monospace: bool) -> Vec<u8> {
    let moved = if monospace { X_PLACEMENT } else { X_ADVANCE };
    let value = |before: usize, after: usize| if monospace { set.seat(before, after) } else { set.kern(before, after) };
    let classes = set.classes();
    let count = set.chars.len();
    let mut matrix: Vec<i16> = vec![0; count + 1];
    for before in 0..count {
        matrix.push(0);
        matrix.extend((0..count).map(|after| value(before, after)));
    }
    let (covered, defined) = (coverage(&classes), class_definition(&classes));
    let coverage_at = PAIR_HEADER + matrix.len() * 2;
    let classes_at = coverage_at + covered.len();
    let mut table = words([
        2,
        u16::try_from(coverage_at).expect("a kerning matrix fits its offsets"),
        moved,
        0,
        u16::try_from(classes_at).expect("a kerning matrix fits its offsets"),
        u16::try_from(classes_at).expect("a kerning matrix fits its offsets"),
        count as u16 + 1,
        count as u16 + 1,
    ]);
    table.extend(matrix.into_iter().flat_map(i16::to_be_bytes));
    table.extend(covered);
    table.extend(defined);
    table
}

pub fn table(glyphs: &[Glyph], monospace: bool) -> Vec<u8> {
    let language = words([4, 0, 0, 0xFFFF, 1, 0]);
    let mut scripts = words([2]);
    scripts.extend(b"DFLT");
    scripts.extend(words([14]));
    scripts.extend(b"latn");
    scripts.extend(words([14]));
    scripts.extend(language);
    let mut features = words([1]);
    features.extend(b"kern");
    features.extend(words([8, 0, 1, 0]));
    let lookups = words([1, 4, 2, 0, 1, 8]);
    let scripts_at = 10;
    let features_at = scripts_at + scripts.len();
    let lookups_at = features_at + features.len();
    let mut table = words([1, 0, scripts_at as u16, features_at as u16, lookups_at as u16]);
    table.extend(scripts);
    table.extend(features);
    table.extend(lookups);
    table.extend(pair_table(&Set::of(glyphs), monospace));
    table
}

pub fn between(glyphs: &[Glyph], before: char, after: char) -> i16 {
    let set = Set::of(glyphs);
    let at = |c: char| set.chars.iter().position(|&held| held == c).unwrap_or_else(|| panic!("{c:?} is kerned"));
    set.kern(at(before), at(after))
}
