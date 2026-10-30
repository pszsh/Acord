/// folds aliases onto a canonical type name.
pub(crate) fn canonical_type(t: &str) -> &str {
    match t {
        "arr" | "array" | "vec" | "[]" | "list" => "array",
        "int" | "integer" => "int",
        "float" | "f64" | "f32" => "float",
        "bool" | "boolean" => "bool",
        "str" | "string" | "String" => "str",
        "number" | "num" => "number",
        "bigint" | "bignum" | "biginteger" | "big" => "bigint",
        "rational" | "ratio" | "frac" | "fraction" | "/" => "rational",
        "-/" | "recip" | "reciprocal" | "inverse" => "reciprocal",
        "real" | "bigfloat" | "decimal" => "real",
        "complex" | "cplx" => "complex",
        "void" | "null" | "nil" | "none" | "unit" | "()" => "void",
        "struct" | "obj" | "object" | "map" | "dict" => "struct",
        "ring" => "ring",
        other => other,
    }
}

pub fn held_annotation(type_ann: Option<&str>) -> Option<&'static str> {
    match canonical_type(type_ann?) {
        "float" => Some("float"),
        "int" => Some("int"),
        "bool" => Some("bool"),
        "str" => Some("str"),
        "number" => Some("number"),
        _ => None,
    }
}

pub fn is_known_type(t: &str) -> bool {
    matches!(canonical_type(t),
        "int" | "float" | "bool" | "str" | "number"
        | "bigint" | "rational" | "real" | "complex"
        | "array" | "struct" | "void" | "ring")
}
