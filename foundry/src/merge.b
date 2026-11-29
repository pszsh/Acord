```rust
use std::f64::consts::FRAC_PI_2;

use crate::pen::{End, Nib, Spine, Stroke};
use crate::__sapling::is;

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

fn overlapping_and_meeting_strokes_merge() -> Result<(), String> {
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

fn outlines_of_two_bars_apart() -> usize {
    shape(&[bar(pt(-100.0, 0.0), pt(100.0, 0.0)), bar(pt(-100.0, 300.0), pt(100.0, 300.0))]).len()
}
```

seed merged {
    make overlapping_and_meeting_strokes_merge()
    break outlines_of_two_bars_apart() when 1
}
