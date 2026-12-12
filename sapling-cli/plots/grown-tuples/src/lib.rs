#[derive(Debug)]
pub struct Tag {
    pub name: String,
}

pub type Split = (f64, f64);

pub fn split(x: f64) -> Split {
    (x.floor(), x - x.floor())
}

pub fn tagged(name: &str) -> (Tag, usize) {
    (Tag { name: name.to_string() }, name.len())
}
