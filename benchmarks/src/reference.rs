fn numbers(result: &str) -> Vec<i64> {
    result
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|n| n.trim().parse::<f64>().unwrap_or_else(|_| panic!("a number, not {n:?}")) as i64)
        .collect()
}

fn decimals(value: i64, places: u32) -> String {
    let scale = 10i64.pow(places);
    let sign = if value < 0 { "-" } else { "" };
    let magnitude = value.abs();
    format!("{sign}{}.{:0width$}", magnitude / scale, magnitude % scale, width = places as usize)
}

pub(crate) fn nbody_output(result: &str, _size: usize) -> Vec<u8> {
    let energies = numbers(result);
    format!("{}\n{}\n", decimals(energies[0], 9), decimals(energies[1], 9)).into_bytes()
}

pub(crate) fn spectralnorm_output(result: &str, _size: usize) -> Vec<u8> {
    format!("{}\n", decimals(numbers(result)[0], 9)).into_bytes()
}

pub(crate) fn fannkuchredux_output(result: &str, size: usize) -> Vec<u8> {
    let found = numbers(result);
    format!("{}\nPfannkuchen({size}) = {}\n", found[0], found[1]).into_bytes()
}

pub(crate) fn mandelbrot_output(result: &str, size: usize) -> Vec<u8> {
    let mut out = format!("P4\n{size} {size}\n").into_bytes();
    out.extend(numbers(result).iter().map(|&byte| byte as u8));
    out
}

pub(crate) fn binarytrees_output(result: &str, _size: usize) -> Vec<u8> {
    let checks = numbers(result);
    let mut out = format!("stretch tree of depth {}\t check: {}\n", checks[0], checks[1]);
    let (each, long_lived) = checks[2..].split_at(checks.len() - 4);
    for depth in each.chunks(3) {
        out += &format!("{}\t trees of depth {}\t check: {}\n", depth[0], depth[1], depth[2]);
    }
    out += &format!("long lived tree of depth {}\t check: {}\n", long_lived[0], long_lived[1]);
    out.into_bytes()
}

pub(crate) fn matmul_output(result: &str, _size: usize) -> Vec<u8> {
    format!("{}\n", decimals(numbers(result)[0], 6)).into_bytes()
}

#[derive(Clone, Copy)]
struct Planet {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    mass: f64,
}

const SOLAR_MASS: f64 = 4.0 * std::f64::consts::PI * std::f64::consts::PI;
const DAYS_PER_YEAR: f64 = 365.24;

fn nbody_energy(bodies: &[Planet]) -> f64 {
    let mut e = 0.0;
    for i in 0..bodies.len() {
        let b = bodies[i];
        e += 0.5 * b.mass * (b.vx * b.vx + b.vy * b.vy + b.vz * b.vz);
        for b2 in &bodies[i + 1..] {
            let dx = b.x - b2.x;
            let dy = b.y - b2.y;
            let dz = b.z - b2.z;
            e -= (b.mass * b2.mass) / (dx * dx + dy * dy + dz * dz).sqrt();
        }
    }
    e
}

fn nbody_advance(bodies: &mut [Planet], dt: f64) {
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            let dx = bodies[i].x - bodies[j].x;
            let dy = bodies[i].y - bodies[j].y;
            let dz = bodies[i].z - bodies[j].z;
            let dsq = dx * dx + dy * dy + dz * dz;
            let mag = dt / (dsq * dsq.sqrt());
            let mj = bodies[j].mass * mag;
            bodies[i].vx -= dx * mj;
            bodies[i].vy -= dy * mj;
            bodies[i].vz -= dz * mj;
            let mi = bodies[i].mass * mag;
            bodies[j].vx += dx * mi;
            bodies[j].vy += dy * mi;
            bodies[j].vz += dz * mi;
        }
    }
    for b in bodies.iter_mut() {
        b.x += b.vx * dt;
        b.y += b.vy * dt;
        b.z += b.vz * dt;
    }
}

#[allow(clippy::excessive_precision)]
pub(crate) fn nbody_rust(n: usize) -> Vec<u8> {
    let mut bodies = [
        Planet { x: 0.0, y: 0.0, z: 0.0, vx: 0.0, vy: 0.0, vz: 0.0, mass: SOLAR_MASS },
        Planet {
            x: 4.84143144246472090e+00,
            y: -1.16032004402742839e+00,
            z: -1.03622044471123109e-01,
            vx: 1.66007664274403694e-03 * DAYS_PER_YEAR,
            vy: 7.69901118419740425e-03 * DAYS_PER_YEAR,
            vz: -6.90460016972063023e-05 * DAYS_PER_YEAR,
            mass: 9.54791938424326609e-04 * SOLAR_MASS,
        },
        Planet {
            x: 8.34336671824457987e+00,
            y: 4.12479856412430479e+00,
            z: -4.03523417114321381e-01,
            vx: -2.76742510726862411e-03 * DAYS_PER_YEAR,
            vy: 4.99852801234917238e-03 * DAYS_PER_YEAR,
            vz: 2.30417297573763929e-05 * DAYS_PER_YEAR,
            mass: 2.85885980666130812e-04 * SOLAR_MASS,
        },
        Planet {
            x: 1.28943695621391310e+01,
            y: -1.51111514016986312e+01,
            z: -2.23307578892655734e-01,
            vx: 2.96460137564761618e-03 * DAYS_PER_YEAR,
            vy: 2.37847173959480950e-03 * DAYS_PER_YEAR,
            vz: -2.96589568540237556e-05 * DAYS_PER_YEAR,
            mass: 4.36624404335156298e-05 * SOLAR_MASS,
        },
        Planet {
            x: 1.53796971148509165e+01,
            y: -2.59193146099879641e+01,
            z: 1.79258772950371181e-01,
            vx: 2.68067772490389322e-03 * DAYS_PER_YEAR,
            vy: 1.62824170038242295e-03 * DAYS_PER_YEAR,
            vz: -9.51592254519715870e-05 * DAYS_PER_YEAR,
            mass: 5.15138902046611451e-05 * SOLAR_MASS,
        },
    ];
    let (mut px, mut py, mut pz) = (0.0, 0.0, 0.0);
    for b in &bodies {
        px += b.vx * b.mass;
        py += b.vy * b.mass;
        pz += b.vz * b.mass;
    }
    bodies[0].vx = -px / SOLAR_MASS;
    bodies[0].vy = -py / SOLAR_MASS;
    bodies[0].vz = -pz / SOLAR_MASS;
    let before = nbody_energy(&bodies);
    for _ in 0..n {
        nbody_advance(&mut bodies, 0.01);
    }
    format!("{before:.9}\n{:.9}\n", nbody_energy(&bodies)).into_bytes()
}

fn eval_a(i: usize, j: usize) -> f64 {
    1.0 / ((i + j) * (i + j + 1) / 2 + i + 1) as f64
}

fn a_times_u(u: &[f64], au: &mut [f64]) {
    for (i, slot) in au.iter_mut().enumerate() {
        *slot = 0.0;
        for (j, &uj) in u.iter().enumerate() {
            *slot += eval_a(i, j) * uj;
        }
    }
}

fn at_times_u(u: &[f64], au: &mut [f64]) {
    for (i, slot) in au.iter_mut().enumerate() {
        *slot = 0.0;
        for (j, &uj) in u.iter().enumerate() {
            *slot += eval_a(j, i) * uj;
        }
    }
}

fn ata_times_u(u: &[f64], out: &mut [f64]) {
    let mut v = vec![0.0; u.len()];
    a_times_u(u, &mut v);
    at_times_u(&v, out);
}

pub(crate) fn spectralnorm_rust(n: usize) -> Vec<u8> {
    let mut u = vec![1.0; n];
    let mut v = vec![0.0; n];
    for _ in 0..10 {
        ata_times_u(&u, &mut v);
        ata_times_u(&v, &mut u);
    }
    let (mut vbv, mut vv) = (0.0, 0.0);
    for i in 0..n {
        vbv += u[i] * v[i];
        vv += v[i] * v[i];
    }
    format!("{:.9}\n", (vbv / vv).sqrt()).into_bytes()
}

pub(crate) fn fannkuchredux_rust(n: usize) -> Vec<u8> {
    let mut perm1: Vec<usize> = (0..n).collect();
    let mut perm = vec![0usize; n];
    let mut count = vec![0usize; n];
    let (mut flips, mut nperm, mut checksum) = (0i64, 0i64, 0i64);
    let mut r = n;
    loop {
        while r != 1 {
            count[r - 1] = r;
            r -= 1;
        }
        perm.copy_from_slice(&perm1);
        let mut f = 0i64;
        let mut k = perm[0];
        while k != 0 {
            let mut i = 0;
            while 2 * i < k {
                perm.swap(i, k - i);
                i += 1;
            }
            k = perm[0];
            f += 1;
        }
        flips = flips.max(f);
        checksum += if nperm % 2 == 0 { f } else { -f };
        loop {
            if r == n {
                return format!("{checksum}\nPfannkuchen({n}) = {flips}\n").into_bytes();
            }
            let p0 = perm1[0];
            for i in 0..r {
                perm1[i] = perm1[i + 1];
            }
            perm1[r] = p0;
            count[r] -= 1;
            if count[r] > 0 {
                break;
            }
            r += 1;
        }
        nperm += 1;
    }
}

pub(crate) fn mandelbrot_rust(n: usize) -> Vec<u8> {
    let (w, h) = (n, n);
    let mut out = format!("P4\n{w} {h}\n").into_bytes();
    let (mut bit_num, mut byte_acc) = (0, 0u8);
    let limit = 2.0;
    for y in 0..h {
        for x in 0..w {
            let (mut zr, mut zi, mut tr, mut ti) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let cr = 2.0 * x as f64 / w as f64 - 1.5;
            let ci = 2.0 * y as f64 / h as f64 - 1.0;
            let mut i = 0;
            while i < 50 && tr + ti <= limit * limit {
                zi = 2.0 * zr * zi + ci;
                zr = tr - ti + cr;
                tr = zr * zr;
                ti = zi * zi;
                i += 1;
            }
            byte_acc <<= 1;
            if tr + ti <= limit * limit {
                byte_acc |= 0x01;
            }
            bit_num += 1;
            if bit_num == 8 {
                out.push(byte_acc);
                byte_acc = 0;
                bit_num = 0;
            } else if x == w - 1 {
                byte_acc <<= 8 - w % 8;
                out.push(byte_acc);
                byte_acc = 0;
                bit_num = 0;
            }
        }
    }
    out
}

const ALU: &[u8] = b"GGCCGGGCGCGGTGGCTCACGCCTGTAATCCCAGCACTTTGGGAGGCCGAGGCGGGCGGATCACCTGAGGTCAGGAGTTCGAGACCAGCCTGGCCAACATGGTGAAACCCCGTCTCTACTAAAAATACAAAAATTAGCCGGGCGTGGTGGCGCGCGCCTGTAATCCCAGCTACTCGGGAGGCTGAGGCAGGAGAATCGCTTGAACCCGGGAGGCGGAGGTTGCAGTGAGCCGAGATCGCGCCACTGCACTCCAGCCTGGGCGACAGAGCGAGACTCCGTCTCAAAAA";
const IUB: &[u8] = b"acgtBDHKMNRSVWY";
const IUB_P: [f64; 15] = [0.27, 0.12, 0.12, 0.27, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02, 0.02];
const HOMOSAPIENS: &[u8] = b"acgt";
const HOMOSAPIENS_P: [f64; 4] = [0.3029549426680, 0.1979883004921, 0.1975473066391, 0.3015094502008];

fn repeat_fasta(out: &mut Vec<u8>, seq: &[u8], n: usize) {
    let mut i = 0;
    while i < n {
        out.push(seq[i % seq.len()]);
        if i % 60 == 59 {
            out.push(b'\n');
        }
        i += 1;
    }
    if i % 60 != 0 {
        out.push(b'\n');
    }
}

fn random_fasta(out: &mut Vec<u8>, seed: &mut u32, symb: &[u8], probability: &[f64], n: usize) {
    let mut i = 0;
    while i < n {
        *seed = (*seed * 3877 + 29573) % 139968;
        let mut v = (1.0f32 * *seed as f32 / 139968.0f32) as f64;
        let mut j = 0;
        while j < symb.len() - 1 {
            v -= probability[j];
            if v < 0.0 {
                break;
            }
            j += 1;
        }
        out.push(symb[j]);
        if i % 60 == 59 {
            out.push(b'\n');
        }
        i += 1;
    }
    if i % 60 != 0 {
        out.push(b'\n');
    }
}

pub(crate) fn fasta_rust(n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut seed = 42u32;
    out.extend_from_slice(b">ONE Homo sapiens alu\n");
    repeat_fasta(&mut out, ALU, n * 2);
    out.extend_from_slice(b">TWO IUB ambiguity codes\n");
    random_fasta(&mut out, &mut seed, IUB, &IUB_P, n * 3);
    out.extend_from_slice(b">THREE Homo sapiens frequency\n");
    random_fasta(&mut out, &mut seed, HOMOSAPIENS, &HOMOSAPIENS_P, n * 5);
    out
}

struct Tree {
    left: Option<Box<Tree>>,
    right: Option<Box<Tree>>,
}

fn bottom_up(depth: u32) -> Box<Tree> {
    match depth {
        0 => Box::new(Tree { left: None, right: None }),
        _ => Box::new(Tree { left: Some(bottom_up(depth - 1)), right: Some(bottom_up(depth - 1)) }),
    }
}

fn item_check(tree: &Tree) -> i64 {
    match (&tree.left, &tree.right) {
        (Some(left), Some(right)) => 1 + item_check(left) + item_check(right),
        _ => 1,
    }
}

pub(crate) fn binarytrees_rust(n: usize) -> Vec<u8> {
    let min_depth = 4u32;
    let max_depth = (n as u32).max(min_depth + 2);
    let stretch_depth = max_depth + 1;
    let mut out = format!("stretch tree of depth {stretch_depth}\t check: {}\n", item_check(&bottom_up(stretch_depth)));
    let long_lived = bottom_up(max_depth);
    let mut depth = min_depth;
    while depth <= max_depth {
        let iterations = 1i64 << (max_depth - depth + min_depth);
        let mut check = 0;
        for _ in 0..iterations {
            check += item_check(&bottom_up(depth));
        }
        out += &format!("{iterations}\t trees of depth {depth}\t check: {check}\n");
        depth += 2;
    }
    out += &format!("long lived tree of depth {max_depth}\t check: {}\n", item_check(&long_lived));
    out.into_bytes()
}

fn mat_gen(n: usize) -> Vec<Vec<f64>> {
    let tmp = 1.0 / n as f64 / n as f64;
    (0..n)
        .map(|i| (0..n).map(|j| tmp * (i as f64 - j as f64) * (i as f64 + j as f64)).collect())
        .collect()
}

pub(crate) fn matmul_rust(n: usize) -> Vec<u8> {
    let a = mat_gen(n);
    let b = mat_gen(n);
    let mut c = vec![vec![0.0f64; n]; n];
    for i in 0..n {
        for k in 0..n {
            for j in 0..n {
                c[i][j] += a[i][k] * b[k][j];
            }
        }
    }
    format!("{:.6}\n", c[n >> 1][n >> 1]).into_bytes()
}
