pub struct Enable {
    pub names: &'static [&'static str],
    pub pair: Option<usize>,
    pub default: bool,
    pub info: &'static str,
}

pub const I64: usize = 0;
pub const F64: usize = 1;
pub const SPICE: usize = 2;
pub const SI: usize = 3;
pub const BIGNUM: usize = 4;
pub const RING: usize = 5;
pub const SCINOTE: usize = 6;

pub const ENABLES: &[Enable] = &[
    Enable {
        names: &["i64"],
        pair: Some(F64),
        default: true,
        info: "Promotes all variables to i64 when it is more performant to do so and is no less accurate than f64. May use twice as much memory, but is often an equal exchange for performance. Recommended on modern platforms with a fast internal SSDs as the boot volume/partition/drive. Aka, if your primary page/swapfile is located on an SSD, you're gonna find this to be ~1.5-2x faster than f64 enabled. f64 is still honored wherever type is specified.",
    },
    Enable {
        names: &["f64"],
        pair: Some(I64),
        default: false,
        info: "Keeps every number an f64. Whole numbers past 2^53 round.",
    },
    Enable {
        names: &["spice"],
        pair: None,
        default: false,
        info: "Turns on unit literals such as `10k` and `1nF`, and shows numbers with metric prefixes.",
    },
    Enable {
        names: &["SI", "si", "metric"],
        pair: None,
        default: false,
        info: "Turns on SI unit names such as `mm` and `kg`.",
    },
    Enable {
        names: &["bignum", "complex", "dashu"],
        pair: None,
        default: false,
        info: "Turns on exact numbers: rationals, reals and complex.",
    },
    Enable {
        names: &["ring"],
        pair: None,
        default: false,
        info: "Turns on ring buffers: fixed-size queues that drop their oldest item when full, made with `ring(8)`.",
    },
    Enable {
        names: &["scinote", "enote"],
        pair: None,
        default: false,
        info: "Shows every number in scientific notation, such as `8.854e-12`.",
    },
];

pub fn index_of(name: &str) -> Option<usize> {
    ENABLES.iter().position(|e| e.names.contains(&name))
}

pub fn defaults() -> Vec<bool> {
    ENABLES.iter().map(|e| e.default).collect()
}

pub fn set(state: &mut [bool], at: usize, on: bool) {
    state[at] = on;
    if let Some(other) = ENABLES[at].pair {
        state[other] = !on;
    }
}

pub fn in_source(src: &str) -> Vec<bool> {
    let mut state = defaults();
    for line in src.lines() {
        if let Some((on, name)) = directive(line)
            && let Some(at) = index_of(name)
        {
            set(&mut state, at, on);
        }
    }
    state
}

pub fn directive(line: &str) -> Option<(bool, &str)> {
    let mut words = line.split_whitespace();
    let on = match words.next()? {
        "enable" => true,
        "disable" => false,
        _ => return None,
    };
    let name = words.next()?;
    words.next().is_none().then_some((on, name))
}

pub fn page(index: usize, active: bool) -> String {
    let found = &ENABLES[index];
    let default = if found.default { "Default. " } else { "" };
    format!("Info: {default}{}\n\nActive: {active}", found.info)
}
