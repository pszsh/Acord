use crate::interp::value::Value;

/// parses a cell address like A1 into 0-based (col, row).
pub fn parse_cell_address(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut letters = String::new();
    let mut digits = String::new();
    for c in s.chars() {
        if c.is_ascii_alphabetic() && digits.is_empty() {
            letters.push(c);
        } else if c.is_ascii_digit() {
            digits.push(c);
        } else {
            return None;
        }
    }
    if letters.is_empty() || digits.is_empty() {
        return None;
    }
    let col = col_letters_to_index(&letters)?;
    let row_1based: u32 = digits.parse().ok()?;
    if row_1based == 0 {
        return None;
    }
    Some((col, row_1based - 1))
}

fn col_letters_to_index(s: &str) -> Option<u32> {
    let mut result: u32 = 0;
    for c in s.chars() {
        if !c.is_ascii_alphabetic() {
            return None;
        }
        let upper = c.to_ascii_uppercase();
        result = result.checked_mul(26)?.checked_add((upper as u32) - ('A' as u32) + 1)?;
    }
    if result == 0 {
        return None;
    }
    Some(result - 1)
}

/// formats a 0-based (col, row) as a spreadsheet-style address.
pub fn display_addr(col: u32, row: u32) -> String {
    let mut letters = String::new();
    let mut c = col as i64;
    loop {
        let rem = (c % 26) as u8;
        letters.insert(0, (b'A' + rem) as char);
        c = c / 26 - 1;
        if c < 0 {
            break;
        }
    }
    format!("{}{}", letters, row + 1)
}

/// coerces a raw cell string into a typed Value.
pub(crate) fn coerce_cell_value(s: &str) -> Value {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Value::Str(String::new());
    }
    if let Ok(n) = trimmed.parse::<f64>() {
        return Value::Number(n);
    }
    Value::Str(s.to_string())
}

pub(crate) fn rows_to_value(rows: &[Vec<String>]) -> Value {
    let outer: Vec<Value> = rows.iter().map(|row| {
        let inner: Vec<Value> = row.iter().map(|c| coerce_cell_value(c)).collect();
        Value::Array(inner)
    }).collect();
    Value::Array(outer)
}
