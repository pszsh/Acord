use std::f64::consts::{FRAC_PI_2, PI};

use crate::font::Glyph;
use crate::geometry::{pt, Point};
use crate::merge::merged;
use crate::outline::Path;
use crate::pen::{disc, filled, Ease, End, Nib, Profile, Spine, Stroke};

pub const CUT_DOWN: End = End::Cut(0.0);
pub const CUT_ACROSS: End = End::Cut(FRAC_PI_2);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Proportions {
    pub x: f64,
    pub cap: f64,
    pub ascent: f64,
    pub descent: f64,
    pub over: f64,
    pub full: f64,
    pub regular: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weight {
    pub stem: f64,
    pub bar: f64,
}

impl Weight {
    pub fn scaled(self, k: f64) -> Weight {
        Weight { stem: self.stem * k, bar: self.bar * k }
    }
}

pub struct Draw {
    pub p: Proportions,
    pub weight: Weight,
    pub nib: Nib,
    pub h: f64,
    pub width: f64,
    pub strokes: Vec<Stroke>,
    pub fills: Vec<Vec<Point>>,
}

#[derive(Debug, Clone, Copy)]
pub struct Mark {
    strokes: usize,
    fills: usize,
}

impl Draw {
    pub fn new(p: Proportions, weight: Weight, width: f64) -> Draw {
        Draw { p, weight, nib: Nib::oval(weight.stem, weight.bar, 0.0), h: weight.bar / 2.0, width, strokes: Vec::new(), fills: Vec::new() }
    }

    pub fn middle(&self) -> f64 {
        self.width / 2.0
    }
    pub fn base(&self) -> f64 {
        self.h
    }
    pub fn base_over(&self) -> f64 {
        self.h - self.p.over
    }
    pub fn x_top(&self) -> f64 {
        self.p.x - self.h
    }
    pub fn x_over(&self) -> f64 {
        self.p.x + self.p.over - self.h
    }
    pub fn cap_top(&self) -> f64 {
        self.p.cap - self.h
    }
    pub fn cap_over(&self) -> f64 {
        self.p.cap + self.p.over - self.h
    }
    pub fn ascent_top(&self) -> f64 {
        self.p.ascent - self.h
    }
    pub fn tail(&self) -> f64 {
        self.p.descent - self.p.over + self.h
    }
    pub fn heft(&self) -> f64 {
        self.weight.stem / self.p.regular
    }

    pub fn thin(&self, k: f64) -> Nib {
        Nib { width: self.nib.width.scaled(k), ..self.nib.clone() }
    }

    pub fn round_nib(&self, k: f64) -> Nib {
        Nib::round(self.weight.bar * k)
    }

    pub fn pressed(&self, pressure: Profile) -> Nib {
        self.nib.clone().pressed(pressure)
    }

    pub fn springing(&self) -> Nib {
        self.pressed(Profile::constant(0.62).to(0.4, 1.0, Ease::Smooth))
    }

    pub fn add(&mut self, spine: Spine, ends: (End, End)) {
        let nib = self.nib.clone();
        self.with(nib, spine, ends);
    }

    pub fn with(&mut self, nib: Nib, spine: Spine, ends: (End, End)) {
        self.strokes.push(Stroke::new(spine, nib, ends));
    }

    pub fn stem(&mut self, x: f64, bottom: f64, top: f64) {
        self.add(Spine::from(pt(x, bottom)).line(pt(x, top)), (CUT_DOWN, CUT_DOWN));
    }

    pub fn thin_stem(&mut self, k: f64, x: f64, bottom: f64, top: f64) {
        let nib = self.thin(k);
        self.with(nib, Spine::from(pt(x, bottom)).line(pt(x, top)), (CUT_DOWN, CUT_DOWN));
    }

    pub fn bar(&mut self, left: f64, right: f64, y: f64) {
        self.add(Spine::from(pt(left, y)).line(pt(right, y)), (CUT_ACROSS, CUT_ACROSS));
    }

    pub fn thin_bar(&mut self, k: f64, left: f64, right: f64, y: f64) {
        let nib = self.thin(k);
        self.with(nib, Spine::from(pt(left, y)).line(pt(right, y)), (CUT_ACROSS, CUT_ACROSS));
    }

    pub fn diagonal(&mut self, from: Point, to: Point) {
        self.add(Spine::from(from).line(to), (CUT_DOWN, CUT_DOWN));
    }

    /// horizontal half-width of a diagonal stroke between two points
    pub fn across(&self, from: Point, to: Point) -> f64 {
        let (stem, bar) = (self.weight.stem / 2.0, self.weight.bar / 2.0);
        let angle = (from.y - to.y).abs().atan2((from.x - to.x).abs());
        (stem * stem * angle.sin().powi(2) + bar * bar * angle.cos().powi(2)).sqrt() / angle.sin()
    }

    /// diagonal from the top bar's lower right corner to the bottom bar's upper left corner
    pub fn zed(&mut self, left: f64, right: f64, top: f64, bottom: f64) {
        let (upper, lower) = (top - self.h, bottom + self.h);
        let inset = (0..4).fold(0.0, |inset: f64, _| self.across(pt(right - inset, upper), pt(left + inset, lower)));
        self.diagonal(pt(right - inset, upper), pt(left + inset, lower));
    }

    pub fn thin_diagonal(&mut self, k: f64, from: Point, to: Point) {
        let nib = self.thin(k);
        self.with(nib, Spine::from(from).line(to), (CUT_DOWN, CUT_DOWN));
    }

    pub fn line(&mut self, nib: Nib, from: Point, to: Point) {
        self.with(nib, Spine::from(from).line(to), (End::Round, End::Round));
    }

    pub fn polyline(&mut self, nib: Nib, points: &[Point], ends: (End, End)) {
        let spine = points[1..].iter().fold(Spine::from(points[0]), |spine, &p| spine.line(p));
        self.with(nib, spine, ends);
    }

    pub fn oval(&mut self, nib: Nib, centre: Point, rx: f64, ry: f64) {
        let full = self.p.full;
        let (x, y) = (centre.x, centre.y);
        let spine = Spine::from(pt(x + rx, y))
            .round(pt(x + rx, y + ry), pt(x, y + ry), full)
            .round(pt(x - rx, y + ry), pt(x - rx, y), full)
            .round(pt(x - rx, y - ry), pt(x, y - ry), full)
            .round(pt(x + rx, y - ry), pt(x + rx, y), full)
            .close();
        self.with(nib, spine, (End::Round, End::Round));
    }

    pub fn circle(&mut self, nib: Nib, centre: Point, r: f64) {
        let (x, y) = (centre.x, centre.y);
        let spine = Spine::from(pt(x + r, y))
            .round(pt(x + r, y + r), pt(x, y + r), CIRCLE)
            .round(pt(x - r, y + r), pt(x - r, y), CIRCLE)
            .round(pt(x - r, y - r), pt(x, y - r), CIRCLE)
            .round(pt(x + r, y - r), pt(x + r, y), CIRCLE)
            .close();
        self.with(nib, spine, (End::Round, End::Round));
    }

    pub fn dot(&mut self, x: f64, y: f64, diameter: f64) {
        let side = diameter * self.heft();
        let corner = side * DOT_CORNER;
        let half = (side - corner) / 2.0;
        self.shape(Nib::round(corner), &[pt(x - half, y - half), pt(x + half, y - half), pt(x + half, y + half), pt(x - half, y + half)]);
    }

    pub fn disc(&mut self, x: f64, y: f64, diameter: f64) {
        self.strokes.push(disc(pt(x, y), diameter));
    }

    pub fn fill(&mut self, corners: &[Point]) {
        self.fills.push(corners.to_vec());
    }

    pub fn shape(&mut self, nib: Nib, corners: &[Point]) {
        self.fill(corners);
        self.outline(nib, corners);
    }

    pub fn outline(&mut self, nib: Nib, corners: &[Point]) {
        let start = corners[0].lerp(corners[1], 0.5);
        let spine = corners[1..].iter().fold(Spine::from(start), |spine, &p| spine.line(p)).line(corners[0]).close();
        self.with(nib, spine, (End::Round, End::Round));
    }

    pub fn rect(&mut self, left: f64, bottom: f64, right: f64, top: f64) {
        self.fill(&[pt(left, bottom), pt(right, bottom), pt(right, top), pt(left, top)]);
    }

    pub fn ink(&self) -> Option<(f64, f64)> {
        let strokes = self.strokes.iter().flat_map(|stroke| stroke.paths()).flat_map(|path| path.0).map(|vertex| vertex.at.x);
        strokes.chain(self.fills.iter().flatten().map(|p| p.x)).fold(None, |reach, x| match reach {
            None => Some((x, x)),
            Some((left, right)) => Some((x.min(left), x.max(right))),
        })
    }

    pub fn mark(&self) -> Mark {
        Mark { strokes: self.strokes.len(), fills: self.fills.len() }
    }

    pub fn mapped(&mut self, from: Mark, f: impl Fn(Point) -> Point + Copy, cut: impl Fn(f64) -> f64 + Copy) {
        for stroke in &mut self.strokes[from.strokes..] {
            *stroke = stroke.mapped(f, cut);
        }
        for fill in &mut self.fills[from.fills..] {
            for p in fill.iter_mut() {
                *p = f(*p);
            }
        }
    }

    pub fn mirrored(&mut self, from: Mark) {
        let width = self.width;
        self.mapped(from, |p| pt(width - p.x, p.y), |a| PI - a);
    }

    pub fn flipped(&mut self, from: Mark, about: f64) {
        self.mapped(from, |p| pt(p.x, 2.0 * about - p.y), |a| -a);
    }

    pub fn turned(&mut self, from: Mark) {
        let (width, cap) = (self.width, self.p.cap);
        self.mapped(from, |p| pt(width - p.x, cap - p.y), |a| a);
    }

    pub fn turned_about(&mut self, from: Mark, centre: Point) {
        self.mapped(from, |p| centre * 2.0 - p, |a| a);
    }

    pub fn shifted(&mut self, from: Mark, by: Point) {
        self.mapped(from, |p| p + by, |a| a);
    }

    pub fn scaled(&mut self, from: Mark, origin: Point, k: Point, to: Point) {
        self.mapped(from, |p| pt(to.x + (p.x - origin.x) * k.x, to.y + (p.y - origin.y) * k.y), |a| (a.sin() * k.y).atan2(a.cos() * k.x));
    }

    pub fn rotated(&mut self, from: Mark, centre: Point, angle: f64) {
        let (s, c) = angle.sin_cos();
        self.mapped(
            from,
            |p| {
                let v = p - centre;
                centre + pt(v.x * c - v.y * s, v.x * s + v.y * c)
            },
            |a| a + angle,
        );
    }

    pub fn finish(self, chars: Vec<char>, advance: f64, slant: f64) -> Glyph {
        let pivot = self.p.x / 2.0;
        let lean = |p: Point| pt(p.x + (p.y - pivot) * slant, p.y);
        let mut paths: Vec<Path> = self.strokes.iter().map(|s| s.mapped(lean, |a| a.sin().atan2(a.cos() + a.sin() * slant))).flat_map(|s| s.paths()).collect();
        paths.extend(self.fills.iter().map(|corners| filled(&corners.iter().map(|&p| lean(p)).collect::<Vec<_>>())));
        Glyph { chars, advance: advance.round() as u16, contours: merged(&paths) }
    }
}

pub const CIRCLE: f64 = 0.552;
const DOT_CORNER: f64 = 0.3;
