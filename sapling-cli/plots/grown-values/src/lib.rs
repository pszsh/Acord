pub mod turn;

pub fn reach(sense: turn::Sense, length: f64) -> f64 {
    match sense {
        turn::Sense::Forward => length,
        turn::Sense::Back => -length,
    }
}

pub fn length(x: f64) -> f64 {
    x
}
