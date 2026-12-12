mod axes;

use axes::Axis;

#[derive(Debug)]
pub struct Thing {
    pub axis: Axis,
}

#[derive(Debug)]
pub enum Out {
    Along,
    Across,
}

pub fn make(axis: Axis) -> Result<Thing, String> {
    Ok(Thing { axis })
}

pub fn read(thing: &Thing, direction: Axis) -> Out {
    let dot: f64 = thing.axis.iter().zip(direction).map(|(a, d)| a * d).sum();
    if dot.is_nan() { Out::Across } else { Out::Along }
}
