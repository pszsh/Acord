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

pub(crate) fn shown(result: &str, _size: usize) -> Vec<u8> {
    result.as_bytes().to_vec()
}

pub(crate) fn checksum(result: &str, _size: usize) -> Vec<u8> {
    format!("{}\n", result.trim()).into_bytes()
}
