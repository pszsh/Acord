use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use crate::boxes::CENTRE;
use crate::draw::{Draw, CIRCLE};
use crate::geometry::{pt, Point};
use crate::pen::{End, Nib, Spine};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shaft {
    Single,
    Double,
    Triple,
    Dashed,
    Wave,
    Squiggle,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Head {
    Barbs,
    Up,
    Down,
    Two,
    Open,
    ToBar,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tail {
    Plain,
    Head(Head),
    Bar,
    Feathers,
    Hook,
    Loop,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cross {
    None,
    Slash,
    Upright,
    TwoUpright,
    Circle,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Arrow {
    shaft: Shaft,
    head: Head,
    tail: Tail,
    cross: Cross,
}

const PLAIN: Arrow = Arrow { shaft: Shaft::Single, head: Head::Barbs, tail: Tail::Plain, cross: Cross::None };

#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Right,
    Left,
    Up,
    Down,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl Way {
    fn place(self, p: Point) -> Point {
        let turn = |p: Point, angle: f64| {
            let (s, c) = angle.sin_cos();
            pt(p.x * c - p.y * s, p.x * s + p.y * c)
        };
        match self {
            Way::Right => p,
            Way::Left => pt(-p.x, p.y),
            Way::Up => turn(pt(p.x, -p.y), FRAC_PI_2),
            Way::Down => turn(p, -FRAC_PI_2),
            Way::NorthEast => turn(p, FRAC_PI_4),
            Way::NorthWest => turn(pt(-p.x, p.y), -FRAC_PI_4),
            Way::SouthEast => turn(p, -FRAC_PI_4),
            Way::SouthWest => turn(pt(-p.x, p.y), FRAC_PI_4),
        }
    }

    fn opposite(self) -> Way {
        match self {
            Way::Right => Way::Left,
            Way::Left => Way::Right,
            Way::Up => Way::Down,
            Way::Down => Way::Up,
            Way::NorthEast => Way::SouthWest,
            Way::SouthWest => Way::NorthEast,
            Way::NorthWest => Way::SouthEast,
            Way::SouthEast => Way::NorthWest,
        }
    }

    fn length(self) -> f64 {
        match self {
            Way::Right | Way::Left => 520.0,
            Way::Up | Way::Down => 720.0,
            _ => 640.0,
        }
    }
}

const BARB: f64 = 200.0;
const BARB_ANGLE: f64 = 0.70;
const GAP: f64 = 72.0;

pub fn draws(c: char) -> bool {
    ('\u{2190}'..='\u{21FF}').contains(&c)
}

struct Pen<'a> {
    d: &'a mut Draw,
    way: Way,
    centre: Point,
    offset: f64,
    scale: f64,
}

impl Pen<'_> {
    fn at(&self, p: Point) -> Point {
        self.centre + self.way.place(pt(p.x, p.y * self.scale + self.offset))
    }

    fn nib(&self) -> Nib {
        let w = self.d.weight.bar * 1.05;
        Nib::round(w)
    }

    fn line(&mut self, a: Point, b: Point) {
        let nib = self.nib();
        let (a, b) = (self.at(a), self.at(b));
        self.d.with(nib, Spine::from(a).line(b), (End::Round, End::Round));
    }

    fn polyline(&mut self, points: &[Point]) {
        let nib = self.nib();
        let placed: Vec<Point> = points.iter().map(|&p| self.at(p)).collect();
        self.d.polyline(nib, &placed, (End::Round, End::Round));
    }

    fn spine(&mut self, spine: Spine) {
        let nib = self.nib();
        let placed = spine.mapped(|p| self.at(p));
        self.d.with(nib, placed, (End::Round, End::Round));
    }

    fn outline(&mut self, corners: &[Point]) {
        let nib = self.nib();
        let placed: Vec<Point> = corners.iter().map(|&p| self.at(p)).collect();
        self.d.outline(nib, &placed);
    }
}

fn barbs(length: f64, angle: f64) -> Point {
    pt(-length * angle.cos(), length * angle.sin())
}

fn head(pen: &mut Pen, tip: f64, head: Head, shaft: Shaft) {
    let (length, angle) = match shaft {
        Shaft::Double => (BARB * 1.2, 0.84),
        Shaft::Triple => (BARB * 1.45, 0.88),
        _ => (BARB * pen.scale.max(0.8), BARB_ANGLE),
    };
    let b = barbs(length, angle);
    let t = pt(tip, 0.0);
    match head {
        Head::Barbs => pen.polyline(&[t + pt(b.x, b.y), t, t + pt(b.x, -b.y)]),
        Head::Up => pen.line(t + pt(b.x, b.y), t),
        Head::Down => pen.line(t + pt(b.x, -b.y), t),
        Head::Two => {
            pen.polyline(&[t + pt(b.x, b.y), t, t + pt(b.x, -b.y)]);
            let s = t - pt(110.0, 0.0);
            pen.polyline(&[s + pt(b.x, b.y), s, s + pt(b.x, -b.y)]);
        }
        Head::Open => {
            let o = barbs(170.0, 0.6);
            pen.outline(&[t, t + pt(o.x, -o.y), t + pt(o.x, o.y)]);
        }
        Head::ToBar => {
            let back = t - pt(pen.nib().width.at(0.0) * 0.5 + 20.0, 0.0);
            pen.polyline(&[back + pt(b.x, b.y), back, back + pt(b.x, -b.y)]);
            pen.line(t + pt(0.0, -170.0), t + pt(0.0, 170.0));
        }
    }
}

fn shortened(head: Head, shaft: Shaft) -> f64 {
    match (head, shaft) {
        (Head::Open, _) => 140.0,
        (Head::ToBar, _) => 60.0,
        (_, Shaft::Double) => GAP / 0.84f64.tan() + 6.0,
        _ => 0.0,
    }
}

fn arrow(d: &mut Draw, a: Arrow, way: Way, offset: f64, scale: f64) {
    let centre = pt(d.middle(), CENTRE);
    let mut pen = Pen { d, way, centre, offset, scale };
    let half = way.length() / 2.0 * if scale < 1.0 { 0.92 } else { 1.0 };
    let tip = half;
    let tail = -half;
    let front = tip - shortened(a.head, a.shaft);
    let back = match a.tail {
        Tail::Head(h) => tail + shortened(h, a.shaft),
        _ => tail,
    };
    shaft(&mut pen, a.shaft, back, front, a.tail, a.cross);
    head(&mut pen, tip, a.head, a.shaft);
    if let Tail::Head(h) = a.tail {
        pen.way = way.opposite();
        head(&mut pen, tip, h, a.shaft);
        pen.way = way;
    }
    match a.tail {
        Tail::Bar => pen.line(pt(tail, -170.0), pt(tail, 170.0)),
        Tail::Feathers => {
            let b = barbs(170.0, BARB_ANGLE);
            pen.polyline(&[pt(tail, b.y), pt(tail - b.x, 0.0), pt(tail, -b.y)]);
        }
        _ => {}
    }
    cross(&mut pen, a.cross, a.shaft);
}

fn shaft(pen: &mut Pen, shaft: Shaft, back: f64, front: f64, tail: Tail, cross: Cross) {
    match shaft {
        Shaft::Single => match (tail, cross) {
            (Tail::Hook, _) => {
                let r = 85.0;
                let x = back + r;
                pen.spine(Spine::from(pt(x + 20.0, 2.0 * r)).line(pt(x, 2.0 * r)).round(pt(back, 2.0 * r), pt(back, r), CIRCLE).round(pt(back, 0.0), pt(x, 0.0), CIRCLE).line(pt(front, 0.0)));
            }
            (Tail::Loop, _) => {
                pen.spine(Spine::from(pt(back, 0.0)).line(pt(back + 110.0, 0.0)).curve(pt(back + 230.0, 0.0), pt(back + 240.0, 200.0), pt(back + 150.0, 200.0)).curve(pt(back + 60.0, 200.0), pt(back + 70.0, 0.0), pt(back + 190.0, 0.0)).line(pt(front, 0.0)));
            }
            (_, Cross::Circle) => {
                pen.line(pt(back, 0.0), pt(-80.0, 0.0));
                pen.line(pt(80.0, 0.0), pt(front, 0.0));
            }
            _ => pen.line(pt(back, 0.0), pt(front, 0.0)),
        },
        Shaft::Double => {
            pen.line(pt(back, GAP), pt(front, GAP));
            pen.line(pt(back, -GAP), pt(front, -GAP));
        }
        Shaft::Triple => {
            let outer = 110.0 / 0.88f64.tan() + 6.0;
            pen.line(pt(back, 0.0), pt(front, 0.0));
            pen.line(pt(back, 110.0), pt(front - outer, 110.0));
            pen.line(pt(back, -110.0), pt(front - outer, -110.0));
        }
        Shaft::Dashed => {
            let pieces = 3;
            let step = (front - back) / pieces as f64;
            for i in 0..pieces {
                let a = back + step * i as f64;
                pen.line(pt(a, 0.0), pt(a + step * 0.55, 0.0));
            }
            pen.line(pt(front - step * 0.3, 0.0), pt(front, 0.0));
        }
        Shaft::Wave => {
            let run = front - 110.0 - back;
            let quarter = run / 6.0;
            let mut spine = Spine::from(pt(back, 0.0));
            for i in 0..3 {
                let x = back + quarter * 2.0 * i as f64;
                let up = if i % 2 == 0 { 1.0 } else { -1.0 };
                spine = spine.curve(pt(x + quarter * 0.5, 75.0 * up), pt(x + quarter * 1.5, 75.0 * up), pt(x + quarter * 2.0, 0.0));
            }
            pen.spine(spine.line(pt(front, 0.0)));
        }
        Shaft::Squiggle => {
            let run = front - 110.0 - back;
            let step = run / 5.0;
            let mut points = vec![pt(back, 0.0)];
            for i in 1..5 {
                points.push(pt(back + step * i as f64, if i % 2 == 1 { 75.0 } else { -75.0 }));
            }
            points.push(pt(back + run, 0.0));
            points.push(pt(front, 0.0));
            pen.polyline(&points);
        }
    }
}

fn cross(pen: &mut Pen, cross: Cross, shaft: Shaft) {
    let reach = if shaft == Shaft::Double { 190.0 } else { 140.0 };
    match cross {
        Cross::None => {}
        Cross::Slash => pen.line(pt(-60.0, -reach), pt(60.0, reach)),
        Cross::Upright => pen.line(pt(0.0, -reach), pt(0.0, reach)),
        Cross::TwoUpright => {
            pen.line(pt(-40.0, -reach), pt(-40.0, reach));
            pen.line(pt(40.0, -reach), pt(40.0, reach));
        }
        Cross::Circle => {
            let nib = pen.nib();
            let centre = pen.at(pt(0.0, 0.0));
            pen.d.circle(nib, centre, 80.0);
        }
    }
}

fn path(d: &mut Draw, points: &[Point]) {
    let nib = Nib::round(d.weight.bar * 1.05);
    d.polyline(nib.clone(), points, (End::Round, End::Round));
    let n = points.len();
    tip(d, points[n - 1], (points[n - 1] - points[n - 2]).unit());
}

fn tip(d: &mut Draw, at: Point, toward: Point) {
    let nib = Nib::round(d.weight.bar * 1.05);
    let back = toward * (-BARB * BARB_ANGLE.cos());
    let side = toward.left() * (BARB * BARB_ANGLE.sin());
    d.polyline(nib, &[at + back + side, at, at + back - side], (End::Round, End::Round));
}

fn arc(d: &mut Draw, centre: Point, r: f64, from: f64, to: f64) -> Point {
    let nib = Nib::round(d.weight.bar * 1.05);
    let pieces = ((to - from).abs() / FRAC_PI_2).ceil() as usize;
    let step = (to - from) / pieces as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let on = |a: f64| centre + Point::at_angle(a) * r;
    let along = |a: f64| Point::at_angle(a).left() * (r * k);
    let mut spine = Spine::from(on(from));
    for i in 0..pieces {
        let (a, b) = (from + step * i as f64, from + step * (i + 1) as f64);
        spine = spine.curve(on(a) + along(a), on(b) - along(b), on(b));
    }
    d.with(nib, spine, (End::Round, End::Round));
    Point::at_angle(to).left() * step.signum()
}

fn white(d: &mut Draw, way: Way, heads: u32, both: bool, base: Option<Base>) {
    let centre = pt(d.middle(), CENTRE);
    let nib = Nib::round(d.weight.bar * 0.9);
    let length = way.length() - if base.is_some() { 170.0 } else { 0.0 };
    let shift = if base.is_some() { 85.0 } else { 0.0 };
    let (half, shank, wide, head) = (length / 2.0, 85.0, 225.0, 230.0);
    let stack = 120.0;
    let mut outline = if both {
        vec![pt(-half, 0.0), pt(-half + head, -wide), pt(-half + head, -shank)]
    } else {
        vec![pt(-half, -shank)]
    };
    let last = half;
    let first = last - stack * (heads - 1) as f64;
    outline.extend([pt(first - head, -shank), pt(first - head, -wide)]);
    if heads == 2 {
        let notch = wide * (1.0 - stack / head);
        outline.extend([pt(last - head, -notch), pt(last - head, -wide)]);
    }
    outline.push(pt(last, 0.0));
    if heads == 2 {
        let notch = wide * (1.0 - stack / head);
        outline.extend([pt(last - head, wide), pt(last - head, notch)]);
    }
    outline.extend([pt(first - head, wide), pt(first - head, shank)]);
    if both {
        outline.extend([pt(-half + head, shank), pt(-half + head, wide)]);
    } else {
        outline.push(pt(-half, shank));
    }
    let placed: Vec<Point> = outline.iter().map(|&p| centre + way.place(p + pt(shift, 0.0))).collect();
    d.outline(nib.clone(), &placed);
    if let Some(base) = base {
        let at = |p: Point| centre + way.place(p);
        let foot = -half + shift - 30.0;
        match base {
            Base::Bar => {
                let (a, b) = (at(pt(foot - 20.0, -wide)), at(pt(foot - 20.0, wide)));
                d.with(nib.clone(), Spine::from(a).line(b), (End::Round, End::Round));
            }
            Base::Wall => {
                let (a, b) = (at(pt(foot + 10.0, -wide - 40.0)), at(pt(foot + 10.0, wide + 40.0)));
                d.with(Nib::round(d.weight.stem * 1.2), Spine::from(a).line(b), (End::Square, End::Square));
            }
            Base::Pedestal(inside) => {
                let box_corners = [pt(foot - 140.0, -shank - 50.0), pt(foot + 25.0, -shank - 50.0), pt(foot + 25.0, shank + 50.0), pt(foot - 140.0, shank + 50.0)];
                let placed: Vec<Point> = box_corners.iter().map(|&p| at(p)).collect();
                d.outline(nib.clone(), &placed);
                let middle = foot - 57.0;
                match inside {
                    Inside::Empty => {}
                    Inside::Across => {
                        let (a, b) = (at(pt(middle, -shank - 50.0)), at(pt(middle, shank + 50.0)));
                        d.with(nib.clone(), Spine::from(a).line(b), (End::Round, End::Round));
                    }
                    Inside::Along => {
                        let (a, b) = (at(pt(foot - 140.0, 0.0)), at(pt(foot + 25.0, 0.0)));
                        d.with(nib.clone(), Spine::from(a).line(b), (End::Round, End::Round));
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Base {
    Bar,
    Wall,
    Pedestal(Inside),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Inside {
    Empty,
    Across,
    Along,
}

fn with(shaft: Shaft, head: Head, tail: Tail, cross: Cross) -> Arrow {
    Arrow { shaft, head, tail, cross }
}

fn one(d: &mut Draw, a: Arrow, way: Way) {
    arrow(d, a, way, 0.0, 1.0);
}

fn pair(d: &mut Draw, first: (Arrow, Way), second: (Arrow, Way)) {
    let side = |w: Way, offset: f64| if matches!(w, Way::Up | Way::Down) { -offset } else { offset };
    arrow(d, first.0, first.1, side(first.1, 140.0), 0.72);
    arrow(d, second.0, second.1, side(second.1, -140.0), 0.72);
}

pub fn draw(c: char, d: &mut Draw) {
    use Way::*;
    let both = |h: Head| with(Shaft::Single, h, Tail::Head(h), Cross::None);
    let barbs_with = |shaft: Shaft, cross: Cross| with(shaft, Head::Barbs, Tail::Plain, cross);
    match c {
        '←' => one(d, PLAIN, Left),
        '↑' => one(d, PLAIN, Up),
        '→' => one(d, PLAIN, Right),
        '↓' => one(d, PLAIN, Down),
        '↔' => one(d, both(Head::Barbs), Right),
        '↕' => one(d, both(Head::Barbs), Up),
        '↖' => one(d, PLAIN, NorthWest),
        '↗' => one(d, PLAIN, NorthEast),
        '↘' => one(d, PLAIN, SouthEast),
        '↙' => one(d, PLAIN, SouthWest),
        '↚' => one(d, barbs_with(Shaft::Single, Cross::Slash), Left),
        '↛' => one(d, barbs_with(Shaft::Single, Cross::Slash), Right),
        '↜' => one(d, barbs_with(Shaft::Wave, Cross::None), Left),
        '↝' => one(d, barbs_with(Shaft::Wave, Cross::None), Right),
        '↞' => one(d, with(Shaft::Single, Head::Two, Tail::Plain, Cross::None), Left),
        '↟' => one(d, with(Shaft::Single, Head::Two, Tail::Plain, Cross::None), Up),
        '↠' => one(d, with(Shaft::Single, Head::Two, Tail::Plain, Cross::None), Right),
        '↡' => one(d, with(Shaft::Single, Head::Two, Tail::Plain, Cross::None), Down),
        '↢' => one(d, with(Shaft::Single, Head::Barbs, Tail::Feathers, Cross::None), Left),
        '↣' => one(d, with(Shaft::Single, Head::Barbs, Tail::Feathers, Cross::None), Right),
        '↤' => one(d, with(Shaft::Single, Head::Barbs, Tail::Bar, Cross::None), Left),
        '↥' => one(d, with(Shaft::Single, Head::Barbs, Tail::Bar, Cross::None), Up),
        '↦' => one(d, with(Shaft::Single, Head::Barbs, Tail::Bar, Cross::None), Right),
        '↧' => one(d, with(Shaft::Single, Head::Barbs, Tail::Bar, Cross::None), Down),
        '↨' => {
            arrow(d, both(Head::Barbs), Up, 0.0, 0.9);
            let nib = Nib::round(d.weight.bar * 1.05);
            let y = CENTRE - Up.length() / 2.0 * 0.92 - 50.0;
            d.with(nib, Spine::from(pt(110.0, y)).line(pt(490.0, y)), (End::Round, End::Round));
        }
        '↩' => one(d, with(Shaft::Single, Head::Barbs, Tail::Hook, Cross::None), Left),
        '↪' => one(d, with(Shaft::Single, Head::Barbs, Tail::Hook, Cross::None), Right),
        '↫' => one(d, with(Shaft::Single, Head::Barbs, Tail::Loop, Cross::None), Left),
        '↬' => one(d, with(Shaft::Single, Head::Barbs, Tail::Loop, Cross::None), Right),
        '↭' => one(d, with(Shaft::Wave, Head::Barbs, Tail::Head(Head::Barbs), Cross::None), Right),
        '↮' => one(d, with(Shaft::Single, Head::Barbs, Tail::Head(Head::Barbs), Cross::Slash), Right),
        '↯' => path(d, &[pt(390.0, 720.0), pt(200.0, 380.0), pt(410.0, 380.0), pt(240.0, -10.0)]),
        '↰' => path(d, &[pt(470.0, -20.0), pt(470.0, 510.0), pt(100.0, 510.0)]),
        '↱' => path(d, &[pt(130.0, -20.0), pt(130.0, 510.0), pt(500.0, 510.0)]),
        '↲' => path(d, &[pt(470.0, 690.0), pt(470.0, 150.0), pt(100.0, 150.0)]),
        '↳' => path(d, &[pt(130.0, 690.0), pt(130.0, 150.0), pt(500.0, 150.0)]),
        '↴' => path(d, &[pt(80.0, 560.0), pt(440.0, 560.0), pt(440.0, 60.0)]),
        '↵' => path(d, &[pt(470.0, 600.0), pt(470.0, 250.0), pt(110.0, 250.0)]),
        '↶' | '↷' => {
            let from = d.mark();
            let toward = arc(d, pt(300.0, 280.0), 190.0, 0.0, PI);
            tip(d, pt(110.0, 280.0), toward);
            if c == '↷' {
                d.mirrored(from);
            }
        }
        '↸' => {
            one(d, PLAIN, NorthWest);
            let nib = Nib::round(d.weight.bar * 1.05);
            d.with(nib, Spine::from(pt(60.0, 720.0)).line(pt(540.0, 720.0)), (End::Round, End::Round));
        }
        '↹' => pair(d, (with(Shaft::Single, Head::ToBar, Tail::Plain, Cross::None), Left), (with(Shaft::Single, Head::ToBar, Tail::Plain, Cross::None), Right)),
        '↺' | '↻' => {
            let from = d.mark();
            let centre = pt(300.0, CENTRE);
            let (start, end) = (PI * 0.62, PI * 0.62 + PI * 1.68);
            let toward = arc(d, centre, 220.0, start, end);
            tip(d, centre + Point::at_angle(end) * 220.0, toward);
            if c == '↻' {
                d.mirrored(from);
            }
        }
        '↼' => one(d, with(Shaft::Single, Head::Up, Tail::Plain, Cross::None), Left),
        '↽' => one(d, with(Shaft::Single, Head::Down, Tail::Plain, Cross::None), Left),
        '↾' => one(d, with(Shaft::Single, Head::Up, Tail::Plain, Cross::None), Up),
        '↿' => one(d, with(Shaft::Single, Head::Down, Tail::Plain, Cross::None), Up),
        '⇀' => one(d, with(Shaft::Single, Head::Up, Tail::Plain, Cross::None), Right),
        '⇁' => one(d, with(Shaft::Single, Head::Down, Tail::Plain, Cross::None), Right),
        '⇂' => one(d, with(Shaft::Single, Head::Up, Tail::Plain, Cross::None), Down),
        '⇃' => one(d, with(Shaft::Single, Head::Down, Tail::Plain, Cross::None), Down),
        '⇄' => pair(d, (PLAIN, Right), (PLAIN, Left)),
        '⇅' => pair(d, (PLAIN, Up), (PLAIN, Down)),
        '⇆' => pair(d, (PLAIN, Left), (PLAIN, Right)),
        '⇇' => pair(d, (PLAIN, Left), (PLAIN, Left)),
        '⇈' => pair(d, (PLAIN, Up), (PLAIN, Up)),
        '⇉' => pair(d, (PLAIN, Right), (PLAIN, Right)),
        '⇊' => pair(d, (PLAIN, Down), (PLAIN, Down)),
        '⇋' => pair(d, (with(Shaft::Single, Head::Up, Tail::Plain, Cross::None), Left), (with(Shaft::Single, Head::Down, Tail::Plain, Cross::None), Right)),
        '⇌' => pair(d, (with(Shaft::Single, Head::Up, Tail::Plain, Cross::None), Right), (with(Shaft::Single, Head::Down, Tail::Plain, Cross::None), Left)),
        '⇍' => one(d, barbs_with(Shaft::Double, Cross::Slash), Left),
        '⇎' => one(d, with(Shaft::Double, Head::Barbs, Tail::Head(Head::Barbs), Cross::Slash), Right),
        '⇏' => one(d, barbs_with(Shaft::Double, Cross::Slash), Right),
        '⇐' => one(d, barbs_with(Shaft::Double, Cross::None), Left),
        '⇑' => one(d, barbs_with(Shaft::Double, Cross::None), Up),
        '⇒' => one(d, barbs_with(Shaft::Double, Cross::None), Right),
        '⇓' => one(d, barbs_with(Shaft::Double, Cross::None), Down),
        '⇔' => one(d, with(Shaft::Double, Head::Barbs, Tail::Head(Head::Barbs), Cross::None), Right),
        '⇕' => one(d, with(Shaft::Double, Head::Barbs, Tail::Head(Head::Barbs), Cross::None), Up),
        '⇖' => one(d, barbs_with(Shaft::Double, Cross::None), NorthWest),
        '⇗' => one(d, barbs_with(Shaft::Double, Cross::None), NorthEast),
        '⇘' => one(d, barbs_with(Shaft::Double, Cross::None), SouthEast),
        '⇙' => one(d, barbs_with(Shaft::Double, Cross::None), SouthWest),
        '⇚' => one(d, barbs_with(Shaft::Triple, Cross::None), Left),
        '⇛' => one(d, barbs_with(Shaft::Triple, Cross::None), Right),
        '⇜' => one(d, barbs_with(Shaft::Squiggle, Cross::None), Left),
        '⇝' => one(d, barbs_with(Shaft::Squiggle, Cross::None), Right),
        '⇞' => one(d, barbs_with(Shaft::Single, Cross::TwoUpright), Up),
        '⇟' => one(d, barbs_with(Shaft::Single, Cross::TwoUpright), Down),
        '⇠' => one(d, barbs_with(Shaft::Dashed, Cross::None), Left),
        '⇡' => one(d, barbs_with(Shaft::Dashed, Cross::None), Up),
        '⇢' => one(d, barbs_with(Shaft::Dashed, Cross::None), Right),
        '⇣' => one(d, barbs_with(Shaft::Dashed, Cross::None), Down),
        '⇤' => one(d, with(Shaft::Single, Head::ToBar, Tail::Plain, Cross::None), Left),
        '⇥' => one(d, with(Shaft::Single, Head::ToBar, Tail::Plain, Cross::None), Right),
        '⇦' => white(d, Left, 1, false, None),
        '⇧' => white(d, Up, 1, false, None),
        '⇨' => white(d, Right, 1, false, None),
        '⇩' => white(d, Down, 1, false, None),
        '⇪' => white(d, Up, 1, false, Some(Base::Bar)),
        '⇫' => white(d, Up, 1, false, Some(Base::Pedestal(Inside::Empty))),
        '⇬' => white(d, Up, 1, false, Some(Base::Pedestal(Inside::Across))),
        '⇭' => white(d, Up, 1, false, Some(Base::Pedestal(Inside::Along))),
        '⇮' => white(d, Up, 2, false, None),
        '⇯' => white(d, Up, 2, false, Some(Base::Pedestal(Inside::Empty))),
        '⇰' => white(d, Right, 1, false, Some(Base::Wall)),
        '⇱' | '⇲' => {
            let from = d.mark();
            let nib = Nib::round(d.weight.bar * 1.05);
            d.polyline(nib, &[pt(60.0, 380.0), pt(60.0, 720.0), pt(400.0, 720.0)], (End::Round, End::Round));
            path(d, &[pt(530.0, -40.0), pt(170.0, 610.0)]);
            if c == '⇲' {
                d.turned_about(from, pt(300.0, 340.0));
            }
        }
        '⇳' => white(d, Up, 1, true, None),
        '⇴' => one(d, barbs_with(Shaft::Single, Cross::Circle), Right),
        '⇵' => pair(d, (PLAIN, Down), (PLAIN, Up)),
        '⇶' => {
            arrow(d, PLAIN, Right, 210.0, 0.6);
            arrow(d, PLAIN, Right, 0.0, 0.6);
            arrow(d, PLAIN, Right, -210.0, 0.6);
        }
        '⇷' => one(d, barbs_with(Shaft::Single, Cross::Upright), Left),
        '⇸' => one(d, barbs_with(Shaft::Single, Cross::Upright), Right),
        '⇹' => one(d, with(Shaft::Single, Head::Barbs, Tail::Head(Head::Barbs), Cross::Upright), Right),
        '⇺' => one(d, barbs_with(Shaft::Single, Cross::TwoUpright), Left),
        '⇻' => one(d, barbs_with(Shaft::Single, Cross::TwoUpright), Right),
        '⇼' => one(d, with(Shaft::Single, Head::Barbs, Tail::Head(Head::Barbs), Cross::TwoUpright), Right),
        '⇽' => one(d, with(Shaft::Single, Head::Open, Tail::Plain, Cross::None), Left),
        '⇾' => one(d, with(Shaft::Single, Head::Open, Tail::Plain, Cross::None), Right),
        '⇿' => one(d, with(Shaft::Single, Head::Open, Tail::Head(Head::Open), Cross::None), Right),
        _ => panic!("{c:?} is not an arrow"),
    }
}
