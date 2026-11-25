use std::f64::consts::{FRAC_PI_2, PI};

use crate::{arrows, boxes, coverage, marks, symbols};
use crate::draw::{Draw, Proportions, Weight, CUT_ACROSS, CUT_DOWN};
use crate::font::{Glyph, Metrics, Style};
use crate::geometry::{pt, Point};
use crate::is;
use crate::pen::{Ease, End, Nib, Profile, Spine};

pub const FAMILY: &str = "pll";

const ADVANCE: f64 = 600.0;
const MIDDLE: f64 = ADVANCE / 2.0;
const X: f64 = 530.0;
const CAP: f64 = 700.0;
const ASCENT: f64 = 740.0;
const DESCENT: f64 = -210.0;
const OVER: f64 = 10.0;
const FULL: f64 = 0.6;
const LEFT: f64 = 131.0;
const RIGHT: f64 = ADVANCE - LEFT;
const SLANT: f64 = 0.176;
const FENCE_CENTRE: f64 = (ASCENT + DESCENT) / 2.0;
const ASTERISK_ARM: f64 = 175.0;
const POINT: f64 = 140.0;

pub const METRICS: Metrics = Metrics { units_per_em: 1000, ascender: 900, descender: -240, line_gap: 0, x_height: X as i16, cap_height: CAP as i16, stroke: 70 };

const REGULAR: Weight = Weight { stem: 82.0, bar: 70.0 };
const BOLD: Weight = Weight { stem: 124.0, bar: 104.0 };

pub const STYLES: [(Style, Weight); 4] = [
    (Style { family: FAMILY, style: "Regular", file: "pll", weight: 400, bold: false, slant: 0.0, monospace: true }, REGULAR),
    (Style { family: FAMILY, style: "Bold", file: "pll-Bold", weight: 700, bold: true, slant: 0.0, monospace: true }, BOLD),
    (Style { family: FAMILY, style: "Oblique", file: "pll-Oblique", weight: 400, bold: false, slant: SLANT, monospace: true }, REGULAR),
    (Style { family: FAMILY, style: "Bold Oblique", file: "pll-BoldOblique", weight: 700, bold: true, slant: SLANT, monospace: true }, BOLD),
];

pub const PROPORTIONS: Proportions = Proportions { x: X, cap: CAP, ascent: ASCENT, descent: DESCENT, over: OVER, full: FULL, regular: REGULAR.stem };

fn tailed_stem(d: &mut Draw, stem: f64, top: f64) {
    let bo = d.base_over();
    d.add(Spine::from(pt(stem, top)).line(pt(stem, 200.0)).round(pt(stem, bo), pt(stem + 140.0, bo), FULL).line(pt(485.0, bo)), (CUT_DOWN, CUT_ACROSS));
    d.bar(125.0, stem, top - d.h);
}

fn arch(d: &mut Draw, nib: Nib, left: f64, right: f64, spring: f64) {
    let top = d.x_over();
    let middle = (left + right) / 2.0;
    let spine = Spine::from(pt(left, spring))
        .curve(pt(left, spring + (top - spring) * 0.55), pt(left + (middle - left) * 0.35, top), pt(middle, top))
        .round(pt(right, top), pt(right, spring - 40.0), FULL)
        .line(pt(right, 0.0));
    d.with(nib, spine, (End::Round, CUT_DOWN));
}

fn bowl_right(d: &mut Draw, stem: f64) {
    let (top, bottom) = (d.x_over(), d.base_over());
    let spine = Spine::from(pt(stem, 400.0))
        .curve(pt(stem + 39.0, 470.0), pt(stem + 99.0, top), pt(310.0, top))
        .round(pt(484.0, top), pt(484.0, X / 2.0), FULL)
        .round(pt(484.0, bottom), pt(310.0, bottom), FULL)
        .curve(pt(stem + 99.0, bottom), pt(stem + 39.0, 50.0), pt(stem, 120.0));
    let nib = d.pressed(Profile::constant(0.65).to(0.25, 1.0, Ease::Smooth).to(0.75, 1.0, Ease::Linear).to(1.0, 0.65, Ease::Smooth));
    d.with(nib, spine, (End::Round, End::Round));
}

fn point(d: &mut Draw, edge: f64) {
    let side = POINT * d.heft().sqrt();
    let y = if edge > 0.0 { edge - side / 2.0 } else { side / 2.0 };
    d.dot(MIDDLE, y, side / d.heft());
}

fn comma(d: &mut Draw, x: f64, y: f64) {
    let nib = Nib::round(d.nib.width.at(0.0) * 1.35).pressed(Profile::constant(1.0).to(1.0, 0.42, Ease::Smooth));
    d.with(nib, Spine::from(pt(x, y)).curve(pt(x, y - 65.0), pt(x - 30.0, y - 145.0), pt(x - 75.0, y - 215.0)), (End::Round, End::Round));
}

fn capital_s(d: &Draw) -> Spine {
    let (top, bottom) = (d.cap_over(), d.base_over());
    Spine::from(pt(478.0, 595.0))
        .curve(pt(445.0, 650.0), pt(385.0, top), pt(300.0, top))
        .curve(pt(185.0, top), pt(122.0, 615.0), pt(122.0, 520.0))
        .curve(pt(122.0, 410.0), pt(205.0, 380.0), pt(300.0, 360.0))
        .curve(pt(420.0, 335.0), pt(485.0, 300.0), pt(485.0, 195.0))
        .curve(pt(485.0, 90.0), pt(400.0, bottom), pt(300.0, bottom))
        .curve(pt(200.0, bottom), pt(140.0, 50.0), pt(112.0, 110.0))
}

pub fn draw(c: char, d: &mut Draw) {
    if let Some((base, accent)) = marks::accented(c) {
        draw(base, d);
        let (y, tall) = marks::over(d, base);
        marks::accent(d, accent, anchor(base), y, tall);
        return;
    }
    if boxes::draws(c) {
        return boxes::draw(c, d);
    }
    if arrows::draws(c) {
        return arrows::draw(c, d);
    }
    if symbols::draws(c) {
        return symbols::draw(c, d);
    }
    let (b, bo, xt, xo, ct, co) = (d.base(), d.base_over(), d.x_top(), d.x_over(), d.cap_top(), d.cap_over());
    match c {
        ' ' => {}
        'a' => {
            d.add(
                Spine::from(pt(462.0, 0.0)).line(pt(462.0, 340.0)).curve(pt(462.0, 455.0), pt(400.0, xo), pt(295.0, xo)).curve(pt(215.0, xo), pt(160.0, 485.0), pt(132.0, 440.0)),
                (CUT_DOWN, CUT_ACROSS),
            );
            let nib = d.pressed(Profile::constant(1.0).to(0.75, 1.0, Ease::Linear).to(1.0, 0.62, Ease::Smooth));
            d.with(
                nib,
                Spine::from(pt(462.0, 300.0)).line(pt(270.0, 300.0)).round(pt(118.0, 300.0), pt(118.0, 160.0), FULL).round(pt(118.0, bo), pt(265.0, bo), FULL).curve(pt(360.0, bo), pt(430.0, 50.0), pt(462.0, 120.0)),
                (End::Round, End::Round),
            );
        }
        'b' => {
            d.stem(LEFT, 0.0, ASCENT);
            bowl_right(d, LEFT);
        }
        'c' => d.add(
            Spine::from(pt(478.0, 425.0)).curve(pt(445.0, 480.0), pt(385.0, xo), pt(305.0, xo)).round(pt(118.0, xo), pt(118.0, X / 2.0), FULL).round(pt(118.0, bo), pt(305.0, bo), FULL).curve(pt(385.0, bo), pt(447.0, 45.0), pt(482.0, 105.0)),
            (CUT_ACROSS, CUT_ACROSS),
        ),
        'd' => {
            let from = d.mark();
            d.stem(LEFT, 0.0, ASCENT);
            bowl_right(d, LEFT);
            d.mirrored(from);
        }
        'e' => {
            d.bar(118.0, 525.0, 285.0);
            d.add(
                Spine::from(pt(484.0, 285.0)).curve(pt(484.0, 420.0), pt(410.0, xo), pt(302.0, xo)).round(pt(118.0, xo), pt(118.0, X / 2.0), FULL).round(pt(118.0, bo), pt(305.0, bo), FULL).curve(pt(385.0, bo), pt(445.0, 45.0), pt(480.0, 100.0)),
                (CUT_DOWN, CUT_ACROSS),
            );
        }
        'f' => {
            let top = ASCENT + OVER - d.h;
            d.add(Spine::from(pt(255.0, 0.0)).line(pt(255.0, 540.0)).curve(pt(255.0, 650.0), pt(310.0, top), pt(390.0, top)).curve(pt(440.0, top), pt(480.0, 728.0), pt(510.0, 700.0)), (CUT_DOWN, CUT_ACROSS));
            d.bar(110.0, 480.0, xt);
        }
        'g' => {
            let from = d.mark();
            bowl_right(d, LEFT);
            d.mirrored(from);
            let tail = d.tail();
            d.add(Spine::from(pt(RIGHT, X)).line(pt(RIGHT, -30.0)).round(pt(RIGHT, tail), pt(300.0, tail), FULL).curve(pt(220.0, tail), pt(160.0, -165.0), pt(128.0, -120.0)), (CUT_DOWN, CUT_ACROSS));
        }
        'h' => {
            d.stem(LEFT, 0.0, ASCENT);
            let nib = d.springing();
            arch(d, nib, LEFT, RIGHT, 380.0);
        }
        'i' => {
            tailed_stem(d, 285.0, X);
            d.dot(285.0, 690.0, 112.0);
        }
        'j' => {
            let tail = d.tail();
            d.add(Spine::from(pt(390.0, X)).line(pt(390.0, -40.0)).round(pt(390.0, tail), pt(250.0, tail), FULL).curve(pt(190.0, tail), pt(140.0, -170.0), pt(110.0, -140.0)), (CUT_DOWN, CUT_ACROSS));
            d.bar(170.0, 390.0, xt);
            d.dot(390.0, 690.0, 112.0);
        }
        'k' => {
            d.stem(LEFT, 0.0, ASCENT);
            d.diagonal(pt(470.0, X), pt(150.0, 190.0));
            d.diagonal(pt(270.0, 300.0), pt(490.0, 0.0));
        }
        'l' => tailed_stem(d, 270.0, ASCENT),
        'm' => {
            let k = 0.78;
            d.thin_stem(k, 95.0, 0.0, X);
            let nib = Nib { width: d.springing().width.scaled(k), ..d.springing() };
            arch(d, nib.clone(), 95.0, 300.0, 390.0);
            arch(d, nib, 300.0, 505.0, 390.0);
        }
        'n' => {
            d.stem(LEFT, 0.0, X);
            let nib = d.springing();
            arch(d, nib, LEFT, RIGHT, 380.0);
        }
        'o' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, X / 2.0), 184.0, xo - X / 2.0);
        }
        'p' => {
            d.stem(LEFT, DESCENT, X);
            bowl_right(d, LEFT);
        }
        'q' => {
            let from = d.mark();
            d.stem(LEFT, DESCENT, X);
            bowl_right(d, LEFT);
            d.mirrored(from);
        }
        'r' => {
            d.stem(170.0, 0.0, X);
            let nib = d.springing();
            d.with(nib, Spine::from(pt(170.0, 380.0)).curve(pt(170.0, 455.0), pt(225.0, xo), pt(320.0, xo)).curve(pt(400.0, xo), pt(455.0, 495.0), pt(495.0, 450.0)), (End::Round, CUT_ACROSS));
        }
        's' => d.add(
            Spine::from(pt(470.0, 440.0))
                .curve(pt(435.0, 485.0), pt(375.0, xo), pt(300.0, xo))
                .curve(pt(195.0, xo), pt(128.0, 465.0), pt(128.0, 385.0))
                .curve(pt(128.0, 300.0), pt(200.0, 280.0), pt(300.0, 262.0))
                .curve(pt(410.0, 242.0), pt(478.0, 215.0), pt(478.0, 140.0))
                .curve(pt(478.0, 60.0), pt(400.0, bo), pt(300.0, bo))
                .curve(pt(210.0, bo), pt(150.0, 50.0), pt(120.0, 100.0)),
            (CUT_ACROSS, CUT_ACROSS),
        ),
        't' => {
            d.add(Spine::from(pt(250.0, 660.0)).line(pt(250.0, 160.0)).round(pt(250.0, bo), pt(380.0, bo), FULL).curve(pt(430.0, bo), pt(470.0, 35.0), pt(500.0, 55.0)), (End::Cut(0.35), CUT_ACROSS));
            d.bar(100.0, 490.0, xt);
        }
        'u' => {
            d.stem(RIGHT, 0.0, X);
            let nib = d.pressed(Profile::constant(1.0).to(0.6, 1.0, Ease::Linear).to(1.0, 0.62, Ease::Smooth));
            d.with(nib, Spine::from(pt(LEFT, X)).line(pt(LEFT, 175.0)).round(pt(LEFT, bo), pt(300.0, bo), FULL).curve(pt(390.0, bo), pt(445.0, 60.0), pt(RIGHT, 140.0)), (CUT_DOWN, End::Round));
        }
        'v' => {
            d.diagonal(pt(95.0, X), pt(MIDDLE, 0.0));
            d.diagonal(pt(505.0, X), pt(MIDDLE, 0.0));
        }
        'w' => {
            d.thin_diagonal(0.8, pt(60.0, X), pt(165.0, 0.0));
            d.thin_diagonal(0.8, pt(MIDDLE, 400.0), pt(165.0, 0.0));
            d.thin_diagonal(0.8, pt(MIDDLE, 400.0), pt(435.0, 0.0));
            d.thin_diagonal(0.8, pt(540.0, X), pt(435.0, 0.0));
        }
        'x' => {
            d.diagonal(pt(105.0, X), pt(495.0, 0.0));
            d.diagonal(pt(495.0, X), pt(105.0, 0.0));
        }
        'y' => {
            let tail = d.tail();
            d.add(Spine::from(pt(505.0, X)).line(pt(250.0, -90.0)).curve(pt(228.0, -145.0), pt(195.0, tail), pt(130.0, tail)), (CUT_DOWN, CUT_ACROSS));
            d.diagonal(pt(95.0, X), pt(287.0, 0.0));
        }
        'z' => {
            d.bar(115.0, 485.0, xt);
            d.bar(110.0, 490.0, b);
            d.diagonal(pt(450.0, xt), pt(150.0, b));
        }
        'A' => {
            d.diagonal(pt(MIDDLE, CAP), pt(75.0, 0.0));
            d.diagonal(pt(MIDDLE, CAP), pt(525.0, 0.0));
            d.bar(146.0, 454.0, 220.0);
        }
        'B' => {
            d.stem(LEFT, 0.0, CAP);
            d.add(Spine::from(pt(LEFT, ct)).line(pt(300.0, ct)).round(pt(455.0, ct), pt(455.0, 525.0), FULL).round(pt(455.0, 375.0), pt(300.0, 375.0), FULL).line(pt(LEFT, 375.0)), (CUT_ACROSS, CUT_ACROSS));
            d.add(Spine::from(pt(LEFT, 375.0)).line(pt(310.0, 375.0)).round(pt(485.0, 375.0), pt(485.0, 205.0), FULL).round(pt(485.0, b), pt(310.0, b), FULL).line(pt(LEFT, b)), (CUT_ACROSS, CUT_ACROSS));
        }
        'C' => d.add(
            Spine::from(pt(488.0, 575.0)).curve(pt(455.0, 645.0), pt(390.0, co), pt(310.0, co)).round(pt(110.0, co), pt(110.0, CAP / 2.0), FULL).round(pt(110.0, bo), pt(310.0, bo), FULL).curve(pt(390.0, bo), pt(455.0, 50.0), pt(492.0, 125.0)),
            (CUT_ACROSS, CUT_ACROSS),
        ),
        'D' => {
            d.stem(LEFT, 0.0, CAP);
            d.add(Spine::from(pt(LEFT, ct)).line(pt(250.0, ct)).round(pt(484.0, ct), pt(484.0, CAP / 2.0), 0.58).round(pt(484.0, b), pt(250.0, b), 0.58).line(pt(LEFT, b)), (CUT_ACROSS, CUT_ACROSS));
        }
        'E' => {
            d.stem(141.0, 0.0, CAP);
            d.bar(141.0, 485.0, ct);
            d.bar(141.0, 455.0, 360.0);
            d.bar(141.0, 495.0, b);
        }
        'F' => {
            d.stem(141.0, 0.0, CAP);
            d.bar(141.0, 485.0, ct);
            d.bar(141.0, 455.0, 345.0);
        }
        'G' => {
            d.add(
                Spine::from(pt(486.0, 580.0)).curve(pt(455.0, 645.0), pt(390.0, co), pt(310.0, co)).round(pt(110.0, co), pt(110.0, CAP / 2.0), FULL).round(pt(110.0, bo), pt(310.0, bo), FULL).curve(pt(420.0, bo), pt(490.0, 60.0), pt(490.0, 180.0)).line(pt(490.0, 330.0)),
                (CUT_ACROSS, CUT_DOWN),
            );
            d.bar(320.0, 490.0, 330.0 - d.h);
        }
        'H' => {
            d.stem(LEFT, 0.0, CAP);
            d.stem(RIGHT, 0.0, CAP);
            d.bar(LEFT, RIGHT, 360.0);
        }
        'I' => {
            d.stem(MIDDLE, 0.0, CAP);
            d.bar(130.0, 470.0, ct);
            d.bar(130.0, 470.0, b);
        }
        'J' => {
            d.add(Spine::from(pt(445.0, CAP)).line(pt(445.0, 200.0)).curve(pt(445.0, 80.0), pt(380.0, bo), pt(285.0, bo)).curve(pt(200.0, bo), pt(140.0, 40.0), pt(110.0, 100.0)), (CUT_DOWN, CUT_ACROSS));
            d.bar(210.0, 445.0, ct);
        }
        'K' => {
            d.stem(LEFT, 0.0, CAP);
            d.diagonal(pt(480.0, CAP), pt(150.0, 230.0));
            d.diagonal(pt(255.0, 375.0), pt(500.0, 0.0));
        }
        'L' => {
            d.stem(141.0, 0.0, CAP);
            d.bar(141.0, 500.0, b);
        }
        'M' => {
            d.thin_stem(0.8, 95.0, 0.0, CAP);
            d.thin_stem(0.8, 505.0, 0.0, CAP);
            d.thin_diagonal(0.8, pt(105.0, CAP), pt(MIDDLE, 260.0));
            d.thin_diagonal(0.8, pt(495.0, CAP), pt(MIDDLE, 260.0));
        }
        'N' => {
            d.stem(LEFT, 0.0, CAP);
            d.stem(RIGHT, 0.0, CAP);
            d.diagonal(pt(140.0, CAP), pt(460.0, 0.0));
        }
        'O' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, CAP / 2.0), 190.0, co - CAP / 2.0);
        }
        'P' => {
            d.stem(LEFT, 0.0, CAP);
            d.add(Spine::from(pt(LEFT, ct)).line(pt(300.0, ct)).round(pt(480.0, ct), pt(480.0, 490.0), FULL).round(pt(480.0, 315.0), pt(300.0, 315.0), FULL).line(pt(LEFT, 315.0)), (CUT_ACROSS, CUT_ACROSS));
        }
        'Q' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, CAP / 2.0), 190.0, co - CAP / 2.0);
            let tail = d.pressed(Profile::constant(0.8).to(0.5, 1.15, Ease::Smooth).to(1.0, 0.7, Ease::Smooth));
            d.with(tail, Spine::from(pt(330.0, 130.0)).curve(pt(400.0, 40.0), pt(450.0, -60.0), pt(520.0, -150.0)), (End::Round, End::Round));
        }
        'R' => {
            d.stem(LEFT, 0.0, CAP);
            d.add(Spine::from(pt(LEFT, ct)).line(pt(300.0, ct)).round(pt(480.0, ct), pt(480.0, 490.0), FULL).round(pt(480.0, 315.0), pt(300.0, 315.0), FULL).line(pt(LEFT, 315.0)), (CUT_ACROSS, CUT_ACROSS));
            d.diagonal(pt(300.0, 330.0), pt(495.0, 0.0));
        }
        'S' => {
            let spine = capital_s(d);
            d.add(spine, (CUT_ACROSS, CUT_ACROSS));
        }
        'T' => {
            d.bar(80.0, 520.0, ct);
            d.stem(MIDDLE, 0.0, CAP);
        }
        'U' => d.add(Spine::from(pt(LEFT, CAP)).line(pt(LEFT, 230.0)).round(pt(LEFT, bo), pt(300.0, bo), FULL).round(pt(RIGHT, bo), pt(RIGHT, 230.0), FULL).line(pt(RIGHT, CAP)), (CUT_DOWN, CUT_DOWN)),
        'V' => {
            d.diagonal(pt(80.0, CAP), pt(MIDDLE, 0.0));
            d.diagonal(pt(520.0, CAP), pt(MIDDLE, 0.0));
        }
        'W' => {
            d.thin_diagonal(0.8, pt(50.0, CAP), pt(160.0, 0.0));
            d.thin_diagonal(0.8, pt(MIDDLE, 480.0), pt(160.0, 0.0));
            d.thin_diagonal(0.8, pt(MIDDLE, 480.0), pt(440.0, 0.0));
            d.thin_diagonal(0.8, pt(550.0, CAP), pt(440.0, 0.0));
        }
        'X' => {
            d.diagonal(pt(95.0, CAP), pt(505.0, 0.0));
            d.diagonal(pt(505.0, CAP), pt(95.0, 0.0));
        }
        'Y' => {
            d.diagonal(pt(85.0, CAP), pt(MIDDLE, 330.0));
            d.diagonal(pt(515.0, CAP), pt(MIDDLE, 330.0));
            d.stem(MIDDLE, 0.0, 360.0);
        }
        'Z' => {
            d.bar(110.0, 490.0, ct);
            d.bar(105.0, 495.0, b);
            d.diagonal(pt(455.0, ct), pt(145.0, b));
        }
        '0' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, CAP / 2.0), 180.0, co - CAP / 2.0);
            let slash = d.thin(0.75);
            d.with(slash, Spine::from(pt(235.0, 215.0)).line(pt(365.0, 485.0)), (End::Round, End::Round));
        }
        '1' => {
            d.stem(310.0, 0.0, CAP);
            d.diagonal(pt(310.0, CAP), pt(140.0, 565.0));
            d.bar(130.0, 490.0, b);
        }
        '2' => {
            d.add(
                Spine::from(pt(122.0, 565.0))
                    .curve(pt(150.0, 640.0), pt(220.0, co), pt(300.0, co))
                    .curve(pt(410.0, co), pt(478.0, 610.0), pt(478.0, 515.0))
                    .curve(pt(478.0, 420.0), pt(400.0, 355.0), pt(310.0, 285.0))
                    .curve(pt(230.0, 220.0), pt(150.0, 120.0), pt(130.0, b)),
                (CUT_ACROSS, CUT_DOWN),
            );
            let foot = 130.0 - d.weight.stem / 2.0;
            d.bar(foot, 492.0, b);
        }
        '3' => {
            d.add(Spine::from(pt(125.0, 590.0)).curve(pt(155.0, 645.0), pt(220.0, co), pt(300.0, co)).curve(pt(400.0, co), pt(465.0, 620.0), pt(465.0, 535.0)).curve(pt(465.0, 445.0), pt(395.0, 390.0), pt(260.0, 390.0)), (CUT_ACROSS, CUT_ACROSS));
            d.add(Spine::from(pt(260.0, 390.0)).curve(pt(420.0, 390.0), pt(490.0, 315.0), pt(490.0, 215.0)).curve(pt(490.0, 95.0), pt(400.0, bo), pt(295.0, bo)).curve(pt(210.0, bo), pt(145.0, 60.0), pt(115.0, 115.0)), (CUT_ACROSS, CUT_ACROSS));
        }
        '4' => {
            d.stem(420.0, 0.0, CAP);
            d.diagonal(pt(415.0, CAP), pt(100.0, 230.0));
            let foot = 100.0 - d.weight.stem / 2.0;
            d.bar(foot, 520.0, 230.0);
        }
        '5' => {
            d.bar(170.0, 480.0, ct);
            d.add(Spine::from(pt(175.0, ct)).line(pt(160.0, 375.0)), (CUT_DOWN, End::Round));
            d.add(Spine::from(pt(160.0, 375.0)).curve(pt(210.0, 415.0), pt(255.0, 430.0), pt(305.0, 430.0)).round(pt(488.0, 430.0), pt(488.0, 225.0), FULL).round(pt(488.0, bo), pt(300.0, bo), FULL).curve(pt(210.0, bo), pt(145.0, 50.0), pt(112.0, 110.0)), (End::Round, CUT_ACROSS));
        }
        '6' | '9' => {
            let from = d.mark();
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, 225.0), 188.0, 225.0 - bo);
            d.add(Spine::from(pt(112.0, 225.0)).curve(pt(112.0, 500.0), pt(200.0, co), pt(325.0, co)).curve(pt(400.0, co), pt(452.0, 655.0), pt(482.0, 615.0)), (End::Round, CUT_ACROSS));
            if c == '9' {
                d.turned(from);
            }
        }
        '7' => {
            d.bar(100.0, 500.0, ct);
            d.diagonal(pt(470.0, ct), pt(220.0, 0.0));
        }
        '8' => {
            let nib = d.nib.clone();
            d.oval(nib.clone(), pt(MIDDLE, 520.0), 165.0, co - 520.0);
            d.oval(nib, pt(MIDDLE, 200.0), 188.0, 200.0 - bo);
        }
        '!' => {
            let nib = d.pressed(Profile::constant(1.15).to(1.0, 0.85, Ease::Smooth));
            d.with(nib, Spine::from(pt(MIDDLE, CAP)).line(pt(MIDDLE, 215.0)), (CUT_DOWN, End::Round));
            d.dot(MIDDLE, 55.0, 112.0);
        }
        '"' => {
            d.stem(215.0, 470.0, CAP);
            d.stem(385.0, 470.0, CAP);
        }
        '#' => {
            d.thin_stem(0.85, 215.0, 60.0, 640.0);
            d.thin_stem(0.85, 385.0, 60.0, 640.0);
            d.bar(90.0, 510.0, 235.0);
            d.bar(90.0, 510.0, 465.0);
        }
        '$' => {
            let spine = capital_s(d).mapped(|p| pt(p.x, 50.0 + p.y * 0.857));
            d.add(spine, (CUT_ACROSS, CUT_ACROSS));
            d.thin_stem(0.75, MIDDLE, -90.0, 790.0);
        }
        '%' => {
            let nib = d.thin(0.8);
            d.oval(nib.clone(), pt(170.0, 545.0), 75.0, 115.0);
            d.oval(nib, pt(430.0, 155.0), 75.0, 115.0);
            d.thin_diagonal(0.8, pt(500.0, CAP), pt(100.0, 0.0));
        }
        '&' => d.add(
            Spine::from(pt(515.0, 0.0))
                .line(pt(230.0, 395.0))
                .curve(pt(170.0, 470.0), pt(165.0, co), pt(300.0, co))
                .curve(pt(395.0, co), pt(445.0, 620.0), pt(445.0, 555.0))
                .curve(pt(445.0, 475.0), pt(380.0, 440.0), pt(260.0, 375.0))
                .curve(pt(150.0, 315.0), pt(110.0, 250.0), pt(110.0, 180.0))
                .curve(pt(110.0, 80.0), pt(195.0, bo), pt(295.0, bo))
                .curve(pt(400.0, bo), pt(475.0, 95.0), pt(510.0, 300.0)),
            (CUT_DOWN, CUT_DOWN),
        ),
        '\'' => d.stem(MIDDLE, 470.0, CAP),
        '(' | ')' => {
            let from = d.mark();
            let reach = (ASCENT - DESCENT) / 2.0;
            d.add(
                Spine::from(pt(420.0, ASCENT))
                    .curve(pt(270.0, ASCENT - 0.27 * reach), pt(205.0, FENCE_CENTRE + 0.36 * reach), pt(205.0, FENCE_CENTRE))
                    .curve(pt(205.0, FENCE_CENTRE - 0.36 * reach), pt(270.0, DESCENT + 0.27 * reach), pt(420.0, DESCENT)),
                (End::Square, End::Square),
            );
            if c == ')' {
                d.mirrored(from);
            }
        }
        '*' => {
            let centre = pt(MIDDLE, CAP - ASTERISK_ARM);
            let nib = d.thin(0.78);
            for spoke in 0..5 {
                let arm = Point::at_angle(FRAC_PI_2 + spoke as f64 * 2.0 * PI / 5.0) * ASTERISK_ARM;
                d.with(nib.clone(), Spine::from(centre).line(centre + arm), (End::Round, End::Round));
            }
        }
        '+' => {
            d.bar(110.0, 490.0, 330.0);
            d.stem(MIDDLE, 140.0, 520.0);
        }
        ',' => comma(d, MIDDLE, 65.0),
        '-' => d.bar(115.0, 485.0, 300.0),
        '.' => point(d, 0.0),
        '/' => d.diagonal(pt(470.0, 780.0), pt(130.0, -120.0)),
        ':' => {
            point(d, 0.0);
            point(d, X);
        }
        ';' => {
            comma(d, MIDDLE, 65.0);
            point(d, X);
        }
        '<' | '>' => {
            let from = d.mark();
            d.add(Spine::from(pt(480.0, 570.0)).line(pt(140.0, 335.0)).line(pt(480.0, 100.0)), (End::Square, End::Square));
            if c == '>' {
                d.mirrored(from);
            }
        }
        '=' => {
            d.bar(120.0, 480.0, 220.0);
            d.bar(120.0, 480.0, 440.0);
        }
        '?' => {
            d.add(
                Spine::from(pt(125.0, 570.0))
                    .curve(pt(150.0, 640.0), pt(215.0, co), pt(300.0, co))
                    .curve(pt(405.0, co), pt(478.0, 615.0), pt(478.0, 520.0))
                    .curve(pt(478.0, 430.0), pt(420.0, 390.0), pt(360.0, 360.0))
                    .curve(pt(320.0, 340.0), pt(300.0, 310.0), pt(300.0, 265.0))
                    .line(pt(300.0, 215.0)),
                (CUT_ACROSS, CUT_DOWN),
            );
            d.dot(MIDDLE, 55.0, 112.0);
        }
        '@' => {
            let nib = d.thin(0.8);
            d.oval(nib.clone(), pt(MIDDLE, 330.0), 80.0, 125.0);
            d.with(
                nib,
                Spine::from(pt(385.0, 470.0))
                    .line(pt(385.0, 240.0))
                    .curve(pt(385.0, 180.0), pt(420.0, 170.0), pt(450.0, 175.0))
                    .curve(pt(520.0, 190.0), pt(545.0, 280.0), pt(545.0, 380.0))
                    .curve(pt(545.0, 560.0), pt(440.0, 670.0), pt(300.0, 670.0))
                    .curve(pt(150.0, 670.0), pt(55.0, 540.0), pt(55.0, 330.0))
                    .curve(pt(55.0, 130.0), pt(150.0, -10.0), pt(310.0, -10.0))
                    .curve(pt(370.0, -10.0), pt(420.0, 0.0), pt(460.0, 20.0)),
                (CUT_DOWN, End::Square),
            );
        }
        '[' | ']' => {
            let from = d.mark();
            d.stem(250.0, DESCENT, ASCENT);
            d.bar(250.0, 450.0, ASCENT - d.h);
            d.bar(250.0, 450.0, DESCENT + d.h);
            if c == ']' {
                d.mirrored(from);
            }
        }
        '\\' => d.diagonal(pt(130.0, 780.0), pt(470.0, -120.0)),
        '^' => d.add(Spine::from(pt(130.0, 410.0)).line(pt(MIDDLE, CAP - 40.0)).line(pt(470.0, 410.0)), (End::Square, End::Square)),
        '_' => d.bar(40.0, 560.0, -140.0),
        '`' => {
            let nib = d.pressed(Profile::constant(1.1).to(1.0, 0.7, Ease::Smooth));
            d.with(nib, Spine::from(pt(225.0, 770.0)).line(pt(345.0, 640.0)), (End::Round, End::Round));
        }
        '{' | '}' => {
            let from = d.mark();
            let (a, m, b) = (ASCENT, FENCE_CENTRE, DESCENT);
            d.add(Spine::from(pt(450.0, a)).curve(pt(330.0, a), pt(300.0, a - 35.0), pt(300.0, a - 120.0)).line(pt(300.0, m + 135.0)).curve(pt(300.0, m + 45.0), pt(255.0, m), pt(160.0, m)), (CUT_ACROSS, CUT_ACROSS));
            d.add(Spine::from(pt(160.0, m)).curve(pt(255.0, m), pt(300.0, m - 45.0), pt(300.0, m - 135.0)).line(pt(300.0, b + 120.0)).curve(pt(300.0, b + 35.0), pt(330.0, b), pt(450.0, b)), (CUT_ACROSS, CUT_ACROSS));
            if c == '}' {
                d.mirrored(from);
            }
        }
        '|' => d.stem(MIDDLE, -160.0, 770.0),
        '~' => d.add(Spine::from(pt(105.0, 265.0)).curve(pt(150.0, 370.0), pt(230.0, 375.0), pt(300.0, 320.0)).curve(pt(370.0, 265.0), pt(450.0, 270.0), pt(495.0, 375.0)), (End::Round, End::Round)),
        '\u{A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' => {}
        'ı' => tailed_stem(d, 285.0, X),
        '¡' | '¿' => {
            let from = d.mark();
            draw(if c == '¡' { '!' } else { '?' }, d);
            d.turned_about(from, pt(MIDDLE, 265.0));
        }
        '¢' => {
            draw('c', d);
            d.thin_stem(0.75, 305.0, -90.0, 620.0);
        }
        '£' => {
            d.add(Spine::from(pt(470.0, 610.0)).curve(pt(440.0, 670.0), pt(390.0, co), pt(325.0, co)).curve(pt(240.0, co), pt(195.0, 640.0), pt(195.0, 540.0)).line(pt(195.0, 180.0)).curve(pt(195.0, 100.0), pt(165.0, 50.0), pt(110.0, b)), (CUT_ACROSS, End::Round));
            d.bar(110.0, 495.0, b);
            d.bar(100.0, 390.0, 360.0);
        }
        '¤' => {
            let nib = d.thin(0.85);
            let centre = pt(MIDDLE, 330.0);
            d.oval(nib, centre, 145.0, 145.0);
            for k in 0..4 {
                let towards = Point::at_angle(PI / 4.0 + FRAC_PI_2 * k as f64);
                let spoke = d.thin(0.85);
                d.line(spoke, centre + towards * 175.0, centre + towards * 250.0);
            }
        }
        '¥' => {
            d.diagonal(pt(85.0, CAP), pt(MIDDLE, 330.0));
            d.diagonal(pt(515.0, CAP), pt(MIDDLE, 330.0));
            d.stem(MIDDLE, 0.0, 360.0);
            d.thin_bar(0.85, 130.0, 470.0, 300.0);
            d.thin_bar(0.85, 130.0, 470.0, 160.0);
        }
        '¦' => {
            d.stem(MIDDLE, -160.0, 240.0);
            d.stem(MIDDLE, 380.0, 770.0);
        }
        '§' => {
            for y in [250.0, -130.0] {
                let from = d.mark();
                draw('s', d);
                d.scaled(from, pt(0.0, 0.0), pt(1.0, 0.8), pt(0.0, y));
            }
        }
        '©' | '®' => {
            let nib = d.thin(0.75);
            d.oval(nib, pt(MIDDLE, 330.0), 270.0, 290.0);
            small(d, if c == '©' { 'c' } else { 'R' }, pt(0.55, 0.55), pt(MIDDLE, if c == '©' { 185.0 } else { 140.0 }));
        }
        'ª' | 'º' => {
            small(d, if c == 'ª' { 'a' } else { 'o' }, pt(0.6, 0.6), pt(MIDDLE, 400.0));
            d.thin_bar(0.8, 170.0, 430.0, 320.0);
        }
        '«' | '»' => {
            let from = d.mark();
            chevron(d, 150.0);
            chevron(d, 330.0);
            if c == '»' {
                d.mirrored(from);
            }
        }
        '‹' | '›' => {
            let from = d.mark();
            chevron(d, 240.0);
            if c == '›' {
                d.mirrored(from);
            }
        }
        '¬' => {
            d.bar(110.0, 490.0, 360.0);
            d.stem(449.0, 180.0, 360.0);
        }
        '\u{AD}' | '‐' | '‑' => draw('-', d),
        '°' => {
            let nib = d.thin(0.8);
            d.oval(nib, pt(MIDDLE, 590.0), 90.0, 90.0);
        }
        '±' => {
            d.bar(110.0, 490.0, 390.0);
            d.stem(MIDDLE, 220.0, 560.0);
            d.bar(110.0, 490.0, 80.0);
        }
        '¹' | '²' | '³' => small(d, match c { '¹' => '1', '²' => '2', _ => '3' }, pt(0.55, 0.55), pt(MIDDLE, 330.0)),
        'µ' | 'μ' => {
            draw('u', d);
            d.stem(LEFT, DESCENT, 200.0);
        }
        '¶' => {
            d.disc(250.0, 565.0, 270.0 * d.heft());
            d.stem(355.0, -100.0, CAP);
            d.stem(460.0, -100.0, CAP);
            d.bar(250.0, 460.0, ct);
        }
        '·' => d.dot(MIDDLE, 330.0, 120.0),
        '¼' | '½' | '¾' => {
            small(d, if c == '¾' { '3' } else { '1' }, pt(0.45, 0.45), pt(170.0, 380.0));
            small(d, if c == '½' { '2' } else { '4' }, pt(0.45, 0.45), pt(430.0, 0.0));
            d.thin_diagonal(0.8, pt(490.0, 690.0), pt(110.0, 10.0));
        }
        'Æ' => {
            d.diagonal(pt(330.0, CAP), pt(55.0, 0.0));
            d.stem(330.0, 0.0, CAP);
            d.bar(330.0, 530.0, ct);
            d.bar(330.0, 500.0, 360.0);
            d.bar(330.0, 540.0, b);
            d.bar(150.0, 330.0, 220.0);
        }
        'Ð' => {
            draw('D', d);
            d.bar(50.0, 270.0, 360.0);
        }
        '×' => {
            let nib = d.thin(0.9);
            d.with(nib.clone(), Spine::from(pt(150.0, 180.0)).line(pt(450.0, 480.0)), (End::Round, End::Round));
            d.with(nib, Spine::from(pt(150.0, 480.0)).line(pt(450.0, 180.0)), (End::Round, End::Round));
        }
        'Ø' | 'ø' => {
            draw(if c == 'Ø' { 'O' } else { 'o' }, d);
            let top = if c == 'Ø' { 740.0 } else { 570.0 };
            let nib = d.thin(0.85);
            d.with(nib, Spine::from(pt(110.0, -40.0)).line(pt(490.0, top)), (End::Round, End::Round));
        }
        'Þ' => {
            d.stem(LEFT, 0.0, CAP);
            d.add(Spine::from(pt(LEFT, 555.0)).line(pt(300.0, 555.0)).round(pt(480.0, 555.0), pt(480.0, 360.0), FULL).round(pt(480.0, 165.0), pt(300.0, 165.0), FULL).line(pt(LEFT, 165.0)), (CUT_ACROSS, CUT_ACROSS));
        }
        'þ' => {
            d.stem(LEFT, DESCENT, ASCENT);
            bowl_right(d, LEFT);
        }
        'ß' => {
            let ao = ASCENT + OVER - d.h;
            d.add(
                Spine::from(pt(LEFT, 0.0))
                    .line(pt(LEFT, 540.0))
                    .curve(pt(LEFT, 680.0), pt(210.0, ao), pt(305.0, ao))
                    .curve(pt(400.0, ao), pt(460.0, 680.0), pt(460.0, 600.0))
                    .curve(pt(460.0, 520.0), pt(400.0, 470.0), pt(320.0, 455.0))
                    .curve(pt(440.0, 440.0), pt(495.0, 350.0), pt(495.0, 230.0))
                    .curve(pt(495.0, 90.0), pt(410.0, bo), pt(310.0, bo))
                    .curve(pt(260.0, bo), pt(230.0, 10.0), pt(210.0, 30.0)),
                (CUT_DOWN, End::Round),
            );
        }
        'æ' => {
            let nib = d.thin(0.8);
            d.with(nib.clone(), Spine::from(pt(300.0, 0.0)).line(pt(300.0, 380.0)).curve(pt(300.0, 470.0), pt(260.0, xo), pt(195.0, xo)).curve(pt(140.0, xo), pt(100.0, 480.0), pt(80.0, 440.0)), (CUT_DOWN, CUT_ACROSS));
            d.with(nib.clone(), Spine::from(pt(300.0, 290.0)).line(pt(190.0, 290.0)).round(pt(65.0, 290.0), pt(65.0, 150.0), FULL).round(pt(65.0, bo), pt(180.0, bo), FULL).curve(pt(240.0, bo), pt(285.0, 60.0), pt(300.0, 110.0)), (End::Round, End::Round));
            d.with(nib.clone(), Spine::from(pt(300.0, 285.0)).line(pt(545.0, 285.0)), (CUT_ACROSS, CUT_ACROSS));
            d.with(nib.clone(), Spine::from(pt(540.0, 285.0)).curve(pt(540.0, 430.0), pt(495.0, xo), pt(425.0, xo)).curve(pt(345.0, xo), pt(300.0, 430.0), pt(300.0, 300.0)), (CUT_DOWN, End::Round));
            d.with(nib, Spine::from(pt(300.0, 220.0)).curve(pt(300.0, 80.0), pt(350.0, bo), pt(425.0, bo)).curve(pt(480.0, bo), pt(515.0, 40.0), pt(540.0, 80.0)), (End::Round, CUT_ACROSS));
        }
        'ð' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, X / 2.0 - 10.0), 184.0, xo - X / 2.0);
            d.add(Spine::from(pt(484.0, 280.0)).curve(pt(484.0, 500.0), pt(410.0, 640.0), pt(225.0, 750.0)), (End::Round, End::Round));
            let bar = d.thin(0.8);
            d.with(bar, Spine::from(pt(210.0, 575.0)).line(pt(445.0, 700.0)), (End::Round, End::Round));
        }
        '÷' => {
            d.bar(110.0, 490.0, 330.0);
            d.dot(MIDDLE, 525.0, 115.0);
            d.dot(MIDDLE, 135.0, 115.0);
        }
        'Œ' => {
            d.add(Spine::from(pt(330.0, co)).round(pt(85.0, co), pt(85.0, CAP / 2.0), FULL).round(pt(85.0, bo), pt(330.0, bo), FULL), (CUT_ACROSS, CUT_ACROSS));
            d.stem(330.0, 0.0, CAP);
            d.bar(330.0, 530.0, ct);
            d.bar(330.0, 500.0, 360.0);
            d.bar(330.0, 540.0, b);
        }
        'œ' => {
            let nib = d.thin(0.8);
            d.oval(nib.clone(), pt(180.0, X / 2.0), 118.0, xo - X / 2.0);
            d.with(nib.clone(), Spine::from(pt(300.0, 285.0)).line(pt(548.0, 285.0)), (CUT_ACROSS, CUT_ACROSS));
            d.with(nib.clone(), Spine::from(pt(543.0, 285.0)).curve(pt(543.0, 430.0), pt(495.0, xo), pt(425.0, xo)).curve(pt(345.0, xo), pt(300.0, 430.0), pt(300.0, 280.0)), (CUT_DOWN, End::Round));
            d.with(nib, Spine::from(pt(300.0, 280.0)).curve(pt(300.0, 80.0), pt(350.0, bo), pt(425.0, bo)).curve(pt(480.0, bo), pt(515.0, 40.0), pt(540.0, 80.0)), (End::Round, CUT_ACROSS));
        }
        'ƒ' => {
            let top = ASCENT + OVER - d.h;
            let tail = d.tail();
            d.add(
                Spine::from(pt(505.0, 690.0))
                    .curve(pt(480.0, 725.0), pt(440.0, top), pt(395.0, top))
                    .curve(pt(340.0, top), pt(310.0, 680.0), pt(310.0, 590.0))
                    .line(pt(290.0, -60.0))
                    .curve(pt(290.0, -150.0), pt(250.0, tail), pt(195.0, tail))
                    .curve(pt(155.0, tail), pt(125.0, -185.0), pt(95.0, -160.0)),
                (CUT_ACROSS, CUT_ACROSS),
            );
            d.bar(150.0, 470.0, xt);
        }
        '€' => {
            let from = d.mark();
            draw('C', d);
            d.shifted(from, pt(35.0, 0.0));
            d.thin_bar(0.85, 55.0, 390.0, 290.0);
            d.thin_bar(0.85, 55.0, 390.0, 420.0);
        }
        '™' => {
            small(d, 'T', pt(0.45, 0.45), pt(170.0, 390.0));
            small(d, 'M', pt(0.45, 0.45), pt(425.0, 390.0));
        }
        '‒' => d.bar(100.0, 500.0, 300.0),
        '–' => d.bar(60.0, 540.0, 300.0),
        '—' | '―' => d.bar(0.0, ADVANCE, 300.0),
        '‖' => {
            d.stem(225.0, -160.0, 770.0);
            d.stem(375.0, -160.0, 770.0);
        }
        '‗' => {
            d.bar(40.0, 560.0, -140.0);
            d.bar(40.0, 560.0, -30.0);
        }
        '‘' | '’' | '‚' | '‛' | '“' | '”' | '„' | '‟' => {
            let from = d.mark();
            let xs: &[f64] = if "‘’‚‛".contains(c) { &[MIDDLE + 15.0] } else { &[215.0, 405.0] };
            let y = if "‚„".contains(c) { 65.0 } else { 705.0 };
            for &x in xs {
                let one = d.mark();
                comma(d, x, y);
                if "‘“".contains(c) {
                    d.turned_about(one, pt(x - 10.0, y - 80.0));
                }
            }
            if "‛‟".contains(c) {
                d.mirrored(from);
            }
        }
        '†' | '‡' => {
            d.stem(MIDDLE, -120.0, 720.0);
            if c == '†' {
                d.bar(140.0, 460.0, 470.0);
            } else {
                d.bar(140.0, 460.0, 500.0);
                d.bar(140.0, 460.0, 140.0);
            }
        }
        '•' => d.dot(MIDDLE, 330.0, 210.0),
        '‣' => {
            let nib = Nib::round(d.weight.bar * 0.55);
            d.shape(nib, &[pt(210.0, 220.0), pt(410.0, 330.0), pt(210.0, 440.0)]);
        }
        '․' => d.dot(MIDDLE, 55.0, 120.0),
        '‥' => {
            d.dot(180.0, 55.0, 115.0);
            d.dot(420.0, 55.0, 115.0);
        }
        '…' => {
            for x in [100.0, MIDDLE, 500.0] {
                d.dot(x, 55.0, 105.0);
            }
        }
        '‧' => d.dot(MIDDLE, 300.0, 100.0),
        '‰' | '‱' => {
            let nib = d.thin(0.75);
            d.oval(nib.clone(), pt(150.0, 545.0), 65.0, 110.0);
            let bottoms: &[f64] = if c == '‰' { &[320.0, 490.0] } else { &[255.0, 385.0, 515.0] };
            let rx = if c == '‰' { 62.0 } else { 46.0 };
            for &x in bottoms {
                d.oval(nib.clone(), pt(x, 155.0), rx, 110.0);
            }
            d.thin_diagonal(0.75, pt(470.0, CAP), pt(90.0, 0.0));
        }
        '′' | '″' | '‴' | '‵' | '‶' | '‷' => {
            let from = d.mark();
            let xs: &[f64] = match c {
                '′' | '‵' => &[MIDDLE],
                '″' | '‶' => &[220.0, 380.0],
                _ => &[150.0, MIDDLE, 450.0],
            };
            for &x in xs {
                let nib = d.pressed(Profile::constant(1.1).to(1.0, 0.6, Ease::Smooth));
                d.with(nib, Spine::from(pt(x + 40.0, 720.0)).line(pt(x - 40.0, 480.0)), (End::Round, End::Round));
            }
            if "‵‶‷".contains(c) {
                d.mirrored(from);
            }
        }
        '‸' => d.add(Spine::from(pt(140.0, -170.0)).line(pt(MIDDLE, 90.0)).line(pt(460.0, -170.0)), (End::Square, End::Square)),
        '※' => {
            let nib = d.thin(0.85);
            d.with(nib.clone(), Spine::from(pt(170.0, 200.0)).line(pt(430.0, 460.0)), (End::Round, End::Round));
            d.with(nib, Spine::from(pt(170.0, 460.0)).line(pt(430.0, 200.0)), (End::Round, End::Round));
            for (x, y) in [(MIDDLE, 540.0), (MIDDLE, 120.0), (90.0, 330.0), (510.0, 330.0)] {
                d.dot(x, y, 95.0);
            }
        }
        '‼' => {
            for dx in [-110.0, 110.0] {
                let from = d.mark();
                draw('!', d);
                d.shifted(from, pt(dx, 0.0));
            }
        }
        '‽' => {
            draw('?', d);
            d.thin_stem(0.8, MIDDLE, 215.0, CAP);
        }
        '‾' => d.bar(40.0, 560.0, 760.0),
        '⁄' => {
            let nib = d.thin(0.85);
            d.with(nib, Spine::from(pt(540.0, 710.0)).line(pt(60.0, -10.0)), (End::Round, End::Round));
        }
        '⁇' | '⁈' | '⁉' => {
            let (first, second) = match c {
                '⁇' => ('?', '?'),
                '⁈' => ('?', '!'),
                _ => ('!', '?'),
            };
            for (half, x) in [(first, 165.0), (second, 435.0)] {
                let from = d.mark();
                draw(half, d);
                d.scaled(from, pt(MIDDLE, 0.0), pt(0.55, 1.0), pt(x, 0.0));
            }
        }
        '−' => d.bar(110.0, 490.0, 330.0),
        '√' => {
            let nib = d.thin(0.9);
            d.polyline(nib, &[pt(50.0, 300.0), pt(130.0, 335.0), pt(290.0, -30.0), pt(470.0, 790.0), pt(570.0, 790.0)], (End::Round, End::Square));
        }
        '∫' => d.add(
            Spine::from(pt(480.0, 735.0))
                .curve(pt(455.0, 785.0), pt(415.0, 800.0), pt(380.0, 785.0))
                .curve(pt(335.0, 765.0), pt(320.0, 710.0), pt(320.0, 610.0))
                .line(pt(280.0, -40.0))
                .curve(pt(280.0, -140.0), pt(255.0, -185.0), pt(210.0, -195.0))
                .curve(pt(175.0, -200.0), pt(145.0, -185.0), pt(120.0, -150.0)),
            (End::Round, End::Round),
        ),
        '∂' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(290.0, 230.0), 175.0, 230.0 - bo);
            d.add(Spine::from(pt(465.0, 230.0)).curve(pt(470.0, 520.0), pt(420.0, co), pt(290.0, co)).curve(pt(210.0, co), pt(165.0, 670.0), pt(140.0, 630.0)), (End::Round, CUT_ACROSS));
        }
        '∞' => {
            let nib = d.thin(0.85);
            d.with(
                nib,
                Spine::from(pt(300.0, 330.0))
                    .curve(pt(350.0, 420.0), pt(400.0, 450.0), pt(450.0, 450.0))
                    .curve(pt(520.0, 450.0), pt(560.0, 400.0), pt(560.0, 330.0))
                    .curve(pt(560.0, 260.0), pt(520.0, 210.0), pt(450.0, 210.0))
                    .curve(pt(400.0, 210.0), pt(350.0, 240.0), pt(300.0, 330.0))
                    .curve(pt(250.0, 420.0), pt(200.0, 450.0), pt(150.0, 450.0))
                    .curve(pt(80.0, 450.0), pt(40.0, 400.0), pt(40.0, 330.0))
                    .curve(pt(40.0, 260.0), pt(80.0, 210.0), pt(150.0, 210.0))
                    .curve(pt(200.0, 210.0), pt(250.0, 240.0), pt(300.0, 330.0))
                    .close(),
                (End::Round, End::Round),
            );
        }
        '≤' | '≥' => {
            let from = d.mark();
            d.add(Spine::from(pt(470.0, 650.0)).line(pt(140.0, 465.0)).line(pt(470.0, 280.0)), (End::Square, End::Square));
            d.bar(130.0, 480.0, 130.0);
            if c == '≥' {
                d.mirrored(from);
            }
        }
        '≠' => {
            draw('=', d);
            d.add(Spine::from(pt(420.0, 580.0)).line(pt(180.0, 80.0)), (End::Square, End::Square));
        }
        '≈' => {
            for dy in [100.0, -100.0] {
                let from = d.mark();
                draw('~', d);
                d.shifted(from, pt(0.0, dy + 10.0));
            }
        }
        'α' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(265.0, X / 2.0), 150.0, xo - X / 2.0);
            d.add(Spine::from(pt(455.0, X)).curve(pt(420.0, 330.0), pt(430.0, 90.0), pt(520.0, 0.0)), (CUT_DOWN, End::Round));
        }
        'β' => {
            let ao = ASCENT + OVER - d.h;
            d.add(
                Spine::from(pt(LEFT, DESCENT))
                    .line(pt(LEFT, 560.0))
                    .curve(pt(LEFT, 690.0), pt(210.0, ao), pt(300.0, ao))
                    .curve(pt(400.0, ao), pt(460.0, 670.0), pt(460.0, 580.0))
                    .curve(pt(460.0, 490.0), pt(400.0, 430.0), pt(290.0, 425.0))
                    .curve(pt(420.0, 420.0), pt(490.0, 340.0), pt(490.0, 230.0))
                    .curve(pt(490.0, 90.0), pt(400.0, bo), pt(300.0, bo))
                    .curve(pt(210.0, bo), pt(160.0, 40.0), pt(LEFT, 110.0)),
                (CUT_DOWN, End::Round),
            );
        }
        'γ' => {
            d.diagonal(pt(95.0, X), pt(300.0, 20.0));
            d.add(Spine::from(pt(505.0, X)).line(pt(300.0, 20.0)).curve(pt(258.0, -70.0), pt(255.0, -180.0), pt(300.0, -180.0)).curve(pt(345.0, -180.0), pt(342.0, -70.0), pt(300.0, 20.0)), (CUT_DOWN, End::Round));
        }
        'δ' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, 245.0), 182.0, 245.0 - bo);
            let ao = ASCENT + OVER - d.h;
            d.add(Spine::from(pt(330.0, 470.0)).curve(pt(170.0, 560.0), pt(175.0, ao), pt(320.0, ao)).curve(pt(390.0, ao), pt(440.0, 725.0), pt(470.0, 695.0)), (End::Round, CUT_ACROSS));
        }
        'ε' => {
            d.add(Spine::from(pt(470.0, 450.0)).curve(pt(440.0, 500.0), pt(380.0, xo), pt(300.0, xo)).curve(pt(200.0, xo), pt(145.0, 470.0), pt(145.0, 410.0)).curve(pt(145.0, 330.0), pt(215.0, 295.0), pt(305.0, 290.0)), (CUT_ACROSS, End::Round));
            d.add(Spine::from(pt(305.0, 290.0)).curve(pt(190.0, 285.0), pt(120.0, 240.0), pt(120.0, 160.0)).curve(pt(120.0, 70.0), pt(200.0, bo), pt(300.0, bo)).curve(pt(380.0, bo), pt(445.0, 40.0), pt(480.0, 90.0)), (End::Round, CUT_ACROSS));
        }
        'θ' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, 350.0), 180.0, ASCENT + OVER - d.h - 350.0);
            d.bar(125.0, 475.0, 360.0);
        }
        'λ' => {
            let ao = ASCENT - d.h;
            d.add(Spine::from(pt(120.0, ao)).curve(pt(190.0, ao), pt(225.0, 700.0), pt(255.0, 630.0)).line(pt(500.0, 0.0)), (CUT_ACROSS, CUT_DOWN));
            d.diagonal(pt(320.0, 420.0), pt(100.0, 0.0));
        }
        'π' => {
            d.bar(70.0, 530.0, xt);
            d.stem(200.0, 0.0, xt);
            d.add(Spine::from(pt(410.0, xt)).line(pt(410.0, 130.0)).curve(pt(410.0, 45.0), pt(440.0, bo), pt(490.0, bo)).curve(pt(510.0, bo), pt(525.0, 15.0), pt(535.0, 25.0)), (CUT_DOWN, CUT_ACROSS));
        }
        'σ' => {
            let nib = d.nib.clone();
            d.oval(nib, pt(275.0, X / 2.0 - 10.0), 165.0, xt - X / 2.0 + 10.0);
            d.bar(275.0, 535.0, xt);
        }
        'τ' => {
            d.bar(80.0, 520.0, xt);
            d.add(Spine::from(pt(300.0, xt)).line(pt(300.0, 140.0)).curve(pt(300.0, 40.0), pt(340.0, bo), pt(410.0, bo)).curve(pt(450.0, bo), pt(480.0, 20.0), pt(500.0, 45.0)), (CUT_DOWN, CUT_ACROSS));
        }
        'φ' | 'Φ' => {
            let (centre, rx, ry, bottom, top) = if c == 'φ' { (X / 2.0, 205.0, xo - X / 2.0, DESCENT, ASCENT) } else { (350.0, 225.0, 200.0, 0.0, CAP) };
            let nib = d.nib.clone();
            d.oval(nib, pt(MIDDLE, centre), rx, ry);
            d.stem(MIDDLE, bottom, top);
        }
        'ω' => d.add(
            Spine::from(pt(150.0, X))
                .curve(pt(90.0, 330.0), pt(90.0, bo), pt(200.0, bo))
                .curve(pt(270.0, bo), pt(300.0, 80.0), pt(300.0, 230.0))
                .curve(pt(300.0, 80.0), pt(330.0, bo), pt(400.0, bo))
                .curve(pt(510.0, bo), pt(510.0, 330.0), pt(450.0, X)),
            (End::Round, End::Round),
        ),
        'Δ' | '∆' => {
            let nib = d.nib.clone();
            d.outline(nib, &[pt(75.0, b), pt(525.0, b), pt(MIDDLE, ct)]);
        }
        'Σ' => {
            d.bar(110.0, 490.0, ct);
            d.bar(110.0, 495.0, b);
            let nib = d.nib.clone();
            d.polyline(nib, &[pt(135.0, ct), pt(340.0, 360.0), pt(135.0, b)], (End::Round, End::Round));
        }
        '\u{3A9}' | '\u{2126}' => {
            d.bar(85.0, 240.0, b);
            d.bar(360.0, 515.0, b);
            d.add(
                Spine::from(pt(220.0, b))
                    .curve(pt(130.0, 160.0), pt(95.0, 270.0), pt(95.0, 390.0))
                    .curve(pt(95.0, 580.0), pt(185.0, co), pt(300.0, co))
                    .curve(pt(415.0, co), pt(505.0, 580.0), pt(505.0, 390.0))
                    .curve(pt(505.0, 270.0), pt(470.0, 160.0), pt(380.0, b)),
                (End::Round, End::Round),
            );
        }
        _ => panic!("pll has no drawing for {c:?}"),
    }
}

fn anchor(base: char) -> f64 {
    match base {
        'ı' => 310.0,
        _ => MIDDLE,
    }
}

fn small(d: &mut Draw, c: char, k: Point, to: Point) {
    let (nib, weight, h) = (d.nib.clone(), d.weight, d.h);
    d.weight = weight.scaled((k.y * 1.25).min(0.8));
    d.nib = Nib::oval(d.weight.stem, d.weight.bar, 0.0);
    d.h = d.weight.bar / 2.0;
    let from = d.mark();
    draw(c, d);
    d.scaled(from, pt(MIDDLE, 0.0), k, to);
    (d.nib, d.weight, d.h) = (nib, weight, h);
}

fn chevron(d: &mut Draw, tip: f64) {
    d.add(Spine::from(pt(tip + 120.0, 470.0)).line(pt(tip, 300.0)).line(pt(tip + 120.0, 130.0)), (End::Square, End::Square));
}

fn notdef(d: &mut Draw) {
    let ct = d.cap_top();
    let b = d.base();
    d.thin_stem(0.8, 120.0, 0.0, CAP);
    d.thin_stem(0.8, 480.0, 0.0, CAP);
    d.bar(120.0, 480.0, b);
    d.bar(120.0, 480.0, ct);
}

pub fn characters() -> impl Iterator<Item = char> {
    coverage::text().chain(coverage::symbols())
}

fn glyph(chars: Vec<char>, style: &Style, weight: Weight, drawing: impl FnOnce(&mut Draw)) -> Glyph {
    let mut d = Draw::new(PROPORTIONS, weight, ADVANCE);
    drawing(&mut d);
    let slant = if chars.iter().any(|&c| boxes::draws(c)) { 0.0 } else { style.slant };
    d.finish(chars, ADVANCE, slant)
}

pub fn glyphs(style: &Style, weight: Weight) -> Vec<Glyph> {
    std::iter::once(glyph(Vec::new(), style, weight, notdef))
        .chain(characters().map(|c| glyph(vec![c], style, weight, |d| draw(c, d))))
        .collect()
}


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

#[sapling::seed(drawn)]
fn pll_draws_its_whole_range_one_cell_wide_as_merged_shapes() -> Result<(), String> {
    let sfnt = regular();
    one_cell_wide(&sfnt, characters())?;
    let face = ttf_parser::Face::parse(&sfnt, 0).map_err(|why| format!("pll does not parse as a font: {why}"))?;
    let contours: Vec<Option<usize>> = "oiB8%".chars().map(|c| contours(&face, c)).collect();
    is(contours, [2, 2, 3, 3, 5].map(Some).to_vec(), "the contours of o, i, B, 8 and %: each glyph's outer shapes and counters")
}

#[sapling::breaks(pll_draws_its_whole_range_one_cell_wide_as_merged_shapes)]
fn pll_draws_no_other_language() -> Result<(), String> {
    one_cell_wide(&regular(), "Жש中".chars())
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

#[sapling::seed(drawn)]
fn box_drawing_fills_the_line_and_stands_upright_in_every_face() -> Result<(), String> {
    upright_through_the_line('│')
}

#[sapling::breaks(box_drawing_fills_the_line_and_stands_upright_in_every_face)]
fn a_letter_leans_in_the_oblique_faces() -> Result<(), String> {
    upright_through_the_line('l')
}
