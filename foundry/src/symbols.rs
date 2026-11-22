use std::f64::consts::{FRAC_PI_2, PI};

use crate::boxes::CENTRE;
use crate::draw::Draw;
use crate::geometry::{pt, Point};
use crate::pen::{Ease, End, Nib, Profile, Spine};

pub const FOLDER: char = '\u{1F4C1}';

pub const SYMBOLS: &str = "■□▪▫▲△▴▵▶▷▸▹►▻▼▽▾▿◀◁◂◃◄◅◆◇○●◦✓✔✕✗✘⚠⟦⟧\u{1F4C1}";

pub fn draws(c: char) -> bool {
    SYMBOLS.contains(c)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ink {
    Solid,
    Open,
}

fn soft(d: &Draw) -> Nib {
    Nib::round(d.weight.bar * 0.55)
}

fn line(d: &Draw) -> Nib {
    Nib::round(d.weight.bar * 0.95)
}

fn polygon(d: &mut Draw, ink: Ink, corners: &[Point]) {
    match ink {
        Ink::Solid => {
            let nib = soft(d);
            d.shape(nib, corners);
        }
        Ink::Open => {
            let nib = line(d);
            d.outline(nib, corners);
        }
    }
}

fn square(d: &mut Draw, ink: Ink, half: f64) {
    let (x, y) = (d.middle(), CENTRE);
    polygon(d, ink, &[pt(x - half, y - half), pt(x + half, y - half), pt(x + half, y + half), pt(x - half, y + half)]);
}

fn triangle(d: &mut Draw, ink: Ink, half: f64, length: f64, turn: f64) {
    let centre = pt(d.middle(), CENTRE);
    let point = |p: Point| {
        let (s, c) = turn.sin_cos();
        centre + pt(p.x * c - p.y * s, p.x * s + p.y * c)
    };
    let corners = [point(pt(-half, -length / 3.0)), point(pt(half, -length / 3.0)), point(pt(0.0, length * 2.0 / 3.0))];
    polygon(d, ink, &corners);
}

fn diamond(d: &mut Draw, ink: Ink) {
    let (x, y) = (d.middle(), CENTRE);
    polygon(d, ink, &[pt(x, y - 270.0), pt(x + 230.0, y), pt(x, y + 270.0), pt(x - 230.0, y)]);
}

fn check(d: &mut Draw, heavy: f64) {
    let nib = Nib::round(d.weight.bar * heavy).pressed(Profile::constant(0.8).to(0.35, 1.15, Ease::Smooth).to(1.0, 0.85, Ease::Smooth));
    d.with(nib, Spine::from(pt(90.0, 330.0)).line(pt(235.0, 120.0)).curve(pt(320.0, 300.0), pt(410.0, 470.0), pt(520.0, 640.0)), (End::Round, End::Round));
}

fn cross(d: &mut Draw, heavy: f64, ballot: bool) {
    let nib = Nib::round(d.weight.bar * heavy);
    let (x, y) = (d.middle(), CENTRE);
    let r = 200.0;
    if ballot {
        let pressed = nib.clone().pressed(Profile::constant(0.8).to(0.5, 1.1, Ease::Smooth).to(1.0, 0.8, Ease::Smooth));
        d.with(pressed.clone(), Spine::from(pt(x - r, y - r - 20.0)).curve(pt(x - 60.0, y - 40.0), pt(x + 60.0, y + 60.0), pt(x + r, y + r + 20.0)), (End::Round, End::Round));
        d.with(pressed, Spine::from(pt(x - r + 10.0, y + r)).curve(pt(x - 40.0, y + 40.0), pt(x + 40.0, y - 60.0), pt(x + r - 10.0, y - r - 30.0)), (End::Round, End::Round));
        return;
    }
    d.with(nib.clone(), Spine::from(pt(x - r, y - r)).line(pt(x + r, y + r)), (End::Round, End::Round));
    d.with(nib, Spine::from(pt(x - r, y + r)).line(pt(x + r, y - r)), (End::Round, End::Round));
}

fn warning(d: &mut Draw) {
    let nib = line(d);
    let x = d.middle();
    let corners = [pt(x - 270.0, -10.0), pt(x + 270.0, -10.0), pt(x, 700.0)];
    d.outline(nib, &corners);
    let stem = Nib::round(d.weight.stem * 0.95).pressed(Profile::constant(1.0).to(1.0, 0.75, Ease::Smooth));
    d.with(stem, Spine::from(pt(x, 480.0)).line(pt(x, 230.0)), (End::Round, End::Round));
    d.disc(x, 105.0, d.weight.stem * 1.2);
}

fn white_bracket(d: &mut Draw, right: bool) {
    let from = d.mark();
    let nib = Nib::round(d.weight.bar * 0.85);
    let (top, bottom) = (770.0, -160.0);
    for x in [190.0, 300.0] {
        d.with(nib.clone(), Spine::from(pt(x, bottom)).line(pt(x, top)), (End::Cut(0.0), End::Cut(0.0)));
    }
    for y in [top, bottom] {
        d.with(nib.clone(), Spine::from(pt(190.0, y)).line(pt(460.0, y)), (End::Cut(FRAC_PI_2), End::Cut(FRAC_PI_2)));
    }
    if right {
        d.mirrored(from);
    }
}

fn folder(d: &mut Draw) {
    let w = d.width;
    let (left, right, bottom, top) = (w * 0.08, w * 0.92, 20.0, 560.0);
    let tab = left + (right - left) * 0.42;
    let r = 36.0;
    let corners = [
        pt(left, bottom + r),
        pt(left + r, bottom),
        pt(right - r, bottom),
        pt(right, bottom + r),
        pt(right, top - r),
        pt(right - r, top),
        pt(tab + 45.0, top),
        pt(tab - 15.0, top + 80.0),
        pt(left + r, top + 80.0),
        pt(left, top + 80.0 - r),
    ];
    let nib = soft(d);
    d.shape(nib, &corners);
}

pub fn draw(c: char, d: &mut Draw) {
    let big = (235.0, 470.0);
    let small = (130.0, 260.0);
    let pointer = (165.0, 470.0);
    let (up, right, down, left) = (0.0, -FRAC_PI_2, PI, FRAC_PI_2);
    match c {
        '■' => square(d, Ink::Solid, 215.0),
        '□' => square(d, Ink::Open, 215.0),
        '▪' => square(d, Ink::Solid, 120.0),
        '▫' => square(d, Ink::Open, 120.0),
        '▲' => triangle(d, Ink::Solid, big.0, big.1, up),
        '△' => triangle(d, Ink::Open, big.0, big.1, up),
        '▴' => triangle(d, Ink::Solid, small.0, small.1, up),
        '▵' => triangle(d, Ink::Open, small.0, small.1, up),
        '▶' => triangle(d, Ink::Solid, big.0, big.1, right),
        '▷' => triangle(d, Ink::Open, big.0, big.1, right),
        '▸' => triangle(d, Ink::Solid, small.0, small.1, right),
        '▹' => triangle(d, Ink::Open, small.0, small.1, right),
        '►' => triangle(d, Ink::Solid, pointer.0, pointer.1, right),
        '▻' => triangle(d, Ink::Open, pointer.0, pointer.1, right),
        '▼' => triangle(d, Ink::Solid, big.0, big.1, down),
        '▽' => triangle(d, Ink::Open, big.0, big.1, down),
        '▾' => triangle(d, Ink::Solid, small.0, small.1, down),
        '▿' => triangle(d, Ink::Open, small.0, small.1, down),
        '◀' => triangle(d, Ink::Solid, big.0, big.1, left),
        '◁' => triangle(d, Ink::Open, big.0, big.1, left),
        '◂' => triangle(d, Ink::Solid, small.0, small.1, left),
        '◃' => triangle(d, Ink::Open, small.0, small.1, left),
        '◄' => triangle(d, Ink::Solid, pointer.0, pointer.1, left),
        '◅' => triangle(d, Ink::Open, pointer.0, pointer.1, left),
        '◆' => diamond(d, Ink::Solid),
        '◇' => diamond(d, Ink::Open),
        '○' => {
            let nib = line(d);
            let centre = pt(d.middle(), CENTRE);
            d.circle(nib, centre, 225.0);
        }
        '●' => {
            let x = d.middle();
            d.disc(x, CENTRE, 470.0);
        }
        '◦' => {
            let nib = line(d);
            let centre = pt(d.middle(), CENTRE);
            d.circle(nib, centre, 95.0);
        }
        '✓' => check(d, 1.0),
        '✔' => check(d, 1.7),
        '✕' => cross(d, 1.0, false),
        '✗' => cross(d, 1.0, true),
        '✘' => cross(d, 1.7, true),
        '⚠' => warning(d),
        '⟦' => white_bracket(d, false),
        '⟧' => white_bracket(d, true),
        FOLDER => folder(d),
        _ => panic!("{c:?} is not one of pll's symbols"),
    }
}
