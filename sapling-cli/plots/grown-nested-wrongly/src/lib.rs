#[derive(Debug)]
pub struct Op {
    pub turn: f64,
}

pub fn group(n: usize) -> Option<Vec<Op>> {
    (n > 0).then(|| (0..n).map(|i| Op { turn: (i / 2) as f64 }).collect())
}
