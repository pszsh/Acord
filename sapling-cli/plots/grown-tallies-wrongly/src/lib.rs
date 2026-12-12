#[derive(Clone)]
pub struct Tally(i64);

impl Tally {
    pub fn new() -> Tally {
        Tally(0)
    }

    pub fn add(self, n: i64) -> Tally {
        Tally(self.0 + n)
    }

    pub fn total(&self) -> i64 {
        self.0
    }
}
