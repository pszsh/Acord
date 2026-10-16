#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Limits {
    pub call_depth: Option<u32>,
    pub iterations: Option<usize>,
}
