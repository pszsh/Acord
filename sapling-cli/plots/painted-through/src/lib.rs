pub fn shade(x: i64) -> i64 {
    x + 1
}

pub fn tint(x: i64) -> i64 {
    x * 2
}

pub fn paint(x: i64) -> i64 {
    shade(x) + tint(x)
}
