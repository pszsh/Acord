#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sense {
    Forward,
    Back,
}

pub const TURNS: f64 = 3.0;

pub struct Turn;

impl Turn {
    pub const UNIT: f64 = 1.0;
}
