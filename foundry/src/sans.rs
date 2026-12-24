use crate::draw::{Draw, Proportions, Weight, CUT_ACROSS, CUT_DOWN};
use crate::font::{Glyph, Metrics, Style};
use crate::geometry::{pt, Point};
use crate::outline::{Contour, Segment};
use crate::pen::{Ease, End, Nib, Profile, Spine, LEAN};
use crate::{coverage, marks, pll};

pub struct Design {
    pub family: &'static str,
    pub p: Proportions,
    pub metrics: Metrics,
    pub wide: f64,
    pub geometric: bool,
    pub styles: &'static [(Style, Weight)],
}

const fn style(family: &'static str, style: &'static str, file: &'static str, weight: u16, slant: f64) -> Style {
    Style { family, style, file, weight, bold: weight >= 700, slant, monospace: false }
}

const ITALIC: f64 = 0.17;
const TERMINAL: End = End::Terminal;
const JOIN: f64 = 0.86;
const DOT_OVER_STEM: f64 = 1.07;
const DOT_CLEARANCE: f64 = 115.0;
const FIGURES: f64 = 0.95;
const LEAST_SIDE: f64 = 18.0;
const E_ARM: f64 = 26.0;

const fn grid(l: f64, over: f64, full: f64, regular: f64) -> Proportions {
    let eleventh = l / 11.0;
    Proportions { x: eleventh * 8.0, cap: eleventh * 12.0, ascent: l, descent: -eleventh * 3.0, over, full, regular }
}

const fn metrics(p: Proportions, stroke: i16) -> Metrics {
    Metrics { units_per_em: 1000, ascender: 960, descender: -240, line_gap: 0, x_height: (p.x + 0.5) as i16, cap_height: (p.cap + 0.5) as i16, stroke }
}

const UNSIGNED_GRID: Proportions = grid(700.0, 10.0, 0.6, 84.0);
const SIGNED_GRID: Proportions = grid(700.0, 11.0, 0.56, 86.0);

pub const UNSIGNED: Design = Design {
    family: "Unsigned",
    p: UNSIGNED_GRID,
    metrics: metrics(UNSIGNED_GRID, 73),
    wide: 1.01,
    geometric: false,
    styles: &[
        (style("Unsigned", "Regular", "Unsigned", 400, 0.0), Weight { stem: 84.0, bar: 73.0 }),
        (style("Unsigned", "Bold", "Unsigned-Bold", 700, 0.0), Weight { stem: 146.0, bar: 118.0 }),
        (style("Unsigned", "Italic", "Unsigned-Italic", 400, ITALIC), Weight { stem: 84.0, bar: 73.0 }),
        (style("Unsigned", "Bold Italic", "Unsigned-BoldItalic", 700, ITALIC), Weight { stem: 146.0, bar: 118.0 }),
    ],
};

pub const SIGNED: Design = Design {
    family: "Signed",
    p: SIGNED_GRID,
    metrics: metrics(SIGNED_GRID, 81),
    wide: 1.03,
    geometric: true,
    styles: &[
        (style("Signed", "Regular", "Signed", 400, 0.0), Weight { stem: 86.0, bar: 81.0 }),
        (style("Signed", "Medium", "Signed-Medium", 500, 0.0), Weight { stem: 101.0, bar: 95.0 }),
        (style("Signed", "Semibold", "Signed-Semibold", 600, 0.0), Weight { stem: 116.0, bar: 109.0 }),
        (style("Signed", "Bold", "Signed-Bold", 700, 0.0), Weight { stem: 133.0, bar: 123.0 }),
        (style("Signed", "Black", "Signed-Black", 900, 0.0), Weight { stem: 160.0, bar: 146.0 }),
    ],
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    Straight,
    Round,
    Slant,
}

fn side(s: Side) -> f64 {
    match s {
        Side::Straight => 72.0,
        Side::Round => 47.0,
        Side::Slant => 14.0,
    }
}

#[derive(Clone, Copy)]
struct SShape {
    waist: f64,
    top: f64,
    bottom: f64,
}

struct Sans<'a> {
    s: &'a Design,
    d: Draw,
}

impl Sans<'_> {
    fn frame(&mut self, body: f64, a: Side, b: Side) -> (f64, f64) {
        let half = self.d.weight.stem / 2.0;
        let heavier = self.d.weight.stem - self.s.p.regular;
        let body = body * self.s.wide + if body > 0.0 { heavier * 0.1 } else { 0.0 };
        let looser = -heavier * 0.1;
        let l = side(a) + half + looser;
        let r = l + body;
        self.d.width = r + half + side(b) + looser;
        (l, r)
    }

    fn fixed(&mut self, advance: f64) -> (f64, f64) {
        let advance = advance * FIGURES * self.s.wide + (self.d.weight.stem - self.s.p.regular) * 0.5;
        self.d.width = advance;
        let inset = advance * 0.085 + self.d.weight.stem / 2.0;
        (inset, advance - inset)
    }

    fn centre(&self) -> f64 {
        self.s.p.x / 2.0
    }

    fn upper(&self, y: f64, over: f64) -> f64 {
        y.min(over - self.d.weight.bar * 0.3)
    }

    fn lower(&self, y: f64) -> f64 {
        y.max(self.d.base_over() + self.d.weight.bar * 0.3)
    }

    fn stub(&self) -> f64 {
        self.d.weight.stem / 2.0 + 30.0 + self.d.weight.stem * 0.3
    }

    fn arch(&mut self, nib: Nib, l: f64, r: f64) {
        let spring = self.centre();
        let d = &mut self.d;
        let top = d.x_over();
        let w = r - l;
        let shoulder = d.p.x * 0.68;
        let spine = Spine::from(pt(l, spring))
            .curve(pt(l + w * 0.03, spring + (top - spring) * 0.62), pt(l + w * 0.2, top), pt(l + w * 0.52, top))
            .curve(pt(l + w * 0.84, top), pt(r, top - (top - shoulder) * 0.42), pt(r, shoulder))
            .line(pt(r, 0.0));
        d.with(nib, spine, (End::Round, CUT_DOWN));
    }

    fn springing(&self) -> Nib {
        self.d.pressed(Profile::constant(JOIN).to(0.35, 1.0, Ease::Smooth))
    }

    fn bowl(&mut self, stem: f64, far: f64, top: f64) {
        let centre = self.centre();
        let d = &mut self.d;
        let full = d.p.full;
        let bottom = d.base_over();
        let k = far - stem;
        let near = |t: f64| stem + k * t;
        let reach = (top - centre) * 0.5;
        let spine = Spine::from(pt(stem, centre + reach))
            .curve(pt(near(0.1), top - reach * 0.3), pt(near(0.28), top), pt(near(0.52), top))
            .round(pt(far, top), pt(far, (top + bottom) / 2.0), full)
            .round(pt(far, bottom), pt(near(0.52), bottom), full)
            .curve(pt(near(0.28), bottom), pt(near(0.1), bottom + reach * 0.3), pt(stem, centre - reach));
        let nib = d.pressed(Profile::constant(JOIN).to(0.25, 1.0, Ease::Smooth).to(0.75, 1.0, Ease::Linear).to(1.0, JOIN, Ease::Smooth));
        d.with(nib, spine, (End::Round, End::Round));
    }

    fn oval(&mut self, l: f64, r: f64, bottom: f64, top: f64) {
        let nib = self.d.nib.clone();
        self.d.oval(nib, pt((l + r) / 2.0, (top + bottom) / 2.0), (r - l) / 2.0, (top - bottom) / 2.0);
    }

    fn open(&mut self, l: f64, r: f64, height: f64, over: f64, upper: f64, lower: f64) {
        let (upper, lower) = (self.upper(height * upper, over), self.lower(height * lower));
        let d = &mut self.d;
        let full = d.p.full;
        let bo = d.base_over();
        let m = (l + r) / 2.0;
        let spine = Spine::from_terminal(pt(r, upper), LEAN, pt(m, over))
            .round(pt(l, over), pt(l, height / 2.0), full)
            .round(pt(l, bo), pt(m, bo), full)
            .to_terminal(pt(r, lower), LEAN);
        d.add(spine, (CUT_ACROSS, CUT_ACROSS));
    }

    fn s_curve(&mut self, l: f64, r: f64, height: f64, over: f64, shape: SShape) {
        let SShape { waist, top, bottom } = shape;
        let (top, bottom) = (self.upper(height * top, over), self.lower(height * bottom));
        let d = &mut self.d;
        let full = d.p.full;
        let bo = d.base_over();
        let (w, m) = (r - l, (l + r) / 2.0);
        let (ul, ur) = (l + w * 0.05, r - w * 0.03);
        let um = (ul + ur) / 2.0;
        let y = |t: f64| height * t;
        let spine = Spine::from_terminal(pt(ur, top), LEAN, pt(um, over))
            .round(pt(ul, over), pt(ul, y(0.745)), full)
            .curve(pt(ul, y(0.62)), pt(m - w * (0.17 + waist), y(0.578)), pt(m, y(0.5)))
            .curve(pt(m + w * (0.19 + waist), y(0.422)), pt(r, y(0.38)), pt(r, y(0.255)))
            .round(pt(r, bo), pt(m, bo), full)
            .to_terminal(pt(l, bottom), LEAN);
        d.add(spine, (CUT_ACROSS, CUT_ACROSS));
    }

    fn half_across(&self, from: Point, to: Point) -> f64 {
        self.d.across(from, to)
    }

    fn flush_diagonal(&mut self, right_edge: f64, top: f64, bottom: Point, foot: End) -> f64 {
        let start = (0..4).fold(right_edge, |start, _| right_edge - self.half_across(pt(start, top), bottom));
        self.d.add(Spine::from(pt(start, top)).line(bottom), (CUT_DOWN, foot));
        start
    }

    fn zed(&mut self, l: f64, r: f64, top: f64, bottom: f64) {
        let (stem, bar) = (self.d.weight.stem / 2.0, self.d.weight.bar / 2.0);
        let inset = (0..3).fold(0.0, |inset: f64, _| {
            let angle = (top - bottom).atan2(r - l - 2.0 * inset);
            (stem * stem * angle.sin().powi(2) + bar * bar * angle.cos().powi(2)).sqrt() / angle.sin()
        });
        self.d.diagonal(pt(r - inset, top), pt(l + inset, bottom));
    }

    fn turned(&mut self, from: crate::draw::Mark, height: f64) {
        let w = self.d.width;
        self.d.turned_about(from, pt(w / 2.0, height / 2.0));
    }
}

fn letter(c: char, g: &mut Sans) -> bool {
    let p = g.s.p;
    let (x, cap, ascent, descent) = (p.x, p.cap, p.ascent, p.descent);
    let full = p.full;
    let (b, bo, xt, xo, ct, co) = (g.d.base(), g.d.base_over(), g.d.x_top(), g.d.x_over(), g.d.cap_top(), g.d.cap_over());
    let terminal = TERMINAL;
    let dot = |g: &mut Sans, at: f64| {
        let side = g.d.weight.stem * DOT_OVER_STEM;
        g.d.dot(at, x + DOT_CLEARANCE + side / 2.0, side / g.d.heft());
    };
    match c {
        'a' if g.s.geometric => {
            let (l, r) = g.frame(370.0, Side::Round, Side::Straight);
            g.oval(l, r, bo, xo);
            g.d.stem(r, 0.0, x);
        }
        'a' => {
            let (l, r) = g.frame(350.0, Side::Round, Side::Straight);
            let (w, m) = (r - l, (l + r) / 2.0);
            let lighter = 1.0 - (g.d.heft() - 1.0) * 0.16;
            let bar = g.d.weight.bar * lighter;
            let nib = Nib::oval(g.d.weight.stem, bar, 0.0);
            let (top, bottom) = (x + p.over - bar / 2.0, bar / 2.0 - p.over);
            let arm = pt(l + w * 0.03, x * 0.8);
            g.d.with(
                nib.clone(),
                Spine::from(pt(r, 0.0))
                    .line(pt(r, x * 0.62))
                    .curve(pt(r, x * 0.84), pt(r - w * 0.2, top), pt(m + w * 0.02, top))
                    .curve(pt(m - w * 0.22, top), pt(l + w * 0.1, x * 0.92), arm),
                (CUT_DOWN, End::Square),
            );
            let join = x * 0.575;
            let side = pt(l, (join + bottom) * 0.44);
            g.d.with(
                nib,
                Spine::from(pt(r, join))
                    .curve(pt(r - w * 0.3, join - x * 0.035), pt(l, join + x * 0.02), side)
                    .round(pt(l, bottom), pt(m - w * 0.1, bottom), full)
                    .curve(pt(m + w * 0.14, bottom), pt(r - w * 0.12, x * 0.13), pt(r, x * 0.33)),
                (End::Round, End::Round),
            );
        }
        'b' | 'p' => {
            let (l, r) = g.frame(370.0, Side::Straight, Side::Round);
            if c == 'b' { g.d.stem(l, 0.0, ascent) } else { g.d.stem(l, descent, x) }
            g.bowl(l, r, xo);
        }
        'd' | 'q' => {
            let (l, r) = g.frame(370.0, Side::Round, Side::Straight);
            if c == 'd' { g.d.stem(r, 0.0, ascent) } else { g.d.stem(r, descent, x) }
            g.bowl(r, l, xo);
        }
        'c' => {
            let (l, r) = g.frame(335.0, Side::Round, Side::Round);
            g.open(l, r, x, xo, 0.86, 0.14);
        }
        'e' => {
            let (l, r) = g.frame(370.0, Side::Round, Side::Round);
            let (w, m) = (r - l, (l + r) / 2.0);
            let thick = g.d.weight.bar * 0.78;
            let bar = x * 0.51;
            let half = g.d.weight.stem / 2.0;
            let arm = pt(r - w * 0.03, x * 0.175);
            let rising = Point::at_angle(E_ARM.to_radians());
            g.d.with(Nib::round(thick), Spine::from(pt(l, bar)).line(pt(r + half, bar)), (CUT_ACROSS, CUT_ACROSS));
            g.d.add(
                Spine::from(pt(r, bar - thick / 2.0))
                    .line(pt(r, x * 0.57))
                    .curve(pt(r, x * 0.82), pt(r - w * 0.2, xo), pt(m, xo))
                    .curve(pt(l + w * 0.2, xo), pt(l, x * 0.78), pt(l, bar))
                    .curve(pt(l, x * 0.24), pt(l + w * 0.2, bo), pt(m + w * 0.02, bo))
                    .curve(pt(m + w * 0.2, bo), arm - rising * (w * 0.14), arm),
                (CUT_DOWN, End::Round),
            );
        }
        'f' => {
            let (l, r) = g.frame(190.0, Side::Straight, Side::Slant);
            let lighter = 1.0 - (g.d.heft() - 1.0) * 0.2;
            let bar = g.d.weight.bar * lighter;
            let nib = Nib::oval(g.d.weight.stem, bar, 0.0);
            let top = ascent + p.over - bar / 2.0;
            let s = l + 25.0;
            let bend = s + (r - s) * 0.72;
            g.d.with(
                nib.clone(),
                Spine::from(pt(s, 0.0)).line(pt(s, ascent - 150.0)).curve(pt(s, ascent - 60.0), pt(s + (bend - s) * 0.35, top), pt(bend, top)).line(pt(r, top)),
                (CUT_DOWN, CUT_ACROSS),
            );
            let stub = g.stub();
            g.d.with(nib, Spine::from(pt(s - stub, x - bar / 2.0)).line(pt(r - 10.0, x - bar / 2.0)), (CUT_ACROSS, CUT_ACROSS));
        }
        'g' => {
            let (l, r) = g.frame(370.0, Side::Round, Side::Straight);
            let (w, m) = (r - l, (l + r) / 2.0);
            g.bowl(r, l, xo);
            let tail = g.d.tail();
            g.d.add(Spine::from(pt(r, x)).line(pt(r, 0.0)).curve(pt(r, descent * 0.65), pt(r - w * 0.3, tail), pt(m, tail)).to_terminal(pt(l, descent * 0.62), LEAN), (CUT_DOWN, CUT_ACROSS));
        }
        'h' | 'n' => {
            let (l, r) = g.frame(325.0, Side::Straight, Side::Straight);
            g.d.stem(l, 0.0, if c == 'h' { ascent } else { x });
            let nib = g.springing();
            g.arch(nib, l, r);
        }
        'u' => {
            let from = g.d.mark();
            letter('n', g);
            g.turned(from, x);
        }
        'i' | 'ı' => {
            let (l, _) = g.frame(0.0, Side::Straight, Side::Straight);
            g.d.stem(l, 0.0, x);
            if c == 'i' {
                dot(g, l);
            }
        }
        'j' => {
            let (l, _) = g.frame(0.0, Side::Straight, Side::Straight);
            let tail = g.d.tail();
            g.d.add(Spine::from(pt(l, x)).line(pt(l, -20.0)).curve(pt(l, descent * 0.7), pt(l - 30.0, tail), pt(l - 70.0, tail)).to_terminal(pt(l - 150.0, descent * 0.62), LEAN), (CUT_DOWN, CUT_ACROSS));
            dot(g, l);
        }
        'k' => {
            let (l, r) = g.frame(330.0, Side::Straight, Side::Slant);
            g.d.stem(l, 0.0, ascent);
            let s = g.d.weight.stem / 2.0;
            let centre = g.centre();
            let low = x * 0.32;
            g.d.diagonal(pt(r, x), pt(l + s, low));
            let on_arm = l + s + (r - l - s) * (centre - low) / (x - low);
            g.d.diagonal(pt(on_arm, centre), pt(r + 10.0, 0.0));
        }
        'l' => {
            let (l, _) = g.frame(0.0, Side::Straight, Side::Straight);
            g.d.stem(l, 0.0, ascent);
        }
        'm' => {
            let (l, r) = g.frame(540.0, Side::Straight, Side::Straight);
            let mid = (l + r) / 2.0;
            g.d.thin_stem(0.92, l, 0.0, x);
            let spring = g.springing();
            let nib = Nib { width: spring.width.scaled(0.92), ..spring };
            g.arch(nib.clone(), l, mid);
            g.arch(nib, mid, r);
        }
        'o' => {
            let (l, r) = g.frame(390.0, Side::Round, Side::Round);
            g.oval(l, r, bo, xo);
        }
        'r' => {
            let (l, r) = g.frame(240.0, Side::Straight, Side::Slant);
            g.d.stem(l, 0.0, x);
            let nib = g.springing();
            let w = r - l;
            let arm = g.upper(x * 0.9, xo);
            g.d.with(nib, Spine::from(pt(l, x * 0.5)).curve(pt(l, x * 0.8), pt(l + w * 0.18, xo), pt(l + w * 0.42, xo)).to_terminal(pt(r, arm), LEAN), (End::Round, CUT_ACROSS));
        }
        's' => {
            let (l, r) = g.frame(335.0, Side::Round, Side::Round);
            g.s_curve(l, r, x, xo, SShape { waist: 0.08, top: 0.88, bottom: 0.12 });
        }
        't' => {
            let (l, r) = g.frame(215.0, Side::Slant, Side::Slant);
            let s = l + 55.0;
            let foot = bo + g.d.weight.bar * 0.15;
            g.d.add(Spine::from(pt(s, ascent)).line(pt(s, 130.0)).curve(pt(s, 40.0), pt(s + 40.0, bo), pt(s + 95.0, bo)).to_terminal(pt(r, foot), LEAN), (CUT_DOWN, CUT_ACROSS));
            let stub = g.stub();
            g.d.bar(s - stub, r - 30.0, xt);
        }
        'v' => {
            let (l, r) = g.frame(420.0, Side::Slant, Side::Slant);
            let m = (l + r) / 2.0;
            g.d.diagonal(pt(l, x), pt(m, 0.0));
            g.d.diagonal(pt(r, x), pt(m, 0.0));
        }
        'w' => {
            let (l, r) = g.frame(620.0, Side::Slant, Side::Slant);
            let (w, m) = (r - l, (l + r) / 2.0);
            let (q1, q3) = (l + w * 0.24, r - w * 0.24);
            for (top, bottom) in [(l, q1), (m, q1), (m, q3), (r, q3)] {
                g.d.thin_diagonal(0.9, pt(top, x), pt(bottom, 0.0));
            }
        }
        'x' => {
            let (l, r) = g.frame(400.0, Side::Slant, Side::Slant);
            g.d.diagonal(pt(l, x), pt(r, 0.0));
            g.d.diagonal(pt(r, x), pt(l, 0.0));
        }
        'y' => {
            let (l, r) = g.frame(420.0, Side::Slant, Side::Slant);
            let (w, m) = (r - l, (l + r) / 2.0);
            let fork = pt(m + w * 0.04, 0.0);
            let run = (r - fork.x) / x;
            g.d.diagonal(pt(l, x), fork);
            g.d.diagonal(pt(r, x), pt(fork.x + run * descent, descent));
        }
        'z' => {
            let (l, r) = g.frame(330.0, Side::Slant, Side::Slant);
            g.d.bar(l, r, xt);
            g.d.bar(l, r, b);
            g.zed(l, r, xt, b);
        }
        'A' => {
            let (l, r) = g.frame(560.0, Side::Slant, Side::Slant);
            let m = (l + r) / 2.0;
            g.d.diagonal(pt(m, cap), pt(l, 0.0));
            g.d.diagonal(pt(m, cap), pt(r, 0.0));
            let y = cap * 0.27;
            let at = |edge: f64| m + (edge - m) * (cap - y) / cap;
            g.d.bar(at(l), at(r), y);
        }
        'B' => {
            let (l, r) = g.frame(390.0, Side::Straight, Side::Round);
            let w = r - l;
            let mid = cap * 0.52;
            g.d.stem(l, 0.0, cap);
            g.d.add(Spine::from(pt(l, ct)).line(pt(l + w * 0.55, ct)).round(pt(r - w * 0.08, ct), pt(r - w * 0.08, (ct + mid) / 2.0), full).round(pt(r - w * 0.08, mid), pt(l + w * 0.55, mid), full).line(pt(l, mid)), (CUT_ACROSS, CUT_ACROSS));
            g.d.add(Spine::from(pt(l, mid)).line(pt(l + w * 0.58, mid)).round(pt(r, mid), pt(r, (mid + b) / 2.0), full).round(pt(r, b), pt(l + w * 0.58, b), full).line(pt(l, b)), (CUT_ACROSS, CUT_ACROSS));
        }
        'C' => {
            let (l, r) = g.frame(500.0, Side::Round, Side::Round);
            g.open(l, r, cap, co, 0.89, 0.11);
        }
        'D' => {
            let (l, r) = g.frame(470.0, Side::Straight, Side::Round);
            let w = r - l;
            g.d.stem(l, 0.0, cap);
            g.d.add(Spine::from(pt(l, ct)).line(pt(l + w * 0.42, ct)).round(pt(r, ct), pt(r, cap / 2.0), 0.6).round(pt(r, b), pt(l + w * 0.42, b), 0.6).line(pt(l, b)), (CUT_ACROSS, CUT_ACROSS));
        }
        'E' | 'F' => {
            let (l, r) = g.frame(if c == 'E' { 355.0 } else { 335.0 }, Side::Straight, Side::Slant);
            g.d.stem(l, 0.0, cap);
            g.d.bar(l, r, ct);
            g.d.bar(l, r - (r - l) * 0.06, cap * if c == 'E' { 0.5 } else { 0.49 });
            if c == 'E' {
                g.d.bar(l, r, b);
            }
        }
        'G' => {
            let (l, r) = g.frame(520.0, Side::Round, Side::Round);
            let (w, m) = (r - l, (l + r) / 2.0);
            let join = cap * 0.46;
            let upper = g.upper(cap * 0.88, co);
            g.d.add(
                Spine::from_terminal(pt(r, upper), LEAN, pt(m, co)).round(pt(l, co), pt(l, cap / 2.0), full).round(pt(l, bo), pt(m, bo), full).round(pt(r, bo), pt(r, cap * 0.36), full).line(pt(r, join)),
                (CUT_ACROSS, CUT_DOWN),
            );
            let h = g.d.h;
            g.d.bar(m + w * 0.04, r, join - h);
        }
        'H' => {
            let (l, r) = g.frame(470.0, Side::Straight, Side::Straight);
            g.d.stem(l, 0.0, cap);
            g.d.stem(r, 0.0, cap);
            g.d.bar(l, r, cap * 0.5);
        }
        'I' => {
            let (l, _) = g.frame(0.0, Side::Straight, Side::Straight);
            g.d.stem(l, 0.0, cap);
        }
        'J' => {
            let (l, r) = g.frame(300.0, Side::Slant, Side::Straight);
            let m = (l + r) / 2.0;
            let lower = g.lower(cap * 0.12);
            g.d.add(Spine::from(pt(r, cap)).line(pt(r, cap * 0.32)).round(pt(r, bo), pt(m, bo), full).to_terminal(pt(l, lower), LEAN), (CUT_DOWN, CUT_ACROSS));
        }
        'K' => {
            let (l, r) = g.frame(450.0, Side::Straight, Side::Slant);
            let s = g.d.weight.stem / 2.0;
            g.d.stem(l, 0.0, cap);
            g.d.diagonal(pt(r, cap), pt(l + s, cap * 0.32));
            g.d.diagonal(pt(l + (r - l) * 0.33, cap * 0.53), pt(r + 15.0, 0.0));
        }
        'L' => {
            let (l, r) = g.frame(335.0, Side::Straight, Side::Slant);
            g.d.stem(l, 0.0, cap);
            g.d.bar(l, r, b);
        }
        'M' => {
            let (l, r) = g.frame(600.0, Side::Straight, Side::Straight);
            let m = (l + r) / 2.0;
            g.d.thin_stem(0.9, l, 0.0, cap);
            g.d.thin_stem(0.9, r, 0.0, cap);
            g.d.thin_diagonal(0.85, pt(l + 10.0, cap), pt(m, 0.0));
            g.d.thin_diagonal(0.85, pt(r - 10.0, cap), pt(m, 0.0));
        }
        'N' => {
            let (l, r) = g.frame(470.0, Side::Straight, Side::Straight);
            g.d.stem(l, 0.0, cap);
            g.d.stem(r, 0.0, cap);
            g.d.diagonal(pt(l + 10.0, cap), pt(r - 10.0, 0.0));
        }
        'O' | 'Q' => {
            let (l, r) = g.frame(580.0, Side::Round, Side::Round);
            g.oval(l, r, bo, co);
            if c == 'Q' {
                let (w, m) = (r - l, (l + r) / 2.0);
                let nib = g.d.pressed(Profile::constant(0.85).to(0.5, 1.1, Ease::Smooth).to(1.0, 0.8, Ease::Smooth));
                g.d.with(nib, Spine::from(pt(m + w * 0.12, cap * 0.2)).curve(pt(m + w * 0.25, cap * 0.05), pt(r - w * 0.1, -40.0), pt(r + 25.0, -80.0)), (End::Round, End::Round));
            }
        }
        'P' | 'R' | 'Þ' => {
            let (l, r) = g.frame(if c == 'R' { 430.0 } else { 410.0 }, Side::Straight, if c == 'R' { Side::Slant } else { Side::Round });
            let w = r - l;
            let (top, bottom) = match c {
                'Þ' => (cap * 0.78, cap * 0.2),
                _ => (ct, cap * 0.43),
            };
            let reach = if c == 'R' { r - w * 0.05 } else { r };
            g.d.stem(l, 0.0, cap);
            g.d.add(Spine::from(pt(l, top)).line(pt(l + w * 0.55, top)).round(pt(reach, top), pt(reach, (top + bottom) / 2.0), full).round(pt(reach, bottom), pt(l + w * 0.55, bottom), full).line(pt(l, bottom)), (CUT_ACROSS, CUT_ACROSS));
            if c == 'R' {
                g.d.diagonal(pt(l + w * 0.48, bottom), pt(r + 10.0, 0.0));
            }
        }
        'S' => {
            let (l, r) = g.frame(440.0, Side::Round, Side::Round);
            g.s_curve(l, r, cap, co, SShape { waist: 0.0, top: 0.9, bottom: 0.11 });
        }
        'T' => {
            let (l, r) = g.frame(500.0, Side::Slant, Side::Slant);
            g.d.bar(l - 10.0, r + 10.0, ct);
            g.d.stem((l + r) / 2.0, 0.0, cap);
        }
        'U' => {
            let (l, r) = g.frame(470.0, Side::Straight, Side::Straight);
            let m = (l + r) / 2.0;
            g.d.add(Spine::from(pt(l, cap)).line(pt(l, cap * 0.36)).round(pt(l, bo), pt(m, bo), full).round(pt(r, bo), pt(r, cap * 0.36), full).line(pt(r, cap)), (CUT_DOWN, CUT_DOWN));
        }
        'V' => {
            let (l, r) = g.frame(560.0, Side::Slant, Side::Slant);
            let m = (l + r) / 2.0;
            g.d.diagonal(pt(l, cap), pt(m, 0.0));
            g.d.diagonal(pt(r, cap), pt(m, 0.0));
        }
        'W' => {
            let (l, r) = g.frame(860.0, Side::Slant, Side::Slant);
            let (w, m) = (r - l, (l + r) / 2.0);
            let (q1, q3) = (l + w * 0.24, r - w * 0.24);
            for (top, bottom) in [(l, q1), (m, q1), (m, q3), (r, q3)] {
                g.d.thin_diagonal(0.9, pt(top, cap), pt(bottom, 0.0));
            }
        }
        'X' => {
            let (l, r) = g.frame(520.0, Side::Slant, Side::Slant);
            g.d.diagonal(pt(l, cap), pt(r, 0.0));
            g.d.diagonal(pt(r, cap), pt(l, 0.0));
        }
        'Y' => {
            let (l, r) = g.frame(540.0, Side::Slant, Side::Slant);
            let m = (l + r) / 2.0;
            g.d.diagonal(pt(l, cap), pt(m, cap * 0.44));
            g.d.diagonal(pt(r, cap), pt(m, cap * 0.44));
            g.d.stem(m, 0.0, cap * 0.47);
        }
        'Z' => {
            let (l, r) = g.frame(460.0, Side::Slant, Side::Slant);
            g.d.bar(l, r, ct);
            g.d.bar(l, r, b);
            g.zed(l, r, ct, b);
        }
        '0' => {
            let (l, r) = g.fixed(580.0);
            g.oval(l, r, bo, co);
        }
        '1' => {
            let (l, r) = g.fixed(580.0);
            let stem = (l + r) / 2.0 + 30.0;
            let half = g.d.weight.stem / 2.0;
            g.d.stem(stem, 0.0, cap);
            g.flush_diagonal(stem + half, cap, pt(l + 10.0, cap * 0.76), terminal);
        }
        '2' => {
            let (l, r) = g.fixed(580.0);
            let (w, m) = (r - l, (l + r) / 2.0);
            let start = g.upper(cap * 0.88, co);
            let foot = l + g.half_across(pt(r, cap * 0.5), pt(l, b));
            g.d.add(
                Spine::from_terminal(pt(l, start), LEAN, pt(m, co))
                    .round(pt(r, co), pt(r, cap * 0.68), full)
                    .curve(pt(r, cap * 0.5), pt(l + w * 0.35, cap * 0.32), pt(foot, b)),
                (CUT_ACROSS, CUT_DOWN),
            );
            g.d.bar(l, r, b);
        }
        '3' => {
            let (l, r) = g.fixed(580.0);
            let (w, m) = (r - l, (l + r) / 2.0);
            let mid = cap * 0.54;
            let (upper, lower) = (g.upper(cap * 0.91, co), g.lower(cap * 0.1));
            let inner = r - w * 0.06;
            g.d.add(
                Spine::from_terminal(pt(l, upper), LEAN, pt(m - w * 0.02, co))
                    .round(pt(inner, co), pt(inner, (co + mid) / 2.0), full)
                    .round(pt(inner, mid), pt(m - w * 0.12, mid), full),
                (CUT_ACROSS, CUT_ACROSS),
            );
            g.d.add(
                Spine::from(pt(m - w * 0.12, mid))
                    .line(pt(m - w * 0.02, mid))
                    .round(pt(r, mid), pt(r, (mid + bo) / 2.0), full)
                    .round(pt(r, bo), pt(m, bo), full)
                    .to_terminal(pt(l, lower), LEAN),
                (CUT_ACROSS, CUT_ACROSS),
            );
        }
        '4' => {
            let (l, r) = g.fixed(580.0);
            let w = r - l;
            let half = g.d.weight.stem / 2.0;
            let (left, stem) = (l - half, r - w * 0.12);
            let crossing = cap * 0.3;
            g.d.stem(stem, 0.0, cap);
            g.d.bar(left, r + half, crossing);
            let foot = left + g.half_across(pt(stem, cap), pt(left, crossing));
            g.flush_diagonal(stem, cap, pt(foot, crossing), CUT_DOWN);
        }
        '5' => {
            let (l, r) = g.fixed(580.0);
            let (w, m) = (r - l, (l + r) / 2.0);
            let post = l + w * 0.08;
            let join = cap * 0.47;
            let shoulder = cap * 0.6;
            let lower = g.lower(cap * 0.09);
            g.d.bar(post, r - w * 0.02, ct);
            g.d.stem(post, join, cap);
            g.d.add(
                Spine::from(pt(post, join))
                    .curve(pt(post, shoulder), pt(m - w * 0.16, shoulder), pt(m, shoulder))
                    .round(pt(r, shoulder), pt(r, (shoulder + bo) / 2.0), full)
                    .round(pt(r, bo), pt(m, bo), full)
                    .to_terminal(pt(l, lower), LEAN),
                (CUT_DOWN, CUT_ACROSS),
            );
        }
        '6' | '9' => {
            let from = g.d.mark();
            let (l, r) = g.fixed(580.0);
            let (w, m) = (r - l, (l + r) / 2.0);
            let bowl = cap * 0.6;
            let upper = g.upper(cap * 0.92, co);
            g.oval(l, r, bo, bowl);
            g.d.add(
                Spine::from_terminal(pt(r - w * 0.04, upper), LEAN, pt(m + w * 0.02, co))
                    .round(pt(l, co), pt(l, cap * 0.5), full)
                    .line(pt(l, cap * 0.3)),
                (CUT_ACROSS, CUT_DOWN),
            );
            if c == '9' {
                g.turned(from, cap);
            }
        }
        '7' => {
            let (l, r) = g.fixed(580.0);
            let w = r - l;
            let start = g.flush_diagonal(r, cap, pt(l + w * 0.3, 0.0), CUT_DOWN);
            g.d.bar(l, start, ct);
        }
        '8' => {
            let (l, r) = g.fixed(580.0);
            let w = r - l;
            let mid = cap * 0.54;
            g.oval(l + w * 0.06, r - w * 0.06, mid, co);
            g.oval(l, r, bo, mid);
        }
        '&' => {
            let (l, r) = g.frame(470.0, Side::Round, Side::Slant);
            let (w, m) = (r - l, (l + r) / 2.0);
            let (foot, cross) = (pt(r + 10.0, 0.0), pt(l + w * 0.28, cap * 0.6));
            let up = (cross - foot).unit();
            let (left, right, loop_mid) = (l + w * 0.12, m + w * 0.2, cap * 0.79);
            let top = pt((left + right) / 2.0, co);
            g.d.add(Spine::from(foot).line(cross), (CUT_DOWN, End::Round));
            g.d.add(
                Spine::from(cross)
                    .curve(cross + up * (cap * 0.08), pt(left, cap * 0.7), pt(left, loop_mid))
                    .round(pt(left, co), top, full)
                    .round(pt(right, co), pt(right, loop_mid), full)
                    .curve(pt(right, cap * 0.66), pt(l + w * 0.24, cap * 0.56), pt(l + w * 0.08, cap * 0.42))
                    .curve(pt(l + w * 0.02, cap * 0.36), pt(l, cap * 0.3), pt(l, cap * 0.24))
                    .round(pt(l, bo), pt(m - w * 0.06, bo), full)
                    .curve(pt(m + w * 0.26, bo), pt(r, cap * 0.2), pt(r, cap * 0.42)),
                (End::Round, CUT_DOWN),
            );
        }
        'Æ' => {
            let (l, r) = g.frame(720.0, Side::Slant, Side::Slant);
            let e = l + (r - l) * 0.46;
            g.d.diagonal(pt(e + 20.0, cap), pt(l, 0.0));
            g.d.stem(e, 0.0, cap);
            g.d.bar(e, r, ct);
            g.d.bar(e, r - 20.0, cap * 0.52);
            g.d.bar(e, r, b);
            let y = cap * 0.27;
            g.d.bar(l + (e - l) * 0.27, e, y);
        }
        'Ð' => {
            letter('D', g);
            let s = g.d.weight.stem;
            let l = side(Side::Straight) + s / 2.0;
            g.d.bar(l - 60.0, l + 150.0, cap * 0.5);
        }
        'Ø' | 'ø' => {
            letter(if c == 'Ø' { 'O' } else { 'o' }, g);
            let (w, top) = (g.d.width, if c == 'Ø' { cap + 40.0 } else { x + 35.0 });
            let nib = g.d.thin(0.85);
            g.d.with(nib, Spine::from(pt(w * 0.14, -40.0)).line(pt(w * 0.86, top)), (End::Round, End::Round));
        }
        'þ' => {
            let (l, r) = g.frame(370.0, Side::Straight, Side::Round);
            g.d.stem(l, descent, ascent);
            g.bowl(l, r, xo);
        }
        _ => return false,
    }
    true
}

fn space(c: char, s: &Design) -> Option<f64> {
    let em = s.metrics.units_per_em as f64;
    Some(match c {
        ' ' | '\u{A0}' => 250.0 * s.wide,
        '\u{2000}' | '\u{2002}' => em / 2.0,
        '\u{2001}' | '\u{2003}' => em,
        '\u{2004}' => em / 3.0,
        '\u{2005}' => em / 4.0,
        '\u{2006}' => em / 6.0,
        '\u{2007}' => 580.0 * FIGURES * s.wide,
        '\u{2008}' => 250.0 * s.wide,
        '\u{2009}' | '\u{202F}' => em / 5.0,
        '\u{200A}' => em / 10.0,
        '\u{205F}' => em * 4.0 / 18.0,
        _ => return None,
    })
}

fn borrowing(c: char) -> (f64, f64) {
    match c {
        ':' | ';' => (400.0, 0.0),
        '!' | '¡' | '\'' | ',' | '.' | '·' | '‘' | '’' | '‚' | '‛' | '․' | '‧' | '′' | '‵' => (320.0, 0.0),
        '|' | '¦' => (260.0, 0.0),
        '"' => (520.0, 1.4),
        '“' | '”' | '„' | '‟' | '″' | '‶' => (420.0, 0.0),
        '‴' | '‷' => (560.0, 0.0),
        '(' | ')' | '[' | ']' => (330.0, 0.0),
        '{' | '}' => (350.0, 0.0),
        '`' => (300.0, 0.0),
        '*' => (460.0, 0.0),
        '‹' | '›' => (330.0, 0.0),
        '°' | 'ª' | 'º' | '¹' | '²' | '³' => (400.0, 0.0),
        '¨' | '´' | '¸' | '¯' | 'ˆ' | '˜' => (360.0, 0.0),
        '•' | '‣' => (420.0, 0.0),
        '‖' => (480.0, 1.4),
        '‼' => (480.0, 0.0),
        '∫' => (500.0, 0.0),
        '-' | '‐' | '‑' | '\u{AD}' => (420.0, 0.85),
        '/' | '\\' => (390.0, 0.75),
        '⁄' => (200.0, 0.4),
        '_' | '‾' => (500.0, 0.9),
        '?' | '¿' | '‽' => (500.0, 0.95),
        '%' => (820.0, 1.3),
        '‰' => (1080.0, 1.75),
        '‱' => (1320.0, 2.15),
        '@' => (920.0, 1.45),
        '©' | '®' => (860.0, 1.35),
        '¼' | '½' | '¾' => (860.0, 1.35),
        '™' => (900.0, 1.4),
        '…' => (840.0, 1.4),
        '‥' => (560.0, 0.85),
        '—' | '―' => (1000.0, 1.0 / 0.6),
        '–' => (560.0, 1.0),
        '«' | '»' => (520.0, 0.95),
        'æ' => (860.0, 1.45),
        'œ' => (900.0, 1.5),
        'Œ' => (980.0, 1.6),
        '∞' => (820.0, 1.35),
        '※' => (700.0, 1.1),
        '⁇' | '⁈' | '⁉' => (640.0, 1.05),
        'Δ' | '∆' | 'Σ' | 'Φ' | '\u{3A9}' | '\u{2126}' => (650.0, 1.08),
        _ => (580.0, 0.97),
    }
}

fn borrowed(c: char, g: &mut Sans) {
    let (advance, k) = borrowing(c);
    let advance = advance * g.s.wide + (g.d.weight.stem - g.s.p.regular) * 0.8;
    let k = if k == 0.0 { 1.0 } else { k * g.s.wide };
    let mut t = Draw::new(pll::PROPORTIONS, g.d.weight, 600.0);
    pll::draw(c, &mut t);
    let (to, from) = (g.s.p, pll::PROPORTIONS);
    let fence = matches!(c, '(' | ')' | '[' | ']' | '{' | '}');
    let y = move |y: f64| {
        if fence {
            to.descent + (y - from.descent) * (to.ascent - to.descent) / (from.ascent - from.descent)
        } else if y < 0.0 {
            y * to.descent / from.descent
        } else if y <= from.x {
            y * to.x / from.x
        } else {
            to.x + (y - from.x) * (to.cap - to.x) / (from.cap - from.x)
        }
    };
    let middle = advance / 2.0;
    let place = move |p: Point| pt(middle + (p.x - 300.0) * k, y(p.y));
    let mark = g.d.mark();
    g.d.strokes.extend(t.strokes.into_iter().map(squared_where_oblique));
    g.d.fills.extend(t.fills);
    g.d.mapped(mark, place, move |a: f64| a.sin().atan2(a.cos() * k));
    g.d.width = advance;
}

fn squared_where_oblique(mut stroke: crate::pen::Stroke) -> crate::pen::Stroke {
    let (start, end) = stroke.spine.leaving();
    let square = |e: End, travel: Point| match e {
        End::Cut(angle) if Point::at_angle(angle).dot(travel).abs() > 0.6 => End::Square,
        e => e,
    };
    stroke.ends = (square(stroke.ends.0, start), square(stroke.ends.1, end));
    stroke
}

fn draw(c: char, g: &mut Sans) {
    if let Some(width) = space(c, g.s) {
        g.d.width = width;
        return;
    }
    if let Some((base, accent)) = marks::accented(c)
        && base != ' '
    {
        draw(base, g);
        let (y, tall) = marks::over(&g.d, base);
        let middle = g.d.middle();
        marks::accent(&mut g.d, accent, middle, y, tall);
        return;
    }
    if !letter(c, g) {
        borrowed(c, g);
    }
}

fn notdef(g: &mut Sans) {
    let (l, r) = g.frame(360.0, Side::Straight, Side::Straight);
    let (cap, b, ct) = (g.s.p.cap, g.d.base(), g.d.cap_top());
    g.d.thin_stem(0.8, l, 0.0, cap);
    g.d.thin_stem(0.8, r, 0.0, cap);
    g.d.thin_bar(0.8, l, r, b);
    g.d.thin_bar(0.8, l, r, ct);
}

fn glyph(s: &Design, style: &Style, weight: Weight, chars: Vec<char>, drawing: impl FnOnce(&mut Sans)) -> Glyph {
    let mut g = Sans { s, d: Draw::new(s.p, weight, 0.0) };
    drawing(&mut g);
    let advance = g.d.width;
    g.d.finish(chars, advance, style.slant)
}

fn points(contour: &Contour) -> impl Iterator<Item = Point> + '_ {
    std::iter::once(contour.start).chain(contour.segments.iter().flat_map(|segment| match *segment {
        Segment::Line(end) => [end, end],
        Segment::Quad(control, end) => [control, end],
    }))
}

fn ink_above_baseline(contours: &[Contour]) -> Option<(f64, f64)> {
    contours.iter().flat_map(points).filter(|p| p.y >= 0.0).fold(None, |reach, p| match reach {
        None => Some((p.x, p.x)),
        Some((left, right)) => Some((left.min(p.x), right.max(p.x))),
    })
}

fn with_least_sides(glyph: Glyph) -> Glyph {
    let Some((left, right)) = ink_above_baseline(&glyph.contours) else {
        return glyph;
    };
    let shift = (LEAST_SIDE - left).max(0.0);
    let gap = f64::from(glyph.advance) - right;
    let grow = (LEAST_SIDE - gap).max(0.0);
    let advance = f64::from(glyph.advance) + shift + grow;
    moved(glyph, shift, advance)
}

fn point_side(c: char) -> Option<f64> {
    match c {
        '.' | ',' | ':' | ';' | '!' | '¡' | '·' | '…' | '‥' | '․' | '‧' | '‼' => Some(56.0),
        '\'' | '"' | '‘' | '’' | '‚' | '‛' | '“' | '”' | '„' | '‟' | '′' | '″' | '‴' | '‵' | '‶' | '‷' => Some(48.0),
        '(' | ')' | '[' | ']' | '{' | '}' => Some(44.0),
        '-' | '‐' | '‑' | '\u{AD}' => Some(40.0),
        '?' | '¿' | '‽' | '⁇' | '⁈' | '⁉' => Some(34.0),
        _ => None,
    }
}

fn with_sides(drawn: Glyph, upright: &Glyph, side: f64) -> Glyph {
    let (left, right) = upright.contours.iter().flat_map(points).fold((f64::INFINITY, f64::NEG_INFINITY), |(left, right), p| (left.min(p.x), right.max(p.x)));
    moved(drawn, side - left, right - left + 2.0 * side)
}

fn moved(mut glyph: Glyph, shift: f64, advance: f64) -> Glyph {
    for contour in &mut glyph.contours {
        contour.start.x += shift;
        for segment in &mut contour.segments {
            match segment {
                Segment::Line(end) => end.x += shift,
                Segment::Quad(control, end) => {
                    control.x += shift;
                    end.x += shift;
                }
            }
        }
    }
    glyph.advance = advance.round() as u16;
    glyph
}

pub fn glyphs(s: &Design, style: &Style, weight: Weight) -> Vec<Glyph> {
    std::iter::once(glyph(s, style, weight, Vec::new(), notdef))
        .chain(coverage::text().map(|c| {
            let drawn = glyph(s, style, weight, vec![c], |g| draw(c, g));
            match point_side(c) {
                Some(side) => with_sides(drawn, &glyph(s, &Style { slant: 0.0, ..*style }, weight, vec![c], |g| draw(c, g)), side),
                None if c.is_alphabetic() => with_least_sides(drawn),
                None => drawn,
            }
        }))
        .collect()
}
