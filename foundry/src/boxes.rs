use std::f64::consts::FRAC_PI_2;

use crate::draw::{Draw, CIRCLE};
use crate::geometry::pt;
use crate::pen::{End, Nib, Spine};

pub const TOP: f64 = 980.0;
pub const BOTTOM: f64 = -320.0;
pub const CENTRE: f64 = (TOP + BOTTOM) / 2.0;

const ARMS: [&str; 76] = [
    "ll  ", "hh  ", "  ll", "  hh", "", "", "", "", "", "", "", "", " l l", " h l", " l h", " h h", "l  l", "h  l", "l  h", "h  h", " ll ", " hl ", " lh ", " hh ", "l l ", "h l ", "l h ", "h h ", " lll", " hll", " lhl", " llh", " lhh", " hhl", " hlh", " hhh", "l ll", "h ll", "l hl", "l lh", "l hh", "h hl", "h lh", "h hh", "ll l", "hl l", "lh l", "hh l", "ll h", "hl h", "lh h", "hh h", "lll ", "hll ", "lhl ", "hhl ", "llh ", "hlh ", "lhh ", "hhh ", "llll", "hlll", "lhll", "hhll", "llhl", "lllh", "llhh", "hlhl", "lhhl", "hllh", "lhlh", "hhhl", "hhlh", "hlhh", "lhhh", "hhhh",
];

const HALVES: [&str; 12] = ["l   ", "  l ", " l  ", "   l", "h   ", "  h ", " h  ", "   h", "lh  ", "  lh", "hl  ", "  hl"];

const DOUBLES: [&str; 29] = [
    "0343 0141",
    "1014 3034",
    "2343 2141 2023",
    "1012 3032 1242",
    "4313 1310 4131 3130",
    "0323 0121 2023",
    "1012 3032 0232",
    "0333 3330 0111 1110",
    "2421 2141 2343",
    "1412 3432 1242",
    "1411 1141 3433 3343",
    "2421 0121 0323",
    "1412 3432 0232",
    "3431 3101 1413 1303",
    "2024 2343 2141",
    "1014 3034 3242",
    "1014 3433 3343 3031 3141",
    "2024 0323 0121",
    "1014 3034 0212",
    "3034 1413 1303 1011 1101",
    "0343 0141 2021",
    "0242 1012 3032",
    "0343 0111 1110 4131 3130",
    "0343 0141 2423",
    "0242 1412 3432",
    "0141 0313 1314 4333 3334",
    "0343 0141 2024",
    "1014 3034 0242",
    "0313 1314 4333 3334 0111 1110 4131 3130",
];

pub fn draws(c: char) -> bool {
    ('\u{2500}'..='\u{259F}').contains(&c)
}

struct Cell {
    width: f64,
    light: f64,
    heavy: f64,
    gap: f64,
}

impl Cell {
    fn of(d: &Draw) -> Cell {
        let light = d.weight.bar * 0.9;
        Cell { width: d.width, light, heavy: light * 2.0, gap: light * 1.25 }
    }

    fn middle(&self) -> f64 {
        self.width / 2.0
    }

    fn thickness(&self, kind: u8) -> f64 {
        match kind {
            b'l' => self.light,
            b'h' => self.heavy,
            _ => 0.0,
        }
    }
}

pub fn draw(c: char, d: &mut Draw) {
    let cell = Cell::of(d);
    let code = c as u32;
    match code {
        0x2500..=0x254B if !ARMS[(code - 0x2500) as usize].is_empty() => arms(d, &cell, ARMS[(code - 0x2500) as usize]),
        0x2504..=0x250B => {
            let k = code - 0x2504;
            let pieces = if k < 4 { 3 } else { 4 };
            dashes(d, &cell, pieces, k % 2 == 1, (k / 2) % 2 == 1);
        }
        0x254C..=0x254F => {
            let k = code - 0x254C;
            dashes(d, &cell, 2, k % 2 == 1, k >= 2);
        }
        0x2550..=0x256C => doubles(d, &cell, DOUBLES[(code - 0x2550) as usize]),
        0x256D..=0x2570 => arc(d, &cell, code - 0x256D),
        0x2571..=0x2573 => {
            if code != 0x2572 {
                diagonal(d, &cell, false);
            }
            if code != 0x2571 {
                diagonal(d, &cell, true);
            }
        }
        0x2574..=0x257F => arms(d, &cell, HALVES[(code - 0x2574) as usize]),
        0x2580..=0x259F => block(d, &cell, code),
        _ => panic!("{c:?} is not box drawing"),
    }
}

fn arms(d: &mut Draw, cell: &Cell, spec: &str) {
    let k = spec.as_bytes();
    let [left, right, up, down] = [k[0], k[1], k[2], k[3]].map(|kind| cell.thickness(kind));
    let (cx, cy) = (cell.middle(), CENTRE);
    let across = left.max(right) / 2.0;
    let upright = up.max(down) / 2.0;
    if left > 0.0 {
        d.rect(0.0, cy - left / 2.0, cx + upright, cy + left / 2.0);
    }
    if right > 0.0 {
        d.rect(cx - upright, cy - right / 2.0, cell.width, cy + right / 2.0);
    }
    if up > 0.0 {
        d.rect(cx - up / 2.0, cy - across, cx + up / 2.0, TOP);
    }
    if down > 0.0 {
        d.rect(cx - down / 2.0, BOTTOM, cx + down / 2.0, cy + across);
    }
}

fn dashes(d: &mut Draw, cell: &Cell, pieces: u32, heavy: bool, upright: bool) {
    let t = if heavy { cell.heavy } else { cell.light };
    let (length, middle) = if upright { (TOP - BOTTOM, cell.middle()) } else { (cell.width, CENTRE) };
    let start = if upright { BOTTOM } else { 0.0 };
    let step = length / pieces as f64;
    let gap = step * 0.3;
    for i in 0..pieces {
        let (a, b) = (start + step * i as f64 + gap / 2.0, start + step * (i + 1) as f64 - gap / 2.0);
        if upright {
            d.rect(middle - t / 2.0, a, middle + t / 2.0, b);
        } else {
            d.rect(a, middle - t / 2.0, b, middle + t / 2.0);
        }
    }
}

fn doubles(d: &mut Draw, cell: &Cell, spec: &str) {
    let xs = [0.0, cell.middle() - cell.gap, cell.middle(), cell.middle() + cell.gap, cell.width];
    let ys = [BOTTOM, CENTRE - cell.gap, CENTRE, CENTRE + cell.gap, TOP];
    let t = cell.light / 2.0;
    let beyond = |edge: bool| if edge { 0.0 } else { t };
    for segment in spec.split(' ') {
        let k: Vec<usize> = segment.bytes().map(|b| (b - b'0') as usize).collect();
        let (x0, y0, x1, y1) = (xs[k[0]], ys[k[1]], xs[k[2]], ys[k[3]]);
        if y0 == y1 {
            let (a, b) = (x0.min(x1), x0.max(x1));
            d.rect(a - beyond(a == 0.0), y0 - t, b + beyond(b == cell.width), y0 + t);
        } else {
            let (a, b) = (y0.min(y1), y0.max(y1));
            d.rect(x0 - t, a - beyond(a == BOTTOM), x0 + t, b + beyond(b == TOP));
        }
    }
}

fn arc(d: &mut Draw, cell: &Cell, corner: u32) {
    let (cx, cy) = (cell.middle(), CENTRE);
    let r = cell.width * 0.36;
    let from = d.mark();
    let spine = Spine::from(pt(cell.width, cy)).line(pt(cx + r, cy)).round(pt(cx, cy), pt(cx, cy - r), CIRCLE).line(pt(cx, BOTTOM));
    d.with(Nib::round(cell.light), spine, (End::Cut(FRAC_PI_2), End::Cut(0.0)));
    if corner == 1 || corner == 2 {
        d.mirrored(from);
    }
    if corner >= 2 {
        d.flipped(from, cy);
    }
}

fn diagonal(d: &mut Draw, cell: &Cell, falling: bool) {
    let (a, b) = if falling { (pt(0.0, TOP), pt(cell.width, BOTTOM)) } else { (pt(0.0, BOTTOM), pt(cell.width, TOP)) };
    d.with(Nib::round(cell.light), Spine::from(a).line(b), (End::Cut(0.0), End::Cut(0.0)));
}

fn block(d: &mut Draw, cell: &Cell, code: u32) {
    let (w, height) = (cell.width, TOP - BOTTOM);
    let up = |eighths: f64| BOTTOM + height * eighths / 8.0;
    let across = |eighths: f64| w * eighths / 8.0;
    let (mx, my) = (w / 2.0, CENTRE);
    let quadrant = |d: &mut Draw, q: u8| match q {
        b'a' => d.rect(0.0, my, mx, TOP),
        b'b' => d.rect(mx, my, w, TOP),
        b'c' => d.rect(0.0, BOTTOM, mx, my),
        _ => d.rect(mx, BOTTOM, w, my),
    };
    match code {
        0x2580 => d.rect(0.0, my, w, TOP),
        0x2581..=0x2588 => d.rect(0.0, BOTTOM, w, up((code - 0x2580) as f64)),
        0x2589..=0x258F => d.rect(0.0, BOTTOM, across((0x2590 - code) as f64), TOP),
        0x2590 => d.rect(mx, BOTTOM, w, TOP),
        0x2591..=0x2593 => shade(d, cell, code - 0x2590),
        0x2594 => d.rect(0.0, up(7.0), w, TOP),
        0x2595 => d.rect(across(7.0), BOTTOM, w, TOP),
        _ => {
            let quadrants: &[u8] = match code {
                0x2596 => b"c",
                0x2597 => b"d",
                0x2598 => b"a",
                0x2599 => b"acd",
                0x259A => b"ad",
                0x259B => b"abc",
                0x259C => b"abd",
                0x259D => b"b",
                0x259E => b"bc",
                _ => b"bcd",
            };
            for &q in quadrants {
                quadrant(d, q);
            }
        }
    }
}

fn shade(d: &mut Draw, cell: &Cell, darkness: u32) {
    let (columns, rows) = (4, 8);
    let (w, h) = (cell.width / columns as f64, (TOP - BOTTOM) / rows as f64);
    let inset = match darkness {
        2 => 4.0,
        _ => 0.0,
    };
    for row in 0..rows {
        for column in 0..columns {
            let lit = match darkness {
                1 => row % 2 == 0 && (column + row / 2) % 2 == 0,
                2 => (row + column) % 2 == 0,
                _ => !(row % 2 == 0 && (column + row / 2) % 2 == 0),
            };
            if lit {
                let (x, y) = (column as f64 * w, BOTTOM + row as f64 * h);
                d.rect(x + inset, y + inset, x + w - inset, y + h - inset);
            }
        }
    }
}
