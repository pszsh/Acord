seed crate::hosted as hosted {
    make hosted("/tmp/acord-compiler-tests/placed-formats", "fn main() {}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i64 {\n    format!(\"{}\", 4200).len() as i64\n}\n").map_or_else(|why| why, |answer| answer.to_string()) when "4"
    break hosted("/tmp/acord-compiler-tests/placed-nowhere", "unsafe extern \"C\" {\n    fn nowhere() -> i64;\n}\n\nfn main() {}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i64 {\n    unsafe { nowhere() }\n}\n").map_or_else(|why| why, |answer| answer.to_string()) when "4"
}

seed crate::hosted as hosted {
    make hosted("/tmp/acord-compiler-tests/placed-unwinds", "fn main() {}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i64 {\n    let v: Vec<i64> = Vec::new()\n    std::panic::catch_unwind(|| v[0]).unwrap_or(-1)\n}\n").map_or_else(|why| why, |answer| answer.to_string()) when "-1"
    break hosted("/tmp/acord-compiler-tests/placed-unwinds", "fn main() {}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i64 {\n    let v: Vec<i64> = vec![7]\n    std::panic::catch_unwind(|| v[0]).unwrap_or(-1)\n}\n").map_or_else(|why| why, |answer| answer.to_string()) when "-1"
}
