#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Limits {
    pub call_depth: Option<u32>,
    pub iterations: Option<usize>,
    pub number_digits: Option<u64>,
}

impl Limits {
    pub const EDITOR: Limits = Limits { call_depth: Some(1_000), iterations: Some(1_000_000), number_digits: Some(1_000_000) };
}
