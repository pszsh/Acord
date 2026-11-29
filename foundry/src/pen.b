```rust
use crate::__sapling::is;

fn polygon(stroke: &Stroke) -> Vec<Point> {
    stroke.outline().iter().flat_map(|c| c.polygon()).collect()
}

fn top_at(stroke: &Stroke, x: f64) -> f64 {
    let mut top = f64::NEG_INFINITY;
    for contour in stroke.outline() {
        let points = contour.polygon();
        for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
            if (a.x - x) * (b.x - x) <= 0.0 && a.x != b.x {
                top = top.max(a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x));
            }
        }
    }
    top
}

fn tenths(v: f64) -> i64 {
    (v * 10.0).round() as i64
}

fn standing_on_its_circles(nib: Nib) -> Result<(), String> {
    let line = Spine::from(pt(0.0, 0.0)).line(pt(400.0, 0.0));
    let (r0, r1, length) = (20.0_f64, 140.0_f64, 400.0_f64);
    let lean = ((r1 - r0) / length).asin();
    let first = pt(-r0 * lean.sin(), r0 * lean.cos());
    let last = pt(length - r1 * lean.sin(), r1 * lean.cos());
    let tangent = first.y + (last.y - first.y) * (200.0 - first.x) / (last.x - first.x);
    let top = top_at(&Stroke::new(line, nib, (End::Round, End::Round)), 200.0);
    is(tenths(top), tenths(tangent), "the top of a 400-unit stroke halfway along, in tenths of a unit, against the line touching a 40-unit circle at its start and a 280-unit one at its end")
}

fn extent(stroke: &Stroke) -> [i64; 4] {
    let points = polygon(stroke);
    let fold = |f: fn(f64, f64) -> f64, start: f64, axis: fn(&Point) -> f64| points.iter().map(axis).fold(start, f).round() as i64;
    [
        fold(f64::min, f64::INFINITY, |p| p.x),
        fold(f64::min, f64::INFINITY, |p| p.y),
        fold(f64::max, f64::NEG_INFINITY, |p| p.x),
        fold(f64::max, f64::NEG_INFINITY, |p| p.y),
    ]
}

fn stem_ending_on_its_lines(ends: End) -> Result<(), String> {
    let stem = Stroke::new(Spine::from(pt(0.0, 0.0)).line(pt(0.0, 300.0)), Nib::round(80.0), (ends, ends));
    is(extent(&stem), [-40, 0, 40, 300], "the bounds of a stem from 0 to 300 drawn with an 80-unit nib")
}

fn thickness(nib: &Nib, direction: Point) -> i64 {
    let stroke = Stroke::new(Spine::from(pt(0.0, 0.0)).line(direction * 300.0), nib.clone(), (End::Square, End::Square));
    let across = direction.left();
    let middle = direction * 150.0;
    let points = polygon(&stroke);
    let along = |p: Point| (p - middle).dot(direction);
    let crossings: Vec<f64> = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .filter(|(a, b)| along(**a) * along(**b) <= 0.0 && along(**a) != along(**b))
        .map(|(a, b)| (a.lerp(*b, along(*a) / (along(*a) - along(*b))) - middle).dot(across))
        .collect();
    let spread = crossings.iter().copied().fold(f64::NEG_INFINITY, f64::max) - crossings.iter().copied().fold(f64::INFINITY, f64::min);
    spread.round() as i64
}

fn thick_and_thin(nib: Nib) -> Result<(), String> {
    let directions = [pt(1.0, 0.0), pt(0.0, 1.0), Point::at_angle(std::f64::consts::FRAC_PI_4)];
    is(directions.map(|d| thickness(&nib, d)), [71, 71, 10], "how thick a stroke is across, drawn right, up, and up at 45°")
}

fn runs_after_pruning(reach: f64) -> Result<(), String> {
    let contact = |x: f64, y: f64| Contact { at: pt(x, y), normal: pt(0.0, 1.0), travel: pt(1.0, 0.0), length: x };
    let looped = [contact(0.0, 0.0), contact(10.0, 0.0), contact(10.0, 5.0), contact(5.0, 5.0), contact(5.0, -5.0), contact(20.0, -5.0)];
    let plain = [contact(0.0, 0.0), contact(10.0, 0.0), contact(20.0, 5.0)];
    let points = |runs: Vec<Run>| runs.iter().map(|r| r.len()).collect::<Vec<_>>();
    is(
        [points(pruned(&looped, reach)), points(pruned(&plain, reach))],
        [vec![2, 3], vec![3]],
        "points in each run left after pruning a side whose loop spans 10 units along the stroke, then a side that does not loop",
    )
}

fn growing_nib() -> Nib {
    Nib::round(40.0).pressed(Profile::constant(1.0).to(1.0, 7.0, Ease::Linear))
}

fn stands_on_its_circles(growing: bool) -> Result<(), String> {
    standing_on_its_circles(if growing { growing_nib() } else { Nib::round(160.0) })
}

fn stem_ends(cut: bool) -> Result<(), String> {
    stem_ending_on_its_lines(if cut { End::Cut(0.0) } else { End::Round })
}

fn thick_and_thin_by_direction(broad: bool) -> Result<(), String> {
    thick_and_thin(if broad { Nib::oval(100.0, 10.0, std::f64::consts::FRAC_PI_4) } else { Nib::round(80.0) })
}
```

seed Stroke::outline {
    make stands_on_its_circles(true)
    break stands_on_its_circles(false)
}

seed Stroke::outline {
    make stem_ends(true)
    break stem_ends(false)
}

seed Stroke::outline {
    make thick_and_thin_by_direction(true)
    break thick_and_thin_by_direction(false)
}

seed pruned {
    make runs_after_pruning(20)
    break runs_after_pruning(4)
}
