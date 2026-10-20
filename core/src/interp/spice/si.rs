use std::collections::HashMap;
use std::sync::OnceLock;

use crate::interp::value::Value;

const PREFIXABLE: &[(&str, &str)] = &[
    ("m", "m"),
    ("g", "g"),
    ("s", "s"),
    ("A", "A"),
    ("K", "K"),
    ("mol", "mol"),
    ("cd", "cd"),
    ("Hz", "Hz"),
    ("N", "N"),
    ("Pa", "Pa"),
    ("J", "J"),
    ("W", "W"),
    ("C", "C"),
    ("V", "V"),
    ("F", "F"),
    ("ohm", "ohm"),
    ("Ω", "ohm"),
    ("S", "S"),
    ("Wb", "Wb"),
    ("T", "T"),
    ("H", "H"),
    ("lm", "lm"),
    ("lx", "lx"),
    ("Bq", "Bq"),
    ("Gy", "Gy"),
    ("Sv", "Sv"),
    ("kat", "kat"),
    ("rad", "rad"),
    ("sr", "sr"),
    ("L", "L"),
];

const PREFIXES: &[(&str, f64)] = &[
    ("Q", 1e30),
    ("ronna", 1e27),
    ("Y", 1e24),
    ("Z", 1e21),
    ("E", 1e18),
    ("P", 1e15),
    ("T", 1e12),
    ("G", 1e9),
    ("M", 1e6),
    ("k", 1e3),
    ("h", 1e2),
    ("da", 1e1),
    ("d", 1e-1),
    ("c", 1e-2),
    ("m", 1e-3),
    ("u", 1e-6),
    ("µ", 1e-6),
    ("n", 1e-9),
    ("p", 1e-12),
    ("f", 1e-15),
    ("a", 1e-18),
    ("z", 1e-21),
    ("y", 1e-24),
    ("r", 1e-27),
    ("q", 1e-30),
];

const CONVERSIONS: &[(&str, f64, &str)] = &[
    ("inch", 0.0254, "m"),
    ("ft", 0.3048, "m"),
    ("yd", 0.9144, "m"),
    ("mile", 1609.344, "m"),
    ("mi", 1609.344, "m"),
    ("nmi", 1852.0, "m"),
    ("angstrom", 1e-10, "m"),
    ("Å", 1e-10, "m"),
    ("lb", 453.59237, "g"),
    ("oz", 28.349523125, "g"),
    ("stone", 6350.29318, "g"),
    ("tonne", 1e6, "g"),
    ("ton", 907184.74, "g"),
    ("hr", 3600.0, "s"),
    ("day", 86400.0, "s"),
    ("wk", 604800.0, "s"),
    ("yr", 31557600.0, "s"),
    ("bar", 1e5, "Pa"),
    ("atm", 101325.0, "Pa"),
    ("psi", 6894.757293168, "Pa"),
    ("torr", 133.3223684211, "Pa"),
    ("mmHg", 133.3223684211, "Pa"),
    ("cal", 4.184, "J"),
    ("kcal", 4184.0, "J"),
    ("kWh", 3.6e6, "J"),
    ("eV", 1.602176634e-19, "J"),
    ("BTU", 1055.05585, "J"),
    ("hp", 745.6998715823, "W"),
    ("gal", 3.785411784, "L"),
    ("qt", 0.946352946, "L"),
    ("pt", 0.473176473, "L"),
    ("cup", 0.2365882365, "L"),
    ("floz", 0.0295735295625, "L"),
    ("deg", 1.0, "deg"),
    ("°", 1.0, "deg"),
    ("grad", 1.0, "grad"),
    ("degC", 1.0, "degC"),
    ("°C", 1.0, "degC"),
    ("degF", 1.0, "degF"),
    ("°F", 1.0, "degF"),
    ("degR", 5.0 / 9.0, "K"),
];

pub(crate) fn temperature_to_kelvin(label: &str) -> Option<(f64, f64)> {
    match label {
        "degC" => Some((1.0, 273.15)),
        "degF" => Some((5.0 / 9.0, 273.15 - 32.0 * 5.0 / 9.0)),
        _ => None,
    }
}

fn table() -> &'static HashMap<String, (f64, &'static str)> {
    static TABLE: OnceLock<HashMap<String, (f64, &'static str)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut m: HashMap<String, (f64, &'static str)> = HashMap::new();
        for &(sym, label) in PREFIXABLE {
            m.entry(sym.to_string()).or_insert((1.0, label));
            for &(prefix, factor) in PREFIXES {
                m.entry(format!("{prefix}{sym}")).or_insert((factor, label));
            }
        }
        for &(name, factor, label) in CONVERSIONS {
            m.entry(name.to_string()).or_insert((factor, label));
        }
        m
    })
}

pub(crate) fn si_unit(name: &str) -> Option<Value> {
    table().get(name).map(|&(scale, label)| {
        Value::Spice(crate::interp::value::Mag::Float(scale), label.to_string())
    })
}
