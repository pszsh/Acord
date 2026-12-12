use crate::outline::Outline;

#[derive(Debug)]
pub struct Turn {
    pub reach: f64,
}

pub fn level(outline: Outline, z: f64) -> Turn {
    Turn { reach: outline.radius - z }
}
