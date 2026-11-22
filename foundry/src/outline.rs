use crate::geometry::{crossing, pt, Point};

pub const TOLERANCE: f64 = 0.5;
const FLAT: f64 = 1e-6;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    points: Vec<Point>,
    travel: Vec<Point>,
}

impl Run {
    pub fn push(&mut self, at: Point, travel: Point) {
        if self.points.last().is_some_and(|&last| (last - at).length() < 1e-9) {
            *self.travel.last_mut().expect("travel matches points") = travel;
            return;
        }
        self.points.push(at);
        self.travel.push(travel);
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    fn fitted(&self, segments: &mut Vec<Segment>) {
        let (flattened, extremes) = self.flat_at_extremes();
        let mut from = 0;
        for at in extremes {
            flattened.fit(from, at, segments);
            from = at;
        }
        flattened.fit(from, flattened.points.len() - 1, segments);
    }

    fn turnings(&self, across: impl Fn(Point) -> f64) -> Vec<usize> {
        let interior = |k: usize| k > 0 && k + 1 < self.points.len();
        let mut found = Vec::new();
        let mut last: Option<(usize, f64)> = None;
        for (k, &t) in self.travel.iter().enumerate() {
            let value = across(t);
            if value.abs() < FLAT {
                continue;
            }
            if let Some((before, sign)) = last
                && sign != value.signum()
            {
                let flattest = (before..=k).min_by(|&a, &b| across(self.travel[a]).abs().total_cmp(&across(self.travel[b]).abs())).expect("a turning spans a point");
                if interior(flattest) {
                    found.push(flattest);
                }
            }
            last = Some((k, value.signum()));
        }
        found
    }

    fn flat_at_extremes(&self) -> (Run, Vec<usize>) {
        let mut flattened = self.clone();
        let mut flats: Vec<(usize, Point)> = self.turnings(|t| t.y).into_iter().map(|k| (k, pt(self.travel[k].x.signum(), 0.0))).collect();
        flats.extend(self.turnings(|t| t.x).into_iter().map(|k| (k, pt(0.0, self.travel[k].y.signum()))));
        flats.sort_by_key(|&(k, _)| k);
        flats.dedup_by_key(|&mut (k, _)| k);
        for &(k, flat) in &flats {
            flattened.travel[k] = flat;
        }
        (flattened, flats.into_iter().map(|(k, _)| k).collect())
    }

    fn fit(&self, i: usize, j: usize, segments: &mut Vec<Segment>) {
        let b = self.points[j];
        if j == i + 1 || self.straight(i, j) {
            segments.push(Segment::Line(b));
            return;
        }
        if let Some(control) = self.control(i, j)
            && self.deviation(i, j, control) <= TOLERANCE
        {
            segments.push(Segment::Quad(control, b));
            return;
        }
        let middle = (i + j) / 2;
        self.fit(i, middle, segments);
        self.fit(middle, j, segments);
    }

    fn straight(&self, i: usize, j: usize) -> bool {
        let (a, b) = (self.points[i], self.points[j]);
        let chord = b - a;
        if chord.length() < 1e-9 {
            return false;
        }
        let across = chord.unit().left();
        self.points[i..=j].iter().all(|&p| (p - a).dot(across).abs() <= TOLERANCE / 4.0)
    }

    fn control(&self, i: usize, j: usize) -> Option<Point> {
        let (a, b) = (self.points[i], self.points[j]);
        let (ta, tb) = (self.travel[i], self.travel[j]);
        let (t, u) = crossing(a, a + ta, b, b + tb)?;
        (t > 0.0 && u < 0.0).then(|| a + ta * t)
    }

    fn deviation(&self, i: usize, j: usize, control: Point) -> f64 {
        let (a, b) = (self.points[i], self.points[j]);
        let curve: Vec<Point> = (0..=32).map(|k| quad(a, control, b, k as f64 / 32.0)).collect();
        let off_points = self.points[i..=j].iter().map(|&p| distance_to(&curve, p));
        let off_curve = curve.iter().map(|&q| distance_to(&self.points[i..=j], q));
        off_points.chain(off_curve).fold(0.0, f64::max)
    }
}

fn quad(a: Point, c: Point, b: Point, t: f64) -> Point {
    let u = 1.0 - t;
    a * (u * u) + c * (2.0 * u * t) + b * (t * t)
}

fn distance_to(polyline: &[Point], p: Point) -> f64 {
    polyline
        .windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let ab = b - a;
            let reach = ab.dot(ab);
            let t = if reach > 0.0 { ((p - a).dot(ab) / reach).clamp(0.0, 1.0) } else { 0.0 };
            (p - a.lerp(b, t)).length()
        })
        .fold(f64::INFINITY, f64::min)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub at: Point,
    pub into: Point,
    pub out: Point,
    pub corner: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Path(pub Vec<Vertex>);

impl Path {
    pub fn from_runs(runs: Vec<Run>) -> Path {
        let mut vertices: Vec<Vertex> = Vec::new();
        for run in runs.into_iter().filter(|r| r.len() >= 2) {
            for (k, (&at, &travel)) in run.points.iter().zip(&run.travel).enumerate() {
                let corner = k == 0 || k + 1 == run.points.len();
                match vertices.last_mut() {
                    Some(last) if (last.at - at).length() < 1e-6 => {
                        last.out = travel;
                        last.corner |= corner;
                    }
                    _ => vertices.push(Vertex { at, into: travel, out: travel, corner }),
                }
            }
        }
        if vertices.len() > 1 && (vertices[0].at - vertices[vertices.len() - 1].at).length() < 1e-6 {
            let last = vertices.pop().expect("a path has vertices");
            vertices[0].into = last.into;
            vertices[0].corner |= last.corner;
        }
        Path(vertices)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    Line(Point),
    Quad(Point, Point),
}

impl Segment {
    pub fn end(self) -> Point {
        match self {
            Segment::Line(p) | Segment::Quad(_, p) => p,
        }
    }

    fn mapped(self, f: impl Fn(Point) -> Point) -> Segment {
        match self {
            Segment::Line(p) => Segment::Line(f(p)),
            Segment::Quad(c, p) => Segment::Quad(f(c), f(p)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Contour {
    pub start: Point,
    pub segments: Vec<Segment>,
}

impl Contour {
    pub fn fitted(path: &Path) -> Contour {
        let vertices = &path.0;
        let first = vertices.iter().position(|v| v.corner).unwrap_or(0);
        let count = vertices.len();
        let start = vertices[first].at;
        let mut segments = Vec::new();
        let mut run = Run::default();
        run.push(start, vertices[first].out);
        for step in 1..=count {
            let v = vertices[(first + step) % count];
            if v.corner || step == count {
                run.push(v.at, v.into);
                if run.len() >= 2 {
                    run.fitted(&mut segments);
                }
                run = Run::default();
                run.push(v.at, v.out);
                continue;
            }
            run.push(v.at, v.out);
        }
        Contour { start, segments }
    }

    pub fn mapped(&self, f: impl Fn(Point) -> Point + Copy) -> Contour {
        Contour { start: f(self.start), segments: self.segments.iter().map(|s| s.mapped(f)).collect() }
    }

    pub fn polygon(&self) -> Vec<Point> {
        let mut points = vec![self.start];
        let mut at = self.start;
        for &segment in &self.segments {
            match segment {
                Segment::Line(p) => points.push(p),
                Segment::Quad(c, p) => points.extend((1..=8).map(|k| quad(at, c, p, k as f64 / 8.0))),
            }
            at = segment.end();
        }
        points
    }

    pub fn area(&self) -> f64 {
        let points = self.polygon();
        points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b)).sum::<f64>() / 2.0
    }
}
