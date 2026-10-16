function fib(n) {
    if (n < 2) return n;
    return fib(n - 1) + fib(n - 2);
}

function isPrime(n) {
    if (n < 2) return 0;
    let d = 2;
    while (d * d <= n) {
        if (n % d === 0) return 0;
        d += 1;
    }
    return 1;
}

function countPrimes(limit) {
    let count = 0;
    for (let i = 0; i < limit; i++) count += isPrime(i);
    return count;
}

function largestPrimeFactor(n) {
    let x = n;
    let f = 2;
    let best = 1;
    while (f * f <= x) {
        while (x % f === 0) {
            best = f;
            x = Math.floor(x / f);
        }
        f += 1;
    }
    if (x > 1) best = x;
    return best;
}

function reverseNum(n) {
    let r = 0;
    let x = n;
    while (x > 0) {
        r = r * 10 + (x % 10);
        x = Math.floor(x / 10);
    }
    return r;
}

function largestPalindrome() {
    let best = 0;
    for (let i = 100; i < 1000; i++) {
        for (let j = i; j < 1000; j++) {
            const p = i * j;
            if (p > best && p === reverseNum(p)) best = p;
        }
    }
    return best;
}

function largestHexPalindrome() {
    let best = 0;
    for (let i = 100; i < 1000; i++) {
        for (let j = i; j < 1000; j++) {
            const p = i * j;
            if (p > best) {
                const s = p.toString(16);
                if (s === [...s].reverse().join("")) best = p;
            }
        }
    }
    return best;
}

function nthPrime(k) {
    let count = 0;
    let n = 1;
    while (count < k) {
        n += 1;
        if (isPrime(n)) count += 1;
    }
    return n;
}

function collatzLen(n) {
    let x = n;
    let c = 1;
    while (x > 1) {
        if (x % 2 === 0) x = x / 2;
        else x = 3 * x + 1;
        c += 1;
    }
    return c;
}

function longestCollatz(limit) {
    let best = 0;
    let bestN = 0;
    for (let i = 1; i < limit; i++) {
        const c = collatzLen(i);
        if (c > best) {
            best = c;
            bestN = i;
        }
    }
    return bestN;
}

function collatzLenRecursive(x) {
    if (x <= 1) return 1;
    if (x % 2 === 0) return 1 + collatzLenRecursive(x / 2);
    return 1 + collatzLenRecursive(3 * x + 1);
}

function longestCollatzRecursive(limit) {
    let best = 0;
    let bestN = 0;
    for (let i = 1; i < limit; i++) {
        const c = collatzLenRecursive(i);
        if (c > best) {
            best = c;
            bestN = i;
        }
    }
    return bestN;
}

const PROGRAMS = {
    fib: () => fib(30),
    primes: () => countPrimes(50000),
    euler3: () => largestPrimeFactor(600851475143),
    palindrome_arith: largestPalindrome,
    euler4: largestHexPalindrome,
    euler7: () => nthPrime(10001),
    euler14: () => longestCollatz(100000),
    euler14_recursive: () => longestCollatzRecursive(100000),
};

function timed(program, times) {
    const at = performance.now();
    let result;
    for (let k = 0; k < times; k++) result = program();
    return [performance.now() - at, result];
}

function main() {
    const [name, budget] = [process.argv[2], Number(process.argv[3])];
    const program = PROGRAMS[name];
    let once = Infinity;
    let twice = Infinity;
    let samples = 0;
    let result;
    const started = performance.now();
    while (samples < 5 || (performance.now() - started) / 1000 < budget) {
        const [one, first] = timed(program, 1);
        const [two, second] = timed(program, 2);
        if (first !== second) throw new Error(`${name} gave ${first} once and ${second} twice`);
        once = Math.min(once, one);
        twice = Math.min(twice, two);
        result = first;
        samples += 1;
        if (samples >= 200) break;
    }
    console.log(`${once.toFixed(4)} ${twice.toFixed(4)} ${samples} ${result}`);
}

main();
