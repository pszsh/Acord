use crate::draw::{Draw, Proportions, Weight, CUT_ACROSS, CUT_DOWN};
use crate::font::{Glyph, Metrics, Style};
use crate::geometry::{pt, Point};
use crate::outline::{Contour, Segment};
use crate::pen::{Ease, End, Nib, Profile, Spine};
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
const TERMINAL: End = CUT_ACROSS;
const JOIN: f64 = 0.86;
const DOT_OVER_STEM: f64 = 1.07;
const DOT_CLEARANCE: f64 = 115.0;
const LEAST_SIDE: f64 = 30.0;

const fn grid(l: f64, over: f64, full: f64, regular: f64) -> Proportions {
    let eleventh = l / 11.0;
    Proportions { x: eleventh * 8.0, cap: eleventh * 12.0, ascent: l, descent: -eleventh * 3.0, over, full, regular }
}

const fn metrics(p: Proportions, stroke: i16) -> Metrics {
    Metrics { units_per_em: 1000, ascender: 960, descender: -240, line_gap: 0, x_height: (p.x + 0.5) as i16, cap_height: (p.cap + 0.5) as i16, stroke }
}

const UNSIGNED_GRID: Proportions = grid(750.0, 11.0, 0.6, 84.0);
const SIGNED_GRID: Proportions = grid(750.0, 12.0, 0.56, 92.0);

pub const UNSIGNED: Design = Design {
    family: "Unsigned",
    p: UNSIGNED_GRID,
    metrics: metrics(UNSIGNED_GRID, 74),
    wide: 1.08,
    geometric: false,
    styles: &[
        (style("Unsigned", "Regular", "Unsigned", 400, 0.0), Weight { stem: 84.0, bar: 74.0 }),
        (style("Unsigned", "Bold", "Unsigned-Bold", 700, 0.0), Weight { stem: 160.0, bar: 136.0 }),
        (style("Unsigned", "Italic", "Unsigned-Italic", 400, ITALIC), Weight { stem: 84.0, bar: 74.0 }),
        (style("Unsigned", "Bold Italic", "Unsigned-BoldItalic", 700, ITALIC), Weight { stem: 160.0, bar: 136.0 }),
    ],
};

pub const SIGNED: Design = Design {
    family: "Signed",
    p: SIGNED_GRID,
    metrics: metrics(SIGNED_GRID, 84),
    wide: 1.1,
    geometric: true,
    styles: &[
        (style("Signed", "Regular", "Signed", 400, 0.0), Weight { stem: 92.0, bar: 87.0 }),
        (style("Signed", "Medium", "Signed-Medium", 500, 0.0), Weight { stem: 108.0, bar: 102.0 }),
        (style("Signed", "Semibold", "Signed-Semibold", 600, 0.0), Weight { stem: 124.0, bar: 117.0 }),
        (style("Signed", "Bold", "Signed-Bold", 700, 0.0), Weight { stem: 142.0, bar: 134.0 }),
        (style("Signed", "Black", "Signed-Black", 900, 0.0), Weight { stem: 172.0, bar: 162.0 }),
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
        Side::Straight => 88.0,
        Side::Round => 58.0,
        Side::Slant => 20.0,
    }
}

#[derive(Clone, Copy)]
struct SShape {
    waist: f64,
    top: f64,
    bottom: f64,
    reach: f64,
}

struct Sans<'a> {
    s: &'a Design,
    d: Draw,
}

impl Sans<'_> {
    fn frame(&mut self, body: f64, a: Side, b: Side) -> (f64, f64) {
        let half = self.d.weight.stem / 2.0;
        let heavier = self.d.weight.stem - self.s.p.regular;
        let body = body * self.s.wide + if body > 0.0 { heavier * 0.4 } else { 0.0 };
        let tighter = heavier * 0.2;
        let l = side(a) + half - tighter;
        let r = l + body;
        self.d.width = r + half + side(b) - tighter;
        (l, r)
    }

    fn fixed(&mut self, advance: f64) -> (f64, f64) {
        let advance = advance * self.s.wide + (self.d.weight.stem - self.s.p.regular) * 0.8;
        self.d.width = advance;
        let inset = advance * 0.1 + self.d.weight.stem / 2.0;
        (inset, advance - inset)
    }

    fn centre(&self) -> f64 {
        self.s.p.x / 2.0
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
        let d = &mut self.d;
        let full = d.p.full;
        let bo = d.base_over();
        let (w, m) = (r - l, (l + r) / 2.0);
        let spine = Spine::from(pt(r, height * upper))
            .curve(pt(r - w * 0.18, height * (upper + 1.0) / 2.0 + 6.0), pt(r - w * 0.3, over), pt(m, over))
            .round(pt(l, over), pt(l, height / 2.0), full)
            .round(pt(l, bo), pt(m, bo), full)
            .curve(pt(r - w * 0.3, bo), pt(r - w * 0.17, bo + (height * lower - bo) * 0.3), pt(r, height * lower));
        let nib = d.nib.clone();
        let t = TERMINAL;
        d.with(nib, spine, (t, t));
    }

    fn s_curve(&mut self, l: f64, r: f64, height: f64, over: f64, shape: SShape) {
        let d = &mut self.d;
        let full = d.p.full;
        let bo = d.base_over();
        let (w, m) = (r - l, (l + r) / 2.0);
        let (ul, ur) = (l + w * 0.05, r - w * 0.03);
        let um = (ul + ur) / 2.0;
        let y = |t: f64| height * t;
        let SShape { waist, top, bottom, reach } = shape;
        let spine = Spine::from(pt(ur, y(top)))
            .curve(pt(ur - w * reach, y(top + 0.1)), pt(um + w * 0.2, over), pt(um, over))
            .round(pt(ul, over), pt(ul, y(0.745)), full)
            .curve(pt(ul, y(0.62)), pt(m - w * (0.2 + waist), y(0.565)), pt(m, y(0.5)))
            .curve(pt(m + w * (0.22 + waist), y(0.435)), pt(r, y(0.38)), pt(r, y(0.255)))
            .round(pt(r, bo), pt(m, bo), full)
            .curve(pt(m - w * 0.22, bo), pt(l + w * (reach + 0.01), bo + (y(bottom) - bo) * 0.3), pt(l, y(bottom)));
        let t = TERMINAL;
        let nib = d.nib.clone();
        d.with(nib, spine, (t, t));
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
            g.d.add(Spine::from(pt(r, 0.0)).line(pt(r, x * 0.64)).curve(pt(r, x * 0.9), pt(r - w * 0.25, xo), pt(m, xo)).curve(pt(m - w * 0.26, xo), pt(l + w * 0.12, x * 0.92), pt(l + w * 0.04, x * 0.82)), (CUT_DOWN, terminal));
            g.d.add(Spine::from(pt(r, x * 0.54)).curve(pt(r - w * 0.35, x * 0.55), pt(l, x * 0.52), pt(l, x * 0.27)).round(pt(l, bo), pt(m - w * 0.08, bo), full).curve(pt(m + w * 0.2, bo), pt(r - w * 0.06, x * 0.06), pt(r, x * 0.15)), (End::Round, End::Round));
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
            g.open(l, r, x, xo, 0.73, 0.27);
        }
        'e' => {
            let (l, r) = g.frame(370.0, Side::Round, Side::Round);
            let (w, m) = (r - l, (l + r) / 2.0);
            let bar = g.centre();
            let thick = g.d.weight.stem;
            g.d.with(Nib::round(thick), Spine::from(pt(l, bar)).line(pt(r, bar)), (CUT_ACROSS, CUT_ACROSS));
            g.d.add(
                Spine::from(pt(r, bar - thick / 2.0))
                    .line(pt(r, bar))
                    .curve(pt(r, x * 0.8), pt(r - w * 0.22, xo), pt(m, xo))
                    .round(pt(l, xo), pt(l, bar), full)
                    .round(pt(l, bo), pt(m + w * 0.02, bo), full)
                    .curve(pt(m + w * 0.22, bo), pt(r - w * 0.15, bo + (x * 0.18 - bo) * 0.25), pt(r + 4.0, x * 0.18)),
                (CUT_DOWN, terminal),
            );
        }
        'f' => {
            let (l, r) = g.frame(190.0, Side::Straight, Side::Slant);
            let top = ascent + p.over - g.d.h;
            let s = l + 25.0;
            g.d.add(Spine::from(pt(s, 0.0)).line(pt(s, ascent - 160.0)).curve(pt(s, ascent - 50.0), pt(s + 60.0, top), pt(s + 120.0, top)).curve(pt(r - 40.0, top), pt(r - 20.0, top - 3.0), pt(r - 8.0, top - 12.0)), (CUT_DOWN, terminal));
            g.d.bar(l - 60.0, r - 10.0, xt);
        }
        'g' => {
            let (l, r) = g.frame(370.0, Side::Round, Side::Straight);
            let (w, m) = (r - l, (l + r) / 2.0);
            g.bowl(r, l, xo);
            let tail = g.d.tail();
            g.d.add(Spine::from(pt(r, x)).line(pt(r, 0.0)).curve(pt(r, descent * 0.65), pt(r - w * 0.3, tail), pt(m, tail)).curve(pt(l + w * 0.24, tail), pt(l + w * 0.12, tail + (descent * 0.56 - tail) * 0.3), pt(l - 4.0, descent * 0.56)), (CUT_DOWN, terminal));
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
            g.d.add(Spine::from(pt(l, x)).line(pt(l, -20.0)).curve(pt(l, descent * 0.7), pt(l - 35.0, tail), pt(l - 105.0, tail)), (CUT_DOWN, terminal));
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
            g.d.with(nib, Spine::from(pt(l, x * 0.6)).curve(pt(l + w * 0.1, x * 0.84), pt(l + w * 0.3, xo), pt(l + w * 0.56, xo)).curve(pt(l + w * 0.76, xo), pt(r - 16.0, xo - 3.0), pt(r, xo - 18.0)), (End::Round, terminal));
        }
        's' => {
            let (l, r) = g.frame(335.0, Side::Round, Side::Round);
            g.s_curve(l, r, x, xo, SShape { waist: 0.08, top: 0.83, bottom: 0.17, reach: 0.2 });
        }
        't' => {
            let (l, r) = g.frame(215.0, Side::Slant, Side::Slant);
            let s = l + 55.0;
            g.d.add(Spine::from(pt(s, ascent)).line(pt(s, 130.0)).curve(pt(s, 40.0), pt(s + 40.0, bo), pt(s + 95.0, bo)).curve(pt(r - 30.0, bo), pt(r - 16.0, bo + 3.0), pt(r, bo + 14.0)), (CUT_DOWN, terminal));
            g.d.bar(l - 15.0, r - 30.0, xt);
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
            g.open(l, r, cap, co, 0.74, 0.27);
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
            g.d.add(
                Spine::from(pt(r, cap * 0.73)).curve(pt(r - w * 0.18, cap * 0.87 + 6.0), pt(r - w * 0.3, co), pt(m, co)).round(pt(l, co), pt(l, cap / 2.0), full).round(pt(l, bo), pt(m, bo), full).round(pt(r, bo), pt(r, cap * 0.36), full).line(pt(r, join)),
                (terminal, CUT_DOWN),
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
            let (w, m) = (r - l, (l + r) / 2.0);
            g.d.add(Spine::from(pt(r, cap)).line(pt(r, cap * 0.32)).round(pt(r, bo), pt(m, bo), full).curve(pt(l + w * 0.24, bo), pt(l + w * 0.08, bo + (cap * 0.16 - bo) * 0.3), pt(l, cap * 0.16)), (CUT_DOWN, terminal));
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
            g.s_curve(l, r, cap, co, SShape { waist: 0.0, top: 0.8, bottom: 0.19, reach: 0.14 });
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
            g.d.stem(stem, 0.0, cap);
            g.d.diagonal(pt(stem, cap), pt(l + 10.0, cap * 0.78));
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
        ' ' | '\u{A0}' => 320.0 * s.wide,
        '\u{2000}' | '\u{2002}' => em / 2.0,
        '\u{2001}' | '\u{2003}' => em,
        '\u{2004}' => em / 3.0,
        '\u{2005}' => em / 4.0,
        '\u{2006}' => em / 6.0,
        '\u{2007}' => 580.0 * s.wide,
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
        '&' => (680.0, 1.1),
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
        '2'..='9' => (580.0, 1.12),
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

fn with_least_sides(mut glyph: Glyph) -> Glyph {
    let Some((left, right)) = ink_above_baseline(&glyph.contours) else {
        return glyph;
    };
    let shift = (LEAST_SIDE - left).max(0.0);
    let gap = f64::from(glyph.advance) - right;
    let grow = (LEAST_SIDE - gap).max(0.0);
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
    glyph.advance = (f64::from(glyph.advance) + shift + grow).round() as u16;
    glyph
}

pub fn glyphs(s: &Design, style: &Style, weight: Weight) -> Vec<Glyph> {
    std::iter::once(glyph(s, style, weight, Vec::new(), notdef))
        .chain(coverage::text().map(|c| {
            let drawn = glyph(s, style, weight, vec![c], |g| draw(c, g));
            if c.is_alphabetic() { with_least_sides(drawn) } else { drawn }
        }))
        .collect()
}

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
    crate::is(missing, Vec::new(), "the Unsigned and Signed faces missing a character asked for")
}

#[sapling::seed(drawn)]
fn unsigned_and_signed_draw_all_their_text_with_tabular_figures_and_proportional_letters() -> Result<(), String> {
    draws_all(coverage::text())?;
    let shapes: Vec<(&str, usize, bool)> = advances("0123456789im".chars())?
        .into_iter()
        .map(|(file, widths)| {
            let digits: std::collections::BTreeSet<Option<u16>> = widths[..10].iter().copied().collect();
            (file, digits.len(), widths[10] < widths[11])
        })
        .collect();
    let wanted: Vec<(&str, usize, bool)> = shapes.iter().map(|&(file, _, _)| (file, 1, true)).collect();
    crate::is(shapes, wanted, "each face, how many widths its figures take, and whether its i is narrower than its m")
}

#[sapling::breaks(unsigned_and_signed_draw_all_their_text_with_tabular_figures_and_proportional_letters)]
fn arrows_are_left_to_pll() -> Result<(), String> {
    draws_all("→".chars())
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
    crate::is(touching, Vec::new(), &format!("the i and j dots nearer their stems than a pixel at {pixels_per_em} px"))
}

#[sapling::seed(drawn)]
fn every_i_and_j_dot_clears_its_stem_by_a_pixel_at_the_smallest_size_acord_sets() -> Result<(), String> {
    dots_clear_their_stems_at(9.0)
}

#[sapling::breaks(every_i_and_j_dot_clears_its_stem_by_a_pixel_at_the_smallest_size_acord_sets)]
fn below_that_size_the_dots_come_within_a_pixel() -> Result<(), String> {
    dots_clear_their_stems_at(8.0)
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
    crate::is(off, Vec::new(), "each face's fences whose reach is not from the bottom of its p to the top of its l, with that reach")
}

#[sapling::seed(drawn)]
fn square_brackets_reach_from_the_descender_to_the_ascender_so_their_content_sits_centred() -> Result<(), String> {
    fences_span_p_to_l("[]")
}

#[sapling::breaks(square_brackets_reach_from_the_descender_to_the_ascender_so_their_content_sits_centred)]
fn a_slash_is_not_held_to_the_fences() -> Result<(), String> {
    fences_span_p_to_l("/")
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
    crate::is(crowding, Vec::new(), &format!("letters whose ink above the baseline comes nearer than {least} units to an edge of their advance, with their left and right gaps"))
}

#[sapling::seed(drawn)]
fn no_letter_crowds_its_neighbour_above_the_baseline() -> Result<(), String> {
    letters_crowding_their_edges(LEAST_SIDE as f32)
}

#[sapling::breaks(no_letter_crowds_its_neighbour_above_the_baseline)]
fn a_wider_margin_than_the_letters_keep_is_refused() -> Result<(), String> {
    letters_crowding_their_edges(LEAST_SIDE as f32 + 1.0)
}
