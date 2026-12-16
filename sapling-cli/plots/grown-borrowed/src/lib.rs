#[derive(Debug)]
pub struct Weights<'a> {
    values: &'a [f64],
}

static VALUES: [f64; 3] = [1.0, 2.0, 3.0];

pub fn weights() -> Weights<'static> {
    Weights { values: &VALUES }
}

impl<'a> Weights<'a> {
    pub fn new(values: &'a [f64]) -> Self {
        Weights { values }
    }

    pub fn scaled(&self, by: Option<&[f64; 3]>) -> f64 {
        match by {
            Some(by) => self.values.iter().zip(by).map(|(value, factor)| value * factor).sum(),
            None => self.values.iter().sum(),
        }
    }
}
