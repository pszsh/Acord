import sys
import time


def fib(n):
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)


def is_prime(n):
    if n < 2:
        return 0
    d = 2
    while d * d <= n:
        if n % d == 0:
            return 0
        d += 1
    return 1


def count_primes(limit):
    count = 0
    for i in range(limit):
        count += is_prime(i)
    return count


def largest_prime_factor(n):
    x = n
    f = 2
    best = 1
    while f * f <= x:
        while x % f == 0:
            best = f
            x //= f
        f += 1
    if x > 1:
        best = x
    return best


def reverse_num(n):
    r = 0
    x = n
    while x > 0:
        r = r * 10 + x % 10
        x //= 10
    return r


def largest_palindrome():
    best = 0
    for i in range(100, 1000):
        for j in range(i, 1000):
            p = i * j
            if p > best and p == reverse_num(p):
                best = p
    return best


def largest_hex_palindrome():
    best = 0
    for i in range(100, 1000):
        for j in range(i, 1000):
            p = i * j
            if p > best:
                s = format(p, "x")
                if s == s[::-1]:
                    best = p
    return best


def nth_prime(k):
    count = 0
    n = 1
    while count < k:
        n += 1
        if is_prime(n):
            count += 1
    return n


def collatz_len(n):
    x = n
    c = 1
    while x > 1:
        if x % 2 == 0:
            x //= 2
        else:
            x = 3 * x + 1
        c += 1
    return c


def longest_collatz(limit):
    best = 0
    best_n = 0
    for i in range(1, limit):
        c = collatz_len(i)
        if c > best:
            best = c
            best_n = i
    return best_n


def collatz_len_recursive(x):
    if x <= 1:
        return 1
    if x % 2 == 0:
        return 1 + collatz_len_recursive(x // 2)
    return 1 + collatz_len_recursive(3 * x + 1)


def longest_collatz_recursive(limit):
    best = 0
    best_n = 0
    for i in range(1, limit):
        c = collatz_len_recursive(i)
        if c > best:
            best = c
            best_n = i
    return best_n


PROGRAMS = {
    "fib": lambda: fib(30),
    "primes": lambda: count_primes(50000),
    "euler3": lambda: largest_prime_factor(600851475143),
    "palindrome_arith": largest_palindrome,
    "euler4": largest_hex_palindrome,
    "euler7": lambda: nth_prime(10001),
    "euler14": lambda: longest_collatz(100000),
    "euler14_recursive": lambda: longest_collatz_recursive(100000),
}


def timed(program, times):
    at = time.perf_counter()
    result = None
    for _ in range(times):
        result = program()
    return (time.perf_counter() - at) * 1000.0, result


def main():
    name = sys.argv[1]
    budget = float(sys.argv[2])
    program = PROGRAMS[name]
    once = float("inf")
    twice = float("inf")
    samples = 0
    result = None
    started = time.perf_counter()
    while samples < 5 or time.perf_counter() - started < budget:
        one, first = timed(program, 1)
        two, second = timed(program, 2)
        if first != second:
            raise SystemExit(f"{name} gave {first} once and {second} twice")
        once = min(once, one)
        twice = min(twice, two)
        result = first
        samples += 1
        if samples >= 200:
            break
    print(f"{once:.4f} {twice:.4f} {samples} {result}")


main()
