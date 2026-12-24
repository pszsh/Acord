use std::f64::consts::{PI, TAU};

use crate::geometry::{crossing, pt, Cubic, Point};
use crate::merge::merged;
use crate::outline::{Contour, Path, Run};

const SAMPLES_PER_CURVE: usize = 64;
const SAMPLES_PER_TURN: usize = 96;
const STEP: f64 = 0.25;

#[derive(Debug, Clone, PartialEq)]
pub struct Spine {
    curves: Vec<Cubic>,
    closed: bool,
    at: Point,
}

impl Spine {
    pub fn from(at: Point) -> Spine {
        Spine { curves: Vec::new(), closed: false, at }
    }

    pub fn line(mut self, to: Point) -> Spine {
        self.curves.push(Cubic::line(self.at, to));
        self.at = to;
        self
    }

    pub fn curve(mut self, a: Point, b: Point, to: Point) -> Spine {
        self.curves.push(Cubic([self.at, a, b, to]));
        self.at = to;
        self
    }

    pub fn round(self, corner: Point, to: Point, fullness: f64) -> Spine {
        let from = self.at;
        self.curve(from.lerp(corner, fullness), to.lerp(corner, fullness), to)
    }

    pub fn to_terminal(self, terminal: Point, lean: f64) -> Spine {
        let (near_extreme, near_terminal) = arm(self.at, terminal, lean);
        self.curve(near_extreme, near_terminal, terminal)
    }

    pub fn from_terminal(terminal: Point, lean: f64, extreme: Point) -> Spine {
        let (near_extreme, near_terminal) = arm(extreme, terminal, lean);
        Spine::from(terminal).curve(near_terminal, near_extreme, extreme)
    }

    pub fn close(mut self) -> Spine {
        let start = self.curves.first().expect("a closed spine has a curve").0[0];
        if (self.at - start).length() > 1e-9 {
            self = self.line(start);
        }
        self.closed = true;
        self
    }

    pub fn mapped(&self, f: impl Fn(Point) -> Point + Copy) -> Spine {
        Spine { curves: self.curves.iter().map(|c| Cubic(c.0.map(f))).collect(), closed: self.closed, at: f(self.at) }
    }

    pub fn start(&self) -> Point {
        self.curves.first().expect("a spine has a curve").0[0]
    }

    pub fn end(&self) -> Point {
        self.at
    }

    pub fn leaving(&self) -> (Point, Point) {
        let first = self.curves.first().expect("a spine has a curve");
        let last = self.curves.last().expect("a spine has a curve");
        (-first.direction(0.0), last.direction(1.0))
    }

    fn samples(&self) -> Vec<Sample> {
        assert!(!self.curves.is_empty(), "a spine has a curve");
        let mut samples: Vec<Sample> = Vec::new();
        let mut length = 0.0;
        for curve in &self.curves {
            let first = Sample { at: curve.0[0], direction: curve.direction(0.0), length };
            if let Some(&last) = samples.last() {
                samples.extend(turn(last, first.direction));
            } else {
                samples.push(first);
            }
            let mut previous = curve.0[0];
            for i in 1..=SAMPLES_PER_CURVE {
                let t = i as f64 / SAMPLES_PER_CURVE as f64;
                let at = curve.at(t);
                length += (at - previous).length();
                previous = at;
                samples.push(Sample { at, direction: curve.direction(t), length });
            }
        }
        if self.closed {
            let first = samples[0];
            let last = *samples.last().expect("a spine has samples");
            samples.extend(turn(last, first.direction));
        }
        samples
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    at: Point,
    direction: Point,
    length: f64,
}

fn turn(from: Sample, to: Point) -> Vec<Sample> {
    let angle = from.direction.cross(to).atan2(from.direction.dot(to));
    let steps = ((angle.abs() / TAU) * SAMPLES_PER_TURN as f64).ceil() as usize;
    let start = from.direction.y.atan2(from.direction.x);
    (1..=steps).map(|i| Sample { direction: Point::at_angle(start + angle * i as f64 / steps as f64), ..from }).collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Linear,
    Smooth,
    In(f64),
    Out(f64),
}

impl Ease {
    fn shape(self, u: f64) -> f64 {
        match self {
            Ease::Linear => u,
            Ease::Smooth => u * u * (3.0 - 2.0 * u),
            Ease::In(power) => u.powf(power),
            Ease::Out(power) => 1.0 - (1.0 - u).powf(power),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    keys: Vec<(f64, f64, Ease)>,
}

impl Profile {
    pub fn constant(value: f64) -> Profile {
        Profile { keys: vec![(0.0, value, Ease::Linear)] }
    }

    pub fn to(mut self, at: f64, value: f64, ease: Ease) -> Profile {
        let last = self.keys.last_mut().expect("a profile starts with a value");
        assert!(at > last.0 && at <= 1.0, "a profile's keys run forward within the stroke");
        last.2 = ease;
        self.keys.push((at, value, Ease::Linear));
        self
    }

    pub fn scaled(&self, k: f64) -> Profile {
        Profile { keys: self.keys.iter().map(|&(at, value, ease)| (at, value * k, ease)).collect() }
    }

    pub fn at(&self, s: f64) -> f64 {
        let next = self.keys.iter().position(|&(at, _, _)| at > s);
        match next {
            None => self.keys.last().expect("a profile has a key").1,
            Some(0) => self.keys[0].1,
            Some(i) => {
                let (a, from, ease) = self.keys[i - 1];
                let (b, to, _) = self.keys[i];
                from + (to - from) * ease.shape((s - a) / (b - a))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nib {
    pub width: Profile,
    pub height: Profile,
    pub angle: Profile,
}

impl Nib {
    pub fn round(diameter: f64) -> Nib {
        Nib::oval(diameter, diameter, 0.0)
    }

    pub fn oval(width: f64, height: f64, angle: f64) -> Nib {
        Nib { width: Profile::constant(width), height: Profile::constant(height), angle: Profile::constant(angle) }
    }

    pub fn pressed(self, pressure: Profile) -> Nib {
        let at = |profile: &Profile| Profile {
            keys: pressure.keys.iter().map(|&(s, k, ease)| (s, profile.at(s) * k, ease)).collect(),
        };
        Nib { width: at(&self.width), height: at(&self.height), ..self }
    }

    fn ellipse(&self, s: f64) -> Ellipse {
        Ellipse { a: self.width.at(s) / 2.0, b: self.height.at(s) / 2.0, axis: Point::at_angle(self.angle.at(s)) }
    }
}

#[derive(Debug, Clone, Copy)]
struct Ellipse {
    a: f64,
    b: f64,
    axis: Point,
}

impl Ellipse {
    fn support(&self, m: Point) -> f64 {
        let (along, across) = (m.dot(self.axis), m.dot(self.axis.left()));
        (self.a * self.a * along * along + self.b * self.b * across * across).sqrt()
    }

    fn contact(&self, m: Point) -> Point {
        let (along, across) = (m.dot(self.axis), m.dot(self.axis.left()));
        let support = self.support(m);
        (self.axis * (self.a * self.a * along) + self.axis.left() * (self.b * self.b * across)) * (1.0 / support)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End {
    Round,
    Square,
    Cut(f64),
    Terminal,
}

const AXIS_LEAN: f64 = 0.9;

#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub spine: Spine,
    pub nib: Nib,
    pub ends: (End, End),
}

#[derive(Debug, Clone, Copy)]
struct Contact {
    at: Point,
    normal: Point,
    travel: Point,
    length: f64,
}

impl Stroke {
    pub fn new(spine: Spine, nib: Nib, ends: (End, End)) -> Stroke {
        Stroke { spine, nib, ends }
    }

    pub fn mapped(&self, f: impl Fn(Point) -> Point + Copy, cut: impl Fn(f64) -> f64 + Copy) -> Stroke {
        let end = |e: End| match e {
            End::Cut(angle) => End::Cut(cut(angle)),
            other => other,
        };
        Stroke { spine: self.spine.mapped(f), nib: self.nib.clone(), ends: (end(self.ends.0), end(self.ends.1)) }
    }

    pub fn outline(&self) -> Vec<Contour> {
        merged(&self.paths())
    }

    pub fn paths(&self) -> Vec<Path> {
        let samples = self.spine.samples();
        let total = samples.last().expect("a spine has samples").length;
        let side = |sign: f64| -> Vec<Contact> { samples.iter().map(|&sample| self.contact(sample, total, sign)).collect() };
        let (left, right) = (side(1.0), side(-1.0));
        if self.spine.closed {
            let reversed: Vec<Contact> = right.into_iter().rev().map(Contact::backward).collect();
            let reach = self.reach();
            return vec![Path::from_runs(pruned(&left, reach)), Path::from_runs(pruned(&reversed, reach))];
        }
        let first = samples[0];
        let last = *samples.last().expect("a spine has samples");
        let mut left = left;
        let mut right = right;
        let tail = self.end_runs(self.ends.1, last, 1.0, &mut left, &mut right);
        let mut reversed_left: Vec<Contact> = left.into_iter().rev().map(Contact::backward).collect();
        let mut reversed_right: Vec<Contact> = right.into_iter().rev().map(Contact::backward).collect();
        let backward_start = Sample { direction: -first.direction, ..first };
        let head = self.end_runs(self.ends.0, backward_start, 0.0, &mut reversed_right, &mut reversed_left);
        let left: Vec<Contact> = reversed_left.into_iter().rev().map(Contact::backward).collect();
        let reach = self.reach();
        let mut runs = pruned(&left, reach);
        runs.push(tail);
        let right_backward: Vec<Contact> = reversed_right;
        runs.extend(pruned(&right_backward, reach));
        runs.push(head);
        vec![Path::from_runs(runs)]
    }

    fn reach(&self) -> f64 {
        let widest = |p: &Profile| p.keys.iter().map(|k| k.1).fold(0.0, f64::max);
        2.0 * widest(&self.nib.width).max(widest(&self.nib.height))
    }

    fn contact(&self, sample: Sample, total: f64, sign: f64) -> Contact {
        let here = self.nib.ellipse(along(sample.length, total));
        let (behind, ahead) = (along(sample.length - STEP, total), along(sample.length + STEP, total));
        let growth = |m: Point| {
            if ahead <= behind {
                return 0.0;
            }
            (self.nib.ellipse(ahead).support(m) - self.nib.ellipse(behind).support(m)) / ((ahead - behind) * total)
        };
        let t = sample.direction;
        let n = t.left() * sign;
        let mut alpha: f64 = 0.0;
        for _ in 0..16 {
            let rate = growth(n * alpha.cos() + t * alpha.sin());
            assert!(rate.abs() < 0.999, "the nib grows faster than the pen moves at {:?}", sample.at);
            alpha = (-rate).asin();
        }
        let normal = n * alpha.cos() + t * alpha.sin();
        let across = normal.left();
        let travel = if across.dot(t) >= 0.0 { across } else { -across };
        Contact { at: sample.at + here.contact(normal), normal, travel, length: sample.length }
    }

    fn end_runs(&self, end: End, sample: Sample, s: f64, left: &mut Vec<Contact>, right: &mut Vec<Contact>) -> Run {
        match end {
            End::Round => {
                let from = left.last().expect("a side has contacts").normal;
                let to = right.last().expect("a side has contacts").normal;
                cap(sample.at, self.nib.ellipse(s), from, to)
            }
            End::Square => cut(sample, sample.direction.left(), left, right),
            End::Cut(angle) => cut(sample, Point::at_angle(angle), left, right),
            End::Terminal => {
                let travel = sample.direction;
                match (travel.x.abs() >= AXIS_LEAN, travel.y.abs() >= AXIS_LEAN) {
                    (true, _) => cut(sample, pt(0.0, 1.0), left, right),
                    (_, true) => cut(sample, pt(1.0, 0.0), left, right),
                    _ => cut(sample, travel.left(), left, right),
                }
            }
        }
    }
}

pub const LEAN: f64 = 20.0;

fn arm(extreme: Point, terminal: Point, lean: f64) -> (Point, Point) {
    let (dx, dy) = (terminal.x - extreme.x, terminal.y - extreme.y);
    let chord = dy.abs().atan2(dx.abs());
    let angle = lean.to_radians().max(chord * 1.6).min(80f64.to_radians());
    let corner = pt(terminal.x - dx.signum() * dy.abs() / angle.tan(), extreme.y);
    (extreme.lerp(corner, 0.55), terminal.lerp(corner, 0.55))
}

fn along(length: f64, total: f64) -> f64 {
    if total > 0.0 { (length / total).clamp(0.0, 1.0) } else { 0.0 }
}

impl Contact {
    fn backward(self) -> Contact {
        Contact { travel: -self.travel, ..self }
    }
}

fn cap(centre: Point, nib: Ellipse, from: Point, to: Point) -> Run {
    let start = from.y.atan2(from.x);
    let mut finish = to.y.atan2(to.x);
    while finish > start {
        finish -= TAU;
    }
    while finish <= start - TAU {
        finish += TAU;
    }
    let steps = (((start - finish) / PI) * SAMPLES_PER_TURN as f64 / 2.0).ceil().max(2.0) as usize;
    let mut run = Run::default();
    for i in 0..=steps {
        let m = Point::at_angle(start + (finish - start) * i as f64 / steps as f64);
        run.push(centre + nib.contact(m), -m.left());
    }
    run
}

fn cut(sample: Sample, line: Point, left: &mut Vec<Contact>, right: &mut Vec<Contact>) -> Run {
    let mut beyond = line.left();
    if beyond.dot(sample.direction) < 0.0 {
        beyond = -beyond;
    }
    let nearest = |side: &Vec<Contact>| side.iter().map(|c| (c.at - sample.at).dot(beyond)).fold(f64::INFINITY, f64::min);
    let back = nearest(left).max(nearest(right)).max(0.0);
    let through = sample.at + beyond * back;
    let reach = |side: &mut Vec<Contact>| {
        let distance = |c: &Contact| (c.at - through).dot(beyond);
        let last = *side.last().expect("a side has contacts");
        if distance(&last) <= 0.0 {
            let toward = last.travel.dot(beyond);
            assert!(toward > 1e-9, "a stroke's side cannot reach its cut at {:?}", through);
            side.push(Contact { at: last.at + last.travel * (-distance(&last) / toward), ..last });
            return;
        }
        let inside = side.iter().rposition(|c| distance(c) <= 0.0).expect("the cut sits where both sides reach it");
        let (a, b) = (side[inside], side[inside + 1]);
        let t = distance(&a) / (distance(&a) - distance(&b));
        side.truncate(inside + 1);
        side.push(Contact { at: a.at.lerp(b.at, t), ..a });
    };
    reach(left);
    reach(right);
    let from = left.last().expect("a side has contacts").at;
    let to = right.last().expect("a side has contacts").at;
    let mut run = Run::default();
    let direction = (to - from).unit();
    run.push(from, direction);
    run.push(to, direction);
    run
}

fn pruned(side: &[Contact], reach: f64) -> Vec<Run> {
    let mut points: Vec<(Point, Point)> = side.iter().map(|c| (c.at, c.travel)).collect();
    let mut lengths: Vec<f64> = side.iter().map(|c| c.length).collect();
    let mut corners: Vec<usize> = Vec::new();
    let mut i = 0;
    while i + 1 < points.len() {
        let found = (i + 2..points.len().saturating_sub(1)).take_while(|&j| (lengths[j] - lengths[i]).abs() <= reach).find_map(|j| {
            let (t, u) = crossing(points[i].0, points[i + 1].0, points[j].0, points[j + 1].0)?;
            (t > 1e-9 && t < 1.0 - 1e-9 && u > 1e-9 && u < 1.0 - 1e-9).then_some((j, points[i].0.lerp(points[i + 1].0, t)))
        });
        match found {
            Some((j, at)) => {
                let outgoing = points[j + 1].1;
                points.splice(i + 1..=j, [(at, points[i].1), (at, outgoing)]);
                let (before, after) = (lengths[i], lengths[j + 1]);
                lengths.splice(i + 1..=j, [before, after]);
                corners.retain(|&c| c <= i);
                corners.push(i + 1);
            }
            None => i += 1,
        }
    }
    let mut runs = Vec::new();
    let mut run = Run::default();
    for (k, &(at, travel)) in points.iter().enumerate() {
        if corners.contains(&k) {
            run.push(at, travel);
            runs.push(std::mem::take(&mut run));
            continue;
        }
        run.push(at, travel);
    }
    runs.push(run);
    runs.retain(|r| r.len() >= 2);
    runs
}

pub fn filled(corners: &[Point]) -> Path {
    let area: f64 = corners.iter().zip(corners.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b)).sum();
    let mut corners = corners.to_vec();
    if area > 0.0 {
        corners.reverse();
    }
    let runs = corners
        .iter()
        .zip(corners.iter().cycle().skip(1))
        .map(|(&a, &b)| {
            let mut run = Run::default();
            let travel = (b - a).unit();
            run.push(a, travel);
            run.push(b, travel);
            run
        })
        .collect();
    Path::from_runs(runs)
}

pub fn disc(centre: Point, diameter: f64) -> Stroke {
    Stroke::new(Spine::from(centre - pt(0.5, 0.0)).line(centre + pt(0.5, 0.0)), Nib::round(diameter), (End::Round, End::Round))
}
