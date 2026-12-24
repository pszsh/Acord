use awoff2::Sfnt;

use crate::outline::{Contour, Segment};
use crate::naming::{name_table, Record};

const DRAWN: i64 = 3_877_286_400;

#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    pub chars: Vec<char>,
    pub advance: u16,
    pub contours: Vec<Contour>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub units_per_em: u16,
    pub ascender: i16,
    pub descender: i16,
    pub line_gap: i16,
    pub x_height: i16,
    pub cap_height: i16,
    pub stroke: i16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub family: &'static str,
    pub style: &'static str,
    pub file: &'static str,
    pub weight: u16,
    pub bold: bool,
    pub slant: f64,
    pub monospace: bool,
}

impl Style {
    fn italic(&self) -> bool {
        self.slant != 0.0
    }

    pub fn full_name(&self) -> String {
        match self.style {
            "Regular" => self.family.to_string(),
            style => format!("{} {style}", self.family),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bounds {
    x_min: i16,
    y_min: i16,
    x_max: i16,
    y_max: i16,
}

impl Bounds {
    const EMPTY: Bounds = Bounds { x_min: 0, y_min: 0, x_max: 0, y_max: 0 };

    fn of(points: &[(i16, i16, bool)]) -> Bounds {
        if points.is_empty() {
            return Bounds::EMPTY;
        }
        Bounds {
            x_min: points.iter().map(|p| p.0).min().expect("points"),
            y_min: points.iter().map(|p| p.1).min().expect("points"),
            x_max: points.iter().map(|p| p.0).max().expect("points"),
            y_max: points.iter().map(|p| p.1).max().expect("points"),
        }
    }

    fn union(self, other: Bounds) -> Bounds {
        Bounds {
            x_min: self.x_min.min(other.x_min),
            y_min: self.y_min.min(other.y_min),
            x_max: self.x_max.max(other.x_max),
            y_max: self.y_max.max(other.y_max),
        }
    }
}

struct Encoded {
    data: Vec<u8>,
    bounds: Bounds,
    points: usize,
    contours: usize,
}

fn coordinate(v: f64) -> i16 {
    let rounded = v.round();
    assert!(rounded >= i16::MIN as f64 && rounded <= i16::MAX as f64, "a glyph's point {v} fits a font's coordinates");
    rounded as i16
}

fn points_of(contour: &Contour) -> Vec<(i16, i16, bool)> {
    let at = |p: crate::geometry::Point| (coordinate(p.x), coordinate(p.y));
    let mut points: Vec<(i16, i16, bool)> = vec![{
        let (x, y) = at(contour.start);
        (x, y, true)
    }];
    for &segment in &contour.segments {
        match segment {
            Segment::Line(p) => {
                let (x, y) = at(p);
                points.push((x, y, true));
            }
            Segment::Quad(c, p) => {
                let (cx, cy) = at(c);
                let (x, y) = at(p);
                points.push((cx, cy, false));
                points.push((x, y, true));
            }
        }
    }
    let mut kept: Vec<(i16, i16, bool)> = Vec::new();
    for point in points {
        if kept.last().is_some_and(|last| last.0 == point.0 && last.1 == point.1 && last.2 && point.2) {
            continue;
        }
        kept.push(point);
    }
    while kept.len() > 1 && kept.last().is_some_and(|last| last.2 && last.0 == kept[0].0 && last.1 == kept[0].1) {
        kept.pop();
    }
    kept
}

fn encode_glyph(glyph: &Glyph) -> Encoded {
    let contours: Vec<Vec<(i16, i16, bool)>> = glyph.contours.iter().map(points_of).filter(|points| points.len() >= 3).collect();
    let all: Vec<(i16, i16, bool)> = contours.iter().flatten().copied().collect();
    if all.is_empty() {
        return Encoded { data: Vec::new(), bounds: Bounds::EMPTY, points: 0, contours: 0 };
    }
    let bounds = Bounds::of(&all);
    let mut data = Vec::new();
    for field in [contours.len() as i16, bounds.x_min, bounds.y_min, bounds.x_max, bounds.y_max] {
        data.extend_from_slice(&field.to_be_bytes());
    }
    let mut end = 0usize;
    for contour in &contours {
        end += contour.len();
        data.extend_from_slice(&((end - 1) as u16).to_be_bytes());
    }
    data.extend_from_slice(&0u16.to_be_bytes());
    let (mut flags, mut xs, mut ys) = (Vec::new(), Vec::new(), Vec::new());
    let (mut x, mut y) = (0i16, 0i16);
    for &(px, py, on) in &all {
        let mut flag = u8::from(on);
        flag |= delta(px - x, 0x02, 0x10, &mut xs);
        flag |= delta(py - y, 0x04, 0x20, &mut ys);
        flags.push(flag);
        (x, y) = (px, py);
    }
    data.extend(flags);
    data.extend(xs);
    data.extend(ys);
    while data.len() % 4 != 0 {
        data.push(0);
    }
    Encoded { data, bounds, points: all.len(), contours: contours.len() }
}

fn delta(d: i16, short: u8, same_or_positive: u8, out: &mut Vec<u8>) -> u8 {
    if d == 0 {
        return same_or_positive;
    }
    if d.unsigned_abs() < 256 {
        out.push(d.unsigned_abs() as u8);
        return short | if d > 0 { same_or_positive } else { 0 };
    }
    out.extend_from_slice(&d.to_be_bytes());
    0
}

struct Table(Vec<u8>);

impl Table {
    fn new() -> Table {
        Table(Vec::new())
    }
    fn u16(mut self, v: u16) -> Table {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn i16(mut self, v: i16) -> Table {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn u32(mut self, v: u32) -> Table {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn i64(mut self, v: i64) -> Table {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn bytes(mut self, v: &[u8]) -> Table {
        self.0.extend_from_slice(v);
        self
    }
}

fn fixed(v: f64) -> u32 {
    (v * 65536.0).round() as i32 as u32
}

pub fn font(style: &Style, metrics: &Metrics, glyphs: &[Glyph], version: &str, copyright: &str, licence: &str) -> Sfnt {
    assert!(glyphs.first().is_some_and(|g| g.chars.is_empty()), "a font's first glyph is .notdef and maps no character");
    let encoded: Vec<Encoded> = glyphs.iter().map(encode_glyph).collect();
    let bounds = encoded.iter().filter(|e| e.points > 0).map(|e| e.bounds).reduce(Bounds::union).unwrap_or(Bounds::EMPTY);
    let count = glyphs.len() as u16;
    let mut font = Sfnt { flavor: 0x0001_0000, tables: Default::default() };

    let mut glyf = Vec::new();
    let mut loca = Table::new();
    for e in &encoded {
        loca = loca.u32(glyf.len() as u32);
        glyf.extend_from_slice(&e.data);
    }
    loca = loca.u32(glyf.len() as u32);
    font.set(*b"glyf", glyf);
    font.set(*b"loca", loca.0);
    font.set(*b"GPOS", crate::kern::table(glyphs, style.monospace));

    let mac_style = u16::from(style.bold) | (u16::from(style.italic()) << 1);
    let head = Table::new()
        .u32(0x0001_0000)
        .u32(fixed(version.parse::<f64>().expect("a font's version is a number")))
        .u32(0)
        .u32(0x5F0F_3CF5)
        .u16(0b1001)
        .u16(metrics.units_per_em)
        .i64(DRAWN)
        .i64(DRAWN)
        .i16(bounds.x_min)
        .i16(bounds.y_min)
        .i16(bounds.x_max)
        .i16(bounds.y_max)
        .u16(mac_style)
        .u16(8)
        .i16(2)
        .i16(1)
        .i16(0);
    font.set(*b"head", head.0);

    let advance_max = glyphs.iter().map(|g| g.advance).max().unwrap_or(0);
    let drawn = || encoded.iter().zip(glyphs).filter(|(e, _)| e.points > 0);
    let min_lsb = drawn().map(|(e, _)| e.bounds.x_min).min().unwrap_or(0);
    let min_rsb = drawn().map(|(e, g)| g.advance as i16 - e.bounds.x_max).min().unwrap_or(0);
    let x_max_extent = drawn().map(|(e, _)| e.bounds.x_max).max().unwrap_or(0);
    let hhea = Table::new()
        .u32(0x0001_0000)
        .i16(metrics.ascender)
        .i16(metrics.descender)
        .i16(metrics.line_gap)
        .u16(advance_max)
        .i16(min_lsb)
        .i16(min_rsb)
        .i16(x_max_extent)
        .i16(1000)
        .i16((style.slant * 1000.0).round() as i16)
        .i16(0)
        .i16(0)
        .i16(0)
        .i16(0)
        .i16(0)
        .i16(0)
        .u16(count);
    font.set(*b"hhea", hhea.0);

    let mut hmtx = Table::new();
    for (e, g) in encoded.iter().zip(glyphs) {
        hmtx = hmtx.u16(g.advance).i16(e.bounds.x_min);
    }
    font.set(*b"hmtx", hmtx.0);

    let max_points = encoded.iter().map(|e| e.points).max().unwrap_or(0) as u16;
    let max_contours = encoded.iter().map(|e| e.contours).max().unwrap_or(0) as u16;
    let mut maxp = Table::new().u32(0x0001_0000).u16(count).u16(max_points).u16(max_contours).u16(0).u16(0).u16(2);
    for _ in 0..8 {
        maxp = maxp.u16(0);
    }
    font.set(*b"maxp", maxp.0);

    let mapped: Vec<(char, u16)> = {
        let mut mapped: Vec<(char, u16)> = glyphs.iter().enumerate().flat_map(|(id, g)| g.chars.iter().map(move |&c| (c, id as u16))).collect();
        mapped.sort();
        for pair in mapped.windows(2) {
            assert!(pair[0].0 != pair[1].0, "{:?} is drawn by one glyph", pair[0].0);
        }
        mapped
    };
    font.set(*b"cmap", cmap(&mapped));

    let advances: Vec<u16> = glyphs.iter().map(|g| g.advance).filter(|&a| a > 0).collect();
    let average = (advances.iter().map(|&a| a as u32).sum::<u32>() / advances.len().max(1) as u32) as i16;
    let first = mapped.first().map_or(0, |m| m.0 as u32).min(0xFFFF) as u16;
    let last = mapped.last().map_or(0, |m| m.0 as u32).min(0xFFFF) as u16;
    let selection = if style.bold || style.italic() {
        u16::from(style.italic()) | (u16::from(style.bold) << 5) | (u16::from(style.italic()) << 9)
    } else {
        0x40
    } | 0x80;
    let panose = [2, 11, if style.bold { 8 } else { 5 }, if style.monospace { 9 } else { 3 }, 2, 2, 2, 2, 2, 4];
    let ranges = unicode_ranges(&mapped);
    let os2 = Table::new()
        .u16(4)
        .i16(average)
        .u16(style.weight)
        .u16(5)
        .u16(0)
        .i16((metrics.units_per_em as f64 * 0.65) as i16)
        .i16((metrics.units_per_em as f64 * 0.6) as i16)
        .i16(0)
        .i16((metrics.units_per_em as f64 * 0.075) as i16)
        .i16((metrics.units_per_em as f64 * 0.65) as i16)
        .i16((metrics.units_per_em as f64 * 0.6) as i16)
        .i16(0)
        .i16((metrics.units_per_em as f64 * 0.35) as i16)
        .i16(metrics.stroke)
        .i16(metrics.x_height / 2 + metrics.stroke / 2)
        .i16(0)
        .bytes(&panose)
        .u32(ranges[0])
        .u32(ranges[1])
        .u32(ranges[2])
        .u32(ranges[3])
        .bytes(b"ACRD")
        .u16(selection)
        .u16(first)
        .u16(last)
        .i16(metrics.ascender)
        .i16(metrics.descender)
        .i16(metrics.line_gap)
        .u16(metrics.ascender.max(bounds.y_max) as u16)
        .u16((-metrics.descender).max(-bounds.y_min) as u16)
        .u32(1)
        .u32(0)
        .i16(metrics.x_height)
        .i16(metrics.cap_height)
        .u16(0)
        .u16(32)
        .u16(1);
    font.set(*b"OS/2", os2.0);

    let italic_angle = -style.slant.atan().to_degrees();
    let post = Table::new()
        .u32(0x0003_0000)
        .u32(fixed(italic_angle))
        .i16(-(metrics.units_per_em as i16) / 10)
        .i16(metrics.stroke)
        .u32(u32::from(style.monospace))
        .u32(0)
        .u32(0)
        .u32(0)
        .u32(0);
    font.set(*b"post", post.0);

    let full = style.full_name();
    font.set(
        *b"name",
        name_table(vec![
            Record::windows(crate::naming::COPYRIGHT, copyright),
            Record::windows(crate::naming::FAMILY, style.family),
            Record::windows(crate::naming::SUBFAMILY, style.style),
            Record::windows(crate::naming::UNIQUE, &format!("{full} {version}")),
            Record::windows(crate::naming::FULL_NAME, &full),
            Record::windows(crate::naming::VERSION_ID, &format!("Version {version}")),
            Record::windows(crate::naming::POSTSCRIPT, style.file),
            Record::windows(crate::naming::LICENCE, licence),
        ]),
    );
    font
}

fn cmap(mapped: &[(char, u16)]) -> Vec<u8> {
    let bmp: Vec<(u16, u16)> = mapped.iter().filter(|m| (m.0 as u32) < 0xFFFF).map(|&(c, g)| (c as u32 as u16, g)).collect();
    let mut segments: Vec<(u16, u16, u16)> = Vec::new();
    for &(c, g) in &bmp {
        match segments.last_mut() {
            Some((start, end, first)) if *end + 1 == c && *first as u32 + (c - *start) as u32 == g as u32 => *end = c,
            _ => segments.push((c, c, g)),
        }
    }
    segments.push((0xFFFF, 0xFFFF, 0));
    let count = segments.len() as u16;
    let power = 15 - count.leading_zeros() as u16;
    let search = 2 * (1u16 << power);
    let selector = power;
    let mut sub = Table::new()
        .u16(4)
        .u16(16 + 8 * count)
        .u16(0)
        .u16(2 * count)
        .u16(search)
        .u16(selector)
        .u16(2 * count - search);
    for &(_, end, _) in &segments {
        sub = sub.u16(end);
    }
    sub = sub.u16(0);
    for &(start, _, _) in &segments {
        sub = sub.u16(start);
    }
    for &(start, _, first) in &segments {
        let delta = if start == 0xFFFF { 1 } else { first.wrapping_sub(start) };
        sub = sub.u16(delta);
    }
    for _ in &segments {
        sub = sub.u16(0);
    }
    let groups = groups(mapped);
    let mut long = Table::new().u16(12).u16(0).u32(16 + 12 * groups.len() as u32).u32(0).u32(groups.len() as u32);
    for (start, end, first) in groups {
        long = long.u32(start).u32(end).u32(first);
    }
    let short_at = 4 + 8 * 4;
    let long_at = short_at + sub.0.len() as u32;
    Table::new()
        .u16(0)
        .u16(4)
        .u16(0)
        .u16(3)
        .u32(short_at)
        .u16(0)
        .u16(4)
        .u32(long_at)
        .u16(3)
        .u16(1)
        .u32(short_at)
        .u16(3)
        .u16(10)
        .u32(long_at)
        .bytes(&sub.0)
        .bytes(&long.0)
        .0
}

fn groups(mapped: &[(char, u16)]) -> Vec<(u32, u32, u32)> {
    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for &(c, g) in mapped {
        let (c, g) = (c as u32, g as u32);
        match groups.last_mut() {
            Some((start, end, first)) if *end + 1 == c && *first + (c - *start) == g => *end = c,
            _ => groups.push((c, c, g)),
        }
    }
    groups
}

const UNICODE_RANGES: [(u32, u32, u32); 14] = [
    (0, 0x20, 0x7E),
    (1, 0xA0, 0xFF),
    (2, 0x100, 0x17F),
    (3, 0x180, 0x24F),
    (5, 0x2B0, 0x2FF),
    (31, 0x2000, 0x206F),
    (33, 0x20A0, 0x20CF),
    (35, 0x2100, 0x214F),
    (37, 0x2190, 0x21FF),
    (38, 0x2200, 0x22FF),
    (43, 0x2500, 0x257F),
    (44, 0x2580, 0x259F),
    (45, 0x25A0, 0x25FF),
    (47, 0x2700, 0x27BF),
];

fn unicode_ranges(mapped: &[(char, u16)]) -> [u32; 4] {
    let mut bits = [0u32; 4];
    let mut set = |bit: u32| bits[bit as usize / 32] |= 1 << (bit % 32);
    for &(bit, first, last) in &UNICODE_RANGES {
        if mapped.iter().any(|m| (first..=last).contains(&(m.0 as u32))) {
            set(bit);
        }
    }
    if mapped.iter().any(|m| m.0 as u32 > 0xFFFF) {
        set(57);
    }
    bits
}
