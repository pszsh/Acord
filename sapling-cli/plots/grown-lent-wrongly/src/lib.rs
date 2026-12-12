pub struct Counter {
    n: i64,
}

pub fn counter() -> Counter {
    Counter { n: 0 }
}

pub fn bump(c: &mut Counter) -> i64 {
    c.n += 1;
    c.n
}
