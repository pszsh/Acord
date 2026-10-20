use std::hint::black_box;

pub(crate) fn fib_i64(n: i64) -> i64 {
    if n < 2 {
        return n;
    }
    fib_i64(n - 1) + fib_i64(n - 2)
}

pub(crate) fn fib_f64(n: f64) -> f64 {
    if n < 2.0 {
        return n;
    }
    fib_f64(n - 1.0) + fib_f64(n - 2.0)
}

fn is_prime_i64(n: i64) -> i64 {
    if n < 2 {
        return 0;
    }
    let mut d = 2i64;
    while d * d <= n {
        if n % d == 0 {
            return 0;
        }
        d += 1;
    }
    1
}

fn is_prime_f64(n: f64) -> f64 {
    if n < 2.0 {
        return 0.0;
    }
    let mut d = 2.0f64;
    while d * d <= n {
        if n % d == 0.0 {
            return 0.0;
        }
        d += 1.0;
    }
    1.0
}

pub(crate) fn count_primes_i64(limit: i64) -> i64 {
    let mut count = 0i64;
    let mut i = 0i64;
    while i < limit {
        count += is_prime_i64(i);
        i += 1;
    }
    count
}

pub(crate) fn count_primes_f64(limit: f64) -> f64 {
    let mut count = 0.0f64;
    let mut i = 0.0f64;
    while i < limit {
        count += is_prime_f64(i);
        i += 1.0;
    }
    count
}

pub(crate) fn largest_prime_factor_i64(n: i64) -> i64 {
    let mut x = n;
    let mut f = 2i64;
    let mut best = 1i64;
    while f * f <= x {
        while x % f == 0 {
            best = f;
            x /= f;
        }
        f += 1;
    }
    if x > 1 {
        best = x;
    }
    best
}

pub(crate) fn largest_prime_factor_f64(n: f64) -> f64 {
    let mut x = n;
    let mut f = 2.0f64;
    let mut best = 1.0f64;
    while f * f <= x {
        while x % f == 0.0 {
            best = f;
            x /= f;
        }
        f += 1.0;
    }
    if x > 1.0 {
        best = x;
    }
    best
}

fn reverse_num_i64(n: i64) -> i64 {
    let mut r = 0i64;
    let mut x = n;
    while x > 0 {
        r = r * 10 + (x % 10);
        x /= 10;
    }
    r
}

fn reverse_num_f64(n: f64) -> f64 {
    let mut r = 0.0f64;
    let mut x = n;
    while x > 0.0 {
        r = r * 10.0 + (x % 10.0);
        x = (x / 10.0).floor();
    }
    r
}

pub(crate) fn largest_palindrome_i64() -> i64 {
    let mut best = 0i64;
    let mut i = black_box(100i64);
    while i < 1000 {
        let mut j = i;
        while j < 1000 {
            let p = i * j;
            if p > best && p == reverse_num_i64(p) {
                best = p;
            }
            j += 1;
        }
        i += 1;
    }
    best
}

pub(crate) fn largest_palindrome_f64() -> f64 {
    let mut best = 0.0f64;
    let mut i = black_box(100.0f64);
    while i < 1000.0 {
        let mut j = i;
        while j < 1000.0 {
            let p = i * j;
            if p > best && p == reverse_num_f64(p) {
                best = p;
            }
            j += 1.0;
        }
        i += 1.0;
    }
    best
}

pub(crate) fn largest_hex_palindrome_i64() -> i64 {
    let mut best = 0i64;
    for i in black_box(100i64)..1000 {
        for j in i..1000 {
            let p = i * j;
            if p > best {
                let s = format!("{p:x}");
                let r: String = s.chars().rev().collect();
                if s == r {
                    best = p;
                }
            }
        }
    }
    best
}

pub(crate) fn largest_hex_palindrome_f64() -> f64 {
    let mut best = 0.0f64;
    let mut i = black_box(100.0f64);
    while i < 1000.0 {
        let mut j = i;
        while j < 1000.0 {
            let p = i * j;
            if p > best {
                let s = format!("{:x}", p as i64);
                let r: String = s.chars().rev().collect();
                if s == r {
                    best = p;
                }
            }
            j += 1.0;
        }
        i += 1.0;
    }
    best
}

pub(crate) fn nth_prime_i64(k: i64) -> i64 {
    let mut count = 0i64;
    let mut n = 1i64;
    while count < k {
        n += 1;
        if is_prime_i64(n) == 1 {
            count += 1;
        }
    }
    n
}

pub(crate) fn nth_prime_f64(k: f64) -> f64 {
    let mut count = 0.0f64;
    let mut n = 1.0f64;
    while count < k {
        n += 1.0;
        if is_prime_f64(n) == 1.0 {
            count += 1.0;
        }
    }
    n
}

fn collatz_len_i64(n: i64) -> i64 {
    let mut x = n;
    let mut c = 1i64;
    while x > 1 {
        if x % 2 == 0 {
            x /= 2;
        } else {
            x = 3 * x + 1;
        }
        c += 1;
    }
    c
}

fn collatz_len_f64(n: f64) -> f64 {
    let mut x = n;
    let mut c = 1.0f64;
    while x > 1.0 {
        if x % 2.0 == 0.0 {
            x /= 2.0;
        } else {
            x = 3.0 * x + 1.0;
        }
        c += 1.0;
    }
    c
}

pub(crate) fn longest_collatz_i64(limit: i64) -> i64 {
    let mut best = 0i64;
    let mut best_n = 0i64;
    let mut i = 1i64;
    while i < limit {
        let c = collatz_len_i64(i);
        if c > best {
            best = c;
            best_n = i;
        }
        i += 1;
    }
    best_n
}

pub(crate) fn longest_collatz_f64(limit: f64) -> f64 {
    let mut best = 0.0f64;
    let mut best_n = 0.0f64;
    let mut i = 1.0f64;
    while i < limit {
        let c = collatz_len_f64(i);
        if c > best {
            best = c;
            best_n = i;
        }
        i += 1.0;
    }
    best_n
}

fn collatz_len_recursive_i64(x: i64) -> i64 {
    if x <= 1 {
        return 1;
    }
    if x % 2 == 0 {
        return 1 + collatz_len_recursive_i64(x / 2);
    }
    1 + collatz_len_recursive_i64(3 * x + 1)
}

fn collatz_len_recursive_f64(x: f64) -> f64 {
    if x <= 1.0 {
        return 1.0;
    }
    if x % 2.0 == 0.0 {
        return 1.0 + collatz_len_recursive_f64(x / 2.0);
    }
    1.0 + collatz_len_recursive_f64(3.0 * x + 1.0)
}

pub(crate) fn longest_collatz_recursive_i64(limit: i64) -> i64 {
    let mut best = 0i64;
    let mut best_n = 0i64;
    let mut i = 1i64;
    while i < limit {
        let c = collatz_len_recursive_i64(i);
        if c > best {
            best = c;
            best_n = i;
        }
        i += 1;
    }
    best_n
}

pub(crate) fn longest_collatz_recursive_f64(limit: f64) -> f64 {
    let mut best = 0.0f64;
    let mut best_n = 0.0f64;
    let mut i = 1.0f64;
    while i < limit {
        let c = collatz_len_recursive_f64(i);
        if c > best {
            best = c;
            best_n = i;
        }
        i += 1.0;
    }
    best_n
}

fn text(value: impl std::fmt::Display) -> Vec<u8> {
    value.to_string().into_bytes()
}

pub mod as_i64 {
    use super::*;

    pub fn fib(_: usize) -> Vec<u8> {
        text(fib_i64(black_box(30)))
    }

    pub fn primes(_: usize) -> Vec<u8> {
        text(count_primes_i64(black_box(50000)))
    }

    pub fn euler3(_: usize) -> Vec<u8> {
        text(largest_prime_factor_i64(black_box(600851475143)))
    }

    pub fn palindrome_arith(_: usize) -> Vec<u8> {
        text(largest_palindrome_i64())
    }

    pub fn euler4(_: usize) -> Vec<u8> {
        text(largest_hex_palindrome_i64())
    }

    pub fn euler7(_: usize) -> Vec<u8> {
        text(nth_prime_i64(black_box(10001)))
    }

    pub fn euler14(_: usize) -> Vec<u8> {
        text(longest_collatz_i64(black_box(100000)))
    }

    pub fn euler14_recursive(_: usize) -> Vec<u8> {
        text(longest_collatz_recursive_i64(black_box(100000)))
    }
}

pub mod as_f64 {
    use super::*;

    pub fn fib(_: usize) -> Vec<u8> {
        text(fib_f64(black_box(30.0)))
    }

    pub fn primes(_: usize) -> Vec<u8> {
        text(count_primes_f64(black_box(50000.0)))
    }

    pub fn euler3(_: usize) -> Vec<u8> {
        text(largest_prime_factor_f64(black_box(600851475143.0)))
    }

    pub fn palindrome_arith(_: usize) -> Vec<u8> {
        text(largest_palindrome_f64())
    }

    pub fn euler4(_: usize) -> Vec<u8> {
        text(largest_hex_palindrome_f64())
    }

    pub fn euler7(_: usize) -> Vec<u8> {
        text(nth_prime_f64(black_box(10001.0)))
    }

    pub fn euler14(_: usize) -> Vec<u8> {
        text(longest_collatz_f64(black_box(100000.0)))
    }

    pub fn euler14_recursive(_: usize) -> Vec<u8> {
        text(longest_collatz_recursive_f64(black_box(100000.0)))
    }
}
