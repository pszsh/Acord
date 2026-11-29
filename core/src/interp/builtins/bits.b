```rust
fn shown_after(program: &str, expr: &str) -> Result<String, String> {
    crate::interp::__sapling::shown_after(program, expr)
}

const FLOAT_FROM_ITS_FIELDS: &str = "fn ffl32(value) {
    let bits = f32::to_bits(value)
    let sign = bits >> 31
    let exponent = (bits >> 23) & 255
    let fraction = bits & 8388607
    return (-1)^sign * (1 + fraction / 2^23) * 2^(exponent - 127)
}";

fn rebuilt_from_its_fields(x: &str) -> Result<String, String> {
    crate::interp::__sapling::shown_after(FLOAT_FROM_ITS_FIELDS, &format!("ffl32({x}) == f32::from_bits(f32::to_bits({x}))"))
}
```

seed to_bits {
    make shown_after("", "f32::to_bits(1.5)") when "1069547520"
    break shown_after("", "f64::to_bits(1.5)") when "1069547520"

    seed to_bits {
        make rebuilt_from_its_fields("-6.25") when "true"
        break rebuilt_from_its_fields("1e-40") when "true"
    }
}

seed from_bits {
    make shown_after("", "f32::from_bits(1069547520)") when "1.5"
    break shown_after("", "f32::from_bits(4294967296)") when "1.5"
}
