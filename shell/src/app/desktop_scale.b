seed numbers_in as numbers {
    let padded = |bytes: &[u8]| { let mut bytes = bytes.to_vec(); bytes.resize(bytes.len().next_multiple_of(4), 0u8); bytes }
    let named = |kind: u8, name: &str, value: Vec<u8>| [vec![kind, 0u8], (name.len() as u16).to_le_bytes().to_vec(), padded(name.as_bytes()), vec![0u8; 4], value].concat()
    let number = |name: &str, value: i32| named(0u8, name, value.to_le_bytes().to_vec())
    let words = |name: &str, value: &str| named(1u8, name, [(value.len() as u32).to_le_bytes().to_vec(), padded(value.as_bytes())].concat())
    let published = |settings: Vec<Vec<u8>>| [vec![0u8; 8], (settings.len() as u32).to_le_bytes().to_vec(), settings.concat()].concat()
    let whole = published(vec![words("Net/ThemeName", "Adwaita"), number("Gdk/WindowScalingFactor", 2i32), number("Xft/DPI", 98304i32)])

    make numbers(&whole).unwrap_or_default() when vec![("Gdk/WindowScalingFactor".to_string(), 2i32), ("Xft/DPI".to_string(), 98304i32)]
    break numbers(&whole[..whole.len() - 1]).unwrap_or_default() when vec![("Gdk/WindowScalingFactor".to_string(), 2i32), ("Xft/DPI".to_string(), 98304i32)]
}

seed scale_of as scale {
    let settings = |windows: i32, text: i32| vec![("Gdk/WindowScalingFactor".to_string(), windows), ("Xft/DPI".to_string(), text * 1024i32)]
    make scale(&settings(2i32, 96i32)) when Some(2.0)
    break scale(&settings(2i32, 192i32)) when Some(2.0)

    make scale(&settings(2i32, 120i32)) when Some(2.5)
    break scale(&settings(1i32, 120i32)) when Some(2.5)
}
