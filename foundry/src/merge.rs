use std::collections::{HashMap, HashSet};
use std::f64::consts::FRAC_PI_2;

use crate::geometry::{pt, Point};
use crate::is;
use crate::outline::{Contour, Path, Vertex};
use crate::pen::{End, Nib, Spine, Stroke};

const GRID: f64 = 64.0;
const SIDE: f64 = 1.0 / 1024.0;
const BAND: i64 = 512;
const STRAIGHT_ON: f64 = 0.01;
const FAITHFUL: f64 = 0.5;

type Grid = (i64, i64);

fn snapped(p: Point) -> Grid {
    ((p.x * GRID).round() as i64, (p.y * GRID).round() as i64)
}

fn point(g: Grid) -> Point {
    pt(g.0 as f64 / GRID, g.1 as f64 / GRID)
}

fn orient(a: Grid, b: Grid, c: Grid) -> i128 {
    let (abx, aby) = ((b.0 - a.0) as i128, (b.1 - a.1) as i128);
    let (acx, acy) = ((c.0 - a.0) as i128, (c.1 - a.1) as i128);
    abx * acy - aby * acx
}

fn nearest(numerator: i128, denominator: i128) -> i64 {
    let (n, d) = if denominator < 0 { (-numerator, -denominator) } else { (numerator, denominator) };
    (2 * n + d).div_euclid(2 * d) as i64
}

#[derive(Debug, Clone, Copy)]
struct Segment {
    a: Grid,
    b: Grid,
}

impl Segment {
    fn low(&self) -> i64 {
        self.a.0.min(self.b.0)
    }
    fn high(&self) -> i64 {
        self.a.0.max(self.b.0)
    }
    fn bottom(&self) -> i64 {
        self.a.1.min(self.b.1)
    }
    fn top(&self) -> i64 {
        self.a.1.max(self.b.1)
    }

    fn crossing(&self, other: &Segment) -> Option<Grid> {
        let (a, b, c, d) = (self.a, self.b, other.a, other.b);
        let (o1, o2) = (orient(a, b, c), orient(a, b, d));
        let (o3, o4) = (orient(c, d, a), orient(c, d, b));
        if !(o1.signum() * o2.signum() < 0 && o3.signum() * o4.signum() < 0) {
            return None;
        }
        let r = ((b.0 - a.0) as i128, (b.1 - a.1) as i128);
        let s = ((d.0 - c.0) as i128, (d.1 - c.1) as i128);
        let denominator = r.0 * s.1 - r.1 * s.0;
        let numerator = (c.0 - a.0) as i128 * s.1 - (c.1 - a.1) as i128 * s.0;
        Some((nearest(a.0 as i128 * denominator + numerator * r.0, denominator), nearest(a.1 as i128 * denominator + numerator * r.1, denominator)))
    }

    fn passes(&self, hot: Grid) -> bool {
        let (ax, ay, bx, by) = (2 * self.a.0, 2 * self.a.1, 2 * self.b.0, 2 * self.b.1);
        let (left, right, bottom, top) = (2 * hot.0 - 1, 2 * hot.0 + 1, 2 * hot.1 - 1, 2 * hot.1 + 1);
        if ax.max(bx) < left || ax.min(bx) > right || ay.max(by) < bottom || ay.min(by) > top {
            return false;
        }
        let corners = [(left, bottom), (right, bottom), (right, top), (left, top)];
        let sides: Vec<i128> = corners.iter().map(|&c| orient((ax, ay), (bx, by), c).signum()).collect();
        !(sides.iter().all(|&s| s > 0) || sides.iter().all(|&s| s < 0))
    }
}

#[derive(Debug, Clone, Copy)]
struct Known {
    into: Point,
    out: Point,
    corner: bool,
}

fn segments_of(paths: &[Path]) -> (Vec<Segment>, HashMap<Grid, Known>) {
    let mut segments = Vec::new();
    let mut known: HashMap<Grid, Known> = HashMap::new();
    for path in paths {
        let grid: Vec<Grid> = path.0.iter().map(|v| snapped(v.at)).collect();
        for (v, &g) in path.0.iter().zip(&grid) {
            known.entry(g).and_modify(|k| k.corner = true).or_insert(Known { into: v.into, out: v.out, corner: v.corner });
        }
        for k in 0..grid.len() {
            let (a, b) = (grid[k], grid[(k + 1) % grid.len()]);
            if a != b {
                segments.push(Segment { a, b });
            }
        }
    }
    (segments, known)
}

fn hot_pixels(segments: &[Segment]) -> (Vec<Grid>, HashSet<Grid>) {
    let mut hot: HashSet<Grid> = segments.iter().flat_map(|s| [s.a, s.b]).collect();
    let mut crossings = HashSet::new();
    let mut order: Vec<usize> = (0..segments.len()).collect();
    order.sort_by_key(|&i| segments[i].low());
    for (n, &i) in order.iter().enumerate() {
        let e = segments[i];
        for &j in &order[n + 1..] {
            let f = segments[j];
            if f.low() > e.high() {
                break;
            }
            if f.bottom() > e.top() || f.top() < e.bottom() {
                continue;
            }
            if let Some(at) = e.crossing(&f) {
                hot.insert(at);
                crossings.insert(at);
            }
        }
    }
    let mut hot: Vec<Grid> = hot.into_iter().collect();
    hot.sort();
    (hot, crossings)
}

fn rerouted(segments: &[Segment], hot: &[Grid]) -> HashMap<(Grid, Grid), i32> {
    let mut net: HashMap<(Grid, Grid), i32> = HashMap::new();
    for s in segments {
        let first = hot.partition_point(|h| h.0 < s.low() - 1);
        let last = hot.partition_point(|h| h.0 <= s.high() + 1);
        let direction = ((s.b.0 - s.a.0) as i128, (s.b.1 - s.a.1) as i128);
        let mut through: Vec<(i128, Grid)> = hot[first..last]
            .iter()
            .filter(|&&h| s.passes(h))
            .map(|&h| (((h.0 - s.a.0) as i128) * direction.0 + ((h.1 - s.a.1) as i128) * direction.1, h))
            .collect();
        through.sort();
        through.dedup_by_key(|t| t.1);
        for pair in through.windows(2) {
            let (u, v) = (pair[0].1, pair[1].1);
            let (key, sign) = if u < v { ((u, v), 1) } else { ((v, u), -1) };
            *net.entry(key).or_default() += sign;
        }
    }
    net.retain(|_, n| *n != 0);
    net
}

struct Winding {
    bottom: i64,
    bands: Vec<Vec<(Point, Point, i32)>>,
}

impl Winding {
    fn new(net: &HashMap<(Grid, Grid), i32>) -> Winding {
        let bottom = net.keys().map(|(u, v)| u.1.min(v.1)).min().unwrap_or(0);
        let top = net.keys().map(|(u, v)| u.1.max(v.1)).max().unwrap_or(0);
        let mut bands = vec![Vec::new(); ((top - bottom) / BAND + 1) as usize];
        for (&(u, v), &n) in net {
            let (low, high) = (u.1.min(v.1), u.1.max(v.1));
            for band in &mut bands[((low - bottom) / BAND) as usize..=((high - bottom) / BAND) as usize] {
                band.push((point(u), point(v), n));
            }
        }
        Winding { bottom, bands }
    }

    fn at(&self, p: Point) -> i32 {
        let band = ((p.y * GRID).floor() as i64 - self.bottom).div_euclid(BAND);
        let Some(edges) = usize::try_from(band).ok().and_then(|b| self.bands.get(b)) else {
            return 0;
        };
        let mut winding = 0;
        for &(a, b, n) in edges {
            if a.y <= p.y && b.y > p.y && (b - a).cross(p - a) > 0.0 {
                winding += n;
            } else if b.y <= p.y && a.y > p.y && (b - a).cross(p - a) < 0.0 {
                winding -= n;
            }
        }
        winding
    }
}

fn boundary(net: &HashMap<(Grid, Grid), i32>) -> Vec<(Grid, Grid)> {
    let winding = Winding::new(net);
    let mut kept = Vec::new();
    for &(u, v) in net.keys() {
        let (a, b) = (point(u), point(v));
        let middle = a.lerp(b, 0.5);
        let left = (b - a).unit().left() * SIDE;
        match (winding.at(middle + left) != 0, winding.at(middle - left) != 0) {
            (false, true) => kept.push((u, v)),
            (true, false) => kept.push((v, u)),
            _ => {}
        }
    }
    kept.sort();
    kept
}

fn turn(incoming: Point, outgoing: Point) -> f64 {
    incoming.cross(outgoing).atan2(incoming.dot(outgoing))
}

fn loops(edges: &[(Grid, Grid)]) -> Vec<Vec<Grid>> {
    let mut leaving: HashMap<Grid, Vec<usize>> = HashMap::new();
    for (i, e) in edges.iter().enumerate() {
        leaving.entry(e.0).or_default().push(i);
    }
    let direction = |e: (Grid, Grid)| point(e.1) - point(e.0);
    let mut used = vec![false; edges.len()];
    let mut found = Vec::new();
    for first in 0..edges.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut chain = vec![edges[first].0];
        let mut last = edges[first];
        while last.1 != edges[first].0 {
            chain.push(last.1);
            let incoming = direction(last);
            let next = leaving
                .get(&last.1)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&i| !used[i])
                .min_by(|&i, &j| turn(incoming, direction(edges[i])).total_cmp(&turn(incoming, direction(edges[j]))))
                .expect("every edge of a merged outline leads on to another");
            used[next] = true;
            last = edges[next];
        }
        found.push(chain);
    }
    found
}

fn path(chain: &[Grid], known: &HashMap<Grid, Known>, crossings: &HashSet<Grid>) -> Path {
    let count = chain.len();
    let vertices = (0..count)
        .map(|k| {
            let (before, here, after) = (point(chain[(k + count - 1) % count]), point(chain[k]), point(chain[(k + 1) % count]));
            let (arriving, leaving) = ((here - before).unit(), (after - here).unit());
            let trusted = |tangent: Point, chord: Point| tangent.dot(chord) > FAITHFUL;
            let (into, out, corner) = match known.get(&chain[k]) {
                Some(k) if trusted(k.into, arriving) && trusted(k.out, leaving) => (k.into, k.out, k.corner),
                _ if crossings.contains(&chain[k]) => (arriving, leaving, true),
                _ => {
                    let through = (after - before).unit();
                    (through, through, turn(arriving, leaving).abs() > 1.0 - FAITHFUL)
                }
            };
            let corner = corner && turn(into, out).abs() > STRAIGHT_ON;
            Vertex { at: here, into, out, corner }
        })
        .collect();
    Path(vertices)
}

fn area(chain: &[Grid]) -> f64 {
    let points: Vec<Point> = chain.iter().map(|&g| point(g)).collect();
    points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b)).sum::<f64>() / 2.0
}

pub fn merged(paths: &[Path]) -> Vec<Contour> {
    let (segments, known) = segments_of(paths);
    if segments.is_empty() {
        return Vec::new();
    }
    let (hot, crossings) = hot_pixels(&segments);
    let net = rerouted(&segments, &hot);
    loops(&boundary(&net))
        .iter()
        .filter(|chain| area(chain).abs() >= 1.0)
        .map(|chain| Contour::fitted(&path(chain, &known, &crossings)))
        .collect()
}

fn bar(from: Point, to: Point) -> Stroke {
    let across = if from.y == to.y { FRAC_PI_2 } else { 0.0 };
    Stroke::new(Spine::from(from).line(to), Nib::round(40.0), (End::Cut(across), End::Cut(across)))
}

fn shape(strokes: &[Stroke]) -> Vec<(usize, i64)> {
    let paths: Vec<Path> = strokes.iter().flat_map(Stroke::paths).collect();
    merged(&paths).iter().map(|c| (c.segments.len(), c.area().round() as i64)).collect()
}

fn outlines(strokes: &[Stroke]) -> usize {
    let paths: Vec<Path> = strokes.iter().flat_map(Stroke::paths).collect();
    merged(&paths).len()
}

#[sapling::seed(merge::merged)]
fn strokes_that_overlap_share_an_edge_or_meet_end_to_end_merge_into_one_outline() -> Result<(), String> {
    let cross = [bar(pt(-100.0, 0.0), pt(100.0, 0.0)), bar(pt(0.0, -100.0), pt(0.0, 100.0))];
    let ell = [bar(pt(0.0, 0.0), pt(0.0, 200.0)), bar(pt(-20.0, 20.0), pt(200.0, 20.0))];
    let round = |from: Point, to: Point| Stroke::new(Spine::from(from).line(to), Nib::round(40.0), (End::Round, End::Round));
    let elbow = [round(pt(0.0, 0.0), pt(100.0, 0.0)), round(pt(100.0, 0.0), pt(100.0, 100.0))];
    is(
        (shape(&cross), shape(&ell), outlines(&elbow)),
        (vec![(12, -14400)], vec![(6, -15200)], 1),
        "the sides and signed area of two bars crossing and of a stem and a bar sharing its foot, then how many outlines two round-ended strokes meeting end to end make",
    )
}

#[sapling::breaks(strokes_that_overlap_share_an_edge_or_meet_end_to_end_merge_into_one_outline)]
fn strokes_apart_stay_two_outlines() -> Result<(), String> {
    let apart = [bar(pt(-100.0, 0.0), pt(100.0, 0.0)), bar(pt(-100.0, 300.0), pt(100.0, 300.0))];
    is(shape(&apart).len(), 1, "how many outlines two bars 300 units apart make")
}
