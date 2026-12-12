#[derive(Clone, Debug)]
pub struct Entry {
    pub seed: String,
}

pub struct Grown {
    pub entries: Vec<Entry>,
}

pub fn grown(n: i64) -> Grown {
    Grown { entries: (0..n).map(|i| Entry { seed: format!("s{i}") }).collect() }
}

pub enum Shape {
    Square { side: i64 },
    Circle { radius: i64 },
}

pub fn shape(n: i64) -> Shape {
    match n % 2 {
        0 => Shape::Square { side: n },
        _ => Shape::Circle { radius: n },
    }
}
