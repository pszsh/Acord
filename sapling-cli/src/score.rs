pub fn depth(level: usize) -> String {
    match level {
        0 => "seeds only".to_string(),
        1 => "1 branch deep".to_string(),
        n => format!("{n} branches deep"),
    }
}

pub fn award(level: usize) -> f64 {
    (level + 1).max(2) as f64
}

pub fn bonus(level: usize) -> f64 {
    10.0 * (level + 1) as f64
}

pub const SEED: f64 = 1.0;

pub fn coverage_score(items: usize) -> f64 {
    items as f64 * (SEED + award(0))
}

pub fn ladder_score(items: usize) -> (f64, usize) {
    let mut score = coverage_score(items);
    let mut here = items;
    let mut level = 0usize;
    loop {
        let connectors = here / 2;
        if connectors == 0 {
            return (score, level);
        }
        score += connectors as f64 * 2.0 * bonus(level);
        here = connectors;
        level += 1;
        score += here as f64 * award(level);
    }
}
