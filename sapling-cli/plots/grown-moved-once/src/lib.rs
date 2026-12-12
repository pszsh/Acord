pub struct Token(i64);

pub fn token() -> Token {
    Token(7)
}

pub fn spend(t: Token) -> i64 {
    t.0
}
