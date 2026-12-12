#[derive(Debug, Clone)]
pub struct Outline {
    pub radius: f64,
}

impl Outline {
    pub fn circle(radius: f64) -> Outline {
        Outline { radius }
    }
}
