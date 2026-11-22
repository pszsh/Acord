use crate::draw::{Draw, CUT_DOWN};
use crate::geometry::pt;
use crate::pen::{Ease, End, Profile, Spine};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accent {
    Grave,
    Acute,
    Circumflex,
    Tilde,
    Dieresis,
    Ring,
    Caron,
    Cedilla,
    Macron,
}

pub const ACCENTED: [(char, char, Accent); 64] = [
    ('À', 'A', Accent::Grave),
    ('Á', 'A', Accent::Acute),
    ('Â', 'A', Accent::Circumflex),
    ('Ã', 'A', Accent::Tilde),
    ('Ä', 'A', Accent::Dieresis),
    ('Å', 'A', Accent::Ring),
    ('Ç', 'C', Accent::Cedilla),
    ('È', 'E', Accent::Grave),
    ('É', 'E', Accent::Acute),
    ('Ê', 'E', Accent::Circumflex),
    ('Ë', 'E', Accent::Dieresis),
    ('Ì', 'I', Accent::Grave),
    ('Í', 'I', Accent::Acute),
    ('Î', 'I', Accent::Circumflex),
    ('Ï', 'I', Accent::Dieresis),
    ('Ñ', 'N', Accent::Tilde),
    ('Ò', 'O', Accent::Grave),
    ('Ó', 'O', Accent::Acute),
    ('Ô', 'O', Accent::Circumflex),
    ('Õ', 'O', Accent::Tilde),
    ('Ö', 'O', Accent::Dieresis),
    ('Ù', 'U', Accent::Grave),
    ('Ú', 'U', Accent::Acute),
    ('Û', 'U', Accent::Circumflex),
    ('Ü', 'U', Accent::Dieresis),
    ('Ý', 'Y', Accent::Acute),
    ('à', 'a', Accent::Grave),
    ('á', 'a', Accent::Acute),
    ('â', 'a', Accent::Circumflex),
    ('ã', 'a', Accent::Tilde),
    ('ä', 'a', Accent::Dieresis),
    ('å', 'a', Accent::Ring),
    ('ç', 'c', Accent::Cedilla),
    ('è', 'e', Accent::Grave),
    ('é', 'e', Accent::Acute),
    ('ê', 'e', Accent::Circumflex),
    ('ë', 'e', Accent::Dieresis),
    ('ì', 'ı', Accent::Grave),
    ('í', 'ı', Accent::Acute),
    ('î', 'ı', Accent::Circumflex),
    ('ï', 'ı', Accent::Dieresis),
    ('ñ', 'n', Accent::Tilde),
    ('ò', 'o', Accent::Grave),
    ('ó', 'o', Accent::Acute),
    ('ô', 'o', Accent::Circumflex),
    ('õ', 'o', Accent::Tilde),
    ('ö', 'o', Accent::Dieresis),
    ('ù', 'u', Accent::Grave),
    ('ú', 'u', Accent::Acute),
    ('û', 'u', Accent::Circumflex),
    ('ü', 'u', Accent::Dieresis),
    ('ý', 'y', Accent::Acute),
    ('ÿ', 'y', Accent::Dieresis),
    ('Ÿ', 'Y', Accent::Dieresis),
    ('Š', 'S', Accent::Caron),
    ('š', 's', Accent::Caron),
    ('Ž', 'Z', Accent::Caron),
    ('ž', 'z', Accent::Caron),
    ('¨', ' ', Accent::Dieresis),
    ('´', ' ', Accent::Acute),
    ('¸', ' ', Accent::Cedilla),
    ('¯', ' ', Accent::Macron),
    ('ˆ', ' ', Accent::Circumflex),
    ('˜', ' ', Accent::Tilde),
];

pub fn accented(c: char) -> Option<(char, Accent)> {
    ACCENTED.iter().find(|a| a.0 == c).map(|a| (a.1, a.2))
}

pub fn over(d: &Draw, base: char) -> (f64, f64) {
    let heavier = (d.weight.stem - d.p.regular) * 0.45;
    match base {
        'A'..='Z' => (d.p.cap + 55.0 + heavier, 0.78),
        _ => (d.p.x + 70.0 + heavier, 1.0),
    }
}

pub fn accent(d: &mut Draw, accent: Accent, cx: f64, y: f64, tall: f64) {
    let h = |v: f64| y + v * tall;
    match accent {
        Accent::Acute | Accent::Grave => {
            let lean = if accent == Accent::Acute { 1.0 } else { -1.0 };
            let nib = d.pressed(Profile::constant(0.72).to(1.0, 1.08, Ease::Smooth));
            d.with(nib, Spine::from(pt(cx - 45.0 * lean, h(0.0))).line(pt(cx + 55.0 * lean, h(150.0))), (End::Round, End::Round));
        }
        Accent::Circumflex | Accent::Caron => {
            let (low, high) = if accent == Accent::Circumflex { (h(0.0), h(140.0)) } else { (h(140.0), h(0.0)) };
            let nib = d.thin(0.85);
            d.polyline(nib, &[pt(cx - 120.0, low), pt(cx, high), pt(cx + 120.0, low)], (CUT_DOWN, CUT_DOWN));
        }
        Accent::Tilde => {
            let nib = d.thin(0.85);
            d.with(
                nib,
                Spine::from(pt(cx - 130.0, h(15.0))).curve(pt(cx - 105.0, h(95.0)), pt(cx - 45.0, h(105.0)), pt(cx, h(65.0))).curve(pt(cx + 45.0, h(25.0)), pt(cx + 105.0, h(35.0)), pt(cx + 130.0, h(115.0))),
                (End::Round, End::Round),
            );
        }
        Accent::Dieresis => {
            d.dot(cx - 95.0, h(55.0), 108.0);
            d.dot(cx + 95.0, h(55.0), 108.0);
        }
        Accent::Ring => {
            let nib = d.thin(0.72);
            d.oval(nib, pt(cx, h(80.0)), 68.0, 68.0 * tall.max(0.9));
        }
        Accent::Macron => d.bar(cx - 130.0, cx + 130.0, h(40.0)),
        Accent::Cedilla => {
            let nib = d.thin(0.8);
            d.with(
                nib,
                Spine::from(pt(cx + 5.0, 30.0)).line(pt(cx - 5.0, -60.0)).curve(pt(cx + 75.0, -60.0), pt(cx + 100.0, -110.0), pt(cx + 70.0, -150.0)).curve(pt(cx + 40.0, -190.0), pt(cx - 40.0, -195.0), pt(cx - 95.0, -175.0)),
                (End::Round, End::Round),
            );
        }
    }
}
