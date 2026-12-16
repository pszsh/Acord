mod a {
    #[inline(never)]
    pub fn answer() -> i32 {
        tens(1)
    }

    fn tens(x: i32) -> i32 {
        x * 10
    }
}

mod b {
    #[inline(never)]
    pub fn unrelated() -> i32 {
        0
    }
}

fn main() {
    let mut line = String::new();
    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {
        println!("{} {}", a::answer(), b::unrelated());
        line.clear();
    }
}
